use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dm_ipc::caller::{RemoteCaller, scope};
use dm_ipc::{DaemonService as _, IpcError};
use dm_platform::{FileSystemKind, PlatformError, VolumeInfo};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    DownloadEvent, DownloadState, EnqueueRequest, ResumeRequest, SettingsPatch,
    StreamEnqueueRequest,
};
use dm_storage::storage::VolumeProber;
use dm_storage::{CoalescedPositionedStorage, OsFinalizeHooks};
use serde_json::json;

use super::support::{Bed, text};

const MIB: u64 = 1024 * 1024;

/// Free space by the name of a folder on the path; every other place has plenty.
#[derive(Default)]
struct Disks(Mutex<HashMap<&'static str, u64>>);

impl VolumeProber for Disks {
    fn probe_volume(&self, dir: &Path) -> Result<VolumeInfo, PlatformError> {
        let disks = self.0.lock().unwrap();
        let free = dir
            .iter()
            .find_map(|part| disks.get(part.to_str()?))
            .copied();
        Ok(VolumeInfo {
            fs_kind: FileSystemKind::Ntfs,
            available_bytes: free.unwrap_or(1 << 40),
            max_file_size: None,
            supports_sparse_or_prealloc: true,
            supports_motw: true,
        })
    }
}

struct Two {
    bed: Bed,
    disks: Arc<Disks>,
    overflow: PathBuf,
}

/// A daemon whose normal folder has `main` bytes free and whose overflow folder has `other`.
async fn two(main: u64, other: u64) -> Two {
    let disks = Arc::new(Disks::default());
    let storage = CoalescedPositionedStorage::with_test_hooks(
        Arc::<Disks>::clone(&disks),
        Arc::new(OsFinalizeHooks),
        0,
        None,
    );
    let bed = Bed::with(Arc::new(storage)).await;
    let overflow = bed.root.path().join("overflow");
    std::fs::create_dir(&overflow).unwrap();
    disks
        .0
        .lock()
        .unwrap()
        .extend([("files", main), ("overflow", other)]);
    let two = Two {
        bed,
        disks,
        overflow,
    };
    two.set(&text(&two.overflow)).await.unwrap();
    two.bed.site.put("/big.bin", vec![7u8; 1024 * 1024]);
    two
}

impl Two {
    async fn set(&self, folder: &str) -> Result<Option<String>, IpcError> {
        let patch = SettingsPatch {
            overflow_dir: Some((!folder.is_empty()).then(|| folder.to_owned())),
            ..SettingsPatch::default()
        };
        let view = self.bed.client.update_settings(&patch).await?;
        Ok(view.overflow_dir)
    }

    fn free(&self, disk: &'static str, bytes: u64) {
        self.disks.0.lock().unwrap().insert(disk, bytes);
    }
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).unwrap().next().is_none()
}

#[tokio::test]
async fn a_file_that_does_not_fit_goes_to_the_overflow_folder_and_the_user_is_told() {
    let two = two(1024, 100 * MIB).await;
    let mut events = two.bed.client.subscribe_events(Some(50)).await.unwrap();
    let id = two.bed.add("/big.bin").await;
    let done = two.bed.finished(&id).await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert_eq!(done.summary.dest_dir, text(&two.overflow));
    assert!(two.overflow.join("big.bin").is_file());
    assert!(is_empty(&two.bed.files()), "something was written there");
    let told = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Ok(Some(DownloadEvent::RuleApplied {
                id: about,
                rule_name,
                dest_dir,
                ..
            })) = events.next_event().await
            {
                break (about, rule_name, dest_dir);
            }
        }
    });
    assert_eq!(
        told.await.expect("no event"),
        (id, Some("Overflow folder".to_owned()), text(&two.overflow))
    );

    // With room in the normal folder nothing changes.
    two.free("files", 100 * MIB);
    let done = two.bed.finished(&two.bed.add("/big.bin").await).await;
    assert_eq!(done.summary.dest_dir, text(&two.bed.files()));
}

#[tokio::test]
async fn a_file_that_fits_nowhere_is_refused_and_nothing_is_written() {
    let two = two(1024, 1024).await;
    let done = two.bed.finished(&two.bed.add("/big.bin").await).await;
    assert_eq!(done.summary.state, DownloadState::Failed);
    assert_eq!(
        done.summary.error_code,
        Some(ErrorCode::InsufficientDiskSpace)
    );
    let message = done.error_message.unwrap();
    assert!(
        message.contains("1048576") && message.contains("1024"),
        "{message}"
    );
    assert!(is_empty(&two.bed.files()) && is_empty(&two.overflow));
}

#[tokio::test]
async fn a_file_of_unknown_size_stays_in_the_normal_folder() {
    let two = two(1024, 100 * MIB).await;
    two.bed.site.put("/unsized.bin", vec![7u8; 512]);
    let done = two.bed.finished(&two.bed.add("/unsized.bin").await).await;
    assert_eq!(done.summary.dest_dir, text(&two.bed.files()));
    assert!(is_empty(&two.overflow));
}

