//! Part A of M7.3 (the shared limit) and task 3.5 (diagnostics).

use std::time::{Duration, Instant};

use std::sync::Arc;
use std::sync::atomic::Ordering;

use dm_protocol::v1::{
    AdaptiveThrottleConfig, DownloadDiagnostics, DownloadState, ScheduleConfig, ScheduleSlot,
    SlowAction, SlowCause, TorrentEnqueueRequest,
};
use dm_storage::CoalescedPositionedStorage;
use dm_storage::finalize::OsFinalizeHooks;
use dm_storage::storage::OsVolumeProber;

use crate::support::{Bed, FakeCost, Faults, KIB, MIB, Server};

const CAP: u64 = 512 * KIB;
/// Long enough for every cause to be measured, on a busy machine too.
const LONG: Duration = Duration::from_secs(60);

fn seconds(bytes: u64, bps: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let (bytes, bps) = (bytes as f64, bps as f64);
    bytes / bps
}

/// `512 KiB/s` for the whole daemon is `512 KiB/s` on the wire, whatever the number of segments,
/// and the diagnosis says so. Without a limit the same download is over at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_shared_limit_bounds_segments_and_explains_itself() {
    let bed = Bed::new().await;
    let server = Server::start(4 * MIB, Faults::default()).await;

    // The best of three: a busy computer can hold up any one of them.
    let ideal = seconds(8 * MIB, CAP);
    let mut unlimited = f64::INFINITY;
    for name in ["free-1.bin", "free-2.bin", "free-3.bin"] {
        let started = Instant::now();
        let free = bed.add(&server, name, 4).await;
        bed.until(&free, DownloadState::Completed, LONG).await;
        unlimited = unlimited.min(started.elapsed().as_secs_f64());
        if unlimited < ideal / 4.0 {
            break;
        }
    }

    bed.limit(CAP).await;
    let started = Instant::now();
    let (first, second) = (
        bed.add(&server, "first.bin", 4).await,
        bed.add(&server, "second.bin", 4).await,
    );
    let found = bed
        .diagnosis(&first, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::UserSpeedLimit, "{found:?}");
    assert_eq!(found.action, Some(SlowAction::ChangeSpeedLimit));
    assert_eq!(found.evidence.limit_bps, Some(CAP));
    assert!(found.evidence.limit_wait_pct.unwrap() >= 50, "{found:?}");
    let stats = bed.client.stats().await.expect("stats");
    assert_eq!(stats.effective_max_bps, Some(CAP));

    bed.until(&first, DownloadState::Completed, LONG).await;
    bed.until(&second, DownloadState::Completed, LONG).await;
    let limited = started.elapsed().as_secs_f64();
    println!(
        "8 MiB at {CAP} B/s: {limited:.2} s, ideal {ideal:.2} s; unlimited 4 MiB {unlimited:.2} s"
    );
    // A chunk is paid for by those after it, so the last one is ahead of schedule. hyper reads at
    // most 408 KiB at once (0.8 s here); the burst of 100 ms comes on top.
    let ahead = seconds(408 * KIB, CAP) + 0.1;
    assert!(limited >= ideal - ahead, "too fast: {limited} s");
    assert!(limited <= ideal * 1.5, "too slow: {limited} s");
    assert!(unlimited < ideal / 4.0, "{unlimited} s without a limit");
}

/// A change of the limit reaches workers that are already waiting for their turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lifted_limit_takes_effect_at_once() {
    let bed = Bed::new().await;
    let server = Server::start(16 * MIB, Faults::default()).await;
    bed.limit(16 * KIB).await;
    let id = bed.add(&server, "file.bin", 4).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(bed.detail(&id).await.summary.downloaded_bytes < 2 * MIB);
    bed.limit(0).await;
    bed.until(&id, DownloadState::Completed, Duration::from_secs(20))
        .await;
}

