//! The row encoding: exact bytes for one row, and round trips that keep
//! every bit (a row, unlike a key, keeps -0.0).
mod common;

use common::Rng;
use platodb_format::{Value, row};

#[test]
fn one_users_row_byte_for_byte() {
    // (id, name, city, joined, score)
    let r = [
        Value::Int(-2),
        Value::Text("Ada".into()),
        Value::Null,
        Value::Timestamp(1),
        Value::Float(1.5),
    ];
    let want = [
        0x05, // five columns
        0x03, 0x05, 0x00, 0x07, 0x04, // int text null timestamp float
        0x03, // -2 as zigzag 3
        0x03, b'A', b'd', b'a', // text of length 3
        0x02, // timestamp 1 as zigzag 2
        0, 0, 0, 0, 0, 0, 0xf8, 0x3f, // 1.5, little-endian
    ];
    assert_eq!(row::encode(&r), want);
    assert_eq!(row::decode(&want).unwrap(), r);
}

#[test]
fn round_trip_keeps_every_bit() {
    let mut r = Rng::new(5);
    for _ in 0..20_000 {
        let values: Vec<Value> =
            (0..r.below(6)).map(|_| common::value(&mut r)).collect();
        let back = row::decode(&row::encode(&values)).unwrap();
        assert_eq!(back.len(), values.len());
        for (a, b) in values.iter().zip(&back) {
            assert_eq!(a.type_name(), b.type_name());
            match (a, b) {
                (Value::Float(x), Value::Float(y)) if !x.is_nan() => {
                    assert_eq!(x.to_bits(), y.to_bits())
                }
                _ => assert_eq!(a, b),
            }
        }
    }
}
