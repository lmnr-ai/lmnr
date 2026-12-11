//! This module contains the prefixes for the cache keys.
//! Keys are used across modules and need to be stored in a single place

pub const CUSTOM_MODEL_COSTS_CACHE_KEY: &str = "custom_model_costs";
pub const MODEL_COSTS_CACHE_KEY: &str = "model_costs";
pub const PROJECT_API_KEY_CACHE_KEY: &str = "project_api_key";
/// `project_api_key_last_used:{key_id}` → claimed by the instance that writes
/// `project_api_keys.last_used_at` for the current interval.
pub const PROJECT_API_KEY_LAST_USED_CACHE_KEY: &str = "project_api_key_last_used";
pub const PROJECT_CACHE_KEY: &str = "project";
/// `posthog_user_email:{user_id}` → the email PostHog knows the user by. Expires by TTL only.
pub const POSTHOG_USER_EMAIL_CACHE_KEY: &str = "posthog_user_email";
/// `posthog_workspace_name:{workspace_id}` → the PostHog `workspace` group key. Expires by TTL only.
pub const POSTHOG_WORKSPACE_NAME_CACHE_KEY: &str = "posthog_workspace_name";
/// `hosted_evals_sandbox:{project_id}:{sandbox_id}` → the sandbox's Daytona toolbox
/// URL. Present only once the sandbox was confirmed to carry the project's label.
pub const HOSTED_EVALS_SANDBOX_CACHE_KEY: &str = "hosted_evals_sandbox";
/// `flow_affinity_moves:{trace_hash}` → how many times the trace's flow calls
/// moved off a full model-server container (`llm/flow/worker.rs`). Unscoped:
/// the worker has no project id, and the value only routes calls.
pub const FLOW_AFFINITY_MOVES_CACHE_KEY: &str = "flow_affinity_moves";
/// `hosted_evals_capacity_lock:{project_id}`: held across a project's sandbox
/// count and create, so concurrent creates can't all pass the same count.
pub const HOSTED_EVALS_CAPACITY_LOCK_CACHE_KEY: &str = "hosted_evals_capacity_lock";
/// `hosted_evals_recent_sandboxes:{project_id}` → sandboxes created in the last
/// few seconds, which Daytona's list doesn't show yet. Written under the lock above.
pub const HOSTED_EVALS_RECENT_SANDBOXES_CACHE_KEY: &str = "hosted_evals_recent_sandboxes";
/// `hosted_evals_layer:{project_id}:{diff_id}` → the registry blob (digest, size)
/// holding that image layer, gzip-compressed.
pub const HOSTED_EVALS_LAYER_CACHE_KEY: &str = "hosted_evals_layer";
/// `hosted_evals_rystic_token:{token hash}` → the project a trial's Rystic token
/// belongs to. Expires with the trial's TTL; removed when the trial is deleted.
pub const HOSTED_EVALS_RYSTIC_TOKEN_CACHE_KEY: &str = "hosted_evals_rystic_token";
/// `hosted_evals_rystic_sandbox:{project_id}:{sandbox_id}` → the hash of the
/// trial's Rystic token, so deleting the trial can revoke it.
pub const HOSTED_EVALS_RYSTIC_SANDBOX_CACHE_KEY: &str = "hosted_evals_rystic_sandbox";
/// `hosted_evals_rystic_registrations:{token hash}` → simulator starts made with
/// the token (counter).
pub const HOSTED_EVALS_RYSTIC_REGISTRATIONS_CACHE_KEY: &str = "hosted_evals_rystic_registrations";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_TRIGGERS_CACHE_KEY: &str = "signal_triggers";
/// `license_state` → the instance's license inputs (`license::Inputs`). Written on
/// a miss and whenever a key is saved; expires after a minute.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const LICENSE_STATE_CACHE_KEY: &str = "license_state";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_TRIGGER_LOCK_CACHE_KEY: &str = "signal_trigger_lock";
/// `signal_name:{project_id}:{signal_id}` → the signal's current name. Signal
/// renames and deletes remove it, here (`signals::service`) and in the
/// frontend signal actions.
pub const SIGNAL_NAME_CACHE_KEY: &str = "signal_name";
/// `llm_profile:{workspace_id}:{profile_id}` → full profile row (encrypted secrets included).
/// `llm::profiles::service` removes the key on every profile write.
pub const LLM_PROFILE_CACHE_KEY: &str = "llm_profile";
/// `llm_feature_route_v2:{workspace_id}:{feature_id}` → the workspace's own
/// row for the feature, and `llm_feature_route_v2:global:{feature_id}` → the
/// workspace-less row, shared by every workspace that falls through to it.
/// `feature_id = default` is a scope's fallback row and is read on every other
/// feature's miss. Absence is cached too (as `FeatureRouteEntry::Absent`), since
/// most workspaces have no override. Rows are edited directly in the database,
/// so entries expire by TTL only (5 minutes, `llm::profiles::store`).
/// `_v2` because the retired `llm_feature_route` prefix held the *resolved*
/// target under the caller's workspace key, where `Absent` meant "no row in any
/// scope". A replica on that layout reading a v2 `Absent` (this scope has no
/// row) would skip the global rows, so the two layouts must never share keys.
pub const LLM_FEATURE_ROUTE_CACHE_KEY: &str = "llm_feature_route_v2";
/// Gives one signal run exclusive use of a trace for its FIRST step, so the
/// next signal's request hits the provider prefix cache the first one warmed
/// instead of racing it. Held only across step 0 and scoped per
/// `(project, trace)` — NOT per signal (cross-signal sharing is the point),
/// which is what distinguishes it from [`SIGNAL_TRIGGER_LOCK_CACHE_KEY`].
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_TRACE_EXCLUSIVE_LOCK_CACHE_KEY: &str = "signal_trace_exclusive_lock";
/// Set once a signal request for a trace has completed, meaning the provider's
/// prefix cache for that trace is warm. Every later run on the trace then skips
/// [`SIGNAL_TRACE_EXCLUSIVE_LOCK_CACHE_KEY`] entirely and runs in PARALLEL — the
/// lock only has to elect the first warmer, not serialize all K signals.
/// Its TTL approximates the provider's implicit-cache lifetime, so it is a
/// heuristic: too long merely costs a cache miss, too short a needless wait.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_PREFIX_WARM_CACHE_KEY: &str = "signal_prefix_warm";
/// JSON map `{project_id: runs}` of signal runs waiting for the agent per
/// project, read through from `signal_runs` with a short TTL. Drives fair-share
/// demotion on `signals_realtime_queue` (`signals/private/fairness.rs`).
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_PROJECT_BACKLOG_CACHE_KEY: &str = "signal_project_backlog";
/// Held by the one replica currently running the backfill dispatcher
/// (`signals/private/dispatch.rs`).
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_BACKFILL_DISPATCH_LOCK_CACHE_KEY: &str = "signal_backfill_dispatch_lock";
/// Set by every dispatch request; the lock holder runs again if it finds it set
/// after releasing, so a request that lost the lock race is never dropped.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_BACKFILL_DISPATCH_DIRTY_CACHE_KEY: &str = "signal_backfill_dispatch_dirty";
/// The `project_id` the dispatcher served last — where its round-robin resumes.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SIGNAL_BACKFILL_DISPATCH_CURSOR_CACHE_KEY: &str = "signal_backfill_dispatch_cursor";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const ALERT_FILTERS_CACHE_KEY: &str = "alert_filters";
pub const WORKSPACE_BYTES_USAGE_CACHE_KEY: &str = "workspace_bytes_usage";
/// `workspace_signal_cost:{workspace_id}:{billing_start_unix_secs}` → `i64`
/// micro-USD of billable signal spend (completed, uncredited runs) since the
/// billing period start, so a new period or `reset_time` starts a fresh key.
/// Seeded from ClickHouse with SET NX (never over a live counter) and a TTL
/// (`WORKSPACE_SIGNAL_COST_TTL_SECONDS`, default 1h) that increments never
/// refresh, so drift heals on the next seed.
/// Only ever incremented with `increment_if_exists`: a bare INCRBY on an
/// expired key would leave a key with no TTL that is never re-seeded.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const WORKSPACE_SIGNAL_COST_CACHE_KEY: &str = "workspace_signal_cost";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const CLUSTERING_LOCK_CACHE_KEY: &str = "clustering_lock";
/// `clustering_signal_kind:{project_id}:{signal_id}:{version}` → the
/// `SignalKind` that picks a signal's clustering prompts. Keyed by version, so
/// an edited signal is classified again; never invalidated.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const CLUSTERING_SIGNAL_KIND_CACHE_KEY: &str = "clustering_signal_kind";
/// `agent_versioning_lock:{project_id}:{agent_hash}`: one versioning run per
/// agent per interval across replicas. Expires instead of being released.
pub const AGENT_VERSIONING_LOCK_CACHE_KEY: &str = "agent_versioning_lock";
/// `agent_versioning_release:{project_id}:{agent_hash}:{release}`: the
/// release's decided `version_hash`, or empty while undecided (short TTL).
pub const AGENT_VERSIONING_RELEASE_CACHE_KEY: &str = "agent_versioning_release";
/// `agent_definitions:{project_id}`: the project's defined agents, read by
/// ingest on every LLM span (`agent_versioning/identity.rs`). Removed by
/// detection on every save; the 5-minute TTL is only a backstop.
pub const AGENT_DEFINITIONS_CACHE_KEY: &str = "agent_definitions";
/// `agent_detection_lock:{project_id}`: one detection run per project per
/// interval across replicas. Expires instead of being released.
pub const AGENT_DETECTION_LOCK_CACHE_KEY: &str = "agent_detection_lock";
pub const AUTOCOMPLETE_LOCK_CACHE_KEY: &str = "autocomplete_lock";
pub const AUTOCOMPLETE_CACHE_KEY: &str = "autocomplete";
pub const WORKSPACE_DEPLOYMENTS_CACHE_KEY: &str = "workspace_deployment_config";
pub const WORKSPACE_DEPLOYMENTS_BY_WORKSPACE_CACHE_KEY: &str = "workspace_deployment_config_by_ws";
pub const DATA_PLANE_AUTH_TOKEN_CACHE_KEY: &str = "data_plane_auth_token";
pub const REPORT_SCHEDULER_LOCK_CACHE_KEY: &str = "report_scheduler_lock";
pub const REPORT_SCHEDULER_LAST_CHECK_CACHE_KEY: &str = "report_scheduler_last_check";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SAMPLING_FACTORS_CACHE_KEY: &str = "sampling_factors";
pub const WORKSPACE_USAGE_WARNINGS_CACHE_KEY: &str = "workspace_usage_warnings";
pub const USAGE_WARNING_SEND_LOCK_KEY: &str = "usage_warning_send_lock";
/// Race guard mirroring `USAGE_WARNING_SEND_LOCK_KEY` for hard-limit
/// notifications. Hard-limit messages share `definition_id` (= workspace_id)
/// across usage items, so the lock is keyed `…:{workspace_id}:{usage_item}` to
/// avoid a bytes notification suppressing a concurrent signal-cost one.
pub const HARD_LIMIT_SEND_LOCK_KEY: &str = "hard_limit_send_lock";
/// Per-alert throttle for signal-event notifications, keyed `…:{alert_id}`.
pub const ALERT_SEND_LOCK_KEY: &str = "alert_send_lock";
/// Short-lived cache of `workspace_hard_limit_notifications.last_notified_at`
/// per `(workspace_id, usage_item)`, so over-limit workspaces don't hit
/// Postgres on every blocked ingestion request. The frontend evicts this key
/// when it deletes the underlying dedup row (limit removed/raised); the short
/// TTL is a backstop for a failed eviction. Must stay in sync with the
/// frontend constant in `frontend/lib/cache.ts`.
pub const HARD_LIMIT_NOTIFIED_CACHE_KEY: &str = "hard_limit_notified";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
/// `(project, static_signature) → String` summary of one system-prompt
/// template. `_v3` is per prompt; `_v2` was per prompt SET with a struct
/// value under the same `{prefix}:{project}:{8hex}` shape, so it must not be
/// reused.
pub const SYS_PROMPT_SUMMARY_CACHE_KEY: &str = "sys_prompt_summary_v3";
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const SPAN_KEEP_DEFAULT_RULES_CACHE_KEY: &str = "signals_span_keep_default_rules";
pub const TRACE_EVALUATION_ID_CACHE_KEY: &str = "trace_evaluation_id";
pub const USER_TASK_REGEX_CACHE_KEY: &str = "user_task_regex";
/// `(project, agent_hash, template_version, has_history) → String` — the
/// user-task extraction regex keyed by USER-TEMPLATE version. Deliberately a
/// different prefix from `USER_TASK_REGEX_CACHE_KEY` so the two keyings never
/// read each other's entries.
pub const USER_TASK_TEMPLATE_REGEX_CACHE_KEY: &str = "user_task_template_regex";
/// `(project, agent_hash, template_version, has_history) → SampleAccumulator` —
/// the distinct user-message samples feeding the multi-sample regex agent.
pub const USER_TASK_TEMPLATE_SAMPLES_CACHE_KEY: &str = "user_task_template_samples";
/// `(project, hash of the signposted text) → String` — a direct extraction's
/// result, so identical texts arriving in a burst pay one LLM call.
pub const USER_TASK_DIRECT_RESULT_CACHE_KEY: &str = "user_task_direct_result";
/// Per-cohort lock serializing the user-task regex agent's run.
pub const USER_TASK_TEMPLATE_REGEX_AGENT_LOCK_CACHE_KEY: &str =
    "user_task_template_regex_agent_lock";
