//! The caller side: publish a call to `flow_requests` and wait for its reply
//! on RabbitMQ's direct reply-to.
//!
//! Direct reply-to replies only reach the channel that consumes
//! `amq.rabbitmq.reply-to`, and only for messages published on that same
//! channel, so each process keeps one channel for both. When it dies (or the
//! connection is replaced), the calls waiting on it fail at once and the next
//! call opens a new one.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use dashmap::DashMap;
use futures_util::StreamExt;
use lapin::{
    BasicProperties, Channel, Consumer,
    options::{BasicConsumeOptions, BasicPublishOptions, ConfirmSelectOptions},
    types::{FieldTable, ShortString},
};
use serde_json::json;
use tokio::{
    sync::{Mutex, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::queue::{FLOW_REQUESTS_QUEUE, FlowRequest, FlowResponse, now_ms};
use crate::{
    env,
    llm::{
        ProviderError, ProviderResult,
        flow::{FlowProfile, FlowSource, FlowTransport},
        openai::client::RawResponse,
    },
    mq::rabbitmq::{Generation, ResilientRabbitConnection},
};

const REPLY_TO: &str = "amq.rabbitmq.reply-to";
const CHANNEL_SETUP_TIMEOUT: Duration = Duration::from_secs(10);
/// Publishing is retried on a fresh channel this many times.
const PUBLISH_ATTEMPTS: usize = 3;

/// One process's reply channel and the calls waiting on it.
struct ReplyChannel {
    generation: u64,
    channel: Channel,
    pending: DashMap<String, oneshot::Sender<FlowResponse>>,
    /// Cancelled once the reader stops; nothing will be delivered after that.
    closed: CancellationToken,
}

impl ReplyChannel {
    fn usable(&self, generation: u64) -> bool {
        self.generation == generation
            && !self.closed.is_cancelled()
            && self.channel.status().connected()
    }
}

/// A call's place in its channel's pending map, removed however the call ends.
struct PendingReply {
    channel: Arc<ReplyChannel>,
    correlation_id: String,
}

impl Drop for PendingReply {
    fn drop(&mut self) {
        self.channel.pending.remove(&self.correlation_id);
    }
}

pub struct FlowRpc {
    connection: Arc<ResilientRabbitConnection>,
    reply_channel: Mutex<Option<Arc<ReplyChannel>>>,
}

impl FlowRpc {
    pub fn new(connection: Arc<ResilientRabbitConnection>) -> Self {
        Self {
            connection,
            reply_channel: Mutex::new(None),
        }
    }

    async fn reply_channel(&self) -> anyhow::Result<Arc<ReplyChannel>> {
        let mut slot = self.reply_channel.lock().await;
        let generation = self.connection.current();
        if let Some(current) = slot.as_ref()
            && current.usable(generation.id)
        {
            return Ok(current.clone());
        }
        let opened = tokio::time::timeout(CHANNEL_SETUP_TIMEOUT, open_reply_channel(&generation))
            .await
            .map_err(|_| anyhow::anyhow!("timed out opening the flow reply channel"))??;
        let (reply_channel, consumer) = opened;
        tokio::spawn(read_replies(
            reply_channel.clone(),
            consumer,
            generation.clone(),
        ));
        *slot = Some(reply_channel.clone());
        Ok(reply_channel)
    }

    /// Publishes the call and registers for its reply. The message expires at
    /// the call's deadline.
    async fn publish(
        &self,
        payload: &[u8],
        source: FlowSource,
        deadline: Instant,
    ) -> anyhow::Result<(PendingReply, oneshot::Receiver<FlowResponse>)> {
        let mut last_error = anyhow::anyhow!("no publish attempted");
        for _ in 0..PUBLISH_ATTEMPTS {
            let channel = match self.reply_channel().await {
                Ok(channel) => channel,
                Err(e) => {
                    last_error = e;
                    continue;
                }
            };
            let correlation_id = Uuid::new_v4().to_string();
            let (sender, receiver) = oneshot::channel();
            channel.pending.insert(correlation_id.clone(), sender);
            let pending = PendingReply {
                channel: channel.clone(),
                correlation_id: correlation_id.clone(),
            };
            if channel.closed.is_cancelled() {
                last_error = anyhow::anyhow!("the flow reply channel closed");
                continue;
            }
            let ttl = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            let properties = BasicProperties::default()
                .with_delivery_mode(2)
                .with_priority(source.priority())
                .with_expiration(ShortString::from(ttl.as_millis().to_string()))
                .with_reply_to(ShortString::from(REPLY_TO))
                .with_correlation_id(ShortString::from(correlation_id));
            let confirmed = async {
                let confirm = channel
                    .channel
                    .basic_publish(
                        "".into(),
                        FLOW_REQUESTS_QUEUE.into(),
                        BasicPublishOptions::default(),
                        payload,
                        properties,
                    )
                    .await?
                    .await?;
                anyhow::ensure!(!confirm.is_nack(), "the broker nacked the flow call");
                anyhow::Ok(())
            };
            match confirmed.await {
                Ok(()) => return Ok((pending, receiver)),
                Err(e) => last_error = e,
            }
        }
        Err(last_error)
    }
}

#[async_trait]
impl FlowTransport for FlowRpc {
    async fn call(
        &self,
        profile: FlowProfile,
        body: serde_json::Value,
        affinity_key: Option<String>,
        source: FlowSource,
    ) -> ProviderResult<RawResponse> {
        // Queue wait plus the call, the same budget as a direct LLM call.
        let deadline = Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get());
        let deadline_at = Instant::now() + deadline;
        let payload = serde_json::to_vec(&FlowRequest {
            profile,
            body,
            affinity_key,
            deadline_ms: now_ms() + deadline.as_millis() as i64,
        })
        .map_err(|e| ProviderError::RequestError(format!("flow call did not encode: {e}")))?;

        // One deadline over publishing and the wait: opening the reply channel
        // (behind its lock) and the broker's confirm can stall after a reconnect.
        let round_trip = async {
            let (_pending, reply) = self
                .publish(&payload, source, deadline_at)
                .await
                .map_err(|e| ProviderError::RequestError(format!("flow call not queued: {e}")))?;
            let reply = reply.await.map_err(|_| {
                ProviderError::RequestError(
                    "the flow reply channel closed before the reply arrived".to_string(),
                )
            })?;
            Ok(RawResponse {
                status: reply.status,
                body: reply.body.into(),
            })
        };
        match tokio::time::timeout_at(deadline_at, round_trip).await {
            Ok(result) => result,
            Err(_) => Ok(deadline_exceeded(source, deadline)),
        }
    }
}

/// A deadline is answered like an upstream gateway timeout: a retryable 504.
fn deadline_exceeded(source: FlowSource, deadline: Duration) -> RawResponse {
    let body = json!({
        "error": {
            "message": format!(
                "No reply from the flow queue within the {}s {source:?} deadline",
                deadline.as_secs()
            ),
            "type": "timeout",
            "code": "flow_deadline_exceeded",
        }
    });
    RawResponse {
        status: 504,
        body: body.to_string().into(),
    }
}

async fn open_reply_channel(
    generation: &Generation,
) -> anyhow::Result<(Arc<ReplyChannel>, Consumer)> {
    anyhow::ensure!(
        generation.is_usable(),
        "RabbitMQ connection generation {} is not usable",
        generation.id
    );
    let channel = generation.connection.create_channel().await?;
    channel
        .confirm_select(ConfirmSelectOptions::default())
        .await?;
    let consumer = channel
        .basic_consume(
            REPLY_TO.into(),
            "".into(),
            BasicConsumeOptions {
                no_ack: true,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await?;
    let reply_channel = Arc::new(ReplyChannel {
        generation: generation.id,
        channel,
        pending: DashMap::new(),
        closed: CancellationToken::new(),
    });
    Ok((reply_channel, consumer))
}

/// Hands each reply to the call waiting for it, until the channel or its
/// connection goes away; then fails every call still waiting.
async fn read_replies(
    reply_channel: Arc<ReplyChannel>,
    mut consumer: Consumer,
    generation: Arc<Generation>,
) {
    loop {
        let delivery = tokio::select! {
            biased;
            _ = generation.retired() => break,
            delivery = consumer.next() => delivery,
        };
        let delivery = match delivery {
            Some(Ok(delivery)) => delivery,
            Some(Err(e)) => {
                log::warn!("[FLOW] Reply channel failed: {e}");
                break;
            }
            None => break,
        };
        let Some(correlation_id) = delivery.properties.correlation_id().as_ref() else {
            continue;
        };
        // Absent when the call already gave up at its deadline.
        let Some((_, sender)) = reply_channel.pending.remove(correlation_id.as_str()) else {
            continue;
        };
        match serde_json::from_slice::<FlowResponse>(&delivery.data) {
            Ok(response) => {
                let _ = sender.send(response);
            }
            Err(e) => log::error!("[FLOW] Undecodable reply: {e}"),
        }
    }
    reply_channel.closed.cancel();
    reply_channel.pending.clear();
}
