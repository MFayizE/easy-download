//! Sites that ask for a name and a password, and the proxy from the settings.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dm_protocol::v1::{
    DownloadDetail, DownloadState, EnqueueRequest, NetworkSettingsDto, ProxyScheme,
    ProxySettingsDto, ResumeRequest, VaultWriteRequest,
};
use dm_protocol::{ErrorCode, Redacted};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::line::ftp_server;
use crate::support::Bed;

const LONG: Duration = Duration::from_secs(60);
const SIZE: usize = 3 * 1024 * 1024;

fn content() -> Vec<u8> {
    (0..SIZE)
        .map(|at| u8::try_from(at / 7 % 251).unwrap())
        .collect()
}

fn secret(value: &str, label: Option<&str>) -> VaultWriteRequest {
    VaultWriteRequest {
        secret: Redacted::new(value.to_owned()),
        label: label.map(str::to_owned),
    }
}

fn request(bed: &Bed, url: &str, own_network: bool) -> EnqueueRequest {
    serde_json::from_value(serde_json::json!({
        "url": url,
        "dest_dir": bed.files().to_string_lossy(),
        "max_conns": 4,
        "allow_private_network": own_network,
        "allow_plaintext_ftp": true,
    }))
    .unwrap()
}

async fn detail(bed: &Bed, id: &str) -> DownloadDetail {
    bed.client.get_download(id).await.unwrap()
}

async fn go_on(bed: &Bed, id: &str) {
    let resume: ResumeRequest = serde_json::from_str("{}").unwrap();
    bed.client.resume(id, resume).await.unwrap();
}

