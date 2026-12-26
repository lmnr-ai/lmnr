//! Where every converted trace enters Laminar: the normal ingestion producer,
//! so imported spans get the same parsing, dedup, cost and usage accounting
//! as live ones.

use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{IMPORT_ID_ATTRIBUTE, trace::ImportedTrace};
use crate::{
    api::v1::traces::RabbitMqSpanMessage,
    cache::Cache,
    db::{DB, spans::Span},
    env,
    mq::{MessageQueue, stream::StreamPublisher, utils::mq_max_payload},
    opentelemetry_proto::opentelemetry_proto_common_v1::{
        AnyValue, KeyValue, any_value::Value as ProtoValue,
    },
    traces::{dedup::shared::SharedWireSize, producer::publish_span_messages},
};

#[derive(Clone)]
pub struct IngestContext {
    pub db: Arc<DB>,
    pub cache: Arc<Cache>,
    pub queue: Arc<MessageQueue>,
    pub spans_stream_publisher: Option<Arc<StreamPublisher>>,
}

pub struct WrittenTrace {
    /// Spans handed to ingestion; the trace is complete once ClickHouse has
    /// this many.
    pub span_count: usize,
    pub start_time: DateTime<Utc>,
}

/// Publishes a converted trace to ingestion, stamped with the import's id.
/// A trace larger than one queue message goes out in several, so a failure
/// part-way can leave part of it ingested.
pub async fn write_trace(
    ctx: &IngestContext,
    project_id: Uuid,
    import_id: Uuid,
    trace: &ImportedTrace,
) -> Result<WrittenTrace> {
    let start_time = trace.start_time().context("Trace has no spans")?;
    let messages: Vec<RabbitMqSpanMessage> = trace
        .to_proto_spans()
        .into_iter()
        .map(|mut proto| {
            proto.attributes.push(import_marker(import_id));
            Span::from_otel_span(proto, project_id)
        })
        .filter(Span::should_save)
        .map(|span| RabbitMqSpanMessage {
            span,
            ..Default::default()
        })
        .collect();
    if messages.is_empty() {
        bail!("Trace has no spans to store");
    }
    let span_count = messages.len();

    for batch in batches(messages, mq_max_payload() / 4 * 3) {
        let rejected = publish_span_messages(
            batch,
            project_id,
            ctx.queue.clone(),
            ctx.db.clone(),
            ctx.cache.clone(),
            ctx.spans_stream_publisher.clone(),
        )
        .await?;
        if rejected > 0 {
            bail!("A span is larger than the ingestion queue accepts");
        }
    }

    Ok(WrittenTrace {
        span_count,
        start_time,
    })
}

/// A write that stopped part-way.
#[derive(thiserror::Error, Debug)]
#[error("{source}")]
pub struct WriteError {
    /// Whether any span may have been ingested before the failure. Without one
    /// the trace can safely be written again.
    pub partly_stored: bool,
    source: anyhow::Error,
}

/// [`write_trace`] for a converter that shares content between spans: they are
/// consumed a batch at a time, and a batch counts shared content once, as the
/// queue message will carry it. Returns the number of spans written.
pub async fn write_spans(
    ctx: &IngestContext,
    project_id: Uuid,
    import_id: Uuid,
    spans: impl Iterator<Item = RabbitMqSpanMessage>,
) -> Result<usize, WriteError> {
    let messages = spans
        .filter(|message| message.span.should_save())
        .map(|mut message| {
            message.span.attributes.raw_attributes.insert(
                IMPORT_ID_ATTRIBUTE.to_string(),
                Value::String(import_id.to_string()),
            );
            message
        });
    // Every batch repeats the history before it, so a smaller budget would send
    // more bytes, not fewer. Not `mq_max_payload`: a batch is in memory at once.
    let budget = env::mq::MAX_PAYLOAD.get() / 4 * 3;
    publish_batches(batches(messages, budget), |batch| {
        publish_span_messages(
            batch,
            project_id,
            ctx.queue.clone(),
            ctx.db.clone(),
            ctx.cache.clone(),
            ctx.spans_stream_publisher.clone(),
        )
    })
    .await
}

