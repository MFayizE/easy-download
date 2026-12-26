//! Named queues: their places, their speed limit, and downloads that move between them.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dm_protocol::v1::{DownloadQueueSpec, DownloadState, ListFilter, ResumeRequest, SettingsPatch};

use crate::support::{Bed, Faults, KIB, MIB, Server};

const LONG: Duration = Duration::from_secs(60);

fn queue(id: &str) -> DownloadQueueSpec {
    DownloadQueueSpec {
        id: id.to_owned(),
        name: id.to_owned(),
        ..DownloadQueueSpec::default()
    }
}

async fn set(bed: &Bed, queues: Vec<DownloadQueueSpec>) {
    bed.set(SettingsPatch {
        queues: Some(queues),
        ..SettingsPatch::default()
    })
    .await;
}

fn to(queue: &str) -> ResumeRequest {
    ResumeRequest {
        restart_from_zero: false,
        queue: Some(queue.to_owned()),
        place: None,
        max_bps: None,
    }
}

async fn queue_of(bed: &Bed, id: &str) -> Option<String> {
    let filter = ListFilter::default();
    let list = bed.client.list_downloads(&filter, Some(50), None);
    let mut rows = list.await.unwrap().items.into_iter();
    rows.find(|row| row.id == id).unwrap().queue
}

/// Each move ends the run, and the next one can come while it is still ending.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quick_moves_end_in_the_last_queue() {
    let bed = Bed::new().await;
    let slow = Faults::default();
    slow.connection_bps.store(16 * KIB, Ordering::SeqCst);
    let server = Server::start(2 * MIB, slow).await;
    let closed = DownloadQueueSpec {
        enabled: false,
        ..queue("closed")
    };
    set(&bed, vec![queue("open"), closed]).await;

    let id = bed.add(&server, "moved.bin", 1).await;
    for round in 0..40_u64 {
        bed.until(&id, DownloadState::Running, LONG).await;
        for name in ["open", "default", "open"] {
            bed.client.resume(&id, to(name)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(round % 8)).await;
        }
        bed.client.resume(&id, to("closed")).await.unwrap();
        // A run that is about to end can still say "Queued" for a moment, and then "Paused".
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            bed.until(&id, DownloadState::Queued, Duration::from_secs(5))
                .await;
            tokio::time::sleep(Duration::from_millis(30)).await;
            let now = bed.state(&id).await;
            if now == DownloadState::Queued {
                break;
            }
            assert!(Instant::now() < deadline, "round {round}: {now:?}");
        }
        bed.client.resume(&id, to("default")).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_holds_its_downloads_and_no_others() {
    let mut bed = Bed::new().await;
    // Two minutes for each file, so that none ends before it is moved, on a busy computer too.
    let slow = Faults::default();
    slow.connection_bps.store(16 * KIB, Ordering::SeqCst);
    let server = Server::start(2 * MIB, slow).await;
    let one = DownloadQueueSpec {
        max_concurrent: 1,
        ..queue("one")
    };
    let closed = DownloadQueueSpec {
        enabled: false,
        ..queue("closed")
    };
    set(&bed, vec![one.clone(), closed.clone()]).await;

    // Moved while they run: the first has the only place, the second waits for it. The first goes
    // through the closed queue, because its old run still counts as running while it ends, and of
    // two that end together either can be the first in the line.
    let first = bed.add(&server, "first.bin", 1).await;
    let second = bed.add(&server, "second.bin", 1).await;
    let free = bed.add(&server, "free.bin", 1).await;
    let held = bed.add(&server, "held.bin", 1).await;
    bed.client.resume(&first, to("closed")).await.unwrap();
    bed.until(&first, DownloadState::Queued, LONG).await;
    bed.client.resume(&first, to("one")).await.unwrap();
    bed.until(&first, DownloadState::Running, LONG).await;
    bed.client.resume(&second, to("one")).await.unwrap();
    bed.until(&second, DownloadState::Queued, LONG).await;
    bed.client.resume(&held, to("closed")).await.unwrap();
    bed.until(&held, DownloadState::Queued, LONG).await;
    assert_eq!(queue_of(&bed, &held).await.as_deref(), Some("closed"));
    assert_eq!(queue_of(&bed, &free).await, None);
    assert!(bed.client.resume(&free, to("unknown")).await.is_err());

    server.faults.connection_bps.store(0, Ordering::SeqCst);
    bed.until(&free, DownloadState::Completed, LONG).await;
    bed.until(&first, DownloadState::Completed, LONG).await;
    bed.until(&second, DownloadState::Completed, LONG).await;
    assert_eq!(bed.state(&held).await, DownloadState::Queued);

    // Both the queues and their downloads are there after a restart.
    bed.restart().await;
    assert_eq!(queue_of(&bed, &held).await.as_deref(), Some("closed"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_ne!(bed.state(&held).await, DownloadState::Running);
    let open = DownloadQueueSpec {
        enabled: true,
        ..closed
    };
    set(&bed, vec![one, open]).await;
    if bed.state(&held).await == DownloadState::Paused {
        bed.client.resume(&held, to("closed")).await.unwrap();
    }
    bed.until(&held, DownloadState::Completed, LONG).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_speed_limit_of_a_queue_is_for_its_downloads_only() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    let slow = DownloadQueueSpec {
        max_bps: Some(128 * KIB),
        ..queue("slow")
    };
    set(&bed, vec![slow]).await;

    let mut request = bed.request(&server, "slow.bin", 4);
    request.start_paused = true;
    let limited = bed.client.enqueue(&request).await.unwrap().id;
    let started = Instant::now();
    bed.client.resume(&limited, to("slow")).await.unwrap();
    let free = bed.add(&server, "free.bin", 4).await;
    bed.until(&free, DownloadState::Completed, LONG).await;
    assert_ne!(bed.state(&limited).await, DownloadState::Completed);
    bed.until(&limited, DownloadState::Completed, LONG).await;
    // 8 s without what is read ahead (see `speed.rs`).
    let took = started.elapsed().as_secs_f64();
    assert!(took > 4.0, "{took} s for 1 MiB at 128 KiB/s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_queue_lets_its_downloads_go() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    let closed = DownloadQueueSpec {
        enabled: false,
        ..queue("closed")
    };
    set(&bed, vec![closed]).await;
    let mut request = bed.request(&server, "file.bin", 1);
    request.start_paused = true;
    let id = bed.client.enqueue(&request).await.unwrap().id;
    bed.client.resume(&id, to("closed")).await.unwrap();
    bed.until(&id, DownloadState::Queued, LONG).await;
    set(&bed, Vec::new()).await;
    bed.until(&id, DownloadState::Completed, LONG).await;
    assert_eq!(queue_of(&bed, &id).await, None);
}
