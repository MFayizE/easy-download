//! Dotted version numbers as `yt-dlp`, Deno and Node write them.

use std::cmp::Ordering;
use std::fmt;

use super::SidecarKind;

/// A release version such as `2.9.9` or `2026.07.04`, printed exactly as upstream writes it.
#[derive(Debug, Clone)]
pub struct ToolVersion {
    text: String,
    parts: Vec<u32>,
}

impl ToolVersion {
    /// Two to four dotted numbers. Pre-releases have no order here and are refused.
    pub fn parse(raw: &str) -> Option<Self> {
        let parts = raw
            .split('.')
            .map(|p| {
                (p.len() <= 9 && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| p.parse().ok())?
            })
            .collect::<Option<Vec<u32>>>()?;
        (2..=4).contains(&parts.len()).then(|| Self {
            text: raw.to_owned(),
            parts,
        })
    }

    /// Reads what the program prints for `--version`, and only in the form that program uses.
    pub(super) fn reported_by(kind: SidecarKind, output: &str) -> Option<Self> {
        let line = output.lines().next()?.trim();
        match kind {
            SidecarKind::YtDlp => Self::parse(line),
            SidecarKind::Node => Self::parse(line.strip_prefix('v')?),
            SidecarKind::Deno => {
                let version = line.strip_prefix("deno ")?.split_whitespace().next()?;
                // Canary builds append `+<commit>` to the release they are based on.
                Self::parse(version.split('+').next()?)
            }
            SidecarKind::Ffmpeg | SidecarKind::SevenZip | SidecarKind::Unrar => None,
        }
    }
}

impl fmt::Display for ToolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl PartialEq for ToolVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ToolVersion {}

impl PartialOrd for ToolVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ToolVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let length = self.parts.len().max(other.parts.len());
        let part = |v: &Self, i: usize| v.parts.get(i).copied().unwrap_or(0);
        (0..length)
            .map(|i| part(self, i).cmp(&part(other, i)))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(raw: &str) -> ToolVersion {
        ToolVersion::parse(raw).unwrap_or_else(|| unreachable!("{raw}"))
    }

    #[test]
    fn versions_are_ordered_by_number() {
        assert!(version("2.8.0") < version("2.8.1"));
        assert!(version("2.9.9") < version("2.9.10"));
        assert_eq!(version("2026.7.4"), version("2026.07.04"));
        assert!(version("2026.07.04") < version("2026.07.04.1"));
        assert_eq!(version("2026.07.04").to_string(), "2026.07.04");
        for bad in [
            "",
            "2",
            "v2.8.1",
            "2.8.1-rc.1",
            "2..1",
            "2.8.1 ",
            "1.2.3.4.5",
            "2.9999999999",
            "+2.1",
            "../2.1",
        ] {
            assert!(ToolVersion::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_the_programs_own_version_line_is_read() {
        let read = |kind, text| ToolVersion::reported_by(kind, text).map(|v| v.to_string());
        let deno = "deno 2.8.1 (stable, release, x86_64-pc-windows-msvc)\r\nv8 14.1\r\n";
        assert_eq!(read(SidecarKind::Deno, deno).as_deref(), Some("2.8.1"));
        assert_eq!(
            read(SidecarKind::Deno, "deno 2.9.0+abc123 (canary)").as_deref(),
            Some("2.9.0")
        );
        assert_eq!(
            read(SidecarKind::Node, "v22.0.0\n").as_deref(),
            Some("22.0.0")
        );
        assert_eq!(
            read(SidecarKind::YtDlp, "2026.12.12\n").as_deref(),
            Some("2026.12.12")
        );
        assert!(read(SidecarKind::Deno, "v22.0.0").is_none());
        assert!(read(SidecarKind::Deno, "deno 2.8.1-rc.1 (stable)").is_none());
        assert!(read(SidecarKind::Node, "deno 2.9.9").is_none());
        assert!(read(SidecarKind::Node, "v22.0.0-nightly20260101").is_none());
        assert!(read(SidecarKind::YtDlp, "v22.0.0").is_none());
        assert!(read(SidecarKind::Ffmpeg, "7.1").is_none());
    }
}
