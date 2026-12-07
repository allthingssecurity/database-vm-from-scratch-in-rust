//! The hash table (spec 2.3.2, 11.10; chapter 15): a cursor over pairs
//! that a run puts in any order and then finds by key. It is the build
//! side of a hash join: `put` adds a pair, `seek_eq` stands on the first
//! pair with a key, `next` on the next pair with the same key.
//!
//! The table keeps its pairs in memory while they fit in the run's
//! query memory (the sorter's budget, spec 13.2.4). When they do not,
//! it splits the keys into **batches** by a hash of the key: batch
//! `crc32c(key) % batches`, the number of batches a power of two that
//! doubles each time the batch in memory outgrows the budget. Batch 0
//! stays in memory; the pairs of the others go to scratch files. A
//! probe whose key belongs to another batch finds nothing now, and
//! `next_batch` loads the next batch, so the program runs its probe
//! side once per batch. PostgreSQL's hybrid hash join writes the probe
//! rows of later batches to files instead; we read the probe side again,
//! which needs no file for it and no way to put a row back together.
//!
//! The hash is CRC32C, so every build splits the same keys into the
//! same batches, and the order of pairs with one key is the order they
//! were put: a run's rows do not depend on the platform (spec 11.10).

use crate::eval::{Fault, fault};
use crate::host::Host;
use crate::sort::{PAGE, PAIR_COST};
use platodb_format::{crc32c, varint};
use platodb_store::VfsFile;
use std::collections::HashMap;

/// Batches never go past this: a key that alone outgrows the budget
/// cannot be split by more batches, so its batch stays in memory.
pub const MAX_BATCHES: u32 = 1024;

/// What a hash table did, for `Stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HashStats {
    pub pairs: u64,
    pub batches: u64,
    pub pages_written: u64,
    pub pages_read: u64,
}

type Pair = (Vec<u8>, Vec<u8>);

/// The pairs of one batch on file, and the last page not yet written.
struct BatchFile {
    file: Box<dyn VfsFile>,
    len: u64,
    tail: Vec<u8>,
}

pub struct HashTable {
    budget: usize,
    used: usize,
    batches: u32,
    /// The batch in memory.
    current: u32,
    mem: Vec<Pair>,
    /// Key to the places of its pairs in `mem`, in the order put. Only
    /// looked up, never walked: its order cannot reach a result.
    index: HashMap<Vec<u8>, Vec<u32>>,
    files: Vec<Option<BatchFile>>,
    /// Set by the first probe: no more pairs.
    probing: bool,
    /// The pairs of the key the cursor stands on, and where it is.
    at: Option<(Vec<u32>, usize)>,
    pub stats: HashStats,
}

fn batch_of(k: &[u8], batches: u32) -> u32 {
    crc32c::checksum(k) & (batches - 1)
}

impl HashTable {
    pub fn new(budget: u64) -> HashTable {
        HashTable {
            budget: usize::try_from(budget).unwrap_or(usize::MAX),
            used: 0,
            batches: 1,
            current: 0,
            mem: Vec::new(),
            index: HashMap::new(),
            files: Vec::new(),
            probing: false,
            at: None,
            stats: HashStats {
                batches: 1,
                ..HashStats::default()
            },
        }
    }

    /// `put`: one more pair, before the first probe.
    pub fn put(
        &mut self,
        k: &[u8],
        v: &[u8],
        host: &mut dyn Host,
    ) -> Result<(), Fault> {
        if self.probing {
            return Err(fault(
                "55000",
                "a hash table takes no pairs once it has been probed",
            ));
        }
        self.stats.pairs += 1;
        let b = batch_of(k, self.batches);
        if b != self.current {
            return self.append(b, k, v, host);
        }
        self.keep(k.to_vec(), v.to_vec());
        while self.used > self.budget && self.batches < MAX_BATCHES {
            self.split(host)?;
        }
        Ok(())
    }

    fn keep(&mut self, k: Vec<u8>, v: Vec<u8>) {
        self.used += k.len() + v.len() + PAIR_COST;
        let i = self.mem.len() as u32;
        self.index.entry(k.clone()).or_default().push(i);
        self.mem.push((k, v));
    }

