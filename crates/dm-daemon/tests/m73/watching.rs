//! The watch folder of the settings, and several addresses of one file.

use std::path::Path;
use std::time::{Duration, Instant};

use dm_protocol::v1::{DownloadState, ListFilter, MetalinkEnqueueRequest, SettingsPatch};

use crate::support::{Bed, Faults, MIB, Server};

const LONG: Duration = Duration::from_secs(60);

fn watch(folder: Option<&Path>) -> SettingsPatch {
    SettingsPatch {
        watch_dir: Some(folder.map(|f| f.to_string_lossy().into_owned())),
        ..SettingsPatch::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_in_the_watch_folder_is_loaded_once() {
    let bed = Bed::new().await;
    let folder = bed.root.path().join("watch");
    std::fs::create_dir(&folder).unwrap();
    // No other address may be asked: the first cannot exist, the second is this computer.
    std::fs::write(
        folder.join("links.txt"),
        "# mine\nhttp://files.invalid/a.bin\nhttp://127.0.0.1:9/b.bin\n",
    )
    .unwrap();
    bed.set(watch(Some(&folder))).await;

    let deadline = Instant::now() + LONG;
    let failed = folder.join("failed").join("links.txt");
    while !failed.exists() {
        assert!(Instant::now() < deadline, "nothing was loaded");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!folder.join("links.txt").exists());
    assert!(folder.join("processed").join("links.txt").exists());
    let text = std::fs::read_to_string(&failed).unwrap();
    assert!(text.contains("http://127.0.0.1:9/b.bin"), "{text}");
    assert!(!text.contains("files.invalid"), "{text}");
    let filter = ListFilter::default();
    let list = bed.client.list_downloads(&filter, Some(10), None);
    let rows = list.await.unwrap().items;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].filename, "a.bin");

    bed.set(watch(None)).await;
    std::fs::write(folder.join("more.txt"), "http://files.invalid/c.bin\n").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(folder.join("more.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_for_downloads_is_not_watched() {
    let bed = Bed::new().await;
    let missing = bed.root.path().join("missing");
    for folder in [bed.files(), missing, "watch".into()] {
        let refused = bed.client.update_settings(&watch(Some(&folder))).await;
        assert!(refused.is_err(), "{}", folder.display());
    }
    // Neither does the watched folder become one for downloads later.
    let folder = bed.root.path().join("watch");
    std::fs::create_dir(&folder).unwrap();
    bed.set(watch(Some(&folder))).await;
    let later = SettingsPatch {
        default_dest_dir: Some(folder.to_string_lossy().into_owned()),
        ..SettingsPatch::default()
    };
    assert!(bed.client.update_settings(&later).await.is_err());
    let settings = bed.client.get_settings().await.unwrap();
    assert_eq!(Path::new(&settings.default_dest_dir), bed.files());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mirrors_of_one_file_replace_each_other() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    let request = MetalinkEnqueueRequest {
        // Nothing listens at the first one.
        xml_or_url: format!("http://127.0.0.1:9/file.bin\n{}\n", server.url("file.bin")),
        dest_dir: Some(bed.files().to_string_lossy().into_owned()),
        allow_private_network: true,
    };
    let id = bed.client.enqueue_metalink(&request).await.unwrap().id;
    bed.until(&id, DownloadState::Completed, LONG).await;
    let filter = ListFilter::default();
    let list = bed.client.list_downloads(&filter, Some(10), None);
    assert_eq!(list.await.unwrap().items.len(), 1);
    let size = std::fs::metadata(bed.files().join("file.bin"))
        .unwrap()
        .len();
    assert_eq!(size, MIB);
}