/// Publishes the batches in order. The budget they were cut by is an estimate
/// (it leaves out what the producer adds, like agent-version line hashes), so a
/// batch the queue finds too large goes out in halves. `publish` returns how
/// many spans it rejected for size: all of the batch or none.
async fn publish_batches<F>(
    batches: impl Iterator<Item = Vec<RabbitMqSpanMessage>>,
    publish: impl Fn(Vec<RabbitMqSpanMessage>) -> F,
) -> Result<usize, WriteError>
where
    F: Future<Output = Result<usize>>,
{
    let mut written = 0;
    for batch in batches {
        // The next to publish is last.
        let mut parts = vec![batch];
        while let Some(mut part) = parts.pop() {
            let len = part.len();
            let source = match publish(part.clone()).await {
                Ok(0) => {
                    written += len;
                    continue;
                }
                Ok(_) if len > 1 => {
                    let second_half = part.split_off(len / 2);
                    parts.extend([second_half, part]);
                    continue;
                }
                Ok(_) => anyhow!("A span is larger than the ingestion queue accepts"),
                Err(e) => e,
            };
            return Err(WriteError {
                partly_stored: written > 0,
                source,
            });
        }
    }
    Ok(written)
}

fn import_marker(import_id: Uuid) -> KeyValue {
    KeyValue {
        key: IMPORT_ID_ATTRIBUTE.to_string(),
        value: Some(AnyValue {
            value: Some(ProtoValue::StringValue(import_id.to_string())),
        }),
    }
}

