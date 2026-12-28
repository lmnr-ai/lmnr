//! Reconnect and request/reply scenarios against a real broker. Run with `--ignored` against a broker at
//! `RABBITMQ_TEST_URL` (default `amqp://guest:guest@localhost:5672/%2f`),
//! the reconnect ones with `rabbitmqctl` on `PATH` or at `RABBITMQCTL` (and `RABBITMQ_NODENAME` set
//! when the broker doesn't run under the default node name).

use std::{
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use lapin::{
    ExchangeKind,
    options::{ExchangeDeclareOptions, QueueDeclareOptions, QueueDeleteOptions},
    types::AMQPValue,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{
    mq::{MessageQueue, MessageQueueDeliveryTrait, encoding},
    worker::{HandlerError, MessageHandler, QueueConfig, QueueWorker, RetryConfig, WorkerType},
};

const EXCHANGE: &str = "lmnr_test_reconnect_exchange";
const QUEUE: &str = "lmnr_test_reconnect_queue";
const ROUTING_KEY: &str = "lmnr_test_reconnect";

// The tests run in parallel and one deletes its queue, so each owns a queue.
const RETIRE_EXCHANGE: &str = "lmnr_test_retire_exchange";
const RETIRE_QUEUE: &str = "lmnr_test_retire_queue";

const REQUEST_EXCHANGE: &str = "lmnr_test_request_exchange";
const REQUEST_QUEUE: &str = "lmnr_test_request_queue";
const REQUEST_RETRY_EXCHANGE: &str = "lmnr_test_request_retry_exchange";
const REQUEST_RETRY_QUEUE: &str = "lmnr_test_request_retry_queue";

fn declare(channel: &Channel) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(declare_queue(channel, EXCHANGE, QUEUE))
}

fn declare_retire(channel: &Channel) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(declare_queue(channel, RETIRE_EXCHANGE, RETIRE_QUEUE))
}

/// A queue whose failed messages wait in a retry queue that dead-letters them back.
fn declare_request(channel: &Channel) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(async move {
        declare_queue(channel, REQUEST_EXCHANGE, REQUEST_QUEUE).await?;
        let mut args = FieldTable::default();
        args.insert(
            "x-dead-letter-exchange".into(),
            AMQPValue::LongString(REQUEST_EXCHANGE.into()),
        );
        args.insert(
            "x-dead-letter-routing-key".into(),
            AMQPValue::LongString(ROUTING_KEY.into()),
        );
        declare_queue_with(channel, REQUEST_RETRY_EXCHANGE, REQUEST_RETRY_QUEUE, args).await?;
        channel
            .queue_bind(
                REQUEST_RETRY_QUEUE.into(),
                REQUEST_RETRY_EXCHANGE.into(),
                ROUTING_KEY.into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;
        Ok(())
    })
}

async fn declare_queue(channel: &Channel, exchange: &str, queue: &str) -> anyhow::Result<()> {
    declare_queue_with(channel, exchange, queue, FieldTable::default()).await
}

async fn declare_queue_with(
    channel: &Channel,
    exchange: &str,
    queue: &str,
    mut args: FieldTable,
) -> anyhow::Result<()> {
    {
        channel
            .exchange_declare(
                exchange.into(),
                ExchangeKind::Fanout,
                ExchangeDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await?;
        args.insert(
            "x-queue-type".into(),
            AMQPValue::LongString("quorum".into()),
        );
        channel
            .queue_declare(
                queue.into(),
                QueueDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                args,
            )
            .await?;
        Ok(())
    }
}

fn rabbitmqctl(args: &[&str]) {
    let ctl = std::env::var("RABBITMQCTL").unwrap_or("rabbitmqctl".to_string());
    let status = Command::new(ctl)
        .args(args)
        .status()
        .expect("run rabbitmqctl");
    assert!(status.success(), "rabbitmqctl {args:?} failed");
}

async fn receive_one(receiver: &mut MessageQueueReceiver) -> Vec<u8> {
    let delivery = tokio::time::timeout(Duration::from_secs(30), receiver.receive())
        .await
        .expect("no delivery within 30s")
        .expect("consumer ended")
        .expect("delivery error");
    delivery.acker().ack().await.unwrap();
    delivery.data()
}

async fn wait_for_generation(connection: &ResilientRabbitConnection, id: u64) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !(connection.current().id >= id && connection.is_connected()) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("connection was not replaced within 60s");
}

