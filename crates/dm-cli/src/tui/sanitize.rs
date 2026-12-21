//! Terminal escape-sequence sanitizer (`T40`).
//!
//! Every string that originates from a daemon response (file names, URLs, error text, tags, notes,
//! destination paths, web-seed hosts, peer addresses, ...) is untrusted: a malicious or merely
//! hostile download source controls many of them. Written to a terminal verbatim they can set the
//! window title, rewrite the screen, forge hyperlinks (`OSC 8`), or exfiltrate or poison the
//! clipboard (`OSC 52`). [`sanitize_terminal_text`] is the single choke point: its output contains
//! **no** control character of any kind and no bidirectional override, so it can never start or
//! complete an escape sequence on any terminal.
//!
//! Escape sequences are removed *as a whole* (including their payload), not just their introducer,
//! so the remains of `ESC ] 52 ; c ; <base64> BEL` are not left behind as visible text.

/// Longest sanitized value used for display (defence against a multi-megabyte "file name").
pub const MAX_DISPLAY_CHARS: usize = 4096;

const ESC: char = '\u{1b}';
const BEL: char = '\u{07}';
/// C1 String Terminator.
const C1_ST: char = '\u{9c}';

/// Bidirectional controls that can visually reorder text (`U+202A..=U+202E`, `U+2066..=U+2069`,
/// the implicit marks `U+200E`/`U+200F` and the Arabic letter mark `U+061C`).
#[must_use]
pub const fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}'
    )
}

