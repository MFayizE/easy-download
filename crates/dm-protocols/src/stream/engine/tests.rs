//! The whole engine against a local `HTTP` server.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Mutex;

use bytes::Bytes;
use dm_core::error::NetError;
use dm_core::traits::{BoxFuture, DnsResolver};
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_protocol::Redacted;
use dm_protocol::v1::{Http3Mode, ProxyScheme, ProxySpec};
use http::{HeaderMap, Request, Response};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use shiguredo_mp4::TrackKind;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::stream::aes::tests::encrypt;
use crate::stream::guard::tests::{bx, init_with};
use crate::stream::muxer::tests::{Got, fragmented, packed_audio, read_back};
use crate::stream::muxer::{plan_layout, write_layout};
use crate::stream::ts::tests::sample_stream;

#[derive(Clone)]
enum Answer {
    Body(Vec<u8>),
    Status(u16),
    Redirect(String),
}

#[derive(Default)]
struct Shared {
    routes: Mutex<HashMap<String, Answer>>,
    log: Mutex<Vec<(String, HeaderMap)>>,
}

struct Server {
    address: SocketAddr,
    shared: Arc<Shared>,
}

fn respond(shared: &Shared, request: &Request<Incoming>) -> Response<Full<Bytes>> {
    let path = request.uri().path().to_owned();
    shared
        .log
        .lock()
        .expect("log")
        .push((path.clone(), request.headers().clone()));
    let answer = shared.routes.lock().expect("routes").get(&path).cloned();
    let range = request
        .headers()
        .get(http::header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes=")?.split_once('-'))
        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
    let builder = Response::builder();
    let (builder, body) = match (answer, range) {
        (Some(Answer::Body(body)), Some((first, last))) if last < body.len() => (
            builder.status(206).header(
                http::header::CONTENT_RANGE,
                format!("bytes {first}-{last}/{}", body.len()),
            ),
            body[first..=last].to_vec(),
        ),
        (Some(Answer::Body(body)), _) => (builder.status(200), body),
        (Some(Answer::Status(status)), _) => (builder.status(status), Vec::new()),
        (Some(Answer::Redirect(to)), _) => (
            builder.status(302).header(http::header::LOCATION, to),
            Vec::new(),
        ),
        (None, _) => (builder.status(404), Vec::new()),
    };
    builder
        .body(Full::new(Bytes::from(body)))
        .expect("response")
}

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let shared = Arc::new(Shared::default());
        let serving = Arc::clone(&shared);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let shared = Arc::clone(&serving);
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<Incoming>| {
                        let response = respond(&shared, &request);
                        async move { Ok::<_, Infallible>(response) }
                    });
                    let _ = Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Self { address, shared }
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://{}{path}", self.address)).expect("url")
    }

    fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.answer(path, Answer::Body(body.into()));
    }

    fn answer(&self, path: &str, answer: Answer) {
        self.shared
            .routes
            .lock()
            .expect("routes")
            .insert(path.to_owned(), answer);
    }

    fn requests(&self, path: &str) -> Vec<HeaderMap> {
        let log = self.shared.log.lock().expect("log");
        log.iter()
            .filter(|(p, _)| p == path)
            .map(|(_, h)| h.clone())
            .collect()
    }
}

#[derive(Default)]
struct Ledger(Mutex<HashSet<(usize, usize)>>);

impl SegmentLedger for Ledger {
    fn completed(&self) -> BoxFuture<'_, Result<HashSet<(usize, usize)>, StreamError>> {
        let done = self.0.lock().expect("ledger").clone();
        Box::pin(async move { Ok(done) })
    }

    fn record(
        &self,
        track: usize,
        segment: usize,
        _bytes: u64,
    ) -> BoxFuture<'_, Result<(), StreamError>> {
        self.0.lock().expect("ledger").insert((track, segment));
        Box::pin(async { Ok(()) })
    }
}

fn context(origin: &Url) -> RequestContext {
    let headers = [("Cookie", "session=origin-only")]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), Redacted::new(v.to_owned())))
        .collect();
    RequestContext {
        transport: Arc::new(
            SecureHttpTransport::new(TransportConfig::default()).expect("transport"),
        ),
        origin: origin.clone(),
        headers,
        referrer: None,
        proxy: None,
        allow_private_network: true,
        http3_mode: Http3Mode::Disabled,
        cancel: CancellationToken::new(),
        screen: None,
        meter: Arc::default(),
    }
}

