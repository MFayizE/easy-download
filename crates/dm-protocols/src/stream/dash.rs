//! Bounded planner for static, single-period DASH manifests (`SegmentTemplate`,
//! `SegmentTimeline`, `SegmentList`, `SegmentBase`). `roxmltree` rejects DTDs, so no entity is
//! ever expanded. Dynamic and multi-period manifests and any `ContentProtection` are refused.

use std::fmt::Write as _;
use std::ops::Range;

use dm_net::headers::MAX_URL_BYTES;
use roxmltree::{Document, Node, ParsingOptions};
use url::Url;

use super::plan::{
    ByteRange, IndexRef, Init, Quality, Resource, Role, Segment, Track, resolve_url,
};
use super::{StreamError, limits};

/// Upper bound on XML nodes in a `2 MiB` manifest.
const MAX_XML_NODES: u32 = 200_000;
/// Longest presentation accepted.
const MAX_PERIOD_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// One selectable `Representation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Representation {
    pub quality: Quality,
    pub language: Option<String>,
    pub id: String,
    /// The adaptation set carries the `main` role.
    pub main: bool,
    /// `mimeType` is one the engine can read.
    pub readable: bool,
    /// Position of the adaptation set in the manifest.
    pub(super) set: usize,
    index: usize,
}

/// A validated manifest. Segment lists are built only for the representations that get chosen.
#[derive(Debug, Clone)]
pub struct Manifest {
    text: String,
    /// Where each adaptation set stands in `text`.
    sets: Vec<Range<usize>>,
    url: Url,
    pub duration_ms: Option<u64>,
    pub video: Vec<Representation>,
    pub audio: Vec<Representation>,
}