/// Native stream segments use the same budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_shared_limit_bounds_stream_segments() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    bed.limit(CAP).await;
    let id = bed.add_stream(&server, "video.mp4").await;
    bed.until(&id, DownloadState::Running, LONG).await;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::UserSpeedLimit, "{found:?}");
    let speed = found.evidence.speed_bps.unwrap();
    println!("stream at {CAP} B/s: measured {speed} B/s");
    assert!((CAP * 8 / 10..=CAP * 12 / 10).contains(&speed), "{speed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_schedule() {
    let bed = Bed::new().await;
    let server = Server::start(64 * MIB, Faults::default()).await;
    let schedule = |slot| ScheduleConfig {
        enabled: true,
        slots: vec![slot; 7 * 24],
        adaptive: AdaptiveThrottleConfig::default(),
    };
    let capped = schedule(ScheduleSlot::CapBps { bps: 300_000 });
    bed.client.update_schedule(&capped).await.expect("schedule");
    let id = bed.add(&server, "file.bin", 4).await;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::ScheduleSpeedLimit, "{found:?}");
    assert_eq!(found.action, Some(SlowAction::ChangeSchedule));
    assert_eq!(found.evidence.limit_bps, Some(300_000));

    // An hour marked as paused holds the transfer, and lets it go on afterwards.
    let paused = schedule(ScheduleSlot::Paused);
    bed.client.update_schedule(&paused).await.expect("schedule");
    bed.diagnosis(&id, LONG, |d| d.evidence.limit_bps == Some(0))
        .await;
    // Counted by the server: what the daemon has saved may lag behind on a busy computer.
    let sent = || server.faults.sent.load(Ordering::Relaxed);
    let held = async {
        let mut before = sent();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let now = sent();
            if now == before {
                break;
            }
            before = now;
        }
    };
    let held = tokio::time::timeout(Duration::from_secs(12), held).await;
    assert!(held.is_ok(), "the server still sends in a paused hour");
    let open = schedule(ScheduleSlot::Unlimited);
    bed.client.update_schedule(&open).await.expect("schedule");
    bed.until(&id, DownloadState::Completed, LONG).await;
}

