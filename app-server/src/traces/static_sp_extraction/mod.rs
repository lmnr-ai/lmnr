//! Static system prompt extraction.
//!
//! Given N example system prompts from the same template family, an LLM agent
//! hypothesizes and verifies (via the harness-side `regex` tool) an ordered
//! list of removal regexes that strip every dynamically-injected span, so all
//! examples collapse to the same static skeleton. Runnable on demand via
//! `routes::static_sp`; in the background it runs in [`worker`], a queue
//! consumer for prompt versions (`traces::sp_versioning`) a reader found
//! without cached regexes.

pub mod agent;
pub mod diff;
pub mod prompt;
pub mod tool;
pub mod worker;

pub use agent::{ExtractionConfig, ExtractionResult, ExtractionTracing, extract_static_regexes};
