//! Bounded HLS (RFC 8216) planner for on-demand master and media playlists. One linear pass over
//! at most `2 MiB`; live playlists are refused.

use url::Url;

use super::plan::{
    ByteRange, Encryption, Init, Quality, Resource, Segment, intern_key, resolve_url,
};
use super::{StreamError, drm, limits};

/// Longest segment duration accepted, in seconds.
const MAX_SEGMENT_SECONDS: u64 = 24 * 60 * 60;

/// One `EXT-X-STREAM-INF` variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub quality: Quality,
    pub url: Url,
    pub audio_group: Option<String>,
}

/// One `EXT-X-MEDIA:TYPE=AUDIO` rendition. No `url` means the audio is in the variant stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendition {
    pub group: String,
    pub name: String,
    pub language: Option<String>,
    pub default: bool,
    pub url: Option<Url>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Master {
    pub variants: Vec<Variant>,
    pub audio: Vec<Rendition>,
}

/// A media playlist; [`Encryption::key`] indexes `keys`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Media {
    pub inits: Vec<Init>,
    pub segments: Vec<Segment>,
    pub keys: Vec<Url>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Playlist {
    Master(Master),
    Media(Media),
}

/// State carried between lines of a playlist.
#[derive(Default)]
struct Parser {
    master: Master,
    media: Media,
    sequence: u64,
    /// Current key index and explicit `IV`.
    key: Option<(usize, Option<[u8; 16]>)>,
    init: Option<usize>,
    pending_variant: Option<(Quality, Option<String>)>,
    pending_duration: Option<u64>,
    /// `EXT-X-BYTERANGE` length and optional offset for the next URI.
    pending_range: Option<(u64, Option<u64>)>,
    /// URL and end of the previous sub-range, for offsets left implicit.
    previous_range: Option<(Url, u64)>,
    discontinuity: bool,
    ended: bool,
    is_master: bool,
}

