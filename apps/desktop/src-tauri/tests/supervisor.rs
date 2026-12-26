//! Daemon adoption vs sidecar-spawn, unreachable-daemon, quit semantics, and command validation
//! against a real `dm-ipc` mock daemon.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dm_ipc::FileRemoval;
use dm_platform::AppDirs;
use downdeck_desktop_lib::commands::{
    AddUrlArgs, CommandError, DeleteArgs, IdArgs, ListDownloadsArgs, RefreshArgs, RelinkArgs,
    ResumeArgs, SettingsPatchDto, add_url_impl, delete_impl, health_impl, list_downloads_impl,
    pause_all_impl, pause_impl, resume_all_impl, resume_impl,
};
use downdeck_desktop_lib::daemon::{
    ConnectionState, DaemonSpawner, QuitOutcome, SpawnError, Supervisor,
};

use common::{MockDaemon, SAMPLE_ID, start_mock, start_mock_for};

type Emitted = Arc<Mutex<Vec<ConnectionState>>>;

fn supervisor(
    dirs: AppDirs,
    spawner: Arc<dyn DaemonSpawner>,
    timeout: Duration,
) -> (Arc<Supervisor>, Emitted) {
    let emitted: Emitted = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&emitted);
    let sup = Arc::new(Supervisor::new(
        dirs,
        spawner,
        timeout,
        Box::new(move |s: &ConnectionState| sink.lock().unwrap().push(s.clone())),
    ));
    (sup, emitted)
}

/// Counts calls and never starts anything.
struct CountingSpawner {
    calls: AtomicU32,
    result: Result<(), SpawnError>,
}
impl DaemonSpawner for CountingSpawner {
    fn spawn(&self, _dirs: &AppDirs) -> Result<(), SpawnError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result
    }
}

/// "Spawning" starts an in-process mock daemon for the same dirs (like a real sidecar would).
struct StartsMockSpawner {
    calls: AtomicU32,
    started: Mutex<Option<tokio_util::sync::CancellationToken>>,
    portable_seen: Mutex<Option<bool>>,
}
impl DaemonSpawner for StartsMockSpawner {
    fn spawn(&self, dirs: &AppDirs) -> Result<(), SpawnError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.portable_seen.lock().unwrap() = Some(dirs.is_portable());
        let (_token, cancel) = start_mock_for(dirs, MockDaemon::new(dirs.is_portable(), 0));
        *self.started.lock().unwrap() = Some(cancel);
        Ok(())
    }
}

#[tokio::test]
async fn existing_daemon_is_adopted_and_never_duplicated() {
    let mock = start_mock(true, 0).await;
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Ok(()),
    });
    let (sup, emitted) = supervisor(mock.dirs.clone(), spawner.clone(), Duration::from_secs(2));

    let state = sup.connect().await;
    assert_eq!(
        state,
        ConnectionState::Connected {
            daemon_version: env!("CARGO_PKG_VERSION").into(),
            portable: true
        }
    );
    assert_eq!(
        spawner.calls.load(Ordering::SeqCst),
        0,
        "must adopt, not spawn"
    );
    assert!(sup.client().is_some());

    // Emitted: Starting then Connected.
    let seen = emitted.lock().unwrap().clone();
    assert_eq!(seen.first(), Some(&ConnectionState::Starting));
    assert!(matches!(
        seen.last(),
        Some(ConnectionState::Connected { .. })
    ));
    mock.stop();
}

#[tokio::test]
async fn absent_daemon_triggers_exactly_one_sidecar_spawn_then_connects() {
    let (_dir, dirs) = common::fresh_dirs();
    let spawner = Arc::new(StartsMockSpawner {
        calls: AtomicU32::new(0),
        started: Mutex::new(None),
        portable_seen: Mutex::new(None),
    });
    let (sup, _) = supervisor(dirs, spawner.clone(), Duration::from_secs(5));

    let state = sup.connect().await;
    assert!(
        matches!(state, ConnectionState::Connected { portable: true, .. }),
        "{state:?}"
    );
    assert_eq!(spawner.calls.load(Ordering::SeqCst), 1);
    assert_eq!(*spawner.portable_seen.lock().unwrap(), Some(true));

    // A second connect() adopts the now-running daemon; still exactly one spawn.
    let again = sup.connect().await;
    assert!(matches!(again, ConnectionState::Connected { .. }));
    assert_eq!(spawner.calls.load(Ordering::SeqCst), 1);
    if let Some(cancel) = spawner.started.lock().unwrap().as_ref() {
        cancel.cancel();
    }
}