pub const USER_TASK_LOCK_CACHE_KEY: &str = "user_task_lock";
/// Stripped path (ancestor names, own segment removed) of the current
/// user-task input winner span — every LLM span on this same stripped path
/// is a trace-output candidate. See `input_extraction::lock::main_agent_path_cache_key`.
pub const MAIN_AGENT_PATH_CACHE_KEY: &str = "main_agent_path";

/// Per-project override N for the data-ingestion rate limit, set out-of-band
/// via valkey-cli: `ingestion_project_rate_limit:{project_id}` = N requests
/// per window. Missing key = global `INGESTION_RATE_LIMIT` default.
pub const INGESTION_RATE_LIMIT_CACHE_KEY: &str = "ingestion_project_rate_limit";

/// Per-project override period (seconds) for the data-ingestion rate limit,
/// set out-of-band via valkey-cli:
/// `ingestion_project_rate_limit_period:{project_id}` = window length in
/// seconds. Missing key = global `INGESTION_RATE_LIMIT_PERIOD_SECS` default.
pub const INGESTION_RATE_LIMIT_PERIOD_CACHE_KEY: &str = "ingestion_project_rate_limit_period";

/// Per-project override N for the /v1/sql rate limit, set out-of-band via
/// valkey-cli: `sql_rate_limit:{project_id}` = N requests per the global
/// `RATE_LIMIT_PERIOD_SECS` window. Missing key = global `RATE_LIMIT` default.
pub const SQL_RATE_LIMIT_CACHE_KEY: &str = "sql_rate_limit";

