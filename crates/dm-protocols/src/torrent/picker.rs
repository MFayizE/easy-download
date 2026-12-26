//! Which block is asked for next: unfinished pieces before new ones, the rarest piece first, and
//! the very last blocks from several peers. A piece with a wrong hash is asked for again from one
//! peer alone, so that the one who gave the wrong bytes is found.

use std::collections::HashSet;
use std::net::SocketAddr;

use super::wire::{BLOCK, bit, bits_of, set_bit};

/// Unfinished pieces in memory, in bytes.
const MAX_HELD: u64 = 64 * 1024 * 1024;
/// How many peers are asked for one of the last blocks.
const MAX_ASKED: u8 = 3;
/// How many of the last blocks a peer without other work gets at once.
const LAST_BLOCKS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Block {
    pub(super) piece: u32,
    pub(super) begin: u32,
    pub(super) len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Unneeded,
    Missing,
    Started,
    Stored,
}

/// A piece that is being loaded, checked or written.
#[derive(Default)]
struct Started {
    index: u32,
    /// Empty while only a web seed loads the piece.
    data: Vec<u8>,
    /// Who gave each block.
    from: Vec<Option<SocketAddr>>,
    /// How many peers were asked for each block.
    asked: Vec<u8>,
    got: usize,
    /// No block before this one is free.
    free: usize,
    web: bool,
    storing: bool,
    /// Only `owner`, the first peer that is asked, may give blocks.
    alone: bool,
    owner: Option<SocketAddr>,
    /// Bytes with a wrong hash and who gave them, until the right ones are known.
    wrong: Option<(Vec<u8>, Givers)>,
}

impl Started {
    fn open(&mut self, len: u32) {
        let blocks = len.div_ceil(BLOCK) as usize;
        self.data = vec![0; len as usize];
        self.from = vec![None; blocks];
        self.asked = vec![0; blocks];
        self.got = 0;
        self.free = 0;
        self.owner = None;
    }

    fn may_ask(&self, peer: SocketAddr) -> bool {
        !self.storing && (!self.alone || self.owner.is_none_or(|owner| owner == peer))
    }
}

/// What became of a received block.
pub(super) enum Received {
    Kept,
    /// Somebody else was faster, or nobody asked for it.
    Unwanted,
    /// The last block of a piece. Its hash is still to be checked.
    Whole(Vec<u8>),
}

type Givers = Vec<Option<SocketAddr>>;

pub(super) struct Picker {
    piece_len: u64,
    total: u64,
    states: Vec<State>,
    /// How many connected peers have each piece.
    seen: Vec<u16>,
    /// In the order of their indices.
    started: Vec<Started>,
    /// The needed pieces that are not stored yet, one bit each.
    wanted: Vec<u8>,
    missing: usize,
    left: usize,
    /// Pieces that are equally rare are taken in their order from here on.
    first: usize,
    most_started: usize,
}

impl Picker {
    /// `needed` has one flag for each piece that has to be loaded.
    pub(super) fn new(piece_len: u64, total: u64, needed: &[bool], first: usize) -> Self {
        let left = needed.iter().filter(|needed| **needed).count();
        Self {
            piece_len: piece_len.max(1),
            total,
            states: needed
                .iter()
                .map(|n| if *n { State::Missing } else { State::Unneeded })
                .collect(),
            seen: vec![0; needed.len()],
            started: Vec::new(),
            wanted: bits_of(needed),
            missing: left,
            left,
            first: first % needed.len().max(1),
            most_started: usize::try_from(MAX_HELD / piece_len.max(1))
                .unwrap_or(usize::MAX)
                .clamp(2, 1024),
        }
    }

    pub(super) fn pieces(&self) -> usize {
        self.states.len()
    }

    /// How many needed pieces are not stored.
    pub(super) fn left(&self) -> usize {
        self.left
    }

    /// The first piece that is not stored.
    pub(super) fn first_left(&self) -> u32 {
        let first = self
            .states
            .iter()
            .position(|state| matches!(state, State::Missing | State::Started));
        first.and_then(|at| u32::try_from(at).ok()).unwrap_or(0)
    }

