//! CRC32C (Castagnoli), the checksum on every page (spec 4.3). Written
//! by hand: a table built at compile time and a slicing-by-8 loop, no
//! `unsafe` and no CPU-specific instructions, so the native and the
//! WebAssembly builds run the same code.

/// The polynomial 0x1EDC6F41 (RFC 3720, 12.1) in reflected form: the
/// bits of each byte go in from the lowest one first.
const POLY: u32 = 0x82F6_3B78;

/// TABLES[0][b] is the CRC of the single byte b. TABLES[k][b] is the CRC
/// of b followed by k zero bytes, which lets the loop below fold eight
/// input bytes with eight lookups instead of eight dependent steps.
const TABLES: [[u32; 256]; 8] = make_tables();

const fn make_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ POLY } else { c >> 1 };
            bit += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut i = 0;
    while i < 256 {
        let mut k = 1;
        while k < 8 {
            let prev = t[k - 1][i];
            t[k][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            k += 1;
        }
        i += 1;
    }
    t
}

/// Continues a CRC over more bytes: `append(append(0, a), b)` equals
/// `checksum(a ++ b)`.
pub fn append(crc: u32, data: &[u8]) -> u32 {
    let t = &TABLES;
    let mut c = !crc;
    let (eights, rest) = data.as_chunks::<8>();
    for b in eights {
        let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let hi = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        c = t[7][(lo & 0xff) as usize]
            ^ t[6][((lo >> 8) & 0xff) as usize]
            ^ t[5][((lo >> 16) & 0xff) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xff) as usize]
            ^ t[2][((hi >> 8) & 0xff) as usize]
            ^ t[1][((hi >> 16) & 0xff) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &b in rest {
        c = t[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// The CRC32C of `data`.
pub fn checksum(data: &[u8]) -> u32 {
    append(0, data)
}

/// One byte at a time, one table lookup per byte: the textbook loop,
/// kept as the reference the fast loop is tested against.
pub fn checksum_bytewise(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c = TABLES[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_value() {
        // The "check" of the CRC catalogues: the CRC of the ASCII
        // digits 1 to 9.
        assert_eq!(checksum(b"123456789"), 0xE306_9283);
        assert_eq!(checksum_bytewise(b"123456789"), 0xE306_9283);
    }

    #[test]
    fn rfc3720_vectors() {
        // RFC 3720, B.4. The RFC prints the CRC as it goes on the wire,
        // lowest byte first, so the bytes read as little-endian.
        let zeros = [0u8; 32];
        let ones = [0xffu8; 32];
        let incr: Vec<u8> = (0u8..32).collect();
        let decr: Vec<u8> = (0u8..32).rev().collect();
        let le = |c: u32| c.to_le_bytes();
        assert_eq!(le(checksum(&zeros)), [0xaa, 0x36, 0x91, 0x8a]);
        assert_eq!(le(checksum(&ones)), [0x43, 0xab, 0xa8, 0x62]);
        assert_eq!(le(checksum(&incr)), [0x4e, 0x79, 0xdd, 0x46]);
        assert_eq!(le(checksum(&decr)), [0x5c, 0xdb, 0x3f, 0x11]);
    }

    #[test]
    fn slicing_matches_bytewise_at_every_length_and_split() {
        let data: Vec<u8> = (0..300u32).map(|i| (i * 7 + 3) as u8).collect();
        for n in 0..data.len() {
            let want = checksum_bytewise(&data[..n]);
            assert_eq!(checksum(&data[..n]), want, "length {n}");
            let mid = n / 3;
            let two = append(checksum(&data[..mid]), &data[mid..n]);
            assert_eq!(two, want, "split at {mid} of {n}");
        }
    }
}
