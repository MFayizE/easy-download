use std::time::Duration;

use dm_ipc::IpcError;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    DownloadState, ExtractDownloadRequest, HookConfigDto, PostProcSettingsDto, SignatureStatus,
    VerifyRequest,
};

use super::support::{Bed, Signer, text, zip};

fn refusal(result: Result<impl std::fmt::Debug, IpcError>) -> (u16, ErrorCode) {
    match result.expect_err("must be refused") {
        IpcError::Api { status, code, .. } => (status, code),
        other => panic!("{other:?}"),
    }
}

fn sha256_line(file: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, file);
    let hex = digest.as_ref().iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    });
    format!("{hex}  data.zip\n")
}

#[tokio::test]
async fn every_enabled_step_runs_after_a_real_download() {
    let bed = Bed::new().await;
    let (signer, file) = (Signer::new(1), zip());
    bed.client
        .add_signing_key(&signer.request("Publisher"))
        .await
        .unwrap();
    bed.everything_on(0).await;
    bed.site.put("/data.zip", file.clone());
    bed.site.put("/data.zip.sha256", sha256_line(&file));
    bed.site.put("/data.zip.minisig", signer.sign(&file));

    let id = bed.add("/data.zip").await;
    let done = bed.finished(&id).await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert_eq!(
        (
            done.postproc_status.as_deref(),
            done.postproc_message.as_deref()
        ),
        (Some("ok"), Some("extracted to the folder data"))
    );
    let signature = done.signature.expect("signature");
    assert_eq!(signature.status, SignatureStatus::Verified);
    assert_eq!(signature.key_name.as_deref(), Some("Publisher"));
    assert_eq!(
        signature.trusted_comment.as_deref(),
        Some("timestamp:1790000000file:data.zip"),
        "without the tab character"
    );

    assert_eq!(
        std::fs::read(bed.files().join("data").join("inside.txt")).unwrap(),
        b"extracted content"
    );
    let note = std::fs::read_to_string(bed.hook_note()).unwrap();
    assert_eq!(note.trim(), "data.zip");
    let posts = bed.site.posts();
    assert_eq!(posts.len(), 1);
    let post: serde_json::Value = serde_json::from_str(&posts[0]).unwrap();
    assert_eq!(post["download_id"], id.as_str());
    assert_eq!(post["filename"], "data.zip");
    assert_eq!(post["postproc_status"], "ok");
    assert!(bed.site.asked().contains(&"/data.zip.sha256".to_owned()));
    // VirusTotal stays off: no lookup result was stored for the user to see.
    assert!(
        !bed.client
            .get_postproc_settings()
            .await
            .unwrap()
            .settings
            .virustotal_enabled
    );
}

#[tokio::test]
async fn the_default_settings_send_no_other_request_and_run_nothing() {
    let bed = Bed::new().await;
    let file = zip();
    bed.site.put("/data.zip", file.clone());
    bed.site
        .put("/data.zip.minisig", Signer::new(1).sign(&file));
    let done = bed.finished(&bed.add("/data.zip").await).await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert_eq!(done.postproc_status, None);
    assert_eq!(done.signature, None);
    assert_eq!(bed.site.asked(), ["/data.zip"]);
    bed.assert_nothing_used_the_file();
}

#[tokio::test]
async fn a_failed_signature_stops_everything() {
    let bed = Bed::new().await;
    let (signer, file) = (Signer::new(1), zip());
    bed.client
        .add_signing_key(&signer.request("Publisher"))
        .await
        .unwrap();
    bed.everything_on(0).await;
    let good = signer.sign(&file);
    for (name, signature) in [
        ("/file.zip", signer.sign(b"another file")),
        (
            "/comment.zip",
            good.replace("file:data.zip", "file:evil.zip"),
        ),
    ] {
        bed.site.put(name, file.clone());
        bed.site.put(&format!("{name}.minisig"), signature);
        let id = bed.add(name).await;
        let done = bed.finished(&id).await;
        assert_eq!(done.summary.state, DownloadState::Failed, "{name}");
        assert_eq!(
            done.summary.error_code,
            Some(ErrorCode::LocalFileCorrupted),
            "{name}"
        );
        assert!(
            done.error_message
                .unwrap()
                .contains("signature check failed")
        );
        assert_eq!(done.signature.unwrap().status, SignatureStatus::Failed);
        assert_eq!(done.postproc_status, None);
        assert!(
            !bed.files().join(name.trim_start_matches('/')).exists(),
            "{name} got its final name"
        );
        let extract = ExtractDownloadRequest::default();
        assert_eq!(
            refusal(bed.client.extract_download(&id, &extract).await),
            (409, ErrorCode::LocalFileCorrupted)
        );
        assert_eq!(
            refusal(bed.client.preview_download(&id).await),
            (409, ErrorCode::LocalFileCorrupted)
        );
        assert_eq!(refusal(bed.client.download_receipt(&id).await).0, 409);
    }
    bed.assert_nothing_used_the_file();
}

