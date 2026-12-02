//! Which page leaves the buffer pool when a new one needs its frame.
//! Three replacement policies behind one trait: LRU, CLOCK and 2Q. The
//! pool tells the policy what happened (a hit, a load, an eviction) and
//! asks it for a victim among the frames nobody has pinned.

use std::collections::{HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Lru,
    Clock,
    TwoQ,
}

impl Policy {
    pub fn parse(s: &str) -> Option<Policy> {
        match s {
            "lru" => Some(Policy::Lru),
            "clock" => Some(Policy::Clock),
            "2q" => Some(Policy::TwoQ),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Policy::Lru => "lru",
            Policy::Clock => "clock",
            Policy::TwoQ => "2q",
        }
    }

    pub fn build(self, frames: usize) -> Box<dyn Replacer> {
        match self {
            Policy::Lru => Box::new(Lru::new(frames)),
            Policy::Clock => Box::new(Clock::new(frames)),
            Policy::TwoQ => Box::new(TwoQ::new(frames)),
        }
    }
}

pub trait Replacer {
    /// A page already in `frame` was asked for again.
    fn hit(&mut self, frame: usize);
    /// Page `pgno` was just read into `frame`.
    fn loaded(&mut self, frame: usize, pgno: u32);
    /// Page `pgno` was just read into `frame` by a scan that reads each
    /// page once: keep it, but make it the first candidate for eviction
    /// (PostgreSQL's ring buffers serve the same purpose).
    fn loaded_once(&mut self, frame: usize, pgno: u32);
    /// The frame to empty next, skipping pinned ones; None if all are.
    fn victim(&mut self, pinned: &dyn Fn(usize) -> bool) -> Option<usize>;
    /// Page `pgno` left `frame`.
    fn evicted(&mut self, frame: usize, pgno: u32);
}

/// Least recently used: a doubly linked list of frames, most recent at
/// the head. Every hit moves a frame to the head; the victim is the
/// unpinned frame nearest the tail.
pub struct Lru {
    prev: Vec<usize>,
    next: Vec<usize>,
    member: Vec<bool>,
    nil: usize, // the list's head and tail sentinel
}

impl Lru {
    pub fn new(frames: usize) -> Lru {
        let nil = frames;
        Lru {
            prev: vec![nil; frames + 1],
            next: vec![nil; frames + 1],
            member: vec![false; frames],
            nil,
        }
    }

    fn unlink(&mut self, f: usize) {
        if self.member[f] {
            let (p, n) = (self.prev[f], self.next[f]);
            self.next[p] = n;
            self.prev[n] = p;
            self.member[f] = false;
        }
    }

    fn push_back(&mut self, f: usize) {
        self.unlink(f);
        let last = self.prev[self.nil];
        self.prev[self.nil] = f;
        self.next[f] = self.nil;
        self.prev[f] = last;
        self.next[last] = f;
        self.member[f] = true;
    }

    fn push_front(&mut self, f: usize) {
        self.unlink(f);
        let first = self.next[self.nil];
        self.next[self.nil] = f;
        self.prev[f] = self.nil;
        self.next[f] = first;
        self.prev[first] = f;
        self.member[f] = true;
    }

    fn contains(&self, f: usize) -> bool {
        self.member[f]
    }

    fn is_empty(&self) -> bool {
        self.next[self.nil] == self.nil
    }
}

impl Replacer for Lru {
    fn hit(&mut self, frame: usize) {
        self.push_front(frame);
    }

    fn loaded(&mut self, frame: usize, _pgno: u32) {
        self.push_front(frame);
    }

    fn loaded_once(&mut self, frame: usize, _pgno: u32) {
        self.push_back(frame);
    }

    fn victim(&mut self, pinned: &dyn Fn(usize) -> bool) -> Option<usize> {
        let mut f = self.prev[self.nil];
        while f != self.nil {
            if !pinned(f) {
                return Some(f);
            }
            f = self.prev[f];
        }
        None
    }

    fn evicted(&mut self, frame: usize, _pgno: u32) {
        self.unlink(frame);
    }
}

