//! The text user-template versioning compares: the signposted text with every
//! line that is a JSON object or array replaced by its key paths, one per line.
//!
//! Versioning is line-level, and serializers emit a whole JSON payload on ONE
//! line, so a message that IS a payload has no static line at all. Every such
//! text then gets the empty version, which only the classifier assigns (the
//! inline cheap match never picks it), so the extraction worker races the
//! classifier, loses, and pays a direct LLM call on every trace. A payload's
//! keys are its template — the harness fixes them, the values are what varies —
//! so expanding them gives the line algorithm static lines to version on.
//!
//! Only the cohort key changes: regexes are still generated from and applied to
//! the raw signposted text.

use std::{borrow::Cow, collections::HashSet};

use crate::traces::sp_versioning::similarity::MAX_LINES;

/// `text` with each JSON object/array line replaced by its key paths. Borrowed
/// when no line is a payload, so plain templates version exactly as before.
pub fn versioned_text(text: &str) -> Cow<'_, str> {
    let lines: Vec<(&str, Option<Vec<String>>)> = text
        .split('\n')
        .map(|line| (line, key_paths(line)))
        .collect();
    if lines.iter().all(|(_, paths)| paths.is_none()) {
        return Cow::Borrowed(text);
    }
    let lines: Vec<Cow<'_, str>> = lines
        .into_iter()
        .map(|(line, paths)| match paths {
            Some(paths) => Cow::Owned(paths.join("\n")),
            None => Cow::Borrowed(line),
        })
        .collect();
    Cow::Owned(lines.join("\n"))
}

#[derive(Clone, Copy, PartialEq)]
enum Container {
    Object,
    Array,
}

#[derive(Clone, Copy, PartialEq)]
enum Expect {
    Value,
    /// Right after `[`: a value or an immediate `]`.
    ValueOrClose,
    /// Right after `{`: a key or an immediate `}`.
    KeyOrClose,
    Key,
    Colon,
    CommaOrClose,
    End,
}

