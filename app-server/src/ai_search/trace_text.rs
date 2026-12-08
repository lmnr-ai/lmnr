//! Compresses a trace's `trajectory_content` messages into the text that gets
//! embedded, within a token budget the embedding model accepts.
//!
//! Each message is split into items: user messages, agent replies, agent tool
//! calls, tool results and system prompts. The budget is filled in that order
//! of kind (every user message first, then every reply, ...), each kind in
//! trajectory order. The item that crosses the budget is trimmed to what is
//! left, and everything after it is dropped. Kept items are rendered back in
//! trajectory order, so the text still reads as the run.
//!
//! Ids, part types, signatures and base64 payloads are left out of the text:
//! they would only add noise to the vector.
//!
//! Tokens are counted with `cl100k_base`, the tokenizer of OpenAI's
//! `text-embedding-3-*`, so the budget is exact for them (an estimate for any
//! other model). Characters per token vary too much to guess: ids and escaped
//! JSON run near two, prose near four.

use serde_json::{Map, Value};
use tiktoken_rs::{CoreBPE, cl100k_base_singleton};

use crate::{ch::trajectory_content::TOOL_DEFINITIONS_ROLE, traces::prompt_hash::Role};

/// Keys whose values are identifiers or provider plumbing, never content.
const SKIP_KEYS: &[&str] = &[
    "role",
    "type",
    "id",
    "tool_use_id",
    "tool_call_id",
    "call_id",
    "signature",
    "thought_signature",
    "thoughtSignature",
    "cache_control",
    "providerOptions",
    "provider_options",
    "providerMetadata",
    "index",
    "image_url",
    "source",
    "mime_type",
    "mimeType",
    "media_type",
];

const ARG_KEYS: &[&str] = &["input", "arguments", "args"];

/// Part types that carry a tool's result inside a user or assistant message.
const TOOL_RESULT_TYPES: &[&str] = &["tool_result", "function_call_output", "tool-result"];
/// Gemini's key for the same.
const TOOL_RESULT_KEYS: &[&str] = &["functionResponse", "function_response"];

/// Label and newline of each rendered item.
const ITEM_OVERHEAD_TOKENS: usize = 4;
/// No token is longer than this many characters in practice, so a prefix this
/// many times the budget holds every token that could fit. Bounds the work of
/// tokenizing a huge tool result only to cut it.
const MAX_CHARS_PER_TOKEN: usize = 32;
/// An item is not trimmed below this; the budget left is then wasted instead.
const MIN_TRIMMED_TOKENS: usize = 32;
const PREVIEW_CHARS: usize = 600;

/// Kinds of item, in the order they fill the budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    User,
    Reply,
    ToolCall,
    ToolResult,
    System,
}

impl Kind {
    const FILL_ORDER: [Kind; 5] = [
        Kind::User,
        Kind::Reply,
        Kind::ToolCall,
        Kind::ToolResult,
        Kind::System,
    ];

    fn label(self) -> &'static str {
        match self {
            Kind::User => "User: ",
            Kind::Reply => "Assistant: ",
            Kind::ToolCall => "Tool call ",
            Kind::ToolResult => "Tool result: ",
            Kind::System => "System: ",
        }
    }
}

/// One `trajectory_content` row, in trajectory order.
pub struct Message<'a> {
    pub content: &'a str,
    pub role: i8,
    pub is_output: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    kind: Kind,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fate {
    Kept,
    /// The prefix that fits.
    Trimmed(String),
    Dropped,
}

#[derive(Debug, Clone)]
pub struct Compressed {
    pub text: String,
    pub tokens: usize,
}

