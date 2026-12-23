use async_trait::async_trait;
use backon::Retryable;
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

use crate::mq::{
    MessageQueue, MessageQueueDeliveryTrait, MessageQueueReceiver, MessageQueueReceiverTrait,
    MessageQueueTrait, ReplyTo, encoding,
};
use crate::utils::retry;

const DEFAULT_PREFETCH_COUNT: u16 = 128;

/// Cap on the backoff between worker connect retries. Tunable so operators can
/// slow the retry cadence when the broker is recovering from memory pressure.
static CONNECT_BACKOFF_MAX_INTERVAL: LazyLock<Duration> = LazyLock::new(|| {
    Duration::from_secs(crate::env::workers::CONNECT_BACKOFF_MAX_INTERVAL_SECS.get())
});

/// Message handler trait - implement this to process messages
#[async_trait]
pub trait MessageHandler: Send + Sync + 'static {
    type Message: DeserializeOwned + Send;

    /// Handle a message. On success, message is acked.
    /// On error, behavior depends on the error type:
    /// - `HandlerError`: Uses embedded requeue flag
    /// - Conversion from `anyhow::Error`: Defaults to reject without requeue
    async fn handle(&self, message: Self::Message) -> Result<(), HandlerError>;

    /// Called just before a message is dropped for exceeding its delayed-retry
    /// budget (see [`RetryConfig::max_attempts`]), so a handler can record the
    /// work as permanently failed. The default drops it silently, which is what
    /// the broker's delivery limit did before retries were delayed.
    async fn on_retries_exhausted(&self, _message: Self::Message) {}

    /// Called before [`Self::handle`] on a message that arrived as a request, so a
    /// handler that answers later than this delivery can keep the address in the
    /// message: a republished message carries none. Returns the message serialized
    /// with it, plain or compressed ([`encoding::compress`]), which is what a delayed
    /// retry then republishes. The default leaves the message as it came.
    fn adopt_reply_to(&self, _message: &mut Self::Message, _reply_to: ReplyTo) -> Option<Vec<u8>> {
        None
    }

    /// Called before [`Self::handle`] on a delayed retry, for a handler that treats one
    /// differently. The next retry still republishes the message as it came.
    fn note_retry(&self, _message: &mut Self::Message) {}
}

/// Error type for message handlers with requeue control
#[derive(thiserror::Error, Debug)]
pub enum HandlerError {
    /// Permanent error - message will be rejected without requeue
    /// Anyhow::Error is converted to Permanent by default
    /// Use for: validation errors, missing data, logic errors
    #[error("Permanent error (will not requeue): {0}")]
    Permanent(#[from] anyhow::Error),

    /// Transient error - message will be requeued for retry
    /// Use for: network errors, service unavailable, lock timeouts
    #[error("Transient error (will requeue): {0}")]
    Transient(anyhow::Error),
}

impl HandlerError {
    /// Create a transient error that will requeue the message
    pub fn transient<E: Into<anyhow::Error>>(error: E) -> Self {
        Self::Transient(error.into())
    }

    /// Create a permanent error that will reject without requeue
    pub fn permanent<E: Into<anyhow::Error>>(error: E) -> Self {
        Self::Permanent(error.into())
    }

    /// Check if this error should trigger a requeue
    pub fn should_requeue(&self) -> bool {
        matches!(self, HandlerError::Transient(_))
    }
}

// Note: The #[from] on Permanent means anyhow::Error converts to Permanent by default
// This is the safe default - requires explicit .transient() for retries

/// Where a queue's transient failures go to wait, instead of being redelivered
/// immediately.
///
/// The target is a consumer-less queue whose dead-letter exchange is the origin
/// queue's own exchange: a failed message sits there for `delay_ms`, then the
/// broker hands it back. Every message in one retry queue MUST use the same
/// `delay_ms` — RabbitMQ expires messages only at the head of a queue, so a
/// long-TTL message would hold up shorter ones behind it.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub struct RetryConfig {
    pub exchange: &'static str,
    pub routing_key: &'static str,
    pub delay_ms: u64,
    /// Delayed retries before the message is dropped. Replaces the quorum
    /// queue's delivery limit, which stops counting once a message is
    /// republished.
    pub max_attempts: u32,
}

