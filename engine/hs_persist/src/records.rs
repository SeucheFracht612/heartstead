//! What stands in the tables.

use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

use crate::{SaveError, database::BUSY, files::Folder};

/// Where records are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Table {
    /// About the world as a whole.
    World,
    Materials,
    Fields,
    Generators,
    Players,
    Values,
    Chunks,
}

impl Table {
    pub const ALL: [Self; 7] = [
        Self::World,
        Self::Materials,
        Self::Fields,
        Self::Generators,
        Self::Players,
        Self::Values,
        Self::Chunks,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::World => "world",
            Self::Materials => "materials",
            Self::Fields => "fields",
            Self::Generators => "generators",
            Self::Players => "players",
            Self::Values => "field_values",
            Self::Chunks => "chunks",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The format that the game had when it wrote this.
    pub format: u32,
    pub data: Vec<u8>,
}

/// The format and the checksum in front of each record.
const HEADER: usize = 4 + CHECKSUM;
const CHECKSUM: usize = 8;

/// Also covers where the record belongs, so that it cannot end up in another place.
fn checksum(table: Table, key: &[u8], format: [u8; 4], data: &[u8]) -> [u8; CHECKSUM] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(table.name().as_bytes());
    hasher.update(&(key.len() as u64).to_le_bytes());
    hasher.update(key);
    hasher.update(&format);
    hasher.update(data);
    let mut sum = [0; CHECKSUM];
    hasher.finalize_xof().fill(&mut sum);
    sum
}

fn pack(table: Table, key: &[u8], format: u32, data: &[u8]) -> Vec<u8> {
    let format = format.to_le_bytes();
    let mut record = Vec::with_capacity(HEADER + data.len());
    record.extend(format);
    record.extend(checksum(table, key, format, data));
    record.extend(data);
    record
}

fn unpack(table: Table, key: &[u8], mut record: Vec<u8>) -> Result<Record, SaveError> {
    let format = record.first_chunk().copied();
    let is_good = |format| record[4..HEADER] == checksum(table, key, format, &record[HEADER..]);
    let good = format.filter(|&format| record.len() >= HEADER && is_good(format));
    let format = good.ok_or_else(|| {
        let key: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        SaveError::Damaged(format!("the record {key} of `{}`", table.name()))
    })?;
    record.drain(..HEADER);
    Ok(Record {
        format: u32::from_le_bytes(format),
        data: record,
    })
}

/// What a key adds to the checksum of its table.
pub fn key_sum(key: &[u8]) -> i64 {
    let hash = *blake3::hash(key).as_bytes();
    i64::from_le_bytes(*hash.first_chunk().expect("it is longer"))
}

/// Everything that one save writes.
pub struct Records<'a> {
    transaction: &'a Transaction<'a>,
    format: u32,
    /// How the checksum of each table changes.
    sums: [i64; Table::ALL.len()],
    pub(crate) records: usize,
    pub(crate) bytes: u64,
}

impl<'a> Records<'a> {
    pub(crate) fn new(transaction: &'a Transaction<'a>, format: u32) -> Self {
        Self {
            transaction,
            format,
            sums: Default::default(),
            records: 0,
            bytes: 0,
        }
    }

    /// Replaces the record that was there.
    pub fn put(&mut self, table: Table, key: &[u8], data: &[u8]) -> Result<(), SaveError> {
        let name = table.name();
        let record = pack(table, key, self.format, data);
        let sql = format!("UPDATE {name} SET record = ?2 WHERE key = ?1");
        let mut update = self.transaction.prepare_cached(&sql)?;
        if update.execute(params![key, record])? == 0 {
            let sql = format!("INSERT INTO {name}(key, record) VALUES(?1, ?2)");
            let mut insert = self.transaction.prepare_cached(&sql)?;
            insert.execute(params![key, record])?;
            let sum = &mut self.sums[table as usize];
            *sum = sum.wrapping_add(key_sum(key));
        }
        self.records += 1;
        self.bytes += (key.len() + record.len()) as u64;
        Ok(())
    }

    /// Does nothing if there is no such record.
    pub fn remove(&mut self, table: Table, key: &[u8]) -> Result<(), SaveError> {
        let sql = format!("DELETE FROM {} WHERE key = ?1", table.name());
        if self.transaction.prepare_cached(&sql)?.execute([key])? > 0 {
            let sum = &mut self.sums[table as usize];
            *sum = sum.wrapping_sub(key_sum(key));
        }
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<(), SaveError> {
        for (table, change) in Table::ALL.into_iter().zip(self.sums) {
            if change != 0 {
                let sql = "SELECT sum FROM sums WHERE name = ?1";
                let sum: i64 = self
                    .transaction
                    .query_row(sql, [table.name()], |row| row.get(0))?;
                let sql = "UPDATE sums SET sum = ?2 WHERE name = ?1";
                self.transaction
                    .execute(sql, params![table.name(), sum.wrapping_add(change)])?;
            }
        }
        Ok(())
    }
}

/// Reads what the last save has written, from any thread, also while the next one is written.
#[derive(Clone)]
pub struct Reader(Arc<Readers>);

pub(crate) struct Readers {
    /// As many as there have ever been threads that were reading at the same moment.
    idle: Mutex<Vec<Connection>>,
    /// Has to be the last one, because nobody can remove files that are open.
    folder: Folder,
}

impl Readers {
    pub(crate) fn new(folder: Folder) -> Self {
        Self {
            idle: Mutex::default(),
            folder,
        }
    }

    pub(crate) fn folder(&self) -> &Folder {
        &self.folder
    }

    pub(crate) fn close(&self) {
        self.idle.lock().expect(NEVER_POISONED).clear();
    }
}

const NEVER_POISONED: &str = "nothing can panic while this is locked";

impl Reader {
    pub(crate) fn new(readers: Arc<Readers>) -> Self {
        Self(readers)
    }

    pub fn get(&self, table: Table, key: &[u8]) -> Result<Option<Record>, SaveError> {
        self.with(|connection| {
            let sql = format!("SELECT record FROM {} WHERE key = ?1", table.name());
            let mut get = connection.prepare_cached(&sql)?;
            let record = get.query_row([key], |row| row.get(0)).optional()?;
            record.map(|bytes| unpack(table, key, bytes)).transpose()
        })
    }

    /// All records with their keys, sorted by key.
    pub fn all(&self, table: Table) -> Result<Vec<(Vec<u8>, Record)>, SaveError> {
        self.with(|connection| {
            let sql = format!("SELECT key, record FROM {} ORDER BY key", table.name());
            let mut all = connection.prepare_cached(&sql)?;
            let mut rows = all.query([])?;
            let mut found = vec![];
            while let Some(row) = rows.next()? {
                let key: Vec<u8> = row.get(0)?;
                let record = unpack(table, &key, row.get(1)?)?;
                found.push((key, record));
            }
            Ok(found)
        })
    }

    fn with<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, SaveError>,
    ) -> Result<T, SaveError> {
        let idle = self.0.idle.lock().expect(NEVER_POISONED).pop();
        let connection = match idle {
            Some(connection) => connection,
            None => {
                let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                let connection = Connection::open_with_flags(self.0.folder.database(), flags)?;
                connection.busy_timeout(BUSY)?;
                connection
            }
        };
        let result = read(&connection);
        self.0.idle.lock().expect(NEVER_POISONED).push(connection);
        result
    }
}