/// CLOCK, the approximation of LRU most databases use: one reference bit
/// per frame and a hand that sweeps the frames in a circle. A hit only
/// sets the bit, so it costs no list surgery. The hand clears set bits as
/// it passes and stops at the first frame whose bit is already clear.
pub struct Clock {
    referenced: Vec<bool>,
    hand: usize,
}

impl Clock {
    pub fn new(frames: usize) -> Clock {
        Clock {
            referenced: vec![false; frames],
            hand: 0,
        }
    }
}

impl Replacer for Clock {
    fn hit(&mut self, frame: usize) {
        self.referenced[frame] = true;
    }

    fn loaded(&mut self, frame: usize, _pgno: u32) {
        self.referenced[frame] = true;
    }

    fn loaded_once(&mut self, frame: usize, _pgno: u32) {
        // Clearing the bit is not enough: the hand has moved on and would
        // sweep the whole clock, clearing hot pages' bits, before it came
        // back. Pointing it at this frame makes the scan reuse it.
        self.referenced[frame] = false;
        self.hand = frame;
    }

    fn victim(&mut self, pinned: &dyn Fn(usize) -> bool) -> Option<usize> {
        let n = self.referenced.len();
        // Two full turns: the first may only clear bits.
        for _ in 0..2 * n {
            let f = self.hand;
            self.hand = (self.hand + 1) % n;
            if pinned(f) {
                continue;
            }
            if self.referenced[f] {
                self.referenced[f] = false;
            } else {
                return Some(f);
            }
        }
        None
    }

    fn evicted(&mut self, frame: usize, _pgno: u32) {
        self.referenced[frame] = false;
    }
}

/// 2Q (Johnson and Shasha, VLDB 1994). A page read for the first time
/// goes into a small FIFO, A1in. If it is evicted from there, only its
/// number is remembered, in A1out. A page asked for again while its
/// number is in A1out has proved it is reused: it goes into Am, an LRU
/// list holding the rest of the pool. A scan reads every page once, so
/// it passes through A1in and never touches Am.
pub struct TwoQ {
    a1in: VecDeque<usize>,
    a1out: VecDeque<u32>,
    a1out_set: HashSet<u32>,
    am: Lru,
    once: Vec<bool>, // loaded by a scan: leaves no trace in A1out
    kin: usize,
    kout: usize,
}

impl TwoQ {
    /// The paper's tuning: A1in a quarter of the frames, A1out page
    /// numbers for half as many pages as there are frames.
    pub fn new(frames: usize) -> TwoQ {
        TwoQ {
            a1in: VecDeque::new(),
            a1out: VecDeque::new(),
            a1out_set: HashSet::new(),
            am: Lru::new(frames),
            once: vec![false; frames],
            kin: (frames / 4).max(1),
            kout: (frames / 2).max(1),
        }
    }

    fn oldest_in_a1in(&self, pinned: &dyn Fn(usize) -> bool) -> Option<usize> {
        self.a1in.iter().rev().copied().find(|&f| !pinned(f))
    }
}

impl Replacer for TwoQ {
    fn hit(&mut self, frame: usize) {
        // A hit in A1in proves nothing yet: a scan touches a page a few
        // times in a row. Only Am is kept in LRU order.
        if self.am.contains(frame) {
            self.am.hit(frame);
        }
        self.once[frame] = false;
    }

    fn loaded(&mut self, frame: usize, pgno: u32) {
        if self.a1out_set.remove(&pgno) {
            self.a1out.retain(|&p| p != pgno);
            self.am.loaded(frame, pgno);
        } else {
            self.a1in.push_front(frame);
        }
    }

    fn loaded_once(&mut self, frame: usize, _pgno: u32) {
        self.a1in.push_back(frame);
        self.once[frame] = true;
    }

    fn victim(&mut self, pinned: &dyn Fn(usize) -> bool) -> Option<usize> {
        if self.a1in.len() > self.kin || self.am.is_empty() {
            self.oldest_in_a1in(pinned)
                .or_else(|| self.am.victim(pinned))
        } else {
            self.am
                .victim(pinned)
                .or_else(|| self.oldest_in_a1in(pinned))
        }
    }