/// `None` when the trace has nothing to embed.
pub fn compress(messages: &[Message], budget_tokens: usize) -> Option<Compressed> {
    // A message often appears twice: as one LLM call's output and in the next
    // call's input, serialized differently, so `trajectory_content` keeps both.
    let mut seen = std::collections::HashSet::new();
    let items: Vec<Item> = messages
        .iter()
        .flat_map(split)
        .filter(|item| seen.insert((item.kind, item.text.clone())))
        .collect();
    if items.is_empty() {
        return None;
    }
    let bpe = cl100k_base_singleton();
    let fates = fill(bpe, &items, budget_tokens);

    let mut lines = Vec::new();
    for (item, fate) in items.iter().zip(&fates) {
        match fate {
            Fate::Kept => lines.push(format!("{}{}", item.kind.label(), item.text)),
            Fate::Trimmed(prefix) => lines.push(format!("{}{prefix} …", item.kind.label())),
            Fate::Dropped => {}
        }
    }
    let mut text = lines.join("\n");
    // The per-item overhead is a bound, not a count; never send more than the budget.
    let mut tokens = bpe.encode_ordinary(&text);
    if tokens.len() > budget_tokens {
        tokens.truncate(budget_tokens);
        text = decode_prefix(bpe, &tokens);
        tokens = bpe.encode_ordinary(&text);
    }
    if text.trim().is_empty() {
        return None;
    }
    Some(Compressed {
        tokens: tokens.len(),
        text,
    })
}

/// What the UI shows for a matched trace: the first user message of its
/// compressed text, else its first item, on one line.
pub fn preview(text: &str) -> String {
    // An item spans several lines when its text does; it ends where the next
    // labeled line starts.
    let is_item_start = |l: &str| Kind::FILL_ORDER.iter().any(|k| l.starts_with(k.label()));
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with(Kind::User.label()))
        .unwrap_or(0);
    let end = lines
        .iter()
        .skip(start + 1)
        .position(|l| is_item_start(l))
        .map_or(lines.len(), |i| start + 1 + i);
    let item = lines.get(start..end).unwrap_or_default().join(" ");
    let item = item.split_whitespace().collect::<Vec<_>>().join(" ");
    take_chars(&item, PREVIEW_CHARS).to_string()
}

fn fill(bpe: &CoreBPE, items: &[Item], budget_tokens: usize) -> Vec<Fate> {
    let mut fates = vec![Fate::Dropped; items.len()];
    let mut remaining = budget_tokens;
    'fill: for kind in Kind::FILL_ORDER {
        for (i, item) in items.iter().enumerate().filter(|(_, it)| it.kind == kind) {
            let head = take_chars(&item.text, remaining * MAX_CHARS_PER_TOKEN);
            let tokens = bpe.encode_ordinary(head);
            let whole = head.len() == item.text.len();
            if whole && tokens.len() + ITEM_OVERHEAD_TOKENS <= remaining {
                fates[i] = Fate::Kept;
                remaining -= tokens.len() + ITEM_OVERHEAD_TOKENS;
                continue;
            }
            // One token for the " …" that marks the cut.
            let room = remaining.saturating_sub(ITEM_OVERHEAD_TOKENS + 1);
            if room >= MIN_TRIMMED_TOKENS {
                fates[i] = Fate::Trimmed(decode_prefix(bpe, &tokens[..room.min(tokens.len())]));
            }
            break 'fill;
        }
    }
    fates
}

/// The text of `tokens`. A cut can split a multi-byte character across
/// tokens; dropping up to three tokens finds a boundary.
fn decode_prefix(bpe: &CoreBPE, tokens: &[u32]) -> String {
    for drop in 0..4.min(tokens.len() + 1) {
        if let Ok(text) = bpe.decode(&tokens[..tokens.len() - drop]) {
            return text;
        }
    }
    String::new()
}

/// The items of one message: its own text under the role's kind, then each
/// tool call and each embedded tool result as an item of its own.
fn split(message: &Message) -> Vec<Item> {
    let base = match message.role {
        TOOL_DEFINITIONS_ROLE => return Vec::new(),
        _ if message.is_output => Kind::Reply,
        r if r == Role::System as i8 => Kind::System,
        r if r == Role::User as i8 => Kind::User,
        r if r == Role::Tool as i8 => Kind::ToolResult,
        _ => Kind::Reply,
    };
    let mut items = Vec::new();
    let mut own = Vec::new();
    match serde_json::from_str::<Value>(message.content) {
        Ok(value) => walk(&value, &mut own, &mut items),
        Err(_) => own.push(message.content.to_string()),
    }
    let own = join(&own);
    if !own.is_empty() {
        items.insert(
            0,
            Item {
                kind: base,
                text: own,
            },
        );
    }
    items
}