struct Saved {
    samples: Vec<Got>,
    staging: tempfile::TempDir,
}

impl Saved {
    fn count(&self, kind: TrackKind) -> usize {
        self.samples.iter().filter(|s| s.kind == kind).count()
    }

    /// Where the track of `kind` ends, in milliseconds.
    fn end_ms(&self, kind: TrackKind) -> u64 {
        self.samples
            .iter()
            .filter(|s| s.kind == kind)
            .map(|s| (s.time + u64::from(s.duration)) * 1000 / u64::from(s.timescale))
            .max()
            .unwrap_or(0)
    }
}

async fn save_into(
    context: &RequestContext,
    url: &Url,
    staging: &Path,
    ledger: Arc<Ledger>,
) -> Result<Vec<u8>, StreamError> {
    let plan = plan(context, url, Selection::default()).await?;
    let inputs = download(context, &plan, staging, 1, ledger, &|_| {}).await?;
    let cancel = CancellationToken::new();
    let layout = plan_layout(&inputs, &cancel)?;
    let mut out = Vec::new();
    write_layout(&inputs, &layout, &mut out, &mut |_, _| {}, &cancel)?;
    Ok(out)
}

async fn save(context: &RequestContext, url: &Url) -> Result<Saved, StreamError> {
    let staging = tempfile::tempdir().expect("staging");
    let out = save_into(context, url, staging.path(), Arc::default()).await?;
    Ok(Saved {
        samples: read_back(&out),
        staging,
    })
}

fn folder_contains(folder: &Path, needle: &[u8]) -> bool {
    std::fs::read_dir(folder).expect("staging").any(|entry| {
        let data = std::fs::read(entry.expect("entry").path()).expect("file");
        data.windows(needle.len()).any(|w| w == needle)
    })
}

const KEY_ONE: [u8; 16] = *b"KEYMARKER-000001";
const KEY_TWO: [u8; 16] = *b"KEYMARKER-000002";

/// A master playlist whose best variant has separate packed audio and encrypted video that
/// changes its key part-way; the last segment lives on a second origin.
async fn encrypted_site() -> (Server, Server) {
    let site = Server::start().await;
    let other = Server::start().await;
    site.put(
        "/master.m3u8",
        "#EXTM3U\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"English\",LANGUAGE=\"en\",DEFAULT=YES,URI=\"a/index.m3u8\"\n\
         #EXT-X-STREAM-INF:BANDWIDTH=100000,CODECS=\"avc1.42c00a,mp4a.40.2\",AUDIO=\"a\"\nlow/index.m3u8\n\
         #EXT-X-STREAM-INF:BANDWIDTH=200000,CODECS=\"avc1.42c00a,mp4a.40.2\",AUDIO=\"a\"\nv/index.m3u8\n",
    );
    let last = other.url("/s2.ts");
    site.put(
        "/v/index.m3u8",
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:7\n\
             #EXT-X-KEY:METHOD=AES-128,URI=\"one.key\",IV=0x000102030405060708090a0b0c0d0e0f\n\
             #EXTINF:0.333,\ns0.ts\n#EXTINF:0.333,\ns1.ts\n\
             #EXT-X-KEY:METHOD=AES-128,URI=\"two.key\"\n\
             #EXTINF:0.333,\n{last}\n#EXT-X-ENDLIST\n"
        ),
    );
    site.put("/v/one.key", KEY_ONE);
    site.put("/v/two.key", KEY_TWO);
    let iv: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    for (i, server, path) in [(0, &site, "/v/s0.ts"), (1, &site, "/v/s1.ts")] {
        server.put(
            path,
            encrypt(KEY_ONE, iv, &sample_stream(90_000 + i * 30_000, 10)),
        );
    }
    // Without an IV the media sequence number is used: 7 + 2.
    other.put(
        "/s2.ts",
        encrypt(KEY_TWO, 9u128.to_be_bytes(), &sample_stream(150_000, 10)),
    );
    site.put(
        "/a/index.m3u8",
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:0.5,\n0.aac\n#EXTINF:0.5,\n1.aac\n#EXT-X-ENDLIST\n",
    );
    site.put("/a/0.aac", packed_audio(96_000, 23));
    // 23 frames of 1,024 samples at 48 kHz are 44,160 ticks of 90 kHz.
    site.put("/a/1.aac", packed_audio(96_000 + 44_160, 23));
    (site, other)
}

