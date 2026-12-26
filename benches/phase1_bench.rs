#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::similar_names,
    clippy::unchecked_time_subtraction
)]

//! Reproducible zero-internet-dependency Phase 1 benchmark suite (`BENCH-01`,
//! `BENCH-02`, `BENCH-04`, `BENCH-06`, `BENCH-07`).
//!
//! Run in release mode:
//!   cargo build --release -p dm-daemon
//!   cargo bench -p dm-daemon --bench phase1_bench

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fs::OpenOptions;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_core::scheduler::BLOCK_SIZE;
use dm_core::traits::MetadataStore as _;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_db::{DbConfig, SqliteStore};
use dm_ipc::IpcClient;
use dm_platform::{
    OriginMetadata, apply_motw, prepare_partial_file, probe_volume, rename_noreplace,
    resolve_app_dirs,
};
use dm_protocol::v1::{DownloadState, EnqueueRequest, PriorityMode, ShutdownRequest};
use dm_storage::merkle::fold_chaining_values;
use dm_storage::storage::CoalescedPositionedStorage;
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const MIB: usize = 1024 * 1024;

fn parse_range(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let raw = headers.get(http::header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: usize = s.parse().ok()?;
    let end: usize = e.parse().ok()?;
    if start <= end && end < total {
        Some((start, end))
    } else {
        None
    }
}

fn streamed_pattern_body(
    pattern: Bytes,
    total_len: usize,
    start_offset: usize,
    chunk_bytes: usize,
    per_stream_bps: Option<u64>,
) -> http_body_util::combinators::BoxBody<Bytes, Infallible> {
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(8);
    tokio::spawn(async move {
        let mut sent = 0usize;
        let t0 = Instant::now();
        while sent < total_len {
            let take = chunk_bytes.min(total_len - sent);
            let pat_off = (start_offset + sent) % pattern.len();
            let slice = if pat_off + take <= pattern.len() {
                pattern.slice(pat_off..pat_off + take)
            } else {
                let mut tmp = Vec::with_capacity(take);
                let first = pattern.len() - pat_off;
                tmp.extend_from_slice(&pattern[pat_off..]);
                tmp.extend_from_slice(&pattern[..take - first]);
                Bytes::from(tmp)
            };
            if tx.send(Ok(Frame::data(slice))).await.is_err() {
                break;
            }
            sent += take;
            if let Some(bps) = per_stream_bps
                && bps > 0
            {
                let expected = Duration::from_secs_f64((sent as f64) / (bps as f64));
                let elapsed = t0.elapsed();
                if expected > elapsed {
                    tokio::time::sleep(expected - elapsed).await;
                }
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        let item = rx.recv().await?;
        Some((item, rx))
    });
    StreamBody::new(stream).boxed()
}

async fn spawn_bench_server(
    total_len: usize,
    chunk_bytes: usize,
    per_stream_bps: Option<u64>,
    status_429_count: Arc<AtomicUsize>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind bench");
    let addr = listener.local_addr().expect("bench addr");
    // Reusable 4 MiB pattern buffer so 1 GiB loopback bench does not blow RAM.
    let mut pat = vec![0u8; 4 * MIB];
    for (i, b) in pat.iter_mut().enumerate() {
        *b = ((i.wrapping_mul(131)) ^ (i >> 8)) as u8;
    }
    let pattern = Bytes::from(pat);

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let _ = tcp.set_nodelay(true);
            let pattern = pattern.clone();
            let _hits = Arc::clone(&status_429_count);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let pattern = pattern.clone();
                    async move {
                        let builder = Response::builder()
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_TYPE, "application/octet-stream")
                            .header(http::header::ETAG, "\"bench-v1\"");
                        if let Some((start, end)) = parse_range(req.headers(), total_len) {
                            let len = end - start + 1;
                            let body = if *req.method() == Method::HEAD {
                                Full::new(Bytes::new()).boxed()
                            } else {
                                streamed_pattern_body(
                                    pattern,
                                    len,
                                    start,
                                    chunk_bytes,
                                    per_stream_bps,
                                )
                            };
                            return Ok::<_, Infallible>(
                                builder
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{total_len}"),
                                    )
                                    .header(http::header::CONTENT_LENGTH, len.to_string())
                                    .body(body)
                                    .expect("206"),
                            );
                        }
                        let body = if *req.method() == Method::HEAD {
                            Full::new(Bytes::new()).boxed()
                        } else {
                            streamed_pattern_body(
                                pattern,
                                total_len,
                                0,
                                chunk_bytes,
                                per_stream_bps,
                            )
                        };
                        Ok::<_, Infallible>(
                            builder
                                .status(StatusCode::OK)
                                .header(http::header::CONTENT_LENGTH, total_len.to_string())
                                .body(body)
                                .expect("200"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tcp), svc)
                    .await;
            });
        }
    });
    addr
}

