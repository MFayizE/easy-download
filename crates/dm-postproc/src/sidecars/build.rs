//! The build of `FFmpeg` that Downdeck installs. The project itself publishes source code only, so
//! this names one build of `BtbN/FFmpeg-Builds`, by its SHA-256. A new one comes with a new version
//! of Downdeck.
//!
//! It is the LGPL variant with its libraries in files of their own, which is half the size of the
//! single program. The builds of the last day of a month stay available for two years.

use dm_net::SecureHttpTransport;
use tokio_util::sync::CancellationToken;

use super::release::{MAX_ASSET_BYTES, ReleaseSource};
use super::{
    Installing, SidecarError, SidecarKind, SidecarManager, SidecarVariant, ToolVersion,
    UpdateCheck, VerifiedSidecar, fetch_reported, sha256_hex_bytes, unpack, write_program,
};

const REPOSITORY: &str = "BtbN/FFmpeg-Builds";
const TAG: &str = "autobuild-2026-11-30-12-45";
const VERSION: &str = "9.1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedBuild {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) sha256: String,
    pub(super) size: u64,
}

impl PinnedBuild {
    /// `None` where the package manager of the system is the way to get `FFmpeg`.
    pub(super) fn for_system(os: &str, arch: &str) -> Option<Self> {
        let (name, sha256, size) = match (os, arch) {
            ("windows", "x86_64") => (
                "ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1.zip",
                "6a8af335105d39a89a4314b03d913e5e2d37a54301ba3c88e9d4a02b04fdced7",
                82_792_900,
            ),
            ("windows", "aarch64") => (
                "ffmpeg-n9.1-7-gb19b76de55-winarm64-lgpl-shared-9.1.zip",
                "91171f33f07b04caa67289f8b84f95f67f33ced6a508def30188d635eb081a8e",
                59_335_387,
            ),
            _ => return None,
        };
        Some(Self {
            name: name.to_owned(),
            version: VERSION.to_owned(),
            sha256: sha256.to_owned(),
            size,
        })
    }

    pub(super) fn for_this_system() -> Option<Self> {
        Self::for_system(std::env::consts::OS, std::env::consts::ARCH)
    }

    pub(super) fn for_test(name: &str, version: &str, sha256: &str) -> Self {
        Self {
            name: name.to_owned(),
            version: version.to_owned(),
            sha256: sha256.to_owned(),
            size: 0,
        }
    }
}

impl SidecarManager {
    pub(super) async fn install_build(
        &self,
        transport: &SecureHttpTransport,
        source: &ReleaseSource,
        version: Option<&str>,
        installing: &Installing,
        cancel: CancellationToken,
    ) -> Result<(VerifiedSidecar, String), SidecarError> {
        const KIND: SidecarKind = SidecarKind::Ffmpeg;
        let build = source
            .ffmpeg
            .clone()
            .ok_or(SidecarError::NoManagedInstall(KIND))?;
        if version.is_some_and(|wanted| wanted != build.version) {
            return Err(SidecarError::Release(format!(
                "this version of Downdeck installs FFmpeg {}",
                build.version
            )));
        }
        let data = fetch_reported(
            transport,
            &format!(
                "{}/{REPOSITORY}/releases/download/{TAG}/{}",
                source.downloads, build.name
            ),
            MAX_ASSET_BYTES,
            source.allow_private_network,
            cancel,
            |done| installing.report(done, build.size),
        )
        .await?;
        let manager = self.clone();
        tokio::task::spawn_blocking(move || {
            let actual = sha256_hex_bytes(&data);
            if actual != build.sha256 {
                return Err(SidecarError::ChecksumMismatch {
                    expected: build.sha256,
                    actual,
                });
            }
            let version = Some(build.version.clone());
            let placed = manager.place_managed(KIND, SidecarVariant::Lgpl, version, |folder| {
                unpack::unpack_programs(&data, KIND.candidate_exe_names()[0], |name, content| {
                    write_program(&folder.join(name), content)
                })
            })?;
            Ok((placed, build.version))
        })
        .await
        .map_err(|e| SidecarError::Io(std::io::Error::other(e.to_string())))?
    }

    /// Compares the installed `FFmpeg` with the build that this version of Downdeck knows.
    pub(super) fn check_build(&self, source: &ReleaseSource) -> Result<UpdateCheck, SidecarError> {
        const KIND: SidecarKind = SidecarKind::Ffmpeg;
        let build = source
            .ffmpeg
            .as_ref()
            .ok_or(SidecarError::NoManagedInstall(KIND))?;
        let entry = self.load_manifest()?.entries.remove(&KIND);
        let newer = |installed: &str| {
            ToolVersion::parse(installed)
                .zip(ToolVersion::parse(&build.version))
                .is_none_or(|(old, new)| old < new)
        };
        let installed = entry.and_then(|record| record.version);
        Ok(UpdateCheck {
            update_available: installed.as_deref().is_some_and(newer),
            installed,
            latest: build.version.clone(),
            download_bytes: build.size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_has_a_build_and_other_systems_use_their_package_manager() {
        for arch in ["x86_64", "aarch64"] {
            let build = PinnedBuild::for_system("windows", arch).expect(arch);
            assert!(build.name.contains("-lgpl-shared-"));
            assert!(build.name.contains(VERSION));
            assert_eq!(build.sha256.len(), 64);
            assert!(build.size < MAX_ASSET_BYTES as u64);
            assert!(PinnedBuild::for_system("linux", arch).is_none());
            assert!(PinnedBuild::for_system("macos", arch).is_none());
        }
    }
}
