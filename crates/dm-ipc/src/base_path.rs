//! The one rule for base paths (`/downdeck`), shared by `downdeck-daemon --base-path` and `downdeck --remote`.

/// Longest accepted base path.
pub const MAX_BASE_PATH_BYTES: usize = 128;

/// Checks a base path: `/` and segments of `A-Z a-z 0-9 . _ -`, without a final slash.
///
/// `%` is refused, so a path has exactly one spelling, and so is `/v1`, which would hide the API.
pub fn validate_base_path(raw: &str) -> Result<(), &'static str> {
    let Some(rest) = raw.strip_prefix('/') else {
        return Err("must start with /");
    };
    if raw.len() > MAX_BASE_PATH_BYTES {
        return Err("must be at most 128 characters");
    }
    if rest.is_empty() || rest.ends_with('/') {
        return Err("must name a path and must not end with /");
    }
    for segment in rest.split('/') {
        if matches!(segment, "" | "." | "..") {
            return Err("must not contain //, . or .. segments");
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err("may contain only letters, digits, '.', '_', '-' and '/'");
        }
    }
    if rest == "v1" || rest.starts_with("v1/") {
        return Err("must not be /v1, which is the API itself");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_paths_have_one_strict_form() {
        let longest = format!("/{}", "a".repeat(MAX_BASE_PATH_BYTES - 1));
        for good in [
            "/downdeck",
            "/apps/downdeck",
            "/a.b_c-D9",
            "/v10",
            "/v1x",
            "/x/v1",
            "/...",
            &longest,
        ] {
            assert_eq!(validate_base_path(good), Ok(()), "{good}");
        }
        let too_long = format!("{longest}a");
        for bad in [
            "",
            "/",
            "//",
            "downdeck",
            "/downdeck/",
            "//downdeck",
            "/a//b",
            "/.",
            "/..",
            "/a/../b",
            "/a/./b",
            "/%64owndeck",
            "/ez%2fdl",
            "/downdeck?x",
            "/downdeck#x",
            "/ez dl",
            " /downdeck",
            "/downdeck\n",
            "/downdeck\r\nX: y",
            "/ez\0dl",
            "/ez\\dl",
            "/ez;dl",
            "/ez:dl",
            "/ez@dl",
            "/\u{e9}zdl",
            "/v1",
            "/v1/",
            "/v1/downdeck",
            "https://host/downdeck",
            &too_long,
        ] {
            assert!(validate_base_path(bad).is_err(), "{bad:?}");
        }
    }
}
