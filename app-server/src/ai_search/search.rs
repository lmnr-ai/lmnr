//! Scores a project's embedded steps against a question.
//!
//! A trace (or session) matches with the confidence of its best step. Raw
//! cosine similarity does not say "match" on its own: generic questions ("the
//! agent called a tool") score high against every step, so the question's
//! mean similarity over the project (its background) is partly subtracted
//! before a logistic curve maps the score to 0..1. A z-score was tried and
//! rejected: absent topics reach the same z as real matches, because the top
//! of thousands of scores is always a few deviations out. The same number
//! backs the UI threshold and SQL `ask()`, so `ask(...) > 0.5` means what the
//! UI shows. Calibration data: `docs/internal/ai-search.md`.

use std::{sync::Arc, time::Duration};

use anyhow::Context;
use chrono::{DateTime, Utc};
use clickhouse::Row;
use moka::future::Cache;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{AiSearch, step_text};
use crate::env;

/// Characters of a matched step returned for display.
const STEP_PREVIEW_CHARS: usize = 600;

#[derive(Clone, Copy, Default)]
pub struct SearchWindow {
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
}

#[derive(Row, Deserialize, Debug, Clone)]
struct BestStepRow {
    #[serde(with = "clickhouse::serde::uuid")]
    trace_id: Uuid,
    session_id: String,
    #[serde(with = "clickhouse::serde::uuid")]
    span_id: Uuid,
    content_hash: [u8; 32],
    is_output: bool,
    role: i8,
    sim: f32,
}

#[derive(Row, Deserialize, Debug, Clone, Copy, Serialize)]
pub struct ScoreStats {
    pub mean: f64,
    pub std: f64,
    pub count: u64,
}

/// A trace and its best-scoring step.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceMatch {
    pub trace_id: Uuid,
    /// The `trajectory_content` group: the session id, or the trace id when
    /// the trace has no session.
    pub session_id: String,
    pub span_id: Uuid,
    pub confidence: f64,
    pub similarity: f32,
    #[serde(skip)]
    content_hash: [u8; 32],
    #[serde(skip)]
    is_output: bool,
    #[serde(skip)]
    role: i8,
    /// Rendered text of the step, when requested.
    pub step: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    /// Best first, every trace with an embedded step down to `limit`.
    pub matches: Vec<TraceMatch>,
    pub stats: ScoreStats,
}

/// Recent question vectors and results. Per process: they only save repeat
/// work (the traces page asks for rows, count and stats of the same search).
pub struct SearchCaches {
    vectors: Cache<String, Arc<Vec<f32>>>,
    results: Cache<(Uuid, String, Option<i64>, Option<i64>, usize), Arc<SearchResult>>,
}

impl Default for SearchCaches {
    fn default() -> Self {
        Self {
            vectors: Cache::builder()
                .max_capacity(1000)
                .time_to_live(Duration::from_secs(3600))
                .build(),
            results: Cache::builder()
                .max_capacity(200)
                .time_to_live(Duration::from_secs(60))
                .build(),
        }
    }
}

/// See the module docs; the constants are in `env::ai_search`.
pub fn confidence(sim: f64, stats: &ScoreStats) -> f64 {
    let weight = env::ai_search::CONFIDENCE_BACKGROUND_WEIGHT.get();
    let midpoint = env::ai_search::CONFIDENCE_MIDPOINT.get();
    let scale = env::ai_search::CONFIDENCE_SCALE.get().max(f64::EPSILON);
    let score = sim - weight * stats.mean;
    1.0 / (1.0 + (-(score - midpoint) / scale).exp())
}

/// Top `limit` traces by their best step, all of them scored (filter on
/// `confidence` at the caller).
pub async fn search(
    ai: &AiSearch,
    project_id: Uuid,
    question: &str,
    window: SearchWindow,
    limit: usize,
) -> anyhow::Result<Arc<SearchResult>> {
    let key = (
        project_id,
        question.to_string(),
        window.start_time.map(|t| t.timestamp()),
        window.end_time.map(|t| t.timestamp()),
        limit,
    );
    if let Some(hit) = ai.caches.results.get(&key).await {
        return Ok(hit);
    }

    let vector = embed_question(ai, question).await?;
    let (best, stats) = tokio::try_join!(
        best_steps(ai, project_id, &vector, window, limit),
        score_stats(ai, project_id, &vector, window),
    )?;

    let matches = best
        .into_iter()
        .map(|row| TraceMatch {
            confidence: confidence(row.sim as f64, &stats),
            trace_id: row.trace_id,
            session_id: row.session_id,
            span_id: row.span_id,
            similarity: row.sim,
            content_hash: row.content_hash,
            is_output: row.is_output,
            role: row.role,
            step: None,
        })
        .collect();
    let result = Arc::new(SearchResult { matches, stats });
    ai.caches.results.insert(key, result.clone()).await;
    Ok(result)
}

async fn embed_question(ai: &AiSearch, question: &str) -> anyhow::Result<Arc<Vec<f32>>> {
    if let Some(v) = ai.caches.vectors.get(question).await {
        return Ok(v);
    }
    let mut vectors = ai.embeddings.embed(&[question.to_string()]).await?;
    let vector = Arc::new(vectors.pop().unwrap_or_default());
    ai.caches
        .vectors
        .insert(question.to_string(), vector.clone())
        .await;
    Ok(vector)
}

