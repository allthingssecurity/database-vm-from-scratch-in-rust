//! A B+tree node on a slotted page (spec 4.4). After the 16-byte page
//! header comes the slot array, one u16 offset per cell in key order;
//! the cells themselves are packed from the end of the page towards the
//! slots. Deleting a cell leaves a hole that the header counts; when a new
//! cell does not fit in the gap but would fit with the holes, the page is
//! compacted.
//!
//! ```text
//! leaf cell      key_len:varint value_len:varint key local_value
//!                [first overflow page:u32le, if the value spills]
//! interior cell  child:u32le key_len:varint key
//! ```
//!
//! Everything here reads bytes that came from a file, so every read is
//! checked and a bad page is a `StoreError::Corrupt`, never a panic.

use crate::StoreError;
use platodb_format::key::MAX_KEY_LEN;
use platodb_format::page::{PAGE_HEADER_LEN, PageHeader, PageType};
use platodb_format::{PAGE_SIZE, varint};

/// Bytes after the page header.
pub const USABLE: usize = PAGE_SIZE - PAGE_HEADER_LEN;
/// The largest cell a leaf holds (spec 4.4.2): four cells and their slots
/// always fit in a page, so a split always has room for both halves.
pub const MAX_CELL: usize = USABLE / 4 - 2;
/// Bytes of value an overflow page carries (spec 4.5).
pub const OVERFLOW_DATA: usize = USABLE;
/// The longest value the tree stores: SQLite's default SQLITE_MAX_LENGTH.
pub const MAX_VALUE: usize = 1_000_000_000;

fn corrupt(page: u32, what: impl Into<String>) -> StoreError {
    StoreError::Corrupt {
        page,
        what: what.into(),
    }
}

/// How a value of `vlen` bytes is split between a leaf cell holding a
/// key of `klen` bytes and its overflow chain (spec 4.5): the bytes kept
/// in the cell, and whether there is a chain.
pub fn local_len(klen: usize, vlen: usize) -> (usize, bool) {
    // Saturating: the lengths may come from a damaged page.
    let fixed = (varint::len(klen as u64) + varint::len(vlen as u64))
        .saturating_add(klen);
    if fixed.saturating_add(vlen) <= MAX_CELL {
        return (vlen, false);
    }
    // Whole overflow pages; the remainder stays in the cell if it fits.
    let rest = vlen % OVERFLOW_DATA;
    if fixed.saturating_add(rest + 4) <= MAX_CELL {
        (rest, true)
    } else {
        (0, true)
    }
}

/// One leaf cell, decoded.
#[derive(Debug)]
pub struct LeafCell<'a> {
    pub key: &'a [u8],
    pub value_len: usize,
    pub local: &'a [u8],
    /// First page of the overflow chain, 0 if the value is all local.
    pub overflow: u32,
}

/// A read-only view of a leaf or interior page whose header was checked.
pub struct Node<'a> {
    page: &'a [u8],
    pub pgno: u32,
    pub h: PageHeader,
}

impl<'a> Node<'a> {
    /// Checks the page header and that the page is a tree page.
    pub fn read(page: &'a [u8], pgno: u32) -> Result<Node<'a>, StoreError> {
        let h = PageHeader::read(page, pgno)?;
        if h.ty != PageType::Leaf && h.ty != PageType::Interior {
            let what = format!("{} page inside a B+tree", h.ty.name());
            return Err(corrupt(pgno, what));
        }
        Ok(Node { page, pgno, h })
    }

    pub fn is_leaf(&self) -> bool {
        self.h.ty == PageType::Leaf
    }

    pub fn cells(&self) -> usize {
        self.h.cells as usize
    }

    /// Where cell `i` starts, checked against the cell content area.
    fn offset(&self, i: usize) -> Result<usize, StoreError> {
        if i >= self.cells() {
            return Err(corrupt(self.pgno, format!("no cell {i}")));
        }
        let at = PAGE_HEADER_LEN + 2 * i;
        let off = u16::from_le_bytes([self.page[at], self.page[at + 1]]);
        let off = off as usize;
        if off < self.h.content as usize || off >= PAGE_SIZE {
            let what = format!("slot {i} points to {off}, outside the cells");
            return Err(corrupt(self.pgno, what));
        }
        Ok(off)
    }

    /// Where cell `i` is: its offset in the page and its length.
    pub fn span(&self, i: usize) -> Result<(usize, usize), StoreError> {
        Ok((self.offset(i)?, self.cell(i)?.len()))
    }

    /// The bytes of cell `i`, exactly.
    pub fn cell(&self, i: usize) -> Result<&'a [u8], StoreError> {
        let off = self.offset(i)?;
        let len =
            cell_len(&self.page[off..], self.is_leaf()).ok_or_else(|| {
                corrupt(self.pgno, format!("cell {i} is cut off"))
            })?;
        // A cell longer than a writer makes would break the promise that
        // a split always has room for both halves.
        if len > MAX_CELL {
            return Err(corrupt(self.pgno, format!("cell {i} is too long")));
        }
        Ok(&self.page[off..off + len])
    }

