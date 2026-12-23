//! minisign checks against signatures made by other programs (`T51`).

#![allow(clippy::unwrap_used)]

use dm_postproc::minisign::{MAX_SIGNATURE_BYTES, MinisignError, PublicKey, Signature, digest};

/// The key and signatures that the author of minisign published with its Rust verifier.
const UPSTREAM_KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
const UPSTREAM_PREHASHED: &str = "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1556193335\tfile:test
y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==
";
const UPSTREAM_LEGACY: &str = "untrusted comment: signature from minisign secret key
RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=
trusted comment: timestamp:1555779966\tfile:test
QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==
";

/// Made with `tauri signer`, which uses the `minisign` library.
const SAMPLE_KEY: &str = include_str!("fixtures/minisign/sample.pub");
const SAMPLE_SIGNATURE: &str = include_str!("fixtures/minisign/sample.minisig");
const SAMPLE: &[u8] = include_bytes!("fixtures/minisign/sample.bin");

fn check(key: &str, signature: &str, file: &[u8]) -> bool {
    let signature = Signature::parse(signature.as_bytes()).unwrap();
    signature.verify(&PublicKey::parse(key).unwrap(), &digest(file).unwrap())
}

#[test]
fn signatures_of_other_programs_are_verified() {
    assert!(check(UPSTREAM_KEY, UPSTREAM_PREHASHED, b"test"));
    assert!(check(SAMPLE_KEY, SAMPLE_SIGNATURE, SAMPLE));
    let windows = SAMPLE_SIGNATURE.replace('\n', "\r\n");
    assert!(check(SAMPLE_KEY, &windows, SAMPLE));

    let key = PublicKey::parse(UPSTREAM_KEY).unwrap();
    assert_eq!(key.id(), "E7620F1842B4E81F");
    assert_eq!(key.to_base64(), UPSTREAM_KEY);
    let signature = Signature::parse(UPSTREAM_PREHASHED.as_bytes()).unwrap();
    assert_eq!(signature.key_id(), key.id());
    assert_eq!(
        signature.trusted_comment(),
        "timestamp:1556193335\tfile:test"
    );
}

#[test]
fn a_changed_file_comment_or_key_is_not_verified() {
    assert!(!check(UPSTREAM_KEY, UPSTREAM_PREHASHED, b"Test"));
    assert!(!check(UPSTREAM_KEY, UPSTREAM_PREHASHED, b""));
    // The file signature stays valid; only the global signature covers the comment.
    let comment = UPSTREAM_PREHASHED.replace("file:test", "file:evil");
    assert!(!check(UPSTREAM_KEY, &comment, b"test"));
    assert!(!check(SAMPLE_KEY, UPSTREAM_PREHASHED, b"test"));

    // Another key under the same ID does not help either.
    let sample = Signature::parse(SAMPLE_SIGNATURE.as_bytes()).unwrap();
    let renamed = forge_key_id(SAMPLE_KEY, UPSTREAM_KEY);
    assert_eq!(renamed.id(), PublicKey::parse(UPSTREAM_KEY).unwrap().id());
    assert!(!sample.verify(&renamed, &digest(SAMPLE).unwrap()));
    let upstream = Signature::parse(UPSTREAM_PREHASHED.as_bytes()).unwrap();
    assert!(!upstream.verify(&renamed, &digest(&b"test"[..]).unwrap()));
}

/// The key of `from` under the ID of `with_id`: the first ten bytes of one, then the 32 of the other.
fn forge_key_id(from: &str, with_id: &str) -> PublicKey {
    let from = from.lines().last().unwrap();
    let mut text = with_id[..12].to_owned();
    let mixed = combine(&with_id[12..16], &from[12..16]);
    text.push_str(&mixed);
    text.push_str(&from[16..]);
    PublicKey::parse(&text).unwrap()
}

/// First byte of `a`, second and third byte of `b`, as one base64 group.
fn combine(a: &str, b: &str) -> String {
    const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let value = |s: &str| {
        s.chars()
            .fold(0usize, |n, c| n << 6 | ALPHABET.find(c).unwrap())
    };
    let group = value(a) & 0xff_0000 | value(b) & 0xffff;
    (0..4)
        .map(|i| ALPHABET.as_bytes()[group >> (18 - 6 * i) & 63] as char)
        .collect()
}

#[test]
fn old_and_unknown_formats_are_refused() {
    let parse = |s: &str| Signature::parse(s.as_bytes()).unwrap_err();
    assert_eq!(parse(UPSTREAM_LEGACY), MinisignError::Unsupported);
    // A prehashed signature relabelled as the old format is not accepted under either name.
    let relabelled = UPSTREAM_PREHASHED.replace("\nRUQ", "\nRWQ");
    assert_eq!(parse(&relabelled), MinisignError::Unsupported);
    let relabelled = UPSTREAM_LEGACY.replace("\nRWQ", "\nRUQ");
    assert!(!check(UPSTREAM_KEY, &relabelled, b"test"));

    let long = format!("{UPSTREAM_PREHASHED}{}", "\n".repeat(MAX_SIGNATURE_BYTES));
    assert_eq!(parse(&long), MinisignError::TooLarge);
    let short = UPSTREAM_PREHASHED.replace("HwhEBg==", "HwhEBg=");
    let letters = UPSTREAM_PREHASHED.replace("\nRUQf", "\nZZQf");
    let no_comment = UPSTREAM_PREHASHED.replace("\ntrusted comment: ", "\ncomment: ");
    let extra = format!("{UPSTREAM_PREHASHED}one more line\n");
    for bad in [
        "",
        "RUQf",
        "a\nb\nc\nd",
        &short,
        &letters,
        &no_comment,
        &extra,
    ] {
        assert_ne!(bad, UPSTREAM_PREHASHED);
        assert_eq!(parse(bad), MinisignError::InvalidSignature, "{bad}");
    }
    assert!(Signature::parse(&[0xff, 0xfe, 0]).is_err());

    for bad in [
        "",
        "RW",
        UPSTREAM_PREHASHED,
        "RWQf6LRCGA9i53ml",
        &"R".repeat(2000),
    ] {
        assert!(PublicKey::parse(bad).is_err(), "{bad}");
    }
    let two = format!("{UPSTREAM_KEY}\n{UPSTREAM_KEY}");
    assert_eq!(PublicKey::parse(&two), Err(MinisignError::InvalidKey));
}