/// Parses a playlist fetched from `url`.
pub fn parse(bytes: &[u8], url: &Url) -> Result<Playlist, StreamError> {
    if bytes.len() > limits::MAX_PLAYLIST_BYTES {
        return Err(StreamError::Limit("playlist larger than 2 MiB"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("playlist is not UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().map(str::trim);
    if lines.next() != Some("#EXTM3U") {
        return Err(bad("missing #EXTM3U"));
    }
    let mut parser = Parser::default();
    for line in lines.filter(|l| !l.is_empty()) {
        if let Some(tag) = line.strip_prefix("#EXT") {
            parser.tag(tag, url)?;
        } else if !line.starts_with('#') {
            parser.uri(line, url)?;
        }
    }
    parser.finish()
}

impl Parser {
    fn tag(&mut self, tag: &str, base: &Url) -> Result<(), StreamError> {
        let (name, value) = tag.split_once(':').unwrap_or((tag, ""));
        match name {
            "INF" => {
                let duration = value.split(',').next().unwrap_or("");
                self.pending_duration = Some(parse_millis(duration)?);
            }
            "-X-STREAM-INF" => self.stream_inf(value),
            "-X-MEDIA" => self.rendition(value, base)?,
            "-X-SESSION-KEY" => {
                let attrs = Attributes::new(value);
                drm::check_hls_key(
                    attrs.get("METHOD"),
                    attrs.get("KEYFORMAT"),
                    attrs.get("URI"),
                )?;
            }
            "-X-KEY" => self.key_tag(value, base)?,
            "-X-MAP" => self.map(value, base)?,
            "-X-BYTERANGE" => {
                let (length, offset) = parse_byterange(value)?;
                self.pending_range = Some((length, offset));
            }
            "-X-MEDIA-SEQUENCE" => {
                if !self.media.segments.is_empty() {
                    return Err(bad("EXT-X-MEDIA-SEQUENCE after a segment"));
                }
                self.sequence = value.parse().map_err(|_| bad("bad media sequence"))?;
            }
            "-X-DISCONTINUITY" => self.discontinuity = true,
            "-X-ENDLIST" => self.ended = true,
            "-X-DEFINE" => return Err(unsupported("playlist variables")),
            "-X-GAP" => return Err(unsupported("missing segments (EXT-X-GAP)")),
            "-X-I-FRAMES-ONLY" => return Err(unsupported("I-frame-only playlist")),
            _ => {}
        }
        Ok(())
    }

    fn uri(&mut self, line: &str, base: &Url) -> Result<(), StreamError> {
        if let Some((quality, audio_group)) = self.pending_variant.take() {
            if self.master.variants.len() >= limits::MAX_VARIANTS {
                return Err(StreamError::Limit("more than 128 variants"));
            }
            let url = resolve_url(base, line)?;
            self.master.variants.push(Variant {
                quality,
                url,
                audio_group,
            });
            return Ok(());
        }
        let duration_ms = self
            .pending_duration
            .take()
            .ok_or_else(|| bad("segment URI without EXTINF"))?;
        if self.media.segments.len() >= limits::MAX_SEGMENTS_PER_TRACK {
            return Err(StreamError::Limit("more than 20,000 segments"));
        }
        let url = resolve_url(base, line)?;
        let range = if let Some((length, offset)) = self.pending_range.take() {
            let start = match (offset, &self.previous_range) {
                (Some(o), _) => o,
                (None, Some((previous, end))) if *previous == url => *end,
                _ => return Err(bad("byte range without a known offset")),
            };
            let range = ByteRange::new(start, length)?;
            self.previous_range = Some((url.clone(), start + length));
            Some(range)
        } else {
            self.previous_range = None;
            None
        };
        let index = u64::try_from(self.media.segments.len()).unwrap_or(u64::MAX);
        let sequence = self
            .sequence
            .checked_add(index)
            .ok_or_else(|| bad("media sequence overflow"))?;
        let encryption = self.key.map(|(key, iv)| Encryption {
            key,
            iv: iv.unwrap_or_else(|| u128::from(sequence).to_be_bytes()),
        });
        self.media.segments.push(Segment {
            resource: Resource { url, range },
            init: self.init,
            encryption,
            duration_ms,
            discontinuity: std::mem::take(&mut self.discontinuity),
        });
        Ok(())
    }

    fn stream_inf(&mut self, value: &str) {
        self.is_master = true;
        let attrs = Attributes::new(value);
        let (width, height) = attrs
            .get("RESOLUTION")
            .and_then(|r| r.split_once('x'))
            .map_or((None, None), |(w, h)| (w.parse().ok(), h.parse().ok()));
        let quality = Quality {
            bandwidth: attrs.get("BANDWIDTH").and_then(|b| b.parse().ok()),
            width,
            height,
            codecs: attrs.get("CODECS").map(str::to_owned),
        };
        self.pending_variant = Some((quality, attrs.get("AUDIO").map(str::to_owned)));
    }

    fn rendition(&mut self, value: &str, base: &Url) -> Result<(), StreamError> {
        let attrs = Attributes::new(value);
        if attrs.get("TYPE") != Some("AUDIO") {
            return Ok(());
        }
        if self.master.audio.len() >= limits::MAX_VARIANTS {
            return Err(StreamError::Limit("more than 128 audio renditions"));
        }
        let url = attrs.get("URI").map(|u| resolve_url(base, u)).transpose()?;
        self.master.audio.push(Rendition {
            group: attrs.get("GROUP-ID").unwrap_or_default().to_owned(),
            name: attrs.get("NAME").unwrap_or_default().to_owned(),
            language: attrs.get("LANGUAGE").map(str::to_owned),
            default: attrs.get("DEFAULT") == Some("YES"),
            url,
        });
        Ok(())
    }

    fn key_tag(&mut self, value: &str, base: &Url) -> Result<(), StreamError> {
        let attrs = Attributes::new(value);
        let encrypted = drm::check_hls_key(
            attrs.get("METHOD"),
            attrs.get("KEYFORMAT"),
            attrs.get("URI"),
        )?;
        if !encrypted {
            self.key = None;
            return Ok(());
        }
        let uri = attrs
            .get("URI")
            .ok_or_else(|| bad("AES-128 key without URI"))?;
        let iv = attrs.get("IV").map(parse_iv).transpose()?;
        let url = resolve_url(base, uri)?;
        self.key = Some((intern_key(&mut self.media.keys, &url)?, iv));
        Ok(())
    }

    fn map(&mut self, value: &str, base: &Url) -> Result<(), StreamError> {
        let attrs = Attributes::new(value);
        let uri = attrs
            .get("URI")
            .ok_or_else(|| bad("EXT-X-MAP without URI"))?;
        let range = match attrs.get("BYTERANGE") {
            Some(raw) => {
                let (length, offset) = parse_byterange(raw)?;
                Some(ByteRange::new(offset.unwrap_or(0), length)?)
            }
            None => None,
        };
        let encryption = match self.key {
            Some((key, Some(iv))) => Some(Encryption { key, iv }),
            Some((_, None)) => return Err(bad("encrypted init section without an explicit IV")),
            None => None,
        };
        let init = Init {
            resource: Resource {
                url: resolve_url(base, uri)?,
                range,
            },
            encryption,
        };
        let found = self.media.inits.iter().rposition(|i| *i == init);
        self.init = Some(if let Some(index) = found {
            index
        } else {
            if self.media.inits.len() >= limits::MAX_VARIANTS {
                return Err(StreamError::Limit("more than 128 init sections"));
            }
            self.media.inits.push(init);
            self.media.inits.len() - 1
        });
        Ok(())
    }

    fn finish(self) -> Result<Playlist, StreamError> {
        if self.is_master {
            if !self.media.segments.is_empty() || self.master.variants.is_empty() {
                return Err(bad("master playlist without usable variants"));
            }
            return Ok(Playlist::Master(self.master));
        }
        if !self.ended {
            return Err(StreamError::Live);
        }
        if self.media.segments.is_empty() {
            return Err(bad("media playlist without segments"));
        }
        Ok(Playlist::Media(self.media))
    }
}

/// `NAME=value` pairs; quoted values may contain commas.
struct Attributes<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Attributes<'a> {
    fn new(mut rest: &'a str) -> Self {
        let mut pairs = Vec::new();
        while let Some((name, after)) = rest.split_once('=') {
            let (value, next) = match after.strip_prefix('"') {
                Some(quoted) => {
                    let (value, tail) = quoted.split_once('"').unwrap_or((quoted, ""));
                    (value, tail.split_once(',').map_or("", |(_, n)| n))
                }
                None => after.split_once(',').unwrap_or((after, "")),
            };
            pairs.push((name.trim(), value));
            rest = next;
        }
        Self(pairs)
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        self.0.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }
}

fn parse_byterange(raw: &str) -> Result<(u64, Option<u64>), StreamError> {
    let (length, offset) = match raw.split_once('@') {
        Some((l, o)) => (l, Some(o)),
        None => (raw, None),
    };
    let number = |v: &str| {
        v.trim()
            .parse::<u64>()
            .map_err(|_| bad("invalid byte range"))
    };
    Ok((number(length)?, offset.map(number).transpose()?))
}

/// Decimal seconds to milliseconds without floating point.
fn parse_millis(raw: &str) -> Result<u64, StreamError> {
    let raw = raw.trim();
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(bad("invalid segment duration"));
    }
    let seconds: u64 = whole.parse().map_err(|_| bad("invalid segment duration"))?;
    if seconds > MAX_SEGMENT_SECONDS {
        return Err(bad("segment duration out of range"));
    }
    let millis = fraction
        .bytes()
        .chain(std::iter::repeat(b'0'))
        .take(3)
        .fold(0, |acc, b| acc * 10 + u64::from(b - b'0'));
    Ok(seconds * 1000 + millis)
}

/// `0x` followed by up to 32 hex digits, left-padded to 128 bits.
fn parse_iv(raw: &str) -> Result<[u8; 16], StreamError> {
    let digits = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .filter(|d| !d.is_empty() && d.len() <= 32 && d.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| bad("invalid IV"))?;
    let value = u128::from_str_radix(digits, 16).map_err(|_| bad("invalid IV"))?;
    Ok(value.to_be_bytes())
}

fn bad(reason: &str) -> StreamError {
    StreamError::Manifest(reason.to_owned())
}

fn unsupported(reason: &str) -> StreamError {
    StreamError::Unsupported(reason.to_owned())
}

#[cfg(test)]
mod tests;
