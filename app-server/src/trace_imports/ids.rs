//! Deterministic ids for spans converted from another tool's records, the
//! same values the Python and TS SDKs' bridges compute (`shared/ids.py`), so
//! a trace recorded live through a bridge and imported later gets the same
//! ids.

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
}