    fn evicted(&mut self, frame: usize, pgno: u32) {
        if self.am.contains(frame) {
            self.am.evicted(frame, pgno);
            return;
        }
        self.a1in.retain(|&f| f != frame);
        if std::mem::take(&mut self.once[frame]) {
            return;
        }
        self.a1out.push_front(pgno);
        self.a1out_set.insert(pgno);
        if self.a1out.len() > self.kout
            && let Some(old) = self.a1out.pop_back()
        {
            self.a1out_set.remove(&old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates a pool of `frames` over a page sequence; returns hits.
    fn hits(policy: Policy, frames: usize, pages: &[u32]) -> usize {
        let mut r = policy.build(frames);
        let mut slot: Vec<Option<u32>> = vec![None; frames];
        let mut n = 0;
        for &p in pages {
            if let Some(f) = slot.iter().position(|s| *s == Some(p)) {
                r.hit(f);
                n += 1;
                continue;
            }
            let f = match slot.iter().position(Option::is_none) {
                Some(f) => f,
                None => {
                    let f = r.victim(&|_| false).unwrap();
                    r.evicted(f, slot[f].unwrap());
                    f
                }
            };
            slot[f] = Some(p);
            r.loaded(f, p);
        }
        n
    }

    #[test]
    fn lru_keeps_the_recent_pages() {
        // 1 2 3, touch 1, load 4: LRU evicts 2, so 1 and 3 still hit.
        assert_eq!(hits(Policy::Lru, 3, &[1, 2, 3, 1, 4, 1, 3]), 3);
        assert_eq!(hits(Policy::Lru, 3, &[1, 2, 3, 1, 4, 2]), 1);
    }

    #[test]
    fn clock_gives_a_second_chance() {
        // A newly loaded page starts with its bit set, as PostgreSQL's
        // usage count starts at one. Loading 4 sweeps once round,
        // clearing every bit, and takes frame 0 (page 1). Page 2 is hit
        // and set again, so loading 5 passes it by and takes page 3.
        assert_eq!(hits(Policy::Clock, 3, &[1, 2, 3, 4, 2, 5, 2]), 2);
        assert_eq!(hits(Policy::Clock, 3, &[1, 2, 3, 1, 4, 1]), 1);
    }

    #[test]
    fn two_q_protects_reused_pages_from_a_scan() {
        // Pages 1 and 2 are reused (they come back after an eviction);
        // then a scan of 100..200 passes, and 1 and 2 must still hit.
        let mut seq = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 1, 2, 1, 2];
        seq.extend(100..200);
        seq.extend([1, 2]);
        let two_q = hits(Policy::TwoQ, 8, &seq);
        let lru = hits(Policy::Lru, 8, &seq);
        assert_eq!(two_q - lru, 2);
    }

    #[test]
    fn a_read_once_scan_reuses_one_frame() {
        for p in [Policy::Lru, Policy::Clock, Policy::TwoQ] {
            let mut r = p.build(4);
            for (f, pg) in [(0, 1), (1, 2), (2, 3), (3, 4)] {
                r.loaded(f, pg);
                r.hit(f);
            }
            // A scan of 100 pages, read once: whichever frame the policy
            // gives up first, the scan keeps reusing it, so the other
            // three pages stay in the pool.
            let mut victims = std::collections::BTreeSet::new();
            for pg in 100..200 {
                let f = r.victim(&|_| false).unwrap();
                victims.insert(f);
                r.evicted(f, 0);
                r.loaded_once(f, pg);
            }
            assert_eq!(victims.len(), 1, "{}: {victims:?}", p.name());
        }
    }

    #[test]
    fn pinned_frames_are_never_victims() {
        for p in [Policy::Lru, Policy::Clock, Policy::TwoQ] {
            let mut r = p.build(2);
            r.loaded(0, 10);
            r.loaded(1, 11);
            assert_eq!(r.victim(&|f| f == 0), Some(1), "{}", p.name());
            assert_eq!(r.victim(&|_| true), None, "{}", p.name());
        }
    }
}
