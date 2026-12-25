//! Task 3.8: automatic pause and resume. The connection cost comes from the test.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dm_platform::metered::ConnectionCost::{Metered, Unmetered};
use dm_protocol::v1::{
    DownloadState, ListFilter, MeteredStatus, NetworkSettingsDto, PauseReason, ResumeRequest,
    SettingsPatch, SlowAction, SlowCause,
};
use dm_storage::CoalescedPositionedStorage;

use crate::support::{Bed, FakeCost, Faults, MIB, Server};

const SOON: Duration = Duration::from_secs(20);
/// Many polls of the watcher.
const SETTLE: Duration = Duration::from_millis(700);

async fn bed(cost: Arc<FakeCost>) -> (Bed, Server) {
    let bed = Bed::with(Arc::new(CoalescedPositionedStorage::new()), cost).await;
    let server = Server::start(64 * MIB, Faults::default()).await;
    server
        .faults
        .connection_bps
        .store(200_000, Ordering::SeqCst);
    (bed, server)
}

async fn enable(bed: &Bed, on: bool) {
    bed.set(SettingsPatch {
        pause_on_metered: Some(on),
        ..SettingsPatch::default()
    })
    .await;
}

async fn resume(bed: &Bed, id: &str) {
    let request = ResumeRequest::default();
    bed.client.resume(id, request).await.expect("resume");
}

async fn reason(bed: &Bed, id: &str) -> Option<PauseReason> {
    bed.detail(id).await.summary.pause_reason
}