/// `project_member:{project_id}:{user_id}` → bool (true and false both cached).
/// Shared with the frontend `PROJECT_MEMBER_CACHE_KEY` (`frontend/lib/cache.ts`),
/// which clears it on every membership change.
pub const PROJECT_MEMBER_CACHE_KEY: &str = "project_member";

/// `member_role:{workspace_id}:{user_id}` → `members_of_workspaces.member_role`.
/// Positive entries only; the frontend removes the key on role change and
/// membership removal (`frontend/lib/actions/workspace`).
pub const MEMBER_ROLE_CACHE_KEY: &str = "member_role";
// Static system-prompt extraction (LAM-1899), namespaced by
// `(project_id, prompt_hash)` — the naive signature — see
// `traces/static_sp_extraction/mod.rs`.
/// `naive_signature → Vec<{pattern, label}>` whose patterns' matches are the
/// prompt's dynamic parts. `_v2` abandons pre-label entries whose shape was a
/// bare `Vec<String>` — readers of the old key (the enterprise summarizer)
/// degrade to their raw-prompt fallback as those entries expire, instead of
/// failing to deserialize objects where strings were cached.
pub const STATIC_SP_REGEX_CACHE_KEY: &str = "static_sp_regex_v2";

// System-prompt version tracking (`Feature::StaticSpV2`) — the base layer
// the derived-artifact caches (static-part regexes, later user-task regexes)
// build on. Keyed by `(project_id, agent_hash)` — the first-sentence hash —
// except the memo, which is keyed by the full prompt's content hash. See
// `traces/sp_versioning/versions.rs`.
//
// `_v2` ABANDONS every pre-existing entry, for two reasons that both fail
// SILENTLY rather than as a deserialization error:
//
//   1. Blank lines stopped participating in `line_hashes`, so a v1 version's
//      stored line set contains hashes no new prompt can ever produce. The
//      subset match would never hit again, the full algorithm would run on
//      every prompt, and the dead versions would sit in the registry costing a
//      read apiece until the cap or TTL cleared them.
//   2. `WindowEntry` moved its line hashes out to a key of their own. A v1
//      blob still deserializes (serde ignores the dropped field), but every
//      entry in it references hashes that were never written to the new key —
//      so the window reads as unusable, and the pipeline mints one verbatim
//      version per prompt until the entries age out.
//
// Bumping all five together also makes the version counter start clean, which
// is what makes a post-deploy version count comparable to a local run.
/// `(project, agent_hash) → Vec<VersionEntry>` — live prompt versions,
/// newest first, capped at `SP_EXTRACTION_VERSION_CAP`.
pub const SYSTEM_PROMPT_VERSIONS_CACHE_KEY: &str = "system_prompt_versions_v2";

