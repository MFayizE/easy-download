//! Managed `yt-dlp` and Deno releases, updates, rollback and minimum versions (Phase 7, M7.2).

use std::collections::HashMap;
use std::io::{Cursor, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};

use dm_net::{SecureHttpTransport, TransportConfig};
use dm_postproc::sidecars::{
    ReleaseSource, SidecarError, SidecarKind, SidecarManager, SidecarVariant,
};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

fn sha256(data: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(data)
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn deno_zip(program: &[u8]) -> Vec<u8> {
    let name = SidecarKind::Deno.candidate_exe_names()[0];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(name, zip::write::SimpleFileOptions::default())
        .expect("member");
    zip.write_all(program).expect("program");
    zip.finish().expect("zip").into_inner()
}

/// One release as the stand-in server publishes it. The three parts can contradict each other.
#[derive(Clone)]
struct Published {
    file: Vec<u8>,
    listed: String,
    digest: String,
    /// Promise the whole file but close the connection after half of it.
    broken_off: bool,
}

impl Published {
    fn new(file: Vec<u8>) -> Self {
        Self {
            listed: sha256(&file),
            digest: sha256(&file),
            file,
            broken_off: false,
        }
    }
}

#[derive(Default)]
struct Releases {
    /// By tag; the last one is the latest.
    published: Mutex<Vec<(String, Published)>>,
    requested: Mutex<Vec<String>>,
}

impl Releases {
    fn publish(&self, tag: &str, release: Published) {
        self.published
            .lock()
            .expect("lock")
            .push((tag.to_owned(), release));
    }

    fn answer(&self, path: &str) -> Option<(Vec<u8>, usize)> {
        self.requested.lock().expect("lock").push(path.to_owned());
        let published = self.published.lock().expect("lock").clone();
        let whole = |body: Vec<u8>| {
            let length = body.len();
            Some((body, length))
        };
        if path.starts_with("/repos/") {
            let (tag, release) = match path.split_once("/releases/tags/") {
                Some((_, tag)) => published.iter().find(|(t, _)| t == tag)?,
                None => published.last()?,
            };
            let assets: Vec<String> = [
                "deno-x86_64-pc-windows-msvc.zip",
                "deno-aarch64-pc-windows-msvc.zip",
                "deno-x86_64-apple-darwin.zip",
                "deno-aarch64-apple-darwin.zip",
                "deno-x86_64-unknown-linux-gnu.zip",
                "deno-aarch64-unknown-linux-gnu.zip",
            ]
            .iter()
            .map(|name| {
                format!(
                    r#"{{"name":"{name}","size":{},"digest":"sha256:{}"}}"#,
                    release.file.len(),
                    release.digest
                )
            })
            .collect();
            return whole(
                format!(r#"{{"tag_name":"{tag}","assets":[{}]}}"#, assets.join(",")).into_bytes(),
            );
        }
        let (tag, file) = path
            .strip_prefix("/denoland/deno/releases/download/")?
            .split_once('/')?;
        let (_, release) = published.iter().find(|(t, _)| t == tag)?;
        if let Some(name) = file.strip_suffix(".sha256sum") {
            return whole(format!("{}  {name}\n", release.listed).into_bytes());
        }
        let length = release.file.len();
        let sent = if release.broken_off {
            length / 2
        } else {
            length
        };
        Some((release.file[..sent].to_vec(), length))
    }
}

struct Bed {
    data: tempfile::TempDir,
    releases: Arc<Releases>,
    source: ReleaseSource,
    manager: SidecarManager,
    transport: SecureHttpTransport,
}

impl Bed {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let releases = Arc::new(Releases::default());
        let site = Arc::clone(&releases);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = text.split(' ').nth(1).unwrap_or_default();
                let (head, body) = match site.answer(path) {
                    Some((body, length)) => (
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                        ),
                        body,
                    ),
                    None => (
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned(),
                        Vec::new(),
                    ),
                };
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });
        let data = tempfile::tempdir().expect("data");
        Self {
            manager: SidecarManager::new(data.path().join("sidecars")),
            data,
            releases,
            source: ReleaseSource::local_test_server(&base),
            transport: SecureHttpTransport::new(TransportConfig::default()).expect("transport"),
        }
    }

    async fn install(&self, version: &str) -> Result<String, SidecarError> {
        self.manager
            .install_release(
                &self.transport,
                &self.source,
                SidecarKind::Deno,
                Some(version),
                true,
                CancellationToken::new(),
            )
            .await
            .map(|(_, version)| version)
    }

    fn program(&self) -> Vec<u8> {
        let current = self
            .manager
            .verify_before_exec(SidecarKind::Deno)
            .expect("usable");
        std::fs::read(current.exe_path).expect("program")
    }

    fn files(&self) -> usize {
        fn count(folder: &Path) -> usize {
            std::fs::read_dir(folder).map_or(0, |entries| {
                entries
                    .flatten()
                    .map(|e| {
                        if e.path().is_dir() {
                            count(&e.path())
                        } else {
                            1
                        }
                    })
                    .sum()
            })
        }
        count(&self.data.path().join("sidecars").join("versions"))
    }

    /// Changes the version recorded for one entry, as if an old app had installed it.
    fn pretend_version(&self, slot: &str, kind: &str, version: Option<&str>) {
        let path = self.data.path().join("sidecars/sidecars.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).expect("list")).expect("json");
        json[slot][kind]["version"] = serde_json::json!(version);
        std::fs::write(&path, json.to_string()).expect("list");
    }
}

