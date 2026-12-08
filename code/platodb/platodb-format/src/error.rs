use std::fmt;

/// What was wrong with a sequence of bytes, and where. Offsets count from
/// the start of the key, row or page being decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// The bytes ended in the middle of something.
    Truncated { what: &'static str, offset: usize },
    /// A type tag that the spec does not define.
    BadTag { tag: u8, offset: usize },
    /// A value that has a shorter or canonical encoding (spec 3.2).
    NotCanonical { what: &'static str, offset: usize },
    /// A 0x00 inside text or bytes not followed by 0xFF or 0x01.
    BadEscape { offset: usize },
    /// Text that is not UTF-8.
    BadUtf8 { offset: usize },
    /// A LEB128 number longer than ten bytes or above 2^64 - 1.
    BadVarint { offset: usize },
    /// A length or count above a limit of spec 3.5.
    TooLarge {
        what: &'static str,
        len: u64,
        max: u64,
    },
    /// Bytes left over after a complete row.
    Trailing { offset: usize },
    /// Page 0 does not start with the platodb magic.
    BadMagic,
    /// The header names a page size this platodb cannot use.
    PageSize(u32),
    /// The file needs a newer reader (spec 4.13).
    TooNew { read_version: u16 },
    /// The CRC32C stored in a page does not match its bytes.
    Checksum {
        page: u32,
        stored: u32,
        computed: u32,
    },
    /// A page header names a page type the spec does not define.
    PageType { page: u32, ty: u8 },
    /// A page header field points outside the page.
    PageField {
        page: u32,
        field: &'static str,
        value: u32,
    },
    /// A document's encoding breaks a rule of spec 3.3 (chapter 16).
    BadJson { what: &'static str, offset: usize },
    /// A column chunk breaks a rule of spec 3.4 (chapter 19).
    BadChunk { what: &'static str, offset: usize },
    /// The WAL header, or frame `frame` of the WAL, is not valid
    /// (spec 4.8).
    Wal {
        frame: Option<u32>,
        what: &'static str,
    },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use FormatError::*;
        match self {
            Truncated { what, offset } => {
                write!(f, "truncated {what} at offset {offset}")
            }
            BadTag { tag, offset } => {
                write!(f, "unknown type tag 0x{tag:02x} at offset {offset}")
            }
            NotCanonical { what, offset } => {
                write!(f, "non-canonical {what} at offset {offset}")
            }
            BadEscape { offset } => {
                write!(f, "bad escape after 0x00 at offset {offset}")
            }
            BadUtf8 { offset } => {
                write!(f, "text is not UTF-8 at offset {offset}")
            }
            BadVarint { offset } => {
                write!(f, "bad varint at offset {offset}")
            }
            TooLarge { what, len, max } => {
                write!(f, "{what} of {len} is over the limit of {max}")
            }
            Trailing { offset } => {
                write!(f, "unexpected bytes after the end at offset {offset}")
            }
            BadMagic => write!(f, "not a platodb database file (bad magic)"),
            PageSize(n) => write!(f, "unsupported page size {n}"),
            TooNew { read_version } => write!(
                f,
                "file needs read version {read_version}; this platodb \
                 reads version 1"
            ),
            Checksum {
                page,
                stored,
                computed,
            } => write!(
                f,
                "page {page}: checksum mismatch (stored 0x{stored:08x}, \
                 computed 0x{computed:08x})"
            ),
            PageType { page, ty } => {
                write!(f, "page {page}: unknown page type {ty}")
            }
            PageField { page, field, value } => {
                write!(f, "page {page}: {field} {value} is out of range")
            }
            BadJson { what, offset } => {
                write!(f, "bad json encoding: {what} at offset {offset}")
            }
            BadChunk { what, offset } => {
                write!(f, "bad column chunk: {what} at offset {offset}")
            }
            Wal { frame: None, what } => write!(f, "wal: {what}"),
            Wal {
                frame: Some(n),
                what,
            } => write!(f, "wal frame {n}: {what}"),
        }
    }
}

impl std::error::Error for FormatError {}
