//! Consumer side: rows for the per-trace tables from one span batch, built from
//! the producer's verdicts next to the legacy `spans` / `unique_content` rows.

use std::collections::{BTreeMap, HashSet};

use anyhow::Result;
use uuid::Uuid;

use super::first_inputs::{self, Claims, FirstInputCandidate};
use crate::{
    cache::Cache,
    ch::{
        ClickhouseTrait, spans::CHSpan, trace_content::CHTraceContent, trace_spans::CHTraceSpan,
        unique_content::CHUniqueContent, utils::chrono_to_nanoseconds,
    },
    db::{projects::PiiMode, spans::Span},
    pii_redactor::{PiiOutcome, PiiRedactorClient, ProjectModes, redact_spans_in_place},
    traces::dedup::{
        ContentHash, SeenMarks, SharedContentBatch, messages::MessageDedup, span_group_id,
        tools::ToolDedup,
    },
};

/// One recordable span with the producer's verdicts for it.
pub struct SpanVerdicts<'a> {
    pub span: &'a Span,
    pub input: Option<&'a MessageDedup>,
    pub output: Option<&'a MessageDedup>,
    pub tools: Option<&'a ToolDedup>,
}

impl SpanVerdicts<'_> {
    /// Every verdict went through the `co:` axis. A producer with the flag
    /// still off leaves the owner fields empty, so the span's hashes would
    /// reference `trace_content` rows nobody writes.
    fn owners_checked(&self) -> bool {
        [self.input, self.output]
            .into_iter()
            .flatten()
            .all(|dedup| dedup.owners_checked)
            && self.tools.is_none_or(|tools| tools.owners_checked)
    }
}

#[derive(PartialEq, Eq, Hash)]
struct ContentKey {
    project_id: Uuid,
    trace_id: Uuid,
    hash: ContentHash,
}

/// `trace_content` rows for one flush, one per `(project, owner trace, hash)`:
/// the owner-miss positions of every verdict. Content that is also a
/// `unique_content` row in this flush copies that row's redacted bytes, so
/// both tables store the same text and masks.
#[derive(Default)]
pub struct TraceContentBatch {
    rows: Vec<CHTraceContent>,
    /// The span group each row's `co:` stamp is keyed by.
    groups: Vec<String>,
    /// The `SharedContentBatch` row holding the same content, if any.
    shared_rows: Vec<Option<usize>>,
    keys: HashSet<ContentKey>,
    /// Rows whose redaction failed: inserted unchecked, never stamped, so the
    /// next occurrence ships the content again.
    failed: HashSet<usize>,
}

