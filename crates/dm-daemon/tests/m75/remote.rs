use std::sync::Arc;

use dm_ipc::DaemonService as _;
use dm_ipc::caller::{RemoteCaller, scope};
use dm_protocol::base64;
use dm_protocol::v1::{NetworkSettingsDto, TorrentEnqueueRequest};

use super::support::Bed;

/// A remote caller may not open the local network to a torrent, not even by asking for it.
#[tokio::test]
async fn a_remote_torrent_never_reaches_the_local_network() {
    let bed = Bed::new().await;
    // No test asks the public network.
    let settings = NetworkSettingsDto {
        no_dht: true,
        ..NetworkSettingsDto::default()
    };
    bed.client.update_network_settings(&settings).await.unwrap();
    let service = dm_daemon::orchestrator::DaemonServiceAdapter(Arc::clone(&bed.runtime().manager));
    let request = || TorrentEnqueueRequest {
        magnet_or_torrent_b64: base64::encode(
            b"d4:infod6:lengthi1e4:name1:a12:piece lengthi16384e6:pieces20:01234567890123456789ee",
        ),
        dest_dir: None,
        selected_files: None,
        seed_ratio: 0.0,
        allow_lan_peers: true,
        allow_private_network: true,
    };
    let saved = |id: &str| {
        let dirs = dm_platform::resolve_app_dirs(Some(&bed.root.path().join("portable")), None);
        let db = rusqlite::Connection::open(dirs.unwrap().db_path()).unwrap();
        let text: String = db
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                [format!("dl_resume:{id}")],
                |row| row.get(0),
            )
            .unwrap();
        let job: serde_json::Value = serde_json::from_str(&text).unwrap();
        (
            job["allow_lan_peers"].as_bool().unwrap(),
            job["allow_private_network"].as_bool().unwrap(),
        )
    };
    let caller = RemoteCaller {
        dest_root: bed.files(),
    };
    let remote = scope(caller, service.enqueue_torrent(request()));
    let remote = remote.await.unwrap().id;
    assert_eq!(saved(&remote), (false, false));
    // The list takes a torrent only once.
    bed.client.delete_download(&remote, true).await.unwrap();
    let local = bed.client.enqueue_torrent(&request()).await.unwrap().id;
    assert_eq!(saved(&local), (true, true), "a local user may");
    bed.client.delete_download(&local, true).await.unwrap();
}