/// Distinct key paths (`$.a`, `$.a.b`, `$.items[].id`, `$.by_id.*`) of a line
/// that is a JSON object or array, in first-seen order. `None` when the line is
/// not JSON or carries no key.
///
/// A hand-rolled scan rather than `serde_json` because the signposted text is
/// capped (`input.rs`), so the largest payloads arrive cut off mid-value: a JSON
/// prefix that ends early is accepted with the keys seen so far, while anything
/// that stops being JSON (`[TURN CONTEXT] …`, `{x}`) is rejected.
fn key_paths(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    if !line.starts_with('{') && !line.starts_with('[') {
        return None;
    }
    let bytes = line.as_bytes();
    let mut pos = 0;
    // Per open container: its kind and the length of `path` before it was entered.
    let mut stack: Vec<(Container, usize)> = Vec::new();
    let mut path = String::from("$");
    let mut key: &str = "";
    let mut seen: HashSet<String> = HashSet::new();
    let mut paths: Vec<String> = Vec::new();
    let mut expect = Expect::Value;

    while paths.len() < MAX_LINES {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let Some(&b) = bytes.get(pos) else {
            break;
        };
        match expect {
            Expect::End => return None,
            Expect::Value | Expect::ValueOrClose => {
                if expect == Expect::ValueOrClose && b == b']' {
                    pos += 1;
                    expect = close(&mut stack, &mut path, Container::Array)?;
                    continue;
                }
                match b {
                    b'{' => {
                        stack.push((Container::Object, path.len()));
                        pos += 1;
                        expect = Expect::KeyOrClose;
                    }
                    b'[' => {
                        stack.push((Container::Array, path.len()));
                        path.push_str("[]");
                        pos += 1;
                        expect = Expect::ValueOrClose;
                    }
                    b'"' => {
                        let Some(end) = string_end(bytes, pos) else {
                            break;
                        };
                        pos = end;
                        expect = after_value(&stack);
                    }
                    b'-' | b'0'..=b'9' => {
                        while pos < bytes.len()
                            && matches!(bytes[pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                        {
                            pos += 1;
                        }
                        expect = after_value(&stack);
                    }
                    b't' | b'f' | b'n' => {
                        let start = pos;
                        while pos < bytes.len() && bytes[pos].is_ascii_alphabetic() {
                            pos += 1;
                        }
                        let word = &line[start..pos];
                        let complete = matches!(word, "true" | "false" | "null");
                        let cut_off = pos == bytes.len()
                            && ["true", "false", "null"]
                                .iter()
                                .any(|l| l.starts_with(word));
                        if !complete && !cut_off {
                            return None;
                        }
                        expect = after_value(&stack);
                    }
                    _ => return None,
                }
            }
            Expect::KeyOrClose | Expect::Key => {
                if expect == Expect::KeyOrClose && b == b'}' {
                    pos += 1;
                    expect = close(&mut stack, &mut path, Container::Object)?;
                    continue;
                }
                if b != b'"' {
                    return None;
                }
                let Some(end) = string_end(bytes, pos) else {
                    break;
                };
                key = &line[pos + 1..end - 1];
                pos = end;
                expect = Expect::Colon;
            }
            Expect::Colon => {
                if b != b':' {
                    return None;
                }
                pos += 1;
                let &(_, object_path_len) = stack.last()?;
                path.truncate(object_path_len);
                path.push('.');
                // Keys carrying a digit are data, not template: ids, dates,
                // numbered entries (`{"team": {"9a44…": …}}`, `CONTINUE_1`).
                path.push_str(if has_literal_digit(key) { "*" } else { key });
                if seen.insert(path.clone()) {
                    paths.push(path.clone());
                }
                expect = Expect::Value;
            }
            Expect::CommaOrClose => {
                let &(container, _) = stack.last()?;
                pos += 1;
                expect = match (b, container) {
                    (b',', Container::Object) => Expect::Key,
                    (b',', Container::Array) => Expect::Value,
                    (b'}', Container::Object) | (b']', Container::Array) => {
                        close(&mut stack, &mut path, container)?
                    }
                    _ => return None,
                };
            }
        }
    }

    (!paths.is_empty()).then_some(paths)
}

/// Byte index just past the string literal opening at `start`, or `None` when
/// the text ends inside it.
fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 1;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => pos += 2,
            b'"' => return Some(pos + 1),
            _ => pos += 1,
        }
    }
    None
}

/// Whether a raw (still escaped) key contains a digit of its own. Escapes are
/// skipped: `é` is how Python's `json.dumps` writes `é` by default, and its
/// hex digits would otherwise fold a real template key to `*`.
fn has_literal_digit(raw_key: &str) -> bool {
    let bytes = raw_key.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if bytes.get(pos + 1) == Some(&b'u') => pos += 6,
            b'\\' => pos += 2,
            b if b.is_ascii_digit() => return true,
            _ => pos += 1,
        }
    }
    false
}

fn after_value(stack: &[(Container, usize)]) -> Expect {
    if stack.is_empty() {
        Expect::End
    } else {
        Expect::CommaOrClose
    }
}

