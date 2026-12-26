use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use dm_ipc::IpcError;
use dm_protocol::receipt::Receipt;
use dm_protocol::v1::{DownloadState, SignatureStatus, SigningKeyCreateRequest};

use super::support::{Bed, Signer, zip};

fn status(result: Result<impl std::fmt::Debug, IpcError>) -> u16 {
    match result.expect_err("must be refused") {
        IpcError::Api { status, .. } => status,
        other => panic!("{other:?}"),
    }
}

fn is_intact(receipt: &Receipt) -> bool {
    let (Some(key), Some(signature)) = (receipt.signer_key(), receipt.signature()) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&receipt.signed_bytes().unwrap(), &signature)
        .is_ok()
}

#[tokio::test]
async fn keys_are_approved_and_withdrawn_by_the_user_only() {
    let mut bed = Bed::new().await;
    let keys = bed.client.list_signing_keys().await.unwrap();
    assert_eq!(keys.items, []);
    let signer = Signer::new(0xAB);
    let added = bed
        .client
        .add_signing_key(&signer.request("  Publisher "))
        .await
        .unwrap();
    assert_eq!(
        (added.id.as_str(), added.name.as_str()),
        ("ABABABABABABABAB", "Publisher")
    );

    // Another key with the same ID must not replace the approved one.
    let twin = Signer::new(0xAB).request("Twin");
    assert_eq!(status(bed.client.add_signing_key(&twin).await), 409);
    for (name, public_key) in [
        ("", signer.public_key()),
        ("a\u{202e}b", signer.public_key()),
        (&"x".repeat(65), signer.public_key()),
        ("Bad", "not a key".to_owned()),
        ("Bad", String::new()),
    ] {
        let request = SigningKeyCreateRequest {
            name: name.to_owned(),
            public_key,
        };
        assert_eq!(status(bed.client.add_signing_key(&request).await), 400);
    }

    bed.restart().await;
    assert_eq!(bed.client.list_signing_keys().await.unwrap().items, [added]);
    let remove = bed.client.delete_signing_key("abababababababab").await;
    remove.expect("the case of the ID does not matter");
    let again = bed.client.delete_signing_key("ABABABABABABABAB").await;
    assert_eq!(status(again), 404);
}

#[tokio::test]
async fn a_receipt_is_signed_by_the_installation_and_has_no_secret() {
    let mut bed = Bed::new().await;
    let file = zip();
    bed.site.put("/data.zip", file.clone());
    let mut request = bed.request("/data.zip?token=SENTINEL-QUERY#SENTINEL-FRAGMENT");
    request.start_paused = true;
    let id = bed.client.enqueue(&request).await.unwrap().id;
    assert_eq!(status(bed.client.download_receipt(&id).await), 409);
    assert_eq!(status(bed.client.download_receipt("no-such-id").await), 404);
    bed.client
        .resume(
            &id,
            dm_protocol::v1::ResumeRequest {
                restart_from_zero: false,
                queue: None,
                place: None,
                max_bps: None,
            },
        )
        .await
        .unwrap();
    let done = bed.finished(&id).await;
    assert_eq!(done.summary.state, DownloadState::Completed);

    let receipt = bed.client.download_receipt(&id).await.unwrap();
    assert!(is_intact(&receipt));
    assert_eq!(receipt.source_url, bed.site.url("/data.zip"));
    assert_eq!(receipt.filename, "data.zip");
    assert_eq!(receipt.total_bytes, file.len() as u64);
    assert_eq!(receipt.blake3, blake3::hash(&file).to_hex().as_str());
    assert_eq!(receipt.signature_status, SignatureStatus::None);
    assert_eq!(receipt.completed_at, done.summary.completed_at);
    let text = serde_json::to_string(&receipt).unwrap();
    assert!(!text.contains("SENTINEL"), "{text}");

    // The key is made once, readable by the owner only, and in no other answer.
    let folder = bed.root.path().join("portable/data/keys");
    let folder = if folder.exists() {
        folder
    } else {
        bed.root.path().join("portable/keys")
    };
    let key = std::fs::read(folder.join("receipt-ed25519.pk8")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(folder.join("receipt-ed25519.pk8"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
    bed.restart().await;
    let later = bed.client.download_receipt(&id).await.unwrap();
    assert!(is_intact(&later));
    assert_eq!(later.signer_pubkey_b64, receipt.signer_pubkey_b64);
    assert_eq!(
        std::fs::read(folder.join("receipt-ed25519.pk8")).unwrap(),
        key
    );
}
