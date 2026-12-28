//! Tunables for user-template versioning (`traces/sp_versioning`,
//! `VersionKind::UserTemplate`), run on the winning span's last-turn user
//! group, and for the user-task regexes keyed on its versions.
//!
//! The memo, TTL, cap and retry knobs, and the `INPUT_*` regex knobs, keep the
//! `SP_VERSIONING_*` / `SP_EXTRACTION_*` names they shipped under when
//! system prompts were versioned too, so existing deployments keep their
//! settings.

use super::NumEnv;

/// Upper bound on distinct texts kept per partition in Redis. The window is
/// primarily bounded by [`WINDOW_MAX_AGE_SECONDS`]; this caps a burst.
pub const WINDOW_SIZE: NumEnv<usize> = NumEnv::new("USER_TEMPLATE_VERSIONING_WINDOW_SIZE", 200);

/// Entries not seen within this many seconds are dropped, so the window is
/// "distinct texts seen recently" rather than "the last N whenever they
/// arrived" — a slow agent's window can't span days and dilute a genuine
/// template change with pre-change texts.
pub const WINDOW_MAX_AGE_SECONDS: NumEnv<i64> =
    NumEnv::new("USER_TEMPLATE_VERSIONING_WINDOW_MAX_AGE_SECONDS", 3600);

/// Minimum window population before a version can be minted (below it a
/// brand-new agent's hash would churn on every arrival). Messages park until
/// the window reaches it, then mint best-effort once the retry budget runs
/// out.
pub const MIN_WINDOW: NumEnv<usize> = NumEnv::new("USER_TEMPLATE_VERSIONING_MIN_WINDOW", 20);

/// Floor that age eviction will not take the window below: the most recent
/// entries are kept past [`WINDOW_MAX_AGE_SECONDS`] until only this many
/// remain.
///
/// Without it a slow agent's window empties between texts, so every mint
/// intersects a cluster of ONE — which is that text verbatim, matches only
/// itself, and forces a fresh mint on the next text. Measured on a day of
/// production traffic, half of all mints came from agents in this state.
///
/// NOTE this does not by itself earn such an agent a `Normal` mint — that
/// needs [`MIN_WINDOW`] usable entries. A floor BELOW `MIN_WINDOW` improves
/// the quality of forced mints (a cluster of N rather than 1) without moving
/// the gate; set it at or above `MIN_WINDOW` to do both.
///
/// The cost is detection latency: entries retained past the age bound mean a
/// genuine template change takes this many new distinct texts to flush out.
pub const WINDOW_MIN_ENTRIES: NumEnv<usize> =
    NumEnv::new("USER_TEMPLATE_VERSIONING_WINDOW_MIN_ENTRIES", 10);

/// Share of the window (percent) intersected into a version's static line set,
/// taking the closest texts by Jaccard. A PROPORTION rather than a fixed count
/// on purpose: a fixed K at or below a single cohort's size makes the cluster
/// that cohort, and its dynamic values (a user id repeated across one
/// session's texts) then read as static and mint a version per cohort.
pub const TOP_K_PERCENT: NumEnv<usize> = NumEnv::new("USER_TEMPLATE_VERSIONING_TOP_K_PERCENT", 50);

/// A cheap-match hit additionally re-runs the full clustering algorithm at most
/// once per partition per this many seconds — the staleness bound for silent
/// static ADDITIONS (an old, smaller static set keeps subset-matching new texts
/// forever; removals self-detect on the first miss).
///
/// Seconds rather than 1-in-N sampling, because the quantity being bounded is
/// DETECTION LATENCY after a template change, and that is wall-clock. Under
/// 1-in-N the latency was inversely proportional to traffic. Deliberately
/// carries NO minimum-message companion bound.
///
/// `0` probes on every cheap-match hit (debugging).
pub const FULL_RUN_INTERVAL_SECONDS: NumEnv<u64> =
    NumEnv::new("USER_TEMPLATE_VERSIONING_FULL_RUN_INTERVAL_SECONDS", 300);

