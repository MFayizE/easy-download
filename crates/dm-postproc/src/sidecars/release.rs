//! Official `yt-dlp` and Deno releases: which file belongs to this system, and its SHA-256 from
//! two places, the checksum file of the release and the digest GitHub computed at upload.

use dm_net::SecureHttpTransport;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use super::build::PinnedBuild;
use super::version::ToolVersion;
use super::{
    Installing, SidecarError, SidecarKind, fetch_bounded, fetch_reported,
    parse_sha256_sum_for_asset,
};

/// Deno release installed when the user has not asked for another one.
pub const INITIAL_DENO_VERSION: &str = "2.9.9";

/// Where the releases of Downdeck itself are.
const OWN_REPOSITORY: &str = "MFayizE/downdeck";
const MAX_METADATA_BYTES: usize = 4 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 1024 * 1024;
/// Largest release file that is downloaded.
pub(super) const MAX_ASSET_BYTES: usize = 128 * 1024 * 1024;

/// Where releases are read from.
#[derive(Debug, Clone)]
pub struct ReleaseSource {
    pub(super) api: String,
    pub(super) downloads: String,
    pub(super) allow_private_network: bool,
    /// The build of `FFmpeg` for this system, if there is one.
    pub(super) ffmpeg: Option<PinnedBuild>,
}

impl ReleaseSource {
    /// GitHub, over HTTPS, never through a private address.
    #[must_use]
    pub fn github() -> Self {
        Self {
            api: "https://api.github.com".to_owned(),
            downloads: "https://github.com".to_owned(),
            allow_private_network: false,
            ffmpeg: PinnedBuild::for_this_system(),
        }
    }

