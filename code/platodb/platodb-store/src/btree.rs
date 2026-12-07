//! The B+tree (spec 4.4): keys and values in the leaves, separators and
//! child pointers in the interior pages, every leaf at the same depth.
//! Keys are byte strings compared with memcmp; chapter 3's encoding makes
//! that the order of the values they encode.
//!
//! The root page of a tree never moves. When the root is full it is
//! copied into a new child and becomes an interior page above it (what
//! SQLite's `balance_deeper` does), so whatever records the root, the
//! file header or chapter 12's catalog, never has to change.

use crate::node::{self, MAX_CELL, MAX_VALUE, Node, OVERFLOW_DATA, USABLE};
use crate::{Pager, StoreError};
use platodb_format::key::MAX_KEY_LEN;
use platodb_format::page::{PAGE_HEADER_LEN, PageHeader, PageType};

/// A tree deeper than this is taken to be corrupt: a page that is its own
/// ancestor would otherwise make a search loop forever. SQLite uses the
/// same bound, BTCURSOR_MAX_DEPTH (20).
pub const MAX_DEPTH: usize = 20;

/// Two choices that change the shape of the tree but never its contents;
/// both are on by default, and `platodb debug load` can turn them off to
/// measure what they are worth.
#[derive(Debug, Clone, Copy)]
pub struct Tuning {
    /// Separators as short as possible (a "simple prefix B-tree").
    pub suffix_truncation: bool,
    /// A page that overflows at the right end of the tree keeps all its
    /// cells and the new cell starts a new page (SQLite's balance_quick).
    pub append_split: bool,
}

impl Default for Tuning {
    fn default() -> Tuning {
        Tuning {
            suffix_truncation: true,
            append_split: true,
        }
    }
}

pub struct BTree<'p> {
    pub(crate) pager: &'p Pager,
    pub(crate) root: u32,
    tuning: Tuning,
}

/// One interior page on the way down: its number and the child taken.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Step {
    pub pgno: u32,
    pub idx: usize,
}

fn corrupt(page: u32, what: impl Into<String>) -> StoreError {
    StoreError::Corrupt {
        page,
        what: what.into(),
    }
}

impl<'p> BTree<'p> {
    /// A new, empty tree: one leaf page, which is its root for good.
    pub fn create(pager: &'p Pager) -> Result<BTree<'p>, StoreError> {
        let root = pager.allocate(PageType::Leaf)?.pgno();
        Ok(BTree::open(pager, root))
    }

    pub fn open(pager: &'p Pager, root: u32) -> BTree<'p> {
        BTree {
            pager,
            root,
            tuning: Tuning::default(),
        }
    }

    pub fn with_tuning(mut self, tuning: Tuning) -> BTree<'p> {
        self.tuning = tuning;
        self
    }

    pub fn root(&self) -> u32 {
        self.root
    }

    pub fn pager(&self) -> &'p Pager {
        self.pager
    }

    /// Gives every page of the tree back to the free list: its interior
    /// pages, its leaves, their overflow chains and the root (chapter 12:
    /// dropping a keyspace). Returns the number of pages freed. The tree
    /// must not be used afterwards.
    pub fn destroy(self) -> Result<u32, StoreError> {
        let mut freed = 0;
        let mut todo = vec![(self.root, 0usize)];
        while let Some((pgno, depth)) = todo.pop() {
            if depth > MAX_DEPTH {
                return Err(corrupt(pgno, "tree deeper than 20 levels"));
            }
            let (children, chains) = {
                let page = self.pager.get(pgno)?;
                let n = Node::read(&page[..], pgno)?;
                if n.is_leaf() {
                    let chains: Vec<(u32, usize)> = (0..n.cells())
                        .map(|i| {
                            n.leaf(i).map(|c| {
                                (c.overflow, c.value_len - c.local.len())
                            })
                        })
                        .collect::<Result<_, _>>()?;
                    (Vec::new(), chains)
                } else {
                    let kids: Vec<u32> = (0..=n.cells())
                        .map(|i| n.child(i))
                        .collect::<Result<_, _>>()?;
                    (kids, Vec::new())
                }
            };
            for (first, len) in chains {
                freed += self.free_chain(pgno, first, len)?;
            }
            todo.extend(children.into_iter().map(|c| (c, depth + 1)));
            self.pager.free(pgno)?;
            freed += 1;
        }
        Ok(freed)
    }

