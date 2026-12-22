//! Request/reply over RabbitMQ's direct reply-to (`amq.rabbitmq.reply-to`):
//! publish a request to a queue and wait for the consumer's reply, with no
//! reply queue.
//!
//! Replies only reach the channel that consumes `amq.rabbitmq.reply-to`, and
//! only for messages published on that same channel, so each process keeps one
//! channel for both. When it dies (or the connection is replaced), the
//! requests waiting on it fail at once and the next request opens a new one.

use std::{sync::Arc, time::Duration};

use dashmap::DashMap;
use futures_util::StreamExt;
use lapin::{
    BasicProperties, Channel, Consumer,
    options::{BasicConsumeOptions, BasicPublishOptions, ConfirmSelectOptions},
    types::{FieldTable, ShortString},
};
use tokio::{
    sync::{Mutex, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Generation, ResilientRabbitConnection};

const REPLY_TO: &str = "amq.rabbitmq.reply-to";
const CHANNEL_SETUP_TIMEOUT: Duration = Duration::from_secs(10);
/// Publishing is retried on a fresh channel this many times.
const PUBLISH_ATTEMPTS: usize = 3;

/// One process's reply channel and the requests waiting on it.
struct ReplyChannel {
    generation: u64,
    channel: Channel,
    pending: DashMap<String, oneshot::Sender<Vec<u8>>>,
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

/// A request's place in its channel's pending map, removed however it ends.
struct PendingReply {
    channel: Arc<ReplyChannel>,
    correlation_id: String,
}

impl Drop for PendingReply {
    fn drop(&mut self) {
        self.channel.pending.remove(&self.correlation_id);
    }
}

/// A request published over direct reply-to whose reply has not come yet. Dropping it stops
/// waiting; a reply that comes later is discarded.
pub struct PendingRequest {
    pending: PendingReply,
    reply: oneshot::Receiver<Vec<u8>>,
}

impl PendingRequest {
    /// The reply's body. Errors when the reply channel closes first.
    pub async fn reply(self) -> anyhow::Result<Vec<u8>> {
        let Self { pending, reply } = self;
        let reply = reply.await;
        drop(pending);
        reply.map_err(|_| anyhow::anyhow!("the reply channel closed before the reply arrived"))
    }
}

pub(super) struct DirectReplyTo {
    connection: Arc<ResilientRabbitConnection>,
    reply_channel: Mutex<Option<Arc<ReplyChannel>>>,
}

impl DirectReplyTo {
    pub(super) fn new(connection: Arc<ResilientRabbitConnection>) -> Self {
        Self {
            connection,
            reply_channel: Mutex::new(None),
        }
    }

    /// Publishes `payload` to `queue` through the default exchange and returns
    /// the reply's body. The message expires at `deadline`, but the wait has no
    /// limit of its own: the caller bounds the whole request, since opening the
    /// reply channel (behind its lock) and the broker's confirm can stall too.
    pub(super) async fn request(
        &self,
        queue: &str,
        payload: &[u8],
        priority: u8,
        deadline: Instant,
    ) -> anyhow::Result<Vec<u8>> {
        let (pending, reply) = self
            .publish(queue, payload, priority, Some(deadline))
            .await?;
        PendingRequest { pending, reply }.reply().await
    }

    /// Publishes `payload` like [`Self::request`] and returns once the broker has confirmed it,
    /// so a caller can have many requests waiting at once. The message never expires: its
    /// consumer must take every request, stale or not.
    pub(super) async fn send(
        &self,
        queue: &str,
        payload: &[u8],
        priority: u8,
    ) -> anyhow::Result<PendingRequest> {
        let (pending, reply) = self.publish(queue, payload, priority, None).await?;
        Ok(PendingRequest { pending, reply })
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
            .map_err(|_| anyhow::anyhow!("timed out opening the reply channel"))??;
        let (reply_channel, consumer) = opened;
        tokio::spawn(read_replies(
            reply_channel.clone(),
            consumer,
            generation.clone(),
        ));
        *slot = Some(reply_channel.clone());
        Ok(reply_channel)
    }

    /// Publishes the request, expiring at `expires` if set, and registers for its reply.
    async fn publish(
        &self,
        queue: &str,
        payload: &[u8],
        priority: u8,
        expires: Option<Instant>,
    ) -> anyhow::Result<(PendingReply, oneshot::Receiver<Vec<u8>>)> {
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
                last_error = anyhow::anyhow!("the reply channel closed");
                continue;
            }
            let mut properties = BasicProperties::default()
                .with_delivery_mode(2)
                .with_priority(priority)
                .with_reply_to(ShortString::from(REPLY_TO))
                .with_correlation_id(ShortString::from(correlation_id));
            if let Some(expires) = expires {
                let ttl = expires
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1));
                properties =
                    properties.with_expiration(ShortString::from(ttl.as_millis().to_string()));
            }
            let confirmed = async {
                let confirm = channel
                    .channel
                    .basic_publish(
                        "".into(),
                        queue.into(),
                        BasicPublishOptions::default(),
                        payload,
                        properties,
                    )
                    .await?
                    .await?;
                anyhow::ensure!(!confirm.is_nack(), "the broker nacked the request");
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

/// Hands each reply to the request waiting for it, until the channel or its
/// connection goes away; then fails every request still waiting.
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
                log::warn!("RabbitMQ reply channel failed: {e}");
                break;
            }
            None => break,
        };
        let Some(correlation_id) = delivery.properties.correlation_id().as_ref() else {
            continue;
        };
        // Absent when the request already gave up.
        if let Some((_, sender)) = reply_channel.pending.remove(correlation_id.as_str()) {
            let _ = sender.send(delivery.data);
        }
    }
    reply_channel.closed.cancel();
    reply_channel.pending.clear();
}