    /// Whether a peer with these pieces has one that is needed.
    pub(super) fn wants(&self, have: &[u8]) -> bool {
        self.wanted
            .iter()
            .zip(have)
            .any(|(want, has)| want & has != 0)
    }

    /// Counts the pieces of a peer that came (`true`) or went.
    pub(super) fn count(&mut self, have: &[u8], came: bool) {
        for (at, seen) in self.seen.iter_mut().enumerate() {
            if bit(have, at) {
                *seen = if came {
                    seen.saturating_add(1)
                } else {
                    seen.saturating_sub(1)
                };
            }
        }
    }

    /// Counts one more peer with `piece`. Returns whether the piece is still needed.
    pub(super) fn count_one(&mut self, piece: u32) -> bool {
        if let Some(seen) = self.seen.get_mut(piece as usize) {
            *seen = seen.saturating_add(1);
        }
        bit(&self.wanted, piece as usize)
    }

    fn len_of(&self, piece: u32) -> u32 {
        let start = u64::from(piece) * self.piece_len;
        let len = self.total.saturating_sub(start).min(self.piece_len);
        u32::try_from(len).unwrap_or(u32::MAX)
    }

    /// The missing piece that the fewest peers have, among those in `have`.
    fn rarest(&self, have: Option<&[u8]>) -> Option<u32> {
        // The peer itself was counted, too.
        let fewest = u16::from(have.is_some());
        let mut best: Option<(usize, u16)> = None;
        for at in (self.first..self.states.len()).chain(0..self.first) {
            if self.states[at] != State::Missing || have.is_some_and(|have| !bit(have, at)) {
                continue;
            }
            if best.is_none_or(|(_, seen)| self.seen[at] < seen) {
                best = Some((at, self.seen[at]));
                if self.seen[at] <= fewest {
                    break;
                }
            }
        }
        best.and_then(|(at, _)| u32::try_from(at).ok())
    }

    /// Where a started piece is, or where it belongs.
    fn find(&self, index: u32) -> Result<usize, usize> {
        self.started
            .binary_search_by_key(&index, |piece| piece.index)
    }

    fn start(&mut self, piece: Started) {
        self.states[piece.index as usize] = State::Started;
        self.missing -= 1;
        let (Ok(at) | Err(at)) = self.find(piece.index);
        self.started.insert(at, piece);
    }

    /// Up to `room` blocks to ask `peer` for. `busy` are those that it was asked for already.
    pub(super) fn pick(
        &mut self,
        peer: SocketAddr,
        have: &[u8],
        busy: &HashSet<Block>,
        room: usize,
    ) -> Vec<Block> {
        let mut out = Vec::new();
        for piece in &mut self.started {
            if out.len() >= room {
                break;
            }
            if !piece.data.is_empty() && bit(have, piece.index as usize) && piece.may_ask(peer) {
                piece.ask_free(peer, room, &mut out);
            }
        }
        while out.len() < room && self.missing > 0 && self.started.len() < self.most_started {
            let Some(index) = self.rarest(Some(have)) else {
                break;
            };
            let mut piece = Started {
                index,
                ..Started::default()
            };
            piece.open(self.len_of(index));
            piece.ask_free(peer, room, &mut out);
            self.start(piece);
        }
        if self.missing == 0 && busy.is_empty() && out.is_empty() {
            self.pick_last(peer, have, room.min(LAST_BLOCKS), &mut out);
        }
        out
    }

    /// Blocks that others were asked for, but did not give yet.
    fn pick_last(&mut self, peer: SocketAddr, have: &[u8], room: usize, out: &mut Vec<Block>) {
        let (piece_len, total) = (self.piece_len, self.total);
        for piece in &mut self.started {
            if !bit(have, piece.index as usize) || !piece.may_ask(peer) {
                continue;
            }
            if piece.data.is_empty() {
                let len = total
                    .saturating_sub(u64::from(piece.index) * piece_len)
                    .min(piece_len);
                piece.open(u32::try_from(len).unwrap_or(0));
            }
            for at in 0..piece.asked.len() {
                if out.len() >= room {
                    return;
                }
                if piece.from[at].is_none() && piece.asked[at] < MAX_ASKED {
                    piece.ask(at, peer, out);
                }
            }
        }
    }

