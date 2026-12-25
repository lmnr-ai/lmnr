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
    traces::producer::publish_span_messages,
};

/// Most a batch of [`write_spans`] holds, whatever the queue accepts: each is in
/// memory at once.
const MAX_LAZY_BATCH_BYTES: usize = 16 * 1024 * 1024;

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

/// [`write_trace`] for a converter that builds spans one by one: they are
/// consumed a batch at a time, so a trace whose LLM spans repeat the whole
/// history doesn't have to fit in memory. Returns the number of spans written.
pub async fn write_spans(
    ctx: &IngestContext,
    project_id: Uuid,
    import_id: Uuid,
    spans: impl Iterator<Item = Span>,
) -> Result<usize, WriteError> {
    let messages = spans.filter(Span::should_save).map(|mut span| {
        span.attributes.raw_attributes.insert(
            IMPORT_ID_ATTRIBUTE.to_string(),
            Value::String(import_id.to_string()),
        );
        RabbitMqSpanMessage {
            span,
            ..Default::default()
        }
    });
    // More headroom than `write_trace`: these spans are mostly LLM inputs, which
    // the producer turns into hashes plus content escaped once more.
    let budget = (mq_max_payload() / 4).min(MAX_LAZY_BATCH_BYTES);
    let mut written = 0;
    for batch in batches(messages, budget) {
        let batch_len = batch.len();
        let published = publish_span_messages(
            batch,
            project_id,
            ctx.queue.clone(),
            ctx.db.clone(),
            ctx.cache.clone(),
            ctx.spans_stream_publisher.clone(),
        )
        .await;
        let source = match published {
            Ok(0) => {
                written += batch_len;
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
    let mut held: Option<(RabbitMqSpanMessage, usize)> = None;
    std::iter::from_fn(move || {
        let mut batch = Vec::new();
        let mut batch_bytes = 0;
        while let Some((message, bytes)) = held.take().or_else(|| {
            let message = messages.next()?;
            let bytes = serde_json::to_vec(&message).map_or(0, |v| v.len());
            Some((message, bytes))
        }) {
            if !batch.is_empty() && batch_bytes + bytes > budget {
                held = Some((message, bytes));
                break;
            }
            batch_bytes += bytes;
            batch.push(message);
        }
        (!batch.is_empty()).then_some(batch)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
