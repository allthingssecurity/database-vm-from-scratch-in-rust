//! `platodb debug check`: every rule of spec 4.4 to 4.6, checked on a
//! whole file. Every page must be in exactly one place (a tree, an
//! overflow chain or the free list); every node's cells must fit its page
//! exactly; keys must be in order, inside the range their parent gives
//! them; and every leaf must be at the same depth. It also counts what it
//! sees, which `platodb debug tree` prints.

use crate::btree::MAX_DEPTH;
use crate::node::{Node, OVERFLOW_DATA};
use crate::pager::TRUNK_CAPACITY;
use crate::{Pager, StoreError};
use platodb_format::PAGE_SIZE;
use platodb_format::page::{PAGE_HEADER_LEN, PageHeader, PageType};

/// What one level of a tree holds. Level 0 is the root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Level {
    pub pages: u64,
    pub cells: u64,
    /// Bytes not in use: the gap between slots and cells, plus holes.
    pub unused: u64,
    /// Bytes of keys (leaf keys or separators) on this level.
    pub key_bytes: u64,
}

#[derive(Debug, Default)]
pub struct Report {
    pub levels: Vec<Level>,
    pub overflow_pages: u64,
    pub free_pages: u64,
    pub problems: Vec<String>,
    /// Cells in leaves: the keys of every tree checked. (Chapter 11: a
    /// file has two trees, whose leaves may be at different depths.)
    pub leaf_cells: u64,
}

impl Report {
    pub fn keys(&self) -> u64 {
        self.leaf_cells
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    None,
    Tree,
    Overflow,
    Free,
}

struct Checker<'p> {
    pager: &'p Pager,
    owner: Vec<Owner>,
    report: Report,
    leaf_depth: Option<usize>,
}

/// Checks the trees whose roots are given, and the free list, and that
/// together they account for every page of the file.
pub fn check(pager: &Pager, roots: &[u32]) -> Report {
    let mut c = Checker {
        pager,
        owner: vec![Owner::None; pager.page_count() as usize],
        report: Report::default(),
        leaf_depth: None,
    };
    for &root in roots {
        c.leaf_depth = None;
        if let Err(e) = c.node(root, 0, None, None) {
            c.problem(e.to_string());
        }
    }
    if let Err(e) = c.free_list() {
        c.problem(e.to_string());
    }
    for (pgno, o) in c.owner.iter().enumerate().skip(1) {
        if *o == Owner::None {
            let what = format!("page {pgno}: in no tree, chain or free list");
            c.report.problems.push(what);
        }
    }
    c.report
}

