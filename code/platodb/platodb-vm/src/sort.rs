//! The sorter (spec 2.3.1, 11.10; chapter 14): a cursor over pairs that
//! a run puts in any order and reads back in key order. Pairs with equal
//! keys come back in the order they were put: the sort is stable.
//!
//! While the pairs fit in the run's sort memory they stay in memory and
//! are sorted there when the run first reads. When they do not, the
//! pairs in memory are sorted and written to a scratch file the host
//! gives (a *run*, in the old sense of the word: a sorted stretch), and
//! memory starts again empty. Reading then merges all the runs at once:
//! each run is sorted, so the smallest pair overall is the smallest of
//! the runs' first pairs, and a heap finds it. This is the external
//! merge sort of every database since the 1960s, in its simplest form:
//! one pass of merging, however many runs there are.
//!
//! Every count here is a function of the pairs and the budget alone, so
//! `platodb` on any machine spills the same runs and pages.
//!
//! Chapter 23 adds the **top-N** sorter, for `ORDER BY ... LIMIT n`: it
//! keeps only the first `n` pairs in key order and drops the others as
//! they come, in a heap whose largest pair is the one to drop next. Its
//! `n` pairs never spill (the planner asks for one only when `n` is at
//! most `TOP_MAX`), and they come back exactly as the first `n` pairs of
//! a full sort would: ties are broken by the order the pairs came in.

use crate::eval::{Fault, fault};
use crate::host::Host;
use platodb_format::varint;
use platodb_store::VfsFile;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Bytes a pair costs the budget beyond its key and value: the slice
/// headers and the order number. A fixed number, the same on every
/// platform, so the moment a sorter spills is too (spec 11.10).
pub const PAIR_COST: usize = 32;

/// The unit of a scratch file: runs are written and read in pages.
pub const PAGE: usize = 4096;

/// What a sorter did, for `Stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SortStats {
    pub pairs: u64,
    /// Chapter 23: pairs a top-N sorter dropped.
    pub dropped: u64,
    pub runs: u64,
    pub pages_written: u64,
    pub pages_read: u64,
}

type Pair = (Vec<u8>, Vec<u8>);

/// A run's next pair in the merge: key, run number, value. The heap
/// orders by key, then run number.
type Head = Reverse<(Vec<u8>, usize, Vec<u8>)>;

/// One sorted run in a scratch file.
struct RunFile {
    file: Box<dyn VfsFile>,
    len: u64,
}

/// A reader of one run: one page in memory at a time.
struct Reader {
    run: usize,
    page: Vec<u8>,
    at: usize,
    /// Offset of the next page to read.
    next: u64,
}

/// The most pairs a top-N sorter keeps (spec 2.3.1).
pub const TOP_MAX: u64 = 10_000;

pub struct Sorter {
    budget: usize,
    /// Chapter 23: a top-N sorter's `n`, and its heap of (key, order
    /// number, value), the largest on top.
    cap: Option<usize>,
    heap: BinaryHeap<(Vec<u8>, u64, Vec<u8>)>,
    used: usize,
    mem: Vec<Pair>,
    runs: Vec<RunFile>,
    /// Set once the run reads: what `first` and `next` walk.
    read: Option<Read>,
    pub stats: SortStats,
}

enum Read {
    /// Everything fit: the pairs, sorted, and the place of the cursor.
    Memory(usize),
    /// The merge: a heap of each run's next pair (key, run number),
    /// and the readers. Ties go to the lower run number, which holds
    /// the earlier pairs, so the merge is stable too.
    Merge {
        heap: BinaryHeap<Head>,
        readers: Vec<Reader>,
        current: Option<Pair>,
    },
}

impl Sorter {
    pub fn new(budget: u64) -> Sorter {
        Sorter {
            budget: usize::try_from(budget).unwrap_or(usize::MAX),
            cap: None,
            heap: BinaryHeap::new(),
            used: 0,
            mem: Vec::new(),
            runs: Vec::new(),
            read: None,
            stats: SortStats::default(),
        }
    }

    /// Chapter 23: a sorter that keeps only the first `n` pairs.
    pub fn top(budget: u64, n: u64) -> Sorter {
        let mut s = Sorter::new(budget);
        s.cap = Some(usize::try_from(n.min(TOP_MAX)).unwrap_or(0));
        s
    }

