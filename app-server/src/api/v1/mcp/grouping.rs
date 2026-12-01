//! Groups MCP tool calls into sessions and turns (one trace per turn).
//!
//! Every client goes through the same check: the first ID it sends wins, in a fixed order. A
//! session comes only from a client ID; a call without one belongs to no session. Turns fall back
//! to timing when the client sends no turn ID. Sessions and turns are scoped by the caller (user
//! or API key), so two callers never share one. A client turn ID becomes the trace ID by hashing
//! it with that scope, so every server copy derives the same trace without coordinating; only
//! timing-based turns live in the shared cache.

use std::time::Duration;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    cache::{
        Cache, CacheTrait, LockClaim,
        keys::{MCP_QUIET_TURN_CACHE_KEY, MCP_TURN_LAST_CALL_CACHE_KEY},
    },
    instrumentation::spans::SpanContextCarrier,
};

/// A turn without any client ID ends after this long without a call.
const TURN_QUIET_GAP_SECS: u64 = 60;
/// A turn with a client ID is over after this long without a call: it can pause longer than the
/// quiet gap and still be the same turn.
const CLIENT_TURN_QUIET_SECS: u64 = 3 * 60;
/// Outlives the longest wait before a turn's end is checked (`turn_end_wait`).
const TURN_LAST_CALL_TTL_SECS: u64 = 10 * 60;
/// Client IDs are opaque; anything longer than this is cut before it is stored on a span.
const MAX_KEY_LEN: usize = 256;

const META_CODEX_THREAD: &str = "threadId";
const META_CODEX_TURN: &str = "x-codex-turn-metadata";
const META_VSCODE_CONVERSATION: &str = "vscode.conversationId";
const META_VSCODE_REQUEST: &str = "vscode.requestId";
const META_OPENAI_SESSION: &str = "openai/session";
/// Antigravity's top-level conversation; a subagent conversation keeps its parent's.
const META_ANTIGRAVITY_ROOT_CONVERSATION: &str = "antigravity.google/root_conversation_id";
const META_ANTIGRAVITY_CONVERSATION: &str = "antigravity.google/conversation_id";
const META_AI_INVOCATION: &str = "io.modelcontextprotocol/aiInvocation";
const META_TRACEPARENT: &str = "traceparent";

/// Where a session ID came from, most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionSource {
    CodexThread,
    VscodeConversation,
    OpenaiSession,
    AntigravityConversation,
}

impl SessionSource {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::CodexThread => "codex_thread_id",
            Self::VscodeConversation => "vscode_conversation_id",
            Self::OpenaiSession => "openai_session",
            Self::AntigravityConversation => "antigravity_conversation_id",
        }
    }
}

/// Where a turn ID came from, most specific first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnSource {
    AiInvocation,
    CodexTurn,
    VscodeRequest,
    Traceparent,
    /// No ID: calls less than [`TURN_QUIET_GAP_SECS`] apart share a turn.
    QuietGap,
}

impl TurnSource {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::AiInvocation => "ai_invocation_turn_id",
            Self::CodexTurn => "codex_turn_id",
            Self::VscodeRequest => "vscode_request_id",
            Self::Traceparent => "traceparent",
            Self::QuietGap => "quiet_gap",
        }
    }
}

/// What one tool call carries that can identify its session and turn.
pub(super) struct CallSignals<'a> {
    /// Caller identity: `user:<id>` or `api_key:<id>`.
    pub caller: &'a str,
    /// The request's `_meta`.
    pub meta: &'a Map<String, Value>,
    pub traceparent: Option<&'a str>,
    pub client_name: Option<&'a str>,
    pub user_agent: Option<&'a str>,
}

/// A session the client named.
#[derive(Debug)]
pub(super) struct Session {
    /// Caller-scoped session ID, what Laminar groups sessions by.
    pub id: String,
    /// The client's own session value, before scoping.
    pub key: String,
    pub source: SessionSource,
}

