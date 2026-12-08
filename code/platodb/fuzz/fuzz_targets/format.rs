//! Chapter 24: the `format` target. What it checks is
//! `platodb_conformance::fuzz::format`; any panic, or an `Err`, is a bug.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(e) = platodb_conformance::fuzz::format(data) {
        panic!("format: {e}");
    }
});