fn walk(value: &Value, own: &mut Vec<String>, items: &mut Vec<Item>) {
    match value {
        Value::String(s) => {
            // Some SDKs store a message's parts as a JSON-encoded string, so
            // tool results would otherwise read as user text.
            if let Some(inner) = parse_json_string(s) {
                walk(&inner, own, items);
            } else if !looks_like_base64(s) {
                own.push(s.clone());
            }
        }
        Value::Array(values) => values.iter().for_each(|v| walk(v, own, items)),
        Value::Object(map) => {
            if let Some(call) = tool_call(map) {
                items.push(Item {
                    kind: Kind::ToolCall,
                    text: call,
                });
                return;
            }
            if is_tool_result(map) {
                let mut parts = Vec::new();
                let mut nested = Vec::new();
                walk_fields(map, &mut parts, &mut nested);
                parts.extend(nested.into_iter().map(|i| i.text));
                let text = join(&parts);
                if !text.is_empty() {
                    items.push(Item {
                        kind: Kind::ToolResult,
                        text,
                    });
                }
                return;
            }
            walk_fields(map, own, items);
        }
        Value::Number(n) => own.push(n.to_string()),
        Value::Bool(_) | Value::Null => {}
    }
}

fn walk_fields(map: &Map<String, Value>, own: &mut Vec<String>, items: &mut Vec<Item>) {
    for (key, v) in map {
        if !SKIP_KEYS.contains(&key.as_str()) {
            walk(v, own, items);
        }
    }
}

fn tool_call(map: &Map<String, Value>) -> Option<String> {
    // OpenAI nests the call under `function`.
    let call = match map.get("function") {
        Some(Value::Object(f)) => f,
        _ => map,
    };
    let name = call.get("name").and_then(Value::as_str)?;
    let args = ARG_KEYS.iter().find_map(|k| call.get(*k))?;
    // OpenAI sends arguments as a JSON string, Anthropic as an object.
    let args = match args {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    Some(format!("{name}({args})"))
}

fn is_tool_result(map: &Map<String, Value>) -> bool {
    map.get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| TOOL_RESULT_TYPES.contains(&t))
        || TOOL_RESULT_KEYS.iter().any(|k| map.contains_key(*k))
}