#[tokio::test]
async fn a_daemon_from_before_an_update_is_replaced_when_nothing_is_lost() {
    let old = start_mock(true, 1).await;
    let spawner = Arc::new(StartsMockSpawner {
        calls: AtomicU32::new(0),
        started: Mutex::new(None),
        portable_seen: Mutex::new(None),
    });
    let (sup, _) = supervisor(old.dirs.clone(), spawner.clone(), Duration::from_secs(5));
    let version = |state: ConnectionState| match state {
        ConnectionState::Connected { daemon_version, .. } => daemon_version,
        other => panic!("not connected: {other:?}"),
    };

    // A newer one, and one that is busy: with a word about it, and without one as in 0.1.0.
    for (has, can_restart) in [
        ("99.0.0", Some(true)),
        ("0.0.9", Some(false)),
        ("0.0.9", None),
    ] {
        *old.daemon.version.lock().unwrap() = has.to_owned();
        *old.daemon.can_restart.lock().unwrap() = can_restart;
        assert_eq!(version(sup.connect().await), has);
        sup.replace_outdated().await;
        assert_eq!(version(sup.state()), has);
    }
    assert_eq!(old.daemon.shutdown_calls.load(Ordering::SeqCst), 0);

    // The download has ended.
    *old.daemon.ends.lock().unwrap() = Some(old.shutdown.clone());
    old.daemon.active_downloads.store(0, Ordering::SeqCst);
    sup.replace_outdated().await;
    assert_eq!(version(sup.state()), env!("CARGO_PKG_VERSION"));
    assert_eq!(old.daemon.shutdown_calls.load(Ordering::SeqCst), 1);
    assert_eq!(spawner.calls.load(Ordering::SeqCst), 1);
    if let Some(cancel) = spawner.started.lock().unwrap().as_ref() {
        cancel.cancel();
    }
}

#[tokio::test]
async fn unreachable_daemon_becomes_disconnected_with_a_safe_reason() {
    let (dir, dirs) = common::fresh_dirs();
    // Spawn "succeeds" but nothing ever listens.
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Ok(()),
    });
    let (sup, _) = supervisor(dirs.clone(), spawner.clone(), Duration::from_millis(600));
    let state = sup.connect().await;
    let ConnectionState::Disconnected { reason } = &state else {
        panic!("expected Disconnected, got {state:?}");
    };
    assert_eq!(spawner.calls.load(Ordering::SeqCst), 1);
    assert!(sup.client().is_none());
    let dir_text = dir.path().to_string_lossy().to_string();
    for needle in [
        dir_text.as_str(),
        "pipe",
        "daemon.sock",
        "daemon.token",
        "\\\\",
    ] {
        assert!(!reason.contains(needle), "reason leaks {needle}: {reason}");
    }

    // Missing sidecar binary is also a clean Disconnected.
    let missing = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Err(SpawnError::BinaryNotFound),
    });
    let (sup2, _) = supervisor(dirs, missing, Duration::from_millis(300));
    assert!(matches!(
        sup2.connect().await,
        ConnectionState::Disconnected { .. }
    ));
}

#[tokio::test]
async fn commands_fail_with_daemon_unavailable_when_not_connected() {
    let (_dir, dirs) = common::fresh_dirs();
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Err(SpawnError::BinaryNotFound),
    });
    let (sup, _) = supervisor(dirs, spawner, Duration::from_millis(200));
    let err = health_impl(&sup).await.unwrap_err();
    assert!(matches!(err, CommandError::DaemonUnavailable { .. }));
}