/// The session and turn a call belongs to.
#[derive(Debug)]
pub(super) struct Grouping {
    /// `None` when the client sends no session ID.
    pub session: Option<Session>,
    pub trace_id: Uuid,
    pub turn_source: TurnSource,
    /// The cache entry holding a quiet-gap turn, extended again when the call ends.
    pub quiet_turn_key: Option<String>,
}

impl Grouping {
    /// `<session source>/<turn source>`, one value to compare grouping quality per client.
    pub(super) fn source(&self) -> String {
        let session = self
            .session
            .as_ref()
            .map_or("none", |session| session.source.as_str());
        format!("{session}/{}", self.turn_source.as_str())
    }
}

pub(super) async fn resolve(cache: &Cache, signals: &CallSignals<'_>) -> Grouping {
    let session = session_key(signals).map(|(source, key)| Session {
        id: scoped_id(&[signals.caller, source.as_str(), &key]).to_string(),
        key: truncate(key),
        source,
    });
    // Without a session, a caller's calls from one client share turns.
    let scope = match &session {
        Some(session) => session.id.clone(),
        None => scoped_id(&[
            signals.caller,
            signals.client_name.unwrap_or_default(),
            signals.user_agent.unwrap_or_default(),
        ])
        .to_string(),
    };

    let (turn_source, trace_id, quiet_turn_key) = match turn_key(signals) {
        Some((source, turn)) => (source, scoped_id(&[&scope, source.as_str(), &turn]), None),
        None => {
            let key = format!("{MCP_QUIET_TURN_CACHE_KEY}:{scope}");
            let trace_id = claim(cache, &key, Uuid::new_v4(), TURN_QUIET_GAP_SECS).await;
            (TurnSource::QuietGap, trace_id, Some(key))
        }
    };

    Grouping {
        session,
        trace_id,
        turn_source,
        quiet_turn_key,
    }
}

/// Restart the quiet gap of turn `trace_id` when one of its calls ends. A call longer than the
/// gap outlives the entry, and `set_ttl` can't recreate it, so this claims it again: a missing
/// entry comes back for this turn, and one a newer turn already holds is extended instead.
pub(super) async fn end_quiet_turn_call(cache: &Cache, key: &str, trace_id: Uuid) {
    claim(cache, key, trace_id, TURN_QUIET_GAP_SECS).await;
}

/// How long after a call ends to check whether its turn is over: a little past the point where
/// a later call would have joined the turn.
pub(super) fn turn_end_wait(turn_source: TurnSource) -> Duration {
    let quiet = match turn_source {
        TurnSource::QuietGap => TURN_QUIET_GAP_SECS,
        _ => CLIENT_TURN_QUIET_SECS,
    };
    Duration::from_secs(quiet + 10)
}

/// Mark `call` as the most recently ended call of turn `trace_id`.
pub(super) async fn record_last_call(cache: &Cache, trace_id: Uuid, call: Uuid) {
    let key = format!("{MCP_TURN_LAST_CALL_CACHE_KEY}:{trace_id}");
    if let Err(e) = cache
        .insert_with_ttl(&key, call.to_string(), TURN_LAST_CALL_TTL_SECS)
        .await
    {
        log::warn!("Failed to record MCP turn call {key}: {e}");
    }
}

/// Whether `call` is still the most recently ended call of turn `trace_id`. A cache failure
/// reads as no, so the turn gets no end rather than one per call.
pub(super) async fn is_last_call(cache: &Cache, trace_id: Uuid, call: Uuid) -> bool {
    let key = format!("{MCP_TURN_LAST_CALL_CACHE_KEY}:{trace_id}");
    match cache.get::<String>(&key).await {
        Ok(last) => last == Some(call.to_string()),
        Err(e) => {
            log::warn!("Failed to read MCP turn call {key}: {e}");
            false
        }
    }
}

/// Push back the end of a quiet-gap turn or idle session to `ttl` from now.
async fn extend(cache: &Cache, key: &str, ttl: u64) {
    if let Err(e) = cache.set_ttl(key, ttl).await {
        log::warn!("Failed to extend MCP grouping entry {key}: {e}");
    }
}

