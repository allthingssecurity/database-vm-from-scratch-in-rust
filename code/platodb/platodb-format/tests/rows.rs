//! The row encoding: round trips that keep every bit (a row, unlike a
//! key, keeps -0.0). The exact bytes are conformance vectors since
//! chapter 10 (conformance/format/rows.txt).
mod common;

use common::Rng;
use platodb_format::{Value, row};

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