    /// A stand-in server on the loopback address, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn local_test_server(base: &str) -> Self {
        Self {
            api: base.to_owned(),
            downloads: base.to_owned(),
            allow_private_network: true,
            ffmpeg: None,
        }
    }

    /// Gives the stand-in server a build of `FFmpeg` with this name and hash.
    #[doc(hidden)]
    #[must_use]
    pub fn with_test_build(mut self, name: &str, version: &str, sha256: &str) -> Self {
        self.ffmpeg = Some(PinnedBuild::for_test(name, version, sha256));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Asset {
    pub repository: &'static str,
    pub name: &'static str,
    pub checksums: &'static str,
    pub tag_prefix: &'static str,
    /// The program is the only member of a `.zip` instead of the file itself.
    pub zipped: bool,
}

/// The release file for `kind` on one system, or `None` if this app does not install it there.
pub(super) fn asset_for(kind: SidecarKind, os: &str, arch: &str) -> Option<Asset> {
    let deno = |name, checksums| Asset {
        repository: "denoland/deno",
        name,
        checksums,
        tag_prefix: "v",
        zipped: true,
    };
    let ytdlp = |name| Asset {
        repository: "yt-dlp/yt-dlp",
        name,
        checksums: "SHA2-256SUMS",
        tag_prefix: "",
        zipped: false,
    };
    Some(match (kind, os, arch) {
        (SidecarKind::Deno, "windows", "x86_64") => deno(
            "deno-x86_64-pc-windows-msvc.zip",
            "deno-x86_64-pc-windows-msvc.zip.sha256sum",
        ),
        (SidecarKind::Deno, "windows", "aarch64") => deno(
            "deno-aarch64-pc-windows-msvc.zip",
            "deno-aarch64-pc-windows-msvc.zip.sha256sum",
        ),
        (SidecarKind::Deno, "macos", "x86_64") => deno(
            "deno-x86_64-apple-darwin.zip",
            "deno-x86_64-apple-darwin.zip.sha256sum",
        ),
        (SidecarKind::Deno, "macos", "aarch64") => deno(
            "deno-aarch64-apple-darwin.zip",
            "deno-aarch64-apple-darwin.zip.sha256sum",
        ),
        (SidecarKind::Deno, "linux", "x86_64") => deno(
            "deno-x86_64-unknown-linux-gnu.zip",
            "deno-x86_64-unknown-linux-gnu.zip.sha256sum",
        ),
        (SidecarKind::Deno, "linux", "aarch64") => deno(
            "deno-aarch64-unknown-linux-gnu.zip",
            "deno-aarch64-unknown-linux-gnu.zip.sha256sum",
        ),
        (SidecarKind::YtDlp, "windows", "x86_64") => ytdlp("yt-dlp.exe"),
        (SidecarKind::YtDlp, "windows", "aarch64") => ytdlp("yt-dlp_arm64.exe"),
        (SidecarKind::YtDlp, "macos", "x86_64" | "aarch64") => ytdlp("yt-dlp_macos"),
        (SidecarKind::YtDlp, "linux", "x86_64") => ytdlp("yt-dlp_linux"),
        (SidecarKind::YtDlp, "linux", "aarch64") => ytdlp("yt-dlp_linux_aarch64"),
        _ => return None,
    })
}

pub(super) fn asset_for_this_system(kind: SidecarKind) -> Option<Asset> {
    asset_for(kind, std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
}

/// One published release as GitHub describes it.
#[derive(Debug)]
pub(super) struct Release {
    pub version: ToolVersion,
    pub asset: Asset,
    pub size: u64,
    /// Lowercase SHA-256 of the asset according to GitHub.
    pub digest: String,
}

impl ReleaseSource {
    /// Looks up `version`, or the latest release when it is `None`.
    pub(super) async fn find(
        &self,
        transport: &SecureHttpTransport,
        kind: SidecarKind,
        version: Option<&ToolVersion>,
        cancel: CancellationToken,
    ) -> Result<Release, SidecarError> {
        let asset = asset_for_this_system(kind).ok_or(SidecarError::NoManagedInstall(kind))?;
        let which = version.map_or_else(
            || "latest".to_owned(),
            |v| format!("tags/{}{v}", asset.tag_prefix),
        );
        let url = format!("{}/repos/{}/releases/{which}", self.api, asset.repository);
        let body = fetch_bounded(
            transport,
            &url,
            MAX_METADATA_BYTES,
            self.allow_private_network,
            cancel,
        )
        .await?;
        let release = read_release(&body, asset)?;
        if version.is_some_and(|v| *v != release.version) {
            return Err(SidecarError::Release(
                "GitHub answered with another version".to_owned(),
            ));
        }
        Ok(release)
    }

    /// The highest released version of Downdeck itself. Only the tag counts, because GitHub may
    /// call a release a preview that has a plain version, and `releases/latest` leaves it out.
    pub async fn newest_downdeck(
        &self,
        transport: &SecureHttpTransport,
        cancel: CancellationToken,
    ) -> Result<ToolVersion, SidecarError> {
        let url = format!("{}/repos/{OWN_REPOSITORY}/releases?per_page=20", self.api);
        let private = self.allow_private_network;
        let body = fetch_bounded(transport, &url, MAX_METADATA_BYTES, private, cancel).await?;
        newest_version(&body)
    }

    fn file_url(&self, release: &Release, file: &str) -> String {
        format!(
            "{}/{}/releases/download/{}{}/{file}",
            self.downloads, release.asset.repository, release.asset.tag_prefix, release.version
        )
    }

    /// The SHA-256 on which the checksum file and GitHub agree.
    pub(super) async fn agreed_sha256(
        &self,
        transport: &SecureHttpTransport,
        release: &Release,
        cancel: CancellationToken,
    ) -> Result<String, SidecarError> {
        let file = fetch_bounded(
            transport,
            &self.file_url(release, release.asset.checksums),
            MAX_CHECKSUM_BYTES,
            self.allow_private_network,
            cancel,
        )
        .await?;
        let text = String::from_utf8(file)
            .map_err(|_| SidecarError::Manifest("checksum file is not UTF-8".to_owned()))?;
        let listed = parse_release_checksum(&text, release.asset.name)
            .ok_or_else(|| SidecarError::MissingChecksumEntry(release.asset.name.to_owned()))?;
        if listed != release.digest {
            return Err(SidecarError::HashSourcesDisagree {
                checksum_file: listed,
                github: release.digest.clone(),
            });
        }
        Ok(listed)
    }

    pub(super) async fn download(
        &self,
        transport: &SecureHttpTransport,
        release: &Release,
        installing: &Installing,
        cancel: CancellationToken,
    ) -> Result<Vec<u8>, SidecarError> {
        fetch_reported(
            transport,
            &self.file_url(release, release.asset.name),
            MAX_ASSET_BYTES,
            self.allow_private_network,
            cancel,
            |done| installing.report(done, release.size),
        )
        .await
    }
}

/// `v1.2.3` counts, `v1.2.3-rc.1` and drafts do not.
fn newest_version(releases: &[u8]) -> Result<ToolVersion, SidecarError> {
    #[derive(Deserialize)]
    struct Listed {
        tag_name: String,
        #[serde(default)]
        draft: bool,
    }
    let listed: Vec<Listed> =
        serde_json::from_slice(releases).map_err(|e| SidecarError::Release(e.to_string()))?;
    listed
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| ToolVersion::parse(release.tag_name.strip_prefix('v')?))
        .max()
        .ok_or_else(|| SidecarError::Release("there is no release yet".to_owned()))
}

fn read_release(body: &[u8], asset: Asset) -> Result<Release, SidecarError> {
    let refuse = |why: &str| SidecarError::Release(why.to_owned());
    let json: ReleaseJson =
        serde_json::from_slice(body).map_err(|e| SidecarError::Release(e.to_string()))?;
    if json.draft || json.prerelease {
        return Err(refuse("not a stable release"));
    }
    let version = json
        .tag_name
        .strip_prefix(asset.tag_prefix)
        .and_then(ToolVersion::parse)
        .ok_or_else(|| refuse("unexpected version tag"))?;
    let listed = json
        .assets
        .into_iter()
        .find(|a| a.name == asset.name)
        .ok_or_else(|| refuse("the release has no file for this system"))?;
    let digest = listed
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .and_then(sha256_hex)
        .ok_or_else(|| refuse("GitHub publishes no SHA-256 for this file"))?;
    Ok(Release {
        version,
        asset,
        size: listed.size,
        digest,
    })
}

fn sha256_hex(raw: &str) -> Option<String> {
    (raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| raw.to_ascii_lowercase())
}

/// Reads a checksum file in either format in use: `sha256sum` lines, or the list that `PowerShell`
/// prints for `Get-FileHash`, which Deno publishes for Windows.
pub fn parse_release_checksum(text: &str, asset: &str) -> Option<String> {
    parse_sha256_sum_for_asset(text, asset).or_else(|| parse_get_file_hash(text, asset))
}

fn parse_get_file_hash(text: &str, asset: &str) -> Option<String> {
    let field = |wanted: &str| {
        let mut values = text
            .lines()
            .take(64)
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _)| name.trim() == wanted)
            .map(|(_, value)| value.trim());
        // A repeated field would leave open which one counts.
        values.next().filter(|_| values.next().is_none())
    };
    let named = field("Path")?.rsplit(['\\', '/']).next()?;
    if field("Algorithm")? != "SHA256" || named != asset {
        return None;
    }
    sha256_hex(field("Hash")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS_ZIP: &str = "deno-x86_64-pc-windows-msvc.zip";
    /// Published with Deno 2.9.9, line ends included.
    const GET_FILE_HASH: &str = "\r\nAlgorithm : SHA256\r\nHash      : \
        EFDEB5D780FABA02B4AF2DDDAAAE6B360C188F97F0E43774DF56E0240B7AEADE\r\nPath      : \
        C:\\a\\deno\\deno\\target\\release\\deno-x86_64-pc-windows-msvc.zip\r\n\r\n";
    const LINUX_ZIP: &str = "deno-x86_64-unknown-linux-gnu.zip";
    const SHA256SUM: &str = "96d071a7efe3104f3aab665ea4cfd7be8268a9b0e1ecdb4648b0108da91dd909  \
        deno-x86_64-unknown-linux-gnu.zip\n";

    #[test]
    fn the_newest_release_is_the_one_with_the_highest_plain_version() {
        let newest = |json: &str| newest_version(json.as_bytes()).map(|v| v.to_string());
        let list = r#"[
            {"tag_name": "v0.3.0-rc.1", "prerelease": true},
            {"tag_name": "v0.4.0", "draft": true},
            {"tag_name": "v0.2.10", "prerelease": true, "assets": []},
            {"tag_name": "v0.2.9"},
            {"tag_name": "nightly"}
        ]"#;
        assert_eq!(newest(list).ok().as_deref(), Some("0.2.10"));
        assert!(newest("[]").is_err());
        assert!(newest(r#"{"message": "API rate limit exceeded"}"#).is_err());
    }

    #[test]
    fn both_published_checksum_formats_are_read() {
        assert_eq!(
            parse_release_checksum(GET_FILE_HASH, WINDOWS_ZIP).as_deref(),
            Some("efdeb5d780faba02b4af2dddaaae6b360c188f97f0e43774df56e0240b7aeade")
        );
        assert_eq!(
            parse_release_checksum(SHA256SUM, LINUX_ZIP).as_deref(),
            Some("96d071a7efe3104f3aab665ea4cfd7be8268a9b0e1ecdb4648b0108da91dd909")
        );
    }

    #[test]
    fn unclear_checksum_files_give_no_hash() {
        assert!(parse_release_checksum(GET_FILE_HASH, "other.zip").is_none());
        assert!(parse_release_checksum(SHA256SUM, "other.zip").is_none());
        let twice = format!("{GET_FILE_HASH}Hash : {}\r\n", "0".repeat(64));
        assert!(parse_release_checksum(&twice, WINDOWS_ZIP).is_none());
        for (from, to) in [("SHA256", "MD5"), ("EFDE", "EFD"), ("Path", "Note")] {
            let changed = GET_FILE_HASH.replace(from, to);
            assert!(
                parse_release_checksum(&changed, WINDOWS_ZIP).is_none(),
                "{to}"
            );
        }
    }

    #[test]
    fn deno_and_ytdlp_have_a_file_for_all_six_systems_and_node_has_none() {
        for os in ["windows", "macos", "linux"] {
            for arch in ["x86_64", "aarch64"] {
                let deno = asset_for(SidecarKind::Deno, os, arch).expect("deno");
                assert!(deno.zipped && deno.name.contains(arch));
                assert_eq!(deno.checksums, format!("{}.sha256sum", deno.name));
                assert!(asset_for(SidecarKind::YtDlp, os, arch).is_some());
                assert!(asset_for(SidecarKind::Node, os, arch).is_none());
                assert!(asset_for(SidecarKind::Ffmpeg, os, arch).is_none());
            }
        }
    }

    #[test]
    fn a_release_needs_a_stable_version_and_a_digest() {
        let asset = asset_for(SidecarKind::Deno, "linux", "x86_64").expect("asset");
        let read = |json: &str| read_release(json.as_bytes(), asset);
        let digest = "A".repeat(64);
        let good = format!(
            r#"{{"tag_name":"v2.9.9","assets":[{{"name":"{LINUX_ZIP}","size":5,"digest":"sha256:{digest}"}}]}}"#
        );
        let release = read(&good).expect("release");
        assert_eq!(release.version.to_string(), "2.9.9");
        assert_eq!(release.digest, "a".repeat(64));
        for (from, to) in [
            ("sha256:", "md5:"),
            ("v2.9.9", "v2.9.9-rc.1"),
            ("v2.9.9", "../../x"),
            (LINUX_ZIP, "deno.zip"),
            (r#""assets""#, r#""prerelease":true,"assets""#),
        ] {
            assert!(read(&good.replace(from, to)).is_err(), "{to}");
        }
    }
}
