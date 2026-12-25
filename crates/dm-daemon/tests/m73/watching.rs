//! The watch folder of the settings, and several addresses of one file.

use std::path::Path;
use std::time::{Duration, Instant};

use dm_protocol::v1::{
    DownloadState, ExtractDownloadRequest, ListFilter, MetalinkEnqueueRequest, RelinkRequest,
    SettingsPatch, TorrentEnqueueRequest,
};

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

/// What a website sends must not start more downloads by landing in the watch folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_downloaded_into_the_watch_folder() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    let folder = bed.files().join("watch");
    std::fs::create_dir(&folder).unwrap();
    bed.set(watch(Some(&folder))).await;
    let watched = Some(folder.to_string_lossy().into_owned());

    let mut file = bed.request(&server, "links.txt", 1);
    file.dest_dir.clone_from(&watched);
    assert!(bed.client.enqueue(&file).await.is_err());
    let metalink = MetalinkEnqueueRequest {
        xml_or_url: format!("{}\n{}\n", server.url("a.txt"), server.url("a.txt?b")),
        dest_dir: watched,
        allow_private_network: true,
    };
    assert!(bed.client.enqueue_metalink(&metalink).await.is_err());

    // A torrent leads there with a folder of its own.
    let torrent = |inner: &str| TorrentEnqueueRequest {
        magnet_or_torrent_b64: dm_net::proxy::encode_base64(
            format!(
                "d8:announce28:http://127.0.0.1:9/announce/4:infod5:filesld6:lengthi9e4:pathl\
                 5:a.txteee4:name5:{inner}12:piece lengthi16384e6:pieces20:01234567890123456789ee"
            )
            .as_bytes(),
        ),
        dest_dir: Some(bed.files().to_string_lossy().into_owned()),
        selected_files: None,
        seed_ratio: 0.0,
        allow_lan_peers: false,
        allow_private_network: true,
    };
    let refused = bed.client.enqueue_torrent(&torrent("watch")).await;
    assert!(refused.unwrap_err().to_string().contains("watch folder"));
    bed.client.enqueue_torrent(&torrent("other")).await.unwrap();

    // Neither does a complete file move there.
    let id = bed.add(&server, "b.txt", 1).await;
    bed.until(&id, DownloadState::Completed, LONG).await;
    let place = folder.join("b.txt").to_string_lossy().into_owned();
    let request = RelinkRequest {
        new_path: place,
        verify_blake3: false,
        move_file: true,
    };
    assert!(bed.client.relink(&id, &request).await.is_err());
    assert!(bed.files().join("b.txt").exists());
}

/// The answer that comes at once must not be a way around a virus scanner or a wrong signature.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_file_is_not_extracted() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    let id = bed.add(&server, "a.zip", 1).await;
    bed.until(&id, DownloadState::Completed, LONG).await;
    let store = bed.runtime.as_ref().unwrap().manager.store();
    let blocked = store.update_postproc_result(&id, Some("blocked".into()), None, None, None);
    blocked.await.unwrap();
    for background in [false, true] {
        let request = ExtractDownloadRequest {
            password: None,
            delete_archive: false,
            media: None,
            background,
        };
        let refused = bed.client.extract_download(&id, &request).await;
        let text = refused.unwrap_err().to_string();
        assert!(text.contains("a check failed"), "{text}");
    }
}