/// Parses a manifest fetched from `url`.
pub fn parse(bytes: &[u8], url: &Url) -> Result<Manifest, StreamError> {
    if bytes.len() > limits::MAX_PLAYLIST_BYTES {
        return Err(StreamError::Limit("manifest larger than 2 MiB"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("manifest is not UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let doc = document(text)?;
    let root = doc.root_element();
    if root.tag_name().name() != "MPD" {
        return Err(bad("not an MPD"));
    }
    if root.attribute("type") == Some("dynamic") {
        return Err(StreamError::Live);
    }
    if root
        .descendants()
        .any(|n| n.tag_name().name() == "ContentProtection")
    {
        return Err(StreamError::Drm("DASH ContentProtection"));
    }
    let period = only_period(root)?;
    let duration_ms = period
        .attribute("duration")
        .or_else(|| root.attribute("mediaPresentationDuration"))
        .map(parse_duration_ms)
        .transpose()?;

    let mut manifest = Manifest {
        text: String::new(),
        sets: Vec::new(),
        url: url.clone(),
        duration_ms,
        video: Vec::new(),
        audio: Vec::new(),
    };
    for (set_index, set) in children(period, "AdaptationSet").enumerate() {
        manifest.sets.push(set.range());
        let main = children(set, "Role").any(|r| r.attribute("value") == Some("main"));
        for (index, rep) in children(set, "Representation").enumerate() {
            let attr = |name| rep.attribute(name).or_else(|| set.attribute(name));
            let mime = attr("mimeType").unwrap_or("").to_ascii_lowercase();
            let content = set.attribute("contentType").unwrap_or("");
            let list = if content == "video" || mime.starts_with("video/") {
                &mut manifest.video
            } else if content == "audio" || mime.starts_with("audio/") {
                &mut manifest.audio
            } else {
                continue;
            };
            list.push(Representation {
                quality: Quality {
                    bandwidth: attr("bandwidth").and_then(|v| v.parse().ok()),
                    width: attr("width").and_then(|v| v.parse().ok()),
                    height: attr("height").and_then(|v| v.parse().ok()),
                    codecs: attr("codecs").map(str::to_owned),
                },
                language: set.attribute("lang").map(str::to_owned),
                id: rep.attribute("id").unwrap_or("").to_owned(),
                main,
                readable: matches!(mime.as_str(), "" | "video/mp4" | "audio/mp4" | "video/mp2t"),
                set: set_index,
                index,
            });
            if manifest.video.len() + manifest.audio.len() > limits::MAX_VARIANTS {
                return Err(StreamError::Limit("more than 128 representations"));
            }
        }
    }
    if manifest.video.is_empty() && manifest.audio.is_empty() {
        return Err(bad("no audio or video representation"));
    }
    drop(doc);
    text.clone_into(&mut manifest.text);
    Ok(manifest)
}

/// The levels a segment description may be declared on, innermost first.
struct Levels<'a, 'i> {
    nodes: [Node<'a, 'i>; 3],
}

impl<'a, 'i> Levels<'a, 'i> {
    fn element(&self, name: &str) -> impl Iterator<Item = Node<'a, 'i>> {
        self.nodes
            .iter()
            .filter_map(move |n| children(*n, name).next())
    }

    /// Attribute of `element`, inherited from the outer levels.
    fn attr(&self, element: &str, name: &str) -> Option<&'a str> {
        self.element(element).find_map(|e| e.attribute(name))
    }

    fn child(&self, element: &str, child: &str) -> Option<Node<'a, 'i>> {
        self.element(element)
            .find_map(|e| children(e, child).next())
    }

    fn number(&self, element: &str, name: &str, default: u64) -> Result<u64, StreamError> {
        self.attr(element, name).map_or(Ok(default), |v| {
            v.parse().map_err(|_| bad("invalid number in manifest"))
        })
    }

    /// The innermost kind of segment description in use.
    fn kind(&self) -> Option<&'static str> {
        self.nodes.iter().find_map(|node| {
            ["SegmentTemplate", "SegmentList", "SegmentBase"]
                .into_iter()
                .find(|name| children(*node, name).next().is_some())
        })
    }
}

impl Manifest {
    /// The manifest with only one of its adaptation sets. Reading a large manifest takes most of
    /// the planning time, so the sets that were not chosen are not read again.
    fn only_set(&self, chosen: usize) -> String {
        let mut text = String::with_capacity(self.text.len());
        let mut copied = 0;
        for (index, set) in self.sets.iter().enumerate() {
            if index != chosen {
                text.push_str(&self.text[copied..set.start]);
                copied = set.end;
            }
        }
        text.push_str(&self.text[copied..]);
        text
    }

    /// Builds the segment list of `rep`.
    pub fn track(&self, rep: &Representation, role: Role) -> Result<Track, StreamError> {
        if !rep.readable {
            return Err(StreamError::Unsupported(
                "segment container is not MP4 or MPEG-TS".to_owned(),
            ));
        }
        let text = self.only_set(rep.set);
        let doc = document(&text)?;
        let root = doc.root_element();
        let period = only_period(root)?;
        let set = children(period, "AdaptationSet")
            .next()
            .ok_or_else(|| bad("adaptation set vanished"))?;
        let node = children(set, "Representation")
            .nth(rep.index)
            .ok_or_else(|| bad("representation vanished"))?;

        let mut base = self.url.clone();
        for level in [root, period, set, node] {
            if let Some(text) = children(level, "BaseURL").next().and_then(|n| n.text()) {
                base = resolve_url(&base, text)?;
            }
        }
        let levels = Levels {
            nodes: [node, set, period],
        };
        let mut track = Track {
            role,
            inits: Vec::new(),
            segments: Vec::new(),
            index: None,
            time_offset_us: 0,
        };
        let kind = levels.kind().ok_or_else(|| {
            StreamError::Unsupported("representation without a segment index".to_owned())
        })?;
        let timescale = levels.number(kind, "timescale", 1)?;
        if timescale == 0 {
            return Err(bad("timescale is zero"));
        }
        let offset = levels.number(kind, "presentationTimeOffset", 0)?;
        track.time_offset_us =
            u64::try_from(u128::from(offset) * 1_000_000 / u128::from(timescale))
                .map_err(|_| bad("presentationTimeOffset out of range"))?;
        match kind {
            "SegmentTemplate" => self.template(&levels, rep, &base, timescale, &mut track)?,
            "SegmentList" => list(&levels, &base, timescale, &mut track)?,
            _ => segment_base(&levels, &base, &mut track)?,
        }
        Ok(track)
    }

    fn template(
        &self,
        levels: &Levels<'_, '_>,
        rep: &Representation,
        base: &Url,
        timescale: u64,
        track: &mut Track,
    ) -> Result<(), StreamError> {
        const ELEMENT: &str = "SegmentTemplate";
        let media = levels
            .attr(ELEMENT, "media")
            .ok_or_else(|| bad("SegmentTemplate without media"))?;
        let values = |number, time| TemplateValues {
            id: &rep.id,
            bandwidth: rep.quality.bandwidth.unwrap_or(0),
            number,
            time,
        };
        let init = match levels.attr(ELEMENT, "initialization") {
            Some(template) => Some(Resource {
                url: resolve_url(base, &expand(template, &values(None, None))?)?,
                range: None,
            }),
            None => initialization(levels.child(ELEMENT, "Initialization"), base)?,
        };
        if let Some(resource) = init {
            track.inits.push(Init {
                resource,
                encryption: None,
            });
        }
        let init = (!track.inits.is_empty()).then_some(0);
        let mut number = levels.number(ELEMENT, "startNumber", 1)?;
        let overflow = || bad("segment timeline overflow");
        let end = self
            .duration_ms
            .map(|ms| u128::from(ms) * u128::from(timescale) / 1000);

        let mut push = |time: u64, length: u64| -> Result<(), StreamError> {
            let url = resolve_url(base, &expand(media, &values(Some(number), Some(time)))?)?;
            track.segments.push(Segment {
                resource: Resource { url, range: None },
                init,
                encryption: None,
                duration_ms: scale_ms(length, timescale),
                discontinuity: false,
            });
            number = number.checked_add(1).ok_or_else(overflow)?;
            Ok(())
        };
        let mut planned: u64 = 0;
        // Refuses a repeat count before anything of that size is allocated.
        let mut reserve = |count: u64| -> Result<(), StreamError> {
            planned = planned.saturating_add(count);
            if planned > limits::MAX_SEGMENTS_PER_TRACK as u64 {
                return Err(StreamError::Limit("more than 20,000 segments"));
            }
            Ok(())
        };

        if let Some(timeline) = levels.child(ELEMENT, "SegmentTimeline") {
            expand_timeline(timeline, end, &mut reserve, &mut push)?;
        } else {
            let length = levels.number(ELEMENT, "duration", 0)?;
            let end = end.ok_or_else(|| bad("template without a presentation duration"))?;
            if length == 0 {
                return Err(bad("SegmentTemplate without duration"));
            }
            let count = u64::try_from(end.div_ceil(u128::from(length))).map_err(|_| overflow())?;
            reserve(count)?;
            let mut time = levels.number(ELEMENT, "presentationTimeOffset", 0)?;
            for _ in 0..count {
                push(time, length)?;
                time = time.checked_add(length).ok_or_else(overflow)?;
            }
        }
        if track.segments.is_empty() {
            return Err(bad("template describes no segment"));
        }
        Ok(())
    }
}

fn list(
    levels: &Levels<'_, '_>,
    base: &Url,
    timescale: u64,
    track: &mut Track,
) -> Result<(), StreamError> {
    const ELEMENT: &str = "SegmentList";
    if let Some(resource) = initialization(levels.child(ELEMENT, "Initialization"), base)? {
        track.inits.push(Init {
            resource,
            encryption: None,
        });
    }
    let init = (!track.inits.is_empty()).then_some(0);
    let duration_ms = scale_ms(levels.number(ELEMENT, "duration", 0)?, timescale);
    let owner = levels
        .element(ELEMENT)
        .find(|e| children(*e, "SegmentURL").next().is_some())
        .ok_or_else(|| bad("SegmentList without segments"))?;
    for entry in children(owner, "SegmentURL") {
        if track.segments.len() >= limits::MAX_SEGMENTS_PER_TRACK {
            return Err(StreamError::Limit("more than 20,000 segments"));
        }
        let url = match entry.attribute("media") {
            Some(media) => resolve_url(base, media)?,
            None => base.clone(),
        };
        let range = entry
            .attribute("mediaRange")
            .map(ByteRange::parse_inclusive)
            .transpose()?;
        track.segments.push(Segment {
            resource: Resource { url, range },
            init,
            encryption: None,
            duration_ms,
            discontinuity: false,
        });
    }
    Ok(())
}

fn segment_base(levels: &Levels<'_, '_>, base: &Url, track: &mut Track) -> Result<(), StreamError> {
    const ELEMENT: &str = "SegmentBase";
    let index = levels
        .attr(ELEMENT, "indexRange")
        .ok_or_else(|| StreamError::Unsupported("SegmentBase without indexRange".to_owned()))?;
    let index = ByteRange::parse_inclusive(index)?;
    let init = match initialization(levels.child(ELEMENT, "Initialization"), base)? {
        Some(resource) => resource,
        // Without an explicit range the header is everything before the index.
        None => Resource {
            url: base.clone(),
            range: Some(ByteRange::new(0, index.start)?),
        },
    };
    track.inits.push(Init {
        resource: init,
        encryption: None,
    });
    track.index = Some(IndexRef {
        index: Resource {
            url: base.clone(),
            range: Some(index),
        },
    });
    Ok(())
}

fn initialization(node: Option<Node<'_, '_>>, base: &Url) -> Result<Option<Resource>, StreamError> {
    let Some(node) = node else {
        return Ok(None);
    };
    let url = match node.attribute("sourceURL") {
        Some(raw) => resolve_url(base, raw)?,
        None => base.clone(),
    };
    let range = node
        .attribute("range")
        .map(ByteRange::parse_inclusive)
        .transpose()?;
    Ok(Some(Resource { url, range }))
}

struct TemplateValues<'a> {
    id: &'a str,
    bandwidth: u64,
    number: Option<u64>,
    time: Option<u64>,
}

/// Expands `$Identifier$` and `$Identifier%0Nd$`; `$$` is a literal dollar.
fn expand(template: &str, values: &TemplateValues<'_>) -> Result<String, StreamError> {
    let invalid = || bad("invalid URL template");
    if template.len() > MAX_URL_BYTES {
        return Err(invalid());
    }
    let mut out = String::with_capacity(template.len());
    for (i, part) in template.split('$').enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
            continue;
        }
        if part.is_empty() {
            out.push('$');
            continue;
        }
        let (name, width) = match part.split_once('%') {
            Some((name, format)) => {
                let width = format
                    .strip_prefix('0')
                    .and_then(|f| f.strip_suffix('d'))
                    .and_then(|w| w.parse::<usize>().ok())
                    .filter(|w| *w <= 20)
                    .ok_or_else(invalid)?;
                (name, width)
            }
            None => (part, 0),
        };
        if name == "RepresentationID" {
            out.push_str(values.id);
        } else {
            let number = match name {
                "Number" => values.number,
                "Time" => values.time,
                "Bandwidth" => Some(values.bandwidth),
                _ => None,
            }
            .ok_or_else(invalid)?;
            // Writing to a `String` cannot fail.
            let _ = write!(out, "{number:0width$}");
        }
        if out.len() > MAX_URL_BYTES {
            return Err(invalid());
        }
    }
    // An unpaired `$` leaves an odd number of separators.
    if !template.matches('$').count().is_multiple_of(2) {
        return Err(invalid());
    }
    Ok(out)
}