/// The server answers later and later while the transfer runs, as it does behind a full router
/// queue. The adaptive limit lowers the speed and is named as the cause.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_adaptive_limit() {
    let bed = Bed::new().await;
    let server = Server::start(MIB, Faults::default()).await;
    server
        .faults
        .connection_bps
        .store(500_000, Ordering::SeqCst);
    let adaptive = ScheduleConfig {
        adaptive: AdaptiveThrottleConfig {
            enabled: true,
            ..AdaptiveThrottleConfig::default()
        },
        ..ScheduleConfig::default()
    };
    bed.client
        .update_schedule(&adaptive)
        .await
        .expect("schedule");
    let id = bed.add_stream(&server, "video.mp4").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    server.faults.latency_ms.store(300, Ordering::SeqCst);
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause == SlowCause::RttBufferbloat)
        .await;
    assert_eq!(found.action, Some(SlowAction::ChangeSchedule));
    let (now, best) = (found.evidence.latency_ms, found.evidence.best_latency_ms);
    assert!(now.unwrap() > best.unwrap() + 50, "{found:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_server_limit_per_connection() {
    let bed = Bed::new().await;
    let server = Server::start(256 * MIB, Faults::default()).await;
    server
        .faults
        .connection_bps
        .store(400_000, Ordering::SeqCst);
    // The speed at two and three connections is measured once, while the transfer starts. If this
    // computer stalls then, the honest answer is "unknown" or its slow disk, and only a new
    // transfer can tell. A stall also makes one sample of the speed too low or, right after it, too
    // high.
    let expected = 250_000..=450_000;
    let is_found = |d: &DownloadDiagnostics| {
        let each = d.evidence.bps_per_connection;
        d.cause == SlowCause::ServerPerConnCap && each.is_some_and(|bps| expected.contains(&bps))
    };
    let mut attempt = 0;
    let found = loop {
        attempt += 1;
        let id = bed.add(&server, &format!("file-{attempt}.bin"), 4).await;
        let since = Instant::now();
        let found = bed
            .diagnosis(&id, LONG, |d| {
                is_found(d) || since.elapsed() > Duration::from_secs(20)
            })
            .await;
        if is_found(&found) || attempt == 3 {
            break found;
        }
        bed.client.pause(&id).await.expect("pause");
    };
    assert_eq!(found.cause, SlowCause::ServerPerConnCap, "{found:?}");
    assert_eq!(found.action, None);
    assert_eq!(found.evidence.connections, Some(4));
    let each = found.evidence.bps_per_connection.unwrap();
    assert!(expected.contains(&each), "{each}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_server_refuses() {
    let bed = Bed::new().await;
    let faults = Faults {
        refuse_from: Some(4),
        ..Faults::default()
    };
    let server = Server::start(256 * MIB, faults).await;
    server
        .faults
        .connection_bps
        .store(400_000, Ordering::SeqCst);
    let id = bed.add(&server, "file.bin", 4).await;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::ServerThrottling, "{found:?}");
    assert_eq!(found.action, Some(SlowAction::WaitForServer));
    assert_eq!(found.evidence.http_status, Some(429));
    assert!(
        found
            .evidence
            .retry_in_secs
            .is_some_and(|s| (1..=30).contains(&s))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_disk() {
    let slow_disk = CoalescedPositionedStorage::with_test_hooks(
        Arc::new(OsVolumeProber),
        Arc::new(OsFinalizeHooks),
        0,
        Some(Duration::from_millis(200)),
    );
    let bed = Bed::with(Arc::new(slow_disk), FakeCost::new(Err(()))).await;
    let server = Server::start(512 * MIB, Faults::default()).await;
    let id = bed.add(&server, "file.bin", 4).await;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::DiskBackpressure, "{found:?}");
    assert_eq!(found.action, Some(SlowAction::UseFasterDisk));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_retries() {
    let bed = Bed::new().await;
    let faults = Faults {
        cut_every: Some(3),
        ..Faults::default()
    };
    let server = Server::start(MIB, faults).await;
    server
        .faults
        .connection_bps
        .store(400_000, Ordering::SeqCst);
    let id = bed.add_stream(&server, "video.mp4").await;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::Retries, "{found:?}");
    assert!(found.evidence.retries.unwrap() >= 2, "{found:?}");
}

/// A torrent whose only announced source is a closed port on this machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_few_peers() {
    let bed = Bed::new().await;
    let torrent =
        b"d8:announce28:http://127.0.0.1:9/announce/4:infod6:lengthi1048576e4:name5:a.bin\
        12:piece lengthi1048576e6:pieces20:012345678901234567897:privatei1eee";
    let id = bed
        .client
        .enqueue_torrent(&TorrentEnqueueRequest {
            magnet_or_torrent_b64: base64(torrent),
            dest_dir: None,
            selected_files: None,
            seed_ratio: 0.0,
            allow_lan_peers: false,
            allow_private_network: true,
        })
        .await
        .expect("torrent")
        .id;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::LowPeerCount, "{found:?}");
    assert_eq!(found.evidence.peers, Some(0));
}

/// One connection at 8 MB/s, with nothing in its way but the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cause_not_slow() {
    let bed = Bed::new().await;
    let server = Server::start(512 * MIB, Faults::default()).await;
    server
        .faults
        .connection_bps
        .store(8_000_000, Ordering::SeqCst);
    let id = bed.add(&server, "file.bin", 1).await;
    let found = bed
        .diagnosis(&id, LONG, |d| d.cause != SlowCause::Unknown)
        .await;
    assert_eq!(found.cause, SlowCause::NotSlow, "{found:?}");
    assert_eq!(found.action, None);
}

