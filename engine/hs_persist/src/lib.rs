//! The database of a world.
//!
//! A world is a folder with one database. It has a few tables, and each of them contains records:
//! bytes that belong to a key. What they mean is up to whoever writes them. Either everything that
//! belongs to one save is there, or nothing of it, whatever happens to the computer meanwhile.
//!
//! Damage does not go unnoticed. Each record has a checksum, and each table has one for its keys,
//! so that a missing record is not taken for one that never existed.

mod database;
mod files;
mod records;

use std::{io, path::PathBuf};

pub use database::{Database, Saved};
pub use records::{Reader, Record, Records, Table};

/// Why a world cannot be opened. It is as it was before.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("the folder `{}` cannot be used: {source}", path.display())]
    Folder { path: PathBuf, source: io::Error },
    #[error("`{}` is not a world", .0.display())]
    Foreign(PathBuf),
    #[error("the world in `{}` is already open in another game", .0.display())]
    Open(PathBuf),
    #[error("the world in `{}` was saved by a newer version of the game", path.display())]
    Newer {
        path: PathBuf,
        found: u32,
        known: u32,
    },
    #[error("the world in `{}` is damaged", .0.display())]
    Damaged(PathBuf),
    #[error("the world in `{}` cannot be opened: {source}", path.display())]
    Database { path: PathBuf, source: SaveError },
}

/// Why something cannot be written or read.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("the disk is full")]
    Full,
    /// With the place.
    #[error("the save is damaged: {0}")]
    Damaged(String),
    #[error("a save has crashed: {0}")]
    Crashed(String),
    #[error("a file cannot be written: {0}")]
    File(#[from] io::Error),
    #[error("the database does not work: {0}")]
    Database(rusqlite::Error),
}

impl From<rusqlite::Error> for SaveError {
    fn from(error: rusqlite::Error) -> Self {
        use rusqlite::{Error, ErrorCode};
        match (&error, error.sqlite_error_code()) {
            (_, Some(ErrorCode::DiskFull)) => Self::Full,
            (_, Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
            | (Error::InvalidColumnType(..), _) => Self::Damaged(error.to_string()),
            _ => Self::Database(error),
        }
    }
}