#[tokio::test]
async fn a_missing_overflow_folder_is_ignored_and_never_created() {
    let two = two(1024, 100 * MIB).await;
    // It must exist when it is set, and it must be an absolute path.
    for bad in [
        "overflow",
        "../overflow",
        &text(&two.bed.root.path().join("no")),
    ] {
        assert!(two.set(bad).await.is_err(), "{bad}");
    }
    std::fs::remove_dir(&two.overflow).unwrap();
    let done = two.bed.finished(&two.bed.add("/big.bin").await).await;
    assert_eq!(
        done.summary.error_code,
        Some(ErrorCode::InsufficientDiskSpace)
    );
    assert!(!two.overflow.exists());
    // Without the setting there is only the normal folder.
    assert_eq!(two.set("").await.unwrap(), None);
}

#[tokio::test]
async fn the_choice_does_not_change_later() {
    let two = two(1024, 100 * MIB).await;
    two.bed.site.put("/slow.bin", vec![7u8; 8 * 1024 * 1024]);
    let id = two.bed.add("/slow.bin").await;
    two.bed
        .until(&id, |d| d.summary.state == DownloadState::Running)
        .await;
    two.bed.client.pause(&id).await.unwrap();
    two.bed
        .until(&id, |d| d.summary.state == DownloadState::Paused)
        .await;
    two.free("files", 100 * MIB);
    let resume = ResumeRequest {
        restart_from_zero: true,
        queue: None,
        place: None,
        max_bps: None,
    };
    two.bed.client.resume(&id, resume).await.unwrap();
    let paused = two.bed.detail(&id).await;
    assert_eq!(paused.summary.dest_dir, text(&two.overflow));
    assert!(is_empty(&two.bed.files()));
}

#[tokio::test]
async fn a_stream_with_a_size_estimate_follows_the_same_rule() {
    let two = two(1024, 1 << 40).await;
    let site = &two.bed.site;
    site.put(
        "/master.m3u8",
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=8000000\nindex.m3u8\n",
    );
    site.put(
        "/index.m3u8",
        "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\ns0.ts\n#EXT-X-ENDLIST\n",
    );
    let request: StreamEnqueueRequest = serde_json::from_value(json!({
        "url": site.url("/master.m3u8"),
        "filename": "film.mp4",
        "allow_private_network": true,
        "start_paused": true,
    }))
    .unwrap();
    let id = two.bed.client.enqueue_stream(&request).await.unwrap().id;
    assert_eq!(
        two.bed.detail(&id).await.summary.dest_dir,
        text(&two.overflow)
    );
    two.free("overflow", 1024);
    let refused = two.bed.client.enqueue_stream(&request).await;
    assert!(
        matches!(
            refused,
            Err(IpcError::Api {
                code: ErrorCode::InsufficientDiskSpace,
                ..
            })
        ),
        "{refused:?}"
    );
}

/// The daemon never lets a remote caller use a private address, so the remote part ends with what
/// is stored for the job; a second job shows what the stored value does.
#[tokio::test]
async fn a_remote_caller_never_gets_an_overflow_folder_outside_its_root() {
    let two = two(1024, 100 * MIB).await;
    let service =
        dm_daemon::orchestrator::DaemonServiceAdapter(Arc::clone(&two.bed.runtime().manager));
    let stored = |id: &str| {
        let dirs = dm_platform::resolve_app_dirs(Some(&two.bed.root.path().join("portable")), None)
            .unwrap();
        let db = rusqlite::Connection::open(dirs.db_path()).unwrap();
        db.query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [format!("dl_overflow:{id}")],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    for (root, inside) in [(two.bed.files(), false), (two.bed.root.path().into(), true)] {
        let request: EnqueueRequest = serde_json::from_value(json!({
            "url": "https://example.com/big.bin",
            "dest_dir": text(&two.bed.files()),
            "start_paused": true,
        }))
        .unwrap();
        let caller = RemoteCaller {
            dest_root: root.clone(),
        };
        let added = scope(caller, service.enqueue(request)).await.unwrap();
        let folder = stored(&added.id);
        if inside {
            assert!(folder.ends_with("overflow"), "{folder}");
        } else {
            assert_eq!(folder, "", "a folder outside {}", root.display());
        }
    }

    let mut request = two.bed.request("/big.bin");
    request.start_paused = true;
    let id = two.bed.client.enqueue(&request).await.unwrap().id;
    let dirs =
        dm_platform::resolve_app_dirs(Some(&two.bed.root.path().join("portable")), None).unwrap();
    rusqlite::Connection::open(dirs.db_path())
        .unwrap()
        .execute(
            "INSERT INTO settings (key, value_json, updated_at) VALUES (?1, '', 0)",
            [format!("dl_overflow:{id}")],
        )
        .unwrap();
    let resume = ResumeRequest {
        restart_from_zero: false,
        queue: None,
        place: None,
        max_bps: None,
    };
    two.bed.client.resume(&id, resume).await.unwrap();
    let done = two.bed.finished(&id).await;
    assert_eq!(
        done.summary.error_code,
        Some(ErrorCode::InsufficientDiskSpace)
    );
    assert!(is_empty(&two.overflow));
}
