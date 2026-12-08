//! AI search (`src/ai_search`): one embedding per trace (`trace_embeddings`)
//! and the search / SQL `ask()` built on them.

use super::{BoolEnv, NumEnv, StringEnv};

/// Embed a trace when its project's trace-end trigger fires. Needs
/// `TRAJECTORY_CONTENT_WRITE_ENABLED` (the text comes from it) and an API key.
pub const EMBEDDINGS_ENABLED: BoolEnv = BoolEnv::new("TRAJECTORY_EMBEDDINGS_ENABLED", false);
/// OpenAI-compatible `/embeddings` endpoint base.
pub const EMBEDDINGS_BASE_URL: StringEnv = StringEnv::new(
    "TRAJECTORY_EMBEDDINGS_BASE_URL",
    "https://api.openai.com/v1",
);
/// Searching (UI and `ask()`) only needs this; writing also needs `EMBEDDINGS_ENABLED`.
pub const EMBEDDINGS_API_KEY: &str = "TRAJECTORY_EMBEDDINGS_API_KEY";
pub const EMBEDDINGS_MODEL: StringEnv =
    StringEnv::new("TRAJECTORY_EMBEDDINGS_MODEL", "text-embedding-3-small");
/// Sent as `dimensions`. Changing it (or the model) moves every vector into a
/// new space: rows of another length are skipped by search until re-embedded.
pub const EMBEDDINGS_DIMENSIONS: NumEnv<u32> = NumEnv::new("TRAJECTORY_EMBEDDINGS_DIMENSIONS", 512);
/// `cl100k_base` tokens of a trace's compressed text (`ai_search::trace_text`).
/// OpenAI's embedding models accept 8,192.
pub const EMBEDDINGS_TRACE_TOKEN_BUDGET: NumEnv<usize> =
    NumEnv::new("TRAJECTORY_EMBEDDINGS_TRACE_TOKEN_BUDGET", 8000);
/// Inputs per `/embeddings` request.
pub const EMBEDDINGS_BATCH_SIZE: NumEnv<usize> =
    NumEnv::new("TRAJECTORY_EMBEDDINGS_BATCH_SIZE", 256);
pub const NUM_EMBEDDING_WORKERS: NumEnv<usize> = NumEnv::new("NUM_TRAJECTORY_EMBEDDING_WORKERS", 2);

/// Calibration of a trace's cosine similarity into a confidence (see
/// `ai_search::search::confidence`). Fitted on t2-bench / Terminal-Bench with
/// `text-embedding-3-small` at 512 dimensions; cosine scales are
/// model-specific, so refit all three when the model changes. How much of the
/// question's mean similarity over the project is subtracted ...
pub const CONFIDENCE_BACKGROUND_WEIGHT: NumEnv<f64> =
    NumEnv::new("AI_SEARCH_CONFIDENCE_BACKGROUND_WEIGHT", 0.5);
/// ... the adjusted score at which confidence is 0.5 ...
pub const CONFIDENCE_MIDPOINT: NumEnv<f64> = NumEnv::new("AI_SEARCH_CONFIDENCE_MIDPOINT", 0.33);
/// ... and the score distance over which it moves by about a quarter.
pub const CONFIDENCE_SCALE: NumEnv<f64> = NumEnv::new("AI_SEARCH_CONFIDENCE_SCALE", 0.02);
/// Most traces one `ask()` call inlines into the query.
pub const ASK_MAX_TRACES: NumEnv<usize> = NumEnv::new("AI_SEARCH_ASK_MAX_TRACES", 2000);
