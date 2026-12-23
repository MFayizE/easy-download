//! The one rule for base paths (`/ezdl`), shared by `ezdl-daemon --base-path` and `ezdl --remote`.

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
            "/ezdl",
            "/apps/ezdl",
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
            "ezdl",
            "/ezdl/",
            "//ezdl",
            "/a//b",
            "/.",
            "/..",
            "/a/../b",
            "/a/./b",
            "/%65zdl",
            "/ez%2fdl",
            "/ezdl?x",
            "/ezdl#x",
            "/ez dl",
            " /ezdl",
            "/ezdl\n",
            "/ezdl\r\nX: y",
            "/ez\0dl",
            "/ez\\dl",
            "/ez;dl",
            "/ez:dl",
            "/ez@dl",
            "/\u{e9}zdl",
            "/v1",
            "/v1/",
            "/v1/ezdl",
            "https://host/ezdl",
            &too_long,
        ] {
            assert!(validate_base_path(bad).is_err(), "{bad:?}");
        }
    }
}
