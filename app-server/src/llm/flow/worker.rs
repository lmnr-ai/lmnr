//! A flow worker: one channel, one consumer, prefetch 1, so one call in
//! flight to the model server the `flow` feature route points at. Built on lapin directly rather than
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

use super::{
    affinity,
    queue::{FLOW_REQUESTS_QUEUE, FlowEndpoint, FlowRequest, FlowResponse, now_ms},
};
use crate::{
    cache::{Cache, CacheTrait, keys::FLOW_AFFINITY_MOVES_CACHE_KEY},
    env,
    llm::{
        LlmClient, LlmFeature, LlmRoute, ProviderClient, ProviderError,
        openai::{OpenAIClient, client::RawResponse},
    },
    mq::rabbitmq::{Generation, ResilientRabbitConnection},
};

/// Retries of a busy or failing model server wait 1-2 s.
const RETRY_DELAY: Duration = Duration::from_secs(1);
/// A full container answers 429 at once. A keyed call then moves to the
/// trace's next key, at most this many times, and after that goes without a
/// key, so the model server places it by load.
const MAX_MOVES_PER_CALL: u32 = 3;
/// How long a trace that moved keeps its new key after its last call, so its
/// run's next steps follow its newest prefix instead of going back.
const MOVES_TTL_SECS: u64 = 30 * 60;

/// Runs until `stop`. A call in progress always finishes and is acked.
pub(super) async fn run(
    connection: Arc<ResilientRabbitConnection>,
    llm: Arc<LlmClient>,
    cache: Arc<Cache>,
    stop: CancellationToken,
) {
    while !stop.is_cancelled() {
        if let Err(e) = consume(&connection, &llm, &cache, &stop).await {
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
    llm: &LlmClient,
    cache: &Arc<Cache>,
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
                return drain(&channel, consumer, llm, cache).await;
            }
            _ = generation.retired() => {
                anyhow::bail!("connection generation {} was replaced", generation.id);
            }
            delivery = consumer.next() => delivery,
        };
        let Some(delivery) = delivery else {
            anyhow::bail!("the consumer ended");
        };
        handle(&channel, delivery?, llm, cache).await?;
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
    llm: &LlmClient,
    cache: &Arc<Cache>,
) -> anyhow::Result<()> {
    channel
        .basic_cancel(consumer.tag(), BasicCancelOptions::default())
        .await?;
    while let Ok(Some(Ok(delivery))) =
        tokio::time::timeout(Duration::from_millis(200), consumer.next()).await
    {
        handle(channel, delivery, llm, cache).await?;
    }
    channel.close(200, "OK".into()).await?;
    Ok(())
}

