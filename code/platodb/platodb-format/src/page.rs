//! The 16-byte header at the start of every page but page 0, and the
//! page checksum (spec 4.3). All numbers in page structures are
//! little-endian: the CPUs platodb runs on (x86-64, arm64, wasm32) are
//! little-endian, so reading them is a plain load.
//!
//! ```text
//! offset size field
//!      0    4 crc32c      of bytes 4..4096, then the page number
//!      4    1 page type   1 leaf, 2 interior, 3 overflow, 4 free trunk
//!      5    1 reserved    0
//!      6    2 cells       number of cells (entries) on the page
//!      8    2 content     offset of the first byte of cell content
//!     10    2 holes       free bytes inside the cell content area
//!     12    4 link        right-most child (interior), next page
//!                         (overflow, free trunk), 0 (leaf)
//! ```

use crate::{FormatError, PAGE_SIZE, crc32c};

pub const PAGE_HEADER_LEN: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageType {
    Leaf = 1,
    Interior = 2,
    Overflow = 3,
    FreeTrunk = 4,
}

impl PageType {
    pub fn name(self) -> &'static str {
        match self {
            PageType::Leaf => "leaf",
            PageType::Interior => "interior",
            PageType::Overflow => "overflow",
            PageType::FreeTrunk => "free trunk",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageHeader {
    pub ty: PageType,
    pub cells: u16,
    pub content: u16,
    pub holes: u16,
    pub link: u32,
}

/// The CRC32C of a page: every byte except the four at `crc_at`, then
/// the page number. Mixing in the number (as PostgreSQL mixes the block
/// number into its page checksum) makes a page written to the wrong
/// place fail its check.
pub fn page_crc(page: &[u8], crc_at: usize, pgno: u32) -> u32 {
    let c = crc32c::checksum(&page[..crc_at]);
    let c = crc32c::append(c, &page[crc_at + 4..]);
    crc32c::append(c, &pgno.to_le_bytes())
}

/// Stores the checksum of page `pgno` in its first four bytes.
pub fn seal(page: &mut [u8], pgno: u32) {
    let c = page_crc(page, 0, pgno);
    page[0..4].copy_from_slice(&c.to_le_bytes());
}

/// Checks the stored checksum of page `pgno`.
pub fn verify(page: &[u8], pgno: u32) -> Result<(), FormatError> {
    check_crc(page, 0, pgno)
}

pub(crate) fn check_crc(
    page: &[u8],
    crc_at: usize,
    pgno: u32,
) -> Result<(), FormatError> {
    if page.len() != PAGE_SIZE {
        return Err(FormatError::Truncated {
            what: "page",
            offset: page.len(),
        });
    }
    let stored =
        u32::from_le_bytes(page[crc_at..crc_at + 4].try_into().unwrap());
    let computed = page_crc(page, crc_at, pgno);
    if stored != computed {
        return Err(FormatError::Checksum {
            page: pgno,
            stored,
            computed,
        });
    }
    Ok(())
}

fn u16_at(p: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([p[at], p[at + 1]])
}

impl PageHeader {
    /// Reads and checks the header of page `pgno` (whose checksum the
    /// caller has verified).
    pub fn read(page: &[u8], pgno: u32) -> Result<PageHeader, FormatError> {
        if page.len() != PAGE_SIZE {
            return Err(FormatError::Truncated {
                what: "page",
                offset: page.len(),
            });
        }
        let ty = match page[4] {
            1 => PageType::Leaf,
            2 => PageType::Interior,
            3 => PageType::Overflow,
            4 => PageType::FreeTrunk,
            ty => return Err(FormatError::PageType { page: pgno, ty }),
        };
        let h = PageHeader {
            ty,
            cells: u16_at(page, 6),
            content: u16_at(page, 8),
            holes: u16_at(page, 10),
            link: u32::from_le_bytes(page[12..16].try_into().unwrap()),
        };
        let field = |field, value: u16| FormatError::PageField {
            page: pgno,
            field,
            value: value as u32,
        };
        let slots_end = PAGE_HEADER_LEN + 2 * h.cells as usize;
        if slots_end > PAGE_SIZE {
            return Err(field("cell count", h.cells));
        }
        let content = h.content as usize;
        if content < slots_end || content > PAGE_SIZE {
            return Err(field("content offset", h.content));
        }
        if h.holes as usize > PAGE_SIZE - content {
            return Err(field("hole bytes", h.holes));
        }
        Ok(h)
    }

    pub fn write(&self, page: &mut [u8]) {
        page[4] = self.ty as u8;
        page[5] = 0;
        page[6..8].copy_from_slice(&self.cells.to_le_bytes());
        page[8..10].copy_from_slice(&self.content.to_le_bytes());
        page[10..12].copy_from_slice(&self.holes.to_le_bytes());
        page[12..16].copy_from_slice(&self.link.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf() -> Vec<u8> {
        let mut p = vec![0u8; PAGE_SIZE];
        let h = PageHeader {
            ty: PageType::Leaf,
            cells: 0,
            content: PAGE_SIZE as u16,
            holes: 0,
            link: 0,
        };
        h.write(&mut p);
        p
    }

    #[test]
    fn sealed_page_verifies_only_under_its_own_number() {
        let mut p = leaf();
        seal(&mut p, 5);
        assert_eq!(verify(&p, 5), Ok(()));
        assert!(matches!(
            verify(&p, 6),
            Err(FormatError::Checksum { page: 6, .. })
        ));
    }

    #[test]
    fn one_flipped_bit_is_caught() {
        let mut p = leaf();
        seal(&mut p, 7);
        for bit in [0, 37, 4095 * 8 + 7] {
            let mut q = p.clone();
            q[bit / 8] ^= 1 << (bit % 8);
            assert!(verify(&q, 7).is_err(), "bit {bit}");
        }
    }

    #[test]
    fn header_fields_are_checked() {
        let mut p = leaf();
        assert_eq!(PageHeader::read(&p, 1).unwrap().ty, PageType::Leaf);
        p[4] = 9;
        assert_eq!(
            PageHeader::read(&p, 1),
            Err(FormatError::PageType { page: 1, ty: 9 })
        );
        let mut p = leaf();
        p[6..8].copy_from_slice(&3000u16.to_le_bytes());
        assert!(PageHeader::read(&p, 1).is_err());
    }
}