    /// Takes a block from `peer`. An error means that there is no such block.
    pub(super) fn receive(
        &mut self,
        peer: SocketAddr,
        piece: u32,
        begin: u32,
        data: &[u8],
    ) -> Result<Received, ()> {
        let len = self.len_of(piece);
        let fits = (piece as usize) < self.states.len()
            && begin.is_multiple_of(BLOCK)
            && begin < len
            && data.len() == (len - begin).min(BLOCK) as usize;
        if !fits {
            return Err(());
        }
        let at = (begin / BLOCK) as usize;
        let Ok(found) = self.find(piece) else {
            return Ok(Received::Unwanted);
        };
        let started = &mut self.started[found];
        if started.data.is_empty()
            || !started.may_ask(peer)
            || started.from[at].is_some()
            || (started.alone && started.owner.is_none())
        {
            return Ok(Received::Unwanted);
        }
        started.data[begin as usize..begin as usize + data.len()].copy_from_slice(data);
        started.from[at] = Some(peer);
        started.got += 1;
        if started.got < started.from.len() {
            return Ok(Received::Kept);
        }
        started.storing = true;
        Ok(Received::Whole(std::mem::take(&mut started.data)))
    }

    /// `peer` will not give `blocks`.
    pub(super) fn release(&mut self, peer: SocketAddr, blocks: impl Iterator<Item = Block>) {
        for block in blocks {
            let at = (block.begin / BLOCK) as usize;
            if let Ok(found) = self.find(block.piece)
                && let piece = &mut self.started[found]
                && let Some(asked) = piece.asked.get_mut(at)
            {
                *asked = asked.saturating_sub(1);
                piece.free = piece.free.min(at);
            }
        }
        for piece in &mut self.started {
            if piece.alone && piece.owner == Some(peer) && !piece.storing {
                let len = u32::try_from(piece.data.len()).unwrap_or(0);
                piece.open(len);
            }
        }
    }

    /// A piece for a web seed. At the end it also gets pieces that peers are asked for.
    pub(super) fn pick_whole(&mut self) -> Option<u32> {
        if self.missing == 0 {
            let mut pieces = self.started.iter_mut();
            let piece = pieces.find(|piece| !piece.web && !piece.storing)?;
            piece.web = true;
            return Some(piece.index);
        }
        if self.started.len() >= self.most_started {
            return None;
        }
        let index = self.rarest(None)?;
        self.start(Started {
            index,
            web: true,
            ..Started::default()
        });
        Some(index)
    }

    /// A web seed is done with a piece. Returns whether the bytes are still needed.
    pub(super) fn whole(&mut self, index: u32, ok: bool) -> bool {
        let Ok(found) = self.find(index) else {
            return false;
        };
        let piece = &mut self.started[found];
        piece.web = false;
        if piece.storing {
            return false;
        }
        if ok {
            *piece = Started {
                index,
                storing: true,
                wrong: piece.wrong.take(),
                ..Started::default()
            };
        } else if piece.data.is_empty() {
            self.started.remove(found);
            self.states[index as usize] = State::Missing;
            self.missing += 1;
        }
        ok
    }

    /// The hash of a piece was right. Returns who gave its blocks, and who gave wrong ones before.
    pub(super) fn stored(&mut self, index: u32, data: &[u8]) -> (Givers, Vec<SocketAddr>) {
        let found = self.find(index).map(|found| self.started.remove(found));
        let piece = found.unwrap_or_default();
        self.states[index as usize] = State::Stored;
        self.left -= 1;
        set_bit(&mut self.wanted, index as usize, false);
        let mut liars = Vec::new();
        if let Some((wrong, from)) = piece.wrong {
            let blocks = wrong
                .chunks(BLOCK as usize)
                .zip(data.chunks(BLOCK as usize));
            for ((wrong, right), giver) in blocks.zip(from) {
                if wrong != right
                    && let Some(giver) = giver
                {
                    liars.push(giver);
                }
            }
        }
        (piece.from, liars)
    }