/// Queue configuration for a worker
#[derive(Clone)]
pub struct QueueConfig {
    pub queue_name: &'static str,
    pub exchange_name: &'static str,
    pub routing_key: &'static str,
    pub prefetch_count: u16,
    /// `None` redelivers transient failures immediately.
    pub retry: Option<RetryConfig>,
}

impl QueueConfig {
    /// Create a new QueueConfig with prefetch count resolved from environment.
    ///
    /// The prefetch count is determined by looking up an env var based on the queue name:
    /// `{QUEUE_NAME}_PREFETCH_COUNT` (e.g. `OBSERVATIONS_QUEUE_PREFETCH_COUNT`).
    /// Falls back to DEFAULT_PREFETCH_COUNT (128) if not set, or to the queue's own
    /// default ([`Self::with_default_prefetch_count`]).
    ///
    /// Note: the env var key is derived from the actual RabbitMQ queue name string
    /// (e.g. `signals_steps_queue` → `SIGNALS_STEPS_QUEUE_PREFETCH_COUNT`),
    /// which may differ from the Rust constant name.
    pub fn new(
        queue_name: &'static str,
        exchange_name: &'static str,
        routing_key: &'static str,
    ) -> Self {
        Self {
            queue_name,
            exchange_name,
            routing_key,
            prefetch_count: resolve_prefetch_count(queue_name, DEFAULT_PREFETCH_COUNT),
            retry: None,
        }
    }

    /// The prefetch count when the queue's env var is not set, for a queue that
    /// DEFAULT_PREFETCH_COUNT doesn't fit: message priority only orders what is
    /// still in the broker, and every buffered message takes the pod's memory.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub fn with_default_prefetch_count(mut self, default: u16) -> Self {
        self.prefetch_count = resolve_prefetch_count(self.queue_name, default);
        self
    }

    /// Route this queue's transient failures through a delay queue.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub fn with_retry(mut self, retry: RetryConfig) -> Self {
        self.retry = Some(retry);
        self
    }
}

fn prefetch_env_key(queue_name: &str) -> String {
    format!("{}_PREFETCH_COUNT", queue_name.to_uppercase())
}

fn resolve_prefetch_count(queue_name: &str, default: u16) -> u16 {
    crate::env::num_with_default(&prefetch_env_key(queue_name), default)
}

/// Worker type enumeration
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum WorkerType {
    SpansIndexer,
    Notifications,
    NotificationDeliveries,
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    Clustering,
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    SignalStep,
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    SignalAdmission,
    TraceImport,
    InputExtraction,
    UserTaskRegex,
    Logs,
    Reports,
    UserTemplateVersioning,
}

impl std::fmt::Display for WorkerType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkerType::SpansIndexer => write!(f, "spans_indexer"),
            WorkerType::Notifications => write!(f, "notifications"),
            WorkerType::NotificationDeliveries => write!(f, "notification_deliveries"),
            WorkerType::Clustering => write!(f, "clustering"),
            WorkerType::SignalStep => write!(f, "signal_step"),
            WorkerType::SignalAdmission => write!(f, "signal_admission"),
            WorkerType::TraceImport => write!(f, "trace_import"),
            WorkerType::InputExtraction => write!(f, "input_extraction"),
            WorkerType::UserTaskRegex => write!(f, "user_task_regex"),
            WorkerType::Logs => write!(f, "logs"),
            WorkerType::Reports => write!(f, "reports"),
            WorkerType::UserTemplateVersioning => write!(f, "user_template_versioning"),
        }
    }
}

/// What becomes of a delivery whose handler failed transiently.
#[derive(Debug, PartialEq, Eq)]
enum TransientOutcome {
    /// Waiting in the retry queue; the original delivery is finished with.
    Parked,
    /// Handed straight back to the broker, undelayed.
    RequeueNow,
    /// Retry budget spent — discarded.
    Drop,
}

