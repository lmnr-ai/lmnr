//! Consumer-side second look at the producer's verdicts, right before a flush.
//!
//! The producer reads the seen-marks when a batch arrives, but an earlier batch
//! of the same conversation stamps them only once its own flush is durable.
//! Batches that arrive in between all ship, and would all bill, store and index,
//! the same content. By the time the consumer gets to them the marks are
//! usually there: one stream partition flushes in order, and a mark is only
//! ever written after its content.

use std::collections::HashSet;

use super::{
    ContentHash, fields_by_content_time, messages::MessageDedup, span_group_id, storage_seen_key,
    tools::ToolDedup, trace_new_key,
};
use crate::{
    cache::{Cache, CacheTrait},
    db::spans::Span,
};

const LOOKUP_BATCH_SIZE: usize = 1000;

/// Drops from the verdicts what was stamped since the producer looked, then
/// leaves each trace-new content to the span of the flush where it appeared
/// first. Storage misses repeated within the flush stay:
/// [`super::SharedContentBatch`] collapses them and needs every occurrence to
/// find the earliest. Every slice is aligned with `spans`.
pub async fn recheck_verdicts(
    spans: &[Span],
    inputs: &mut [Option<MessageDedup>],
    outputs: &mut [Option<MessageDedup>],
    tools: &mut [Option<ToolDedup>],
    cache: &Cache,
) {
    let mut pending: HashSet<String> = HashSet::new();
    for (i, span) in spans.iter().enumerate() {
        for dedup in [&inputs[i], &outputs[i]].into_iter().flatten() {
            pending.extend(pending_keys(span, dedup));
        }
        if let Some(tool) = &tools[i]
            && tool.content.is_some()
        {
            pending.insert(storage_seen_key(
                span.project_id,
                &span_group_id(span),
                &tool.hash,
            ));
        }
    }
    let stamped = stamped_keys(pending, cache).await;

    let mut claimed: HashSet<String> = HashSet::new();
    for field in fields_by_content_time(spans.iter()) {
        let span = &spans[field.span_idx];
        let dedup = if field.is_output {
            &mut outputs[field.span_idx]
        } else {
            &mut inputs[field.span_idx]
        };
        if let Some(dedup) = dedup {
            keep_unstamped(span, dedup, &stamped, &mut claimed);
        }
    }
    for (span, tool) in spans.iter().zip(tools) {
        if let Some(tool) = tool {
            let key = storage_seen_key(span.project_id, &span_group_id(span), &tool.hash);
            if stamped.contains(&key) {
                tool.content = None;
            }
        }
    }
}

fn pending_keys(span: &Span, dedup: &MessageDedup) -> Vec<String> {
    let group_id = span_group_id(span);
    let storage = hashes_at(dedup, &dedup.storage_miss_indices)
        .map(|hash| storage_seen_key(span.project_id, &group_id, hash));
    let trace_new = hashes_at(dedup, &dedup.trace_new_indices)
        .map(|hash| trace_new_key(span.project_id, span.trace_id, hash));
    storage.chain(trace_new).collect()
}

fn hashes_at<'a>(
    dedup: &'a MessageDedup,
    positions: &'a [u16],
) -> impl Iterator<Item = &'a ContentHash> {
    positions
        .iter()
        .filter_map(|&pos| dedup.hashes.get(pos as usize))
}

/// `claimed` holds the trace-new keys that already have their span. Only a span
/// that ships the content and gets stored may claim one, or no span would
/// record the first occurrence.
fn keep_unstamped(
    span: &Span,
    dedup: &mut MessageDedup,
    stamped: &HashSet<String>,
    claimed: &mut HashSet<String>,
) {
    let MessageDedup {
        hashes,
        trace_new_indices,
        storage_miss_indices,
        contents,
        ..
    } = dedup;
    let group_id = span_group_id(span);
    let recorded = span.should_record_to_clickhouse();

    storage_miss_indices.retain(|&pos| {
        hashes.get(pos as usize).is_some_and(|hash| {
            !stamped.contains(&storage_seen_key(span.project_id, &group_id, hash))
        })
    });
    trace_new_indices.retain(|&pos| {
        let Some(hash) = hashes.get(pos as usize) else {
            return false;
        };
        let key = trace_new_key(span.project_id, span.trace_id, hash);
        if stamped.contains(&key) || claimed.contains(&key) {
            return false;
        }
        if recorded && contents.contains_key(&pos) {
            claimed.insert(key);
        }
        true
    });

    let kept: HashSet<u16> = storage_miss_indices
        .iter()
        .chain(trace_new_indices.iter())
        .copied()
        .collect();
    contents.retain(|pos, _| kept.contains(pos));
}

/// A Redis error reads as "unstamped", like on the producer: the cost is a
/// redundant insert, never a missing row.
async fn stamped_keys(keys: HashSet<String>, cache: &Cache) -> HashSet<String> {
    let keys: Vec<String> = keys.into_iter().collect();
    let mut stamped = HashSet::new();
    for chunk in keys.chunks(LOOKUP_BATCH_SIZE) {
        let lookup: Vec<&str> = chunk.iter().map(String::as_str).collect();
        let Ok(found) = cache.batch_exists(&lookup).await else {
            continue;
        };
        stamped.extend(
            chunk
                .iter()
                .zip(found)
                .filter(|(_, found)| *found)
                .map(|(key, _)| key.clone()),
        );
    }
    stamped
}
