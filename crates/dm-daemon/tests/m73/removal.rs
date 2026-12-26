//! Deleting files into the recycle bin and for good, and downloading something again.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dm_ipc::IpcError;
use dm_platform::PlatformError;
use dm_protocol::v1::{
    CancelRequest, DownloadState, DownloadSummary, EnqueueRequest, ListFilter,
    MetalinkEnqueueRequest, ResumeRequest,
};

use crate::line::ftp_server;
use crate::support::{Bed, Faults, KIB, MIB, Server};

const LONG: Duration = Duration::from_secs(60);

/// A recycle bin in the folder of the test. The one of the user is left alone.
fn give_bin(bed: &Bed) -> PathBuf {
    let bin = bed.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let target = bin.clone();
    let runtime = bed.runtime.as_ref().unwrap();
    runtime.manager.set_trash(Arc::new(move |path| {
        std::fs::rename(path, target.join(path.file_name().unwrap()))?;
        Ok(())
    }));
    bin
}

async fn rows(bed: &Bed) -> Vec<DownloadSummary> {
    let filter = ListFilter::default();
    let list = bed.client.list_downloads(&filter, Some(50), None);
    list.await.unwrap().items
}

async fn again(bed: &Bed, id: &str) -> Result<(), IpcError> {
    let request = ResumeRequest {
        restart_from_zero: true,
        ..ResumeRequest::default()
    };
    bed.client.resume(id, request).await
}

