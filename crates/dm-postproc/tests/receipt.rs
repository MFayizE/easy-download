//! Receipt signing (task 5.2).

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use dm_postproc::receipt::ReceiptSigner;
use dm_protocol::receipt::{RECEIPT_SCHEMA, Receipt};
use dm_protocol::v1::SignatureStatus;

fn sample() -> Receipt {
    Receipt {
        schema: RECEIPT_SCHEMA.to_owned(),
        app_version: "1.2.3".to_owned(),
        issued_at: 2,
        completed_at: Some(1),
        filename: "a.bin".to_owned(),
        total_bytes: 3,
        blake3: "0a".repeat(32),
        sha256: Some("0b".repeat(32)),
        signature_status: SignatureStatus::NotVerified,
        signature_key_id: Some("0123456789ABCDEF".to_owned()),
        source_url: "https://example.com/a.bin".to_owned(),
        signer_pubkey_b64: String::new(),
        ed25519_signature_b64: String::new(),
    }
}

fn valid(receipt: &Receipt) -> bool {
    let (Some(key), Some(signature)) = (receipt.signer_key(), receipt.signature()) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&receipt.signed_bytes().expect("bytes"), &signature)
        .is_ok()
}

#[test]
fn every_changed_or_removed_field_breaks_the_signature() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let receipt = ReceiptSigner::open(tmp.path())
        .expect("key")
        .sign(sample())
        .expect("sign");
    assert!(valid(&receipt));
    let json = serde_json::to_value(&receipt).expect("json");
    let fields = json.as_object().expect("object");
    assert_eq!(fields.len(), 13);
    for (name, value) in fields {
        let changed = match value {
            serde_json::Value::Number(n) => (n.as_i64().expect("number") + 1).into(),
            serde_json::Value::String(_) if name == "signature_status" => "verified".into(),
            serde_json::Value::String(s) => {
                let mut s = s.clone().into_bytes();
                s[0] = if s[0] == b'A' { b'B' } else { b'A' };
                String::from_utf8(s).expect("ascii").into()
            }
            other => panic!("{name}: {other}"),
        };
        let mut edited = json.clone();
        edited[name] = changed;
        let edited: Receipt = serde_json::from_value(edited).expect("still a receipt");
        assert!(!valid(&edited), "{name} was changed");

        let mut removed = json.clone();
        removed.as_object_mut().expect("object").remove(name);
        if let Ok(removed) = serde_json::from_value::<Receipt>(removed) {
            assert!(!valid(&removed), "{name} was removed");
        }
    }
    let mut added = json;
    added["note"] = "x".into();
    assert!(serde_json::from_value::<Receipt>(added).is_err());
}

#[test]
fn the_key_is_created_once_and_a_damaged_one_is_not_replaced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let first = ReceiptSigner::open(tmp.path()).expect("create");
    let second = ReceiptSigner::open(tmp.path()).expect("reopen");
    assert_eq!(first.public_key_b64(), second.public_key_b64());
    let path = ReceiptSigner::key_path(tmp.path());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).expect("key file").permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }
    std::fs::write(&path, b"damaged").expect("damage");
    assert!(ReceiptSigner::open(tmp.path()).is_err());
    assert_eq!(std::fs::read(&path).expect("read"), b"damaged");
}
