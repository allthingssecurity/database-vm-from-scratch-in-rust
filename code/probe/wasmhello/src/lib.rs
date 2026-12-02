use wasm_bindgen::prelude::*;

/// Sum of a page's bytes: a stand-in for a checksum over a 4 KiB page.
#[wasm_bindgen]
pub fn page_sum(page: &[u8]) -> u32 {
    page.iter().map(|&b| b as u32).sum()
}