#[tokio::test]
async fn a_scanner_or_checksum_that_objects_stops_everything_after_it() {
    let bed = Bed::new().await;
    let file = zip();
    bed.site.put("/data.zip", file.clone());
    // 1 is a threat, 2 a scan that did not work. Neither says that the file is clean.
    for code in [1, 2] {
        bed.everything_on(code).await;
        let done = bed.finished(&bed.add("/data.zip").await).await;
        assert_eq!(done.summary.state, DownloadState::Completed);
        assert_eq!(done.postproc_status.as_deref(), Some("blocked"), "{code}");
        assert!(done.postproc_message.unwrap().contains("virus scanner"));
        bed.assert_nothing_used_the_file();
    }

    bed.everything_on(0).await;
    bed.site
        .put("/data.zip.sha256", sha256_line(b"another file"));
    let done = bed.finished(&bed.add("/data.zip").await).await;
    assert_eq!(done.postproc_status.as_deref(), Some("blocked"));
    assert!(done.postproc_message.unwrap().contains("checksum"));
    bed.assert_nothing_used_the_file();
}

#[tokio::test]
async fn an_unknown_key_or_an_old_format_is_shown_and_never_trusted() {
    let bed = Bed::new().await;
    let (known, unknown, file) = (Signer::new(1), Signer::new(2), zip());
    bed.client
        .add_signing_key(&known.request("Publisher"))
        .await
        .unwrap();
    bed.site.put("/unknown.zip", file.clone());
    bed.site.put("/unknown.zip.minisig", unknown.sign(&file));
    bed.site.put("/old.zip", file.clone());
    bed.site
        .put("/old.zip.minisig", known.sign_as(*b"Ed", &file));
    bed.site.put("/page.zip", file.clone());
    bed.site
        .put("/page.zip.minisig", "<html>Not here, sorry</html>");

    let done = bed.finished(&bed.add("/unknown.zip").await).await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    let signature = done.signature.unwrap();
    assert_eq!(signature.status, SignatureStatus::NotVerified);
    assert_eq!(signature.key_id.as_deref(), Some("0202020202020202"));
    assert_eq!(
        (signature.key_name, signature.trusted_comment),
        (None, None)
    );
    let done = bed.finished(&bed.add("/old.zip").await).await;
    assert_eq!(done.signature.unwrap().status, SignatureStatus::Unsupported);
    let done = bed.finished(&bed.add("/page.zip").await).await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert_eq!(done.signature, None);

    let keys = bed.client.list_signing_keys().await.unwrap().items;
    assert_eq!(keys.len(), 1, "a key was approved without the user");
}

#[tokio::test]
async fn files_beside_a_download_are_requested_under_its_own_rules() {
    let bed = Bed::new().await;
    bed.client
        .add_signing_key(&Signer::new(1).request("Publisher"))
        .await
        .unwrap();
    bed.everything_on(0).await;
    // The same machine under another name, which is not on the list.
    let outside = super::support::Site::start().await;
    let elsewhere = format!("http://localhost:{}/data.zip.x", outside.address.port());
    bed.site.put("/data.zip", zip());
    for name in ["/data.zip.minisig", "/data.zip.sha256"] {
        bed.site.redirect(name, &elsewhere);
    }
    let mut request = bed.request("/data.zip");
    request.allowed_hosts = Some(vec!["127.0.0.1".to_owned()]);
    let id = bed.client.enqueue(&request).await.unwrap().id;
    let done = bed.finished(&id).await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert!(bed.site.asked().contains(&"/data.zip.minisig".to_owned()));
    assert!(outside.asked().is_empty(), "{:?}", outside.asked());
}

