//! Content that a converter builds once and many spans refer to.
//!
//! The spans of one agent run repeat its history: call `n` reads everything
//! calls `1..n` read. A converter that knows this hands the producer references
//! ([`SharedContent`]) instead of a copy per span, so each message is
//! normalized, hashed and measured once. The verdicts come out the same as from
//! the spans' own `input` and tool attributes, and nothing here rides the wire.

use std::{collections::HashSet, sync::Arc};

use serde_json::Value;

use super::{
    ContentHash,
    messages::{MessageFacts, normalize_turn, stored_content},
    tools::HashedTools,
};
use crate::traces::prompt_hash::{Role, normalize_role};

#[derive(Clone, Default)]
pub struct SharedContent {
    /// Takes the place of an LLM span's `input`, which stays `None`. Never empty.
    pub input: Option<Vec<Arc<SharedMessage>>>,
    pub tools: Option<Arc<HashedTools>>,
}

/// An input message in its stored form.
pub struct SharedMessage {
    pub(super) value: Value,
    pub(super) facts: MessageFacts,
}

impl SharedMessage {
    /// Unlike `build_input_dedup`, this keeps no debugger replay key of the
    /// message as sent: a converted trace has no SDK call to replay.
    pub fn new(mut value: Value) -> Self {
        normalize_turn(&mut value);
        let facts = MessageFacts::of(&value, false);
        Self { value, facts }
    }

    pub fn value(&self) -> &Value {
        &self.value
    }
}

/// The input from its latest assistant message on. That is all the user-task
/// extraction reads: the turn after that message, and whether there is one.
pub fn last_turn(input: &[Arc<SharedMessage>]) -> Value {
    let start = input
        .iter()
        .rposition(|message| normalize_role(&message.value) == Role::Assistant)
        .unwrap_or(0);
    let turn = input[start..].iter().map(|message| message.value.clone());
    Value::Array(turn.collect())
}

/// Most one message adds to a span's verdict for its hash (32 numbers with
/// their commas and brackets) and its role.
const HASH_WIRE_BYTES: usize = 132;
/// Most a carried content adds besides its text: its key, quotes, and an index
/// on both axes.
const CARRIED_WIRE_BYTES: usize = 24;

/// Bytes the [`SharedContent`] of one queue message's spans takes on the wire:
/// hashes for every span, each text once.
#[derive(Default)]
pub struct SharedWireSize {
    carried: HashSet<ContentHash>,
}

impl SharedWireSize {
    /// What one more span adds.
    pub fn add(&mut self, content: &SharedContent) -> usize {
        let input = content.input.as_deref().unwrap_or_default();
        let mut bytes = input.len() * HASH_WIRE_BYTES;
        for message in input {
            if self.carried.insert(message.facts.hash) {
                bytes += carried_bytes(&stored_content(&message.value));
            }
        }
        if let Some(tools) = &content.tools {
            bytes += HASH_WIRE_BYTES;
            if self.carried.insert(*tools.hash()) {
                bytes += carried_bytes(&tools.stored_content());
            }
        }
        bytes
    }
}

/// Stored content is JSON text inside the queue message's JSON, so it is
/// escaped once more.
fn carried_bytes(content: &str) -> usize {
    serde_json::to_string(content).map_or(content.len(), |json| json.len()) + CARRIED_WIRE_BYTES
}