/// `Mcp-Session-Id` is not a session key: it names a connection, and some clients open one per
/// call (Devin) or per run (`cursor-agent -p`), which would make every call its own session.
fn session_key(signals: &CallSignals<'_>) -> Option<(SessionSource, String)> {
    let meta = signals.meta;
    if let Some(thread) = meta_id(meta.get(META_CODEX_THREAD)) {
        Some((SessionSource::CodexThread, thread))
    } else if let Some(conversation) = meta_id(meta.get(META_VSCODE_CONVERSATION)) {
        Some((SessionSource::VscodeConversation, conversation))
    } else if let Some(session) = meta_id(meta.get(META_OPENAI_SESSION)) {
        Some((SessionSource::OpenaiSession, session))
    } else if let Some(conversation) = meta_id(meta.get(META_ANTIGRAVITY_ROOT_CONVERSATION))
        .or_else(|| meta_id(meta.get(META_ANTIGRAVITY_CONVERSATION)))
    {
        Some((SessionSource::AntigravityConversation, conversation))
    } else {
        None
    }
}

fn turn_key(signals: &CallSignals<'_>) -> Option<(TurnSource, String)> {
    let meta = signals.meta;
    if let Some(turn) = meta_id(
        meta.get(META_AI_INVOCATION)
            .and_then(|invocation| invocation.get("turnId")),
    ) {
        Some((TurnSource::AiInvocation, turn))
    } else if let Some(turn) = codex_turn_id(meta.get(META_CODEX_TURN)) {
        Some((TurnSource::CodexTurn, turn))
    } else if let Some(request) = meta_id(meta.get(META_VSCODE_REQUEST)) {
        Some((TurnSource::VscodeRequest, request))
    } else {
        meta.get(META_TRACEPARENT)
            .and_then(Value::as_str)
            .or(signals.traceparent)
            .and_then(SpanContextCarrier::from_w3c_traceparent)
            .map(|parent| (TurnSource::Traceparent, format!("{:032x}", parent.trace_id)))
    }
}

/// `x-codex-turn-metadata` is an object with `turn_id`, or the same object as a JSON string.
fn codex_turn_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => {
            let parsed: Value = serde_json::from_str(text).ok()?;
            meta_id(parsed.get("turn_id"))
        }
        value => meta_id(value.get("turn_id")),
    }
}

/// A non-empty string or number ID.
fn meta_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(id) if !id.is_empty() => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Take `key` for `candidate`, or join the ID already there and extend it by `ttl`.
async fn claim(cache: &Cache, key: &str, candidate: Uuid, ttl: u64) -> Uuid {
    let held = match cache
        .try_acquire_lock_with_owner(key, &candidate.to_string(), ttl)
        .await
    {
        Ok(LockClaim::Acquired) => return candidate,
        Ok(LockClaim::Held(owner)) => owner.and_then(|owner| Uuid::parse_str(&owner).ok()),
        Err(e) => {
            log::warn!("Failed to claim MCP grouping entry {key}: {e}");
            return candidate;
        }
    };
    match held {
        Some(existing) => {
            extend(cache, key, ttl).await;
            existing
        }
        None => {
            if let Err(e) = cache.insert_with_ttl(key, candidate.to_string(), ttl).await {
                log::warn!("Failed to replace MCP grouping entry {key}: {e}");
            }
            candidate
        }
    }
}

/// A UUID from the SHA-256 of `parts`, each length-prefixed so no two lists hash alike.
fn scoped_id(parts: &[&str]) -> Uuid {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}

