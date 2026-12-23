//! End-to-end tests of the real `downdeck-native-host` binary over stdin/stdout.
//! Debug builds include the dev extension ID (cfg `debug_assertions`), so the dev origin is allowed.

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(any(debug_assertions, feature = "dev-extension-ids"))]

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use dm_native_host::ids::DEV_EXTENSION_IDS;

fn host(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_downdeck-native-host"));
    c.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn dev_origin() -> String {
    format!("chrome-extension://{}/", DEV_EXTENSION_IDS[0])
}

fn frame(payload: &str) -> Vec<u8> {
    let mut v = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
    v.extend_from_slice(payload.as_bytes());
    v
}

/// Splits stdout into frames; panics if any byte is not part of a well-formed frame (purity check).
fn parse_frames(mut out: &[u8]) -> Vec<serde_json::Value> {
    let mut frames = Vec::new();
    while !out.is_empty() {
        assert!(out.len() >= 4, "stray bytes on stdout: {out:?}");
        let len = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
        assert!(out.len() >= 4 + len, "truncated frame on stdout");
        frames.push(serde_json::from_slice(&out[4..4 + len]).expect("stdout frame is JSON"));
        out = &out[4 + len..];
    }
    frames
}

fn run(args: &[&str], input: &[u8]) -> (std::process::ExitStatus, Vec<u8>, Vec<u8>) {
    let mut child = host(args).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let data = input.to_vec();
    // A fatal exit may close the pipe before everything is written; ignore EPIPE.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let mut out = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    let mut err = Vec::new();
    child.stderr.take().unwrap().read_to_end(&mut err).unwrap();
    writer.join().unwrap();
    (child.wait().unwrap(), out, err)
}

const HELLO: &str =
    r#"{"v":1,"rid":7,"op":"hello","client":{"kind":"chrome","ext_version":"0.1.0"}}"#;

#[test]
fn hello_round_trip_reports_offline_daemon() {
    let (status, out, _) = run(&[&dev_origin(), "--parent-window=0"], &frame(HELLO));
    assert!(status.success(), "{status:?}");
    let frames = parse_frames(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["rid"], 7);
    assert_eq!(frames[0]["ok"], true);
    assert_eq!(frames[0]["daemon"]["state"], "offline");
    assert_eq!(frames[0]["native_protocol_version"], 1);
}

#[test]
fn refused_callers_exit_3_with_zero_stdout_bytes_and_never_read_stdin() {
    let cases: Vec<Vec<String>> = vec![
        vec![],
        vec!["--parent-window=0".into()],
        vec!["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".into()],
        vec![dev_origin(), dev_origin()],
        vec![dev_origin(), "--evil".into()],
        vec![dev_origin(), "extra".into()],
        vec!["not-an-origin".into()],
        vec!["manifest.json".into(), "other@example.org".into()],
    ];
    for case in cases {
        let args: Vec<&str> = case.iter().map(String::as_str).collect();
        // Valid hello is on stdin; a refused caller must not answer it.
        let (status, out, _) = run(&args, &frame(HELLO));
        assert_eq!(status.code(), Some(3), "{case:?}");
        assert!(
            out.is_empty(),
            "stdout must be empty for {case:?}, got {out:?}"
        );
    }
}

#[test]
fn oversize_prefix_gets_one_error_frame_then_nonzero_exit() {
    let (status, out, _) = run(&[&dev_origin()], &u32::MAX.to_le_bytes());
    assert_eq!(status.code(), Some(4));
    let frames = parse_frames(&out);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["error"]["code"], "frame_too_large");
    assert_eq!(frames[0]["rid"], serde_json::Value::Null);
}

#[test]
fn duplicate_key_is_invalid_request_and_session_continues() {
    let dup = r#"{"v":1,"rid":3,"op":"hello","op":"hello","client":{"kind":"chrome","ext_version":"0.1.0"}}"#;
    let mut input = frame(dup);
    input.extend(frame(HELLO));
    let (status, out, _) = run(&[&dev_origin()], &input);
    assert!(status.success());
    let frames = parse_frames(&out);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["error"]["code"], "invalid_request");
    assert_eq!(frames[0]["rid"], 3);
    assert_eq!(frames[1]["ok"], true);
}

#[test]
fn unsupported_version_and_unknown_op_do_not_end_the_session() {
    let mut input = frame(r#"{"v":9,"rid":1,"op":"hello"}"#);
    input.extend(frame(r#"{"v":1,"rid":2,"op":"format_disk"}"#));
    input.extend(frame(HELLO));
    let (status, out, _) = run(&[&dev_origin()], &input);
    assert!(status.success());
    let frames = parse_frames(&out);
    assert_eq!(frames[0]["error"]["code"], "unsupported_version");
    assert_eq!(frames[1]["error"]["code"], "invalid_request");
    assert_eq!(frames[2]["ok"], true);
}

#[test]
fn clean_eof_exits_zero_with_no_output() {
    let (status, out, _) = run(&[&dev_origin()], &[]);
    assert!(status.success());
    assert_eq!(out.len(), 0);
}