async fn wait_for_daemon(portable: &Path) -> IpcClient {
    let dirs = resolve_app_dirs(Some(portable), None).expect("dirs");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(c) = IpcClient::from_app_dirs(&dirs)
            && c.health().await.is_ok()
        {
            return c;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("daemon failed to start");
}

async fn run_transfer_bench(
    label: &str,
    total_bytes: usize,
    per_stream_bps: Option<u64>,
    max_conns: u8,
) {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable");
    let dest = tmp.path().join("downloads");
    std::fs::create_dir_all(&dest).expect("dest");
    let hits_429 = Arc::new(AtomicUsize::new(0));
    let addr = spawn_bench_server(
        total_bytes,
        256 * 1024,
        per_stream_bps,
        Arc::clone(&hits_429),
    )
    .await;

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs");
    let storage = Arc::new(CoalescedPositionedStorage::new());
    let runtime = DaemonRuntime::start_with_storage(
        DaemonConfig::from_app_dirs(dirs.clone()),
        Arc::clone(&storage),
    )
    .await
    .expect("start daemon");
    let client = wait_for_daemon(&portable).await;

    let t0 = Instant::now();
    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/fixture.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.to_string_lossy().into_owned()),
            filename: Some("fixture.bin".to_owned()),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: Some(max_conns),
            max_bps: None,
            allow_private_network: true,
            start_paused: false,
            tags: Vec::new(),
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("enqueue");

    loop {
        let d = client.get_download(&enq.id).await.expect("detail");
        if d.summary.state == DownloadState::Completed {
            break;
        }
        assert_ne!(
            d.summary.state,
            DownloadState::Failed,
            "{label} failed: {:?}",
            d.error_message
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let elapsed = t0.elapsed();
    let mib = (total_bytes as f64) / (MIB as f64);
    let mb_per_s = (total_bytes as f64) / 1_000_000.0 / elapsed.as_secs_f64();
    let mib_per_s = mib / elapsed.as_secs_f64();
    let peak_buf = storage.peak_inflight_bytes(&enq.id).unwrap_or(0);
    let peak_mib = (peak_buf as f64) / (MIB as f64);

    println!(
        "{label}: size={mib:.0} MiB | wall={:.3}s | throughput={mb_per_s:.1} MB/s ({mib_per_s:.1} MiB/s) | peak_buf={peak_mib:.2} MiB | 429s={}",
        elapsed.as_secs_f64(),
        hits_429.load(Ordering::SeqCst)
    );

    let _ = client.shutdown(ShutdownRequest::default()).await;
    runtime.wait_and_shutdown().await.expect("shutdown");
}

fn bench_04_10gib_finalization() {
    let tmp = TempDir::new().expect("tempdir");
    let total_bytes: u64 = 10 * 1024 * 1024 * 1024; // 10 GiB
    let num_blocks = usize::try_from(total_bytes / BLOCK_SIZE).expect("10240");
    let mut cvs = Vec::with_capacity(num_blocks);
    for i in 0..num_blocks {
        let mut cv = [0u8; 32];
        cv[..8].copy_from_slice(&(i as u64).to_le_bytes());
        cvs.push(cv);
    }

    let vol = probe_volume(tmp.path()).expect("probe");
    let part = tmp.path().join("big-10gib.iso.ddpart");
    let dest = tmp.path().join("big-10gib.iso");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(true)
        .open(&part)
        .expect("create sparse");
    prepare_partial_file(&file, total_bytes, vol.fs_kind).expect("sparse prealloc 10 GiB");
    drop(file);

    let t_total = Instant::now();
    let t_fold = Instant::now();
    let root = fold_chaining_values(total_bytes, &cvs).expect("merkle fold 10240 CVs");
    let fold_ms = t_fold.elapsed().as_secs_f64() * 1000.0;

    let t_motw = Instant::now();
    if vol.supports_motw {
        let _ = apply_motw(
            &part,
            &OriginMetadata {
                host_url: "https://example.com/big-10gib.iso".to_owned(),
                referrer_url: None,
                timestamp_secs: 1_766_000_000,
            },
        );
    }
    let motw_ms = t_motw.elapsed().as_secs_f64() * 1000.0;

    let t_ren = Instant::now();
    rename_noreplace(&part, &dest).expect("O(1) non-clobbering rename");
    let ren_ms = t_ren.elapsed().as_secs_f64() * 1000.0;
    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;

    println!(
        "BENCH-04 (10 GiB finalize on {:?}): fold={fold_ms:.3} ms | motw={motw_ms:.3} ms | rename={ren_ms:.3} ms | total={total_ms:.3} ms | root={}..",
        vol.fs_kind,
        &root.to_hex().to_string()[..12]
    );
}

async fn bench_06_fts5_50k() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("bench_50k.db");
    let (store, _) = SqliteStore::open(DbConfig::new(db_path)).expect("open db");

    // Seed 50,000 rows inside a single bulk transaction via direct rusqlite for fast setup.
    let seed_t0 = Instant::now();
    let db_file = tmp.path().join("bench_50k.db");
    tokio::task::spawn_blocking(move || {
        let mut conn = rusqlite::Connection::open(db_file).expect("seed conn");
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
            .expect("pragmas");
        let tx = conn.transaction().expect("tx");
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO downloads (
                        id, state, original_url, final_url, filename, dest_dir, final_path,
                        total_bytes, downloaded_bytes, category, priority_mode, file_presence,
                        tags_json, notes, accept_ranges, dirty, created_at, updated_at, completed_at
                    ) VALUES (?1, 'Completed', ?2, ?2, ?3, '/tmp', ?4, 1024, 1024, 'Archives',
                              'NormalSegmented', 'Present', '[]', ?5, 1, 0, ?6, ?6, ?6)",
                )
                .expect("prepare");
            for i in 0..50_000u64 {
                let id = format!("01900000-0000-7000-8000-{i:012x}");
                let name = match i % 5 {
                    0 => format!("ubuntu-24.04.{i}-desktop-amd64.iso"),
                    1 => format!("rust-toolchain-{i}.tar.zst"),
                    2 => format!("kernel_source:v6.14-{i}.zip"),
                    3 => format!("report-final-{i}.pdf"),
                    _ => format!("archive-backup-2026-{i}.7z"),
                };
                let url = format!("https://cdn.example.org/files/{name}");
                let fp = format!("/tmp/{name}");
                let notes = format!("release build number {i} checksum verified");
                stmt.execute(rusqlite::params![
                    id,
                    url,
                    name,
                    fp,
                    notes,
                    1_700_000_000_000i64 + i as i64
                ])
                .expect("insert");
            }
        }
        tx.commit().expect("commit 50k");
    })
    .await
    .expect("seed task");
    let seed_s = seed_t0.elapsed().as_secs_f64();

    let queries = [
        "ubuntu",
        "ubuntu-24.04",
        "rust-toolchain",
        "kernel_source:v6.14",
        "report-final-123",
        "archive-backup 2026",
        "\"desktop\"",
        "toolchain verified",
    ];
    let mut latencies_ms = Vec::with_capacity(queries.len() * 10);
    for round in 0..10 {
        for q in &queries {
            let t0 = Instant::now();
            let res = store.search_history(q, None, 50, 0).await.expect("search");
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            latencies_ms.push(ms);
            assert!(
                !(round == 0 && res.items.is_empty()),
                "expected FTS5 matches for {q}"
            );
        }
    }
    latencies_ms.sort_by(f64::total_cmp);
    let p50 = latencies_ms[latencies_ms.len() * 50 / 100];
    let p95 = latencies_ms[latencies_ms.len() * 95 / 100];
    let p99 = latencies_ms[latencies_ms.len() * 99 / 100];
    println!(
        "BENCH-06 (50k FTS5, seed={seed_s:.2}s, n={}): p50={p50:.2} ms | p95={p95:.2} ms | p99={p99:.2} ms",
        latencies_ms.len()
    );
    store.shutdown().await.expect("shutdown store");
}

