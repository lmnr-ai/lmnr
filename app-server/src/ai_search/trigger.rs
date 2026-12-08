//! When a trace is embedded: the project's trace-end trigger
//! (`projects.settings.traceEndTrigger`), the same shape signals use. It is
//! decided from one span batch, so a trace is embedded once per batch that
//! fires it. Spans that end after the trigger are not in the vector; the
//! "spans after trace end" trace health check reports them.

use std::{collections::HashMap, sync::Arc};

use uuid::Uuid;

use super::{EMBEDDINGS_ENABLED, TraceEmbeddingMessage, publish_traces};
use crate::{
    cache::Cache,
    ch::traces::TraceAggregation,
    db::{DB, spans::Span},
    mq::MessageQueue,
    signals::service::Trigger,
    utils::limits::get_workspace_info_for_project_id,
};

pub fn fires(trigger: &Trigger, aggregation: &TraceAggregation, spans: &[Span]) -> bool {
    match trigger {
        // `top_span_id` is set only by the batch that carried the root span.
        Trigger::RootSpanFinished => aggregation.top_span_id.is_some(),
        Trigger::SpanName { span_names } => spans.iter().any(|span| {
            span.trace_id == aggregation.trace_id
                && span_names
                    .iter()
                    .any(|name| !name.is_empty() && *name == span.name)
        }),
    }
}

/// Queue every trace of the batch whose trigger fired. Best effort: a failed
/// lookup or publish leaves the trace for a backfill and never fails the batch.
pub async fn publish_finished_traces(
    aggregations: &[TraceAggregation],
    spans: &[Span],
    db: Arc<DB>,
    cache: Arc<Cache>,
    queue: &MessageQueue,
) {
    if !*EMBEDDINGS_ENABLED || aggregations.is_empty() {
        return;
    }
    let mut triggers: HashMap<Uuid, Trigger> = HashMap::new();
    let mut finished = Vec::new();
    for aggregation in aggregations {
        let project_id = aggregation.project_id;
        if !triggers.contains_key(&project_id) {
            let trigger = match get_workspace_info_for_project_id(
                db.clone(),
                cache.clone(),
                project_id,
            )
            .await
            {
                Ok(info) => info
                    .map(|info| info.settings.trace_end_trigger)
                    .unwrap_or_default(),
                Err(e) => {
                    log::error!("AI search: lookup project[{project_id}] settings: {e:?}");
                    continue;
                }
            };
            triggers.insert(project_id, trigger);
        }
        if fires(&triggers[&project_id], aggregation, spans) {
            finished.push(TraceEmbeddingMessage {
                project_id,
                trace_id: aggregation.trace_id,
            });
        }
    }
    if let Err(e) = publish_traces(finished, queue).await {
        log::error!("Failed to publish traces for embedding: {:?}", e);
    }
}
