//! Message body encoding, for both RabbitMQ transports. A body is plain JSON or
//! zstd-compressed JSON, and the two can share a queue or a stream. The only
//! deploy-order rule is reader-before-(or with-)producer.
//!
//! - **Streams** compress every record and stamp it with an `lmnr.encoding = zstd`
//!   application property, which the reader dispatches on ([`decode`]). Absent
//!   means plain JSON.
//! - **Queues** carry no property: `QueueWorker` recognizes zstd by its magic
//!   number ([`decode_detected`]). A republished message then needs nothing but
//!   its own bytes to stay readable.
//!
//! Span-batch JSON compresses ~5x at zstd level 3, which shrinks every
//! downstream stage at once: the wire frame, the client codec buffer's
//! high-water mark (the prod OOM mechanism — the buffer permanently keeps the
//! largest frame it ever carried), broker disk/replication, and effective
//! retention runway.

use std::borrow::Cow;

use anyhow::{Context, Result, anyhow};

/// Application property carrying the body encoding. Absent = plain JSON.
pub const ENCODING_PROPERTY: &str = "lmnr.encoding";
pub const ENCODING_ZSTD: &str = "zstd";

/// zstd's own default. Higher levels buy little on JSON and cost publish CPU.
const ZSTD_LEVEL: i32 = 3;

/// The first bytes of every zstd frame. No JSON document starts with them.
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

pub fn compress(body: &[u8]) -> Result<Vec<u8>> {
    zstd::stream::encode_all(body, ZSTD_LEVEL).context("Failed to zstd-compress message body")
}

/// Decode a record body per its `lmnr.encoding` property value.
///
/// Borrows the plain-JSON case: most historical records and all queue-era
/// payloads skip the copy entirely.
pub fn decode<'a>(body: &'a [u8], encoding: Option<&str>) -> Result<Cow<'a, [u8]>> {
    match encoding {
        None => Ok(Cow::Borrowed(body)),
        Some(ENCODING_ZSTD) => zstd::stream::decode_all(body)
            .map(Cow::Owned)
            .context("Failed to zstd-decompress message body"),
        Some(other) => Err(anyhow!("Unknown stream record encoding '{}'", other)),
    }
}

/// Decode a queue message body, telling zstd from plain JSON by its first bytes.
pub fn decode_detected(body: &[u8]) -> Result<Cow<'_, [u8]>> {
    decode(body, body.starts_with(&ZSTD_MAGIC).then_some(ENCODING_ZSTD))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let body = br#"[{"span_id":"abc","input":"hello world"}]"#;
        let compressed = compress(body).unwrap();
        let decoded = decode(&compressed, Some(ENCODING_ZSTD)).unwrap();
        assert_eq!(decoded.as_ref(), body);
    }

    #[test]
    fn absent_property_is_passthrough() {
        let body = br#"[{"plain":"json"}]"#;
        let decoded = decode(body, None).unwrap();
        assert_eq!(decoded.as_ref(), body);
        assert!(
            matches!(decoded, Cow::Borrowed(_)),
            "plain path must not copy"
        );
    }

    #[test]
    fn unknown_encoding_errors() {
        assert!(decode(b"anything", Some("lz4")).is_err());
    }

    #[test]
    fn corrupt_body_errors() {
        assert!(decode(b"not zstd at all", Some(ENCODING_ZSTD)).is_err());
    }

    #[test]
    fn detects_a_compressed_body() {
        let body = br#"{"id":1}"#;
        let compressed = compress(body).unwrap();
        assert_eq!(decode_detected(&compressed).unwrap().as_ref(), body);
    }

    #[test]
    fn a_body_without_the_magic_number_is_passthrough() {
        for body in [&br#"{"id":1}"#[..], b"", b"(", &ZSTD_MAGIC[..3]] {
            let decoded = decode_detected(body).unwrap();
            assert_eq!(decoded.as_ref(), body);
            assert!(
                matches!(decoded, Cow::Borrowed(_)),
                "plain path must not copy"
            );
        }
    }

    #[test]
    fn a_truncated_compressed_body_errors() {
        let compressed = compress(br#"{"id":1}"#).unwrap();
        assert!(decode_detected(&compressed[..compressed.len() - 1]).is_err());
        assert!(decode_detected(&ZSTD_MAGIC).is_err());
    }

    /// Pins the reason compression is here: span-shaped JSON must shrink
    /// several-fold, or the buffer/disk win this module exists for is gone.
    #[test]
    fn span_like_json_compresses_well() {
        let payload: Vec<serde_json::Value> = (0..50)
            .map(|i| {
                serde_json::json!({
                    "span_id": format!("{:032x}", i),
                    "trace_id": format!("{:032x}", i * 7),
                    "name": "gen_ai.chat",
                    "attributes": {"gen_ai.usage.input_tokens": i, "lmnr.span.path": ["agent", "llm"]},
                    "input": format!("analyze the following code, step {} ", i).repeat(40),
                })
            })
            .collect();
        let body = serde_json::to_vec(&payload).unwrap();
        let compressed = compress(&body).unwrap();
        assert!(
            compressed.len() * 4 < body.len(),
            "expected >4x on span-like JSON, got {} -> {}",
            body.len(),
            compressed.len()
        );
    }
}
