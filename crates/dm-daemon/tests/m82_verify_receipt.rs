//! `downdeck-daemon verify-receipt` checks a receipt offline and changes nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use dm_postproc::receipt::ReceiptSigner;
use dm_protocol::receipt::{MAX_RECEIPT_BYTES, RECEIPT_SCHEMA, Receipt};
use dm_protocol::v1::SignatureStatus;
use serde_json::Value;

struct Case {
    dir: tempfile::TempDir,
    receipt: PathBuf,
    file: PathBuf,
    signer: String,
}

const CONTENT: &[u8] = b"the downloaded bytes";

impl Case {
    /// A receipt of this installation, whose data folder holds only the two key files.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let signer = ReceiptSigner::open(&dir.path().join("data")).unwrap();
        let file = dir.path().join("setup.exe");
        std::fs::write(&file, CONTENT).unwrap();
        let receipt = signer
            .sign(Receipt {
                schema: RECEIPT_SCHEMA.into(),
                app_version: "0.1.0".into(),
                issued_at: 1,
                completed_at: Some(1),
                filename: "setup.exe".into(),
                total_bytes: CONTENT.len() as u64,
                blake3: blake3::hash(CONTENT).to_hex().to_string(),
                sha256: None,
                signature_status: SignatureStatus::None,
                signature_key_id: None,
                source_url: "https://example.com/setup.exe".into(),
                signer_pubkey_b64: String::new(),
                ed25519_signature_b64: String::new(),
            })
            .unwrap();
        let path = dir.path().join("setup.exe.downdeck-receipt.json");
        std::fs::write(&path, serde_json::to_string(&receipt).unwrap()).unwrap();
        Self {
            signer: signer.public_key_b64(),
            receipt: path,
            file,
            dir,
        }
    }

    /// Runs the command and proves that it left every file alone.
    fn check(&self, extra: &[&str]) -> (bool, Value) {
        self.check_path(&self.receipt, extra)
    }

    fn check_path(&self, receipt: &Path, extra: &[&str]) -> (bool, Value) {
        let before = tree(self.dir.path());
        let out = Command::new(env!("CARGO_BIN_EXE_downdeck-daemon"))
            .arg("--portable")
            .arg(self.dir.path())
            .args(["verify-receipt", "--json"])
            .arg(receipt)
            .args(extra)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(before, tree(self.dir.path()), "the check changed the disk");
        assert!(out.stderr.is_empty(), "{out:?}");
        assert!(out.stdout.len() < 128 * 1024);
        let report: Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
        assert_eq!(report["ok"], out.status.success(), "{report}");
        (out.status.success(), report)
    }
}

/// Every path below `root` with its length: no database, log, lock or socket file may appear.
fn tree(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                folders.push(entry.path());
            }
            found.push((entry.path(), if meta.is_dir() { 0 } else { meta.len() }));
        }
    }
    found.sort();
    found
}

#[test]
fn a_valid_receipt_passes_with_and_without_its_file() {
    let case = Case::new();
    let (ok, report) = case.check(&[]);
    assert!(ok, "{report}");
    assert_eq!(report["signer"], "this_installation");
    assert_eq!(report["file_matches"], Value::Null);
    assert_eq!(report["contents"]["filename"], "setup.exe");
    assert_eq!(report["signer_fingerprint"].as_str().unwrap().len(), 64);

    let (ok, report) = case.check(&["--file", case.file.to_str().unwrap()]);
    assert!(ok, "{report}");
    assert_eq!(report["file_matches"], true);
}

#[test]
fn a_changed_field_fails() {
    let case = Case::new();
    let text = std::fs::read_to_string(&case.receipt).unwrap();
    std::fs::write(&case.receipt, text.replace("example.com", "examplf.com")).unwrap();
    let (ok, report) = case.check(&[]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "receipt_changed", "{report}");
    // The contents of a changed receipt are not repeated: nobody signed them.
    assert!(report.get("contents").is_none());

    std::fs::write(&case.receipt, "{}").unwrap();
    assert_eq!(case.check(&[]).1["error"]["code"], "receipt_malformed");
}

#[test]
fn a_changed_or_missing_download_fails() {
    let case = Case::new();
    let file = case.file.to_str().unwrap();
    // Same size, other bytes; then another size.
    for content in [&b"The downloaded bytes"[..], b"short"] {
        std::fs::write(&case.file, content).unwrap();
        let (ok, report) = case.check(&["--file", file]);
        assert!(!ok);
        assert_eq!(report["error"]["code"], "file_mismatch", "{report}");
        assert_eq!(report["file_matches"], false);
    }
    let folder = case.dir.path().to_str().unwrap();
    for path in [folder, "does-not-exist"] {
        let (ok, report) = case.check(&["--file", path]);
        assert!(!ok);
        assert_eq!(report["error"]["code"], "file_unreadable", "{report}");
    }
}

#[test]
fn an_unknown_signer_never_passes() {
    let case = Case::new();
    let other = Case::new();
    // An intact receipt of another installation.
    let (ok, report) = case.check_path(&other.receipt, &[]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "unknown_signer", "{report}");
    assert_eq!(report["signer"], "unknown");

    let (ok, report) = case.check_path(&other.receipt, &["--signer", &other.signer]);
    assert!(ok, "{report}");
    assert_eq!(report["signer"], "named");

    let (ok, report) = case.check(&["--signer", &other.signer]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "unknown_signer", "{report}");
    for bad in ["", "AAAA", "not base64!"] {
        let (ok, report) = case.check(&["--signer", bad]);
        assert!(!ok);
        assert_eq!(report["error"]["code"], "invalid_signer", "{report}");
    }
}

#[test]
fn an_oversized_receipt_and_a_folder_are_refused() {
    let case = Case::new();
    let mut text = std::fs::read(&case.receipt).unwrap();
    text.resize(MAX_RECEIPT_BYTES, b' ');
    std::fs::write(&case.receipt, &text).unwrap();
    assert!(case.check(&[]).0, "the largest allowed receipt");
    text.push(b' ');
    std::fs::write(&case.receipt, &text).unwrap();
    let (ok, report) = case.check(&[]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "receipt_too_large", "{report}");

    let (ok, report) = case.check_path(&case.dir.path().join("data"), &[]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "receipt_unreadable", "{report}");
}

/// No key file is made for an installation that has none.
#[test]
fn a_new_installation_stays_empty() {
    let case = Case::new();
    let empty = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_downdeck-daemon"))
        .arg("--portable")
        .arg(empty.path())
        .args(["verify-receipt", "--json"])
        .arg(&case.receipt)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(tree(empty.path()), Vec::new());
}