/// Sixteen running downloads: the answer stays quick, says nothing private, is unknown while a
/// transfer is young, and causes no request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixteen_downloads_are_diagnosed_quickly_and_silently() {
    let bed = Bed::new().await;
    bed.set(dm_protocol::v1::SettingsPatch {
        max_concurrent_downloads: Some(16),
        ..Default::default()
    })
    .await;
    bed.limit(CAP).await;
    let server = Server::start(64 * MIB, Faults::default()).await;
    let mut ids = Vec::new();
    for i in 0..16 {
        ids.push(bed.add(&server, &format!("secret-name-{i}.bin"), 1).await);
    }
    for id in &ids {
        bed.until(id, DownloadState::Running, LONG).await;
    }
    let young = bed.client.diagnose(&ids[15]).await.expect("diagnose");
    assert_eq!((young.cause, young.action), (SlowCause::Unknown, None));
    // Every download now has its one connection; none will ask for more.
    tokio::time::sleep(Duration::from_secs(6)).await;

    let requests = server.requests();
    let mut times = Vec::new();
    for round in 0..320 {
        let id = &ids[round % ids.len()];
        let asked = Instant::now();
        let found = bed.client.diagnose(id).await.expect("diagnose");
        times.push(asked.elapsed());
        let text = serde_json::to_string(&found).unwrap();
        assert_eq!(found.cause, SlowCause::UserSpeedLimit, "{text}");
        for private in ["secret-name", "127.0.0.1", "http:", "files", "fixture"] {
            assert!(!text.contains(private), "{text}");
        }
    }
    assert_eq!(
        server.requests(),
        requests,
        "a diagnosis reached the server"
    );
    times.sort();
    let p95 = times[times.len() * 95 / 100];
    println!(
        "diagnostics with 16 active downloads: p50 {:?}, p95 {p95:?}, max {:?}",
        times[times.len() / 2],
        times[times.len() - 1]
    );
    assert!(p95 < Duration::from_millis(50), "{p95:?}");
}

/// The cost of the explanation: 16 downloads of 1 MiB/s each, asked about once per second in
/// every other window. Both kinds of windows must move the same number of bytes per second.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "benchmark: writes 500 MB in 35 s"]
async fn polling_does_not_slow_the_transfers() {
    let bed = Bed::new().await;
    bed.set(dm_protocol::v1::SettingsPatch {
        max_concurrent_downloads: Some(16),
        ..Default::default()
    })
    .await;
    let faults = Faults {
        connection_bps: MIB.into(),
        ..Faults::default()
    };
    let server = Server::start(64 * MIB, faults).await;
    let mut ids = Vec::new();
    for i in 0..16 {
        ids.push(bed.add(&server, &format!("{i}.bin"), 1).await);
    }
    for id in &ids {
        bed.until(id, DownloadState::Running, LONG).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;

    let sent = || {
        server
            .faults
            .sent
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    // Quiet and polled windows alternate. They are long because a timer on Windows is up to 16 ms
    // late, which is more than 1 % of one second.
    let (mut moved, mut lasted) = ([0u64; 2], [Duration::ZERO; 2]);
    let mut asking = Duration::ZERO;
    for window in 0..6 {
        let polled = window % 2;
        let (before, started) = (sent(), Instant::now());
        for second in 1..=5 {
            if polled == 1 {
                let asked = Instant::now();
                for id in &ids {
                    bed.client.diagnose(id).await.expect("diagnose");
                }
                asking += asked.elapsed();
            }
            let due = Duration::from_secs(second);
            tokio::time::sleep(due.saturating_sub(started.elapsed())).await;
        }
        moved[polled] += sent() - before;
        lasted[polled] += started.elapsed();
    }
    #[allow(clippy::cast_precision_loss)]
    let speed = |i: usize| moved[i] as f64 / lasted[i].as_secs_f64() / 1_048_576.0;
    let (quiet, polled) = (speed(0), speed(1));
    let loss = (1.0 - polled / quiet) * 100.0;
    println!(
        "16 downloads: {quiet:.2} MiB/s without and {polled:.2} MiB/s with one question per \
         download and second ({loss:+.2} % loss); 16 questions take {:?}",
        asking / 15
    );
    assert!(loss <= 1.0, "{loss:.2} %");
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let bits = chunk
            .iter()
            .chain(std::iter::repeat(&0))
            .take(3)
            .fold(0u32, |bits, b| bits << 8 | u32::from(*b));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(bits >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}