    /// `put`: one more pair, before the first `first`.
    pub fn put(
        &mut self,
        k: &[u8],
        v: &[u8],
        host: &mut dyn Host,
    ) -> Result<(), Fault> {
        if self.read.is_some() {
            return Err(fault(
                "55000",
                "a sorter takes no pairs once it has been read",
            ));
        }
        if let Some(n) = self.cap {
            self.stats.pairs += 1;
            let seq = self.stats.pairs;
            // Past the n-th pair so far: dropped, and never needed.
            if self.heap.len() == n {
                match self.heap.peek() {
                    Some(top) if (k, seq) < (top.0.as_slice(), top.1) => {
                        self.heap.pop();
                    }
                    _ => {
                        self.stats.dropped += 1;
                        return Ok(());
                    }
                }
                self.stats.dropped += 1;
            }
            self.heap.push((k.to_vec(), seq, v.to_vec()));
            return Ok(());
        }
        let cost = k.len() + v.len() + PAIR_COST;
        if self.used + cost > self.budget && !self.mem.is_empty() {
            self.spill(host)?;
        }
        self.used += cost;
        self.mem.push((k.to_vec(), v.to_vec()));
        self.stats.pairs += 1;
        Ok(())
    }

    /// The pairs in memory, sorted, to a new run in a scratch file.
    fn spill(&mut self, host: &mut dyn Host) -> Result<(), Fault> {
        // A stable sort: equal keys keep the order they came in.
        self.mem.sort_by(|a, b| a.0.cmp(&b.0));
        let file = host.scratch().map_err(io)?;
        let mut page = Vec::with_capacity(PAGE);
        let mut off = 0u64;
        for (k, v) in self.mem.drain(..) {
            varint::put(&mut page, k.len() as u64);
            page.extend_from_slice(&k);
            varint::put(&mut page, v.len() as u64);
            page.extend_from_slice(&v);
            while page.len() >= PAGE {
                file.write_at(&page[..PAGE], off).map_err(io)?;
                page.drain(..PAGE);
                off += PAGE as u64;
                self.stats.pages_written += 1;
            }
        }
        if !page.is_empty() {
            file.write_at(&page, off).map_err(io)?;
            off += page.len() as u64;
            self.stats.pages_written += 1;
        }
        self.runs.push(RunFile { file, len: off });
        self.stats.runs += 1;
        self.used = 0;
        Ok(())
    }

    /// `first`: sorts (or starts the merge) and stands on the smallest
    /// pair; false if there are none. A second `first` reads again from
    /// the start.
    pub fn first(&mut self, host: &mut dyn Host) -> Result<bool, Fault> {
        if self.read.is_none() && self.cap.is_some() {
            let kept = std::mem::take(&mut self.heap).into_sorted_vec();
            self.mem = kept.into_iter().map(|(k, _, v)| (k, v)).collect();
        }
        if self.read.is_none() {
            if self.runs.is_empty() {
                self.mem.sort_by(|a, b| a.0.cmp(&b.0));
            } else if !self.mem.is_empty() {
                // What is left in memory is the last run.
                self.spill(host)?;
            }
        }
        if self.runs.is_empty() {
            self.read = Some(Read::Memory(0));
            return Ok(!self.mem.is_empty());
        }
        let mut readers: Vec<Reader> = (0..self.runs.len())
            .map(|run| Reader {
                run,
                page: Vec::new(),
                at: 0,
                next: 0,
            })
            .collect();
        let mut heap = BinaryHeap::new();
        for r in &mut readers {
            if let Some((k, v)) = self.pull(r)? {
                heap.push(Reverse((k, r.run, v)));
            }
        }
        self.read = Some(Read::Merge {
            heap,
            readers,
            current: None,
        });
        self.next()
    }

    /// `next`: the following pair; false past the last.
    pub fn next(&mut self) -> Result<bool, Fault> {
        let mut read = self.read.take().expect("first came before next");
        let on = match &mut read {
            Read::Memory(i) => {
                if *i < self.mem.len() {
                    *i += 1;
                }
                *i < self.mem.len()
            }
            Read::Merge {
                heap,
                readers,
                current,
            } => match heap.pop() {
                None => {
                    *current = None;
                    false
                }
                Some(Reverse((k, run, v))) => {
                    if let Some((k2, v2)) = self.pull(&mut readers[run])? {
                        heap.push(Reverse((k2, run, v2)));
                    }
                    *current = Some((k, v));
                    true
                }
            },
        };
        self.read = Some(read);
        Ok(on)
    }