/// Scored steps of the project. The time window applies to when the step
/// first appeared, which is within its trace. `FINAL`: an embedded row can be
/// superseded or deleted by a newer version that a merge has not applied yet.
fn scored_steps_sql(window: SearchWindow) -> String {
    let mut sql = String::from(
        "SELECT trace_id, session_id, span_id, content_hash, is_output, toInt8(role) AS role,
            dotProduct(embedding, CAST(? AS Array(Float32))) AS sim
        FROM trajectory_content FINAL
        WHERE project_id = ? AND length(embedding) = ?",
    );
    if window.start_time.is_some() {
        sql.push_str(" AND start_time >= fromUnixTimestamp64Nano(?)");
    }
    if window.end_time.is_some() {
        sql.push_str(" AND start_time <= fromUnixTimestamp64Nano(?)");
    }
    sql
}

fn bind_scored_steps(
    mut query: clickhouse::query::Query,
    ai: &AiSearch,
    project_id: Uuid,
    vector: &[f32],
    window: SearchWindow,
) -> clickhouse::query::Query {
    query = query
        .bind(vector)
        .bind(project_id)
        .bind(ai.embeddings.dimensions);
    for t in [window.start_time, window.end_time].into_iter().flatten() {
        query = query.bind(t.timestamp_nanos_opt().unwrap_or_default());
    }
    query
}

async fn best_steps(
    ai: &AiSearch,
    project_id: Uuid,
    vector: &[f32],
    window: SearchWindow,
    limit: usize,
) -> anyhow::Result<Vec<BestStepRow>> {
    let sql = format!(
        "SELECT trace_id, session_id, span_id, content_hash, is_output, role, sim
        FROM ({})
        ORDER BY sim DESC
        LIMIT 1 BY trace_id
        LIMIT ?",
        scored_steps_sql(window)
    );
    let query = bind_scored_steps(ai.clickhouse.query(&sql), ai, project_id, vector, window);
    Ok(query
        .bind(limit as u64)
        .fetch_all()
        .await
        .context("AI search: best steps")?)
}

async fn score_stats(
    ai: &AiSearch,
    project_id: Uuid,
    vector: &[f32],
    window: SearchWindow,
) -> anyhow::Result<ScoreStats> {
    let sql = format!(
        "SELECT avg(sim) AS mean, toFloat64(stddevPop(sim)) AS std, count() AS count FROM ({})",
        scored_steps_sql(window)
    );
    let query = bind_scored_steps(ai.clickhouse.query(&sql), ai, project_id, vector, window);
    Ok(query.fetch_one().await.context("AI search: score stats")?)
}

#[derive(Row, Deserialize)]
struct StepContentRow {
    session_id: String,
    content_hash: [u8; 32],
    content: String,
}

/// Fill `step` on each match with its rendered text.
pub async fn attach_steps(
    ai: &AiSearch,
    project_id: Uuid,
    matches: &mut [TraceMatch],
) -> anyhow::Result<()> {
    if matches.is_empty() {
        return Ok(());
    }
    let sessions: Vec<&str> = matches.iter().map(|m| m.session_id.as_str()).collect();
    let hashes: Vec<String> = matches
        .iter()
        .map(|m| hex::encode(m.content_hash))
        .collect();
    let rows = ai
        .clickhouse
        .query(
            "SELECT session_id, content_hash, content
            FROM trajectory_content FINAL
            WHERE project_id = ? AND session_id IN ? AND hex(content_hash) IN ?",
        )
        .bind(project_id)
        .bind(sessions)
        .bind(hashes.iter().map(|h| h.to_uppercase()).collect::<Vec<_>>())
        .fetch_all::<StepContentRow>()
        .await?;
    for m in matches.iter_mut() {
        m.step = rows
            .iter()
            .find(|r| r.session_id == m.session_id && r.content_hash == m.content_hash)
            .and_then(|r| step_text::render(&r.content, m.role, m.is_output, STEP_PREVIEW_CHARS));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(mean: f64) -> ScoreStats {
        ScoreStats {
            mean,
            std: 0.07,
            count: 10_000,
        }
    }

    #[test]
    fn confidence_is_half_at_the_midpoint_and_rises_with_similarity() {
        let weight = env::ai_search::CONFIDENCE_BACKGROUND_WEIGHT.get();
        let midpoint = env::ai_search::CONFIDENCE_MIDPOINT.get();
        let at_mid = confidence(midpoint + weight * 0.2, &stats(0.2));
        assert!((at_mid - 0.5).abs() < 1e-9);
        assert!(confidence(0.75, &stats(0.25)) > 0.99);
        assert!(confidence(0.28, &stats(0.1)) < 0.05);
    }

    #[test]
    fn a_generic_question_needs_a_higher_similarity() {
        // Same step similarity; the question that matches everything is discounted.
        assert!(confidence(0.5, &stats(0.35)) < confidence(0.5, &stats(0.15)));
    }
}