impl Checker<'_> {
    fn problem(&mut self, what: String) {
        self.report.problems.push(what);
    }

    /// Marks a page as used; a page used twice is a problem.
    fn claim(&mut self, pgno: u32, o: Owner) -> bool {
        match self.owner.get_mut(pgno as usize) {
            Some(slot) if pgno != 0 && *slot == Owner::None => {
                *slot = o;
                true
            }
            Some(_) if pgno != 0 => {
                self.problem(format!("page {pgno}: used twice"));
                false
            }
            _ => {
                self.problem(format!("page {pgno}: not in the file"));
                false
            }
        }
    }

    /// Checks node `pgno` at `depth`, whose keys must be >= `lo` and
    /// < `hi` (spec 4.4.4).
    fn node(
        &mut self,
        pgno: u32,
        depth: usize,
        lo: Option<&[u8]>,
        hi: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        if depth > MAX_DEPTH || !self.claim(pgno, Owner::Tree) {
            return Ok(());
        }
        let page = self.pager.get(pgno)?;
        let n = Node::read(&page[..], pgno)?;
        self.layout(&n)?;
        if self.report.levels.len() <= depth {
            self.report.levels.resize(depth + 1, Level::default());
        }
        let mut keys = Vec::with_capacity(n.cells());
        for i in 0..n.cells() {
            keys.push(n.key(i)?.to_vec());
        }
        if n.is_leaf() {
            self.report.leaf_cells += n.cells() as u64;
        }
        let lvl = &mut self.report.levels[depth];
        lvl.pages += 1;
        lvl.cells += n.cells() as u64;
        lvl.unused += n.free() as u64;
        lvl.key_bytes += keys.iter().map(|k| k.len() as u64).sum::<u64>();
        for w in keys.windows(2) {
            if w[0] >= w[1] {
                self.problem(format!("page {pgno}: keys out of order"));
            }
        }
        if let (Some(lo), Some(k)) = (lo, keys.first())
            && k.as_slice() < lo
        {
            self.problem(format!("page {pgno}: key below its range"));
        }
        if let (Some(hi), Some(k)) = (hi, keys.last())
            && k.as_slice() >= hi
        {
            self.problem(format!("page {pgno}: key above its range"));
        }
        if n.is_leaf() {
            if n.cells() == 0 && depth > 0 {
                self.problem(format!("page {pgno}: empty leaf"));
            }
            match self.leaf_depth {
                None => self.leaf_depth = Some(depth),
                Some(d) if d != depth => {
                    self.problem(format!("page {pgno}: leaf at depth {depth}"))
                }
                _ => {}
            }
            let chains: Vec<(u32, usize)> = (0..n.cells())
                .map(|i| {
                    n.leaf(i).map(|c| (c.overflow, c.value_len - c.local.len()))
                })
                .collect::<Result<_, _>>()?;
            drop(page);
            for (first, len) in chains {
                self.chain(pgno, first, len)?;
            }
            return Ok(());
        }
        let children: Vec<u32> = (0..=n.cells())
            .map(|i| n.child(i))
            .collect::<Result<_, _>>()?;
        drop(page);
        for (i, child) in children.into_iter().enumerate() {
            let lo = if i == 0 { lo } else { Some(&keys[i - 1][..]) };
            let hi = keys.get(i).map(|k| &k[..]).or(hi);
            self.node(child, depth + 1, lo, hi)?;
        }
        Ok(())
    }

    /// The cells and the holes fill the content area exactly, and no two
    /// cells overlap.
    fn layout(&mut self, n: &Node) -> Result<(), StoreError> {
        let mut spans = Vec::with_capacity(n.cells());
        for i in 0..n.cells() {
            spans.push(n.span(i)?);
        }
        spans.sort();
        let used: usize = spans.iter().map(|s| s.1).sum();
        if spans.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0) {
            self.problem(format!("page {}: cells overlap", n.pgno));
        }
        let area = PAGE_SIZE - n.h.content as usize;
        if used + n.h.holes as usize != area {
            self.problem(format!(
                "page {}: {used} bytes of cells and {} of holes in a \
                 content area of {area}",
                n.pgno, n.h.holes
            ));
        }
        Ok(())
    }

    /// An overflow chain of `len` bytes starting at `first`.
    fn chain(
        &mut self,
        leaf: u32,
        first: u32,
        len: usize,
    ) -> Result<(), StoreError> {
        let pages = len.div_ceil(OVERFLOW_DATA);
        let mut next = first;
        for _ in 0..pages {
            if next == 0 {
                self.problem(format!("page {leaf}: overflow chain too short"));
                return Ok(());
            }
            if !self.claim(next, Owner::Overflow) {
                return Ok(());
            }
            let page = self.pager.get(next)?;
            let h = PageHeader::read(&page[..], next)?;
            if h.ty != PageType::Overflow {
                self.problem(format!(
                    "page {next}: {} page in a chain",
                    h.ty.name()
                ));
                return Ok(());
            }
            self.report.overflow_pages += 1;
            next = h.link;
        }
        if next != 0 {
            self.problem(format!("page {leaf}: overflow chain too long"));
        }
        Ok(())
    }

    /// The free list: trunk pages and the page numbers they hold, and the
    /// count in the file header.
    fn free_list(&mut self) -> Result<(), StoreError> {
        let h = self.pager.header();
        let mut next = h.freelist_head;
        let mut count = 0u64;
        while next != 0 {
            if !self.claim(next, Owner::Free) {
                return Ok(());
            }
            count += 1;
            let page = self.pager.get(next)?;
            let t = PageHeader::read(&page[..], next)?;
            if t.ty != PageType::FreeTrunk || t.cells as usize > TRUNK_CAPACITY
            {
                self.problem(format!("page {next}: not a free-list trunk"));
                return Ok(());
            }
            let entries: Vec<u32> = (0..t.cells as usize)
                .map(|i| {
                    let at = PAGE_HEADER_LEN + 4 * i;
                    u32::from_le_bytes(page[at..at + 4].try_into().unwrap())
                })
                .collect();
            drop(page);
            for e in entries {
                if self.claim(e, Owner::Free) {
                    count += 1;
                }
            }
            next = t.link;
        }
        self.report.free_pages = count;
        if count != h.freelist_count as u64 {
            self.problem(format!(
                "free list holds {count} pages, the header says {}",
                h.freelist_count
            ));
        }
        Ok(())
    }
}