fn test_uri() -> String {
    std::env::var("RABBITMQ_TEST_URL")
        .unwrap_or("amqp://guest:guest@localhost:5672/%2f".to_string())
}

/// Drops every broker-side connection AND deletes the queue, then checks that
/// both connections are replaced, the topology is redeclared on the new
/// publisher connection, the binding is redone on the new consumer one, and
/// messages flow again.
#[tokio::test]
#[ignore]
async fn consumers_and_publishers_survive_a_dropped_connection() {
    let uri = test_uri();
    let publisher =
        ResilientRabbitConnection::connect(uri.clone(), "test-publisher", Some(declare))
            .await
            .unwrap();
    let consumer = ResilientRabbitConnection::connect(uri, "test-consumer", None)
        .await
        .unwrap();
    let queue: MessageQueue =
        RabbitMQ::new(Arc::clone(&publisher), Some(Arc::clone(&consumer)), 4).into();

    let mut receiver = queue
        .get_receiver(QUEUE, EXCHANGE, ROUTING_KEY, 10)
        .await
        .unwrap();
    queue
        .publish(b"before", EXCHANGE, ROUTING_KEY, None)
        .await
        .unwrap();
    assert_eq!(receive_one(&mut receiver).await, b"before");

    // A broker that lost its definitions, then lost every connection.
    rabbitmqctl(&["delete_queue", QUEUE]);
    rabbitmqctl(&["close_all_connections", "test"]);

    // Without lapin's recovery the consumer must END, not idle forever.
    let ended = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match receiver.receive().await {
                Some(Ok(_)) => continue,
                Some(Err(_)) | None => break,
            }
        }
    })
    .await;
    assert!(
        ended.is_ok(),
        "the old consumer never surfaced the dead connection"
    );

    wait_for_generation(&publisher, 1).await;
    wait_for_generation(&consumer, 1).await;

    let mut receiver = queue
        .get_receiver(QUEUE, EXCHANGE, ROUTING_KEY, 10)
        .await
        .unwrap();
    queue
        .publish(b"after", EXCHANGE, ROUTING_KEY, None)
        .await
        .unwrap();
    assert_eq!(receive_one(&mut receiver).await, b"after");
    assert!(queue.is_healthy());

    rabbitmqctl(&["delete_queue", QUEUE]);
}

/// Condemns a consumer connection that is still healthy, the way repeated setup
/// timeouts do. Its receiver must end through the generation's retirement, not
/// through lapin: after a client-side `connection.close`, lapin only ends a
/// consumer's stream once the broker answers `close-ok`, which a wedged broker
/// may never do.
#[tokio::test]
#[ignore]
async fn a_condemned_connection_retires_its_consumers() {
    let uri = test_uri();
    let publisher =
        ResilientRabbitConnection::connect(uri.clone(), "test-publisher", Some(declare_retire))
            .await
            .unwrap();
    let consumer = ResilientRabbitConnection::connect(uri, "test-consumer", None)
        .await
        .unwrap();
    let queue: MessageQueue =
        RabbitMQ::new(Arc::clone(&publisher), Some(Arc::clone(&consumer)), 4).into();

    let mut receiver = queue
        .get_receiver(RETIRE_QUEUE, RETIRE_EXCHANGE, ROUTING_KEY, 10)
        .await
        .unwrap();

    let generation = consumer.current();
    for _ in 0..crate::env::mq::SETUP_TIMEOUTS_BEFORE_RECONNECT.get().max(1) {
        consumer.record_setup_timeout(&generation);
    }

    let ended = tokio::time::timeout(Duration::from_secs(30), receiver.receive())
        .await
        .expect("the condemned connection's receiver never ended");
    let error = match ended {
        Some(Err(error)) => error.to_string(),
        Some(Ok(_)) => panic!("got a delivery instead of the retirement"),
        None => panic!("the stream ended through lapin, not through retirement"),
    };
    assert!(error.contains("was replaced"), "unexpected error: {error}");

    wait_for_generation(&consumer, 1).await;
    let mut receiver = queue
        .get_receiver(RETIRE_QUEUE, RETIRE_EXCHANGE, ROUTING_KEY, 10)
        .await
        .unwrap();
    queue
        .publish(b"after", RETIRE_EXCHANGE, ROUTING_KEY, None)
        .await
        .unwrap();
    assert_eq!(receive_one(&mut receiver).await, b"after");

    rabbitmqctl(&["delete_queue", RETIRE_QUEUE]);
}