async fn handle(
    channel: &Channel,
    delivery: Delivery,
    llm: &LlmClient,
    cache: &Arc<Cache>,
) -> anyhow::Result<()> {
    let reply = serve(&delivery, llm, cache).await;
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
    llm: &LlmClient,
    cache: &Arc<Cache>,
) -> Option<(ShortString, FlowResponse)> {
    let reply_to = delivery.properties.reply_to().clone()?;
    let mut request = match serde_json::from_slice::<FlowRequest>(&delivery.data) {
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
    // Global rows only, like the signals gateway. Bounded by the deadline, so a
    // hung cache or database can't hold this worker past it; the caller
    // answers itself a 504 at that point.
    let route = LlmRoute::feature(LlmFeature::Flow, None);
    let resolved = tokio::time::timeout_at(deadline, llm.resolve_route_client(&route)).await;
    let (client, labels) = match resolved {
        Ok(Ok(resolved)) => resolved,
        Ok(Err(e)) => return Some((reply_to, error_reply(&e))),
        Err(_) => {
            log::warn!("[FLOW] The flow route did not resolve before the call's deadline");
            return None;
        }
    };
    // The body is a Chat Completions request, so only that client can send it.
    let upstream = match client.as_ref() {
        ProviderClient::OpenAI(upstream) => upstream,
        // Sending it would put the call back into this queue.
        ProviderClient::Flow(_) => {
            let e = ProviderError::ConfigError(format!(
                "the '{}' route points at a flow profile; it must point at the model server's own profile",
                LlmFeature::Flow
            ));
            return Some((reply_to, error_reply(&e)));
        }
        _ => {
            let e = ProviderError::ConfigError(format!(
                "the '{}' route resolved to {}, not a Chat Completions profile",
                LlmFeature::Flow,
                labels.provider
            ));
            return Some((reply_to, error_reply(&e)));
        }
    };
    if request.endpoint == FlowEndpoint::ChatCompletions {
        request.body["model"] = serde_json::Value::String(labels.model);
    }
    let mut route = match env::llm::FLOW_AFFINITY_ENABLED
        .get()
        .then(|| affinity::trace_hash(&request.body))
        .flatten()
    {
        Some(trace) => Some(TraceRoute {
            moves: stored_moves(cache, &trace, deadline).await,
            trace,
        }),
        None => None,
    };
    let response = call_upstream(
        upstream,
        request.endpoint.path(),
        &request.body,
        route.as_mut(),
        deadline,
    )
    .await;
    // Kept even when the call failed, so the next step tries the new key too.
    if let Some(route) = route
        && route.moves > 0
    {
        tokio::spawn(store_moves(cache.clone(), route));
    }
    let response = response?;
    Some((
        reply_to,
        FlowResponse {
            status: response.status,
            body: String::from_utf8_lossy(&response.body).into_owned(),
        },
    ))
}

/// Where a call's trace is routed: its hash, then `{hash}-{moves}` once the
/// trace has moved off a full container.
#[derive(Debug)]
struct TraceRoute {
    trace: String,
    moves: u32,
}

impl TraceRoute {
    fn key(&self) -> String {
        match self.moves {
            0 => self.trace.clone(),
            moves => format!("{}-{moves}", self.trace),
        }
    }
}

fn moves_cache_key(trace: &str) -> String {
    format!("{FLOW_AFFINITY_MOVES_CACHE_KEY}:{trace}")
}

/// The trace's moves so far; 0 when unknown, since a lookup only routes.
async fn stored_moves(cache: &Cache, trace: &str, deadline: Instant) -> u32 {
    let key = moves_cache_key(trace);
    match tokio::time::timeout_at(deadline, cache.get::<u32>(&key)).await {
        Ok(Ok(moves)) => moves.unwrap_or(0),
        Ok(Err(e)) => {
            log::debug!("[FLOW] Affinity moves not read: {e}");
            0
        }
        Err(_) => 0,
    }
}

/// Keeps a moved trace on its new key; every call refreshes the TTL. Only ever
/// raises the stored moves: overlapping calls on one trace each hold an older
/// count, and a failed read counts as 0, so a plain write could send the run's
/// next steps back to a container that already answered 429.
async fn store_moves(cache: Arc<Cache>, route: TraceRoute) {
    let key = moves_cache_key(&route.trace);
    let store = cache.raise_with_ttl(&key, i64::from(route.moves), MOVES_TTL_SECS);
    match tokio::time::timeout(Duration::from_secs(5), store).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => log::debug!("[FLOW] Affinity moves not stored: {e}"),
        Err(_) => log::debug!("[FLOW] Affinity moves not stored in time"),
    }
}

