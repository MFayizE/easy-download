//! Standard base64 with padding, for fixed-size keys and signatures.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn encode(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len().div_ceil(3) * 4);
    for chunk in raw.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let group = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(group >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Exactly `N` bytes of standard base64 with padding; one text for each value.
pub fn decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N.div_ceil(3) * 4 {
        return None;
    }
    let digits = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(N + 2);
    let (mut group, mut bits) = (0u32, 0u32);
    for c in digits.bytes() {
        let value = ALPHABET.iter().position(|a| *a == c)?;
        group = group << 6 | u32::try_from(value).ok()?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from(group >> bits & 0xff).ok()?);
        }
    }
    let raw: [u8; N] = out.try_into().ok()?;
    (encode(&raw) == text).then_some(raw)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn base64_has_one_text_for_each_value() {
        for (raw, text) in [(&b"f"[..], "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v")] {
            assert_eq!(encode(raw), text);
        }
        assert_eq!(decode::<1>("Zg=="), Some(*b"f"));
        assert_eq!(decode::<3>("Zm9v"), Some(*b"foo"));
        // Spare bits, padding, spaces and the URL alphabet are refused.
        for bad in ["Zh==", "Zg= ", "Zg", "====", "Zg==\n", "-_=="] {
            assert_eq!(decode::<1>(bad), None, "{bad:?}");
        }
    }
}