#[derive(Debug, Serialize, Deserialize)]
struct Request {
    body: String,
    #[serde(default)]
    reply_to: Option<ReplyTo>,
}

/// Fails each request's first delivery, then answers with its body.
struct FailsFirst {
    queue: Arc<MessageQueue>,
    failed: Mutex<Vec<String>>,
    answered: Arc<AtomicUsize>,
}

#[async_trait]
impl MessageHandler for FailsFirst {
    type Message = Request;

    async fn handle(&self, message: Request) -> Result<(), HandlerError> {
        {
            let mut failed = self.failed.lock().unwrap();
            if !failed.contains(&message.body) {
                failed.push(message.body);
                return Err(HandlerError::transient(anyhow::anyhow!("try again")));
            }
        }
        let reply_to = message.reply_to.expect("the retry kept the address");
        self.queue
            .publish_reply(message.body.as_bytes(), &reply_to)
            .await
            .map_err(HandlerError::permanent)?;
        self.answered.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn adopt_reply_to(&self, message: &mut Request, reply_to: ReplyTo) -> Option<Vec<u8>> {
        message.reply_to = Some(reply_to);
        encoding::compress(&serde_json::to_vec(message).ok()?).ok()
    }
}

/// A request's reply address survives a delayed retry: the parked message is a republish
/// without the request's properties, so its body must carry the address. The requests are
/// plain and the retries compressed, so one queue carries both.
#[tokio::test]
#[ignore]
async fn a_request_is_answered_after_a_delayed_retry() {
    let uri = test_uri();
    let publisher =
        ResilientRabbitConnection::connect(uri.clone(), "test-requester", Some(declare_request))
            .await
            .unwrap();
    let consumer = ResilientRabbitConnection::connect(uri.clone(), "test-answerer", None)
        .await
        .unwrap();
    let requester = RabbitMQ::new(Arc::clone(&publisher), None, 4);
    // Its own publisher connection, so replies cross the broker like in production.
    let answers = ResilientRabbitConnection::connect(uri, "test-answers", None)
        .await
        .unwrap();
    let queue: Arc<MessageQueue> =
        Arc::new(RabbitMQ::new(answers, Some(Arc::clone(&consumer)), 4).into());

    let shutdown = CancellationToken::new();
    let answered = Arc::new(AtomicUsize::new(0));
    let worker = Arc::new(QueueWorker::new(
        WorkerType::Logs,
        FailsFirst {
            queue: queue.clone(),
            failed: Mutex::default(),
            answered: answered.clone(),
        },
        queue,
        QueueConfig::new(REQUEST_QUEUE, REQUEST_EXCHANGE, ROUTING_KEY).with_retry(RetryConfig {
            exchange: REQUEST_RETRY_EXCHANGE,
            routing_key: ROUTING_KEY,
            delay_ms: 200,
            max_attempts: 3,
        }),
        shutdown.clone(),
    ));
    let worker = tokio::spawn(worker.process());

    let send = async |body: &str| {
        let request = serde_json::to_vec(&serde_json::json!({ "body": body })).unwrap();
        requester
            .send_request(REQUEST_QUEUE, &request, 4)
            .await
            .unwrap()
    };
    // Two at once: replies are matched on the correlation id, so swapped ones would show.
    let (first, second) = (send("first").await, send("second").await);
    // Nobody waits for this one; its reply must not be an error to the worker.
    drop(send("gone").await);

    let replies = tokio::time::timeout(Duration::from_secs(30), async {
        (second.reply().await.unwrap(), first.reply().await.unwrap())
    })
    .await
    .expect("no reply within 30s");
    assert_eq!(replies, (b"second".to_vec(), b"first".to_vec()));
    tokio::time::timeout(Duration::from_secs(30), async {
        while answered.load(Ordering::Relaxed) < 3 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the abandoned request was not handled");

    shutdown.cancel();
    worker.await.unwrap();
    let channel = publisher
        .current()
        .connection
        .create_channel()
        .await
        .unwrap();
    for queue in [REQUEST_QUEUE, REQUEST_RETRY_QUEUE] {
        channel
            .queue_delete(queue.into(), QueueDeleteOptions::default())
            .await
            .unwrap();
    }
}
