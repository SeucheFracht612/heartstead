//! Opens the database of a world, and writes to it.

use std::{
    fs::{self, File},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hs_core::jobs::{Finished, JobPool, Lane, Outcome, Priority};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::{
    OpenError, SaveError,
    files::Folder,
    records::{Reader, Readers, Records, Table, key_sum},
};

/// Tells our files from those of other programs. "HSTD" in ASCII.
const APPLICATION: i32 = 0x4853_5444;

/// How long to wait for another thread that uses the database. Usually, nobody has to.
pub const BUSY: Duration = Duration::from_secs(5);

/// A chunk that somebody has changed fits into one of these.
const PAGE_BYTES: i32 = 8192;

/// What the last save has written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    pub records: usize,
    /// Of those records, with their keys.
    pub bytes: u64,
    pub time: Duration,
}

/// A world that is open. Nobody else can open it until this is dropped, which waits for a save
/// that has begun.
pub struct Database {
    /// One thread for one save at a time.
    lane: Lane<Result<Saved, SaveError>>,
    _pool: JobPool,
    is_saving: bool,
    connection: Arc<Mutex<Connection>>,
    format: u32,
    _lock: File,
    readers: Arc<Readers>,
}

impl Database {
    /// Opens the world in this folder, or creates it. `format` is what new records are written in,
    /// and the newest one that the game can read.
    pub fn open(folder: &Path, format: u32) -> Result<Self, OpenError> {
        let (folder, lock) = Folder::open(folder)?;
        Self::inside(folder, lock, format)
    }

    /// A new world in a folder that disappears with it.
    pub fn temporary(format: u32) -> Result<Self, OpenError> {
        let (folder, lock) = Folder::temporary()?;
        Self::inside(folder, lock, format)
    }

    fn inside(folder: Folder, lock: File, format: u32) -> Result<Self, OpenError> {
        let path = || folder.path().to_owned();
        let failed = |source| match source {
            SaveError::Damaged(_) => OpenError::Damaged(path()),
            source => OpenError::Database {
                path: path(),
                source,
            },
        };
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(folder.database(), flags);
        let mut connection = connection.map_err(|error| failed(error.into()))?;
        match look(&connection) {
            Ok(Found::World(found)) if found > format => {
                return Err(OpenError::Newer {
                    path: path(),
                    found,
                    known: format,
                });
            }
            Ok(Found::World(_)) => check_keys(&connection).map_err(failed)?,
            Ok(Found::Nothing) => {}
            Ok(Found::Other) => return Err(OpenError::Foreign(folder.database())),
            Err(error) if error.sqlite_error_code() == Some(NOT_ONE) => {
                return Err(OpenError::Foreign(folder.database()));
            }
            Err(error) => return Err(failed(error.into())),
        }
        prepare(&mut connection).map_err(|error| failed(error.into()))?;
        let cannot_start = |error: std::io::Error| failed(error.into());
        let pool = JobPool::new(1, 1).map_err(cannot_start)?;
        Ok(Self {
            lane: pool.lane(1),
            _pool: pool,
            is_saving: false,
            connection: Arc::new(Mutex::new(connection)),
            format,
            _lock: lock,
            readers: Arc::new(Readers::new(folder)),
        })
    }

    pub fn folder(&self) -> &Path {
        self.readers.folder().path()
    }

    pub fn reader(&self) -> Reader {
        Reader::new(self.readers.clone())
    }

    /// Writes everything that `write` puts there, on another thread. If that fails, nothing has
    /// changed.
    ///
    /// # Panics
    /// If nobody has asked for the result of the last one.
    pub fn begin(
        &mut self,
        write: impl FnOnce(&mut Records) -> Result<(), SaveError> + Send + 'static,
    ) {
        assert!(!self.is_saving, "only one save at a time");
        let connection = self.connection.clone();
        let format = self.format;
        let job = move |_: &_| save(&connection, format, write);
        let submitted = self.lane.submit(Priority::Urgent, job);
        submitted.expect("nothing else is waiting");
        self.is_saving = true;
    }

    /// Whether somebody still has to ask for a result.
    pub fn is_saving(&self) -> bool {
        self.is_saving
    }

    /// The result of the save that has begun, if it is finished.
    pub fn poll(&mut self) -> Option<Result<Saved, SaveError>> {
        let finished = self.lane.try_next()?;
        Some(self.finish(finished))
    }

    /// The same, but waits for it. `None` if nothing has begun.
    pub fn wait(&mut self) -> Option<Result<Saved, SaveError>> {
        while self.is_saving {
            if let Some(finished) = self.lane.wait_next(Duration::from_secs(1)) {
                return Some(self.finish(finished));
            }
        }
        None
    }

    fn finish(&mut self, finished: Finished<Result<Saved, SaveError>>) -> Result<Saved, SaveError> {
        self.is_saving = false;
        match finished.outcome {
            Outcome::Done(result) => result,
            Outcome::Panicked(why) => Err(SaveError::Crashed(why)),
            Outcome::Cancelled => unreachable!("nobody cancels a save"),
        }
    }

    /// Writes a copy of the world next to it, and replaces the last one with this name.
    pub fn copy(&self, name: &str) -> Result<(), SaveError> {
        let folder = self.folder();
        let unfinished = folder.join(format!("{name}.unfinished"));
        if unfinished.exists() {
            fs::remove_file(&unfinished)?;
        }
        let connection = self.connection.lock().map_err(|_| crashed())?;
        let path = unfinished.to_str().expect("SQLite has opened its folder");
        connection.execute("VACUUM INTO ?1", [path])?;
        // SQLite leaves this to the system.
        File::options().write(true).open(&unfinished)?.sync_all()?;
        fs::rename(&unfinished, folder.join(format!("{name}.db")))?;
        Ok(())
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        // Whoever writes should be the last one, because only they can tidy up the files.
        self.readers.close();
    }
}

