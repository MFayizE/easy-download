//! Task 3.4: `GET /v1/folders/recent`.

use std::path::Path;

use std::sync::Arc;

use dm_daemon::orchestrator::DaemonServiceAdapter;
use dm_ipc::DaemonService as _;
use dm_ipc::caller::{RemoteCaller, scope};

use crate::support::{Bed, Faults, Server};

async fn download_to(bed: &Bed, server: &Server, folder: &Path, number: usize) {
    std::fs::create_dir_all(folder).unwrap();
    let mut request = bed.request(server, &format!("{number}.bin"), 1);
    request.dest_dir = Some(folder.to_string_lossy().into_owned());
    request.start_paused = true;
    bed.client.enqueue(&request).await.expect("enqueue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_newest_five_usable_folders_are_offered_without_repeats() {
    let bed = Bed::new().await;
    assert_eq!(bed.client.recent_folders().await.expect("empty"), [""; 0]);
    let server = Server::start(1000, Faults::default()).await;
    let folder = |i: usize| bed.files().join(format!("f{i}"));
    for i in [0, 1, 2, 3, 4, 5, 6, 2, 2] {
        download_to(&bed, &server, &folder(i), i).await;
    }
    std::fs::remove_dir_all(folder(6)).unwrap();
    let shown = bed.client.recent_folders().await.expect("folders");
    let expected: Vec<String> = [2, 5, 4, 3, 1]
        .map(|i| folder(i).to_string_lossy().into_owned())
        .to_vec();
    assert_eq!(shown, expected);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(folder(5), std::fs::Permissions::from_mode(0o555)).unwrap();
        let shown = bed.client.recent_folders().await.expect("folders");
        std::fs::set_permissions(folder(5), std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root may write everywhere.
        if dm_platform::current_euid() != 0 {
            assert!(!shown.contains(&expected[1]), "{shown:?}");
        }
    }
}

/// The service the remote listener calls, inside the context it sets for every request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_caller_sees_only_folders_inside_the_root() {
    let bed = Bed::new().await;
    let server = Server::start(1000, Faults::default()).await;
    let inside = bed.files().join("shared/inside");
    let beside = bed.files().join("shared-private");
    let outside = bed.files().join("private");
    for (i, folder) in [&inside, &beside, &outside].into_iter().enumerate() {
        download_to(&bed, &server, folder, i).await;
    }
    assert_eq!(bed.client.recent_folders().await.expect("local").len(), 3);
    let caller = RemoteCaller {
        dest_root: bed.files().join("shared"),
    };
    let manager = Arc::clone(&bed.runtime.as_ref().unwrap().manager);
    let service = DaemonServiceAdapter(manager);
    let shown = scope(caller, service.recent_folders())
        .await
        .expect("remote");
    assert_eq!(shown.folders, [inside.to_string_lossy()]);
}
