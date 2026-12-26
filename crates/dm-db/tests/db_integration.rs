use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use dm_core::scheduler::BLOCK_SIZE;
use dm_core::traits::{MetadataStore, SegmentCheckpoint, VerifiedBlockCv};
use dm_db::{
    DbConfig, MIN_SAFE_SQLITE_VERSION_NUMBER, NewDownloadRecord, PartialAuditResult, PartialPlace,
    RecoveryHooks, SqliteStore, sqlite_version_number, sqlite_version_string,
};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{DownloadState, FilePresence, ListFilter, PriorityMode};
use proptest::prelude::*;
use tempfile::TempDir;

fn sample_record(id: Option<&str>, url: &str, filename: &str, dest_dir: &str) -> NewDownloadRecord {
    NewDownloadRecord {
        id: id.map(ToOwned::to_owned),
        state: DownloadState::Queued,
        scheme: "https".to_owned(),
        original_url: url.to_owned(),
        referrer_url: Some("https://example.com/ref".to_owned()),
        source_title: Some(format!("Title for {filename}")),
        filename: filename.to_owned(),
        dest_dir: dest_dir.to_owned(),
        final_path: Some(format!("{dest_dir}/{filename}")),
        temp_path: Some(format!("{dest_dir}/{filename}.ddpart")),
        total_bytes: Some(2 * BLOCK_SIZE),
        priority_mode: PriorityMode::NormalSegmented,
        expected_checksum: None,
        category: "General".to_owned(),
        tags: vec!["phase1".to_owned()],
        notes: "integration test".to_owned(),
    }
}

struct FsRecoveryHooks;

impl RecoveryHooks for FsRecoveryHooks {
    fn file_len(&self, path: &Path) -> Option<u64> {
        fs::metadata(path).ok().map(|m| m.len())
    }

    fn verify_block_cv(&self, path: &Path, block_index: u64, expected_cv: [u8; 32]) -> bool {
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let start = usize::try_from(block_index.saturating_mul(BLOCK_SIZE)).unwrap_or(usize::MAX);
        if start >= bytes.len() {
            return false;
        }
        let end = (start + usize::try_from(BLOCK_SIZE).unwrap_or(0)).min(bytes.len());
        let cv = if bytes.len() <= usize::try_from(BLOCK_SIZE).unwrap_or(0) {
            *blake3::hash(&bytes).as_bytes()
        } else {
            use blake3::hazmat::HasherExt as _;
            let mut h = blake3::Hasher::new();
            h.set_input_offset(block_index.saturating_mul(BLOCK_SIZE));
            h.update(&bytes[start..end]);
            h.finalize_non_root()
        };
        cv == expected_cv
    }

    fn verify_finalized_file(
        &self,
        final_path: &Path,
        total_bytes: Option<u64>,
        expected_blake3: &str,
        _stored_cvs: &[(u64, [u8; 32])],
    ) -> bool {
        let Ok(bytes) = fs::read(final_path) else {
            return false;
        };
        if let Some(expected_len) = total_bytes
            && bytes.len() as u64 != expected_len
        {
            return false;
        }
        blake3::hash(&bytes)
            .to_hex()
            .as_str()
            .eq_ignore_ascii_case(expected_blake3)
    }

    fn apply_motw_and_rename(
        &self,
        temp_path: &Path,
        final_path: &Path,
        _host_url: &str,
        _referrer_url: Option<&str>,
    ) -> Result<(), String> {
        fs::rename(temp_path, final_path).map_err(|e| e.to_string())
    }
}