/// Calls the model server until the deadline. A 429 from a full container
/// moves a keyed call to its trace's next key right away; 429s without a key,
/// 5xx and transport errors are retried after a delay. Returns the last 5xx
/// when the deadline cuts the retries short, and `None` when there is nothing
/// to report: a 429 is never passed on, since the caller can't act on it.
async fn call_upstream(
    upstream: &OpenAIClient,
    path: &str,
    body: &serde_json::Value,
    mut route: Option<&mut TraceRoute>,
    deadline: Instant,
) -> Option<RawResponse> {
    let mut moves_left = MAX_MOVES_PER_CALL;
    let mut keyed = route.is_some();
    let mut last = None;
    loop {
        let key = route.as_deref().filter(|_| keyed).map(TraceRoute::key);
        let attempt =
            tokio::time::timeout_at(deadline, upstream.post_raw_to(path, body, key.as_deref()))
                .await;
        match attempt {
            Err(_) => return last,
            Ok(Ok(response)) if response.status == 429 => {
                if keyed && let Some(route) = route.as_deref_mut() {
                    if moves_left > 0 {
                        moves_left -= 1;
                        route.moves += 1;
                    } else {
                        keyed = false;
                    }
                    log::debug!("[FLOW] Container full; {} moves", route.moves);
                    continue;
                }
            }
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

/// The reply for a call the worker can't send: 503 when it may work on a retry
/// (the route didn't resolve), 400 when it won't.
fn error_reply(e: &ProviderError) -> FlowResponse {
    log::error!("[FLOW] Call not sent: {e}");
    let status = if e.is_retryable() { 503 } else { 400 };
    FlowResponse {
        status,
        body: json!({"error": {"message": e.to_string(), "code": "flow_route"}}).to_string(),
    }
}

fn is_retryable(status: u16) -> bool {
    status >= 500
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::method};

    use super::*;
    use crate::cache::in_memory::InMemoryCache;

    const HEADER: &str = "Modal-Routing-Affinity-Key";

    /// A model server whose containers for `full` keys are at capacity; with
    /// `all_full`, keyless calls get 429 too.
    struct Containers {
        full: HashSet<&'static str>,
        all_full: bool,
    }

    impl Respond for Containers {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let key = request.headers.get(HEADER).map(|v| v.to_str().unwrap());
            let full = match key {
                Some(key) => self.all_full || self.full.contains(key),
                None => self.all_full,
            };
            if full {
                ResponseTemplate::new(429).set_body_string("container full")
            } else {
                ResponseTemplate::new(200).set_body_string("ok")
            }
        }
    }

    async fn server(full: &[&'static str], all_full: bool) -> (MockServer, OpenAIClient) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(Containers {
                full: full.iter().copied().collect(),
                all_full,
            })
            .mount(&server)
            .await;
        let client = crate::llm::with_env_vars(
            &[
                (env::llm::API_KEY, "k"),
                (env::llm::BASE_URL, &server.uri()),
                (env::llm::AFFINITY_HEADER, HEADER),
            ],
            || OpenAIClient::new().unwrap(),
        );
        (server, client)
    }

    async fn keys_sent(server: &MockServer) -> Vec<Option<String>> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| {
                r.headers
                    .get(HEADER)
                    .map(|v| v.to_str().unwrap().to_string())
            })
            .collect()
    }

    fn route(moves: u32) -> TraceRoute {
        TraceRoute {
            trace: "h".to_string(),
            moves,
        }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    #[tokio::test]
    async fn a_full_container_moves_the_call_to_the_next_key() {
        let (server, client) = server(&["h", "h-1"], false).await;
        let mut route = route(0);
        let body = json!({"messages": []});
        let response = call_upstream(
            &client,
            "/chat/completions",
            &body,
            Some(&mut route),
            soon(),
        )
        .await;
        assert_eq!(response.unwrap().status, 200);
        assert_eq!(route.moves, 2);
        let sent = keys_sent(&server).await;
        assert_eq!(
            sent,
            [Some("h"), Some("h-1"), Some("h-2")].map(|k| k.map(String::from))
        );
    }

    #[tokio::test]
    async fn a_moved_trace_starts_at_its_new_key() {
        let (server, client) = server(&["h"], false).await;
        let mut route = route(2);
        let body = json!({"messages": []});
        call_upstream(
            &client,
            "/chat/completions",
            &body,
            Some(&mut route),
            soon(),
        )
        .await;
        assert_eq!(route.moves, 2);
        assert_eq!(keys_sent(&server).await, [Some("h-2".to_string())]);
    }

    #[tokio::test]
    async fn after_its_moves_a_call_goes_without_a_key() {
        let (server, client) = server(&["h", "h-1", "h-2", "h-3"], false).await;
        let mut route = route(0);
        let body = json!({"messages": []});
        let response = call_upstream(
            &client,
            "/chat/completions",
            &body,
            Some(&mut route),
            soon(),
        )
        .await;
        assert_eq!(response.unwrap().status, 200);
        assert_eq!(route.moves, MAX_MOVES_PER_CALL);
        let sent = keys_sent(&server).await;
        assert_eq!(sent.len(), 5);
        assert_eq!(sent.last().unwrap(), &None);
    }

    #[tokio::test]
    async fn a_429_never_reaches_the_caller() {
        let (_server, client) = server(&[], true).await;
        let mut route = route(0);
        let body = json!({"messages": []});
        let deadline = Instant::now() + Duration::from_millis(2500);
        assert!(
            call_upstream(
                &client,
                "/chat/completions",
                &body,
                Some(&mut route),
                deadline
            )
            .await
            .is_none()
        );
        assert!(
            call_upstream(&client, "/chat/completions", &body, None, deadline)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn moves_are_kept_per_trace() {
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        assert_eq!(stored_moves(&cache, "h", soon()).await, 0);
        store_moves(cache.clone(), route(2)).await;
        assert_eq!(stored_moves(&cache, "h", soon()).await, 2);
        assert_eq!(stored_moves(&cache, "other", soon()).await, 0);
    }

    #[tokio::test]
    async fn an_older_count_never_moves_a_trace_back() {
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        store_moves(cache.clone(), route(3)).await;
        // An overlapping call that read 2, or a failed read moved once from home.
        store_moves(cache.clone(), route(2)).await;
        store_moves(cache.clone(), route(1)).await;
        assert_eq!(stored_moves(&cache, "h", soon()).await, 3);
    }
}