fn find_release_daemon_bin() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let exe_name = if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    };
    let release = root.join("target").join("release").join(exe_name);
    if release.exists() {
        return release;
    }
    PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon"))
}

fn query_process_rss_bytes(pid: u32) -> Option<u64> {
    if cfg!(windows) {
        let out = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("(Get-Process -Id {pid}).WorkingSet64"),
            ])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    } else {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb * 1024);
            }
        }
        None
    }
}

async fn bench_07_idle_rss() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable");
    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs");
    std::fs::create_dir_all(dirs.db_path().parent().expect("db dir")).expect("mkdir");

    // Pre-seed 10,000 history rows in a single bulk transaction before launching daemon binary.
    let (store, _) = SqliteStore::open(DbConfig::new(dirs.db_path())).expect("open db");
    store.shutdown().await.expect("shutdown init store");
    let db_file = dirs.db_path();
    tokio::task::spawn_blocking(move || {
        let mut conn = rusqlite::Connection::open(db_file).expect("seed rss conn");
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
            .expect("pragmas");
        let tx = conn.transaction().expect("tx");
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO downloads (
                        id, state, original_url, final_url, filename, dest_dir, final_path,
                        total_bytes, downloaded_bytes, category, priority_mode, file_presence,
                        tags_json, notes, accept_ranges, dirty, created_at, updated_at, completed_at
                    ) VALUES (?1, 'Completed', ?2, ?2, ?3, '/tmp', ?4, 1024, 1024, 'General',
                              'NormalSegmented', 'Present', '[]', '', 1, 0, ?5, ?5, ?5)",
                )
                .expect("prepare");
            for i in 0..10_000u64 {
                let id = format!("01900000-0000-7000-9000-{i:012x}");
                let name = format!("item-{i}.bin");
                let url = format!("https://example.org/{name}");
                let fp = format!("/tmp/{name}");
                stmt.execute(rusqlite::params![
                    id,
                    url,
                    name,
                    fp,
                    1_700_000_000_000i64 + i as i64
                ])
                .expect("insert");
            }
        }
        tx.commit().expect("commit 10k");
    })
    .await
    .expect("seed 10k task");

    let bin = find_release_daemon_bin();
    let mut child: Child = Command::new(&bin)
        .arg("--portable")
        .arg(&portable)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon for rss");
    let pid = child.id();
    let client = wait_for_daemon(&portable).await;
    tokio::time::sleep(Duration::from_millis(750)).await;

    let rss_bytes = query_process_rss_bytes(pid).unwrap_or(0);
    let rss_mb = (rss_bytes as f64) / 1_000_000.0;
    let rss_mib = (rss_bytes as f64) / (MIB as f64);
    println!(
        "BENCH-07 (idle RSS, 10k rows, bin={}): {rss_mb:.2} MB ({rss_mib:.2} MiB)",
        bin.file_name().unwrap_or_default().to_string_lossy()
    );

    let _ = client.shutdown(ShutdownRequest::default()).await;
    let _ = child.wait();
}

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    println!("=== Downdeck Phase 1 Empirical Benchmark Suite ===");
    rt.block_on(async {
        run_transfer_bench(
            "BENCH-01a (256 MiB loopback, max_conns=8)",
            256 * MIB,
            None,
            8,
        )
        .await;
        run_transfer_bench(
            "BENCH-01b (1 GiB loopback, max_conns=8)",
            1024 * MIB,
            None,
            8,
        )
        .await;
        run_transfer_bench(
            "BENCH-02a (32 MiB, 2 MB/s per-stream cap, max_conns=8)",
            32 * MIB,
            Some(2_000_000),
            8,
        )
        .await;
        run_transfer_bench(
            "BENCH-02b (128 MiB, 2 MB/s per-stream cap, max_conns=8)",
            128 * MIB,
            Some(2_000_000),
            8,
        )
        .await;
        bench_04_10gib_finalization();
        bench_06_fts5_50k().await;
        bench_07_idle_rss().await;
    });
}