#[tokio::test]
async fn encrypted_stream_with_separate_audio_is_saved() {
    let (site, other) = encrypted_site().await;
    let url = site.url("/master.m3u8");
    let context = context(&url);

    let inspection = inspect(&context, &url).await.expect("inspect");
    assert_eq!(inspection.kind, Kind::Hls);
    assert_eq!(inspection.variants.len(), 2);
    assert_eq!(inspection.audio[0].name, "English");
    assert_eq!(inspection.duration_ms, 1000);
    assert_eq!(inspection.estimated_bytes, Some(25_000));

    let saved = save(&context, &url).await.expect("save");
    assert_eq!(saved.count(TrackKind::Video), 30);
    assert_eq!(saved.count(TrackKind::Audio), 46);
    // Each track ends where it does in the source, within 40 ms: the picture after 30 frames
    // of 3,000 ticks, the sound 6,000 ticks later plus 46 frames of 1,024 samples at 48 kHz.
    assert!(saved.end_ms(TrackKind::Video).abs_diff(1000) <= 40);
    assert!(saved.end_ms(TrackKind::Audio).abs_diff(1048) <= 40);
    assert_eq!(site.requests("/low/index.m3u8").len(), 0);

    // Credentials go to the submitted origin only.
    let has_cookie = |requests: Vec<HeaderMap>| {
        assert_ne!(requests.len(), 0);
        requests
            .iter()
            .any(|h| h.contains_key(http::header::COOKIE))
    };
    assert!(has_cookie(site.requests("/v/s0.ts")));
    assert!(has_cookie(site.requests("/v/one.key")));
    assert!(!has_cookie(other.requests("/s2.ts")));

    // Keys stay in memory.
    for key in [KEY_ONE, KEY_TWO] {
        assert!(!folder_contains(saved.staging.path(), &key));
    }
    assert!(!folder_contains(saved.staging.path(), b"KEYMARKER"));
}

#[tokio::test]
async fn an_interrupted_download_requests_only_missing_segments() {
    let (site, other) = encrypted_site().await;
    let url = site.url("/master.m3u8");
    let context = context(&url);
    let staging = tempfile::tempdir().expect("staging");
    let ledger = Arc::new(Ledger::default());

    let kept = other.shared.routes.lock().expect("routes")["/s2.ts"].clone();
    other.answer("/s2.ts", Answer::Status(404));
    let failed = save_into(&context, &url, staging.path(), Arc::clone(&ledger)).await;
    assert!(matches!(
        failed,
        Err(StreamError::Net(NetError::HttpStatus { status: 404 }))
    ));
    assert_eq!(
        ledger.completed().await.expect("ledger"),
        [(0, 0), (0, 1)].into()
    );

    other.answer("/s2.ts", kept);
    let out = save_into(&context, &url, staging.path(), ledger)
        .await
        .expect("resume");
    assert_eq!(read_back(&out).len(), 76);
    assert_eq!(site.requests("/v/s0.ts").len(), 1);
    assert_eq!(site.requests("/v/s1.ts").len(), 1);
}

/// One file holding the init section, a `sidx` and three fragments, with the index range.
fn single_file() -> (Vec<u8>, usize, usize) {
    let (init, segments) = fragmented(3);
    let mut index = vec![0, 0, 0, 0, 0, 0, 0, 1];
    for value in [30_000u32, 0, 0] {
        index.extend(value.to_be_bytes());
    }
    index.extend([0, 0, 0, 3]);
    for segment in &segments {
        for value in [
            u32::try_from(segment.len()).expect("size"),
            3000,
            0x9000_0000,
        ] {
            index.extend(value.to_be_bytes());
        }
    }
    let sidx = bx(b"sidx", &index);
    let (init_length, index_length) = (init.len(), sidx.len());
    let file = [init, sidx, segments.concat()].concat();
    (file, init_length, index_length)
}

