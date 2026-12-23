//! The kinds of text this pipeline versions, and everything that differs
//! between them. The algorithm (window, registry, cheap match, probe, mint) is
//! shared and takes a [`VersionKind`]; per-kind behaviour lives here as data so
//! the shared code carries no kind branches.
//!
//! - `UserTemplate` — the last-turn user group of a trace's winning LLM span.
//!   Keys user-task extraction regexes (`input_extraction`).

use std::sync::LazyLock;

use crate::cache::keys::{
    USER_TEMPLATE_PROBE_CACHE_KEY, USER_TEMPLATE_VERSION_LINES_CACHE_KEY,
    USER_TEMPLATE_VERSION_LOCK_CACHE_KEY, USER_TEMPLATE_VERSION_MEMO_CACHE_KEY,
    USER_TEMPLATE_VERSIONS_CACHE_KEY, USER_TEMPLATE_WINDOW_CACHE_KEY,
    USER_TEMPLATE_WINDOW_LINES_CACHE_KEY,
};
use crate::env;

use super::{
    USER_TEMPLATE_VERSIONING_DELAY_EXCHANGE, USER_TEMPLATE_VERSIONING_DELAY_QUEUE,
    USER_TEMPLATE_VERSIONING_DELAY_ROUTING_KEY, USER_TEMPLATE_VERSIONING_EXCHANGE,
    USER_TEMPLATE_VERSIONING_QUEUE, USER_TEMPLATE_VERSIONING_ROUTING_KEY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionKind {
    UserTemplate,
}

/// Redis key prefixes. Every key is `{prefix}:{project_id}:…`.
pub struct KeyPrefixes {
    pub registry: &'static str,
    pub version_lines: &'static str,
    pub window: &'static str,
    pub window_lines: &'static str,
    pub memo: &'static str,
    pub mint_lock: &'static str,
    pub probe: &'static str,
}

pub struct Tunables {
    pub window_size: usize,
    pub window_max_age_seconds: i64,
    pub window_min_entries: usize,
    pub min_window: usize,
    pub top_k_percent: usize,
    pub full_run_interval_seconds: u64,
}

/// The classifier queue plus its consumer-less park queue, which dead-letters
/// back into `exchange`.
pub struct Queues {
    pub queue: &'static str,
    pub exchange: &'static str,
    pub routing_key: &'static str,
    pub delay_queue: &'static str,
    pub delay_exchange: &'static str,
    pub delay_routing_key: &'static str,
}

pub struct Tables {
    /// One row per resolved span.
    pub versions: &'static str,
    /// One row per mint: the version's static text and provenance.
    pub defs: &'static str,
}

const USER_TEMPLATE_KEYS: KeyPrefixes = KeyPrefixes {
    registry: USER_TEMPLATE_VERSIONS_CACHE_KEY,
    version_lines: USER_TEMPLATE_VERSION_LINES_CACHE_KEY,
    window: USER_TEMPLATE_WINDOW_CACHE_KEY,
    window_lines: USER_TEMPLATE_WINDOW_LINES_CACHE_KEY,
    memo: USER_TEMPLATE_VERSION_MEMO_CACHE_KEY,
    mint_lock: USER_TEMPLATE_VERSION_LOCK_CACHE_KEY,
    probe: USER_TEMPLATE_PROBE_CACHE_KEY,
};

static USER_TEMPLATE_TUNABLES: LazyLock<Tunables> = LazyLock::new(|| Tunables {
    window_size: env::user_template::WINDOW_SIZE.get(),
    window_max_age_seconds: env::user_template::WINDOW_MAX_AGE_SECONDS.get(),
    window_min_entries: env::user_template::WINDOW_MIN_ENTRIES.get(),
    min_window: env::user_template::MIN_WINDOW.get(),
    top_k_percent: env::user_template::TOP_K_PERCENT.get(),
    full_run_interval_seconds: env::user_template::FULL_RUN_INTERVAL_SECONDS.get(),
});

const USER_TEMPLATE_QUEUES: Queues = Queues {
    queue: USER_TEMPLATE_VERSIONING_QUEUE,
    exchange: USER_TEMPLATE_VERSIONING_EXCHANGE,
    routing_key: USER_TEMPLATE_VERSIONING_ROUTING_KEY,
    delay_queue: USER_TEMPLATE_VERSIONING_DELAY_QUEUE,
    delay_exchange: USER_TEMPLATE_VERSIONING_DELAY_EXCHANGE,
    delay_routing_key: USER_TEMPLATE_VERSIONING_DELAY_ROUTING_KEY,
};

const USER_TEMPLATE_TABLES: Tables = Tables {
    versions: "user_template_versions",
    defs: "user_template_version_defs",
};

impl VersionKind {
    pub const ALL: [VersionKind; 1] = [VersionKind::UserTemplate];

    /// Short tag for logs.
    pub fn label(self) -> &'static str {
        match self {
            VersionKind::UserTemplate => "user_template",
        }
    }

    /// The scope one window and registry cover. User templates are versioned
    /// per agent and split by turn position: a first turn and a follow-up carry
    /// different templates, and mixing them in one window dilutes each other's
    /// clusters.
    pub fn partition(self, agent_hash: &str, has_history: bool) -> String {
        match self {
            VersionKind::UserTemplate => {
                let turn = if has_history { "h" } else { "n" };
                format!("{agent_hash}:{turn}")
            }
        }
    }

    pub fn keys(self) -> &'static KeyPrefixes {
        match self {
            VersionKind::UserTemplate => &USER_TEMPLATE_KEYS,
        }
    }

    pub fn tunables(self) -> &'static Tunables {
        match self {
            VersionKind::UserTemplate => &USER_TEMPLATE_TUNABLES,
        }
    }

    pub fn queues(self) -> &'static Queues {
        match self {
            VersionKind::UserTemplate => &USER_TEMPLATE_QUEUES,
        }
    }

    pub fn tables(self) -> &'static Tables {
        match self {
            VersionKind::UserTemplate => &USER_TEMPLATE_TABLES,
        }
    }
}