pub const NUM_WORKERS: NumEnv<usize> = NumEnv::new("NUM_USER_TEMPLATE_VERSIONING_WORKERS", 2);

/// Fallback trigger: total occurrences after which an unlabeled text is
/// resolved even though the window never diversified (a byte-identical text
/// never grows the window).
pub const OCCURRENCE_THRESHOLD: NumEnv<u64> =
    NumEnv::new("SP_EXTRACTION_OCCURRENCE_THRESHOLD", 100);

/// TTL on the `full_prompt_hash → version_hash` memo that short-circuits
/// byte-identical repeats at the ingest producer.
pub const MEMO_TTL_SECONDS: NumEnv<u64> = NumEnv::new("SP_VERSIONING_MEMO_TTL_SECONDS", 3600);

/// Sliding TTL on the per-partition window.
pub const WINDOW_TTL_SECONDS: NumEnv<u64> =
    NumEnv::new("SP_VERSIONING_WINDOW_TTL_SECONDS", 24 * 3600);

/// Live versions kept per partition in the registry (oldest evicted on mint).
pub const VERSION_CAP: NumEnv<usize> = NumEnv::new("SP_VERSIONING_CAP", 10);

/// TTL on the version registry / line-set keys. Written at mint and slid on
/// staleness-probe hits (`versions::touch_version`), so a version still
/// matching texts never expires while one nothing matched for this long ages
/// out.
pub const VERSION_TTL_SECONDS: NumEnv<u64> =
    NumEnv::new("SP_VERSIONING_TTL_SECONDS", 7 * 24 * 3600);

/// Park delay (ms) for classifier messages that can't resolve yet
/// (cold-start window, mint in progress, transient error) — the delay
/// queue's per-message TTL before the broker dead-letters them back for a
/// re-check.
pub const RETRY_DELAY_MS: NumEnv<u64> = NumEnv::new("SP_VERSIONING_RETRY_DELAY_MS", 60_000);

/// Max parks per classifier message. On the final delivery a cold-start
/// message mints best-effort from the partial window; the other park reasons
/// drop the message and its spans stay unlabeled.
pub const MAX_RETRIES: NumEnv<u32> = NumEnv::new("SP_VERSIONING_MAX_RETRIES", 10);

/// Distinct user-message samples accumulated per (user-template version,
/// has_history) cohort before the multi-sample user-task regex agent runs.
pub const INPUT_SAMPLES: NumEnv<usize> = NumEnv::new("SP_VERSIONING_INPUT_SAMPLES", 5);

/// TTL on a cohort's accumulated user-message samples. Kept after the agent
/// runs so a later regeneration doesn't start from zero.
pub const INPUT_ACCUMULATOR_TTL_SECONDS: NumEnv<u64> =
    NumEnv::new("SP_VERSIONING_INPUT_ACCUMULATOR_TTL_SECONDS", 7 * 24 * 3600);

/// Minimum gap between agent runs for one cohort. The accumulator is capped, so
/// without this a full accumulator would re-trigger on every later trace; a
/// cohort whose samples admit no anchor retries at most this often.
pub const INPUT_REGEX_RETRY_INTERVAL_SECONDS: NumEnv<i64> =
    NumEnv::new("SP_VERSIONING_INPUT_REGEX_RETRY_INTERVAL_SECONDS", 3600);

/// Minimum Jaccard overlap between two versions' static line sets for one to
/// lend the other its extraction regex (`input_extraction::inherit`). Clamped
/// to 0..=1. Re-mints of one template sit well above the default; lower lets a
/// partition's distinct templates lend each other regexes, higher stops small
/// templates (a few lines, where one line moves Jaccard a lot) from inheriting.
pub const INHERIT_MIN_OVERLAP: NumEnv<f64> = NumEnv::new("USER_TEMPLATE_INHERIT_MIN_OVERLAP", 0.7);