/// Removes every terminal escape sequence, control character and bidi control from `raw`.
///
/// * CSI (`ESC [` or `U+009B`, parameters, final byte `0x40..=0x7E`) is dropped as a whole.
/// * OSC (`ESC ]` or `U+009D`) is dropped through `BEL`, `ESC \` or `U+009C`: this covers OSC 0/2
///   (title), OSC 8 (hyperlinks) and OSC 52 (clipboard).
/// * DCS / SOS / PM / APC (`ESC P` / `X` / `^` / `_` or their C1 forms) are dropped through the
///   string terminator.
/// * Any other `ESC` sequence (charset designation, `ESC c` reset, ...) is dropped.
/// * `TAB`, `CR`, `LF`, `U+2028` and `U+2029` become one space each; every other C0 control, `DEL`
///   and every C1 control is removed.
///
/// An unterminated string sequence swallows the rest of the input: dropping too much is safe,
/// leaking a partial sequence is not.
#[must_use]
pub fn sanitize_terminal_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_DISPLAY_CHARS));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if out.len() >= MAX_DISPLAY_CHARS {
            break;
        }
        match c {
            ESC => skip_escape(&mut chars),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' => skip_string(&mut chars, true),
            // DCS, SOS, PM, APC in their 8-bit forms.
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => skip_string(&mut chars, false),
            '\t' | '\r' | '\n' | '\u{2028}' | '\u{2029}' => out.push(' '),
            c if c.is_control() || is_bidi_control(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Sanitized text clamped to at most `max_chars` characters (an ellipsis marks the cut).
#[must_use]
pub fn sanitize_clamped(raw: &str, max_chars: usize) -> String {
    let clean = sanitize_terminal_text(raw);
    if clean.chars().count() <= max_chars {
        return clean;
    }
    let keep = max_chars.saturating_sub(1);
    let mut cut: String = clean.chars().take(keep).collect();
    cut.push('\u{2026}');
    cut
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Consumes what follows an `ESC` that was just read.
fn skip_escape(chars: &mut Chars<'_>) {
    match chars.peek().copied() {
        Some('[') => {
            chars.next();
            skip_csi(chars);
        }
        Some(']') => {
            chars.next();
            skip_string(chars, true);
        }
        Some('P' | 'X' | '^' | '_') => {
            chars.next();
            skip_string(chars, false);
        }
        Some(_) => {
            // nF / Fp / Fe / Fs: intermediate bytes (0x20..=0x2F) then one final byte.
            while chars
                .peek()
                .is_some_and(|c| ('\u{20}'..='\u{2f}').contains(c))
            {
                chars.next();
            }
            if chars
                .peek()
                .is_some_and(|c| ('\u{30}'..='\u{7e}').contains(c))
            {
                chars.next();
            }
        }
        None => {}
    }
}

/// Consumes a CSI body: parameter bytes, intermediate bytes, then one final byte. A byte outside
/// those classes aborts the sequence *without* consuming it (it is then handled normally).
fn skip_csi(chars: &mut Chars<'_>) {
    while chars
        .peek()
        .is_some_and(|c| ('\u{30}'..='\u{3f}').contains(c))
    {
        chars.next();
    }
    while chars
        .peek()
        .is_some_and(|c| ('\u{20}'..='\u{2f}').contains(c))
    {
        chars.next();
    }
    if chars
        .peek()
        .is_some_and(|c| ('\u{40}'..='\u{7e}').contains(c))
    {
        chars.next();
    }
}

/// Consumes a string-type sequence (OSC / DCS / SOS / PM / APC) through its terminator. `bel_ends`
/// is true for OSC, which xterm also lets `BEL` terminate.
fn skip_string(chars: &mut Chars<'_>, bel_ends: bool) {
    while let Some(c) = chars.next() {
        match c {
            BEL if bel_ends => return,
            C1_ST => return,
            ESC => {
                // `ESC \` is ST; any other ESC inside the string starts a fresh sequence.
                if chars.peek() == Some(&'\\') {
                    chars.next();
                    return;
                }
                skip_escape(chars);
                return;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(s: &str) -> String {
        sanitize_terminal_text(s)
    }

    #[test]
    fn plain_and_unicode_text_is_untouched() {
        for s in [
            "hello.bin",
            "файл.iso",
            "日本語 ファイル.zip",
            "emoji 👩‍💻.txt",
            "a b",
            "",
        ] {
            assert_eq!(clean(s), s);
        }
    }

    #[test]
    fn osc_52_clipboard_osc_8_links_and_titles_vanish_with_their_payload() {
        assert_eq!(clean("a\u{1b}]52;c;cHduZWQ=\u{07}b"), "ab");
        assert_eq!(clean("a\u{1b}]52;c;cHduZWQ=\u{1b}\\b"), "ab");
        assert_eq!(clean("a\u{9d}52;c;cHduZWQ=\u{9c}b"), "ab");
        assert_eq!(
            clean("\u{1b}]8;;https://evil.example\u{07}click\u{1b}]8;;\u{07}"),
            "click"
        );
        assert_eq!(clean("x\u{1b}]0;pwned title\u{07}y"), "xy");
        assert_eq!(clean("x\u{1b}]2;pwned\u{1b}\\y"), "xy");
    }

    #[test]
    fn csi_sequences_are_removed_whole() {
        assert_eq!(clean("a\u{1b}[2J\u{1b}[Hb"), "ab");
        assert_eq!(clean("a\u{1b}[31;1mred\u{1b}[0mb"), "aredb");
        assert_eq!(clean("a\u{9b}31mb"), "ab");
        assert_eq!(clean("a\u{1b}[?1049hb"), "ab");
        assert_eq!(clean("a\u{1b}[38;2;1;2;3mb"), "ab");
        assert_eq!(clean("a\u{1b}[ qb"), "ab");
    }

    #[test]
    fn dcs_sos_pm_apc_and_other_escapes_are_removed() {
        assert_eq!(clean("a\u{1b}Pq#0;2;0;0;0\u{1b}\\b"), "ab");
        assert_eq!(clean("a\u{1b}Xstring\u{1b}\\b"), "ab");
        assert_eq!(clean("a\u{1b}^private\u{1b}\\b"), "ab");
        assert_eq!(clean("a\u{1b}_apc\u{9c}b"), "ab");
        assert_eq!(clean("a\u{90}dcs\u{9c}b"), "ab");
        assert_eq!(clean("a\u{1b}cb"), "ab");
        assert_eq!(clean("a\u{1b}(Bb"), "ab");
        assert_eq!(clean("a\u{1b}7b\u{1b}8"), "ab");
    }

    #[test]
    fn controls_whitespace_controls_and_bidi_are_neutralized() {
        assert_eq!(clean("a\tb\rc\nd"), "a b c d");
        assert_eq!(clean("a\0b\u{7f}c\u{1}d\u{8}e"), "abcde");
        assert_eq!(clean("a\u{85}b\u{80}c\u{8f}d"), "abcd");
        assert_eq!(clean("a\u{2028}b\u{2029}c"), "a b c");
        for bidi in [
            '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
            '\u{2068}', '\u{2069}', '\u{200e}', '\u{200f}', '\u{061c}',
        ] {
            assert_eq!(
                clean(&format!("evil{bidi}exe.txt")),
                "evilexe.txt",
                "{bidi:?}"
            );
        }
    }

    #[test]
    fn unterminated_and_truncated_sequences_never_leak() {
        for s in [
            "a\u{1b}",
            "a\u{1b}[",
            "a\u{1b}[3",
            "a\u{1b}]52;c;AAAA",
            "a\u{1b}P1;2",
            "a\u{9b}",
            "a\u{9d}x",
        ] {
            let c = clean(s);
            assert!(
                c.starts_with('a') && c.len() == 1 || c == "a",
                "{s:?} -> {c:?}"
            );
            assert!(!c.contains('\u{1b}'));
        }
    }

    #[test]
    fn a_bad_byte_inside_csi_aborts_it_without_swallowing_text() {
        assert_eq!(clean("a\u{1b}[1\u{7}2b"), "a2b");
        assert_eq!(clean("a\u{1b}[\u{1b}[31mb"), "ab");
    }

    #[test]
    fn output_is_bounded_and_clamping_marks_the_cut() {
        let huge = "x".repeat(MAX_DISPLAY_CHARS * 3);
        assert!(clean(&huge).len() <= MAX_DISPLAY_CHARS + 4);
        assert_eq!(sanitize_clamped("abcdefghij", 5), "abcd\u{2026}");
        assert_eq!(sanitize_clamped("abc", 5), "abc");
        assert_eq!(
            sanitize_clamped("a\u{1b}]0;t\u{7}bcdefgh", 4),
            "abc\u{2026}"
        );
    }

    #[test]
    fn sanitizing_is_idempotent() {
        for s in ["a\u{1b}]52;c;x\u{7}b", "plain", "\u{1b}[31mred", "a\tb"] {
            assert_eq!(clean(&clean(s)), clean(s));
        }
    }
}