impl TraceContentBatch {
    pub fn build(spans: &[SpanVerdicts<'_>], shared: &SharedContentBatch) -> Self {
        let mut batch = Self::default();
        for verdicts in spans.iter().filter(|verdicts| verdicts.owners_checked()) {
            let span = verdicts.span;
            let group_id = span_group_id(span);
            let start_time = chrono_to_nanoseconds(span.start_time);
            for dedup in [verdicts.input, verdicts.output].into_iter().flatten() {
                // Bounds-checked like `MessageBatch::build`: a malformed
                // verdict skips its bad entries.
                for pos in &dedup.owner_miss_indices {
                    let (Some(hash), Some(content)) =
                        (dedup.hashes.get(*pos as usize), dedup.contents.get(pos))
                    else {
                        continue;
                    };
                    batch.insert(span, &group_id, start_time, *hash, content, shared);
                }
            }
            if let Some(tools) = verdicts.tools
                && tools.owner_miss
                && let Some(content) = &tools.content
            {
                batch.insert(span, &group_id, start_time, tools.hash, content, shared);
            }
        }
        batch
    }

    fn insert(
        &mut self,
        span: &Span,
        group_id: &str,
        start_time: i64,
        hash: ContentHash,
        content: &str,
        shared: &SharedContentBatch,
    ) {
        let key = ContentKey {
            project_id: span.project_id,
            trace_id: span.trace_id,
            hash,
        };
        if !self.keys.insert(key) {
            return;
        }
        self.rows.push(CHTraceContent {
            project_id: span.project_id,
            trace_id: span.trace_id,
            content_hash: hash,
            start_time,
            content: content.to_string(),
            content_masks: Vec::new(),
            pii_checked: false,
            encoding: 0,
        });
        self.groups.push(group_id.to_string());
        self.shared_rows
            .push(shared.position(span.project_id, group_id, &hash));
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[CHTraceContent] {
        &self.rows
    }

    pub fn into_rows(self) -> Vec<CHTraceContent> {
        self.rows
    }

    /// Applies the redaction the shared rows already got, and redacts the rows
    /// with no shared counterpart in one more redactor call. Without a
    /// redactor, rows stay unchecked, as `unique_content` rows do.
    pub async fn redact(
        &mut self,
        shared: &SharedContentBatch,
        shared_outcome: &PiiOutcome,
        redactor: Option<&PiiRedactorClient>,
        modes: &ProjectModes,
    ) {
        let mut own: Vec<usize> = Vec::new();
        for (idx, row) in self.rows.iter_mut().enumerate() {
            if modes.get(&row.project_id) == PiiMode::Off {
                continue;
            }
            match self.shared_rows[idx] {
                Some(shared_idx) => {
                    if shared_outcome.shared_row_failed(shared_idx) {
                        self.failed.insert(idx);
                        continue;
                    }
                    let source = &shared.rows()[shared_idx];
                    row.content = source.content.clone();
                    row.content_masks = source.content_masks.clone();
                    row.pii_checked = source.pii_checked;
                }
                None => own.push(idx),
            }
        }
        let Some(redactor) = redactor else {
            return;
        };
        if own.is_empty() {
            return;
        }

        let mut scratch: Vec<CHUniqueContent> = own
            .iter()
            .map(|&idx| {
                let row = &self.rows[idx];
                CHUniqueContent::new(
                    row.project_id,
                    String::new(),
                    row.content_hash,
                    row.content.clone(),
                )
            })
            .collect();
        let outcome =
            redact_spans_in_place(redactor, &mut [], &mut scratch, &mut [], &mut [], modes).await;
        for (scratch_idx, (&idx, redacted)) in own.iter().zip(scratch).enumerate() {
            if outcome.shared_row_failed(scratch_idx) {
                self.failed.insert(idx);
                continue;
            }
            let row = &mut self.rows[idx];
            row.content = redacted.content;
            row.content_masks = redacted.content_masks;
            row.pii_checked = redacted.pii_checked;
        }
    }

    /// `co:` stamps for every row except failed redactions.
    pub fn owner_marks(&self, marks: &mut SeenMarks) {
        for (idx, (row, group_id)) in self.rows.iter().zip(&self.groups).enumerate() {
            if !self.failed.contains(&idx) {
                marks.content_owner(row.project_id, group_id, &row.content_hash, row.trace_id);
            }
        }
    }
}

/// Hashes the span references from an earlier trace's `trace_content`.
pub fn foreign_refs(verdicts: &SpanVerdicts<'_>) -> Vec<(ContentHash, Uuid)> {
    let mut refs: BTreeMap<ContentHash, Uuid> = BTreeMap::new();
    for dedup in [verdicts.input, verdicts.output].into_iter().flatten() {
        for (pos, owner) in &dedup.foreign_owners {
            if let Some(hash) = dedup.hashes.get(*pos as usize) {
                refs.insert(*hash, *owner);
            }
        }
    }
    if let Some(tools) = verdicts.tools
        && let Some(owner) = tools.foreign_owner
    {
        refs.insert(tools.hash, owner);
    }
    refs.into_iter().collect()
}

/// `trace_spans` rows, aligned with `ch_spans` (one per recordable span).
pub fn trace_span_rows(ch_spans: &[CHSpan], spans: &[SpanVerdicts<'_>]) -> Vec<CHTraceSpan> {
    ch_spans
        .iter()
        .zip(spans)
        .filter(|(_, verdicts)| verdicts.owners_checked())
        .map(|(ch_span, verdicts)| {
            CHTraceSpan::from_ch_span(ch_span, verdicts.span, foreign_refs(verdicts))
        })
        .collect()
}

/// `trace_first_inputs` rows for the batch's LLM spans that start a
/// conversation, after the Redis claim.
pub async fn first_input_rows(spans: &[SpanVerdicts<'_>], cache: &Cache) -> Claims {
    let candidates: Vec<FirstInputCandidate> = spans
        .iter()
        .filter(|verdicts| verdicts.owners_checked())
        .filter_map(|verdicts| {
            let scope_key = verdicts.input?.scope_key?;
            Some(FirstInputCandidate {
                project_id: verdicts.span.project_id,
                trace_id: verdicts.span.trace_id,
                scope_key,
                span_id: verdicts.span.span_id,
                start_time_ns: chrono_to_nanoseconds(verdicts.span.start_time),
            })
        })
        .collect();
    if candidates.is_empty() {
        return Claims::default();
    }
    first_inputs::claim(cache, first_inputs::earliest(candidates)).await
}

/// Everything one flush writes to the per-trace tables.
#[derive(Default)]
pub struct TraceTableRows {
    pub content: Vec<CHTraceContent>,
    pub spans: Vec<CHTraceSpan>,
    pub first_inputs: Claims,
}

impl TraceTableRows {
    /// Content before the spans that reference it, first inputs last. Each
    /// table deduplicates by key, so a redelivered batch is harmless.
    pub async fn insert(&self, ch: &impl ClickhouseTrait) -> Result<()> {
        if !self.content.is_empty() {
            ch.insert_batch(&self.content, None).await?;
        }
        if !self.spans.is_empty() {
            ch.insert_batch(&self.spans, None).await?;
        }
        if !self.first_inputs.rows.is_empty() {
            ch.insert_batch(&self.first_inputs.rows, None).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::{
        db::spans::SpanType,
        traces::{dedup::content_hash, spans::SpanUsage},
    };

    fn llm_span(trace_id: Uuid) -> Span {
        Span {
            span_type: SpanType::LLM,
            project_id: Uuid::nil(),
            trace_id,
            ..Default::default()
        }
    }

    fn verdict(messages: &[serde_json::Value], owner_miss: &[u16]) -> MessageDedup {
        MessageDedup {
            hashes: messages.iter().map(content_hash).collect(),
            contents: owner_miss
                .iter()
                .map(|&pos| (pos, messages[pos as usize].to_string()))
                .collect(),
            owner_miss_indices: owner_miss.to_vec(),
            owners_checked: true,
            ..Default::default()
        }
    }

    #[test]
    fn owner_misses_become_one_row_per_trace_and_hash() {
        let trace_id = Uuid::new_v4();
        let span = llm_span(trace_id);
        let messages = [json!({"role": "user", "content": "hi"})];
        let input = verdict(&messages, &[0]);
        // The span's output repeats the input message: still one row.
        let output = verdict(&messages, &[0]);
        let spans = [SpanVerdicts {
            span: &span,
            input: Some(&input),
            output: Some(&output),
            tools: None,
        }];
        let batch = TraceContentBatch::build(&spans, &SharedContentBatch::default());
        assert_eq!(batch.rows().len(), 1);
        assert_eq!(batch.rows()[0].trace_id, trace_id);

        let mut marks = SeenMarks::default();
        batch.owner_marks(&mut marks);
        assert!(!marks.is_empty());
    }

    #[test]
    fn spans_whose_producer_skipped_owners_stay_out() {
        let span = llm_span(Uuid::new_v4());
        let messages = [json!({"role": "user", "content": "hi"})];
        let input = MessageDedup {
            owners_checked: false,
            ..verdict(&messages, &[])
        };
        let spans = [SpanVerdicts {
            span: &span,
            input: Some(&input),
            output: None,
            tools: None,
        }];
        let ch_spans = [CHSpan::from_db_span(
            &span,
            &SpanUsage::default(),
            span.project_id,
        )];
        assert!(trace_span_rows(&ch_spans, &spans).is_empty());
        assert!(
            TraceContentBatch::build(&spans, &SharedContentBatch::default())
                .rows()
                .is_empty()
        );
    }

    #[test]
    fn foreign_owners_become_refs_by_hash() {
        let owner = Uuid::new_v4();
        let span = llm_span(Uuid::new_v4());
        let messages = [
            json!({"role": "user", "content": "hi"}),
            json!({"role": "user", "content": "again"}),
        ];
        let input = MessageDedup {
            foreign_owners: BTreeMap::from([(1, owner)]),
            ..verdict(&messages, &[])
        };
        let tools = ToolDedup {
            hash: [9; 32],
            foreign_owner: Some(owner),
            ..Default::default()
        };
        let refs = foreign_refs(&SpanVerdicts {
            span: &span,
            input: Some(&input),
            output: None,
            tools: Some(&tools),
        });
        assert_eq!(refs.len(), 2);
        assert!(refs.contains(&(content_hash(&messages[1]), owner)));
        assert!(refs.contains(&([9; 32], owner)));
    }
}