    /// The pair the sorter stands on.
    pub fn current(&self) -> Option<(&[u8], &[u8])> {
        match self.read.as_ref()? {
            Read::Memory(i) => {
                self.mem.get(*i).map(|(k, v)| (k.as_slice(), v.as_slice()))
            }
            Read::Merge { current, .. } => {
                current.as_ref().map(|(k, v)| (k.as_slice(), v.as_slice()))
            }
        }
    }

    /// The next pair of one run, reading a page when the one in memory
    /// is used up.
    fn pull(&mut self, r: &mut Reader) -> Result<Option<Pair>, Fault> {
        let len = self.runs[r.run].len;
        let mut take = |n: usize, r: &mut Reader| -> Result<Vec<u8>, Fault> {
            let mut out = Vec::with_capacity(n);
            while out.len() < n {
                if r.at == r.page.len() {
                    self.fill(r, len)?;
                }
                let k = (n - out.len()).min(r.page.len() - r.at);
                out.extend_from_slice(&r.page[r.at..r.at + k]);
                r.at += k;
            }
            Ok(out)
        };
        let consumed = r.next - (r.page.len() - r.at) as u64;
        if consumed >= len {
            return Ok(None);
        }
        let klen = read_varint(&mut take, r)?;
        let k = take(klen, r)?;
        let vlen = read_varint(&mut take, r)?;
        let v = take(vlen, r)?;
        Ok(Some((k, v)))
    }

    fn fill(&mut self, r: &mut Reader, len: u64) -> Result<(), Fault> {
        let n = (len - r.next).min(PAGE as u64) as usize;
        if n == 0 {
            return Err(fault("XX001", "a sorter run is cut"));
        }
        let mut page = vec![0u8; n];
        let run = &self.runs[r.run];
        run.file.read_at(&mut page, r.next).map_err(io)?;
        r.next += n as u64;
        r.page = page;
        r.at = 0;
        self.stats.pages_read += 1;
        Ok(())
    }
}

/// A varint, one byte at a time through `take`.
fn read_varint(
    take: &mut impl FnMut(usize, &mut Reader) -> Result<Vec<u8>, Fault>,
    r: &mut Reader,
) -> Result<usize, Fault> {
    let mut bytes = Vec::new();
    loop {
        let b = take(1, r)?[0];
        bytes.push(b);
        if b & 0x80 == 0 || bytes.len() == 10 {
            break;
        }
    }
    let mut pos = 0;
    let n = varint::get(&bytes, &mut pos)
        .map_err(|e| fault("XX001", format!("a sorter run: {e}")))?;
    usize::try_from(n).map_err(|_| fault("XX001", "a sorter run: length"))
}

fn io(e: std::io::Error) -> Fault {
    fault("58030", format!("sorter scratch file: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Fixed;

    fn host() -> Fixed {
        Fixed {
            now: 0,
            seed: 0,
            fuel: 0,
        }
    }

    /// The same pairs come back in the same order whatever the budget:
    /// all in memory, or spilled to many runs.
    #[test]
    fn spilling_changes_nothing_but_the_counts() {
        let pairs: Vec<Pair> = (0..2000u32)
            .map(|i| {
                let k = ((i * 7919) % 100).to_be_bytes().to_vec();
                (k, i.to_be_bytes().to_vec())
            })
            .collect();
        let mut out = Vec::new();
        for budget in [1 << 30, 10_000, 100] {
            let mut s = Sorter::new(budget);
            let mut h = host();
            for (k, v) in &pairs {
                s.put(k, v, &mut h).ok().unwrap();
            }
            let mut got = Vec::new();
            let mut on = s.first(&mut h).ok().unwrap();
            while on {
                let (k, v) = s.current().unwrap();
                got.push((k.to_vec(), v.to_vec()));
                on = s.next().ok().unwrap();
            }
            assert_eq!(got.len(), pairs.len());
            out.push((got, s.stats));
        }
        let mut want = pairs.clone();
        want.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(out[0].0, want);
        assert_eq!(out[1].0, want);
        assert_eq!(out[2].0, want);
        assert_eq!(out[0].1.runs, 0);
        assert!(out[1].1.runs > 1 && out[2].1.runs > out[1].1.runs);
    }
}
