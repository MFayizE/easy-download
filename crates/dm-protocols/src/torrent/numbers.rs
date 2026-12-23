//! A check of the numbers in bencoded data, before `librqbit-bencode` reads it.
//!
//! The library does not notice when a length or an integer is too large for its type: the value
//! wraps around, or the program panics when overflow checks are on. `.torrent` files, tracker
//! answers and peers are untrusted, so such data is refused here.

/// Whether every length and integer of the first value in `data` fits an `i64`.
///
/// Anything else that is wrong with the data is left to the parser, which stops at the same place.
pub(super) fn numbers_fit(mut data: &[u8]) -> bool {
    let mut depth = 0usize;
    while let Some(&first) = data.first() {
        match first {
            b'd' | b'l' => {
                depth += 1;
                data = &data[1..];
            }
            b'e' => {
                depth = depth.saturating_sub(1);
                data = &data[1..];
            }
            b'i' => {
                let signed = data[1..]
                    .strip_prefix(b"-")
                    .or(data[1..].strip_prefix(b"+"));
                let digits = signed.unwrap_or(&data[1..]);
                let Some((_, rest)) = number(digits) else {
                    return false;
                };
                let Some(rest) = rest.strip_prefix(b"e") else {
                    return true;
                };
                data = rest;
            }
            b'0'..=b'9' => {
                let Some((length, rest)) = number(data) else {
                    return false;
                };
                let end = rest
                    .strip_prefix(b":")
                    .and_then(|text| text.get(usize::try_from(length).ok()?..));
                let Some(rest) = end else {
                    return true;
                };
                data = rest;
            }
            _ => return true,
        }
        if depth == 0 {
            return true;
        }
    }
    true
}

/// The digits at the start of `data` and what follows them. `None` if they do not fit.
fn number(data: &[u8]) -> Option<(i64, &[u8])> {
    let count = data.iter().take_while(|b| b.is_ascii_digit()).count();
    let (digits, rest) = data.split_at(count);
    let value = digits.iter().try_fold(0i64, |value, digit| {
        value.checked_mul(10)?.checked_add(i64::from(digit - b'0'))
    })?;
    Some((value, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_that_do_not_fit_are_found_wherever_they_are() {
        let long = "6".repeat(33);
        for bad in [
            format!("{long}:x"),
            format!("i{long}e"),
            format!("i-{long}e"),
            format!("i+{long}e"),
            format!("d4:{long}i0e"),
            format!("d1:ai1e1:bl{long}:xee"),
            format!("d1:ali1ei{long}eee"),
            "i9223372036854775808e".to_owned(),
        ] {
            assert!(!numbers_fit(bad.as_bytes()), "{bad}");
        }
        assert!(numbers_fit(b"i9223372036854775807e"));
    }

    #[test]
    fn digits_inside_a_string_and_after_the_value_are_not_numbers() {
        let long = "6".repeat(33);
        assert!(numbers_fit(format!("33:{long}").as_bytes()));
        assert!(numbers_fit(format!("d1:ai1ee{long}").as_bytes()));
    }

    #[test]
    fn broken_data_is_left_to_the_parser() {
        for data in ["", "d", "x", "i", "i1", "5:ab", "e", "d1:a", "-1:a"] {
            assert!(numbers_fit(data.as_bytes()), "{data}");
        }
    }
}