/// A web server with one file. `login` is `name:password`, asked for with Digest and SHA-256.
async fn web(login: Option<&'static str>, heads: Arc<Mutex<Vec<String>>>) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let content = Arc::new(content());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (content, heads) = (Arc::clone(&content), Arc::clone(&heads));
            tokio::spawn(async move {
                loop {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let Ok(byte) = stream.read_u8().await else {
                            return;
                        };
                        head.push(byte);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let answer = answer(&head, login, &content);
                    heads.lock().unwrap().push(head);
                    if stream.write_all(&answer).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    address
}

fn answer(head: &str, login: Option<&str>, content: &[u8]) -> Vec<u8> {
    let header = |name: &str| head.lines().find_map(|line| line.strip_prefix(name));
    let first: Vec<&str> = head.lines().next().unwrap().split(' ').collect();
    if let Some(login) = login {
        let sent = header("authorization: Digest ").unwrap_or_default();
        let part = |name: &str| {
            let value = sent.split(", ").find_map(|part| part.strip_prefix(name));
            value.unwrap_or_default().trim_matches('"').to_owned()
        };
        let hex = |text: String| dm_storage::encode_hex_lower(&Sha256::digest(text));
        let (name, password) = login.split_once(':').unwrap();
        let who = hex(format!("{name}:files:{password}"));
        let what = hex(format!("{}:{}", first[0], first[1]));
        let (count, own) = (part("nc="), part("cnonce="));
        let right = hex(format!("{who}:once:{count}:{own}:auth:{what}"));
        if sent.is_empty() || part("response=") != right || part("username=") != name {
            return b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nWWW-Authenticate: \
                Digest realm=\"files\", nonce=\"once\", qop=\"auth\", algorithm=SHA-256\r\n\r\n"
                .to_vec();
        }
    }
    let range = header("range: bytes=").map(|range| {
        let (from, to) = range.split_once('-').unwrap();
        let to = to.parse().unwrap_or(SIZE - 1).min(SIZE - 1);
        (from.parse::<usize>().unwrap(), to)
    });
    let (status, (from, to)) = match range {
        Some(range) => ("206 Partial Content", range),
        None => ("200 OK", (0, SIZE - 1)),
    };
    let mut answer = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{SIZE}\r\n\
         Accept-Ranges: bytes\r\nETag: \"one\"\r\n\r\n",
        to - from + 1
    )
    .into_bytes();
    if first[0] != "HEAD" {
        answer.extend_from_slice(&content[from..=to]);
    }
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_site_with_a_login_waits_for_it_and_then_loads_every_part() {
    let bed = Bed::new().await;
    let heads = Arc::<Mutex<Vec<String>>>::default();
    let server = web(Some("me:secret:word"), Arc::clone(&heads)).await;
    let site = format!("http://{server}");
    let url = format!("{site}/film.bin?a=b");

    let id = bed.client.enqueue(&request(&bed, &url, true)).await;
    let id = id.unwrap().id;
    bed.until(&id, DownloadState::Failed, LONG).await;
    let failed = detail(&bed, &id).await;
    assert_eq!(failed.summary.error_code, Some(ErrorCode::Unauthorized));
    let message = failed.error_message.unwrap();
    assert!(
        message.starts_with(&format!("{site} asks for a name")),
        "{message}"
    );

    // Not a login, and not a site.
    for (value, label) in [
        ("only-a-name", Some(url.as_str())),
        ("me:secret", Some("not a site")),
        ("me:secret", None),
    ] {
        let login = secret(value, label);
        let refused = bed.client.vault_set("site_login", &login).await;
        assert!(refused.is_err(), "{label:?}");
    }
    let wrong = secret("me:guess", Some(&url));
    bed.client.vault_set("site_login", &wrong).await.unwrap();
    go_on(&bed, &id).await;
    // It still shows the first failure until the new try starts.
    let tried = |heads: &[String]| heads.iter().any(|head| head.contains("authorization: "));
    while !tried(&heads.lock().unwrap()) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    bed.until(&id, DownloadState::Failed, LONG).await;

    let right = secret("me:secret:word", Some(&url));
    bed.client.vault_set("site_login", &right).await.unwrap();
    let known = bed.client.get_postproc_settings().await.unwrap();
    assert_eq!(known.vault_configured.site_logins, [site.as_str()]);
    heads.lock().unwrap().clear();
    go_on(&bed, &id).await;
    bed.until(&id, DownloadState::Completed, LONG).await;
    let file = std::fs::read(bed.files().join("film.bin")).unwrap();
    assert!(file == content());

    let heads = std::mem::take(&mut *heads.lock().unwrap());
    let bare = heads
        .iter()
        .filter(|head| !head.contains("authorization: "))
        .count();
    assert_eq!(bare, 1, "the site was asked once");
    assert!(heads.len() > 3, "{} requests", heads.len());
    for head in heads {
        assert!(!head.contains("secret") && !head.contains("Basic"));
    }

    let remove = bed.client.vault_delete("site_login", Some(&site));
    remove.await.unwrap();
    let known = bed.client.get_postproc_settings().await.unwrap();
    assert_eq!(known.vault_configured.site_logins.len(), 0);
    let id = bed.client.enqueue(&request(&bed, &url, true)).await;
    bed.until(&id.unwrap().id, DownloadState::Failed, LONG)
        .await;
}

/// A SOCKS5 proxy without a login. `files.example` is `web` on port 80 and `ftp` on port 21; any
/// other port is one of the FTP server's.
async fn socks(web: SocketAddr, ftp: SocketAddr, asked: Arc<AtomicUsize>) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let serve = async move |mut client: TcpStream| -> std::io::Result<()> {
        let mut start = [0; 2];
        client.read_exact(&mut start).await?;
        client
            .read_exact(&mut vec![0; usize::from(start[1])])
            .await?;
        client.write_all(&[5, 0]).await?;
        let mut ask = [0; 5];
        client.read_exact(&mut ask).await?;
        assert_eq!(ask[3], 3, "the proxy gets the name");
        let mut name = vec![0; usize::from(ask[4])];
        client.read_exact(&mut name).await?;
        assert_eq!(name, b"files.example");
        let to = match client.read_u16().await? {
            80 => web,
            21 => ftp,
            port => (Ipv4Addr::LOCALHOST, port).into(),
        };
        client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        let mut server = TcpStream::connect(to).await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
        Ok(())
    };
    let serve = Arc::new(serve);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            asked.fetch_add(1, Ordering::SeqCst);
            let serve = Arc::clone(&serve);
            tokio::spawn(async move {
                let _ = serve(client).await;
            });
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_of_every_kind_go_through_the_proxy_also_after_a_restart() {
    let mut bed = Bed::new().await;
    let heads = Arc::<Mutex<Vec<String>>>::default();
    let web = web(None, Arc::clone(&heads)).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let proxy = socks(web, ftp_server(SIZE).await, Arc::clone(&asked)).await;
    let settings = |host: &str, port: u16| NetworkSettingsDto {
        proxy: Some(ProxySettingsDto {
            scheme: ProxyScheme::Socks5h,
            host: host.to_owned(),
            port,
            username: None,
        }),
        ..NetworkSettingsDto::default()
    };
    for (host, port) in [("", 1080), ("a b", 1080), ("localhost", 0)] {
        let refused = settings(host, port);
        assert!(bed.client.update_network_settings(&refused).await.is_err());
    }
    let used = settings(" 127.0.0.1 ", proxy.port());
    bed.client.update_network_settings(&used).await.unwrap();
    bed.restart().await;
    let saved = bed.client.get_network_settings().await.unwrap();
    assert_eq!(saved.proxy.unwrap().host, "127.0.0.1");

    for url in [
        "http://files.example/web.bin",
        "ftp://files.example/ftp.bin",
    ] {
        let id = bed.client.enqueue(&request(&bed, url, false)).await;
        bed.until(&id.unwrap().id, DownloadState::Completed, LONG)
            .await;
    }
    let file = std::fs::read(bed.files().join("web.bin")).unwrap();
    assert!(file == content());
    let file = std::fs::read(bed.files().join("ftp.bin")).unwrap();
    assert_eq!(file.len(), SIZE);
    // One for the commands of FTP, one for its file, and the ones of the web server.
    assert!(asked.load(Ordering::SeqCst) >= 3);

    // The own network is not behind it.
    asked.store(0, Ordering::SeqCst);
    let near = request(&bed, &format!("http://{web}/near.bin"), true);
    let id = bed.client.enqueue(&near).await.unwrap().id;
    bed.until(&id, DownloadState::Completed, LONG).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_proxy_downloads_wait_and_nothing_goes_past_it() {
    let bed = Bed::new().await;
    let gone = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = gone.local_addr().unwrap().port();
    drop(gone);
    let settings = NetworkSettingsDto {
        proxy: Some(ProxySettingsDto {
            scheme: ProxyScheme::Http,
            host: "localhost".to_owned(),
            port,
            username: Some("me".to_owned()),
        }),
        ..NetworkSettingsDto::default()
    };
    bed.client.update_network_settings(&settings).await.unwrap();
    let password = secret("proxy-word", None);
    let set = bed.client.vault_set("proxy_password", &password);
    set.await.unwrap();
    let known = bed.client.get_postproc_settings().await.unwrap();
    assert!(known.vault_configured.proxy_password);
    let shown = serde_json::to_string(&bed.client.get_network_settings().await.unwrap());
    assert!(!shown.unwrap().contains("proxy-word"));

    for url in ["http://files.example/a.bin", "ftp://files.example/b.bin"] {
        let id = bed.client.enqueue(&request(&bed, url, false)).await;
        let id = id.unwrap().id;
        let started = std::time::Instant::now();
        let waiting = loop {
            let now = detail(&bed, &id).await;
            if now.summary.state == DownloadState::Queued && now.error_message.is_some() {
                break now;
            }
            assert!(started.elapsed() < LONG, "{now:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let message = waiting.error_message.unwrap();
        assert!(message.contains("the proxy localhost:"), "{message}");
        assert!(message.contains("tries again by itself"), "{message}");
    }
}
