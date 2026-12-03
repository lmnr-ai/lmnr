//! A flow worker: one channel, one consumer, prefetch 1, so one call in
//! flight to a profile's model server. Built on lapin directly rather than
//! `worker::QueueWorker` because it needs each delivery's `reply_to` and
//! `correlation_id`.

use std::{sync::Arc, time::Duration};

use futures_util::StreamExt;
use lapin::{
    BasicProperties, Channel, Consumer,
    message::Delivery,
    options::{
        BasicAckOptions, BasicCancelOptions, BasicConsumeOptions, BasicPublishOptions,
        BasicQosOptions,
    },
    types::{FieldTable, ShortString},
};
use serde_json::json;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::queue::{FLOW_REQUESTS_QUEUE, FlowRequest, FlowResponse, now_ms};
use crate::{
    env,
    llm::{
        ProviderClient, ProviderError,
        openai::{OpenAIClient, client::RawResponse},
        profiles::LlmProfileStore,
    },
    mq::rabbitmq::{Generation, ResilientRabbitConnection},
};

/// Retries of a busy or failing model server wait 1-2 s.
const RETRY_DELAY: Duration = Duration::from_secs(1);

/// Runs until `stop`. A call in progress always finishes and is acked.
pub(super) async fn run(
    connection: Arc<ResilientRabbitConnection>,
    profiles: Arc<LlmProfileStore>,
    stop: CancellationToken,
) {
    while !stop.is_cancelled() {
        if let Err(e) = consume(&connection, &profiles, &stop).await {
            log::warn!("[FLOW] Worker reconnecting: {e:#}");
            tokio::select! {
                biased;
                _ = stop.cancelled() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }
}

async fn consume(
    connection: &ResilientRabbitConnection,
    profiles: &LlmProfileStore,
    stop: &CancellationToken,
) -> anyhow::Result<()> {
    let (generation, channel, mut consumer) = {
        let _permit = connection.setup_permit().await;
        let generation = connection.current();
        let setup = tokio::time::timeout(
            Duration::from_secs(env::mq::CONSUMER_SETUP_TIMEOUT_SECS.get()),
            subscribe(&generation),
        )
        .await;
        match setup {
            Ok(Ok((channel, consumer))) => {
                connection.record_setup_success(&generation);
                (generation, channel, consumer)
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                connection.record_setup_timeout(&generation);
                anyhow::bail!("timed out subscribing to {FLOW_REQUESTS_QUEUE}");
            }
        }
    };

    loop {
        let delivery = tokio::select! {
            biased;
            _ = stop.cancelled() => {
                return drain(&channel, consumer, profiles).await;
            }
            _ = generation.retired() => {
                anyhow::bail!("connection generation {} was replaced", generation.id);
            }
            delivery = consumer.next() => delivery,
        };
        let Some(delivery) = delivery else {
            anyhow::bail!("the consumer ended");
        };
        handle(&channel, delivery?, profiles).await?;
    }
}

async fn subscribe(generation: &Generation) -> anyhow::Result<(Channel, Consumer)> {
    anyhow::ensure!(
        generation.is_usable(),
        "RabbitMQ connection generation {} is not usable",
        generation.id
    );
    let channel = generation.connection.create_channel().await?;
    channel.basic_qos(1, BasicQosOptions::default()).await?;
    let consumer = channel
        .basic_consume(
            FLOW_REQUESTS_QUEUE.into(),
            "".into(),
            BasicConsumeOptions::default(),
            FieldTable::default(),
        )
        .await?;
    Ok((channel, consumer))
}

/// Stops taking calls: cancels the consumer, runs the one call the broker may
/// have pushed before the cancel took effect, then closes the channel.
async fn drain(
    channel: &Channel,
    mut consumer: Consumer,
    profiles: &LlmProfileStore,
) -> anyhow::Result<()> {
    channel
        .basic_cancel(consumer.tag(), BasicCancelOptions::default())
        .await?;
    while let Ok(Some(Ok(delivery))) =
        tokio::time::timeout(Duration::from_millis(200), consumer.next()).await
    {
        handle(channel, delivery, profiles).await?;
    }
    channel.close(200, "OK".into()).await?;
    Ok(())
}

async fn handle(
    channel: &Channel,
    delivery: Delivery,
    profiles: &LlmProfileStore,
) -> anyhow::Result<()> {
    let reply = serve(&delivery, profiles).await;
    if let Some((reply_to, reply)) = reply {
        let mut properties = BasicProperties::default();
        if let Some(correlation_id) = delivery.properties.correlation_id() {
            properties = properties.with_correlation_id(correlation_id.clone());
        }
        let published = channel
            .basic_publish(
                "".into(),
                reply_to,
                BasicPublishOptions::default(),
                &serde_json::to_vec(&reply)?,
                properties,
            )
            .await;
        // The caller may be gone; its reply is dropped either way.
        if let Err(e) = published {
            log::warn!("[FLOW] Reply not sent: {e}");
        }
    }
    delivery.acker.ack(BasicAckOptions::default()).await?;
    Ok(())
}

/// The reply to send, or `None` when no caller is waiting any more.
async fn serve(
    delivery: &Delivery,
    profiles: &LlmProfileStore,
) -> Option<(ShortString, FlowResponse)> {
    let reply_to = delivery.properties.reply_to().clone()?;
    let request = match serde_json::from_slice::<FlowRequest>(&delivery.data) {
        Ok(request) => request,
        Err(e) => {
            log::error!("[FLOW] Undecodable call dropped: {e}");
            return None;
        }
    };
    let remaining = request.deadline_ms - now_ms();
    if remaining <= 0 {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(remaining as u64);
    let profile = request.profile;
    // Bounded by the deadline, so a hung cache or database can't hold this
    // worker past it. The caller answers itself a 504 at that point.
    let loaded = tokio::time::timeout_at(
        deadline,
        profiles.direct_client(profile.workspace_id, profile.profile_id),
    )
    .await;
    let client = match loaded {
        Ok(Ok(client)) => client,
        Ok(Err(e)) => return Some((reply_to, error_reply(&e))),
        Err(_) => {
            log::warn!(
                "[FLOW] LLM profile {} did not load before the call's deadline",
                profile.profile_id
            );
            return None;
        }
    };
    // The body is a Chat Completions request, so only that client can send it.
    let ProviderClient::OpenAI(upstream) = client.as_ref() else {
        let e = ProviderError::ConfigError(format!(
            "LLM profile {} is not a Chat Completions profile, so its calls can't go through the flow queue",
            profile.profile_id
        ));
        return Some((reply_to, error_reply(&e)));
    };
    let response = call_upstream(upstream, &request, deadline).await?;
    Some((
        reply_to,
        FlowResponse {
            status: response.status,
            body: String::from_utf8_lossy(&response.body).into_owned(),
        },
    ))
}

/// Calls the model server, retrying 429s, 5xx and transport errors until the
/// deadline. Returns the last error status when the deadline cuts the retries
/// short, and `None` when there is nothing to report. Each attempt may run
/// until the deadline: the client's own `LLM_HTTP_TIMEOUT_SECS` would cut a
/// long backfill call short and send it again while the first still runs.
async fn call_upstream(
    upstream: &OpenAIClient,
    request: &FlowRequest,
    deadline: Instant,
) -> Option<RawResponse> {
    let mut last = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let attempt = tokio::time::timeout_at(
            deadline,
            upstream.post_raw(
                &request.body,
                request.affinity_key.as_deref(),
                Some(remaining),
            ),
        )
        .await;
        match attempt {
            Err(_) => return last,
            Ok(Ok(response)) if !is_retryable(response.status) => return Some(response),
            Ok(Ok(response)) => last = Some(response),
            Ok(Err(e)) => log::debug!("[FLOW] Model server unreachable: {e}"),
        }
        let delay = RETRY_DELAY.mul_f64(1.0 + rand::random::<f64>());
        if Instant::now() + delay >= deadline {
            return last;
        }
        tokio::time::sleep(delay).await;
    }
}

/// The reply for a call whose profile can't be used: 503 when it may work on
/// a retry (the profile didn't load), 400 when it won't.
fn error_reply(e: &ProviderError) -> FlowResponse {
    log::error!("[FLOW] Call not sent: {e}");
    let status = if e.is_retryable() { 503 } else { 400 };
    FlowResponse {
        status,
        body: json!({"error": {"message": e.to_string(), "code": "flow_profile"}}).to_string(),
    }
}

fn is_retryable(status: u16) -> bool {
    status == 429 || status >= 500
}