fn join(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `s` as JSON when it holds an array or object.
fn parse_json_string(s: &str) -> Option<Value> {
    let t = s.trim_start();
    if !(t.starts_with('[') || t.starts_with('{')) {
        return None;
    }
    serde_json::from_str::<Value>(s)
        .ok()
        .filter(|v| v.is_array() || v.is_object())
}

fn looks_like_base64(s: &str) -> bool {
    s.len() > 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'))
}

fn take_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: i8 = Role::User as i8;
    const ASSISTANT: i8 = Role::Assistant as i8;
    const TOOL: i8 = Role::Tool as i8;
    const SYSTEM: i8 = Role::System as i8;

    fn msg(content: &str, role: i8) -> Message<'_> {
        Message {
            content,
            role,
            is_output: false,
        }
    }

    fn items(m: &Message) -> Vec<(Kind, String)> {
        split(m).into_iter().map(|i| (i.kind, i.text)).collect()
    }

    #[test]
    fn splits_anthropic_text_and_tool_use() {
        let content = r#"{"role":"assistant","content":[{"type":"text","text":"Checking."},{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]}"#;
        assert_eq!(
            items(&msg(content, ASSISTANT)),
            vec![
                (Kind::Reply, "Checking.".to_string()),
                (Kind::ToolCall, r#"Bash({"command":"ls"})"#.to_string()),
            ]
        );
    }

    #[test]
    fn splits_openai_tool_calls_and_tool_results() {
        let call = r#"{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"get_user","arguments":"{\"id\":7}"}}]}"#;
        assert_eq!(
            items(&msg(call, ASSISTANT)),
            vec![(Kind::ToolCall, r#"get_user({"id":7})"#.to_string())]
        );
        let result = r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"exit 0"}]}"#;
        assert_eq!(
            items(&msg(result, USER)),
            vec![(Kind::ToolResult, "exit 0".to_string())]
        );
        assert_eq!(
            items(&msg(r#"{"role":"tool","content":"42"}"#, TOOL)),
            vec![(Kind::ToolResult, "42".to_string())]
        );
    }

    #[test]
    fn decodes_parts_stored_as_a_json_string() {
        let content = r#"{"role":"user","content":"[{\"type\":\"tool_result\",\"tool_use_id\":\"c1\",\"content\":[{\"type\":\"text\",\"text\":\"{\\\"rows\\\":[1]}\"}]}]"}"#;
        assert_eq!(
            items(&msg(content, USER)),
            vec![(Kind::ToolResult, "1".to_string())]
        );
    }

    #[test]
    fn keeps_one_copy_of_a_repeated_message() {
        let output = r#"{"role":"assistant","content":"Done.","tool_calls":[]}"#;
        let input = r#"{"content":[{"type":"text","text":"Done."}],"role":"assistant"}"#;
        let out = compress(
            &[
                msg("go", USER),
                msg(output, ASSISTANT),
                msg(input, ASSISTANT),
            ],
            100,
        )
        .unwrap();
        assert_eq!(out.text, "User: go\nAssistant: Done.");
    }

    #[test]
    fn drops_base64_tool_definitions_and_empty_messages() {
        let image = format!(
            r#"{{"role":"user","content":[{{"type":"image","data":"{}"}}]}}"#,
            "A".repeat(400)
        );
        assert!(split(&msg(&image, USER)).is_empty());
        assert!(split(&msg(r#"{"role":"user","content":""}"#, USER)).is_empty());
        assert!(split(&msg(r#"[{"name":"t"}]"#, TOOL_DEFINITIONS_ROLE)).is_empty());
        assert!(compress(&[msg(r#"{"content":""}"#, USER)], 100).is_none());
    }

    #[test]
    fn fills_by_kind_trims_the_crossing_item_and_renders_in_order() {
        let system = "s".repeat(300);
        let big_result = "r".repeat(3000);
        let messages = [
            msg(&system, SYSTEM),
            msg("fix the failing test", USER),
            msg(
                r#"{"content":[{"type":"tool_use","name":"run_tests","input":{}}]}"#,
                ASSISTANT,
            ),
            msg(&big_result, TOOL),
            msg("fixed the auth bug", ASSISTANT),
            msg("12 passed", TOOL),
        ];
        // User, reply and call fit; the first result is trimmed to the rest,
        // so the second result and the system prompt are dropped.
        let out = compress(&messages, 300).unwrap();
        let lines: Vec<&str> = out.text.lines().collect();
        assert_eq!(lines[0], "User: fix the failing test");
        assert_eq!(lines[1], "Tool call run_tests({})");
        assert!(lines[2].starts_with("Tool result: rrr") && lines[2].ends_with(" …"));
        assert_eq!(lines[3], "Assistant: fixed the auth bug");
        assert_eq!(lines.len(), 4);
        assert!(out.tokens <= 300);
        assert_eq!(preview(&out.text), "User: fix the failing test");
    }

    #[test]
    fn preview_keeps_a_multi_line_user_message_on_one_line() {
        let text =
            "System: be brief\nUser: User:\nWhat are my\n  most expensive traces?\nAssistant: Here";
        assert_eq!(
            preview(text),
            "User: User: What are my most expensive traces?"
        );
    }

    #[test]
    fn never_exceeds_the_budget_on_dense_content() {
        // Ids tokenize at about two characters a token.
        let ids: Vec<String> = (0..400)
            .map(|i| format!("0b44bd62-19de-dfda-{i:04}-0f6a9c7e2b1d"))
            .collect();
        let result = serde_json::json!({"role": "tool", "content": ids}).to_string();
        let messages = [
            msg("find ids", USER),
            msg(&result, TOOL),
            msg(&result, TOOL),
        ];
        let out = compress(&messages, 1000).unwrap();
        assert!(out.tokens <= 1000, "{} tokens", out.tokens);
        assert!(out.tokens > 900, "budget mostly used: {}", out.tokens);
        assert_eq!(
            out.tokens,
            cl100k_base_singleton().encode_ordinary(&out.text).len()
        );
    }

    #[test]
    fn trims_on_a_character_boundary() {
        let bpe = cl100k_base_singleton();
        let tokens = bpe.encode_ordinary("日本語のテキスト");
        for n in 0..=tokens.len() {
            let text = decode_prefix(bpe, &tokens[..n]);
            assert!("日本語のテキスト".starts_with(&text));
        }
    }
}
