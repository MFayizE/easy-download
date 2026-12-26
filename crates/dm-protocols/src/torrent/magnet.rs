//! The details behind a magnet link: `ut_metadata` (BEP 9) gives the `info` dictionary in blocks.
//! Each peer has to give all of it, so a wrong hash always shows who lied.

use super::metadata::MAX_TORRENT_BYTES;
use super::wire::BLOCK;

/// Peers that are asked at the same time.
pub(super) const MAX_FETCHES: usize = 3;
/// Blocks that a peer is asked for at once.
const AT_ONCE: usize = 5;

/// The details as far as one peer gave them.
pub(super) struct Fetch {
    /// The extension id that the peer chose.
    pub(super) id: u8,
    size: usize,
    /// Grows with what arrives. The size is only a claim of the peer.
    pub(super) data: Vec<u8>,
    asked: usize,
}

impl Fetch {
    /// `None` when the size cannot be right.
    pub(super) fn new(id: u8, size: u32) -> Option<Self> {
        let size = usize::try_from(size).ok()?;
        (1..=MAX_TORRENT_BYTES).contains(&size).then_some(Self {
            id,
            size,
            data: Vec::new(),
            asked: 0,
        })
    }

    /// The next blocks to ask for.
    pub(super) fn next(&mut self) -> std::ops::Range<u32> {
        let from = self.asked;
        let got = self.data.len() / BLOCK as usize;
        self.asked = (got + AT_ONCE)
            .min(self.size.div_ceil(BLOCK as usize))
            .max(from);
        let number = |at: usize| u32::try_from(at).unwrap_or(0);
        number(from)..number(self.asked)
    }

    /// Takes a block. They come in the order of the questions; anything else is an error.
    pub(super) fn add(&mut self, block: u32, data: &[u8]) -> Result<(), ()> {
        let at = self.data.len();
        let len = (self.size - at).min(BLOCK as usize);
        let asked = (block as usize) < self.asked;
        if !asked || at != block as usize * BLOCK as usize || data.len() != len {
            return Err(());
        }
        self.data.extend_from_slice(data);
        Ok(())
    }

    pub(super) fn is_whole(&self) -> bool {
        self.data.len() == self.size
    }
}

/// A `.torrent` file around the checked `info` dictionary.
pub(super) fn torrent_file(info: &[u8], trackers: &[String], webseeds: &[String]) -> Vec<u8> {
    let text = |text: &String| format!("{}:{text}", text.len());
    let mut out = b"d".to_vec();
    if let Some(first) = trackers.first() {
        out.extend_from_slice(format!("8:announce{}13:announce-listl", text(first)).as_bytes());
        for tracker in trackers {
            out.extend_from_slice(format!("l{}e", text(tracker)).as_bytes());
        }
        out.push(b'e');
    }
    out.extend_from_slice(b"4:info");
    out.extend_from_slice(info);
    if !webseeds.is_empty() {
        let list: String = webseeds.iter().map(text).collect();
        out.extend_from_slice(format!("8:url-listl{list}e").as_bytes());
    }
    out.push(b'e');
    out
}

#[cfg(test)]
mod tests {
    use super::super::metadata::{parse_torrent_bytes, sha1_bytes};
    use super::*;

    #[test]
    fn a_fetch_takes_its_blocks_in_order_and_only_those() {
        assert!(Fetch::new(1, 0).is_none());
        assert!(Fetch::new(1, u32::MAX).is_none());
        let mut fetch = Fetch::new(1, 7 * BLOCK + 1).expect("size");
        let block = vec![7; BLOCK as usize];
        assert_eq!(fetch.add(0, &block), Err(()), "not asked yet");
        assert_eq!(fetch.next(), 0..5);
        assert_eq!(fetch.add(1, &block), Err(()));
        assert_eq!(fetch.add(0, &block[1..]), Err(()));
        assert_eq!(fetch.add(0, &block), Ok(()));
        assert_eq!(fetch.next(), 5..6);
        for at in 1..6 {
            assert_eq!(fetch.add(at, &block), Ok(()));
        }
        assert_eq!(fetch.next(), 6..8);
        assert_eq!(fetch.add(6, &block), Ok(()));
        assert!(!fetch.is_whole());
        assert_eq!(fetch.add(7, &[7]), Ok(()));
        assert!(fetch.is_whole());
        assert_eq!(fetch.add(8, &[]), Err(()));
    }

    #[test]
    fn the_file_is_what_the_parser_expects() {
        let info = [
            b"d6:lengthi3e4:name1:a12:piece lengthi16384e6:pieces20:".as_slice(),
            &[1; 20],
            b"7:privatei1ee",
        ]
        .concat();
        let trackers = ["http://a.example/x", "udp://b.example:7/"].map(str::to_owned);
        let webseeds = ["http://c.example/a".to_owned()];
        let meta = parse_torrent_bytes(&torrent_file(&info, &trackers, &webseeds)).expect("file");
        assert_eq!(meta.info_hash_v1, sha1_bytes(&info));
        assert_eq!(meta.trackers, trackers);
        assert_eq!(meta.webseeds, webseeds);
        assert!(meta.is_private);
        assert!(parse_torrent_bytes(&torrent_file(&info, &[], &[])).is_ok());
    }
}