    pub fn leaf(&self, i: usize) -> Result<LeafCell<'a>, StoreError> {
        let c = self.cell(i)?;
        let mut pos = 0;
        let bad = |_| corrupt(self.pgno, format!("cell {i}: bad length"));
        let klen = varint::get(c, &mut pos).map_err(bad)? as usize;
        let vlen = varint::get(c, &mut pos).map_err(bad)? as usize;
        if klen > MAX_KEY_LEN || vlen > MAX_VALUE {
            return Err(corrupt(self.pgno, format!("cell {i}: too long")));
        }
        let (local, spills) = local_len(klen, vlen);
        let key = &c[pos..pos + klen];
        let local = &c[pos + klen..pos + klen + local];
        let overflow = if spills {
            let at = c.len() - 4;
            u32::from_le_bytes([c[at], c[at + 1], c[at + 2], c[at + 3]])
        } else {
            0
        };
        Ok(LeafCell {
            key,
            value_len: vlen,
            local,
            overflow,
        })
    }

    /// The key of cell `i` (a leaf key or an interior separator).
    pub fn key(&self, i: usize) -> Result<&'a [u8], StoreError> {
        if self.is_leaf() {
            return Ok(self.leaf(i)?.key);
        }
        let c = self.cell(i)?;
        let mut pos = 4;
        let klen = varint::get(c, &mut pos).map_err(|_| {
            corrupt(self.pgno, format!("cell {i}: bad key length"))
        })? as usize;
        if klen > MAX_KEY_LEN {
            return Err(corrupt(self.pgno, format!("cell {i}: key too long")));
        }
        Ok(&c[pos..pos + klen])
    }

    /// Child `i` of an interior page: the child of cell `i`, or the link
    /// (the right-most child) when `i` is the number of cells.
    pub fn child(&self, i: usize) -> Result<u32, StoreError> {
        if i == self.cells() {
            return Ok(self.h.link);
        }
        let c = self.cell(i)?;
        Ok(u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
    }

    /// Binary search over the keys: `Ok(i)` if cell `i` holds `key`,
    /// `Err(i)` with the position where it would go.
    pub fn search(
        &self,
        key: &[u8],
    ) -> Result<Result<usize, usize>, StoreError> {
        let (mut lo, mut hi) = (0, self.cells());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.key(mid)?.cmp(key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Ok(Ok(mid)),
            }
        }
        Ok(Err(lo))
    }

    /// The child of an interior page that covers `key`: child `i` holds
    /// the keys from separator `i-1` (included) to separator `i`
    /// (excluded), spec 4.4.3.
    pub fn route(&self, key: &[u8]) -> Result<usize, StoreError> {
        Ok(match self.search(key)? {
            Ok(i) => i + 1,
            Err(i) => i,
        })
    }

    /// Free bytes: the gap between the slots and the cells, plus holes.
    pub fn free(&self) -> usize {
        let slots_end = PAGE_HEADER_LEN + 2 * self.cells();
        self.h.content as usize - slots_end + self.h.holes as usize
    }
}