/// `(project, agent_hash, version_hash) → Vec<u64>` — the version's static
/// line-hash set, read by the cheap subset match.
pub const SYSTEM_PROMPT_VERSION_LINES_CACHE_KEY: &str = "system_prompt_version_lines_v2";

/// `(project, agent_hash, version_hash) → Vec<LabeledRegex>` — the version's
/// static-part removal regexes. Absent = generation pending/failed (readers
/// fall back to the raw prompt).
pub const SYSTEM_PROMPT_DYNAMIC_REGEXES_CACHE_KEY: &str = "system_prompt_dynamic_regexes_v2";

/// `(project, agent_hash) → Vec<WindowEntry>` — last N distinct prompts.
/// Metadata only: the line hashes live one key per prompt (below) so the
/// per-message read-modify-write on this blob doesn't carry them.
pub const SYSTEM_PROMPT_WINDOW_CACHE_KEY: &str = "system_prompt_window_v2";

/// `(project, agent_hash, full_prompt_hash) → Vec<u64>` — one window entry's
/// line hashes. Immutable for the life of the entry, and only read when the
/// full algorithm runs, which is why they are split off the window blob.
pub const SYSTEM_PROMPT_WINDOW_LINES_CACHE_KEY: &str = "system_prompt_window_lines";

/// `(project, agent_hash) → i64` — event time (epoch ms) of the agent's last
/// staleness probe. The value is the SPAN's `start_time`, not wall time, so the
/// interval is measured on the data's own timeline; the key's TTL only bounds
/// memory and deliberately is NOT the mechanism. Shared rather than
/// process-local so the interval means the same thing however many ingest pods
/// are running.
pub const SYSTEM_PROMPT_PROBE_CACHE_KEY: &str = "system_prompt_probe";