async fn status(bed: &Bed) -> MeteredStatus {
    bed.client.stats().await.expect("stats").metered_status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_and_queued_downloads_pause_and_only_they_resume() {
    let (bed, server) = bed(FakeCost::new(Ok(Unmetered))).await;
    enable(&bed, true).await;
    bed.set(SettingsPatch {
        max_concurrent_downloads: Some(1),
        ..SettingsPatch::default()
    })
    .await;
    let by_user = bed.add(&server, "by-user.bin", 1).await;
    bed.until(&by_user, DownloadState::Running, SOON).await;
    bed.client.pause(&by_user).await.expect("pause");
    let running = bed.add(&server, "running.bin", 1).await;
    bed.until(&running, DownloadState::Running, SOON).await;
    let queued = bed.add(&server, "queued.bin", 1).await;
    assert_eq!(bed.state(&queued).await, DownloadState::Queued);

    bed.cost.set(Ok(Metered));
    for id in [&running, &queued] {
        bed.until(id, DownloadState::Paused, SOON).await;
        assert_eq!(reason(&bed, id).await, Some(PauseReason::Metered));
    }
    assert_eq!(reason(&bed, &by_user).await, None);
    assert_eq!(status(&bed).await, MeteredStatus::Metered);
    let why = bed.client.diagnose(&running).await.expect("diagnose");
    assert_eq!(why.cause, SlowCause::MeteredPaused);
    assert_eq!(why.action, Some(SlowAction::ResumeAnyway));
    // The list tells the two pauses apart as well.
    let listed = bed
        .client
        .list_downloads(&ListFilter::default(), Some(10), None)
        .await
        .expect("list")
        .items;
    let automatic = listed.iter().filter(|d| d.pause_reason.is_some()).count();
    assert_eq!((listed.len(), automatic), (3, 2));

    bed.cost.set(Ok(Unmetered));
    bed.until(&running, DownloadState::Running, SOON).await;
    bed.until(&queued, DownloadState::Queued, SOON).await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(bed.state(&by_user).await, DownloadState::Paused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_by_the_user_survives_the_change_and_a_restart() {
    let (mut bed, server) = bed(FakeCost::new(Ok(Metered))).await;
    enable(&bed, true).await;
    let (automatic, manual) = (
        bed.add(&server, "automatic.bin", 1).await,
        bed.add(&server, "manual.bin", 1).await,
    );
    for id in [&automatic, &manual] {
        bed.until(id, DownloadState::Paused, SOON).await;
        assert_eq!(reason(&bed, id).await, Some(PauseReason::Metered));
    }
    // The user pauses what is paused already: from now on it is their decision.
    bed.client.pause(&manual).await.expect("pause");
    assert_eq!(reason(&bed, &manual).await, None);

    bed.restart().await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(reason(&bed, &automatic).await, Some(PauseReason::Metered));
    assert_eq!(reason(&bed, &manual).await, None);
    bed.cost.set(Ok(Unmetered));
    bed.until(&automatic, DownloadState::Running, SOON).await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(bed.state(&manual).await, DownloadState::Paused);
}

/// The connection changed while the daemon was off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_on_another_connection_resumes() {
    let (mut bed, server) = bed(FakeCost::new(Ok(Metered))).await;
    enable(&bed, true).await;
    let id = bed.add(&server, "file.bin", 1).await;
    bed.until(&id, DownloadState::Paused, SOON).await;
    if let Some(runtime) = bed.runtime.take() {
        runtime.shutdown.cancel();
        runtime.wait_and_shutdown().await.expect("shutdown");
    }
    bed.cost.set(Ok(Unmetered));
    bed.restart().await;
    bed.until(&id, DownloadState::Running, SOON).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_anyway_lasts_until_the_connection_changes() {
    let (bed, server) = bed(FakeCost::new(Ok(Metered))).await;
    enable(&bed, true).await;
    let id = bed.add(&server, "file.bin", 1).await;
    bed.until(&id, DownloadState::Paused, SOON).await;
    resume(&bed, &id).await;
    bed.until(&id, DownloadState::Running, SOON).await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(bed.state(&id).await, DownloadState::Running);

    // One question without an answer is not another connection.
    bed.cost.set(Err(()));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(status(&bed).await, MeteredStatus::Unknown);
    bed.cost.set(Ok(Metered));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(status(&bed).await, MeteredStatus::Metered);
    assert_eq!(bed.state(&id).await, DownloadState::Running);

    bed.cost.set(Ok(Unmetered));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(bed.state(&id).await, DownloadState::Running);
    bed.cost.set(Ok(Metered));
    bed.until(&id, DownloadState::Paused, SOON).await;
    assert_eq!(reason(&bed, &id).await, Some(PauseReason::Metered));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_active_kill_switch_wins_over_the_automatic_resume() {
    let (bed, server) = bed(FakeCost::new(Ok(Metered))).await;
    enable(&bed, true).await;
    let id = bed.add(&server, "file.bin", 1).await;
    bed.until(&id, DownloadState::Paused, SOON).await;
    let free = bed.client.get_network_settings().await.expect("network");
    let tripped = NetworkSettingsDto {
        bind_interface: Some("no-such-vpn0".to_owned()),
        vpn_kill_switch: true,
        ..free.clone()
    };
    bed.client
        .update_network_settings(&tripped)
        .await
        .expect("kill switch");
    bed.cost.set(Ok(Unmetered));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(bed.state(&id).await, DownloadState::Paused);
    // Still waiting, so it continues once the VPN is back.
    assert_eq!(reason(&bed, &id).await, Some(PauseReason::Metered));
    bed.client
        .update_network_settings(&free)
        .await
        .expect("no kill switch");
    bed.until(&id, DownloadState::Running, SOON).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_connection_counts_as_not_metered() {
    let (bed, server) = bed(FakeCost::new(Err(()))).await;
    enable(&bed, true).await;
    let id = bed.add(&server, "file.bin", 1).await;
    bed.until(&id, DownloadState::Running, SOON).await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(bed.state(&id).await, DownloadState::Running);
    assert_eq!(status(&bed).await, MeteredStatus::Unknown);
    bed.cost.set(Ok(Metered));
    bed.until(&id, DownloadState::Paused, SOON).await;
    bed.cost.set(Err(()));
    bed.until(&id, DownloadState::Running, SOON).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_by_default_and_switching_it_off_resumes() {
    let (bed, server) = bed(FakeCost::new(Ok(Metered))).await;
    assert!(
        !bed.client
            .get_settings()
            .await
            .expect("settings")
            .pause_on_metered
    );
    let id = bed.add(&server, "file.bin", 1).await;
    bed.until(&id, DownloadState::Running, SOON).await;
    tokio::time::sleep(SETTLE).await;
    // It keeps running, and the status is known, so that the user can be told.
    assert_eq!(bed.state(&id).await, DownloadState::Running);
    assert_eq!(status(&bed).await, MeteredStatus::Metered);
    enable(&bed, true).await;
    bed.until(&id, DownloadState::Paused, SOON).await;
    enable(&bed, false).await;
    bed.until(&id, DownloadState::Running, SOON).await;
}
