//! Decoders get untrusted bytes. On any input they return a value or an
//! error, never a panic (the rule chapter 24 fuzzes). Random bytes, and
//! valid encodings with one byte changed or cut short.
mod common;

use common::{Rng, cases};
use platodb_format::header::Header;
use platodb_format::page::PageHeader;
use platodb_format::{PAGE_SIZE, Value, key, row};

fn mutate(r: &mut Rng, good: &[u8]) -> Vec<u8> {
    let mut b = good.to_vec();
    match r.below(3) {
        0 if !b.is_empty() => {
            let i = r.below(b.len() as u64) as usize;
            b[i] = r.next() as u8;
        }
        1 => b.truncate(r.below(b.len() as u64 + 1) as usize),
        _ => b.push(r.next() as u8),
    }
    b
}

#[test]
fn keys_and_rows() {
    let mut r = Rng::new(7);
    let (mut ok, mut err) = (0, 0);
    for _ in 0..cases(200_000) / 4 {
        let values: Vec<Value> =
            (0..r.below(4)).map(|_| common::value(&mut r)).collect();
        let random: Vec<u8> =
            (0..r.below(24)).map(|_| r.next() as u8).collect();
        let k = mutate(&mut r, &key::encode(&values));
        let w = mutate(&mut r, &row::encode(&values));
        for input in [&k, &w, &random] {
            match (key::decode(input), row::decode(input)) {
                (Ok(_), _) | (_, Ok(_)) => ok += 1,
                _ => err += 1,
            }
        }
    }
    println!("{ok} inputs decoded, {err} rejected with an error");
}

#[test]
fn headers_and_pages() {
    let mut r = Rng::new(11);
    let good = Header::new().encode();
    for _ in 0..2000 {
        let mut p = good.clone();
        let i = r.below(PAGE_SIZE as u64) as usize;
        p[i] = r.next() as u8;
        let _ = Header::decode(&p);
        let _ = PageHeader::read(&p, 1);
        let cut = r.below(PAGE_SIZE as u64) as usize;
        let _ = Header::decode(&p[..cut]);
        let _ = PageHeader::read(&p[..cut], 1);
    }
}