/// `(project, full_prompt_hash) → version_hash` — exact-bytes memo letting
/// the ingest producer skip classification for byte-identical repeats. `_v2`
/// with the rest: the value is a v1 version hash, which no longer names a live
/// version, so a hit would label spans with a version nothing can resolve.
pub const SYSTEM_PROMPT_VERSION_MEMO_CACHE_KEY: &str = "system_prompt_version_memo_v2";

/// Per-agent mint lock (`sp_versioning::versions::mint_lock_cache_key`).
pub const SYSTEM_PROMPT_VERSION_LOCK_CACHE_KEY: &str = "system_prompt_version_lock";

// User-template version tracking (`VersionKind::UserTemplate`): the same key
// families as the system-prompt ones above, keyed by `(project_id, agent_hash)`
// — the window is per agent — except the memo, which is keyed by the last-turn
// user text's content hash. See `traces/sp_versioning/kind.rs`.
pub const USER_TEMPLATE_VERSIONS_CACHE_KEY: &str = "user_template_versions";
pub const USER_TEMPLATE_VERSION_LINES_CACHE_KEY: &str = "user_template_version_lines";
pub const USER_TEMPLATE_WINDOW_CACHE_KEY: &str = "user_template_window";
pub const USER_TEMPLATE_WINDOW_LINES_CACHE_KEY: &str = "user_template_window_lines";
pub const USER_TEMPLATE_PROBE_CACHE_KEY: &str = "user_template_probe";
pub const USER_TEMPLATE_VERSION_MEMO_CACHE_KEY: &str = "user_template_version_memo";
pub const USER_TEMPLATE_VERSION_LOCK_CACHE_KEY: &str = "user_template_version_lock";

