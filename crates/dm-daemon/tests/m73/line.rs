//! The waiting line: its order, the speed limit of a single download, and transfers over FTP that
//! stand in the same line.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dm_protocol::v1::{
    CancelRequest, DownloadState, DownloadSummary, EnqueueRequest, LinePlace, ListFilter,
    ResumeRequest, SettingsPatch,
};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::support::{Bed, Faults, KIB, MIB, Server};

const LONG: Duration = Duration::from_secs(60);

fn change(place: Option<LinePlace>, max_bps: Option<u64>) -> ResumeRequest {
    ResumeRequest {
        restart_from_zero: false,
        place,
        max_bps,
        ..ResumeRequest::default()
    }
}

async fn row(bed: &Bed, id: &str) -> DownloadSummary {
    let filter = ListFilter::default();
    let list = bed.client.list_downloads(&filter, Some(50), None);
    let mut rows = list.await.unwrap().items.into_iter();
    rows.find(|row| row.id == id).unwrap()
}

async fn places(bed: &Bed, ids: &[&String]) -> Vec<Option<u32>> {
    let mut places = Vec::new();
    for id in ids {
        places.push(row(bed, id).await.line_place);
    }
    places
}

async fn one_at_a_time(bed: &Bed) {
    bed.set(SettingsPatch {
        max_concurrent_downloads: Some(1),
        ..SettingsPatch::default()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_user_orders_the_line() {
    let mut bed = Bed::new().await;
    let slow = Faults::default();
    slow.connection_bps.store(16 * KIB, Ordering::SeqCst);
    let server = Server::start(MIB, slow).await;
    one_at_a_time(&bed).await;
    let running = bed.add(&server, "running.bin", 1).await;
    bed.until(&running, DownloadState::Running, LONG).await;
    let a = bed.add(&server, "a.bin", 1).await;
    let b = bed.add(&server, "b.bin", 1).await;
    let c = bed.add(&server, "c.bin", 1).await;
    assert_eq!(
        places(&bed, &[&running, &a, &b, &c]).await,
        [None, Some(1), Some(2), Some(3)]
    );

    let put = |id: &str, place| {
        let (client, id) = (bed.client.clone(), id.to_owned());
        async move { client.resume(&id, change(Some(place), None)).await.unwrap() }
    };
    put(&c, LinePlace::First).await;
    put(&a, LinePlace::Last).await;
    assert_eq!(
        places(&bed, &[&a, &b, &c]).await,
        [Some(3), Some(2), Some(1)]
    );
    put(&a, LinePlace::Before(b.clone())).await;
    // One that is not in the line changes nothing.
    put(&b, LinePlace::Before(running.clone())).await;
    assert_eq!(
        places(&bed, &[&a, &b, &c]).await,
        [Some(2), Some(3), Some(1)]
    );

    bed.restart().await;
    bed.until(&running, DownloadState::Running, LONG).await;
    assert_eq!(
        places(&bed, &[&a, &b, &c]).await,
        [Some(2), Some(3), Some(1)]
    );
    bed.client
        .cancel(&running, CancelRequest::default())
        .await
        .unwrap();
    bed.until(&c, DownloadState::Running, LONG).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_has_its_own_speed_limit() {
    let mut bed = Bed::new().await;
    let server = Server::start(8 * MIB, Faults::default()).await;
    let mut request = bed.request(&server, "slow.bin", 4);
    request.start_paused = true;
    request.max_bps = Some(32 * KIB);
    let slow = bed.client.enqueue(&request).await.unwrap().id;
    bed.client
        .resume(&slow, change(None, Some(64 * KIB)))
        .await
        .unwrap();
    // The limit alone does not start it, and is there after a restart.
    bed.restart().await;
    let now = row(&bed, &slow).await;
    assert_eq!(
        (now.state, now.max_bps),
        (DownloadState::Paused, Some(64 * KIB))
    );

    bed.client.resume(&slow, change(None, None)).await.unwrap();
    let free = bed.add(&server, "free.bin", 4).await;
    bed.until(&free, DownloadState::Completed, LONG).await;
    let found = bed
        .diagnosis(&slow, LONG, |d| d.evidence.limit_bps.is_some())
        .await;
    assert_eq!(found.evidence.limit_bps, Some(64 * KIB));
    assert_eq!(bed.state(&slow).await, DownloadState::Running);

    // Two minutes are left at this speed.
    bed.client
        .resume(&slow, change(None, Some(0)))
        .await
        .unwrap();
    bed.until(&slow, DownloadState::Completed, Duration::from_secs(20))
        .await;
    assert_eq!(row(&bed, &slow).await.max_bps, None);
}

/// An FTP server that has no encryption, as in many devices at home.
pub async fn ftp_server(size: usize) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = ftp_session(stream, size).await;
            });
        }
    });
    address
}