    /// Twice the batches: the pairs in memory that now belong to another
    /// batch go to its file.
    fn split(&mut self, host: &mut dyn Host) -> Result<(), Fault> {
        self.batches *= 2;
        self.stats.batches = u64::from(self.batches);
        let mem = std::mem::take(&mut self.mem);
        self.index.clear();
        self.used = 0;
        for (k, v) in mem {
            let b = batch_of(&k, self.batches);
            if b == self.current {
                self.keep(k, v);
            } else {
                self.append(b, &k, &v, host)?;
            }
        }
        Ok(())
    }

    /// One pair at the end of batch `b`'s file, a page at a time.
    fn append(
        &mut self,
        b: u32,
        k: &[u8],
        v: &[u8],
        host: &mut dyn Host,
    ) -> Result<(), Fault> {
        let b = b as usize;
        if self.files.len() <= b {
            self.files.resize_with(b + 1, || None);
        }
        if self.files[b].is_none() {
            self.files[b] = Some(BatchFile {
                file: host.scratch().map_err(io)?,
                len: 0,
                tail: Vec::with_capacity(PAGE),
            });
        }
        let f = self.files[b].as_mut().expect("just made");
        varint::put(&mut f.tail, k.len() as u64);
        f.tail.extend_from_slice(k);
        varint::put(&mut f.tail, v.len() as u64);
        f.tail.extend_from_slice(v);
        while f.tail.len() >= PAGE {
            f.file.write_at(&f.tail[..PAGE], f.len).map_err(io)?;
            f.tail.drain(..PAGE);
            f.len += PAGE as u64;
            self.stats.pages_written += 1;
        }
        Ok(())
    }

    /// The rest of every file's last page, once the build is over.
    fn flush(&mut self) -> Result<(), Fault> {
        for f in self.files.iter_mut().flatten() {
            if !f.tail.is_empty() {
                f.file.write_at(&f.tail, f.len).map_err(io)?;
                f.len += f.tail.len() as u64;
                f.tail.clear();
                self.stats.pages_written += 1;
            }
        }
        Ok(())
    }

