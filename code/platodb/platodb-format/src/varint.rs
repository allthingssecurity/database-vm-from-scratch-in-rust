//! Unsigned LEB128, the varint of WebAssembly and Protocol Buffers: seven
//! bits per byte, lowest group first, the high bit set on every byte but
//! the last. Used for lengths and counts inside rows and cells, where no
//! order is needed (spec 3.1). Keys never contain one.

use crate::FormatError;

/// Appends `v` as LEB128 (1 to 10 bytes).
pub fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The number of bytes `put` writes for `v`.
pub fn len(v: u64) -> usize {
    let bits = 64 - (v | 1).leading_zeros() as usize;
    bits.div_ceil(7)
}

/// Reads a LEB128 number at `buf[*pos..]` and moves `pos` past it.
/// Rejects encodings longer than they need to be, so that every number
/// has exactly one encoding.
pub fn get(buf: &[u8], pos: &mut usize) -> Result<u64, FormatError> {
    let start = *pos;
    let mut v: u64 = 0;
    for i in 0..10 {
        let Some(&b) = buf.get(start + i) else {
            return Err(FormatError::Truncated {
                what: "varint",
                offset: start,
            });
        };
        let group = (b & 0x7f) as u64;
        // The tenth byte may only hold the 64th bit.
        if i == 9 && group > 1 {
            return Err(FormatError::BadVarint { offset: start });
        }
        v |= group << (7 * i);
        if b & 0x80 == 0 {
            if i > 0 && b == 0 {
                return Err(FormatError::NotCanonical {
                    what: "varint",
                    offset: start,
                });
            }
            *pos = start + i + 1;
            return Ok(v);
        }
    }
    Err(FormatError::BadVarint { offset: start })
}

/// Zigzag maps signed to unsigned so that small negative numbers stay
/// short: 0, -1, 1, -2 become 0, 1, 2, 3.
pub fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

pub fn unzigzag(u: u64) -> i64 {
    ((u >> 1) as i64) ^ -((u & 1) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_encodings() {
        let cases: &[(u64, &[u8])] = &[
            (0, &[0x00]),
            (127, &[0x7f]),
            (128, &[0x80, 0x01]),
            (300, &[0xac, 0x02]),
            (624_485, &[0xe5, 0x8e, 0x26]),
        ];
        for &(v, bytes) in cases {
            let mut out = Vec::new();
            put(&mut out, v);
            assert_eq!(out, bytes, "{v}");
            assert_eq!(len(v), bytes.len());
            let mut pos = 0;
            assert_eq!(get(&out, &mut pos), Ok(v));
            assert_eq!(pos, bytes.len());
        }
    }

    #[test]
    fn extremes_round_trip() {
        for v in [u64::MAX, 1 << 63, (1 << 56) - 1, 1 << 56] {
            let mut out = Vec::new();
            put(&mut out, v);
            assert_eq!(out.len(), len(v));
            let mut pos = 0;
            assert_eq!(get(&out, &mut pos), Ok(v));
        }
        for v in [0, -1, 1, i64::MIN, i64::MAX] {
            assert_eq!(unzigzag(zigzag(v)), v);
        }
    }

    #[test]
    fn rejects_bad_input() {
        let mut pos = 0;
        assert!(get(&[0x80], &mut pos).is_err());
        assert!(get(&[0x80, 0x00], &mut pos).is_err());
        assert!(get(&[0xff; 11], &mut pos).is_err());
        let mut tenth = vec![0xff; 9];
        tenth.push(0x02);
        assert!(get(&tenth, &mut pos).is_err());
    }
}
