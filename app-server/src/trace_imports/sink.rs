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
    mq::{MessageQueue, stream::StreamPublisher, utils::mq_max_payload},
    opentelemetry_proto::opentelemetry_proto_common_v1::{
        AnyValue, KeyValue, any_value::Value as ProtoValue,
    },
    traces::producer::{SpanMessageBatch, publish_span_messages},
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

/// [`write_trace`] for a converter that builds spans one by one. Spans are
/// consumed lazily and share their content within a message, so a trace whose
/// LLM spans repeat the whole history neither has to fit in memory nor goes
/// over the queue several times. Returns the number of spans written.
pub async fn write_spans(
    ctx: &IngestContext,
    project_id: Uuid,
    import_id: Uuid,
    spans: impl Iterator<Item = Span> + Clone,
) -> Result<usize, WriteError> {
    let mut written = 0;
    let mut spans = spans.filter(Span::should_save);
    loop {
        let mut batch = SpanMessageBatch::across_spans(project_id, &ctx.db, &ctx.cache);
        fill_batch(&mut batch, &mut spans, import_id, mq_max_payload()).await;
        let batch_len = batch.messages().len();
        if batch_len == 0 {
            return Ok(written);
        }
        let published = batch
            .publish(
                ctx.queue.clone(),
                ctx.db.clone(),
                ctx.cache.clone(),
                ctx.spans_stream_publisher.clone(),
            )
            .await;
        let error = match published {
            Ok(0) => {
                written += batch_len;
                continue;
            }
            Ok(_) => anyhow!("A span is larger than the ingestion queue accepts"),
            Err(e) => e,
        };
        return Err(WriteError {
            partly_stored: written > 0,
            source: error,
        });
    }
}