#[tokio::test]
async fn byte_ranges_of_one_file_work_for_dash_and_hls() {
    let site = Server::start().await;
    let (file, init, index) = single_file();
    let media_start = init + index;
    site.put("/v.mp4", file.clone());
    let index_end = media_start - 1;
    site.put(
        "/m.mpd",
        format!(
            r#"<MPD type="static" mediaPresentationDuration="PT0.3S"><Period>
            <AdaptationSet mimeType="video/mp4"><Representation id="v" bandwidth="1000" codecs="avc1.42c00a">
            <BaseURL>v.mp4</BaseURL>
            <SegmentBase indexRange="{init}-{index_end}"><Initialization range="0-{}"/></SegmentBase>
            </Representation></AdaptationSet></Period></MPD>"#,
            init - 1
        ),
    );
    let url = site.url("/m.mpd");
    let saved = save(&context(&url), &url).await.expect("dash");
    assert_eq!(saved.count(TrackKind::Video), 9);
    let ranges: Vec<String> = site
        .requests("/v.mp4")
        .iter()
        .filter_map(|h| Some(h.get(http::header::RANGE)?.to_str().ok()?.to_owned()))
        .collect();
    assert_eq!(
        ranges.len(),
        5,
        "index, init and three segments: {ranges:?}"
    );
    assert_eq!(ranges[0], format!("bytes={init}-{index_end}"));
    assert_eq!(ranges[1], format!("bytes=0-{}", init - 1));

    let length = (file.len() - media_start) / 3;
    site.put(
        "/i.m3u8",
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MAP:URI=\"v.mp4\",BYTERANGE=\"{init}@0\"\n\
             #EXT-X-BYTERANGE:{length}@{media_start}\n#EXTINF:0.1,\nv.mp4\n\
             #EXT-X-BYTERANGE:{length}\n#EXTINF:0.1,\nv.mp4\n\
             #EXT-X-BYTERANGE:{length}\n#EXTINF:0.1,\nv.mp4\n#EXT-X-ENDLIST\n"
        ),
    );
    let url = site.url("/i.m3u8");
    let saved = save(&context(&url), &url).await.expect("hls");
    assert_eq!(saved.count(TrackKind::Video), 9);
    assert_eq!(
        saved
            .samples
            .iter()
            .map(|s| u64::from(s.duration))
            .sum::<u64>(),
        9000
    );
    assert!(
        saved
            .samples
            .iter()
            .all(|s| s.timescale == 30_000 && s.data.len() == 6)
    );
    assert!(saved.samples.windows(2).all(|w| w[0].time < w[1].time));
}

#[tokio::test]
async fn protection_hidden_in_the_init_section_stops_before_any_media() {
    let site = Server::start().await;
    site.put(
        "/i.m3u8",
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:1,\ns.m4s\n#EXT-X-ENDLIST\n",
    );
    site.put("/init.mp4", init_with(b"encv"));
    let url = site.url("/i.m3u8");
    assert!(matches!(
        save(&context(&url), &url).await,
        Err(StreamError::Drm(_))
    ));
    assert_eq!(site.requests("/s.m4s").len(), 0);
}

#[tokio::test]
async fn a_key_of_the_wrong_length_fails_without_showing_it() {
    let site = Server::start().await;
    site.put(
        "/i.m3u8",
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\ns.ts\n#EXT-X-ENDLIST\n",
    );
    site.put("/k", "SECRETSECRETSECRETSECRET");
    let url = site.url("/i.m3u8");
    let error = save(&context(&url), &url)
        .await
        .map(|_| ())
        .expect_err("refused");
    assert!(matches!(error, StreamError::Key(_)));
    assert!(!format!("{error} {error:?}").contains("SECRET"));
    assert_eq!(site.requests("/s.ts").len(), 0);
}