async fn ftp_session(stream: TcpStream, size: usize) -> std::io::Result<()> {
    let mut control = BufReader::new(stream);
    control.write_all(b"220 ready\r\n").await?;
    let mut data = None;
    let mut from = 0;
    loop {
        let mut line = String::new();
        if control.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let (command, argument) = line.trim_end().split_once(' ').unwrap_or((line.trim(), ""));
        let answer = match command {
            "USER" => "331 password".to_owned(),
            "PASS" => "230 welcome".to_owned(),
            "TYPE" => "200 ok".to_owned(),
            "SIZE" => format!("213 {size}"),
            "REST" => {
                from = argument.parse().unwrap_or(0);
                "350 ok".to_owned()
            }
            "PASV" => {
                let passive = TcpListener::bind("127.0.0.1:0").await?;
                let port = passive.local_addr()?.port();
                data = Some(passive);
                format!("227 passive (127,0,0,1,{},{})", port / 256, port % 256)
            }
            "RETR" => {
                let Some(passive) = data.take() else {
                    return Ok(());
                };
                let (mut to, _) = passive.accept().await?;
                control.write_all(b"150 here it comes\r\n").await?;
                to.write_all(&vec![7; size - from]).await?;
                drop(to);
                "226 done".to_owned()
            }
            "QUIT" => "221 bye".to_owned(),
            _ => "502 not here".to_owned(),
        };
        control
            .write_all(format!("{answer}\r\n").as_bytes())
            .await?;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plain_ftp_needs_permission_and_follows_the_same_rules() {
    const SIZE: usize = 1024 * 1024;
    let mut bed = Bed::new().await;
    let address = ftp_server(SIZE).await;
    let request = |name: &str, plain: bool, bps: Option<u64>| -> EnqueueRequest {
        serde_json::from_value(serde_json::json!({
            "url": format!("ftp://{address}/{name}"),
            "dest_dir": bed.files().to_string_lossy(),
            "allow_private_network": true,
            "allow_plaintext_ftp": plain,
            "max_bps": bps,
        }))
        .unwrap()
    };
    let refused = bed.client.enqueue(&request("no.bin", false, None)).await;
    let refused = refused.unwrap().id;
    bed.until(&refused, DownloadState::Failed, LONG).await;

    one_at_a_time(&bed).await;
    let slow = request("slow.bin", true, Some(128 * KIB));
    let next = request("next.bin", true, None);
    let slow = bed.client.enqueue(&slow).await.unwrap().id;
    let next = bed.client.enqueue(&next).await.unwrap().id;
    let started = Instant::now();
    let seen = loop {
        let now = row(&bed, &slow).await;
        if now.downloaded_bytes > 128 * KIB {
            break now;
        }
        assert!(started.elapsed() < LONG, "{now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(seen.total_bytes, Some(SIZE as u64));
    assert!(seen.downloaded_bytes < SIZE as u64);
    assert_eq!(row(&bed, &next).await.line_place, Some(1));

    // It goes on where it stopped, with the permission of the first time.
    bed.client.pause(&slow).await.unwrap();
    bed.until(&slow, DownloadState::Paused, LONG).await;
    assert!(row(&bed, &slow).await.downloaded_bytes > 128 * KIB);
    bed.restart().await;
    bed.until(&next, DownloadState::Completed, LONG).await;
    bed.client
        .resume(&slow, change(None, Some(0)))
        .await
        .unwrap();
    bed.client.resume(&slow, change(None, None)).await.unwrap();
    bed.until(&slow, DownloadState::Completed, LONG).await;
    let file = std::fs::read(bed.files().join("slow.bin")).unwrap();
    assert!(file.len() == SIZE && file.iter().all(|byte| *byte == 7));
}
