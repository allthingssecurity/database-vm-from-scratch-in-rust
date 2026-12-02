//! The file header: the first 64 bytes of page 0, which holds nothing
//! else (spec 4.2). Little-endian, like every page structure.
//!
//! ```text
//! offset size field
//!      0   16 magic            "platodb format 1"
//!     16    4 page size        4096
//!     20    2 read version     1: a reader older than this refuses
//!     22    2 write version    1: a writer older than this reads only
//!     24    4 change counter   +1 by each commit that logs page 0
//!     28    4 page count       pages in the file, page 0 included
//!     32    4 free list head   first free-list trunk page, 0 if none
//!     36    4 free pages       pages on the free list
//!     40    4 catalog root     root page of the catalog (chapter 12)
//!     44    4 application id   set by the application, like SQLite's
//!     48    4 user version     set by the application
//!     52    4 writer version   platodb that last wrote the file
//!     56    4 kv root          root page of the key-value tree (ch. 5)
//!     60    4 crc32c           of page 0 without these 4 bytes, then
//!                              the page number 0
//!     64 4032 reserved         0
//! ```

use crate::page::{check_crc, page_crc};
use crate::{FormatError, PAGE_SIZE};

pub const MAGIC: [u8; 16] = *b"platodb format 1";
pub const READ_VERSION: u16 = 1;
pub const WRITE_VERSION: u16 = 1;
/// Where page 0 keeps its checksum. Spec 4.13 freezes the magic, the
/// page size, the two versions and this offset for every future version,
/// so that any platodb can tell why it cannot open a file.
pub const HEADER_CRC_AT: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub page_size: u32,
    pub read_version: u16,
    pub write_version: u16,
    pub change_counter: u32,
    pub page_count: u32,
    pub freelist_head: u32,
    pub freelist_count: u32,
    pub catalog_root: u32,
    pub application_id: u32,
    pub user_version: u32,
    pub writer_version: u32,
    /// Root page of the B+tree that `platodb kv` uses, 0 if none yet.
    /// Chapter 12's catalog names the roots of every other keyspace.
    pub kv_root: u32,
}

/// What a reader may do with a file whose header it accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    /// The file was written by a newer platodb that kept the format
    /// readable for us but not writable (spec 4.13).
    ReadOnly,
}

/// platodb's version as one number, the way SQLite stores
/// SQLITE_VERSION_NUMBER: 0.1.0 is 1000, 1.2.3 is 1002003.
pub fn version_number() -> u32 {
    let n = |s: &str| s.parse::<u32>().unwrap_or(0);
    n(env!("CARGO_PKG_VERSION_MAJOR")) * 1_000_000
        + n(env!("CARGO_PKG_VERSION_MINOR")) * 1_000
        + n(env!("CARGO_PKG_VERSION_PATCH"))
}

impl Header {
    /// The header of a new, empty database: page 0 and nothing else.
    pub fn new() -> Header {
        Header {
            page_size: PAGE_SIZE as u32,
            read_version: READ_VERSION,
            write_version: WRITE_VERSION,
            change_counter: 1,
            page_count: 1,
            freelist_head: 0,
            freelist_count: 0,
            catalog_root: 0,
            application_id: 0,
            user_version: 0,
            writer_version: version_number(),
            kv_root: 0,
        }
    }

    /// Page 0 with this header and its checksum.
    pub fn encode(&self) -> Vec<u8> {
        let mut p = vec![0u8; PAGE_SIZE];
        p[0..16].copy_from_slice(&MAGIC);
        let mut put = |at: usize, v: u32| {
            p[at..at + 4].copy_from_slice(&v.to_le_bytes());
        };
        put(16, self.page_size);
        put(24, self.change_counter);
        put(28, self.page_count);
        put(32, self.freelist_head);
        put(36, self.freelist_count);
        put(40, self.catalog_root);
        put(44, self.application_id);
        put(48, self.user_version);
        put(52, self.writer_version);
        put(56, self.kv_root);
        p[20..22].copy_from_slice(&self.read_version.to_le_bytes());
        p[22..24].copy_from_slice(&self.write_version.to_le_bytes());
        let crc = page_crc(&p, HEADER_CRC_AT, 0);
        p[HEADER_CRC_AT..HEADER_CRC_AT + 4].copy_from_slice(&crc.to_le_bytes());
        p
    }

    /// Reads page 0. The checks run in an order that gives the most
    /// useful message: not our file, damaged, too new, unusable.
    pub fn decode(p: &[u8]) -> Result<(Header, Access), FormatError> {
        if p.len() < 16 || p[0..16] != MAGIC {
            return Err(FormatError::BadMagic);
        }
        check_crc(p, HEADER_CRC_AT, 0)?;
        let u32_at = |at: usize| {
            u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
        };
        let h = Header {
            page_size: u32_at(16),
            read_version: u16::from_le_bytes([p[20], p[21]]),
            write_version: u16::from_le_bytes([p[22], p[23]]),
            change_counter: u32_at(24),
            page_count: u32_at(28),
            freelist_head: u32_at(32),
            freelist_count: u32_at(36),
            catalog_root: u32_at(40),
            application_id: u32_at(44),
            user_version: u32_at(48),
            writer_version: u32_at(52),
            kv_root: u32_at(56),
        };
        if h.read_version > READ_VERSION {
            return Err(FormatError::TooNew {
                read_version: h.read_version,
            });
        }
        if h.page_size != PAGE_SIZE as u32 {
            return Err(FormatError::PageSize(h.page_size));
        }
        let access = if h.write_version > WRITE_VERSION {
            Access::ReadOnly
        } else {
            Access::ReadWrite
        };
        Ok((h, access))
    }
}

impl Default for Header {
    fn default() -> Header {
        Header::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut h = Header::new();
        h.application_id = 0x506c_6174;
        h.page_count = 42;
        let p = h.encode();
        assert_eq!(&p[0..16], b"platodb format 1");
        assert_eq!(Header::decode(&p), Ok((h, Access::ReadWrite)));
    }

    #[test]
    fn damage_is_reported() {
        let mut p = Header::new().encode();
        p[29] ^= 1; // page count
        assert!(matches!(
            Header::decode(&p),
            Err(FormatError::Checksum { page: 0, .. })
        ));
        let mut p = Header::new().encode();
        p[0] = b'P';
        assert_eq!(Header::decode(&p), Err(FormatError::BadMagic));
        assert_eq!(Header::decode(b"SQLite"), Err(FormatError::BadMagic));
    }

    #[test]
    fn versions() {
        let mut h = Header::new();
        h.write_version = 2;
        assert_eq!(Header::decode(&h.encode()).unwrap().1, Access::ReadOnly);
        h.read_version = 2;
        assert_eq!(
            Header::decode(&h.encode()),
            Err(FormatError::TooNew { read_version: 2 })
        );
    }
}