/// The length of the cell that starts `buf`, or None if it runs past
/// the end of the page.
fn cell_len(buf: &[u8], leaf: bool) -> Option<usize> {
    let mut pos = if leaf { 0 } else { 4 };
    let klen = varint::get(buf, &mut pos).ok()? as usize;
    let len = if leaf {
        let vlen = varint::get(buf, &mut pos).ok()? as usize;
        let (local, spills) = local_len(klen, vlen);
        pos.checked_add(klen)?.checked_add(local)? + if spills { 4 } else { 0 }
    } else {
        pos.checked_add(klen)?
    };
    (len <= buf.len()).then_some(len)
}

/// A leaf cell's bytes; `overflow` is the first page of the chain that
/// holds the rest of the value, if `local` is not all of it.
pub fn leaf_cell(
    key: &[u8],
    vlen: usize,
    local: &[u8],
    overflow: u32,
) -> Vec<u8> {
    let mut c = Vec::with_capacity(key.len() + local.len() + 14);
    varint::put(&mut c, key.len() as u64);
    varint::put(&mut c, vlen as u64);
    c.extend_from_slice(key);
    c.extend_from_slice(local);
    if overflow != 0 {
        c.extend_from_slice(&overflow.to_le_bytes());
    }
    c
}

pub fn interior_cell(child: u32, key: &[u8]) -> Vec<u8> {
    let mut c = Vec::with_capacity(key.len() + 6);
    c.extend_from_slice(&child.to_le_bytes());
    varint::put(&mut c, key.len() as u64);
    c.extend_from_slice(key);
    c
}

fn set_slot(page: &mut [u8], i: usize, off: usize) {
    let at = PAGE_HEADER_LEN + 2 * i;
    page[at..at + 2].copy_from_slice(&(off as u16).to_le_bytes());
}

/// Writes a whole node: header, slots, and cells packed at the end of
/// the page in slot order. Used to build split halves and to compact.
pub fn rebuild(page: &mut [u8], ty: PageType, cells: &[&[u8]], link: u32) {
    let mut content = PAGE_SIZE;
    for (i, c) in cells.iter().enumerate() {
        content -= c.len();
        page[content..content + c.len()].copy_from_slice(c);
        set_slot(page, i, content);
    }
    let slots_end = PAGE_HEADER_LEN + 2 * cells.len();
    assert!(slots_end <= content, "rebuild: cells do not fit");
    page[slots_end..content].fill(0);
    let h = PageHeader {
        ty,
        cells: cells.len() as u16,
        content: content as u16,
        holes: 0,
        link,
    };
    h.write(page);
}

/// Copies every cell out of a page (for a split or a compaction).
pub fn cells_of(page: &[u8], pgno: u32) -> Result<Vec<Vec<u8>>, StoreError> {
    let n = Node::read(page, pgno)?;
    (0..n.cells()).map(|i| Ok(n.cell(i)?.to_vec())).collect()
}

/// Inserts `cell` as cell `i`. Returns false, changing nothing, if the
/// page has no room for it even after compaction: the caller splits.
pub fn insert(
    page: &mut [u8],
    pgno: u32,
    i: usize,
    cell: &[u8],
) -> Result<bool, StoreError> {
    let (h, free) = {
        let n = Node::read(page, pgno)?;
        (n.h, n.free())
    };
    let need = cell.len() + 2;
    if need > free {
        return Ok(false);
    }
    let gap = h.content as usize - (PAGE_HEADER_LEN + 2 * h.cells as usize);
    let mut h = h;
    if need > gap {
        // The holes make the room: pack the cells to close them.
        let cells = cells_of(page, pgno)?;
        let refs: Vec<&[u8]> = cells.iter().map(Vec::as_slice).collect();
        rebuild(page, h.ty, &refs, h.link);
        h = PageHeader::read(page, pgno)?;
    }
    let content = h.content as usize - cell.len();
    page[content..content + cell.len()].copy_from_slice(cell);
    // Open slot i by moving the later slots up by one.
    let from = PAGE_HEADER_LEN + 2 * i;
    let to = PAGE_HEADER_LEN + 2 * h.cells as usize;
    page.copy_within(from..to, from + 2);
    set_slot(page, i, content);
    h.cells += 1;
    h.content = content as u16;
    h.write(page);
    Ok(true)
}

