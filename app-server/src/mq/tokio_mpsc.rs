use super::{
    MessageQueueAcker, MessageQueueDelivery, MessageQueueDeliveryTrait, MessageQueueReceiver,
    MessageQueueReceiverTrait, MessageQueueTrait,
};
use dashmap::DashMap;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::{
    Mutex,
    mpsc::{self, Receiver, Sender},
};

const CHANNEL_CAPACITY: usize = 100;

pub struct TokioMpscReceiver {
    receiver: Receiver<Vec<u8>>,
    delivery_counter: AtomicU64,
}

pub struct TokioMpscDelivery {
    data: Vec<u8>,
    delivery_tag: u64,
}

impl MessageQueueDeliveryTrait for TokioMpscDelivery {
    fn acker(&self) -> MessageQueueAcker {
        MessageQueueAcker::TokioMpscAcker
    }

    fn data(self) -> Vec<u8> {
        self.data
    }

    fn delivery_tag(&self) -> u64 {
        self.delivery_tag
    }

    fn retry_attempt(&self) -> u32 {
        0
    }

    /// An mpsc channel has no ordering to influence, so nothing is ever stamped.
    fn priority(&self) -> Option<u8> {
        None
    }
}

impl MessageQueueReceiverTrait for TokioMpscReceiver {
    async fn receive(&mut self) -> Option<anyhow::Result<MessageQueueDelivery>> {
        let payload = self.receiver.recv().await;
        match payload {
            Some(payload) => {
                let delivery_tag = self.delivery_counter.fetch_add(1, Ordering::Relaxed);
                Some(Ok(TokioMpscDelivery {
                    data: payload,
                    delivery_tag,
                }
                .into()))
            }
            None => None,
        }
    }
}

pub struct TokioMpscQueue {
    senders: DashMap<String, Arc<Mutex<Vec<Sender<Vec<u8>>>>>>,
    capacities: DashMap<String, usize>,
}

impl TokioMpscQueue {
    pub fn new() -> Self {
        Self {
            senders: DashMap::new(),
            capacities: DashMap::new(),
        }
    }

    fn key(&self, exchange: &str, routing_key: &str) -> String {
        format!("{}:-:{}", exchange, routing_key)
    }

    pub fn register_queue(&self, exchange: &str, routing_key: &str) {
        let key = self.key(exchange, routing_key);
        self.senders.entry(key).or_default();
    }

    /// A queue whose consumers publish to it themselves needs room for all
    /// they publish: a consumer waiting on its own full channel never frees it.
    pub fn register_queue_with_capacity(&self, exchange: &str, routing_key: &str, capacity: usize) {
        self.capacities
            .insert(self.key(exchange, routing_key), capacity);
        self.register_queue(exchange, routing_key);
    }

    /// TTL and priority are both ignored here (local dev only): an mpsc channel
    /// has no expiry and no ordering to influence.
    async fn send(&self, message: &[u8], exchange: &str, routing_key: &str) -> anyhow::Result<()> {
        let key = self.key(exchange, routing_key);

        let Some(senders) = self.senders.get(&key) else {
            return Err(anyhow::anyhow!(
                "Queue mapping for exchange `{}` and routing key `{}` not found",
                exchange,
                routing_key
            ));
        };

        if senders.lock().await.is_empty() {
            return Err(anyhow::anyhow!(
                "No queues exist for exchange `{}` and routing key `{}`",
                exchange,
                routing_key
            ));
        }

        // naive iteration to choose the least busy queue
        let mut max_index = 0;
        let mut max_capacity = 0;
        for (index, sender) in senders.lock().await.iter().enumerate() {
            if sender.capacity() > max_capacity {
                max_capacity = sender.capacity();
                max_index = index;
            }
        }

        senders.lock().await[max_index]
            .send(message.to_vec())
            .await?;

        Ok(())
    }
}

impl MessageQueueTrait for TokioMpscQueue {
    async fn publish(
        &self,
        message: &[u8],
        exchange: &str,
        routing_key: &str,
        _ttl_ms: Option<u64>,
    ) -> anyhow::Result<()> {
        self.send(message, exchange, routing_key).await
    }

    async fn publish_with_priority(
        &self,
        message: &[u8],
        exchange: &str,
        routing_key: &str,
        _ttl_ms: Option<u64>,
        _priority: u8,
    ) -> anyhow::Result<()> {
        self.send(message, exchange, routing_key).await
    }

    /// Unsupported: the in-memory queue has neither TTL nor dead-lettering, so a
    /// message parked here would be delivered immediately or not at all. Callers
    /// fall back to an immediate requeue on this error.
    async fn publish_retry(
        &self,
        _message: &[u8],
        _exchange: &str,
        _routing_key: &str,
        _ttl_ms: u64,
        _attempt: u32,
        _priority: Option<u8>,
    ) -> anyhow::Result<()> {
        Err(anyhow::anyhow!(
            "In-memory queue cannot delay retries (no TTL, no dead-lettering)"
        ))
    }

    async fn get_receiver(
        &self,
        _queue_name: &str,
        exchange: &str,
        routing_key: &str,
        _prefetch_count: u16,
    ) -> anyhow::Result<MessageQueueReceiver> {
        let key = self.key(exchange, routing_key);

        let capacity = self
            .capacities
            .get(&key)
            .map_or(CHANNEL_CAPACITY, |capacity| (*capacity).max(1));
        let (sender, receiver) = mpsc::channel(capacity);
        let tokio_mpsc_receiver = TokioMpscReceiver {
            receiver,
            delivery_counter: AtomicU64::new(0),
        };

        self.senders
            .entry(key)
            .or_default()
            .lock()
            .await
            .push(sender);

        Ok(tokio_mpsc_receiver.into())
    }

    fn is_healthy(&self) -> bool {
        // In-memory queue is always healthy
        true
    }
}
