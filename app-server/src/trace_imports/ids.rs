//! Deterministic ids for spans converted from another tool's records, the
//! same values the Python and TS SDKs' bridges compute (`shared/ids.py`), so
//! a trace recorded live through a bridge and imported later gets the same
//! ids.

use uuid::Uuid;

/// 64-bit FNV-1a of the text's lowercase UTF-8 bytes, never 0 (an invalid
/// OTel id).
pub fn fnv1a_64(text: &str) -> u64 {
    const OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let hash = text.to_lowercase().bytes().fold(OFFSET, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(PRIME)
    });
    hash.max(1)
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A source's span id as a 64-bit span id: itself when it is 16 hex digits
/// (an OTel span id), else its FNV-1a (UUIDs and other ids). Same as the
/// SDKs' Braintrust bridge (`span_id_of`).
pub fn span_id_of(source_span_id: &str) -> u64 {
    if is_hex(source_span_id, 16) {
        return u64::from_str_radix(source_span_id, 16)
            .unwrap_or_default()
            .max(1);
    }
    fnv1a_64(source_span_id)
}

/// A source's trace id as a trace id: itself when it is 32 hex digits (an
/// OTel trace id), a UUID as its 128 bits, else its FNV-1a. Same as the SDKs'
/// Braintrust bridge (`trace_id_of`).
pub fn trace_id_of(source_trace_id: &str) -> Uuid {
    let id = if is_hex(source_trace_id, 32) {
        u128::from_str_radix(source_trace_id, 16).unwrap_or_default()
    } else {
        match Uuid::parse_str(source_trace_id) {
            Ok(id) => id.as_u128(),
            Err(_) => fnv1a_64(source_trace_id) as u128,
        }
    };
    Uuid::from_u128(id.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_ids_match_the_sdks() {
        // `fnv1a_64` in the Python and TS SDKs (`shared/ids.py`).
        assert_eq!(fnv1a_64(""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a_64("a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a_64("ABC"), fnv1a_64("abc"));
    }

    #[test]
    fn source_ids_match_the_sdks() {
        assert_eq!(span_id_of("cd600b3048186e39"), 0xcd60_0b30_4818_6e39);
        assert_eq!(span_id_of("0000000000000000"), 1);
        assert_eq!(
            span_id_of("b2b15b8c-0531-4f25-bbaa-efa472ea9764"),
            fnv1a_64("b2b15b8c-0531-4f25-bbaa-efa472ea9764")
        );
        assert_eq!(
            trace_id_of("40dc07b9914732c686b7e4ae694f324c").to_string(),
            "40dc07b9-9147-32c6-86b7-e4ae694f324c"
        );
        assert_eq!(
            trace_id_of("B2B15B8C-0531-4F25-BBAA-EFA472EA9764").to_string(),
            "b2b15b8c-0531-4f25-bbaa-efa472ea9764"
        );
    }
}