    /// The hash of a piece was wrong. Returns the peer that gave all of it, if it was one.
    pub(super) fn refused(&mut self, index: u32, data: Vec<u8>) -> Option<SocketAddr> {
        let len = self.len_of(index);
        let found = self.find(index).ok()?;
        let piece = &mut self.started[found];
        let from = std::mem::take(&mut piece.from);
        piece.open(len);
        piece.storing = false;
        piece.alone = true;
        let first = from.first().copied().flatten();
        if from.iter().all(|giver| *giver == first) {
            return first;
        }
        piece.wrong.get_or_insert((data, from));
        None
    }
}

impl Started {
    fn ask(&mut self, at: usize, peer: SocketAddr, out: &mut Vec<Block>) {
        self.asked[at] += 1;
        self.owner = Some(peer);
        let begin = u32::try_from(at).unwrap_or(0) * BLOCK;
        let len = u32::try_from(self.data.len()).unwrap_or(0);
        out.push(Block {
            piece: self.index,
            begin,
            len: (len - begin).min(BLOCK),
        });
    }

    /// Asks `peer` for blocks that nobody was asked for.
    fn ask_free(&mut self, peer: SocketAddr, room: usize, out: &mut Vec<Block>) {
        while self.free < self.asked.len() && out.len() < room {
            let at = self.free;
            if self.asked[at] == 0 && self.from[at].is_none() {
                self.ask(at, peer, out);
            }
            self.free += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(number: u16) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, 1], number))
    }

    fn data(piece: u32, len: usize) -> Vec<u8> {
        let mut at = piece;
        std::iter::repeat_with(|| {
            at = at.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            at.to_be_bytes()[0]
        })
        .take(len)
        .collect()
    }

    fn pieces_of(blocks: &[Block]) -> Vec<u32> {
        let mut pieces: Vec<u32> = blocks.iter().map(|block| block.piece).collect();
        pieces.dedup();
        pieces
    }

    const TWO: u64 = 2 * BLOCK as u64;
    const TWO_BYTES: usize = 2 * BLOCK as usize;

    #[test]
    fn unfinished_pieces_come_first_and_then_the_rarest() {
        let mut picker = Picker::new(TWO, 4 * TWO - 5, &[true, true, true, true], 1);
        let all = bits_of(&[true; 4]);
        let some = bits_of(&[true, true, false, true]);
        for have in [&all, &some, &some] {
            picker.count(have, true);
        }
        let none = HashSet::new();
        // Only one peer has piece 2.
        let first = picker.pick(peer(1), &all, &none, 1);
        assert_eq!(
            (first[0].piece, first[0].begin, first[0].len),
            (2, 0, BLOCK)
        );
        // The rest of it comes before piece 1, where the order starts.
        let next = picker.pick(peer(1), &all, &none, 3);
        assert_eq!(pieces_of(&next), [2, 1]);
        // The last block of the torrent is shorter.
        let last = picker.pick(peer(2), &some, &none, 9);
        assert_eq!(pieces_of(&last), [3, 0]);
        assert_eq!(last[1].len, BLOCK - 5);
        assert_eq!(picker.left(), 4);
    }

    #[test]
    fn a_piece_that_a_peer_does_not_have_is_not_asked_for() {
        let mut picker = Picker::new(TWO, 2 * TWO, &[true, true], 0);
        let have = bits_of(&[false, true]);
        picker.count(&have, true);
        assert_eq!(
            pieces_of(&picker.pick(peer(1), &have, &HashSet::new(), 9)),
            [1]
        );
        assert!(picker.wants(&have));
        assert!(!picker.wants(&[]));
        let mut done = Picker::new(TWO, 2 * TWO, &[true, false], 0);
        assert!(!done.wants(&have));
        assert!(!done.count_one(1) && done.count_one(0) && !done.count_one(99));
    }

    #[test]
    fn the_last_blocks_are_asked_from_up_to_three_peers() {
        let mut picker = Picker::new(TWO, TWO, &[true], 0);
        let have = bits_of(&[true]);
        let none = HashSet::new();
        for number in 1..=3 {
            assert_eq!(picker.pick(peer(number), &have, &none, 9).len(), 2);
        }
        assert_eq!(picker.pick(peer(4), &have, &none, 9), []);
        // A peer that still owes blocks gets no second copy.
        let busy = HashSet::from([Block {
            piece: 0,
            begin: 0,
            len: BLOCK,
        }]);
        picker.release(
            peer(1),
            [Block {
                piece: 0,
                begin: 0,
                len: BLOCK,
            }]
            .into_iter(),
        );
        assert_eq!(picker.pick(peer(2), &have, &busy, 9), []);
        assert_eq!(picker.pick(peer(4), &have, &none, 9).len(), 1);
        // The first answer counts.
        let bytes = data(0, BLOCK as usize);
        let first = picker.receive(peer(3), 0, 0, &bytes);
        assert!(matches!(first, Ok(Received::Kept)));
        let second = picker.receive(peer(2), 0, 0, &bytes);
        assert!(matches!(second, Ok(Received::Unwanted)));
    }

    #[test]
    fn blocks_that_do_not_exist_are_an_error() {
        let mut picker = Picker::new(TWO, TWO + 7, &[true, true], 0);
        let whole = vec![0; BLOCK as usize];
        for (piece, begin, len) in [
            (2, 0, BLOCK as usize),
            (u32::MAX, 0, BLOCK as usize),
            (0, 1, BLOCK as usize),
            (0, 2 * BLOCK, BLOCK as usize),
            (0, u32::MAX, BLOCK as usize),
            (0, 0, 5),
            (0, 0, 0),
            (1, 0, 8),
        ] {
            assert!(
                picker
                    .receive(peer(1), piece, begin, &whole[..len])
                    .is_err()
            );
        }
        // One that nobody asked for is only of no use.
        let unasked = picker.receive(peer(1), 0, 0, &whole);
        assert!(matches!(unasked, Ok(Received::Unwanted)));
    }

    #[test]
    fn the_giver_of_wrong_bytes_is_found() {
        let have = bits_of(&[true]);
        let right = data(0, TWO_BYTES);
        let (one, two) = right.split_at(BLOCK as usize);
        let wrong = vec![0xEE; BLOCK as usize];
        let mut picker = Picker::new(TWO, TWO, &[true], 0);
        assert_eq!(picker.pick(peer(1), &have, &HashSet::new(), 1).len(), 1);
        assert_eq!(picker.pick(peer(2), &have, &HashSet::new(), 1).len(), 1);
        assert!(matches!(
            picker.receive(peer(1), 0, 0, one),
            Ok(Received::Kept)
        ));
        let Ok(Received::Whole(bytes)) = picker.receive(peer(2), 0, BLOCK, &wrong) else {
            panic!("the piece is complete");
        };
        assert_eq!(picker.refused(0, bytes), None, "two gave it");
        // Now one peer alone. The others get nothing, and what they send does not count.
        assert_eq!(picker.pick(peer(1), &have, &HashSet::new(), 9).len(), 2);
        assert_eq!(picker.pick(peer(2), &have, &HashSet::new(), 9), []);
        let late = picker.receive(peer(2), 0, BLOCK, &wrong);
        assert!(matches!(late, Ok(Received::Unwanted)));
        assert!(matches!(
            picker.receive(peer(1), 0, 0, one),
            Ok(Received::Kept)
        ));
        let Ok(Received::Whole(bytes)) = picker.receive(peer(1), 0, BLOCK, two) else {
            panic!("the piece is complete");
        };
        assert_eq!(bytes, right);
        let (givers, liars) = picker.stored(0, &bytes);
        assert_eq!(givers, [Some(peer(1)); 2]);
        assert_eq!(liars, [peer(2)]);
        assert_eq!(picker.left(), 0);

        // Who gave all of a wrong piece is known at once.
        let mut picker = Picker::new(TWO, TWO, &[true], 0);
        assert_eq!(picker.pick(peer(1), &have, &HashSet::new(), 9).len(), 2);
        assert!(picker.receive(peer(1), 0, 0, &wrong).is_ok());
        let Ok(Received::Whole(bytes)) = picker.receive(peer(1), 0, BLOCK, two) else {
            panic!("the piece is complete");
        };
        assert_eq!(picker.refused(0, bytes), Some(peer(1)));
    }

    #[test]
    fn a_web_seed_gets_whole_pieces_and_helps_at_the_end() {
        let mut picker = Picker::new(TWO, 2 * TWO, &[true, true], 0);
        let have = bits_of(&[true, true]);
        picker.count(&have, true);
        assert_eq!(picker.pick_whole(), Some(0));
        assert_eq!(picker.pick(peer(1), &have, &HashSet::new(), 9).len(), 2);
        assert_eq!(picker.pick_whole(), Some(1), "the piece of the peer, too");
        assert_eq!(picker.pick_whole(), None);
        // A failure gives the piece back, a success waits for its place on the disk.
        assert!(!picker.whole(0, false));
        assert_eq!(picker.pick_whole(), Some(0));
        assert!(picker.whole(1, true));
        assert!(!picker.whole(1, true), "it is stored already");
        let late = picker.receive(peer(1), 1, 0, &data(1, BLOCK as usize));
        assert!(matches!(late, Ok(Received::Unwanted)));
        assert!(picker.whole(0, true));
        for piece in 0..2 {
            assert_eq!(picker.stored(piece, &data(piece, TWO_BYTES)).1, []);
        }
        assert_eq!(picker.left(), 0);
    }

    /// Peers with random pieces give, forget, lie and go, and every piece still arrives.
    #[test]
    #[allow(clippy::cast_possible_truncation)] // small numbers
    fn a_wild_swarm_always_gets_done() {
        for seed in 1..40u32 {
            let mut dice = seed;
            let mut roll = move |sides: u32| {
                dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (dice >> 16) % sides
            };
            let pieces = 1 + roll(12);
            let len = 1 + u64::from(roll(4 * BLOCK));
            let total = u64::from(pieces - 1) * len + 1 + u64::from(roll(9)).min(len - 1);
            let needed: Vec<bool> = (0..pieces).map(|_| roll(5) > 0).collect();
            let mut picker = Picker::new(len, total, &needed, roll(99) as usize);
            let size = |piece: u32| (total - u64::from(piece) * len).min(len) as usize;
            // The first has everything and tells the truth. Every third one lies.
            let mut peers: Vec<(Vec<u8>, HashSet<Block>, bool)> = (0..6)
                .map(|number| {
                    let have = (0..pieces).map(|_| number == 0 || roll(3) > 0);
                    let have = bits_of(&have.collect::<Vec<_>>());
                    (have, HashSet::new(), number % 3 == 2)
                })
                .collect();
            for (have, ..) in &peers {
                picker.count(have, true);
            }
            let mut evicted = HashSet::new();
            let mut steps = 0;
            while picker.left() > 0 {
                steps += 1;
                assert!(steps < 100_000, "seed {seed} never ends");
                let at = roll(6) as usize;
                let addr = peer(at as u16);
                if evicted.contains(&addr) {
                    continue;
                }
                let (have, busy, lies) = &mut peers[at];
                if roll(9) == 0 {
                    picker.release(addr, busy.drain());
                    continue;
                }
                for block in picker.pick(addr, have, busy, 1 + roll(6) as usize) {
                    assert!(bit(have, block.piece as usize) && needed[block.piece as usize]);
                    assert!(busy.insert(block), "asked twice");
                }
                let Some(&block) = busy.iter().next() else {
                    continue;
                };
                busy.remove(&block);
                let from = block.begin as usize;
                let mut bytes =
                    data(block.piece, size(block.piece))[from..from + block.len as usize].to_vec();
                if *lies && roll(2) == 0 {
                    bytes[0] ^= 1;
                }
                let Ok(received) = picker.receive(addr, block.piece, block.begin, &bytes) else {
                    panic!("seed {seed}: {block:?} was asked for");
                };
                if !matches!(received, Received::Unwanted) {
                    // As in the swarm: the others need not send it any more.
                    for (_, busy, _) in &mut peers {
                        busy.remove(&block);
                    }
                }
                if let Received::Whole(bytes) = received {
                    let mut bad: Vec<SocketAddr> = Vec::new();
                    if bytes == data(block.piece, size(block.piece)) {
                        bad = picker.stored(block.piece, &bytes).1;
                    } else {
                        bad.extend(picker.refused(block.piece, bytes));
                    }
                    for addr in bad {
                        let (_, busy, lies) = &mut peers[usize::from(addr.port())];
                        assert!(*lies, "seed {seed}: an honest peer was blamed");
                        picker.release(addr, busy.drain());
                        evicted.insert(addr);
                    }
                }
            }
        }
    }
}
