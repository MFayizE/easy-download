/// Maximum input character length accepted by the FTS5 query sanitizer.
pub const MAX_FTS5_QUERY_CHARS: usize = 256;

/// Maximum number of whitespace-separated tokens kept in a sanitized query.
pub const MAX_FTS5_TERMS: usize = 16;

/// Deterministically sanitizes an arbitrary user search string into a safe
/// SQLite FTS5 `MATCH` expression so filenames containing `-`, `:`, `.`,
/// unbalanced `"`, or FTS5 reserved keywords (`NOT`, `OR`, `NEAR`, `AND`)
/// NEVER trigger `SQLITE_ERROR: fts5: syntax error`.
///
/// Rules:
/// 1. Truncate input to `<= 256` Unicode scalar values.
/// 2. Strip ASCII control characters (`0x00..=0x1F`, `0x7F`).
/// 3. Split on whitespace (keeping at most `16` terms).
/// 4. Ignore terms containing zero alphanumeric characters (e.g. standalone `---` or `"`).
/// 5. Escape internal `"` as `""`, wrap every term in double quotes (`"..."`),
///    and append `*` for prefix matching on trailing alphanumeric terms.
/// 6. Join terms with implicit `AND` (space).
///
/// Returns `None` if the input is empty or symbol-only, signaling callers to
/// return recent unfiltered history without executing `history_fts MATCH ?`.
pub fn sanitize_fts5_query(raw: &str) -> Option<String> {
    let bounded: String = raw
        .chars()
        .take(MAX_FTS5_QUERY_CHARS)
        .filter(|&c| {
            let cp = u32::from(c);
            cp > 0x1F && cp != 0x7F
        })
        .collect();

    let mut sanitized_terms: Vec<String> = Vec::new();
    for raw_token in bounded.split_whitespace() {
        if sanitized_terms.len() >= MAX_FTS5_TERMS {
            break;
        }
        let cleaned = raw_token.trim();
        if !cleaned.chars().any(char::is_alphanumeric) {
            continue;
        }

        let escaped = cleaned.replace('"', "\"\"");
        let add_prefix = cleaned.chars().last().is_some_and(char::is_alphanumeric);

        if add_prefix {
            sanitized_terms.push(format!("\"{escaped}\"*"));
        } else {
            sanitized_terms.push(format!("\"{escaped}\""));
        }
    }

    if sanitized_terms.is_empty() {
        None
    } else {
        Some(sanitized_terms.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_filenames_urls_quotes_and_reserved_keywords() {
        assert_eq!(
            sanitize_fts5_query("ubuntu-24.04.1-desktop.iso"),
            Some("\"ubuntu-24.04.1-desktop.iso\"*".to_owned())
        );
        assert_eq!(
            sanitize_fts5_query("https://cdn.example.com:443"),
            Some("\"https://cdn.example.com:443\"*".to_owned())
        );
        assert_eq!(
            sanitize_fts5_query("foo\"bar baz"),
            Some("\"foo\"\"bar\"* \"baz\"*".to_owned())
        );
        assert_eq!(
            sanitize_fts5_query("NOT OR NEAR AND"),
            Some("\"NOT\"* \"OR\"* \"NEAR\"* \"AND\"*".to_owned())
        );
        assert_eq!(sanitize_fts5_query("   --- \"\" :  "), None);
        assert_eq!(sanitize_fts5_query(""), None);
    }

    #[test]
    fn caps_token_count_to_16_and_length_to_256_chars() {
        let many = (0..30)
            .map(|i| format!("term{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let out = sanitize_fts5_query(&many).expect("non-empty");
        assert_eq!(out.split(' ').count(), MAX_FTS5_TERMS);

        let huge = "a".repeat(1_000);
        let out_huge = sanitize_fts5_query(&huge).expect("non-empty");
        assert!(out_huge.len() <= MAX_FTS5_QUERY_CHARS + 3);
    }
}