/// Queue worker that processes messages until shutdown.
///
/// On `shutdown` it stops receiving but lets the message in progress finish and
/// be acked, so its side effects (a ClickHouse write, a Slack/email send) aren't
/// repeated by a redelivery.
pub struct QueueWorker<H: MessageHandler> {
    id: Uuid,
    worker_type: WorkerType,
    handler: H,
    queue: Arc<MessageQueue>,
    config: QueueConfig,
    shutdown: CancellationToken,
}

impl<H: MessageHandler> QueueWorker<H> {
    pub fn new(
        worker_type: WorkerType,
        handler: H,
        queue: Arc<MessageQueue>,
        config: QueueConfig,
        shutdown: CancellationToken,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            worker_type,
            handler,
            queue,
            config,
            shutdown,
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Main processing loop - runs until shutdown with internal retry
    pub async fn process(self: Arc<Self>) {
        while !self.shutdown.is_cancelled() {
            if let Err(e) = self.process_inner().await {
                log::error!(
                    "Worker {} ({:?}) failed: {:?}, reconnecting...",
                    self.id,
                    self.worker_type,
                    e
                );
            }
            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
        log::info!("Worker {} ({:?}) stopped", self.id, self.worker_type);
    }

    async fn process_inner(&self) -> anyhow::Result<()> {
        let mut receiver: MessageQueueReceiver = tokio::select! {
            _ = self.shutdown.cancelled() => return Ok(()),
            receiver = self.connect() => receiver?,
        };

        log::info!(
            "Worker {} ({:?}) connected and ready to process messages",
            self.id,
            self.worker_type
        );

        loop {
            // Only the wait for the NEXT delivery races shutdown; the handler and
            // ack below run outside the select, so a message in progress finishes.
            let delivery = tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => return Ok(()),
                delivery = receiver.receive() => match delivery {
                    Some(delivery) => delivery?,
                    None => return Ok(()),
                },
            };

            let acker = delivery.acker();
            let attempt = delivery.retry_attempt();
            // Read before `data()` consumes the delivery.
            let priority = delivery.priority();
            let reply_to = delivery.reply_to();
            let mut data = delivery.data();
            let result = self.process_message(&mut data, reply_to, attempt).await;

            match result {
                Ok(()) => acker.ack().await?,
                Err(e) if e.should_requeue() => {
                    match self.park_for_retry(&data, attempt, priority).await {
                        TransientOutcome::Parked => acker.ack().await?,
                        TransientOutcome::RequeueNow => acker.reject(true).await?,
                        TransientOutcome::Drop => acker.reject(false).await?,
                    }
                }
                Err(_) => acker.reject(false).await?,
            }
        }
    }

    /// Hold a transiently-failed message in the retry queue instead of having the
    /// broker redeliver it at once, so the dependency that failed gets time to
    /// recover. On a near-empty queue an immediate requeue comes straight back to
    /// the same worker, which burns the whole retry budget in seconds.
    ///
    /// Falls back to an immediate requeue when the queue has no retry target, or
    /// when parking the message fails — some transient causes ARE broker
    /// failures, and the in-memory transport cannot delay at all.
    ///
    /// `priority` is echoed from the delivery rather than recomputed, which is
    /// what keeps priority out of the `MessageHandler` API: only the publish site
    /// knows how to rank a payload, and the worker sees opaque bytes. The
    /// `RequeueNow` fallback below is the one path that cannot preserve it —
    /// quorum queues requeue returned messages in return order, ignoring
    /// priority — so a prioritized message that fails to park loses its rank for
    /// that one redelivery, and regains it on the next republish by the handler.
    async fn park_for_retry(
        &self,
        data: &[u8],
        attempt: u32,
        priority: Option<u8>,
    ) -> TransientOutcome {
        let Some(retry) = self.config.retry else {
            return TransientOutcome::RequeueNow;
        };

        if attempt >= retry.max_attempts {
            log::error!(
                "Worker {} ({:?}) dropping a message from '{}' after {} delayed retries",
                self.id,
                self.worker_type,
                self.config.queue_name,
                attempt,
            );
            // Deserialization already succeeded once for this message, or it
            // would have failed permanently instead of transiently.
            if let Ok(message) = parse_message::<H::Message>(data) {
                self.handler.on_retries_exhausted(message).await;
            }
            return TransientOutcome::Drop;
        }

        match self
            .queue
            .publish_retry(
                data,
                retry.exchange,
                retry.routing_key,
                retry.delay_ms,
                attempt + 1,
                priority,
            )
            .await
        {
            Ok(()) => TransientOutcome::Parked,
            Err(e) => {
                log::warn!(
                    "Worker {} ({:?}) could not park a failed message for retry, requeueing immediately: {:?}",
                    self.id,
                    self.worker_type,
                    e
                );
                TransientOutcome::RequeueNow
            }
        }
    }

    async fn connect(&self) -> anyhow::Result<MessageQueueReceiver> {
        let backoff = retry::bounded_delay(
            Duration::from_secs(1),
            *CONNECT_BACKOFF_MAX_INTERVAL,
            Duration::from_secs(300),
        );

        let queue = self.queue.clone();
        let queue_name = self.config.queue_name;
        let exchange = self.config.exchange_name;
        let routing_key = self.config.routing_key;
        let prefetch_count = self.config.prefetch_count;
        let worker_id = self.id;
        let worker_type = self.worker_type;

        (|| {
            let queue = queue.clone();

            async move {
                queue
                    .get_receiver(queue_name, exchange, routing_key, prefetch_count)
                    .await
            }
        })
        .retry(backoff)
        .notify(|e, _| {
            log::error!(
                "Worker {} ({:?}) failed to connect: {:?}",
                worker_id,
                worker_type,
                e
            )
        })
        .await
    }

    /// Leaves in `data` what a retry of the message must republish: the message as
    /// it came, or with its reply address ([`MessageHandler::adopt_reply_to`]).
    async fn process_message(
        &self,
        data: &mut Vec<u8>,
        reply_to: Option<ReplyTo>,
        attempt: u32,
    ) -> Result<(), HandlerError> {
        let mut message = parse_message::<H::Message>(data).map_err(|e| {
            log::error!(
                "Queue message deserialization failed. Worker type: {:?}. Worker id: {}. Error: {:?}",
                self.worker_type,
                self.id,
                e
            );
            // Malformed message - reject without requeue (it won't deserialize on retry)
            HandlerError::permanent(anyhow::anyhow!("Deserialization failed: {}", e))
        })?;

        if let Some(reply_to) = reply_to
            && let Some(with_reply_to) = self.handler.adopt_reply_to(&mut message, reply_to)
        {
            *data = with_reply_to;
        }
        if attempt > 0 {
            self.handler.note_retry(&mut message);
        }

        // Handle the message
        // On success: returns Ok(()) → caller will ack
        // On error: HandlerError contains requeue decision
        self.handler.handle(message).await.map_err(|e| {
            log::error!(
                "Worker {} ({:?}) handler failed: {}",
                self.id,
                self.worker_type,
                e
            );
            e
        })
    }
}

/// The decompressed body is freed on return, not held for as long as the handler runs.
fn parse_message<M: DeserializeOwned>(data: &[u8]) -> anyhow::Result<M> {
    let body = encoding::decode_detected(data)?;
    Ok(serde_json::from_slice(&body)?)
}

/// Worker pool - simple spawning and tracking
pub struct WorkerPool {
    queue: Arc<MessageQueue>,
    shutdown: CancellationToken,
    tasks: TaskTracker,
}

impl WorkerPool {
    /// Workers stop on `shutdown`; `tasks` is what `main` waits on so the process
    /// doesn't exit while one is still handling a message.
    pub fn new(queue: Arc<MessageQueue>, shutdown: CancellationToken, tasks: TaskTracker) -> Self {
        Self {
            queue,
            shutdown,
            tasks,
        }
    }