fn truncate(mut value: String) -> String {
    if value.len() > MAX_KEY_LEN {
        let mut end = MAX_KEY_LEN;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    value
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::cache::in_memory::InMemoryCache;

    fn session(grouping: &Grouping) -> &Session {
        grouping.session.as_ref().expect("a session")
    }

    const CALLER: &str = "user:00000000-0000-0000-0000-000000000001";

    fn signals<'a>(meta: &'a Map<String, Value>) -> CallSignals<'a> {
        CallSignals {
            caller: CALLER,
            meta,
            traceparent: None,
            client_name: Some("client"),
            user_agent: Some("agent/1.0"),
        }
    }

    fn meta(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn cache() -> Cache {
        Cache::InMemory(InMemoryCache::new(None))
    }

    #[tokio::test]
    async fn codex_ids_group_into_exact_turns() {
        let cache = cache();
        let first = meta(json!({
            "threadId": "thread-1",
            "callId": "call-1",
            "x-codex-turn-metadata": { "turn_id": "turn-1" },
        }));
        let second = meta(json!({
            "threadId": "thread-1",
            "callId": "call-2",
            "x-codex-turn-metadata": "{\"turn_id\":\"turn-1\"}",
        }));
        let next_turn = meta(json!({
            "threadId": "thread-1",
            "x-codex-turn-metadata": { "turn_id": "turn-2" },
        }));
        let a = resolve(&cache, &signals(&first)).await;
        let b = resolve(&cache, &signals(&second)).await;
        let c = resolve(&cache, &signals(&next_turn)).await;
        assert_eq!(session(&a).source, SessionSource::CodexThread);
        assert_eq!(a.turn_source, TurnSource::CodexTurn);
        assert_eq!(session(&a).id, session(&b).id);
        assert_eq!(a.trace_id, b.trace_id);
        assert_eq!(session(&a).id, session(&c).id);
        assert_ne!(a.trace_id, c.trace_id);
        assert_eq!(a.source(), "codex_thread_id/codex_turn_id");
    }

    #[tokio::test]
    async fn vscode_ids_group_into_exact_turns() {
        let cache = cache();
        let call = meta(json!({ "vscode.conversationId": "c-1", "vscode.requestId": "r-1" }));
        let a = resolve(&cache, &signals(&call)).await;
        let b = resolve(&cache, &signals(&call)).await;
        assert_eq!(session(&a).source, SessionSource::VscodeConversation);
        assert_eq!(a.turn_source, TurnSource::VscodeRequest);
        assert_eq!(a.trace_id, b.trace_id);
        assert!(a.quiet_turn_key.is_none());
    }

    #[tokio::test]
    async fn antigravity_conversation_names_the_session() {
        let cache = cache();
        let turn = |root: &str, conversation: &str| {
            meta(json!({
                "antigravity.google/root_conversation_id": root,
                "antigravity.google/conversation_id": conversation,
            }))
        };
        let parent = resolve(&cache, &signals(&turn("conv-1", "conv-1"))).await;
        let subagent = resolve(&cache, &signals(&turn("conv-1", "sub-1"))).await;
        let other = resolve(&cache, &signals(&turn("conv-2", "conv-2"))).await;
        assert_eq!(
            session(&parent).source,
            SessionSource::AntigravityConversation
        );
        assert_eq!(session(&parent).id, session(&subagent).id);
        assert_ne!(session(&parent).id, session(&other).id);

        let only_conversation = meta(json!({ "antigravity.google/conversation_id": "conv-3" }));
        let fallback = resolve(&cache, &signals(&only_conversation)).await;
        assert_eq!(
            session(&fallback).source,
            SessionSource::AntigravityConversation
        );
        assert_eq!(session(&fallback).key, "conv-3");
    }

    #[tokio::test]
    async fn only_the_last_call_ends_the_turn() {
        let cache = cache();
        let trace_id = Uuid::new_v4();
        let (first, last) = (Uuid::new_v4(), Uuid::new_v4());
        record_last_call(&cache, trace_id, first).await;
        record_last_call(&cache, trace_id, last).await;
        assert!(!is_last_call(&cache, trace_id, first).await);
        assert!(is_last_call(&cache, trace_id, last).await);
        assert!(!is_last_call(&cache, Uuid::new_v4(), last).await);
        assert!(turn_end_wait(TurnSource::CodexTurn) > turn_end_wait(TurnSource::QuietGap));
    }

    #[tokio::test]
    async fn ids_are_scoped_by_caller() {
        let cache = cache();
        let call =
            meta(json!({ "threadId": "thread-1", "x-codex-turn-metadata": { "turn_id": "t" } }));
        let mine = resolve(&cache, &signals(&call)).await;
        let theirs = resolve(
            &cache,
            &CallSignals {
                caller: "api_key:00000000-0000-0000-0000-000000000002",
                ..signals(&call)
            },
        )
        .await;
        assert_ne!(session(&mine).id, session(&theirs).id);
        assert_ne!(mine.trace_id, theirs.trace_id);
    }

    #[tokio::test]
    async fn the_first_known_id_wins() {
        let cache = cache();
        let call = meta(json!({
            "openai/session": "s-1",
            "vscode.conversationId": "c-1",
            "io.modelcontextprotocol/aiInvocation": { "turnId": "t-1" },
            "vscode.requestId": "r-1",
        }));
        let grouping = resolve(&cache, &signals(&call)).await;
        assert_eq!(session(&grouping).source, SessionSource::VscodeConversation);
        assert_eq!(session(&grouping).key, "c-1");
        assert_eq!(grouping.turn_source, TurnSource::AiInvocation);
    }

    #[tokio::test]
    async fn traceparent_names_the_turn() {
        let cache = cache();
        let empty = Map::new();
        let header = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let from_header = resolve(
            &cache,
            &CallSignals {
                traceparent: Some(header),
                ..signals(&empty)
            },
        )
        .await;
        let in_meta = meta(json!({ "traceparent": header }));
        let from_meta = resolve(&cache, &signals(&in_meta)).await;
        assert!(from_header.session.is_none());
        assert_eq!(from_header.turn_source, TurnSource::Traceparent);
        assert_eq!(from_header.trace_id, from_meta.trace_id);
    }

    #[tokio::test]
    async fn calls_without_ids_share_a_quiet_turn_and_no_session() {
        let cache = cache();
        let empty = Map::new();
        let a = resolve(&cache, &signals(&empty)).await;
        let b = resolve(&cache, &signals(&empty)).await;
        assert!(a.session.is_none());
        assert_eq!(a.turn_source, TurnSource::QuietGap);
        assert_eq!(a.trace_id, b.trace_id);
        assert!(a.quiet_turn_key.is_some());
        assert_eq!(a.source(), "none/quiet_gap");

        let other_caller = resolve(
            &cache,
            &CallSignals {
                caller: "api_key:00000000-0000-0000-0000-000000000002",
                ..signals(&empty)
            },
        )
        .await;
        assert_ne!(a.trace_id, other_caller.trace_id);

        let other_client = resolve(
            &cache,
            &CallSignals {
                client_name: Some("other"),
                ..signals(&empty)
            },
        )
        .await;
        assert_ne!(a.trace_id, other_client.trace_id);
    }

    /// A call longer than the gap outlives the entry; its end brings the turn back.
    #[tokio::test]
    async fn a_long_call_keeps_its_quiet_turn() {
        let cache = cache();
        let empty = Map::new();
        let long_call = resolve(&cache, &signals(&empty)).await;
        let key = long_call.quiet_turn_key.clone().unwrap();
        cache.remove(&key).await.unwrap();

        end_quiet_turn_call(&cache, &key, long_call.trace_id).await;
        let next = resolve(&cache, &signals(&empty)).await;
        assert_eq!(next.trace_id, long_call.trace_id);
    }

    /// A call ending after a newer turn started leaves that turn alone.
    #[tokio::test]
    async fn a_late_call_end_keeps_the_newer_turn() {
        let cache = cache();
        let empty = Map::new();
        let old = resolve(&cache, &signals(&empty)).await;
        let key = old.quiet_turn_key.clone().unwrap();
        cache.remove(&key).await.unwrap();
        let newer = resolve(&cache, &signals(&empty)).await;
        assert_ne!(newer.trace_id, old.trace_id);

        end_quiet_turn_call(&cache, &key, old.trace_id).await;
        let next = resolve(&cache, &signals(&empty)).await;
        assert_eq!(next.trace_id, newer.trace_id);
    }

    #[test]
    fn scoped_ids_do_not_collide_across_part_boundaries() {
        assert_ne!(scoped_id(&["ab", "c"]), scoped_id(&["a", "bc"]));
        assert_eq!(scoped_id(&["a", "b"]), scoped_id(&["a", "b"]));
    }
}