#[tokio::test]
async fn checking_again_follows_the_file() {
    let bed = Bed::new().await;
    let (signer, file) = (Signer::new(1), zip());
    bed.site.put("/data.zip", file.clone());
    let id = bed.add("/data.zip").await;
    bed.finished(&id).await;
    let check = VerifyRequest {
        check_signature: true,
        ..VerifyRequest::default()
    };
    let status = async |request: &VerifyRequest| {
        let answer = bed.client.verify(&id, request).await.unwrap();
        answer.signature.unwrap().status
    };
    assert_eq!(status(&check).await, SignatureStatus::None);

    // A signature beside the file, and one named by the caller.
    let beside = bed.files().join("data.zip.minisig");
    std::fs::write(&beside, signer.sign(&file)).unwrap();
    assert_eq!(status(&check).await, SignatureStatus::NotVerified);
    bed.client
        .add_signing_key(&signer.request("Publisher"))
        .await
        .unwrap();
    assert_eq!(status(&check).await, SignatureStatus::Verified);
    let named = bed.root.path().join("other.minisig");
    std::fs::write(&named, signer.sign(b"another file")).unwrap();
    let by_name = VerifyRequest {
        signature_path: Some(text(&named)),
        ..check.clone()
    };
    assert_eq!(status(&by_name).await, SignatureStatus::Failed);
    let detail = bed.detail(&id).await;
    assert_eq!(detail.summary.state, DownloadState::Failed);
    let extract = ExtractDownloadRequest::default();
    assert_eq!(
        refusal(bed.client.extract_download(&id, &extract).await).0,
        409
    );

    // The right signature brings the download back; without a key nothing does.
    bed.client
        .delete_signing_key("0101010101010101")
        .await
        .unwrap();
    assert_eq!(status(&check).await, SignatureStatus::NotVerified);
    assert_eq!(bed.detail(&id).await.summary.state, DownloadState::Failed);
    bed.client
        .add_signing_key(&signer.request("Publisher"))
        .await
        .unwrap();
    assert_eq!(status(&check).await, SignatureStatus::Verified);
    assert_eq!(
        bed.detail(&id).await.summary.state,
        DownloadState::Completed
    );

    // A changed file fails too.
    std::fs::write(bed.files().join("data.zip"), b"changed").unwrap();
    assert_eq!(status(&check).await, SignatureStatus::Failed);
    assert_eq!(bed.detail(&id).await.summary.state, DownloadState::Failed);
}

#[tokio::test]
async fn running_steps_stop_with_the_download_and_with_the_daemon() {
    let mut bed = Bed::new().await;
    let slow = bed.program("slow", "ping -n 60 127.0.0.1 >nul", "sleep 60");
    let settings = PostProcSettingsDto {
        hook: HookConfigDto {
            enabled: true,
            executable: text(&slow),
            args_template: Vec::new(),
            timeout_secs: 120,
        },
        ..PostProcSettingsDto::default()
    };
    bed.client
        .update_postproc_settings(&settings)
        .await
        .unwrap();
    bed.site.put("/data.zip", zip());
    let running = |d: &dm_protocol::v1::DownloadDetail| {
        d.summary.state == DownloadState::Completed
            && d.postproc_status.as_deref() == Some("running")
    };
    let within = Duration::from_secs(20);

    let id = bed.add("/data.zip").await;
    bed.until(&id, running).await;
    tokio::time::timeout(within, bed.client.delete_download(&id, true))
        .await
        .expect("the delete waited for the hook")
        .unwrap();
    assert!(!bed.files().join("data.zip").exists());

    let id = bed.add("/data.zip").await;
    bed.until(&id, running).await;
    tokio::time::timeout(within, bed.restart())
        .await
        .expect("the shutdown waited for the hook");
    let detail = bed.detail(&id).await;
    assert_eq!(detail.summary.state, DownloadState::Completed);
    assert_eq!(detail.postproc_status.as_deref(), Some("interrupted"));
}

#[tokio::test]
async fn a_deleted_download_leaves_no_settings_row() {
    let bed = Bed::new().await;
    let signer = Signer::new(1);
    bed.client
        .add_signing_key(&signer.request("Publisher"))
        .await
        .unwrap();
    // A scanner that objects, because only a failed step stores a message.
    bed.everything_on(1).await;
    let file = zip();
    bed.site.put("/data.zip", file.clone());
    bed.site.put("/data.zip.minisig", signer.sign(&file));
    let mut request = bed.request("/data.zip");
    request.dest_dir = Some(text(&bed.files()));
    request.allowed_hosts = Some(vec!["127.0.0.1".to_owned()]);
    let id = bed.client.enqueue(&request).await.unwrap().id;
    let done = bed.finished(&id).await;
    assert_eq!(done.postproc_status.as_deref(), Some("blocked"));

    let dirs = dm_platform::resolve_app_dirs(Some(&bed.root.path().join("portable")), None);
    let db = rusqlite::Connection::open(dirs.unwrap().db_path()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let rows = || {
        db.prepare("SELECT key FROM settings WHERE key LIKE '%:' || ?1")
            .unwrap()
            .query_map([&id], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|key| key.unwrap().split(':').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let written = rows();
    for key in ["dl_dest", "dl_private", "dl_hosts", "dl_post", "dl_sig"] {
        assert!(written.iter().any(|k| k == key), "no {key} in {written:?}");
    }
    // Rows that this download does not have by itself: remote callers, streams, media, hand-off.
    for key in [
        "dl_overflow",
        "dl_proto",
        "dl_media",
        "dl_stream",
        "dl_vault",
        "dl_handoff",
    ] {
        db.execute(
            "INSERT OR REPLACE INTO settings (key, value_json, updated_at) VALUES (?1, '{}', 0)",
            [format!("{key}:{id}")],
        )
        .unwrap();
    }
    bed.client.delete_download(&id, false).await.unwrap();
    assert_eq!(rows(), Vec::<String>::new());
}