/// `PnDTnHnMnS` with optional decimals on the seconds.
fn parse_duration_ms(raw: &str) -> Result<u64, StreamError> {
    let invalid = || bad("invalid duration");
    let rest = raw.trim().strip_prefix('P').ok_or_else(invalid)?;
    let (date, time) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total: u64 = 0;
    for (section, units) in [
        (date, [('D', 86_400_000u64)].as_slice()),
        (
            time,
            [('H', 3_600_000), ('M', 60_000), ('S', 1000)].as_slice(),
        ),
    ] {
        let mut remaining = section;
        for (unit, scale) in units {
            let Some((value, after)) = remaining.split_once(*unit) else {
                continue;
            };
            remaining = after;
            let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
            if whole.is_empty()
                || !whole
                    .bytes()
                    .chain(fraction.bytes())
                    .all(|b| b.is_ascii_digit())
                || (!fraction.is_empty() && *unit != 'S')
            {
                return Err(invalid());
            }
            let whole: u64 = whole.parse().map_err(|_| invalid())?;
            let millis = fraction
                .bytes()
                .chain(std::iter::repeat(b'0'))
                .take(3)
                .fold(0, |acc, b| acc * 10 + u64::from(b - b'0'));
            total = whole
                .checked_mul(*scale)
                .and_then(|v| v.checked_add(if *unit == 'S' { millis } else { 0 }))
                .and_then(|v| total.checked_add(v))
                .ok_or_else(invalid)?;
        }
        // Years and months have no fixed length and are not used by real manifests.
        if !remaining.is_empty() {
            return Err(invalid());
        }
    }
    if total > MAX_PERIOD_MS {
        return Err(invalid());
    }
    Ok(total)
}