#[tokio::test]
async fn sqlite_version_is_patched_and_fts_integrity_and_secret_hygiene_hold() {
    let ver_num = sqlite_version_number();
    let ver_str = sqlite_version_string();
    println!("Bundled SQLite version: {ver_str} ({ver_num})");
    assert!(
        ver_num >= MIN_SAFE_SQLITE_VERSION_NUMBER,
        "bundled SQLite {ver_str} ({ver_num}) < 3.54.0"
    );

    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("downdeck.db");
    let (store, report) = SqliteStore::open(DbConfig::new(db_path.clone())).expect("open store");
    assert!(report.quarantined_db_path.is_none());

    let id = store
        .insert_download(sample_record(
            None,
            "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop.iso",
            "ubuntu-24.04.1-desktop.iso",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert");

    // Verify zero auth/cookie columns exist in `downloads` table schema.
    let conn = rusqlite::Connection::open(&db_path).expect("inspect schema");
    let mut stmt = conn
        .prepare("PRAGMA table_info(downloads)")
        .expect("table_info");
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("query cols")
        .collect::<Result<_, _>>()
        .expect("collect cols");
    for forbidden in [
        "authorization",
        "cookie",
        "proxy_authorization",
        "headers",
        "token",
    ] {
        assert!(
            !cols.iter().any(|c| c.eq_ignore_ascii_case(forbidden)),
            "forbidden secret column `{forbidden}` found in downloads table"
        );
    }
    drop(stmt);
    drop(conn);

    // Trigger INSERT, UPDATE (relink), DELETE and assert FTS5 integrity-check.
    store
        .relink_file(&id, &dir.path().join("moved.iso").to_string_lossy())
        .await
        .expect("relink");
    store
        .fts_integrity_check()
        .await
        .expect("fts ok after update");
    assert!(store.delete_download(&id).await.expect("delete"));
    store
        .fts_integrity_check()
        .await
        .expect("fts ok after delete");
    store.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn corrupt_db_is_quarantined_and_fresh_db_opens_cleanly() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("downdeck.db");
    fs::write(
        &db_path,
        b"this is definitely not a valid sqlite database file",
    )
    .expect("corrupt");

    let (store, report) = SqliteStore::open(DbConfig::new(db_path.clone())).expect("open recovers");
    let quarantined = report
        .quarantined_db_path
        .expect("corrupt DB must be quarantined");
    assert!(quarantined.exists(), "quarantined copy must remain on disk");
    assert!(
        quarantined.to_string_lossy().contains(".corrupt."),
        "unexpected quarantine name: {}",
        quarantined.display()
    );

    let id = store
        .insert_download(sample_record(
            None,
            "https://example.com/fresh.bin",
            "fresh.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("fresh insert works");
    assert_ne!(id, "");
    store.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn permanent_history_relink_dedup_and_portable_isolation_work() {
    let dir = TempDir::new().expect("tempdir");
    let app_dirs = resolve_app_dirs(Some(dir.path()), None).expect("portable dirs");
    assert!(
        app_dirs
            .db_path()
            .starts_with(dir.path().join("data").join("db"))
    );

    let (store, _) = SqliteStore::open(DbConfig::new(app_dirs.db_path())).expect("open portable");
    let orig_path = dir.path().join("archive.tar.zst");
    let moved_path = dir.path().join("moved-archive.tar.zst");
    fs::write(&orig_path, b"payload").expect("write orig");

    let b3 = blake3::hash(b"payload").to_hex().to_string();
    let id = store
        .insert_download(sample_record(
            None,
            "https://example.com/archive.tar.zst",
            "archive.tar.zst",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert");
    store
        .mark_completed(&id, &orig_path.to_string_lossy(), 7, &b3)
        .await
        .expect("complete");

    // Dedup matches both URL and BLAKE3.
    let dedup_url = store
        .find_dedup_match(Some("https://example.com/archive.tar.zst"), None)
        .await
        .expect("dedup url");
    assert_eq!(dedup_url.expect("url match").match_kind, "url");

    let dedup_b3 = store
        .find_dedup_match(None, Some(&b3))
        .await
        .expect("dedup b3");
    assert_eq!(dedup_b3.expect("b3 match").match_kind, "blake3");

    // Move externally -> marked Missing (record NOT purged).
    fs::rename(&orig_path, &moved_path).expect("move externally");
    let presence = store
        .refresh_file_presence(&id)
        .await
        .expect("refresh presence");
    assert_eq!(presence, FilePresence::Missing);

    // Relink -> marked Relocated and searchable by new filename in FTS5.
    store
        .relink_file(&id, &moved_path.to_string_lossy())
        .await
        .expect("relink");
    let found = store
        .search_history("moved-archive", Some(FilePresence::Relocated), 10, 0)
        .await
        .expect("search relocated");
    assert_eq!(found.items.len(), 1);
    assert_eq!(found.items[0].file_presence, FilePresence::Relocated);

    store.shutdown().await.expect("shutdown");
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn w1_to_w6_crash_consistency_recovery_scenarios() {
    let dir = TempDir::new().expect("tempdir");
    let hooks = Arc::new(FsRecoveryHooks);
    let (store, _) = SqliteStore::open(DbConfig::new(dir.path().join("crash.db"))).expect("open");

    let block0_bytes = vec![0x11u8; usize::try_from(BLOCK_SIZE).expect("usize")];
    let block1_bytes = vec![0x22u8; usize::try_from(BLOCK_SIZE).expect("usize")];
    let mut full_2mib = Vec::with_capacity(block0_bytes.len() + block1_bytes.len());
    full_2mib.extend_from_slice(&block0_bytes);
    full_2mib.extend_from_slice(&block1_bytes);
    let full_b3 = blake3::hash(&full_2mib).to_hex().to_string();

    let cv0 = {
        use blake3::hazmat::HasherExt as _;
        let mut h = blake3::Hasher::new();
        h.set_input_offset(0);
        h.update(&block0_bytes);
        h.finalize_non_root()
    };
    let cv1 = {
        use blake3::hazmat::HasherExt as _;
        let mut h = blake3::Hasher::new();
        h.set_input_offset(BLOCK_SIZE);
        h.update(&block1_bytes);
        h.finalize_non_root()
    };

    // W1/W2/W3: Corrupted Block 1 on disk -> rolls back to 1 MiB & pauses cleanly.
    let w3_id = store
        .insert_download(sample_record(
            Some("w3-rollback"),
            "https://example.com/w3.bin",
            "w3.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert w3");
    let mut corrupted_2mib = full_2mib.clone();
    corrupted_2mib[usize::try_from(BLOCK_SIZE).expect("usize") + 10] ^= 0xFF;
    fs::write(dir.path().join("w3.bin.ddpart"), &corrupted_2mib).expect("write w3 corrupt");
    store
        .commit_checkpoint(
            &w3_id,
            2 * BLOCK_SIZE,
            &[SegmentCheckpoint {
                segment_id: 0,
                start_offset: 0,
                end_offset: 2 * BLOCK_SIZE,
                verified_cursor: 2 * BLOCK_SIZE,
                done: false,
            }],
            &[
                VerifiedBlockCv {
                    block_index: 0,
                    chaining_value: cv0,
                },
                VerifiedBlockCv {
                    block_index: 1,
                    chaining_value: cv1,
                },
            ],
        )
        .await
        .expect("checkpoint w3");

    // W4: Pre-rename Finalizing (.ddpart present, final_path absent).
    let w4_id = store
        .insert_download(sample_record(
            Some("w4-finalize"),
            "https://example.com/w4.bin",
            "w4.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert w4");
    fs::write(dir.path().join("w4.bin.ddpart"), &full_2mib).expect("write w4");
    store
        .mark_finalizing_full(
            &w4_id,
            &full_b3,
            None,
            Some(&dir.path().join("w4.bin").to_string_lossy()),
        )
        .await
        .expect("mark finalizing w4");

    // W5: Post-rename Finalizing (.ddpart absent, final_path present, mandatory computed_blake3 set).
    let w5_id = store
        .insert_download(sample_record(
            Some("w5-commit"),
            "https://example.com/w5.bin",
            "w5.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert w5");
    fs::write(dir.path().join("w5.bin"), &full_2mib).expect("write w5 final");
    store
        .mark_finalizing_full(
            &w5_id,
            &full_b3,
            None,
            Some(&dir.path().join("w5.bin").to_string_lossy()),
        )
        .await
        .expect("mark finalizing w5");

    let report = store
        .reconcile_startup(hooks.clone())
        .await
        .expect("reconcile");
    assert!(report.paused_recovered.contains(&w3_id));
    assert_eq!(report.rolled_back_blocks, 1);
    assert!(report.finalized_from_temp.contains(&w4_id));
    assert!(report.reconciled_completed.contains(&w5_id));

    let w3_detail = store.get_download(&w3_id).await.expect("w3 detail");
    assert_eq!(w3_detail.summary.state, DownloadState::Paused);
    assert_eq!(w3_detail.summary.downloaded_bytes, BLOCK_SIZE);

    let w4_detail = store.get_download(&w4_id).await.expect("w4 detail");
    assert_eq!(w4_detail.summary.state, DownloadState::Completed);
    assert!(dir.path().join("w4.bin").exists());

    let w5_detail = store.get_download(&w5_id).await.expect("w5 detail");
    assert_eq!(w5_detail.summary.state, DownloadState::Completed);

    // W6: External truncation/bit-flip on paused `.ddpart`.
    let w6_id = store
        .insert_download(sample_record(
            Some("w6-corrupt"),
            "https://example.com/w6.bin",
            "w6.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert w6");
    fs::write(dir.path().join("w6.bin.ddpart"), &block0_bytes[..1024]).expect("write truncated");
    store
        .commit_checkpoint(
            &w6_id,
            BLOCK_SIZE,
            &[SegmentCheckpoint {
                segment_id: 0,
                start_offset: 0,
                end_offset: 2 * BLOCK_SIZE,
                verified_cursor: BLOCK_SIZE,
                done: false,
            }],
            &[VerifiedBlockCv {
                block_index: 0,
                chaining_value: cv0,
            }],
        )
        .await
        .expect("checkpoint w6");
    let audit = store.audit_partial(&w6_id, hooks).await.expect("audit w6");
    assert_eq!(audit, PartialAuditResult::RolledBack { invalid_blocks: 1 });
    let w6_detail = store.get_download(&w6_id).await.expect("w6 detail");
    assert_eq!(w6_detail.summary.state, DownloadState::Failed);

    store.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn fts5_50k_rows_concurrent_search_meets_latency_and_zero_sqlite_busy() {
    let dir = TempDir::new().expect("tempdir");
    let (store, _) = SqliteStore::open(DbConfig::new(dir.path().join("scale.db"))).expect("open");
    let store = Arc::new(store);

    let dest = dir.path().to_string_lossy().into_owned();
    let records: Vec<NewDownloadRecord> = (0..50_000usize)
        .map(|i| {
            let filename = if i % 250 == 0 {
                format!("ubuntu-24.04.1-desktop-build-{i}.iso")
            } else {
                format!("dataset-archive-chunk-{i}.tar.zst")
            };
            NewDownloadRecord {
                id: None,
                state: DownloadState::Completed,
                scheme: "https".to_owned(),
                original_url: format!("https://cdn.example.com/files/{filename}"),
                referrer_url: None,
                source_title: Some(format!("Release #{i}")),
                filename,
                dest_dir: dest.clone(),
                final_path: Some(format!("{dest}/file-{i}")),
                temp_path: None,
                total_bytes: Some(1_048_576),
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                category: if i % 2 == 0 {
                    "ISOs".to_owned()
                } else {
                    "Data".to_owned()
                },
                tags: vec!["bench".to_owned()],
                notes: "synthetic 50k history row".to_owned(),
            }
        })
        .collect();

    let insert_start = Instant::now();
    store.bulk_insert(records).await.expect("bulk insert 50k");
    println!("Inserted 50,000 rows in {:?}", insert_start.elapsed());

    // Run 40 concurrent FTS5 searches alongside active writer inserts (zero SQLITE_BUSY).
    let writer_store = Arc::clone(&store);
    let writer_dest = dest.clone();
    let writer_task = tokio::spawn(async move {
        for i in 0..20usize {
            let _ = writer_store
                .insert_download(sample_record(
                    None,
                    &format!("https://cdn.example.com/live/{i}.bin"),
                    &format!("live-{i}.bin"),
                    &writer_dest,
                ))
                .await
                .expect("concurrent writer insert");
        }
    });

    let queries = [
        "ubuntu-24.04.1-desktop",
        "https://cdn.example.com:443",
        "dataset-archive-chunk-42",
        "foo\"bar",
        "NOT OR NEAR",
    ];
    let mut latencies_ms: Vec<u128> = Vec::new();
    for i in 0..40usize {
        let q = queries[i % queries.len()];
        let t0 = Instant::now();
        let res = store.search_history(q, None, 50, 0).await.expect("search");
        latencies_ms.push(t0.elapsed().as_micros());
        if i % queries.len() == 0 {
            assert_ne!(res.items.len(), 0);
        }
    }
    writer_task.await.expect("writer task");

    latencies_ms.sort_unstable();
    let median_micros = u32::try_from(latencies_ms[latencies_ms.len() / 2]).unwrap_or(u32::MAX);
    let tail_micros =
        u32::try_from(latencies_ms[(latencies_ms.len() * 95) / 100]).unwrap_or(u32::MAX);
    let p50_ms = f64::from(median_micros) / 1000.0;
    let p95_ms = f64::from(tail_micros) / 1000.0;
    println!("50,000-row FTS5 search latency: p50={p50_ms:.2} ms, p95={p95_ms:.2} ms");
    // The strict `< 50 ms` p95 SLO applies on dedicated/local hardware (and `BENCH-06` stays
    // strict everywhere). Shared CI VMs (e.g. `macos-15-intel`) show wall-clock noise, so a
    // `150 ms` ceiling applies ONLY when the `CI` env var is set. Functional accuracy and the
    // zero-`SQLITE_BUSY` guarantee above remain strict in both modes.
    let on_shared_ci = std::env::var_os("CI").is_some();
    let ceiling_ms = if on_shared_ci { 150.0 } else { 50.0 };
    println!("50k-row FTS5 p95={p95_ms:.2} ms (ceiling {ceiling_ms} ms, CI={on_shared_ci})");
    assert!(
        p95_ms < ceiling_ms,
        "50k-row FTS5 p95 latency {p95_ms:.2} ms exceeded {ceiling_ms} ms ceiling (CI={on_shared_ci}; SLO 50 ms)"
    );

    store.shutdown().await.expect("shutdown");
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn audit_fixes_multi_block_w3_surgical_w6_not_found_and_cursor_pagination() {
    let dir = TempDir::new().expect("tempdir");
    let hooks = Arc::new(FsRecoveryHooks);
    let (store, _) =
        SqliteStore::open(DbConfig::new(dir.path().join("audit-fixes.db"))).expect("open");

    let block0 = vec![0xA1u8; usize::try_from(BLOCK_SIZE).expect("usize")];
    let block1 = vec![0xB2u8; usize::try_from(BLOCK_SIZE).expect("usize")];
    let block2 = vec![0xC3u8; usize::try_from(BLOCK_SIZE).expect("usize")];
    let cv_for = |offset: u64, bytes: &[u8]| {
        use blake3::hazmat::HasherExt as _;
        let mut h = blake3::Hasher::new();
        h.set_input_offset(offset);
        h.update(bytes);
        h.finalize_non_root()
    };
    let cv0 = cv_for(0, &block0);
    let cv1 = cv_for(BLOCK_SIZE, &block1);
    let cv2 = cv_for(2 * BLOCK_SIZE, &block2);

    // 1. Multi-block W3: Both Block 1 and Block 2 are corrupt; startup must walk backwards to 1 MiB.
    let w3_multi = store
        .insert_download(sample_record(
            Some("w3-multi"),
            "https://example.com/w3-multi.bin",
            "w3-multi.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert w3_multi");
    let mut bad_3mib = Vec::new();
    bad_3mib.extend_from_slice(&block0);
    bad_3mib.extend_from_slice(&vec![0xFFu8; block1.len()]);
    bad_3mib.extend_from_slice(&vec![0xEEu8; block2.len()]);
    fs::write(dir.path().join("w3-multi.bin.ddpart"), &bad_3mib).expect("write bad 3mib");
    store
        .commit_checkpoint(
            &w3_multi,
            3 * BLOCK_SIZE,
            &[SegmentCheckpoint {
                segment_id: 0,
                start_offset: 0,
                end_offset: 3 * BLOCK_SIZE,
                verified_cursor: 3 * BLOCK_SIZE,
                done: false,
            }],
            &[
                VerifiedBlockCv {
                    block_index: 0,
                    chaining_value: cv0,
                },
                VerifiedBlockCv {
                    block_index: 1,
                    chaining_value: cv1,
                },
                VerifiedBlockCv {
                    block_index: 2,
                    chaining_value: cv2,
                },
            ],
        )
        .await
        .expect("checkpoint w3_multi");

    let report = store
        .reconcile_startup(hooks.clone())
        .await
        .expect("reconcile");
    assert_eq!(report.rolled_back_blocks, 2);
    let detail = store.get_download(&w3_multi).await.expect("get w3_multi");
    assert_eq!(detail.summary.downloaded_bytes, BLOCK_SIZE);
    assert_eq!(detail.segments[0].verified_cursor, BLOCK_SIZE);

    // 2. Surgical W6: Seg 0 [0..2 MiB) has bad Block 1; Seg 1 [2..3 MiB) is valid -> Seg 1 untouched.
    let w6_multi = store
        .insert_download(sample_record(
            Some("w6-multi"),
            "https://example.com/w6-multi.bin",
            "w6-multi.bin",
            &dir.path().to_string_lossy(),
        ))
        .await
        .expect("insert w6_multi");
    let mut mixed_3mib = Vec::new();
    mixed_3mib.extend_from_slice(&block0);
    mixed_3mib.extend_from_slice(&vec![0x99u8; block1.len()]);
    mixed_3mib.extend_from_slice(&block2);
    fs::write(dir.path().join("w6-multi.bin.ddpart"), &mixed_3mib).expect("write mixed");
    store
        .commit_checkpoint(
            &w6_multi,
            3 * BLOCK_SIZE,
            &[
                SegmentCheckpoint {
                    segment_id: 0,
                    start_offset: 0,
                    end_offset: 2 * BLOCK_SIZE,
                    verified_cursor: 2 * BLOCK_SIZE,
                    done: true,
                },
                SegmentCheckpoint {
                    segment_id: 1,
                    start_offset: 2 * BLOCK_SIZE,
                    end_offset: 3 * BLOCK_SIZE,
                    verified_cursor: 3 * BLOCK_SIZE,
                    done: true,
                },
            ],
            &[
                VerifiedBlockCv {
                    block_index: 0,
                    chaining_value: cv0,
                },
                VerifiedBlockCv {
                    block_index: 1,
                    chaining_value: cv1,
                },
                VerifiedBlockCv {
                    block_index: 2,
                    chaining_value: cv2,
                },
            ],
        )
        .await
        .expect("checkpoint w6_multi");

    let audit = store
        .audit_partial(&w6_multi, hooks)
        .await
        .expect("audit w6_multi");
    assert_eq!(audit, PartialAuditResult::RolledBack { invalid_blocks: 1 });
    let w6_detail = store.get_download(&w6_multi).await.expect("get w6_multi");
    assert_eq!(w6_detail.segments[0].verified_cursor, BLOCK_SIZE);
    assert_eq!(w6_detail.segments[1].verified_cursor, 3 * BLOCK_SIZE);

    // 3. NotFound & empty computed_blake3 invariants.
    assert!(matches!(
        store.mark_finalizing(&w3_multi, "").await,
        Err(dm_core::error::DbError::Corrupted(_))
    ));
    assert!(matches!(
        store.mark_finalizing("does-not-exist", "abcd").await,
        Err(dm_core::error::DbError::NotFound(_))
    ));
    assert!(matches!(
        store
            .update_state("does-not-exist", DownloadState::Paused, false, None, None)
            .await,
        Err(dm_core::error::DbError::NotFound(_))
    ));

    // 4. Keyset cursor pagination in list_downloads.
    for i in 0..3 {
        let _ = store
            .insert_download(sample_record(
                Some(&format!("page-{i}")),
                &format!("https://example.com/p{i}.bin"),
                &format!("p{i}.bin"),
                &dir.path().to_string_lossy(),
            ))
            .await
            .expect("insert page row");
    }
    let page1 = store
        .list_downloads(&ListFilter::default(), 2, None)
        .await
        .expect("page1");
    assert_eq!(page1.len(), 2);
    let page2 = store
        .list_downloads(&ListFilter::default(), 2, Some(&page1[1].id))
        .await
        .expect("page2");
    assert_eq!(page2.len(), 2);
    assert_ne!(page2[0].id, page1[0].id);
    assert_ne!(page2[0].id, page1[1].id);

    store.shutdown().await.expect("shutdown");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn arbitrary_unicode_strings_never_cause_fts5_syntax_errors(raw in ".*") {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let dir = TempDir::new().expect("tempdir");
        let (store, _) = SqliteStore::open(DbConfig::new(dir.path().join("prop.db"))).expect("open");
        rt.block_on(async {
            let _ = store
                .insert_download(sample_record(
                    None,
                    "https://example.com/test.iso",
                    "test.iso",
                    &dir.path().to_string_lossy(),
                ))
                .await
                .expect("insert");
            let res = store.search_history(&raw, None, 10, 0).await;
            assert!(res.is_ok(), "FTS5 query failed for `{raw:?}`: {res:?}");
            store.shutdown().await.expect("shutdown");
        });
    }
}

#[tokio::test]
async fn a_list_filter_finds_what_lies_behind_any_number_of_other_rows() {
    let dir = TempDir::new().expect("tempdir");
    let (store, _) =
        SqliteStore::open(DbConfig::new(dir.path().join("filter.db"))).expect("open db");
    let add = async |id: &str, state: DownloadState, total_bytes: Option<u64>, category: &str| {
        let mut row = sample_record(Some(id), &format!("https://e.test/{id}"), id, "/downloads");
        row.state = state;
        row.total_bytes = total_bytes;
        row.category = category.to_owned();
        store.insert_download(row).await.expect("insert");
    };
    let ids = async |filter: ListFilter, limit: u32, cursor: Option<&str>| -> Vec<String> {
        let rows = store.list_downloads(&filter, limit, cursor).await;
        rows.expect("list").into_iter().map(|d| d.id).collect()
    };
    add("old-running", DownloadState::Running, Some(10), "Video").await;
    add("old-queued", DownloadState::Queued, None, "Video").await;
    for n in 0..600 {
        add(
            &format!("done-{n}"),
            DownloadState::Completed,
            Some(n),
            "General",
        )
        .await;
    }
    // The next rows have a later time than all others.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    add("new-paused", DownloadState::Paused, Some(5_000), "O'Neil").await;

    let no_rows: [String; 0] = [];
    let active = || ListFilter {
        states: vec![
            DownloadState::Running,
            DownloadState::Queued,
            DownloadState::Paused,
        ],
        ..ListFilter::default()
    };
    // Over the border of a page, in the order of the whole list.
    assert_eq!(ids(active(), 2, None).await, ["new-paused", "old-queued"]);
    assert_eq!(ids(active(), 2, Some("old-queued")).await, ["old-running"]);
    let running = ListFilter {
        states: vec![DownloadState::Running],
        ..ListFilter::default()
    };
    assert_eq!(ids(running, 500, None).await, ["old-running"]);
    assert_eq!(ids(ListFilter::default(), 500, None).await.len(), 500);

    // `old-queued` has no known size.
    let large = |bytes| ListFilter {
        min_bytes: Some(bytes),
        ..ListFilter::default()
    };
    assert_eq!(ids(large(599), 500, None).await, ["new-paused", "done-599"]);
    assert_eq!(ids(large(u64::MAX), 500, None).await, no_rows);
    let all_sizes = ListFilter {
        states: vec![DownloadState::Queued],
        ..large(0)
    };
    assert_eq!(ids(all_sizes, 500, None).await, no_rows);

    let newest = store.get_download("new-paused").await.expect("newest");
    let since = |ms| ListFilter {
        created_after_ms: Some(ms),
        ..ListFilter::default()
    };
    let at = newest.summary.created_at;
    assert_eq!(ids(since(at), 500, None).await, ["new-paused"]);
    assert_eq!(ids(since(at + 1), 500, None).await, no_rows);

    // Values are bound, so a quote is an ordinary character.
    let quoted = ListFilter {
        category: Some("O'Neil".to_owned()),
        states: vec![DownloadState::Paused],
        min_bytes: Some(5_000),
        created_after_ms: Some(0),
    };
    assert_eq!(ids(quoted, 500, None).await, ["new-paused"]);
    let injected = ListFilter {
        category: Some("x' OR '1'='1".to_owned()),
        ..ListFilter::default()
    };
    assert_eq!(ids(injected, 500, None).await, no_rows);
    store.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn an_interrupted_stream_assembly_is_resumable_not_corrupted() {
    let dir = TempDir::new().expect("tempdir");
    let dest = dir.path().to_string_lossy().into_owned();
    let db = dir.path().join("stream.db");
    let (store, _) = SqliteStore::open(DbConfig::new(db.clone())).expect("open");
    let mut record = sample_record(Some("stream-1"), "https://e.test/v.m3u8", "v.mp4", &dest);
    record.total_bytes = None;
    store.insert_download(record).await.expect("insert");
    store
        .record_stream_segment("stream-1", 0, 0, 100)
        .await
        .expect("record");
    // The same segment recorded again is not counted twice.
    store
        .record_stream_segment("stream-1", 0, 0, 100)
        .await
        .expect("record");
    store
        .record_stream_segment("stream-1", 1, 0, 20)
        .await
        .expect("record");
    store
        .update_state("stream-1", DownloadState::Finalizing, true, None, None)
        .await
        .expect("assembling");
    store.shutdown().await.expect("shutdown");

    let (store, _) = SqliteStore::open(DbConfig::new(db)).expect("reopen");
    let report = store
        .reconcile_startup(Arc::new(FsRecoveryHooks))
        .await
        .expect("reconcile");

    assert_eq!(report.marked_corrupted.len(), 0);
    let detail = store.get_download("stream-1").await.expect("row");
    assert_eq!(detail.summary.state, DownloadState::Paused);
    assert_eq!(detail.summary.downloaded_bytes, 120);
    let mut segments = store.stream_segments("stream-1").await.expect("segments");
    segments.sort_unstable();
    assert_eq!(segments, [(0, 0), (1, 0)]);

    store
        .reset_progress_for_restart("stream-1")
        .await
        .expect("reset");
    assert_eq!(
        store.stream_segments("stream-1").await.expect("none").len(),
        0
    );
}

#[tokio::test]
async fn the_place_of_a_partial_file_and_its_folder_change_together() {
    let dir = TempDir::new().expect("tempdir");
    let (store, _) = SqliteStore::open(DbConfig::new(dir.path().join("place.db"))).expect("open");
    let row = sample_record(
        Some("moved"),
        "https://e.test/film",
        "film.mkv",
        "/downloads",
    );
    store.insert_download(row).await.expect("insert");
    let place = || PartialPlace {
        dest_dir: "/other".to_owned(),
        filename: "holiday.mkv".to_owned(),
        temp_path: "/other/holiday.mkv.ddpart".to_owned(),
        final_path: "/other/holiday.mkv".to_owned(),
    };
    store
        .record_partial_place("moved", place(), "folder:moved")
        .await
        .expect("record");
    let now = store.get_download("moved").await.expect("row").summary;
    assert_eq!(
        (now.dest_dir.as_str(), now.filename.as_str()),
        ("/other", "holiday.mkv")
    );
    assert_eq!(now.final_path.as_deref(), Some("/other/holiday.mkv"));
    assert_eq!(now.state, DownloadState::Queued);
    let folder = async |key: &str| store.get_setting(key).await.expect("setting");
    assert_eq!(folder("folder:moved").await.as_deref(), Some("/other"));

    // Nothing is left of a change that did not find its row.
    let gone = store
        .record_partial_place("gone", place(), "folder:gone")
        .await;
    assert!(
        matches!(gone, Err(dm_core::error::DbError::NotFound(_))),
        "{gone:?}"
    );
    assert_eq!(folder("folder:gone").await, None);
}