/// Removes cell `i`; its bytes become a hole.
pub fn remove(page: &mut [u8], pgno: u32, i: usize) -> Result<(), StoreError> {
    let (mut h, len) = {
        let n = Node::read(page, pgno)?;
        (n.h, n.cell(i)?.len())
    };
    let from = PAGE_HEADER_LEN + 2 * (i + 1);
    let to = PAGE_HEADER_LEN + 2 * h.cells as usize;
    page.copy_within(from..to, from - 2);
    page[to - 2..to].fill(0);
    h.cells -= 1;
    h.holes += len as u16;
    h.write(page);
    Ok(())
}

/// Points child `i` of an interior page at `child` (the link when `i` is
/// the number of cells).
pub fn set_child(
    page: &mut [u8],
    pgno: u32,
    i: usize,
    child: u32,
) -> Result<(), StoreError> {
    let n = Node::read(page, pgno)?;
    if i == n.cells() {
        let mut h = n.h;
        h.link = child;
        h.write(page);
    } else {
        let off = n.offset(i)?;
        page[off..off + 4].copy_from_slice(&child.to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty(ty: PageType) -> Vec<u8> {
        let mut p = vec![0u8; PAGE_SIZE];
        rebuild(&mut p, ty, &[], 0);
        p
    }

    #[test]
    fn spill_rule() {
        assert_eq!(local_len(10, 100), (100, false));
        // One byte too many for the cell: all of it goes to one page.
        let fits = MAX_CELL - 1 - 2 - 10;
        assert_eq!(local_len(10, fits), (fits, false));
        assert_eq!(local_len(10, fits + 1), (0, true));
        // A whole overflow page, and 920 bytes kept in the cell.
        assert_eq!(local_len(10, 5000), (920, true));
        assert_eq!(local_len(10, 2 * OVERFLOW_DATA), (0, true));
    }

    #[test]
    fn insert_remove_and_compact() {
        let mut p = empty(PageType::Leaf);
        let cell = |k: u8| leaf_cell(&[k; 3], 400, &[k; 400], 0);
        let mut i = 0;
        while insert(&mut p, 1, i, &cell(i as u8)).unwrap() {
            i += 1;
        }
        assert_eq!(i, 10); // 10 cells of 406 bytes and their slots
        // Remove cells 0, 2, 4, 6 and 8: each removal shifts the rest.
        for j in 0..5 {
            remove(&mut p, 1, j).unwrap();
        }
        let n = Node::read(&p, 1).unwrap();
        assert_eq!(n.cells(), 5);
        assert_eq!(n.h.holes, 5 * 406);
        // Fits only by closing the holes.
        assert!(insert(&mut p, 1, 0, &cell(0)).unwrap());
        let n = Node::read(&p, 1).unwrap();
        assert_eq!(n.h.holes, 0);
        let keys: Vec<u8> = (0..6).map(|i| n.key(i).unwrap()[0]).collect();
        assert_eq!(keys, [0, 1, 3, 5, 7, 9]);
    }

    #[test]
    fn bad_slots_are_errors() {
        let mut p = empty(PageType::Leaf);
        insert(&mut p, 1, 0, &leaf_cell(b"k", 1, b"v", 0)).unwrap();
        p[16] = 0;
        p[17] = 0; // slot 0 now points into the header
        let n = Node::read(&p, 1).unwrap();
        assert!(matches!(n.key(0), Err(StoreError::Corrupt { .. })));
        let mut p = empty(PageType::Leaf);
        insert(&mut p, 1, 0, &leaf_cell(b"k", 1, b"v", 0)).unwrap();
        // The cell is the last 4 bytes; a key length of 127 runs off the
        // end of the page.
        p[PAGE_SIZE - 4] = 0x7f;
        let n = Node::read(&p, 1).unwrap();
        assert!(n.key(0).is_err());
    }
}
