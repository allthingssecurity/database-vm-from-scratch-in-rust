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
    /// A sync failed (spec 13.1.3): what it should have made durable may
    /// be lost, and no later sync can say otherwise. The pager stops;
    /// only reopening the database (recovery) goes on. Which file.
    Sync(&'static str, std::io::Error),
    /// An earlier write or sync failed; the pager does nothing more.
    Broken,
    /// Another connection holds a lock we need (spec 12.5): SQLite's
    /// SQLITE_BUSY. Retry later, or set a busy timeout.
    Busy { what: &'static str },
    /// A write in a transaction whose snapshot is no longer the newest
    /// commit (spec 12.3): SQLite's SQLITE_BUSY_SNAPSHOT. Roll back and
    /// run the transaction again.
    Snapshot,
    /// `begin` or `checkpoint` while a transaction is open.
    InTransaction,
    /// A name the catalog does not have, already has, or refuses
    /// (chapter 12): PostgreSQL's code for the same condition on a table.
    Catalog { code: &'static str, msg: String },
}

impl StoreError {
    /// The SQLSTATE-style code a program sees (WRITERS: PostgreSQL's
    /// codes where one fits), for the errors that have one.
    pub fn sqlstate(&self) -> Option<&'static str> {
        match self {
            StoreError::Busy { .. } => Some("55P03"),
            StoreError::Snapshot => Some("40001"),
            StoreError::InTransaction => Some("25001"),
            // PostgreSQL's io_error: class 58, "system error".
            StoreError::Sync(..) => Some("58030"),
            // PostgreSQL's program_limit_exceeded (chapter 10).
            StoreError::KeyTooLong { .. } => Some("54000"),
            StoreError::Catalog { code, .. } => Some(code),
            // Chapter 21: a file a newer platodb wrote with a higher write
            // version (spec 4.13); PostgreSQL's read_only_sql_transaction.
            StoreError::ReadOnly => Some("25006"),
            // Chapter 24: what the disk did and what the bytes say, as
            // spec 10.8 promises (58030 from the disk, XX001 for corrupt
            // data). Before, these reached a program with no code, and
            // the server sent XX000, the code of a bug.
            StoreError::Io(_) | StoreError::Broken => Some("58030"),
            // A file from a newer platodb is not damaged: no code, and
            // the same words at every door (chapter 21).
            StoreError::Format(FormatError::TooNew { .. }) => None,
            StoreError::Format(_)
            | StoreError::NoSuchPage { .. }
            | StoreError::Corrupt { .. } => Some("XX001"),
            StoreError::ValueTooLong { .. } => Some("54000"),
            _ => None,
        }
    }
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
            StoreError::Busy { what } => {
                write!(f, "database is locked: {what} is held elsewhere")
            }
            StoreError::Snapshot => {
                write!(f, "could not serialize access due to concurrent update")
            }
            StoreError::InTransaction => {
                write!(f, "there is already a transaction in progress")
            }
            StoreError::Sync(what, e) => write!(
                f,
                "could not sync the {what}: {e}; the database must be \
                 reopened"
            ),
            StoreError::Broken => write!(
                f,
                "an earlier write or sync failed; reopen the database to \
                 recover"
            ),
            StoreError::Catalog { msg, .. } => write!(f, "{msg}"),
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