#[tokio::test]
async fn quit_keeps_daemon_with_active_downloads_unless_explicitly_stopped() {
    let mock = start_mock(false, 4).await;
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Ok(()),
    });
    let (sup, _) = supervisor(mock.dirs.clone(), spawner, Duration::from_secs(2));
    sup.connect().await;

    // Default quit: daemon kept (active downloads reported), shutdown never called.
    assert_eq!(
        sup.prepare_quit(false).await,
        QuitOutcome::DaemonKept {
            active_downloads: 4
        }
    );
    assert_eq!(mock.daemon.shutdown_calls.load(Ordering::SeqCst), 0);

    // Even with zero active downloads, an implicit quit never stops the daemon.
    mock.daemon.active_downloads.store(0, Ordering::SeqCst);
    assert_eq!(
        sup.prepare_quit(false).await,
        QuitOutcome::DaemonKept {
            active_downloads: 0
        }
    );
    assert_eq!(mock.daemon.shutdown_calls.load(Ordering::SeqCst), 0);

    // Explicit "quit and stop daemon" -> POST /v1/daemon/shutdown.
    assert_eq!(sup.prepare_quit(true).await, QuitOutcome::DaemonStopped);
    assert_eq!(mock.daemon.shutdown_calls.load(Ordering::SeqCst), 1);
    mock.stop();
}

#[tokio::test]
async fn quit_without_connection_reports_no_daemon() {
    let (_dir, dirs) = common::fresh_dirs();
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Err(SpawnError::BinaryNotFound),
    });
    let (sup, _) = supervisor(dirs, spawner, Duration::from_millis(100));
    assert_eq!(sup.prepare_quit(true).await, QuitOutcome::NoDaemon);
}

#[tokio::test]
async fn lost_daemon_flips_state_to_disconnected_on_next_command() {
    let mock = start_mock(false, 0).await;
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Ok(()),
    });
    let (sup, emitted) = supervisor(mock.dirs.clone(), spawner, Duration::from_secs(2));
    sup.connect().await;
    assert!(health_impl(&sup).await.is_ok());

    mock.stop();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let err = health_impl(&sup).await.unwrap_err();
    assert!(
        matches!(err, CommandError::DaemonUnavailable { .. }),
        "{err:?}"
    );
    assert!(matches!(sup.state(), ConnectionState::Disconnected { .. }));
    assert!(matches!(
        emitted.lock().unwrap().last(),
        Some(ConnectionState::Disconnected { .. })
    ));
}