/// The only download beside `old`.
async fn the_other(bed: &Bed, old: &str) -> DownloadSummary {
    let mut rows = rows(bed).await;
    rows.retain(|row| row.id != old);
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows.remove(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_file_goes_to_the_recycle_bin() {
    let bed = Bed::new().await;
    let bin = give_bin(&bed);
    let server = Server::start(64 * KIB, Faults::default()).await;
    let id = bed.add(&server, "report.bin", 1).await;
    bed.until(&id, DownloadState::Completed, LONG).await;
    bed.client.trash_download(&id).await.unwrap();
    assert!(!bed.files().join("report.bin").exists());
    assert_eq!(
        std::fs::metadata(bin.join("report.bin")).unwrap().len(),
        64 * KIB
    );
    assert_eq!(rows(&bed).await.len(), 0);

    // An unfinished one leaves nothing, in the bin neither.
    let slow = Faults::default();
    slow.connection_bps.store(16 * KIB, Ordering::SeqCst);
    let server = Server::start(MIB, slow).await;
    let id = bed.add(&server, "part.bin", 1).await;
    bed.until(&id, DownloadState::Running, LONG).await;
    bed.client.trash_download(&id).await.unwrap();
    assert_eq!(std::fs::read_dir(bed.files()).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_recycle_bin_the_file_stays_until_the_user_says_so() {
    let bed = Bed::new().await;
    let runtime = bed.runtime.as_ref().unwrap();
    let none = |_: &std::path::Path| Err(PlatformError::Unsupported("recycle bin".to_owned()));
    runtime.manager.set_trash(Arc::new(none));
    let server = Server::start(KIB, Faults::default()).await;
    let id = bed.add(&server, "report.bin", 1).await;
    bed.until(&id, DownloadState::Completed, LONG).await;
    let refused = bed.client.trash_download(&id).await;
    assert!(
        matches!(refused, Err(IpcError::Api { status: 422, .. })),
        "{refused:?}"
    );
    assert!(bed.files().join("report.bin").exists());
    assert_eq!(bed.state(&id).await, DownloadState::Completed);
    bed.client.delete_download(&id, true).await.unwrap();
    assert!(!bed.files().join("report.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_files_of_a_download_are_deleted_with_it() {
    let bed = Bed::new().await;
    let server = Server::start(KIB, Faults::default()).await;
    let file = |name: &str| {
        format!(
            r#"<file name="{name}"><size>{KIB}</size><url>{}</url></file>"#,
            server.url(name)
        )
    };
    let request = MetalinkEnqueueRequest {
        xml_or_url: format!(
            r#"<?xml version="1.0"?><metalink xmlns="urn:ietf:params:xml:ns:metalink">{}{}</metalink>"#,
            file("one.bin"),
            file("two.bin")
        ),
        dest_dir: Some(bed.files().to_string_lossy().into_owned()),
        allow_private_network: true,
    };
    let id = bed.client.enqueue_metalink(&request).await.unwrap().id;
    bed.until(&id, DownloadState::Completed, LONG).await;
    std::fs::write(bed.files().join("mine.txt"), "x").unwrap();
    bed.client.delete_download(&id, true).await.unwrap();
    let left: Vec<_> = std::fs::read_dir(bed.files())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["mine.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_download_can_be_loaded_again() {
    let bed = Bed::new().await;
    let server = Server::start(64 * KIB, Faults::default()).await;
    let mut request = bed.request(&server, "report.bin", 1);
    request.tags = vec!["browser:chrome".to_owned(), "work".to_owned()];
    request.notes = Some("for Monday".to_owned());
    request.max_bps = Some(MIB);
    let old = bed.client.enqueue(&request).await.unwrap().id;
    bed.until(&old, DownloadState::Completed, LONG).await;

    again(&bed, &old).await.unwrap();
    let new = the_other(&bed, &old).await;
    bed.until(&new.id, DownloadState::Completed, LONG).await;
    let detail = bed.detail(&new.id).await;
    let saved = detail.summary.final_path.unwrap();
    assert!(saved.ends_with("report (1).bin"), "{saved}");
    assert_eq!(detail.summary.max_bps, Some(MIB));
    assert_eq!(
        (detail.tags, detail.notes.as_str()),
        (vec!["work".to_owned()], "for Monday")
    );
    assert_eq!(bed.state(&old).await, DownloadState::Completed);
    assert!(bed.files().join("report.bin").exists());
    assert!(bed.files().join("report (1).bin").exists());

    // Without the wish to start from zero it stays an error, as it was.
    let refused = bed.client.resume(&old, ResumeRequest::default()).await;
    assert!(matches!(refused, Err(IpcError::Api { status: 409, .. })));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_download_is_replaced_by_the_new_one() {
    let bed = Bed::new().await;
    let slow = Faults::default();
    slow.connection_bps.store(16 * KIB, Ordering::SeqCst);
    let server = Server::start(MIB, slow).await;
    let old = bed.add(&server, "big.bin", 1).await;
    bed.until(&old, DownloadState::Running, LONG).await;
    let cancel = CancelRequest::default();
    bed.client.cancel(&old, cancel).await.unwrap();

    server.faults.connection_bps.store(0, Ordering::SeqCst);
    again(&bed, &old).await.unwrap();
    let new = the_other(&bed, &old).await;
    assert_eq!(rows(&bed).await.len(), 1, "the cancelled one is gone");
    bed.until(&new.id, DownloadState::Completed, LONG).await;
    assert_eq!(bed.detail(&new.id).await.summary.filename, "big.bin");
}

/// The row of such a download shows neither the user name nor the options it was added with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_over_ftp_can_be_loaded_again() {
    let mut bed = Bed::new().await;
    let address = ftp_server(2048).await;
    let request: EnqueueRequest = serde_json::from_value(serde_json::json!({
        "url": format!("ftp://some%20one@{address}/pub/file.bin"),
        "dest_dir": bed.files().to_string_lossy(),
        "allow_private_network": true,
        "allow_plaintext_ftp": true,
    }))
    .unwrap();
    let old = bed.client.enqueue(&request).await.unwrap().id;
    bed.until(&old, DownloadState::Completed, LONG).await;
    std::fs::remove_file(bed.files().join("file.bin")).unwrap();
    // It is stored, so a restart does not change it.
    bed.restart().await;
    again(&bed, &old).await.unwrap();
    let new = the_other(&bed, &old).await;
    bed.until(&new.id, DownloadState::Completed, LONG).await;
    let file = std::fs::metadata(bed.files().join("file.bin")).unwrap();
    assert_eq!(file.len(), 2048);
}