/// Pop the innermost container, which must be `kind`, and restore its parent's path.
fn close(
    stack: &mut Vec<(Container, usize)>,
    path: &mut String,
    kind: Container,
) -> Option<Expect> {
    let (container, path_len) = stack.pop()?;
    if container != kind {
        return None;
    }
    path.truncate(path_len);
    Some(after_value(stack))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traces::sp_versioning::similarity::{intersect_ordered, line_hashes};

    fn paths(line: &str) -> Vec<String> {
        key_paths(line).expect("a payload line")
    }

    #[test]
    fn object_keys_become_paths() {
        assert_eq!(
            paths(
                r#"{"review": "Extract evidence", "records": [{"id": 1, "body": {"t": "x"}}, {"id": 2}], "n": null}"#
            ),
            vec![
                "$.review",
                "$.records",
                "$.records[].id",
                "$.records[].body",
                "$.records[].body.t",
                "$.n"
            ]
        );
    }

    #[test]
    fn compact_and_spaced_serializations_agree() {
        assert_eq!(
            key_paths(r#"{"a":"x","b":{"c":[1,2]}}"#),
            key_paths(r#"{"a": "x", "b": {"c": [1, 2]}}"#)
        );
    }

    #[test]
    fn escapes_and_unicode_inside_strings_are_skipped() {
        assert_eq!(
            paths(r#"{"q": "she said \"hi\" — {not: a key} \\", "é": true}"#),
            vec!["$.q", "$.é"]
        );
    }

    #[test]
    fn a_payload_cut_off_mid_value_keeps_the_keys_seen_so_far() {
        assert_eq!(
            paths(r#"{"review": "Extract only", "records": [{"id": "abc", "text": "long tex"#),
            vec![
                "$.review",
                "$.records",
                "$.records[].id",
                "$.records[].text"
            ]
        );
        assert_eq!(paths(r#"{"a": tr"#), vec!["$.a"]);
    }

    #[test]
    fn lines_that_only_look_like_json_are_rejected() {
        for line in [
            "[TURN CONTEXT — appended by the harness]",
            "[manager-event] id: 48 | session.idle",
            "[transient text: 626 chars]",
            "{x}",
            r#"{"a": 1} trailing words"#,
            r#"{"a": 1]"#,
            r#"{"a": nope}"#,
            "plain text",
        ] {
            assert_eq!(key_paths(line), None, "{line}");
        }
    }

    #[test]
    fn data_keys_collapse_to_a_wildcard() {
        assert_eq!(
            paths(
                r#"{"team": {"9a440e06-d4de": "Ann", "ba2e5bbb-d606": "Bob"}, "CONTINUE_1": "x", "CONTINUE_2": "y"}"#
            ),
            vec!["$.team", "$.team.*", "$.*"]
        );
    }

    #[test]
    fn escaped_keys_fold_only_on_their_own_digits() {
        assert_eq!(
            paths(r#"{"résumé": "x", "café": "y", "référence_2": "z"}"#),
            vec![r"$.résumé", r"$.café", "$.*"]
        );
    }

    #[test]
    fn json_without_keys_is_left_alone() {
        assert_eq!(key_paths("[1, 2, 3]"), None);
        assert_eq!(key_paths(r#"["a", "b"]"#), None);
        assert_eq!(key_paths("{}"), None);
    }

    #[test]
    fn plain_text_is_borrowed_unchanged() {
        let text = "<task>\nfix the bug\n</task>";
        assert!(matches!(versioned_text(text), Cow::Borrowed(t) if t == text));
    }

    #[test]
    fn only_payload_lines_are_expanded() {
        assert_eq!(
            versioned_text("AVAILABLE OWNERS\n[{\"id\": \"u1\", \"name\": \"Ann\"}]\n\nPick one."),
            "AVAILABLE OWNERS\n$[].id\n$[].name\n\nPick one."
        );
        assert_eq!(
            versioned_text("{\"question\": \"why?\"}\nfooter"),
            "$.question\nfooter"
        );
    }

    /// The point of the module: two one-line payloads of one template share
    /// static lines, so they intersect to a non-empty version.
    #[test]
    fn single_line_payloads_of_one_template_share_static_lines() {
        let a = r#"{"owner": {"name": "Ann", "email": "a@x.io"}, "personal_notes": "Q3 plan"}"#;
        let b = r#"{"owner": {"name": "Bob", "email": "b@y.io"}, "personal_notes": "Video voice"}"#;
        assert!(intersect_ordered(&[&line_hashes(a), &line_hashes(b)]).is_empty());

        let (a, b) = (
            line_hashes(&versioned_text(a)),
            line_hashes(&versioned_text(b)),
        );
        assert_eq!(intersect_ordered(&[&a, &b]).len(), 4);
    }
}
