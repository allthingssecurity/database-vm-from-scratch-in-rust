//! `platodb debug`: small tools that show the encodings of chapter 3 at
//! work. Values are platodb literals (platodb_format::literal).

use platodb_format::key::{self, Dir};
use platodb_format::literal::{parse_hex, parse_key_part, parse_value};
use platodb_format::{Value, crc32c, row};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};

pub fn run(tool: &str, args: &[String]) -> Result<(), String> {
    match tool {
        "key" => key_parts(args),
        "decode" => decode(args),
        "sort" => sort(args),
        "row" => encode_row(args),
        "crc32c" => {
            let text = args.join(" ");
            let c = crc32c::checksum(text.as_bytes());
            println!("crc32c of {} bytes: 0x{c:08x}", text.len());
            Ok(())
        }
        "flip" => flip(args),
        "dump" => dump(args),
        "grow" => crate::pool::grow(args),
        "pages" => crate::pool::pages(args),
        "cache" => crate::pool::cache(args),
        "memory" => crate::pool::memory(args),
        "load" => crate::tree::load(args),
        "delete" => crate::tree::delete(args),
        "sessions" => crate::tree::sql(args),
        "tree" => crate::tree::tree(args),
        "blob" => crate::tree::blob(args),
        "check" => crate::tree::check_file(args),
        "commits" => crate::wal::commits(args),
        "writer" => crate::crash::writer(args),
        "crash" => crate::crash::crash(args),
        "verify" => crate::crash::verify(args),
        "sqlwriter" => crate::sqlcrash::writer(args),
        "sqlcrash" => crate::sqlcrash::crash(args),
        "xwriter" => crate::xcrash::writer(args),
        "xcrash" => crate::xcrash::crash(args),
        "hermitage" => crate::hermitage::run(args),
        "plant" => crate::vm::plant(args),
        "version" => version(args),
        _ => Err(format!("unknown debug tool '{tool}'")),
    }
}

fn parts(args: &[String]) -> Result<Vec<(Value, Dir)>, String> {
    if args.is_empty() {
        return Err("give at least one value".to_string());
    }
    args.iter().map(|a| parse_key_part(a)).collect()
}

/// A literal with its direction, as the user would type it back.
fn show(v: &Value, d: Dir) -> String {
    match d {
        Dir::Asc => v.to_string(),
        Dir::Desc => format!("desc:{v}"),
    }
}

fn spaced(bytes: &[u8]) -> String {
    let h: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    h.join(" ")
}

fn key_parts(args: &[String]) -> Result<(), String> {
    let mut whole = Vec::new();
    for (v, d) in parts(args)? {
        let mut one = Vec::new();
        key::encode_value(&mut one, &v, d);
        let shown = show(&v, d);
        println!("{shown:<16} {:<10} {}", v.type_name(), spaced(&one));
        whole.extend_from_slice(&one);
    }
    if whole.len() > key::MAX_KEY_LEN {
        println!(
            "(longer than the {} bytes a key may have)",
            key::MAX_KEY_LEN
        );
    }
    println!("key {} ({} bytes)", key::hex(&whole), whole.len());
    Ok(())
}

fn decode(args: &[String]) -> Result<(), String> {
    let hex = args.join("");
    let bytes = parse_hex(&hex).ok_or(format!("not hex: {hex}"))?;
    let parts = key::decode(&bytes).map_err(|e| e.to_string())?;
    let shown: Vec<String> = parts.iter().map(|(v, d)| show(v, *d)).collect();
    println!("({})", shown.join(", "));
    Ok(())
}

