//! The bounded plan both planners produce, and the URL rule every stream URL passes through.

use dm_net::headers::MAX_URL_BYTES;
use url::Url;

use super::{StreamError, limits};

/// `[start, start + length)` of a resource; `length > 0` and the end does not overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub length: u64,
}

impl ByteRange {
    /// Builds a non-empty range whose inclusive end fits in `u64`.
    pub fn new(start: u64, length: u64) -> Result<Self, StreamError> {
        if length == 0 || start.checked_add(length).is_none() {
            return Err(StreamError::Manifest("invalid byte range".to_owned()));
        }
        Ok(Self { start, length })
    }

    /// Parses an inclusive `first-last` range (DASH).
    pub fn parse_inclusive(raw: &str) -> Result<Self, StreamError> {
        let bad = || StreamError::Manifest("invalid byte range".to_owned());
        let (first, last) = raw.trim().split_once('-').ok_or_else(bad)?;
        let first: u64 = first.parse().map_err(|_| bad())?;
        let last: u64 = last.parse().map_err(|_| bad())?;
        let length = last.checked_sub(first).and_then(|l| l.checked_add(1));
        Self::new(first, length.ok_or_else(bad)?)
    }

    /// Inclusive last byte.
    pub const fn last(&self) -> u64 {
        self.start + (self.length - 1)
    }
}

/// One selectable quality, as declared by the playlist or manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quality {
    pub bandwidth: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub codecs: Option<String>,
}

impl Quality {
    /// `false` when a declared codec is one the muxer cannot carry. Absent codecs pass; the init
    /// section decides later.
    pub fn is_supported(&self) -> bool {
        // The last two are subtitle codecs: subtitles are not copied, so they stop nothing.
        const ACCEPTED: [&str; 11] = [
            "avc1", "avc3", "hvc1", "hev1", "av01", "vp09", "mp4a", "opus", "flac", "stpp", "wvtt",
        ];
        self.codecs.as_deref().is_none_or(|codecs| {
            codecs.split(',').map(str::trim).all(|c| {
                let tag = c.split('.').next().unwrap_or(c).to_ascii_lowercase();
                ACCEPTED.contains(&tag.as_str())
            })
        })
    }
}

/// One thing to request: a whole URL or one range of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub url: Url,
    pub range: Option<ByteRange>,
}

/// Full-segment `AES-128`: index into [`Plan::keys`] and the initialisation vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Encryption {
    pub key: usize,
    pub iv: [u8; 16],
}

/// An init section (`EXT-X-MAP`, DASH `Initialization`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Init {
    pub resource: Resource,
    pub encryption: Option<Encryption>,
}

/// One media segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub resource: Resource,
    /// Index into [`Track::inits`] (fMP4 only).
    pub init: Option<usize>,
    pub encryption: Option<Encryption>,
    pub duration_ms: u64,
    /// The timeline restarts here (`EXT-X-DISCONTINUITY`).
    pub discontinuity: bool,
}

/// Which media of a segment stream ends up in the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Video and audio are multiplexed in the same segments.
    Muxed,
    VideoOnly,
    AudioOnly,
}

impl Role {
    pub const fn keeps_video(self) -> bool {
        matches!(self, Self::Muxed | Self::VideoOnly)
    }

    pub const fn keeps_audio(self) -> bool {
        matches!(self, Self::Muxed | Self::AudioOnly)
    }
}

/// A DASH `SegmentBase` index that has to be fetched before the segments are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRef {
    /// The `sidx` range of the single media file.
    pub index: Resource,
}

/// One ordered list of segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub role: Role,
    pub inits: Vec<Init>,
    pub segments: Vec<Segment>,
    pub index: Option<IndexRef>,
    /// Media time that maps to the start of the presentation (DASH `presentationTimeOffset`).
    pub time_offset_us: u64,
}

/// Everything that has to be downloaded for one job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub tracks: Vec<Track>,
    /// Key URLs, referenced by [`Encryption::key`].
    pub keys: Vec<Url>,
    pub duration_ms: u64,
    /// Declared bits per second of the selected qualities, used for the size estimate.
    pub bandwidth: Option<u64>,
}

