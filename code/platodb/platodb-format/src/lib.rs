//! platodb's bytes: values and their two encodings (rows and
//! order-preserving keys), the file header on page 0, the common page
//! header, and CRC32C. Spec chapters 2.1, 3 and 4.2 to 4.3.
//!
//! Everything here reads untrusted bytes, so every decoder returns a
//! `FormatError` that says what was wrong and at which offset; nothing
//! panics on input, and there is no `unsafe`.
#![forbid(unsafe_code)]

pub mod crc32c;
mod error;
pub mod header;
pub mod key;
pub mod literal;
pub mod page;
pub mod row;
pub mod value;
pub mod varint;

pub use error::FormatError;
pub use value::Value;

/// Every page of a platodb file is this many bytes (spec 4.3).
pub const PAGE_SIZE: usize = 4096;
