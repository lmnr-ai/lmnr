//! Static system prompt extraction.
//!
//! Given N example system prompts from the same template family, an LLM agent
//! hypothesizes and verifies (via the harness-side `regex` tool) an ordered
//! list of removal regexes that strip every dynamically-injected span, so all
//! examples collapse to the same static skeleton. Runnable on demand via
//! `routes::static_sp`; in the background it runs in [`worker`], a
//! queue consumer triggered when signals reads a prompt version
//! (`traces::sp_versioning`) that has no cached regexes yet.

use uuid::Uuid;

use crate::cache::keys::STATIC_SP_REGEX_CACHE_KEY;
use crate::cache::{Cache, CacheError, CacheTrait};

pub mod agent;
pub mod diff;
pub mod prompt;
pub mod tool;
pub mod worker;

pub use agent::{ExtractionConfig, ExtractionResult, ExtractionTracing, extract_static_regexes};

/// TTL on the per-naive-signature regex cache.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const STATIC_REGEX_TTL_SECONDS: u64 = 7 * 24 * 3600;

/// `naive_signature → Vec<{pattern, label}>` for static-part extraction.
/// Written only by the signals prewarm route; read by the signals summarizer
/// for prompts the version registry can't resolve.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub fn static_regex_cache_key(project_id: Uuid, prompt_hash: &str) -> String {
    format!("{STATIC_SP_REGEX_CACHE_KEY}:{project_id}:{prompt_hash}")
}

/// Read a cached `[{pattern, label}]` regex list.
/// Consumers (signals summarizer, prewarm route) are signals-gated.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub async fn get_cached_static_regexes(
    cache: &Cache,
    key: &str,
) -> Result<Option<Vec<tool::LabeledRegex>>, CacheError> {
    cache.get::<Vec<tool::LabeledRegex>>(key).await
}