/// Per-version lock serializing the SP-regex extraction worker's agent run
/// (`static_sp_extraction::worker::run_lock_cache_key`).
pub const SYSTEM_PROMPT_REGEX_EXTRACTION_LOCK_CACHE_KEY: &str =
    "system_prompt_regex_extraction_lock";
/// Per-version marker set after a failed agent run; demand is ignored while it
/// lives (`static_sp_extraction::worker::cooldown_cache_key`).
pub const SYSTEM_PROMPT_REGEX_EXTRACTION_COOLDOWN_CACHE_KEY: &str =
    "system_prompt_regex_extraction_cooldown";

// Content dedup (`traces/dedup`). `s2` is scoped by the span's locality group
// (session, else trace) and backed by the content tables; the retired `s`
// prefix was project-scoped and backed the legacy `deduped_content` table, so
// its leftover keys must not suppress content inserts.
/// `s2:{project}:{group}:{hash}` — content row is durable in `trajectory_content`
/// or `unique_content`, which readers try in that order.
pub const DEDUP_STORAGE_SEEN_CACHE_KEY: &str = "s2";
/// `tn:{project}:{trace}:{hash}` — hash already recorded as a first occurrence
/// in the trace (`spans.*_new_message_indices`).
pub const DEDUP_TRACE_NEW_CACHE_KEY: &str = "tn";
/// `trace_session:{project}:{trace} → session_id` — lets an LLM span without
/// its own session join the trace's session group, and lets realtime route a
/// batch without a session id to the session channel. Written by the ingest
/// producer, the one producer-side Redis write in the dedup path.
pub const TRACE_SESSION_HINT_CACHE_KEY: &str = "trace_session";

// Debugger replay cache (LAM-1715). Concrete Redis keys are namespaced by
// `(project_id, replay_trace_id)` — see `traces/debug_cache.rs`.
pub const DEBUGGER_CACHE_KEY: &str = "debugger_replay_cache";
pub const DEBUGGER_CACHE_READY_KEY: &str = "debugger_replay_ready";
pub const DEBUGGER_CACHE_LOCK_KEY: &str = "debugger_replay_lock";

/// `sql_observed_keys:{project_id}:{policy hash}` → the custom `spans.attributes` and
/// `traces.metadata` keys sampled for the MCP `get_sql_schema` tool (`sql/observed_keys.rs`).
/// Per policy because trace filters scope the sampled rows. Expires by TTL only.
pub const SQL_OBSERVED_KEYS_CACHE_KEY: &str = "sql_observed_keys";
/// `sql_observed_keys_lock:{project_id}:{policy hash}`: held while that sample runs.
pub const SQL_OBSERVED_KEYS_LOCK_CACHE_KEY: &str = "sql_observed_keys_lock";
