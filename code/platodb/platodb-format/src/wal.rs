//! The bytes of the write-ahead log (spec 4.8): a 32-byte header, then
//! frames, each a 24-byte frame header and one whole page. Little-endian,
//! like every page structure.
//!
//! ```text
//! WAL header
//! offset size field
//!      0    8 magic            "platowal"
//!      8    4 version          1
//!     12    4 page size        4096
//!     16    4 checkpoint seq   +1 each time the WAL restarts
//!     20    8 salt             new at each restart; every frame copies it
//!     28    4 crc32c           of bytes 0..28
//!
//! frame header (then the 4096 bytes of the page)
//! offset size field
//!      0    4 page number
//!      4    4 commit           page count after the commit in the last
//!                              frame of a transaction, else 0
//!      8    4 frame number     0 for the first frame after the header
//!     12    8 salt             the WAL header's salt
//!     20    4 crc32c           of the previous frame's crc32c (the
//!                              header's for frame 0) as u32le, bytes
//!                              0..20 of this frame header, and the page
//! ```

use crate::{FormatError, PAGE_SIZE, crc32c};

pub const WAL_MAGIC: [u8; 8] = *b"platowal";
pub const WAL_VERSION: u32 = 1;
pub const WAL_HEADER_LEN: usize = 32;
pub const FRAME_HEADER_LEN: usize = 24;
pub const FRAME_LEN: usize = FRAME_HEADER_LEN + PAGE_SIZE;

/// Where frame `n` starts in the WAL file.
pub fn frame_offset(n: u32) -> u64 {
    WAL_HEADER_LEN as u64 + n as u64 * FRAME_LEN as u64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalHeader {
    pub seq: u32,
    pub salt: u64,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(x)
}

impl WalHeader {
    pub fn encode(&self) -> [u8; WAL_HEADER_LEN] {
        let mut b = [0u8; WAL_HEADER_LEN];
        b[0..8].copy_from_slice(&WAL_MAGIC);
        b[8..12].copy_from_slice(&WAL_VERSION.to_le_bytes());
        b[12..16].copy_from_slice(&(PAGE_SIZE as u32).to_le_bytes());
        b[16..20].copy_from_slice(&self.seq.to_le_bytes());
        b[20..28].copy_from_slice(&self.salt.to_le_bytes());
        let crc = crc32c::checksum(&b[..28]);
        b[28..32].copy_from_slice(&crc.to_le_bytes());
        b
    }

    /// The header's own CRC32C, which seeds the chain of frame CRCs.
    pub fn crc(&self) -> u32 {
        u32_at(&self.encode(), 28)
    }

    pub fn decode(b: &[u8]) -> Result<WalHeader, FormatError> {
        let bad = |what| Err(FormatError::Wal { frame: None, what });
        if b.len() < WAL_HEADER_LEN {
            return bad("header is short");
        }
        if b[0..8] != WAL_MAGIC {
            return bad("bad magic");
        }
        if crc32c::checksum(&b[..28]) != u32_at(b, 28) {
            return bad("header checksum mismatch");
        }
        if u32_at(b, 8) != WAL_VERSION {
            return bad("unknown version");
        }
        if u32_at(b, 12) != PAGE_SIZE as u32 {
            return bad("page size is not 4096");
        }
        Ok(WalHeader {
            seq: u32_at(b, 16),
            salt: u64_at(b, 20),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub pgno: u32,
    pub commit: u32,
    pub frame: u32,
    pub salt: u64,
    pub crc: u32,
}

/// The chained CRC32C of one frame: `prev` is the previous frame's CRC
/// (or the WAL header's), `head` the first 20 bytes of the frame header.
/// Chaining makes a frame valid only after the very frames that preceded
/// it when it was written, so leftovers from an earlier transaction can
/// never be taken for part of a later one.
pub fn frame_crc(prev: u32, head: &[u8], page: &[u8]) -> u32 {
    let c = crc32c::checksum(&prev.to_le_bytes());
    crc32c::append(crc32c::append(c, &head[..20]), page)
}

impl FrameHeader {
    /// Fills `buf` (FRAME_LEN bytes) with this frame: header, then the
    /// page. The CRC is computed here from `prev`; the one in `self` is
    /// ignored. Returns the CRC.
    pub fn encode(&self, prev: u32, page: &[u8], buf: &mut [u8]) -> u32 {
        buf[0..4].copy_from_slice(&self.pgno.to_le_bytes());
        buf[4..8].copy_from_slice(&self.commit.to_le_bytes());
        buf[8..12].copy_from_slice(&self.frame.to_le_bytes());
        buf[12..20].copy_from_slice(&self.salt.to_le_bytes());
        buf[FRAME_HEADER_LEN..FRAME_LEN].copy_from_slice(page);
        let crc = frame_crc(prev, &buf[..20], page);
        buf[20..24].copy_from_slice(&crc.to_le_bytes());
        crc
    }

    /// Reads a frame header. Any 24 bytes decode; whether the frame is
    /// valid is the reader's question (spec 4.8.3).
    pub fn decode(b: &[u8]) -> Result<FrameHeader, FormatError> {
        if b.len() < FRAME_HEADER_LEN {
            return Err(FormatError::Wal {
                frame: None,
                what: "frame header is short",
            });
        }
        Ok(FrameHeader {
            pgno: u32_at(b, 0),
            commit: u32_at(b, 4),
            frame: u32_at(b, 8),
            salt: u64_at(b, 12),
            crc: u32_at(b, 20),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip_and_damage() {
        let h = WalHeader {
            seq: 7,
            salt: 0x0123_4567_89ab_cdef,
        };
        let b = h.encode();
        assert_eq!(&b[0..8], b"platowal");
        assert_eq!(WalHeader::decode(&b), Ok(h));
        for at in [0, 9, 17, 27, 30] {
            let mut d = b;
            d[at] ^= 1;
            assert!(WalHeader::decode(&d).is_err(), "byte {at}");
        }
        assert!(WalHeader::decode(&b[..20]).is_err());
    }

    #[test]
    fn frame_crc_depends_on_the_chain() {
        let page = vec![7u8; PAGE_SIZE];
        let f = FrameHeader {
            pgno: 3,
            commit: 0,
            frame: 0,
            salt: 9,
            crc: 0,
        };
        let mut a = vec![0u8; FRAME_LEN];
        let mut b = vec![0u8; FRAME_LEN];
        let ca = f.encode(1, &page, &mut a);
        let cb = f.encode(2, &page, &mut b);
        assert_ne!(ca, cb);
        assert_eq!(a[..20], b[..20]);
        let back = FrameHeader::decode(&a).unwrap();
        assert_eq!(back, FrameHeader { crc: ca, ..f });
        assert_eq!(frame_crc(1, &a[..20], &a[24..]), ca);
    }
}