    /// Frees an overflow chain of `len` bytes that starts at `next`.
    fn free_chain(
        &self,
        leaf: u32,
        mut next: u32,
        len: usize,
    ) -> Result<u32, StoreError> {
        let pages = len.div_ceil(OVERFLOW_DATA);
        // Exactly this many pages: a longer chain is corrupt, and must
        // not make us free pages that belong to someone else.
        for _ in 0..pages {
            if next == 0 {
                return Err(corrupt(leaf, "overflow chain ends early"));
            }
            let link = {
                let page = self.pager.get(next)?;
                let h = PageHeader::read(&page[..], next)?;
                if h.ty != PageType::Overflow {
                    let what = format!("{} page in a chain", h.ty.name());
                    return Err(corrupt(next, what));
                }
                h.link
            };
            self.pager.free(next)?;
            next = link;
        }
        Ok(pages as u32)
    }

    /// Walks from the root to the leaf that covers `key`. Returns the
    /// interior pages passed (with the child taken) and the leaf.
    pub(crate) fn descend(
        &self,
        key: &[u8],
    ) -> Result<(Vec<Step>, u32), StoreError> {
        let mut path = Vec::new();
        let mut pgno = self.root;
        loop {
            let page = self.pager.get(pgno)?;
            let n = Node::read(&page[..], pgno)?;
            if n.is_leaf() {
                return Ok((path, pgno));
            }
            if path.len() == MAX_DEPTH {
                return Err(corrupt(pgno, "tree deeper than 20 levels"));
            }
            let idx = n.route(key)?;
            path.push(Step { pgno, idx });
            pgno = n.child(idx)?;
        }
    }