#[tokio::test]
async fn deno_is_installed_when_both_hash_sources_agree() {
    let bed = Bed::new().await;
    bed.releases
        .publish("v2.9.9", Published::new(deno_zip(b"deno 2.9.9")));
    let refused = bed
        .manager
        .install_release(
            &bed.transport,
            &bed.source,
            SidecarKind::Deno,
            None,
            false,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(refused, Err(SidecarError::LicenseNotAccepted)));
    assert!(bed.releases.requested.lock().expect("lock").is_empty());

    // Without a version the pinned one is installed.
    let (installed, version) = bed
        .manager
        .install_release(
            &bed.transport,
            &bed.source,
            SidecarKind::Deno,
            None,
            true,
            CancellationToken::new(),
        )
        .await
        .expect("install");
    assert_eq!(version, "2.9.9");
    assert_eq!(bed.program(), b"deno 2.9.9");
    assert_eq!(installed.sha256_hex, sha256(b"deno 2.9.9"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&installed.exe_path)
            .expect("program")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

#[tokio::test]
async fn a_disagreement_between_the_hash_sources_installs_nothing() {
    let bed = Bed::new().await;
    let honest = Published::new(deno_zip(b"good"));
    let other = sha256(b"something else");
    bed.releases.publish(
        "v2.9.1",
        Published {
            listed: other.clone(),
            ..honest.clone()
        },
    );
    bed.releases.publish(
        "v2.9.2",
        Published {
            digest: other.clone(),
            ..honest.clone()
        },
    );
    // Both agree with each other, but not with the file.
    bed.releases.publish(
        "v2.9.3",
        Published {
            listed: other.clone(),
            digest: other,
            ..honest
        },
    );
    for version in ["2.9.1", "2.9.2"] {
        let error = bed.install(version).await.expect_err(version);
        assert!(
            matches!(error, SidecarError::HashSourcesDisagree { .. }),
            "{error}"
        );
        let requested = bed.releases.requested.lock().expect("lock").clone();
        assert!(
            !requested
                .iter()
                .any(|path| Path::new(path).extension().is_some_and(|e| e == "zip")),
            "the archive is not even downloaded"
        );
    }
    let error = bed.install("2.9.3").await.expect_err("wrong file");
    assert!(
        matches!(error, SidecarError::ChecksumMismatch { .. }),
        "{error}"
    );
    assert_eq!(bed.files(), 0);
    assert!(matches!(
        bed.manager.verify_before_exec(SidecarKind::Deno),
        Err(SidecarError::NotInstalled(_))
    ));
}

#[tokio::test]
async fn a_failed_update_leaves_the_working_version_alone() {
    let bed = Bed::new().await;
    bed.releases
        .publish("v2.9.9", Published::new(deno_zip(b"works")));
    bed.releases.publish(
        "v2.9.10",
        Published {
            broken_off: true,
            ..Published::new(deno_zip(&vec![9u8; 50_000]))
        },
    );
    // A correct hash does not make a hostile archive acceptable.
    let mut two = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for name in [SidecarKind::Deno.candidate_exe_names()[0], "../../evil"] {
        two.start_file(name, zip::write::SimpleFileOptions::default())
            .expect("member");
    }
    bed.releases.publish(
        "v2.9.11",
        Published::new(two.finish().expect("zip").into_inner()),
    );
    bed.install("2.9.9").await.expect("first install");
    let before = std::fs::read(bed.data.path().join("sidecars/sidecars.json")).expect("list");

    for version in ["2.9.10", "2.9.11"] {
        bed.install(version).await.expect_err(version);
        assert_eq!(bed.program(), b"works");
        let after = std::fs::read(bed.data.path().join("sidecars/sidecars.json")).expect("list");
        assert_eq!(before, after, "{version}");
        assert_eq!(bed.files(), 1, "{version}");
    }
    // What a killed daemon leaves behind is removed at the next start; the rest stays.
    let orphan = bed.data.path().join("sidecars/versions/deno-orphan");
    std::fs::create_dir(&orphan).expect("orphan");
    std::fs::write(orphan.join("deno"), b"half").expect("orphan");
    bed.manager.sweep_unlisted_versions();
    assert!(!orphan.exists());
    assert_eq!(bed.program(), b"works");
}

#[tokio::test]
async fn an_update_can_be_checked_installed_and_rolled_back() {
    let bed = Bed::new().await;
    bed.releases
        .publish("v2.9.9", Published::new(deno_zip(b"old")));
    bed.install("2.9.9").await.expect("install");
    assert!(matches!(
        bed.manager.rollback(SidecarKind::Deno),
        Err(SidecarError::NoPreviousVersion(_))
    ));
    bed.releases
        .publish("v2.9.10", Published::new(deno_zip(b"new")));
    bed.releases.requested.lock().expect("lock").clear();

    let check = bed
        .manager
        .check_update(
            &bed.transport,
            &bed.source,
            SidecarKind::Deno,
            CancellationToken::new(),
        )
        .await
        .expect("check");
    assert_eq!(
        (check.installed.as_deref(), check.latest.as_str()),
        (Some("2.9.9"), "2.9.10")
    );
    assert!(check.update_available);
    assert_eq!(bed.program(), b"old", "checking installs nothing");
    assert_eq!(
        *bed.releases.requested.lock().expect("lock"),
        ["/repos/denoland/deno/releases/latest"]
    );

    bed.install("2.9.10").await.expect("update");
    assert_eq!(bed.program(), b"new");
    assert_eq!(bed.files(), 2, "the previous version is kept");
    bed.manager.rollback(SidecarKind::Deno).expect("rollback");
    assert_eq!(bed.program(), b"old");

    // A previous version below the minimum, or changed on disk, is not returned to.
    bed.pretend_version("previous", "deno", Some("2.8.0"));
    assert!(matches!(
        bed.manager.rollback(SidecarKind::Deno),
        Err(SidecarError::BelowMinimum { .. })
    ));
    bed.pretend_version("previous", "deno", Some("2.9.10"));
    let previous = bed.manager.load_manifest().expect("list").previous[&SidecarKind::Deno]
        .path
        .clone();
    std::fs::write(previous, b"evil").expect("tamper");
    assert!(matches!(
        bed.manager.rollback(SidecarKind::Deno),
        Err(SidecarError::TamperedBinary(..))
    ));
    assert_eq!(bed.program(), b"old");
    assert!(
        bed.manager
            .remove_sidecar(SidecarKind::Deno)
            .expect("remove")
    );
    assert_eq!(bed.files(), 0);
}

#[tokio::test]
async fn versions_below_the_minimum_are_neither_installed_nor_started() {
    let bed = Bed::new().await;
    let error = bed.install("2.8.0").await.expect_err("too old");
    assert!(
        error.to_string().contains("2.8.1") && error.to_string().contains("update"),
        "{error}"
    );
    assert!(bed.releases.requested.lock().expect("lock").is_empty());

    let program = bed.data.path().join("tool");
    std::fs::write(&program, b"program").expect("program");
    for (kind, refused, accepted) in [
        (SidecarKind::YtDlp, "2026.07.03", "2026.07.04"),
        (SidecarKind::Deno, "2.8.0", "2.8.1"),
        (SidecarKind::Node, "21.99.0", "22.0.0"),
    ] {
        let pin = |version: Option<&str>| {
            bed.manager
                .approve_system_path(
                    kind,
                    &program,
                    SidecarVariant::Upstream,
                    version.map(str::to_owned),
                )
                .expect("pin");
            bed.manager.verify_before_exec(kind)
        };
        assert!(matches!(
            pin(Some(refused)),
            Err(SidecarError::BelowMinimum { .. })
        ));
        assert!(matches!(pin(None), Err(SidecarError::UnknownVersion(_))));
        assert!(pin(Some(accepted)).is_ok(), "{accepted}");
    }
}

#[tokio::test]
async fn node_has_no_managed_install() {
    let bed = Bed::new().await;
    assert!(!SidecarKind::Node.has_managed_install());
    let error = bed
        .manager
        .install_release(
            &bed.transport,
            &bed.source,
            SidecarKind::Node,
            None,
            true,
            CancellationToken::new(),
        )
        .await
        .expect_err("node");
    assert!(matches!(error, SidecarError::NoManagedInstall(_)));
    assert!(bed.releases.requested.lock().expect("lock").is_empty());
}

#[test]
fn deno_is_preferred_and_a_changed_runtime_is_an_error() {
    let data = tempfile::tempdir().expect("data");
    let manager = SidecarManager::new(data.path().join("sidecars"));
    assert!(manager.verify_js_runtime().expect("none").is_none());
    let mut programs = HashMap::new();
    for (kind, version) in [(SidecarKind::Node, "22.1.0"), (SidecarKind::Deno, "2.9.9")] {
        let program = data.path().join(kind.as_str());
        std::fs::write(&program, kind.as_str()).expect("program");
        manager
            .approve_system_path(
                kind,
                &program,
                SidecarVariant::Upstream,
                Some(version.to_owned()),
            )
            .expect("approve");
        programs.insert(kind, program);
        let chosen = manager.verify_js_runtime().expect("runtime").expect("one");
        assert_eq!(chosen.kind, kind, "Node alone, then Deno");
    }

    // A package manager replaces Deno: nothing runs until the new file is approved.
    std::fs::write(&programs[&SidecarKind::Deno], b"deno, next version").expect("replace");
    assert!(matches!(
        manager.verify_js_runtime(),
        Err(SidecarError::TamperedBinary(SidecarKind::Deno, _))
    ));
    manager
        .approve_system_path(
            SidecarKind::Deno,
            &programs[&SidecarKind::Deno],
            SidecarVariant::Upstream,
            Some("2.9.10".to_owned()),
        )
        .expect("approve again");
    assert!(manager.verify_js_runtime().expect("runtime").is_some());
}
