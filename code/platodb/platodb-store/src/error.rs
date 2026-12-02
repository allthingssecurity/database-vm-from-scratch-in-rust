use platodb_format::FormatError;
use std::fmt;

/// What went wrong below a program: the file, its bytes, or the pool.
#[derive(Debug)]
pub enum StoreError {
    /// The operating system (or the browser) refused a read or write.
    Io(std::io::Error),
    /// The bytes on disk are not what the spec allows.
    Format(FormatError),
    /// Every frame of the buffer pool is pinned; nothing can be evicted.
    PoolFull { frames: usize },
    /// The file was written by a newer platodb (spec 4.13).
    ReadOnly,
    /// A page number beyond the end of the file.
    NoSuchPage { page: u32, count: u32 },
    /// A B+tree page, overflow chain or free-list page that breaks a rule
    /// of spec 4.4 to 4.6: what is wrong, and on which page.
    Corrupt { page: u32, what: String },
    /// A key longer than the 512 bytes of spec 3.5.
    KeyTooLong { len: usize },
    /// A value longer than the limit of spec 4.5.
    ValueTooLong { len: usize },
    /// An earlier write or sync failed; the pager does nothing more.
    Broken,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "{e}"),
            StoreError::Format(e) => write!(f, "{e}"),
            StoreError::PoolFull { frames } => {
                write!(f, "buffer pool full: all {frames} frames are pinned")
            }
            StoreError::ReadOnly => {
                write!(f, "file is read-only for this platodb version")
            }
            StoreError::NoSuchPage { page, count } => {
                write!(f, "page {page} does not exist (file has {count})")
            }
            StoreError::Corrupt { page, what } => {
                write!(f, "page {page}: {what}")
            }
            StoreError::KeyTooLong { len } => {
                write!(f, "key of {len} bytes is over the limit of 512")
            }
            StoreError::Broken => write!(
                f,
                "an earlier write failed; reopen the database to recover"
            ),
            StoreError::ValueTooLong { len } => write!(
                f,
                "value of {len} bytes is over the limit of {}",
                crate::node::MAX_VALUE
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> StoreError {
        StoreError::Io(e)
    }
}

impl From<FormatError> for StoreError {
    fn from(e: FormatError) -> StoreError {
        StoreError::Format(e)
    }
}