/// Behind a proxy the playlist has a public name, so private addresses inside it must be refused
/// by the same rule as anywhere else.
#[tokio::test]
async fn internal_addresses_are_refused_for_every_kind_of_url() {
    let site = Server::start().await;
    let head = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n";
    let tail = "#EXT-X-ENDLIST\n";
    let cases = [
        "#EXTINF:1,\nhttp://169.254.169.254/s.ts\n".to_owned(),
        "#EXTINF:1,\nhttp://10.0.0.1/s.ts\n".to_owned(),
        "#EXT-X-KEY:METHOD=AES-128,URI=\"http://192.168.1.1/k\"\n#EXTINF:1,\ns.ts\n".to_owned(),
        "#EXT-X-MAP:URI=\"http://127.0.0.1:1/init.mp4\"\n#EXTINF:1,\ns.m4s\n".to_owned(),
        "#EXTINF:1,\nredirected.ts\n".to_owned(),
        "#EXT-X-KEY:METHOD=AES-128,URI=\"redirected.key\"\n#EXTINF:1,\ns.ts\n".to_owned(),
        "#EXT-X-MAP:URI=\"redirected.mp4\"\n#EXTINF:1,\ns.m4s\n".to_owned(),
    ];
    for path in [
        "/redirected.ts",
        "/redirected.key",
        "/redirected.mp4",
        "/redirected.m3u8",
    ] {
        site.answer(
            path,
            Answer::Redirect("http://169.254.169.254/latest".to_owned()),
        );
    }
    for (i, body) in cases.iter().enumerate() {
        site.put(&format!("/{i}.m3u8"), format!("{head}{body}{tail}"));
        let url = Url::parse(&format!("http://media.example/{i}.m3u8")).expect("url");
        let mut context = context(&url);
        context.allow_private_network = false;
        context.proxy = Some(ProxySpec {
            scheme: ProxyScheme::Http,
            host: "127.0.0.1".to_owned(),
            port: site.address.port(),
            username: None,
            password: None,
        });
        let result = save(&context, &url).await.map(|_| ());
        assert!(
            matches!(result, Err(StreamError::Net(NetError::SsrfBlocked(_)))),
            "case {i}: {result:?}"
        );
        // An address that the playlist names itself is refused by the inspection already.
        if !body.contains("redirected") {
            let result = inspect(&context, &url).await;
            assert!(
                matches!(result, Err(StreamError::Net(NetError::SsrfBlocked(_)))),
                "case {i}: {result:?}"
            );
        }
    }
    // The playlist itself answering with a redirect to an internal address.
    let url = Url::parse("http://media.example/redirected.m3u8").expect("url");
    let mut redirected = context(&url);
    redirected.allow_private_network = false;
    redirected.proxy = Some(ProxySpec {
        scheme: ProxyScheme::Http,
        host: "127.0.0.1".to_owned(),
        port: site.address.port(),
        username: None,
        password: None,
    });
    assert!(matches!(
        plan(&redirected, &url, Selection::default()).await,
        Err(StreamError::Net(NetError::SsrfBlocked(_)))
    ));
    let playlist = site.url("/0.m3u8");
    let mut context = context(&playlist);
    context.allow_private_network = false;
    assert!(matches!(
        plan(&context, &playlist, Selection::default()).await,
        Err(StreamError::Net(NetError::SsrfBlocked(_)))
    ));
}

/// A public name whose address is internal: the check is made on the address that is dialled.
struct Rebinding(SocketAddr);

impl DnsResolver for Rebinding {
    fn resolve<'a>(
        &'a self,
        _host: &'a str,
        _port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>> {
        Box::pin(async move { Ok(vec![self.0]) })
    }
}

#[tokio::test]
async fn a_name_that_resolves_to_an_internal_address_is_not_dialled() {
    let site = Server::start().await;
    let url = Url::parse(&format!(
        "http://media.example:{}/i.m3u8",
        site.address.port()
    ))
    .expect("url");
    let mut context = context(&url);
    context.allow_private_network = false;
    context.transport = Arc::new(
        SecureHttpTransport::with_resolver(
            Arc::new(Rebinding(site.address)),
            TransportConfig::default(),
        )
        .expect("transport"),
    );
    assert!(matches!(
        plan(&context, &url, Selection::default()).await,
        Err(StreamError::Net(NetError::SsrfBlocked(_)))
    ));
    assert_eq!(site.requests("/i.m3u8").len(), 0);
}

#[tokio::test]
async fn the_screen_sees_every_playlist_and_can_stop_the_job() {
    let (site, _other) = encrypted_site().await;
    let url = site.url("/master.m3u8");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let mut context = context(&url);
    context.screen = Some(Arc::new(move |body: &[u8], url: &Url| {
        log.lock().expect("log").push(url.path().to_owned());
        if body.windows(10).any(|w| w == b"#EXT-X-KEY") {
            return Err(StreamError::Drm("screened"));
        }
        Ok(())
    }));

    let refused = plan(&context, &url, Selection::default()).await;

    assert!(matches!(refused, Err(StreamError::Drm("screened"))));
    assert_eq!(
        *seen.lock().expect("log"),
        ["/master.m3u8", "/v/index.m3u8"]
    );
    assert_eq!(site.requests("/v/one.key").len(), 0);
}