/// Groups messages so each batch serializes under `budget` bytes; the
/// headroom left below the queue's limit covers the dedup verdicts the
/// producer adds. A message over budget on its own goes alone, and the
/// producer rejects it if it is over the queue's limit too. Lazy: takes one
/// message more than the batch it returns.
fn batches(
    messages: impl IntoIterator<Item = RabbitMqSpanMessage>,
    budget: usize,
) -> impl Iterator<Item = Vec<RabbitMqSpanMessage>> {
    let mut messages = messages.into_iter();
    // The message that didn't fit the previous batch.
    let mut held: Option<RabbitMqSpanMessage> = None;
    std::iter::from_fn(move || {
        let mut batch = Vec::new();
        let mut batch_bytes = 0;
        let mut shared = SharedWireSize::default();
        while let Some(message) = held.take().or_else(|| messages.next()) {
            batch_bytes += serde_json::to_vec(&message).map_or(0, |v| v.len());
            batch_bytes += shared.add(&message.shared);
            if !batch.is_empty() && batch_bytes > budget {
                held = Some(message);
                break;
            }
            batch.push(message);
        }
        (!batch.is_empty()).then_some(batch)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::json;

    use super::*;
    use crate::{
        cache::in_memory::InMemoryCache,
        trace_imports::atif::convert::{ConvertOptions, convert_trajectory},
        traces::producer::dedup_contents,
    };

    fn message(name_len: usize) -> RabbitMqSpanMessage {
        RabbitMqSpanMessage {
            span: Span {
                name: "x".repeat(name_len),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn size(name_len: usize) -> usize {
        serde_json::to_vec(&message(name_len)).unwrap().len()
    }

    #[test]
    fn splits_at_the_budget() {
        let budget = size(100) * 2;
        let sizes: Vec<usize> = batches(vec![message(100); 5], budget)
            .map(|batch| batch.len())
            .collect();
        assert_eq!(sizes, vec![2, 2, 1]);
    }

    #[test]
    fn an_oversized_message_goes_alone() {
        let budget = size(100) * 2;
        let sizes: Vec<usize> = batches(vec![message(100), message(10_000), message(100)], budget)
            .map(|batch| batch.len())
            .collect();
        assert_eq!(sizes, vec![1, 1, 1]);
    }

    #[test]
    fn batches_take_messages_as_they_are_needed() {
        let taken = std::cell::Cell::new(0);
        let messages = (0..5).map(|_| {
            taken.set(taken.get() + 1);
            message(100)
        });
        let mut batches = batches(messages, size(100) * 2);
        assert_eq!(batches.next().unwrap().len(), 2);
        assert_eq!(taken.get(), 3);
        assert_eq!(batches.map(|batch| batch.len()).sum::<usize>(), 3);
    }

    /// `calls` model calls over one growing history of ~3 KB messages.
    fn long_trajectory(calls: usize) -> Vec<RabbitMqSpanMessage> {
        let text = "a line of \"quoted\" text\n".repeat(120);
        let mut steps = vec![json!({"source": "user", "message": "task"})];
        for i in 0..calls {
            steps.push(json!({
                "source": "agent",
                "message": format!("{i} {text}"),
                "tool_calls": [{"tool_call_id": "c", "function_name": "f", "arguments": {}}],
                "observation": {"results": [
                    {"source_call_id": "c", "content": format!("result {i} {text}")},
                ]},
            }));
        }
        let trajectory = json!({
            "schema_version": "ATIF-v1.8",
            "agent": {"name": "bot", "version": "1"},
            "steps": steps,
        });
        convert_trajectory(
            &trajectory,
            &ConvertOptions {
                project_id: Uuid::nil(),
                trace_id: Uuid::from_u128(7),
                received_at: Utc::now(),
            },
        )
        .spans()
        .collect()
    }

    async fn wire_bytes(mut batch: Vec<RabbitMqSpanMessage>) -> usize {
        let cache = Cache::InMemory(InMemoryCache::new(None));
        dedup_contents(&mut batch, &cache).await;
        serde_json::to_vec(&batch).unwrap().len()
    }

    /// Shared history counts once per batch, so batches fill the budget with
    /// what goes on the wire, and never pass it.
    #[tokio::test]
    async fn batches_are_cut_by_their_size_on_the_wire() {
        let spans = long_trajectory(100);
        let count = spans.len();
        let whole = wire_bytes(spans.clone()).await;

        let one: Vec<_> = batches(spans.clone(), whole * 2).collect();
        assert_eq!(one.len(), 1);

        let budget = whole * 3 / 4;
        let mut written = 0;
        let mut sizes = Vec::new();
        for batch in batches(spans, budget) {
            written += batch.len();
            sizes.push(wire_bytes(batch).await);
        }
        assert_eq!(written, count);
        assert!(sizes.iter().all(|size| *size <= budget), "{sizes:?}");
        assert!(sizes.len() <= 4, "{sizes:?} for {whole} in all");
    }

    #[tokio::test]
    async fn a_batch_the_queue_finds_too_large_goes_out_in_halves_in_order() {
        let names = |batch: &[RabbitMqSpanMessage]| -> Vec<usize> {
            batch.iter().map(|m| m.span.name.len()).collect()
        };
        let published = RefCell::new(Vec::new());
        let publish = |limit: usize| {
            let published = &published;
            move |batch: Vec<RabbitMqSpanMessage>| async move {
                if batch.len() > limit {
                    return Ok(batch.len());
                }
                published.borrow_mut().extend(names(&batch));
                Ok(0)
            }
        };
        let batch: Vec<_> = (1..=7).map(message).collect();
        let written = publish_batches([batch.clone()].into_iter(), publish(2)).await;
        assert_eq!(written.unwrap(), 7);
        assert_eq!(published.take(), [1, 2, 3, 4, 5, 6, 7]);

        // A single span over the limit can't be cut.
        let error = publish_batches([batch].into_iter(), publish(0)).await;
        assert!(!error.unwrap_err().partly_stored);
    }
}