/// Sorts by key bytes, the order a B+tree keeps. Equal keys keep the
/// order they were given in.
fn sort(args: &[String]) -> Result<(), String> {
    let mut keyed: Vec<(Vec<u8>, String)> = Vec::new();
    for (v, d) in parts(args)? {
        let mut k = Vec::new();
        key::encode_value(&mut k, &v, d);
        keyed.push((k, show(&v, d)));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    for (k, shown) in keyed {
        println!("{shown:<16} {}", spaced(&k));
    }
    Ok(())
}

fn encode_row(args: &[String]) -> Result<(), String> {
    let values: Vec<Value> = args
        .iter()
        .map(|a| parse_value(a))
        .collect::<Result<_, _>>()?;
    let bytes = row::encode(&values);
    println!("row of {} bytes:", bytes.len());
    for line in bytes.chunks(16) {
        println!("  {}", spaced(line));
    }
    let back = row::decode(&bytes).map_err(|e| e.to_string())?;
    let shown: Vec<String> = back.iter().map(Value::to_string).collect();
    println!("decodes to ({})", shown.join(", "));
    Ok(())
}

/// Inverts the lowest bit of the byte at OFFSET: the smallest possible
/// damage, for seeing what the checksums catch.
fn flip(args: &[String]) -> Result<(), String> {
    let [path, offset] = args else {
        return Err("usage: platodb debug flip FILE OFFSET".to_string());
    };
    let off: u64 =
        offset.parse().map_err(|_| format!("bad offset {offset}"))?;
    let err = |e: std::io::Error| format!("{path}: {e}");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(err)?;
    let mut b = [0u8; 1];
    f.seek(SeekFrom::Start(off)).map_err(err)?;
    f.read_exact(&mut b).map_err(err)?;
    let flipped = b[0] ^ 1;
    f.seek(SeekFrom::Start(off)).map_err(err)?;
    f.write_all(&[flipped]).map_err(err)?;
    println!("{path}: byte {off} was 0x{:02x}, now 0x{flipped:02x}", b[0]);
    Ok(())
}

/// Chapter 21: `debug version FILE READ WRITE` rewrites the two format
/// versions in the header (spec 4.2, bytes 20 to 23) and the header's
/// CRC32C, to make the file a future platodb would write: no such
/// platodb exists yet, and the checks of spec 4.13 need one. The WAL must
/// be empty (the file closed), or recovery would read page 0 from it.
fn version(args: &[String]) -> Result<(), String> {
    let [path, read, write] = args else {
        return Err("usage: platodb debug version FILE READ WRITE".into());
    };
    let num =
        |s: &str| s.parse::<u16>().map_err(|_| format!("bad version {s}"));
    let (r, w) = (num(read)?, num(write)?);
    let wal = platodb_store::wal_path(std::path::Path::new(path));
    if std::fs::metadata(&wal).is_ok_and(|m| m.len() > 32) {
        return Err(format!("{path}: the WAL has frames: checkpoint first"));
    }
    let err = |e: std::io::Error| format!("{path}: {e}");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(err)?;
    let mut p = vec![0u8; platodb_format::PAGE_SIZE];
    f.read_exact(&mut p).map_err(err)?;
    p[20..22].copy_from_slice(&r.to_le_bytes());
    p[22..24].copy_from_slice(&w.to_le_bytes());
    let at = platodb_format::header::HEADER_CRC_AT;
    let crc = platodb_format::page::page_crc(&p, at, 0);
    p[at..at + 4].copy_from_slice(&crc.to_le_bytes());
    f.seek(SeekFrom::Start(0)).map_err(err)?;
    f.write_all(&p).map_err(err)?;
    f.sync_all().map_err(err)?;
    println!("{path}: read version {r}, write version {w}");
    Ok(())
}

/// Prints LEN bytes from OFFSET, 16 to a line, with decimal offsets as
/// the spec's layout tables use them.
fn dump(args: &[String]) -> Result<(), String> {
    let [path, offset, len] = args else {
        return Err("usage: platodb debug dump FILE OFFSET LEN".to_string());
    };
    let num =
        |s: &String| s.parse::<u64>().map_err(|_| format!("bad number {s}"));
    let (off, len) = (num(offset)?, num(len)?.min(1 << 20));
    let err = |e: std::io::Error| format!("{path}: {e}");
    let mut f = std::fs::File::open(path).map_err(err)?;
    f.seek(SeekFrom::Start(off)).map_err(err)?;
    let mut buf = Vec::new();
    f.take(len).read_to_end(&mut buf).map_err(err)?;
    for (i, line) in buf.chunks(16).enumerate() {
        let text: String = line
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("{:>6}  {:<48} {text}", off + 16 * i as u64, spaced(line));
    }
    Ok(())
}