const NOT_ONE: rusqlite::ErrorCode = rusqlite::ErrorCode::NotADatabase;

enum Found {
    /// With its format.
    World(u32),
    /// A new file.
    Nothing,
    Other,
}

fn look(connection: &Connection) -> rusqlite::Result<Found> {
    connection.busy_timeout(BUSY)?;
    let number = |name| connection.pragma_query_value(None, name, |row| row.get::<_, i32>(0));
    let sql = "SELECT count(*) FROM sqlite_schema";
    let tables: i64 = connection.query_row(sql, [], |row| row.get(0))?;
    Ok(match number("application_id")? {
        APPLICATION => Found::World(number("user_version")?.cast_unsigned()),
        0 if tables == 0 => Found::Nothing,
        _ => Found::Other,
    })
}

/// Whether all keys that have ever been written are still there.
fn check_keys(connection: &Connection) -> Result<(), SaveError> {
    let has = |name: &str| -> rusqlite::Result<bool> {
        let sql = "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1";
        connection.prepare_cached(sql)?.exists([name])
    };
    let has_sums = has("sums")?;
    for table in Table::ALL {
        let name = table.name();
        let mut sum = 0i64;
        if has(name)? {
            let sql = format!("SELECT key FROM {name} INDEXED BY {name}_keys");
            let mut keys = connection.prepare(&sql)?;
            let mut rows = keys.query([])?;
            while let Some(row) = rows.next()? {
                sum = sum.wrapping_add(key_sum(&row.get::<_, Vec<u8>>(0)?));
            }
        }
        let sql = "SELECT sum FROM sums WHERE name = ?1";
        let expected: Option<i64> = match has_sums {
            true => connection
                .query_row(sql, [name], |row| row.get(0))
                .optional()?,
            false => None,
        };
        if sum != expected.unwrap_or(0) {
            return Err(SaveError::Damaged(format!("the keys of `{name}`")));
        }
    }
    Ok(())
}

/// Makes everything that is not there yet.
fn prepare(connection: &mut Connection) -> rusqlite::Result<()> {
    // Only matters for a new file.
    connection.pragma_update(None, "page_size", PAGE_BYTES)?;
    connection.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
    // Otherwise, the last saves could be gone if the power fails.
    connection.pragma_update(None, "synchronous", "FULL")?;
    let sql = "SELECT name FROM sqlite_schema WHERE type = 'table'";
    let names = connection
        .prepare(sql)?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let missing = |name: &str| !names.iter().any(|known| known == name);
    let transaction = connection.transaction()?;
    if missing("sums") {
        transaction.pragma_update(None, "application_id", APPLICATION)?;
        transaction.execute_batch(
            "CREATE TABLE sums(name TEXT PRIMARY KEY NOT NULL, sum INTEGER NOT NULL) STRICT",
        )?;
    }
    for table in Table::ALL {
        let name = table.name();
        if missing(name) {
            // With an index of its own, because the records are too large for the tree in which
            // SQLite would look for keys otherwise.
            transaction.execute_batch(&format!(
                "CREATE TABLE {name}(key BLOB NOT NULL, record BLOB NOT NULL) STRICT;
                CREATE UNIQUE INDEX {name}_keys ON {name}(key);"
            ))?;
            let sql = "INSERT INTO sums(name, sum) VALUES(?1, 0)";
            transaction.execute(sql, params![name])?;
        }
    }
    transaction.commit()
}

fn save(
    connection: &Mutex<Connection>,
    format: u32,
    write: impl FnOnce(&mut Records) -> Result<(), SaveError>,
) -> Result<Saved, SaveError> {
    let start = Instant::now();
    let mut connection = connection.lock().map_err(|_| crashed())?;
    // Without a commit, it takes everything back.
    let transaction = connection.transaction()?;
    let mut records = Records::new(&transaction, format);
    write(&mut records)?;
    records.finish()?;
    let (records, bytes) = (records.records, records.bytes);
    transaction.pragma_update(None, "user_version", format.cast_signed())?;
    transaction.commit()?;
    Ok(Saved {
        records,
        bytes,
        time: start.elapsed(),
    })
}

fn crashed() -> SaveError {
    SaveError::Crashed("an earlier one".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a power failure could show that this is wrong.
    #[test]
    fn a_save_waits_until_it_is_on_the_disk() {
        const FULL: i64 = 2;
        let database = Database::temporary(1).unwrap();
        let connection = database.connection.lock().unwrap();
        let found = connection.pragma_query_value(None, "synchronous", |row| row.get(0));
        assert_eq!(found, Ok(FULL));
    }

    #[test]
    fn a_full_disk_is_an_error_and_loses_nothing() {
        let mut database = Database::temporary(1).unwrap();
        let connection = database.connection.clone();
        let mut put = |key: &'static [u8], size| {
            database.begin(move |records| records.put(Table::Chunks, key, &vec![7; size]));
            database.wait().unwrap()
        };
        put(b"small", 10).unwrap();
        // It can never be less than what it has now.
        let connection = connection.lock().unwrap();
        connection
            .query_row("PRAGMA max_page_count = 1", [], |_| Ok(()))
            .unwrap();
        drop(connection);
        assert!(matches!(put(b"large", 1 << 20), Err(SaveError::Full)));
        let reader = database.reader();
        assert!(reader.get(Table::Chunks, b"large").unwrap().is_none());
        let small = reader.get(Table::Chunks, b"small").unwrap().unwrap();
        assert_eq!(small.data, [7; 10]);
    }
}