    /// The value stored under `key`, if any.
    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        let (_, leaf) = self.descend(key)?;
        let page = self.pager.get(leaf)?;
        let n = Node::read(&page[..], leaf)?;
        match n.search(key)? {
            Ok(i) => Ok(Some(self.read_value(&n, i, false)?)),
            Err(_) => Ok(None),
        }
    }

    /// The whole value of leaf cell `i`: the local part, then the
    /// overflow chain (spec 4.5).
    pub(crate) fn read_value(
        &self,
        n: &Node,
        i: usize,
        once: bool,
    ) -> Result<Vec<u8>, StoreError> {
        let c = n.leaf(i)?;
        let mut v = Vec::with_capacity(c.value_len.min(1 << 20));
        v.extend_from_slice(c.local);
        let mut next = c.overflow;
        while v.len() < c.value_len {
            if next == 0 {
                return Err(corrupt(n.pgno, "overflow chain ends early"));
            }
            let page = if once {
                self.pager.get_once(next)?
            } else {
                self.pager.get(next)?
            };
            let h = PageHeader::read(&page[..], next)?;
            if h.ty != PageType::Overflow {
                let what = format!("{} page in an overflow chain", h.ty.name());
                return Err(corrupt(next, what));
            }
            let take = (c.value_len - v.len()).min(OVERFLOW_DATA);
            v.extend_from_slice(&page[PAGE_HEADER_LEN..PAGE_HEADER_LEN + take]);
            next = h.link;
        }
        Ok(v)
    }

    /// Stores `value` under `key`, replacing any value there. Returns
    /// whether a value was replaced.
    pub fn put(&self, key: &[u8], value: &[u8]) -> Result<bool, StoreError> {
        if key.len() > MAX_KEY_LEN {
            return Err(StoreError::KeyTooLong { len: key.len() });
        }
        if value.len() > MAX_VALUE {
            return Err(StoreError::ValueTooLong { len: value.len() });
        }
        let (path, leaf) = self.descend(key)?;
        let found = {
            let page = self.pager.get(leaf)?;
            Node::read(&page[..], leaf)?.search(key)?
        };
        let idx = match found {
            Ok(i) => {
                self.remove_cell(leaf, i)?;
                i
            }
            Err(i) => i,
        };
        let cell = self.leaf_cell(key, value)?;
        self.insert_cell(path, leaf, idx, cell)?;
        Ok(found.is_ok())
    }

    /// Builds the leaf cell for a key and value, writing the part of the
    /// value that does not stay in the cell to new overflow pages.
    fn leaf_cell(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        let (local, spills) = node::local_len(key.len(), value.len());
        let mut first = 0;
        if spills {
            let mut prev: Option<crate::PageMut> = None;
            for chunk in value[local..].chunks(OVERFLOW_DATA) {
                let mut page = self.pager.allocate(PageType::Overflow)?;
                page[PAGE_HEADER_LEN..PAGE_HEADER_LEN + chunk.len()]
                    .copy_from_slice(chunk);
                match prev.as_mut() {
                    None => first = page.pgno(),
                    Some(p) => {
                        let mut h = PageHeader::read(&p[..], p.pgno())?;
                        h.link = page.pgno();
                        h.write(&mut p[..]);
                    }
                }
                prev = Some(page);
            }
        }
        Ok(node::leaf_cell(key, value.len(), &value[..local], first))
    }

    /// Removes the key, freeing its overflow pages and any page left
    /// empty. Returns whether the key was there.
    pub fn delete(&self, key: &[u8]) -> Result<bool, StoreError> {
        let (mut path, leaf) = self.descend(key)?;
        let (i, left) = {
            let page = self.pager.get(leaf)?;
            let n = Node::read(&page[..], leaf)?;
            match n.search(key)? {
                Ok(i) => (i, n.cells() - 1),
                Err(_) => return Ok(false),
            }
        };
        self.remove_cell(leaf, i)?;
        if left == 0 && leaf != self.root {
            // Only an empty page leaves the tree; pages are never merged
            // (PostgreSQL's nbtree does the same, spec 4.4.5).
            self.pager.free(leaf)?;
            self.remove_child(&mut path)?;
        }
        self.shrink_root()?;
        Ok(true)
    }

    /// Removes leaf cell `i` and frees its overflow chain.
    fn remove_cell(&self, leaf: u32, i: usize) -> Result<(), StoreError> {
        let (next, len) = {
            let page = self.pager.get(leaf)?;
            let c = Node::read(&page[..], leaf)?.leaf(i)?;
            (c.overflow, c.value_len - c.local.len())
        };
        let mut page = self.pager.get_mut(leaf)?;
        node::remove(&mut page[..], leaf, i)?;
        drop(page);
        self.free_chain(leaf, next, len).map(|_| ())
    }

    /// The child at the end of `path` has been freed: takes it out of its
    /// parent, and frees the parent too if that leaves it with no child.
    fn remove_child(&self, path: &mut Vec<Step>) -> Result<(), StoreError> {
        while let Some(Step { pgno, idx }) = path.pop() {
            let mut page = self.pager.get_mut(pgno)?;
            let n = Node::read(&page[..], pgno)?;
            let cells = n.cells();
            if idx < cells {
                // Child idx and the separator after it go; child idx+1
                // now also covers the (empty) range child idx had.
                node::remove(&mut page[..], pgno, idx)?;
                return Ok(());
            }
            if cells > 0 {
                // The right-most child went: the last cell's child takes
                // its place, and the last separator goes.
                let last = n.child(cells - 1)?;
                node::remove(&mut page[..], pgno, cells - 1)?;
                node::set_child(&mut page[..], pgno, cells - 1, last)?;
                return Ok(());
            }
            // That was the only child.
            drop(page);
            if pgno == self.root {
                let mut page = self.pager.get_mut(pgno)?;
                node::rebuild(&mut page[..], PageType::Leaf, &[], 0);
                return Ok(());
            }
            self.pager.free(pgno)?;
        }
        Ok(())
    }

    /// An interior root with a single child is replaced by that child's
    /// content, and the child is freed: the tree gets one level shorter.
    fn shrink_root(&self) -> Result<(), StoreError> {
        loop {
            let child = {
                let page = self.pager.get(self.root)?;
                let n = Node::read(&page[..], self.root)?;
                if n.is_leaf() || n.cells() > 0 {
                    return Ok(());
                }
                n.child(0)?
            };
            let bytes = *self.pager.get(child)?;
            let mut root = self.pager.get_mut(self.root)?;
            root.copy_from_slice(&bytes);
            drop(root);
            self.pager.free(child)?;
        }
    }

    /// Puts `cell` at position `idx` of page `pgno`, whose ancestors are
    /// `path`, splitting pages up to the root if it does not fit.
    fn insert_cell(
        &self,
        mut path: Vec<Step>,
        mut pgno: u32,
        idx: usize,
        cell: Vec<u8>,
    ) -> Result<(), StoreError> {
        let mut page = self.pager.get_mut(pgno)?;
        if node::insert(&mut page[..], pgno, idx, &cell)? {
            return Ok(());
        }
        drop(page);
        if pgno == self.root {
            pgno = self.deepen()?;
            path.push(Step {
                pgno: self.root,
                idx: 0,
            });
        }
        // At the right edge of the tree every step took the link.
        let rightmost = self.is_rightmost(&path)?;
        let (sep, right) = self.split(pgno, idx, cell, rightmost)?;
        let Step { pgno: parent, idx } = path.pop().expect("root has a parent");
        // The parent's pointer to the split page now points to the new
        // right half; the left half goes in before it, with the separator.
        let mut page = self.pager.get_mut(parent)?;
        node::set_child(&mut page[..], parent, idx, right)?;
        drop(page);
        self.insert_cell(path, parent, idx, node::interior_cell(pgno, &sep))
    }

    fn is_rightmost(&self, path: &[Step]) -> Result<bool, StoreError> {
        for s in path {
            let page = self.pager.get(s.pgno)?;
            if s.idx != Node::read(&page[..], s.pgno)?.cells() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Moves the root's content into a new page, and makes the root an
    /// interior page whose only child is that page. Returns the child.
    fn deepen(&self) -> Result<u32, StoreError> {
        let bytes = *self.pager.get(self.root)?;
        let mut child = self.pager.allocate(PageType::Leaf)?;
        child.copy_from_slice(&bytes);
        let pgno = child.pgno();
        drop(child);
        let mut root = self.pager.get_mut(self.root)?;
        node::rebuild(&mut root[..], PageType::Interior, &[], pgno);
        Ok(pgno)
    }

    /// Splits page `pgno`, which has no room for `cell` at `idx`, into
    /// itself (the left half) and a new page (the right half). Returns
    /// the separator for the parent and the new page's number.
    fn split(
        &self,
        pgno: u32,
        idx: usize,
        cell: Vec<u8>,
        rightmost: bool,
    ) -> Result<(Vec<u8>, u32), StoreError> {
        let (ty, link, mut cells) = {
            let page = self.pager.get(pgno)?;
            let n = Node::read(&page[..], pgno)?;
            (n.h.ty, n.h.link, node::cells_of(&page[..], pgno)?)
        };
        let at_end = idx == cells.len();
        cells.insert(idx, cell);
        let appending = self.tuning.append_split && rightmost && at_end;
        let refs: Vec<&[u8]> = cells.iter().map(Vec::as_slice).collect();
        let mut left = self.pager.get_mut(pgno)?;
        let mut right = self.pager.allocate(ty)?;
        let new = right.pgno();
        let sep = if ty == PageType::Leaf {
            let k = if appending {
                refs.len() - 1
            } else {
                balance(&refs, 0)
            };
            node::rebuild(&mut left[..], ty, &refs[..k], 0);
            node::rebuild(&mut right[..], ty, &refs[k..], 0);
            let l = Node::read(&left[..], pgno)?;
            let r = Node::read(&right[..], new)?;
            let (last, first) = (l.key(k - 1)?, r.key(0)?);
            if self.tuning.suffix_truncation {
                shortest_separator(last, first).to_vec()
            } else {
                first.to_vec()
            }
        } else {
            // The middle cell moves up: its child becomes the left half's
            // link and its key the separator.
            let m = if appending {
                refs.len() - 1
            } else {
                balance(&refs, 1)
            };
            let child = u32::from_le_bytes(refs[m][..4].try_into().unwrap());
            let key = interior_key(refs[m], pgno)?.to_vec();
            node::rebuild(&mut left[..], ty, &refs[..m], child);
            node::rebuild(&mut right[..], ty, &refs[m + 1..], link);
            key
        };
        Ok((sep, new))
    }
}

/// The key of an interior cell given as bytes.
fn interior_key(cell: &[u8], pgno: u32) -> Result<&[u8], StoreError> {
    let mut pos = 4;
    let klen = platodb_format::varint::get(cell, &mut pos)
        .map_err(|_| corrupt(pgno, "bad separator length"))?;
    Ok(&cell[pos..pos + klen as usize])
}

/// Where to cut a list of cells so both halves fit and are as close to
/// equal in bytes as possible. With `skip` 1 the cell at the cut moves up
/// to the parent and belongs to neither half (an interior split).
fn balance(cells: &[&[u8]], skip: usize) -> usize {
    let size = |c: &[u8]| c.len() + 2;
    let total: usize = cells.iter().map(|c| size(c)).sum();
    let mut best = (usize::MAX, 1);
    let mut left = 0;
    // The right half keeps at least one cell, or, in an interior split,
    // at least its link.
    for k in 1..cells.len() {
        left += size(cells[k - 1]);
        let mid = if skip == 1 { size(cells[k]) } else { 0 };
        let right = total - left - mid;
        if left <= USABLE && right <= USABLE {
            best = best.min((left.abs_diff(right), k));
        }
    }
    debug_assert!(best.0 != usize::MAX, "no split fits: cells > {MAX_CELL}");
    best.1
}

/// The shortest byte string `s` with `last < s <= first`: a prefix of
/// `first` one byte longer than what it shares with `last`. Searches only
/// need a separator to tell the two halves apart, and a short one leaves
/// room for more children in the parent.
pub fn shortest_separator<'a>(last: &[u8], first: &'a [u8]) -> &'a [u8] {
    let common = last.iter().zip(first).take_while(|(a, b)| a == b).count();
    &first[..common + 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separators() {
        assert_eq!(shortest_separator(b"apple", b"apricot"), b"apr");
        assert_eq!(shortest_separator(b"ab", b"abc"), b"abc");
        assert_eq!(shortest_separator(b"a", b"b"), b"b");
        assert_eq!(shortest_separator(b"", b"x"), b"x");
    }

    #[test]
    fn balance_finds_the_middle() {
        let c = vec![10u8; 100];
        let cells: Vec<&[u8]> = vec![&c; 10];
        assert_eq!(balance(&cells, 0), 5);
        assert_eq!(balance(&cells, 1), 4); // 4 left, 1 up, 5 right
    }
}
