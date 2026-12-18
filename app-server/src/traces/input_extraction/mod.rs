//! Ingestion-time user-task extraction (LAM-1880).
//!
//! Extracts the user's task from a trace's winning LLM span at ingestion
//! time and stores it as trace metadata (`lmnr_user_task`). Key design
//! points:
//!   - operates on the whole last TURN (every user message after the
//!     latest assistant message), not just the last user message;
//!   - joins parts with a signpost separator both when generating and
//!     when applying the regex, then re-joins the extraction on a plain
//!     user-facing separator;
//!   - fingerprints parts order-insensitively (multi-part messages
//!     arrive in unknown order);
//!   - a generation run that produces no usable pattern (call budget or
//!     LLM retries exhausted) falls back to the passthrough regex
//!     `(?s)(.*)` — the full reconstructed input beats a wrong empty
//!     value; an empty string is written only when an applied regex says
//!     the input is scaffolding-only (or a cached regex stops extracting);
//!   - caches generated regexes per project + prompt hash + fingerprint
//!     (`USER_TASK_REGEX_CACHE_KEY`) so traces with the same scaffolding
//!     shape share one LLM call.
//!
//! Module layout:
//!   - `messages` — permissive parsing of LLM-span input messages;
//!   - `fingerprint` — structural fingerprinting of user messages;
//!   - `input` — last-turn collection, signpost join/split, prepared
//!     input (`UserTaskInput`);
//!   - `json_paths` — JSON payload lines → key paths for template versioning;
//!   - `regex` — regex application (`fancy-regex`) and the regex cache;
//!   - `generate` — the LLM call that generates an extraction regex;
//!   - `lock` — per-trace winner arbitration (`UserTaskLockState`);
//!   - `metadata` — extraction outcome → trace-metadata patch;
//!   - `producer` — the ingestion-side hook (candidate capture, winner
//!     gate, inline apply, enqueue on miss);
//!   - `queue` / `consumer` — the regex-generation queue and its worker;
//!   - `self_tracing` — internal OTEL spans for the consumer's LLM work.

pub mod accumulator;
pub mod consumer;
pub mod extract;
pub mod fingerprint;
pub mod generate;
pub mod generate_multi;
pub mod inherit;
pub mod input;
pub mod json_paths;
pub mod lock;
pub mod messages;
pub mod metadata;
pub mod output;
pub mod producer;
pub mod queue;
pub mod regex;
pub mod regex_agent;
pub mod self_tracing;

pub use output::{OutputCandidate, capture_output_candidate};
pub use producer::{
    UserTaskCandidate, UserTaskSpanContext, capture_user_task_candidate,
    process_user_task_candidates,
};