#[tokio::test]
async fn validated_commands_reach_the_daemon_and_invalid_ones_do_not() {
    let mock = start_mock(false, 0).await;
    let spawner = Arc::new(CountingSpawner {
        calls: AtomicU32::new(0),
        result: Ok(()),
    });
    let (sup, _) = supervisor(mock.dirs.clone(), spawner, Duration::from_secs(2));
    sup.connect().await;

    // Happy paths.
    let added = add_url_impl(
        &sup,
        AddUrlArgs {
            url: "https://example.com/file.iso".into(),
            dest_dir: Some("D:/Downloads".into()),
            start_paused: None,
            filename: None,
            headers: Vec::new(),
            expected_checksum: None,
            allowed_hosts: None,
            allow_private_network: None,
            allow_plaintext_ftp: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(added.id, SAMPLE_ID);
    assert_eq!(mock.daemon.enqueue_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        mock.daemon.last_enqueued_url.lock().unwrap().as_deref(),
        Some("https://example.com/file.iso")
    );
    let list = list_downloads_impl(&sup, ListDownloadsArgs::default())
        .await
        .unwrap();
    assert_eq!(list.items.len(), 1);
    assert_eq!(list.items[0].filename, "big.iso");
    pause_impl(
        &sup,
        IdArgs {
            id: SAMPLE_ID.into(),
        },
    )
    .await
    .unwrap();
    resume_impl(
        &sup,
        ResumeArgs {
            id: SAMPLE_ID.into(),
            restart_from_zero: Some(false),
            queue: None,
            place: None,
            max_bps: None,
            seed_ratio: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(pause_all_impl(&sup).await.unwrap().affected, 3);
    assert_eq!(resume_all_impl(&sup).await.unwrap().affected, 2);

    // A plain delete keeps the file; the others delete it for good or move it to the bin.
    delete_impl(
        &sup,
        DeleteArgs {
            id: SAMPLE_ID.into(),
            delete_file: None,
            trash: None,
        },
    )
    .await
    .unwrap();
    delete_impl(
        &sup,
        DeleteArgs {
            id: SAMPLE_ID.into(),
            delete_file: Some(true),
            trash: None,
        },
    )
    .await
    .unwrap();
    delete_impl(
        &sup,
        DeleteArgs {
            id: SAMPLE_ID.into(),
            delete_file: None,
            trash: Some(true),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        *mock.daemon.delete_calls.lock().unwrap(),
        [FileRemoval::Keep, FileRemoval::Delete, FileRemoval::Trash]
            .map(|removal| (SAMPLE_ID.to_owned(), removal))
    );

    // Rejected inputs never reach the daemon.
    let before = mock.daemon.enqueue_calls.load(Ordering::SeqCst);
    for bad in [
        "file:///etc/passwd".to_owned(),
        "javascript:alert(1)".to_owned(),
        "ws://example.com/x".to_owned(),
        format!("https://example.com/{}", "a".repeat(9000)),
        String::new(),
    ] {
        let err = add_url_impl(
            &sup,
            AddUrlArgs {
                url: bad,
                dest_dir: None,
                start_paused: None,
                filename: None,
                headers: Vec::new(),
                expected_checksum: None,
                allowed_hosts: None,
                allow_private_network: None,
                allow_plaintext_ftp: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, CommandError::Validation { .. }), "{err:?}");
    }
    assert_eq!(mock.daemon.enqueue_calls.load(Ordering::SeqCst), before);
    for bad_id in [
        "",
        "mock-id",
        "../../x",
        "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b/../x",
    ] {
        let err = pause_impl(&sup, IdArgs { id: bad_id.into() })
            .await
            .unwrap_err();
        assert!(matches!(err, CommandError::Validation { .. }), "{bad_id}");
    }
    let err = list_downloads_impl(
        &sup,
        ListDownloadsArgs {
            limit: Some(100_000),
            ..ListDownloadsArgs::default()
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, CommandError::Validation { .. }));
    mock.stop();
}

#[test]
fn unknown_fields_are_rejected_by_every_argument_struct() {
    use serde_json::json;
    assert!(serde_json::from_value::<AddUrlArgs>(json!({"url":"https://a.test/x"})).is_ok());
    assert!(
        serde_json::from_value::<AddUrlArgs>(
            json!({"url":"https://a.test/x","headers":{"Authorization":"x"}})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<AddUrlArgs>(
            json!({"url":"https://a.test/x","destDir":"d","extra":1})
        )
        .is_err()
    );
    assert!(serde_json::from_value::<IdArgs>(json!({"id":SAMPLE_ID})).is_ok());
    assert!(serde_json::from_value::<IdArgs>(json!({"id":SAMPLE_ID,"force":true})).is_err());
    assert!(
        serde_json::from_value::<ResumeArgs>(json!({"id":SAMPLE_ID,"restartFromZero":true}))
            .is_ok()
    );
    assert!(serde_json::from_value::<ResumeArgs>(json!({"id":SAMPLE_ID,"restart":true})).is_err());
    assert!(
        serde_json::from_value::<ListDownloadsArgs>(
            json!({"limit":10,"states":["Running","Queued"],"minBytes":1,"createdAfterMs":2})
        )
        .is_ok()
    );
    assert!(serde_json::from_value::<ListDownloadsArgs>(json!({})).is_ok());
    assert!(serde_json::from_value::<ListDownloadsArgs>(json!({"limit":10,"sql":"x"})).is_err());
    // Wrong enum value / type confusion.
    assert!(serde_json::from_value::<ListDownloadsArgs>(json!({"states":["Bogus"]})).is_err());
    assert!(serde_json::from_value::<AddUrlArgs>(json!({"url":123})).is_err());
    assert!(
        serde_json::from_value::<DeleteArgs>(json!({"id":SAMPLE_ID,"deleteFile":true})).is_ok()
    );
    assert!(serde_json::from_value::<DeleteArgs>(json!({"id":SAMPLE_ID,"path":"x"})).is_err());
    assert!(
        serde_json::from_value::<RefreshArgs>(
            json!({"id":SAMPLE_ID,"newUrl":"https://a.test/x","headers":{"Cookie":"a=b"}})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<RelinkArgs>(json!({"id":SAMPLE_ID,"newPath":"D:/x","extra":1}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<SettingsPatchDto>(json!({"globalMaxBps":1000,"sql":"x"})).is_err()
    );
}