impl Plan {
    /// Finite size estimate from the declared bandwidth, if both factors are known.
    pub fn estimated_bytes(&self) -> Option<u64> {
        let bits = u128::from(self.bandwidth?) * u128::from(self.duration_ms) / 1000;
        u64::try_from(bits / 8).ok().filter(|b| *b > 0)
    }

    /// Appends a track, renumbering its key indices into the job-wide key list.
    pub fn push_track(&mut self, mut track: Track, keys: &[Url]) -> Result<(), StreamError> {
        let mut map = Vec::with_capacity(keys.len());
        for url in keys {
            map.push(intern_key(&mut self.keys, url)?);
        }
        let remap = |enc: &mut Option<Encryption>| {
            if let Some(e) = enc {
                e.key = map.get(e.key).copied().unwrap_or(usize::MAX);
            }
        };
        track
            .inits
            .iter_mut()
            .for_each(|i| remap(&mut i.encryption));
        track
            .segments
            .iter_mut()
            .for_each(|s| remap(&mut s.encryption));
        let ms: u64 = track
            .segments
            .iter()
            .fold(0, |total, s| total.saturating_add(s.duration_ms));
        self.duration_ms = self.duration_ms.max(ms);
        self.tracks.push(track);
        Ok(())
    }
}

/// Returns the index of `url` in `keys`, adding it while the job-wide limit allows.
pub fn intern_key(keys: &mut Vec<Url>, url: &Url) -> Result<usize, StreamError> {
    // Rotating playlists repeat the newest key, so search from the end.
    if let Some(found) = keys.iter().rposition(|k| k == url) {
        return Ok(found);
    }
    if keys.len() >= limits::MAX_KEYS {
        return Err(StreamError::Limit("more than 1,024 keys"));
    }
    keys.push(url.clone());
    Ok(keys.len() - 1)
}

/// Resolves `raw` against its parent and applies the stream URL policy: `http`/`https` only, no
/// user information, no `HTTPS`→`HTTP` step. Address checks happen at connect time in `dm-net`.
pub fn resolve_url(base: &Url, raw: &str) -> Result<Url, StreamError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL_BYTES || raw.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(StreamError::Url("empty, oversized or control characters"));
    }
    let mut url = base
        .join(raw)
        .map_err(|_| StreamError::Url("malformed URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(StreamError::Url("only http and https are allowed"));
    }
    if base.scheme() == "https" && url.scheme() == "http" {
        return Err(StreamError::Url("HTTPS to HTTP downgrade"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(StreamError::Url("user information in a stream URL"));
    }
    url.set_fragment(None);
    if url.as_str().len() > MAX_URL_BYTES {
        return Err(StreamError::Url("URL too long after resolution"));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://media.example/v/master.m3u8?t=1").unwrap_or_else(|_| unreachable!())
    }

    #[test]
    fn resolves_relative_and_refuses_unsafe_urls() {
        let ok = resolve_url(&base(), "seg/1.ts#x").map(String::from);
        assert_eq!(ok.ok().as_deref(), Some("https://media.example/v/seg/1.ts"));
        for bad in [
            "file:///etc/passwd",
            "data:text/plain,x",
            "ftp://media.example/x",
            "http://media.example/x",
            "https://user:pw@media.example/x",
            "",
            "a\nb",
        ] {
            assert!(
                matches!(resolve_url(&base(), bad), Err(StreamError::Url(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn byte_ranges_are_checked() {
        assert!(ByteRange::new(u64::MAX, 2).is_err());
        assert!(ByteRange::new(0, 0).is_err());
        let r = ByteRange::parse_inclusive("10-19").ok();
        assert_eq!(r.map(|r| (r.start, r.length, r.last())), Some((10, 10, 19)));
        assert!(ByteRange::parse_inclusive("19-10").is_err());
        assert!(ByteRange::parse_inclusive("0-18446744073709551615").is_err());
    }

    #[test]
    fn key_limit_is_enforced() {
        let mut keys = Vec::new();
        for i in 0..limits::MAX_KEYS {
            let url = base().join(&format!("k{i}")).unwrap_or_else(|_| base());
            assert_eq!(intern_key(&mut keys, &url).ok(), Some(i));
        }
        let extra = base().join("one-too-many").unwrap_or_else(|_| base());
        assert!(matches!(
            intern_key(&mut keys, &extra),
            Err(StreamError::Limit(_))
        ));
    }
}
