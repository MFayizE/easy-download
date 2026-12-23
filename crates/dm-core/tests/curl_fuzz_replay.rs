//! Runs the body of `fuzz_curl_parser` over its seeds and over random mutations of them, so that
//! it is exercised on every platform, without `libFuzzer`.

#[path = "../../../fuzz/fuzz_targets/shared/curl.rs"]
mod body;

use std::path::Path;

use dm_protocol::curl::parse_curl_command;
use proptest::prelude::*;

/// Secrets of the browser fixtures.
const SECRETS: [&str; 2] = ["TEST-ONLY", "ABC123"];

/// What a mutation inserts: the pieces that change how the rest is read.
const PIECES: [&str; 24] = [
    "'",
    "\"",
    "\\",
    "^",
    "^\"",
    "$'",
    "\n",
    "\r\n",
    "^\n",
    "\\\n",
    " ",
    ";",
    "&",
    "@",
    "=",
    ":",
    " -o ",
    " -o ..\\x",
    " -u ",
    " -H ",
    " -b ",
    "\0",
    "\u{202e}",
    "é",
];

fn seeds() -> Vec<String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/fuzz_curl_parser");
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .expect("seed folder")
        .map(|entry| entry.expect("seed entry").path())
        .collect();
    paths.sort();
    let seeds: Vec<String> = paths
        .iter()
        .map(|path| std::fs::read_to_string(path).expect("seed"))
        .collect();
    assert!(seeds.len() >= 10);
    seeds
}

#[test]
fn seeds_replay_cleanly() {
    for seed in seeds() {
        body::run(seed.as_bytes());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn mutated_commands_stay_within_the_rules(
        which in any::<prop::sample::Index>(),
        edits in proptest::collection::vec(
            (any::<prop::sample::Index>(), prop::sample::select(&PIECES[..]), 0usize..12),
            0..6,
        ),
    ) {
        let mut text: Vec<char> = which.get(&seeds()).chars().collect();
        for (at, piece, removed) in &edits {
            let start = at.index(text.len() + 1);
            let end = (start + removed).min(text.len());
            text.splice(start..end, piece.chars());
        }
        let text: String = text.into_iter().collect();
        body::run(text.as_bytes());
        // Neither a message nor debug output repeats a header value.
        let shown = match parse_curl_command(&text) {
            Ok(request) => format!("{:?} {:?}", request.headers, request.warnings),
            Err(error) => format!("{error} {error:?}"),
        };
        prop_assert!(SECRETS.iter().all(|secret| !shown.contains(secret)), "{}", shown);
    }

    #[test]
    fn any_text_is_safe(text in "\\PC{0,200}") {
        body::run(text.as_bytes());
        body::run(format!("curl {text}").as_bytes());
    }

    /// A name is accepted exactly when the common sanitizer would not change it.
    #[test]
    fn output_names_agree_with_the_sanitizer(name in "[a-zA-Z0-9 ._:/\\\\~$%(){}é-]{1,24}") {
        let quoted = name.replace('\'', "");
        let command = format!("curl https://example.com/ --output '{quoted}'");
        body::run(command.as_bytes());
        let kept = dm_core::sanitize::sanitize_filename(&name) == name && !name.contains("..");
        prop_assert_eq!(parse_curl_command(&command).is_ok(), kept && name != "-", "{}", name);
    }
}