/// Moves spans into an empty batch until it holds half of `max_payload`. A span
/// that would take it to the limit stays in `spans`: it has to be deduped again
/// for the next message, since content claimed in this one isn't stored yet.
/// Only a span too large on its own makes a batch the producer rejects.
async fn fill_batch(
    batch: &mut SpanMessageBatch<'_>,
    spans: &mut (impl Iterator<Item = Span> + Clone),
    import_id: Uuid,
    max_payload: usize,
) {
    // The size of the JSON array: its brackets, and a comma between spans.
    let mut batch_bytes = 1;
    while batch_bytes < max_payload / 2 {
        let before = spans.clone();
        let Some(mut span) = spans.next() else {
            return;
        };
        span.attributes.raw_attributes.insert(
            IMPORT_ID_ATTRIBUTE.to_string(),
            Value::String(import_id.to_string()),
        );
        batch
            .push(RabbitMqSpanMessage {
                span,
                ..Default::default()
            })
            .await;
        batch_bytes +=
            serde_json::to_vec(&batch.messages().last()).map_or(0, |bytes| bytes.len()) + 1;
        if batch_bytes >= max_payload && batch.messages().len() > 1 {
            batch.pop();
            *spans = before;
            return;
        }
    }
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
/// producer rejects it.
fn batches(messages: Vec<RabbitMqSpanMessage>, budget: usize) -> Vec<Vec<RabbitMqSpanMessage>> {
    let mut batches: Vec<Vec<RabbitMqSpanMessage>> = Vec::new();
    let mut current: Vec<RabbitMqSpanMessage> = Vec::new();
    let mut current_bytes = 0;
    for message in messages {
        let bytes = serde_json::to_vec(&message).map(|v| v.len()).unwrap_or(0);
        if !current.is_empty() && current_bytes + bytes > budget {
            batches.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current_bytes += bytes;
        current.push(message);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;
    use sqlx::postgres::PgPoolOptions;

    use super::*;
    use crate::{
        cache::in_memory::InMemoryCache,
        trace_imports::atif::convert::{ConvertOptions, convert_trajectory},
    };

    const MAX_PAYLOAD: usize = 20_000;

    /// Publish-ready batches of a trajectory with one model call per output
    /// length, and its spans' ids in order.
    async fn filled(output_lens: &[usize]) -> (Vec<Vec<RabbitMqSpanMessage>>, Vec<Uuid>) {
        // Never connected.
        let db = DB {
            pool: PgPoolOptions::new()
                .acquire_timeout(Duration::from_millis(100))
                .connect_lazy("postgres://127.0.0.1:1/unused")
                .unwrap(),
        };
        let cache = Cache::InMemory(InMemoryCache::new(None));
        let mut steps = vec![json!({"source": "user", "message": "Go."})];
        steps.extend(output_lens.iter().enumerate().map(|(i, len)| {
            // Costs given, so usage never looks up prices.
            json!({
                "source": "agent",
                "message": format!("{i}{}", "x".repeat(*len)),
                "metrics": {"prompt_tokens": 1, "completion_tokens": 1, "cost_usd": 0.01}
            })
        }));
        let converted = convert_trajectory(
            &json!({"agent": {"name": "a", "model_name": "openai/gpt-4o"}, "steps": steps}),
            &ConvertOptions {
                project_id: Uuid::from_u128(1),
                trace_id: Uuid::from_u128(2),
                received_at: Utc::now(),
            },
        );
        let ids = converted.spans().map(|span| span.span_id).collect();

        let mut spans = converted.spans();
        let mut batches = Vec::new();
        loop {
            let mut batch = SpanMessageBatch::across_spans(Uuid::from_u128(1), &db, &cache);
            fill_batch(&mut batch, &mut spans, Uuid::nil(), MAX_PAYLOAD).await;
            if batch.messages().is_empty() {
                return (batches, ids);
            }
            batches.push(batch.messages().to_vec());
        }
    }

    fn wire_size(batch: &[RabbitMqSpanMessage]) -> usize {
        serde_json::to_vec(batch).unwrap().len()
    }

    fn span_ids(batches: &[Vec<RabbitMqSpanMessage>]) -> Vec<Uuid> {
        batches.iter().flatten().map(|m| m.span.span_id).collect()
    }

    #[tokio::test]
    async fn a_span_that_would_overflow_a_batch_starts_the_next() {
        let (batches, ids) = filled(&[5_000, 12_500, 100]).await;

        assert_eq!(span_ids(&batches), ids);
        assert!(batches.iter().all(|batch| wire_size(batch) < MAX_PAYLOAD));
        // Closed below the half it aims for: the next span didn't fit.
        assert!(wire_size(&batches[0]) < MAX_PAYLOAD / 2);
        // Nothing is stored yet, so each message must carry all its content.
        for batch in &batches {
            let dedups = || {
                batch
                    .iter()
                    .flat_map(|m| [&m.input_dedup, &m.output_dedup])
                    .flatten()
            };
            let carried: Vec<_> = dedups()
                .flat_map(|dedup| dedup.contents.keys().map(|i| dedup.hashes[*i as usize]))
                .collect();
            assert!(
                dedups()
                    .flat_map(|dedup| &dedup.hashes)
                    .all(|hash| carried.contains(hash))
            );
        }
    }

    #[tokio::test]
    async fn a_span_over_the_limit_goes_alone() {
        let (batches, ids) = filled(&[100, 30_000, 100]).await;

        assert_eq!(span_ids(&batches), ids);
        let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
        // The root and the first call; the long call; the last one, whose
        // history repeats it.
        assert_eq!(sizes, vec![2, 1, 1]);
    }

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
            .iter()
            .map(Vec::len)
            .collect();
        assert_eq!(sizes, vec![2, 2, 1]);
    }

    #[test]
    fn an_oversized_message_goes_alone() {
        let budget = size(100) * 2;
        let sizes: Vec<usize> = batches(vec![message(100), message(10_000), message(100)], budget)
            .iter()
            .map(Vec::len)
            .collect();
        assert_eq!(sizes, vec![1, 1, 1]);
    }
}