fn scale_ms(value: u64, timescale: u64) -> u64 {
    u64::try_from(u128::from(value) * 1000 / u128::from(timescale)).unwrap_or(u64::MAX)
}

fn document(text: &str) -> Result<Document<'_>, StreamError> {
    let options = ParsingOptions {
        nodes_limit: MAX_XML_NODES,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options).map_err(|e| bad(&format!("XML: {e}")))
}

fn only_period<'a, 'i>(root: Node<'a, 'i>) -> Result<Node<'a, 'i>, StreamError> {
    let mut periods = children(root, "Period");
    let first = periods.next().ok_or_else(|| bad("no Period"))?;
    if periods.next().is_some() {
        return Err(StreamError::Unsupported("multi-period manifest".to_owned()));
    }
    Ok(first)
}

fn children<'a, 'i>(node: Node<'a, 'i>, name: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn bad(reason: &str) -> StreamError {
    StreamError::Manifest(reason.to_owned())
}

/// Calls `push(time, length)` for every segment of a `SegmentTimeline`, after `reserve(count)`
/// has accepted each repeat count.
fn expand_timeline(
    timeline: Node<'_, '_>,
    end: Option<u128>,
    reserve: &mut dyn FnMut(u64) -> Result<(), StreamError>,
    push: &mut dyn FnMut(u64, u64) -> Result<(), StreamError>,
) -> Result<(), StreamError> {
    let overflow = || bad("segment timeline overflow");
    let entries: Vec<Node<'_, '_>> = children(timeline, "S")
        .take(limits::MAX_SEGMENTS_PER_TRACK + 1)
        .collect();
    if entries.len() > limits::MAX_SEGMENTS_PER_TRACK {
        return Err(StreamError::Limit("more than 20,000 segments"));
    }
    let parse = |node: Node<'_, '_>, name| -> Result<Option<u64>, StreamError> {
        node.attribute(name)
            .map(|v| v.parse().map_err(|_| bad("invalid SegmentTimeline value")))
            .transpose()
    };
    let mut time: u64 = 0;
    for (i, entry) in entries.iter().enumerate() {
        time = parse(*entry, "t")?.unwrap_or(time);
        let length = parse(*entry, "d")?
            .filter(|d| *d > 0)
            .ok_or_else(|| bad("SegmentTimeline entry without duration"))?;
        let repeat = entry.attribute("r").unwrap_or("0");
        let count = if repeat.starts_with('-') {
            // Repeat until the next entry or the end of the period.
            let until = match entries.get(i + 1).map(|n| parse(*n, "t")).transpose()? {
                Some(Some(t)) => u128::from(t),
                _ => end.ok_or_else(|| bad("open repeat without a duration"))?,
            };
            let span = until.saturating_sub(u128::from(time));
            u64::try_from(span.div_ceil(u128::from(length))).map_err(|_| overflow())?
        } else {
            repeat
                .parse::<u64>()
                .ok()
                .and_then(|r| r.checked_add(1))
                .ok_or_else(|| bad("invalid repeat count"))?
        };
        reserve(count)?;
        for _ in 0..count {
            push(time, length)?;
            time = time.checked_add(length).ok_or_else(overflow)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