    /// `seek_eq`: stands on the first pair with key `k` in the batch in
    /// memory; false if there is none, or if `k` is another batch's.
    pub fn seek(&mut self, k: &[u8]) -> Result<bool, Fault> {
        if !self.probing {
            self.probing = true;
            self.flush()?;
        }
        self.at = None;
        if batch_of(k, self.batches) != self.current {
            return Ok(false);
        }
        match self.index.get(k) {
            Some(places) => {
                self.at = Some((places.clone(), 0));
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `next`: the next pair with the same key; false past the last.
    pub fn next(&mut self) -> bool {
        match &mut self.at {
            Some((places, i)) if *i + 1 < places.len() => {
                *i += 1;
                true
            }
            _ => {
                self.at = None;
                false
            }
        }
    }

    /// The pair the cursor stands on.
    pub fn current(&self) -> Option<(&[u8], &[u8])> {
        let (places, i) = self.at.as_ref()?;
        let (k, v) = &self.mem[places[*i] as usize];
        Some((k, v))
    }

    /// `next_batch`: the next batch into memory; true if there was one.
    /// After the last, batch 0 comes back and the answer is false, so a
    /// join with two hash tables can go round the inner one again.
    pub fn next_batch(&mut self, host: &mut dyn Host) -> Result<bool, Fault> {
        if self.batches == 1 {
            return Ok(false);
        }
        if !self.probing {
            self.probing = true;
            self.flush()?;
        }
        self.at = None;
        // Batch 0 was never on file: it goes there before it leaves.
        if self.current == 0 && self.files.first().is_none_or(Option::is_none) {
            let mem = std::mem::take(&mut self.mem);
            for (k, v) in &mem {
                self.append(0, k, v, host)?;
            }
            if mem.is_empty() {
                // An empty batch 0 still gets a file, so it is loaded
                // (as nothing) like any other.
                self.files.resize_with(self.files.len().max(1), || None);
                self.files[0] = Some(BatchFile {
                    file: host.scratch().map_err(io)?,
                    len: 0,
                    tail: Vec::new(),
                });
            }
            self.flush()?;
        }
        self.current = (self.current + 1) % self.batches;
        self.load(self.current, host)?;
        Ok(self.current != 0)
    }

    /// Batch `b` from its file into memory. A pair written there before
    /// the batches last doubled may belong to a later batch now: it moves
    /// to that batch's file, as PostgreSQL moves tuples between batches.
    fn load(&mut self, b: u32, host: &mut dyn Host) -> Result<(), Fault> {
        self.flush()?;
        self.mem.clear();
        self.index.clear();
        self.used = 0;
        let Some(Some(f)) = self.files.get(b as usize) else {
            return Ok(());
        };
        let mut bytes = Vec::with_capacity(f.len as usize);
        let mut off = 0u64;
        while off < f.len {
            let n = (f.len - off).min(PAGE as u64) as usize;
            let mut page = vec![0u8; n];
            f.file.read_at(&mut page, off).map_err(io)?;
            bytes.extend_from_slice(&page);
            off += n as u64;
            self.stats.pages_read += 1;
        }
        let mut pos = 0;
        let mut moved = false;
        while pos < bytes.len() {
            let k = take(&bytes, &mut pos)?;
            let v = take(&bytes, &mut pos)?;
            match batch_of(&k, self.batches) {
                x if x == b => self.keep(k, v),
                x => {
                    self.append(x, &k, &v, host)?;
                    moved = true;
                }
            }
        }
        if moved {
            // The file keeps only its own pairs, for the next time round.
            self.files[b as usize] = None;
            let mem = std::mem::take(&mut self.mem);
            for (k, v) in &mem {
                self.append(b, k, v, host)?;
            }
            self.mem = mem;
            self.flush()?;
        }
        Ok(())
    }
}

/// One length-prefixed field of a batch file.
fn take(b: &[u8], pos: &mut usize) -> Result<Vec<u8>, Fault> {
    let cut = || fault("XX001", "a hash batch file is cut");
    let n = varint::get(b, pos).map_err(|_| cut())?;
    let n = usize::try_from(n).map_err(|_| cut())?;
    let end = pos
        .checked_add(n)
        .filter(|&e| e <= b.len())
        .ok_or_else(cut)?;
    let out = b[*pos..end].to_vec();
    *pos = end;
    Ok(out)
}

fn io(e: std::io::Error) -> Fault {
    fault("58030", format!("hash table scratch file: {e}"))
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

    /// Every key finds the same pairs, in the order put, whatever the
    /// budget: in one batch, or in many, each probed in its own pass.
    /// A second round of passes (the inner table of two hash joins goes
    /// round once per batch of the outer one) finds them again.
    #[test]
    fn batches_change_nothing_but_the_passes() {
        let pairs: Vec<Pair> = (0..3000u32)
            .map(|i| {
                let k = ((i * 7919) % 500).to_be_bytes().to_vec();
                (k, i.to_be_bytes().to_vec())
            })
            .collect();
        let mut out = Vec::new();
        for budget in [1 << 30, 20_000, 1_000] {
            let mut t = HashTable::new(budget);
            let mut h = host();
            for (k, v) in &pairs {
                t.put(k, v, &mut h).ok().unwrap();
            }
            let mut rounds = Vec::new();
            for _ in 0..2 {
                let mut got = Vec::new();
                let mut passes = 0;
                loop {
                    passes += 1;
                    for key in 0..600u32 {
                        let k = key.to_be_bytes();
                        let mut on = t.seek(&k).ok().unwrap();
                        while on {
                            let (k, v) = t.current().unwrap();
                            got.push((k.to_vec(), v.to_vec()));
                            on = t.next();
                        }
                    }
                    if !t.next_batch(&mut h).ok().unwrap() {
                        break;
                    }
                }
                got.sort();
                assert_eq!(passes as u64, t.stats.batches);
                rounds.push(got);
            }
            assert_eq!(rounds[0], rounds[1]);
            out.push((rounds.swap_remove(0), t.stats));
        }
        let mut want = pairs.clone();
        want.sort();
        for (got, _) in &out {
            assert_eq!(*got, want);
        }
        assert_eq!(out[0].1.batches, 1);
        assert!(out[1].1.batches > 1 && out[2].1.batches > out[1].1.batches);
        assert!(out[2].1.pages_written > 0 && out[2].1.pages_read > 0);
    }
}