    /// Spawn N workers of a type.
    pub fn spawn<H, F>(
        &self,
        worker_type: WorkerType,
        count: usize,
        handler_factory: F,
        config: QueueConfig,
    ) where
        H: MessageHandler,
        F: Fn() -> H + Send + Sync + 'static,
    {
        log::info!(
            "Queue '{}' prefetch_count={} (override via {})",
            config.queue_name,
            config.prefetch_count,
            prefetch_env_key(config.queue_name),
        );

        for i in 0..count {
            let handler = handler_factory();
            let worker = Arc::new(QueueWorker::new(
                worker_type,
                handler,
                self.queue.clone(),
                config.clone(),
                self.shutdown.clone(),
            ));

            let worker_id = worker.id();

            log::info!(
                "Spawning worker {} ({:?}) instance {}",
                worker_id,
                worker_type,
                i
            );

            self.tasks.spawn(async move {
                worker.process().await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mq::tokio_mpsc::TokioMpscQueue;
    use serde::Deserialize;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TEST_QUEUE: &str = "test_queue";
    const TEST_EXCHANGE: &str = "test_exchange";
    const TEST_ROUTING_KEY: &str = "test_routing_key";
    const TEST_RETRY_EXCHANGE: &str = "test_retry_exchange";
    const TEST_RETRY_ROUTING_KEY: &str = "test_retry_routing_key";

    #[derive(Serialize, Deserialize)]
    struct TestMessage {
        id: u32,
    }

    #[derive(Default)]
    struct CountingHandler {
        written_off: AtomicUsize,
    }

    #[async_trait]
    impl MessageHandler for CountingHandler {
        type Message = TestMessage;

        async fn handle(&self, _message: Self::Message) -> Result<(), HandlerError> {
            Err(HandlerError::transient(anyhow::anyhow!("dependency down")))
        }

        async fn on_retries_exhausted(&self, _message: Self::Message) {
            self.written_off.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn worker(retry: Option<RetryConfig>) -> QueueWorker<CountingHandler> {
        let config = QueueConfig::new(TEST_QUEUE, TEST_EXCHANGE, TEST_ROUTING_KEY);
        let config = match retry {
            Some(retry) => config.with_retry(retry),
            None => config,
        };

        QueueWorker::new(
            WorkerType::Logs,
            CountingHandler::default(),
            Arc::new(MessageQueue::TokioMpsc(TokioMpscQueue::new())),
            config,
            CancellationToken::new(),
        )
    }

    fn retry_config(max_attempts: u32) -> RetryConfig {
        RetryConfig {
            exchange: TEST_RETRY_EXCHANGE,
            routing_key: TEST_RETRY_ROUTING_KEY,
            delay_ms: 30_000,
            max_attempts,
        }
    }

    fn payload() -> Vec<u8> {
        serde_json::to_vec(&TestMessage { id: 1 }).unwrap()
    }

    #[tokio::test]
    async fn a_queue_without_a_retry_target_requeues_immediately() {
        let worker = worker(None);

        assert_eq!(
            worker.park_for_retry(&payload(), 0, None).await,
            TransientOutcome::RequeueNow
        );
        assert_eq!(worker.handler.written_off.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_transport_that_cannot_delay_requeues_immediately() {
        // The in-memory transport has no TTL and no dead-lettering, so parking
        // must degrade to the pre-existing behavior rather than lose the message.
        let worker = worker(Some(retry_config(40)));

        assert_eq!(
            worker.park_for_retry(&payload(), 0, None).await,
            TransientOutcome::RequeueNow
        );
        assert_eq!(worker.handler.written_off.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_message_at_its_attempt_cap_is_dropped_and_written_off() {
        let worker = worker(Some(retry_config(3)));

        assert_eq!(
            worker.park_for_retry(&payload(), 3, None).await,
            TransientOutcome::Drop
        );
        assert_eq!(worker.handler.written_off.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_prioritized_message_at_its_cap_is_still_dropped() {
        // The attempt cap outranks the priority: a high-priority message that has
        // spent its budget must not keep coming back just because it sorts first.
        let worker = worker(Some(retry_config(3)));

        assert_eq!(
            worker.park_for_retry(&payload(), 3, Some(8)).await,
            TransientOutcome::Drop
        );
        assert_eq!(worker.handler.written_off.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn the_cap_is_only_reached_by_a_message_that_carries_the_attempt_count() {
        // A message one short of the cap still gets an attempt. It requeues here
        // only because the in-memory transport can't park it; what matters is
        // that the handler is not asked to write the run off.
        let worker = worker(Some(retry_config(3)));

        assert_eq!(
            worker.park_for_retry(&payload(), 2, None).await,
            TransientOutcome::RequeueNow
        );
        assert_eq!(worker.handler.written_off.load(Ordering::Relaxed), 0);
    }

    #[derive(Serialize, Deserialize)]
    struct RequestMessage {
        id: u32,
        #[serde(default)]
        reply_to: Option<ReplyTo>,
    }

    /// Keeps the reply address in its message, and fails.
    #[derive(Default)]
    struct AnsweringHandler {
        written_off: std::sync::Mutex<Vec<RequestMessage>>,
    }

    #[async_trait]
    impl MessageHandler for AnsweringHandler {
        type Message = RequestMessage;

        async fn handle(&self, message: Self::Message) -> Result<(), HandlerError> {
            assert!(message.reply_to.is_some(), "handled without the address");
            Err(HandlerError::transient(anyhow::anyhow!("dependency down")))
        }

        async fn on_retries_exhausted(&self, message: Self::Message) {
            self.written_off.lock().unwrap().push(message);
        }

        fn adopt_reply_to(
            &self,
            message: &mut Self::Message,
            reply_to: ReplyTo,
        ) -> Option<Vec<u8>> {
            message.reply_to = Some(reply_to);
            serde_json::to_vec(message).ok()
        }
    }

    fn reply_to() -> ReplyTo {
        ReplyTo {
            to: "requester".to_string(),
            correlation_id: "7".to_string(),
        }
    }

    #[tokio::test]
    async fn an_adopted_reply_address_is_in_what_a_retry_republishes() {
        let worker = QueueWorker::new(
            WorkerType::Logs,
            AnsweringHandler::default(),
            Arc::new(MessageQueue::TokioMpsc(TokioMpscQueue::new())),
            QueueConfig::new(TEST_QUEUE, TEST_EXCHANGE, TEST_ROUTING_KEY)
                .with_retry(retry_config(3)),
            CancellationToken::new(),
        );

        let mut data = payload();
        let result = worker.process_message(&mut data, Some(reply_to()), 0).await;
        assert!(result.is_err_and(|e| e.should_requeue()));
        let parked: RequestMessage = serde_json::from_slice(&data).unwrap();
        assert_eq!(parked.reply_to, Some(reply_to()));

        // The retry comes back without properties, and its address with it.
        let _ = worker.process_message(&mut data, None, 1).await;
        worker.park_for_retry(&data, 3, None).await;
        let written_off = worker.handler.written_off.lock().unwrap();
        assert_eq!(written_off[0].id, 1);
        assert_eq!(written_off[0].reply_to, Some(reply_to()));
    }

    /// What a retry republishes is `data`, so a body left as it came stays compressed.
    #[tokio::test]
    async fn a_compressed_message_is_handled_and_retried_as_it_came() {
        let worker = worker(Some(retry_config(3)));
        let compressed = encoding::compress(&payload()).unwrap();
        let mut data = compressed.clone();

        let result = worker.process_message(&mut data, None, 0).await;
        assert!(result.is_err_and(|e| e.should_requeue()));
        assert_eq!(data, compressed);

        assert_eq!(
            worker.park_for_retry(&data, 3, None).await,
            TransientOutcome::Drop
        );
        assert_eq!(worker.handler.written_off.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_corrupt_compressed_message_is_rejected_for_good() {
        let worker = worker(Some(retry_config(3)));
        let mut data = encoding::compress(&payload()).unwrap();
        data.pop();

        let result = worker.process_message(&mut data, None, 0).await;
        assert!(result.is_err_and(|e| !e.should_requeue()));
    }

    #[derive(Serialize, Deserialize)]
    struct RetryableMessage {
        #[serde(default)]
        retried: bool,
    }

    /// Records whether each message it was handed is a retry.
    #[derive(Default)]
    struct RetryAwareHandler {
        handled: std::sync::Mutex<Vec<bool>>,
    }

    #[async_trait]
    impl MessageHandler for RetryAwareHandler {
        type Message = RetryableMessage;

        async fn handle(&self, message: Self::Message) -> Result<(), HandlerError> {
            self.handled.lock().unwrap().push(message.retried);
            Ok(())
        }

        fn note_retry(&self, message: &mut Self::Message) {
            message.retried = true;
        }
    }

    #[tokio::test]
    async fn a_handler_is_told_of_a_retry_and_the_payload_is_left_as_it_came() {
        let worker = QueueWorker::new(
            WorkerType::Logs,
            RetryAwareHandler::default(),
            Arc::new(MessageQueue::TokioMpsc(TokioMpscQueue::new())),
            QueueConfig::new(TEST_QUEUE, TEST_EXCHANGE, TEST_ROUTING_KEY),
            CancellationToken::new(),
        );
        let payload = serde_json::to_vec(&RetryableMessage { retried: false }).unwrap();
        let mut data = payload.clone();
        for attempt in 0..3 {
            worker
                .process_message(&mut data, None, attempt)
                .await
                .unwrap();
        }
        assert_eq!(*worker.handler.handled.lock().unwrap(), [false, true, true]);
        assert_eq!(data, payload);
    }

    #[tokio::test]
    async fn a_handler_that_keeps_no_address_retries_the_message_as_it_came() {
        let worker = worker(Some(retry_config(3)));
        let mut data = payload();
        let _ = worker.process_message(&mut data, Some(reply_to()), 0).await;
        assert_eq!(data, payload());
    }

    #[test]
    fn a_queues_own_prefetch_default_replaces_the_shared_one() {
        let config = QueueConfig::new(TEST_QUEUE, TEST_EXCHANGE, TEST_ROUTING_KEY);
        assert_eq!(config.prefetch_count, DEFAULT_PREFETCH_COUNT);
        assert_eq!(config.with_default_prefetch_count(1).prefetch_count, 1);
    }

    /// Handles slowly, so shutdown can land while a message is in progress.
    struct SlowHandler {
        started: Arc<tokio::sync::Notify>,
        handled: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl MessageHandler for SlowHandler {
        type Message = TestMessage;

        async fn handle(&self, _message: Self::Message) -> Result<(), HandlerError> {
            self.started.notify_one();
            tokio::time::sleep(Duration::from_millis(200)).await;
            self.handled.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// Shutdown must not cut a message short (its side effects would repeat on
    /// redelivery), and must stop the worker taking new messages.
    #[tokio::test]
    async fn shutdown_finishes_the_message_in_progress_then_stops() {
        let queue = TokioMpscQueue::new();
        queue.register_queue(TEST_EXCHANGE, TEST_ROUTING_KEY);
        let queue = Arc::new(MessageQueue::TokioMpsc(queue));
        let started = Arc::new(tokio::sync::Notify::new());
        let handled = Arc::new(AtomicUsize::new(0));
        let shutdown = CancellationToken::new();
        let worker = Arc::new(QueueWorker::new(
            WorkerType::Logs,
            SlowHandler {
                started: started.clone(),
                handled: handled.clone(),
            },
            queue.clone(),
            QueueConfig::new(TEST_QUEUE, TEST_EXCHANGE, TEST_ROUTING_KEY),
            shutdown.clone(),
        ));
        let running = tokio::spawn(worker.process());

        // The receiver registers asynchronously; retry until the publish lands.
        while queue
            .publish(&payload(), TEST_EXCHANGE, TEST_ROUTING_KEY, None)
            .await
            .is_err()
        {
            tokio::task::yield_now().await;
        }
        started.notified().await;

        shutdown.cancel();
        queue
            .publish(&payload(), TEST_EXCHANGE, TEST_ROUTING_KEY, None)
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("worker must stop after shutdown")
            .unwrap();
        assert_eq!(
            handled.load(Ordering::SeqCst),
            1,
            "the message in progress completes; the one sent after shutdown is not taken"
        );
    }
}
