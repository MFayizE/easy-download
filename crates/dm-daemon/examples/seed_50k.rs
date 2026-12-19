//! Dev-only 50,000-row seed & loopback load tool (NEVER bundled in installers).
//!
//! Usage:
//!   cargo run --release -p dm-daemon --example seed_50k -- <portable_root> [--serve-load]
//!
//! Populates `<portable_root>/data/db/easy-download.db` with 50,000 realistic rows covering all
//! states and categories, and with `--serve-load` binds a loopback HTTP server serving 4 rate-paced
//! 64 MiB files on `127.0.0.1:0` (printing their URLs) for active-window memory & scroll testing.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_db::{DbConfig, NewDownloadRecord, SqliteStore};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{DownloadState, PriorityMode};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use tokio::net::TcpListener;

const CATEGORIES: &[&str] = &[
    "Programs",
    "Video",
    "Compressed",
    "Documents",
    "Music",
    "Images",
    "Other",
];
const EXTENSIONS: &[&str] = &["iso", "mp4", "tar.zst", "pdf", "flac", "png", "bin"];
const HOSTS: &[&str] = &[
    "releases.ubuntu.com",
    "cdn.example.org",
    "mirror.kernel.org",
    "assets.dev.local",
    "archive.example.net",
];

#[allow(clippy::too_many_lines)]
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: seed_50k <portable_root> [--serve-load]");
        std::process::exit(2);
    }
    let root = PathBuf::from(&args[1]);
    let serve_load = args.iter().any(|a| a == "--serve-load");

    let dirs = resolve_app_dirs(Some(&root), None).expect("resolve portable dirs");
    let db_path = dirs.db_path();
    let (store, _report) = SqliteStore::open(DbConfig::new(db_path.clone())).expect("open sqlite");

    let started = Instant::now();
    let total_rows = 50_000usize;
    let chunk_size = 5_000usize;
    for batch_start in (0..total_rows).step_by(chunk_size) {
        let end = (batch_start + chunk_size).min(total_rows);
        let mut records = Vec::with_capacity(end - batch_start);
        for i in batch_start..end {
            let cat_idx = i % CATEGORIES.len();
            let host = HOSTS[i % HOSTS.len()];
            let ext = EXTENSIONS[cat_idx];
            let state = match i % 20 {
                0 => DownloadState::Failed,
                1 => DownloadState::Paused,
                2 => DownloadState::AwaitingRefresh,
                _ => DownloadState::Completed,
            };
            let dest = dirs
                .root_dir
                .join("downloads")
                .to_string_lossy()
                .into_owned();
            let filename = format!("artifact-{i:05}-release-v2.{ext}");
            let final_path = Some(format!("{dest}/{filename}"));
            records.push(NewDownloadRecord {
                id: None,
                state,
                scheme: "https".to_owned(),
                original_url: format!("https://{host}/files/{filename}"),
                referrer_url: Some(format!("https://{host}/downloads")),
                source_title: Some(format!("Build artifact {i}")),
                filename,
                dest_dir: dest,
                final_path,
                temp_path: None,
                total_bytes: Some(1_048_576 + ((i as u64 % 512) * 262_144)),
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                category: CATEGORIES[cat_idx].to_owned(),
                tags: vec!["seed".to_owned(), CATEGORIES[cat_idx].to_ascii_lowercase()],
                notes: format!("seeded realistic row #{i}"),
            });
        }
        store.bulk_insert(records).await.expect("bulk insert batch");
    }
    store.shutdown().await.expect("shutdown sqlite");
    println!(
        "Seeded {total_rows} rows into {} in {:.2}s",
        db_path.display(),
        started.elapsed().as_secs_f64()
    );

    if serve_load {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        for i in 1..=4 {
            println!("LOAD_URL_{i}=http://{addr}/load-{i}.bin");
        }
        let chunk = Bytes::from(vec![0x42u8; 64 * 1024]);
        let total_chunks: usize = 1024; // 64 MiB per file
        let total_len = (chunk.len() * total_chunks).to_string();

        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let chunk = chunk.clone();
            let total_len = total_len.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let chunk = chunk.clone();
                    let total_len = total_len.clone();
                    async move {
                        if *req.method() == Method::HEAD {
                            return Ok::<_, Infallible>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("accept-ranges", "bytes")
                                    .header("content-length", total_len)
                                    .body(either_body(Bytes::new(), None))
                                    .expect("head resp"),
                            );
                        }
                        let stream = tokio_stream(chunk, total_chunks);
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("accept-ranges", "bytes")
                                .header("content-length", total_len)
                                .body(either_body(Bytes::new(), Some(stream)))
                                .expect("get resp"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tcp), svc)
                    .await;
            });
        }
    }
}

type BoxBody = http_body_util::combinators::UnsyncBoxBody<Bytes, Infallible>;

fn either_body(
    full: Bytes,
    stream: Option<futures_util::stream::BoxStream<'static, Result<Frame<Bytes>, Infallible>>>,
) -> BoxBody {
    use http_body_util::BodyExt as _;
    match stream {
        Some(s) => StreamBody::new(s).boxed_unsync(),
        None => Full::new(full).boxed_unsync(),
    }
}

fn tokio_stream(
    chunk: Bytes,
    count: usize,
) -> futures_util::stream::BoxStream<'static, Result<Frame<Bytes>, Infallible>> {
    use futures_util::StreamExt as _;
    let s = futures_util::stream::unfold(0usize, move |idx| {
        let chunk = chunk.clone();
        async move {
            if idx >= count {
                return None;
            }
            // Pace ~1 MB/s per active stream so 4 concurrent downloads stay active for 60s.
            tokio::time::sleep(Duration::from_millis(60)).await;
            Some((Ok(Frame::data(chunk)), idx + 1))
        }
    });
    s.boxed()
}
