use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
};

use hs_core::rng::{Rng, Seed};
use hs_persist::{Database, OpenError, Reader, Records, SaveError, Table};

const FORMAT: u32 = 3;

/// A folder that disappears at the end of a test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("hs_persist-{}-{count}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // An older process with the same number may have crashed.
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn world(&self) -> PathBuf {
        self.0.join("world")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open(folder: &Path) -> Database {
    Database::open(folder, FORMAT).unwrap()
}

fn write(
    database: &mut Database,
    job: impl FnOnce(&mut Records) -> Result<(), SaveError> + Send + 'static,
) -> Result<(), SaveError> {
    database.begin(job);
    database.wait().expect("a save has just begun").map(drop)
}

type Model = BTreeMap<(Table, Vec<u8>), Vec<u8>>;

fn everything(reader: &Reader) -> Result<Model, SaveError> {
    let mut found = Model::new();
    for table in Table::ALL {
        for (key, record) in reader.all(table)? {
            assert_eq!(record.format, FORMAT);
            found.insert((table, key), record.data);
        }
    }
    Ok(found)
}

fn bytes(rng: &mut Rng, most: u32) -> Vec<u8> {
    (0..rng.below(most + 1))
        .map(|_| rng.below(256) as u8)
        .collect()
}

#[test]
fn it_holds_what_the_last_successful_save_has_written() {
    let folder = Folder::new();
    let mut rng = Rng::new(Seed(1));
    let mut database = open(&folder.world());
    let mut model = Model::new();
    let (mut failures, mut starts) = (0, 0);
    for round in 0..300 {
        let mut next = model.clone();
        let mut steps = vec![];
        for _ in 0..rng.below(20) {
            let table = Table::ALL[rng.below(Table::ALL.len() as u32) as usize];
            // Few different keys, so that they are often there already.
            let key = bytes(&mut rng, 1);
            let data = (rng.below(3) > 0).then(|| {
                let most = [10, 1000, 100_000][rng.below(3) as usize];
                bytes(&mut rng, most)
            });
            match &data {
                Some(data) => next.insert((table, key.clone()), data.clone()),
                None => next.remove(&(table, key.clone())),
            };
            steps.push((table, key, data));
        }
        let fails = rng.below(5) == 0;
        let done = write(&mut database, move |records| {
            for (table, key, data) in steps {
                match data {
                    Some(data) => records.put(table, &key, &data)?,
                    None => records.remove(table, &key)?,
                }
            }
            match fails {
                true => Err(SaveError::Full),
                false => Ok(()),
            }
        });
        assert_eq!(done.is_err(), fails, "in round {round}");
        match fails {
            true => failures += 1,
            false => model = next,
        }
        if rng.below(10) == 0 {
            drop(database);
            database = open(&folder.world());
            starts += 1;
        }
        let reader = database.reader();
        assert!(everything(&reader).unwrap() == model, "in round {round}");
        let table = Table::ALL[rng.below(Table::ALL.len() as u32) as usize];
        let key = bytes(&mut rng, 1);
        let one = reader.get(table, &key).unwrap();
        assert_eq!(one.map(|one| one.data), model.get(&(table, key)).cloned());
    }
    assert!(failures > 20 && starts > 10);
}

#[test]
fn everybody_reads_only_whole_saves() {
    let mut database = Database::temporary(FORMAT).unwrap();
    let save = |number: u32| {
        move |records: &mut Records| {
            for key in 0..50u8 {
                records.put(Table::Values, &[key], &number.to_le_bytes())?;
            }
            Ok(())
        }
    };
    write(&mut database, save(0)).unwrap();
    let reader = database.reader();
    let is_over = AtomicBool::new(false);
    thread::scope(|scope| {
        let read = || {
            let mut last = 0;
            let mut different = 0;
            while !is_over.load(Ordering::Relaxed) || different == 0 {
                let all = reader.all(Table::Values).unwrap();
                assert_eq!(all.len(), 50);
                assert!(all.iter().all(|(_, record)| record.data == all[0].1.data));
                let number = u32::from_le_bytes(all[0].1.data[..].try_into().unwrap());
                assert!(number >= last);
                different += u32::from(number > last);
                last = number;
            }
        };
        for _ in 0..4 {
            scope.spawn(read);
        }
        for number in 1..=100 {
            write(&mut database, save(number)).unwrap();
        }
        is_over.store(true, Ordering::Relaxed);
    });
}

#[test]
fn a_save_says_how_much_it_was() {
    let mut database = Database::temporary(FORMAT).unwrap();
    assert!(database.poll().is_none() && database.wait().is_none());
    database.begin(|records| {
        records.put(Table::Players, b"a", &[7; 500])?;
        records.put(Table::Players, b"b", &[7; 500])?;
        records.remove(Table::Players, b"c")
    });
    assert!(database.is_saving());
    let saved = database.wait().unwrap().unwrap();
    assert!(!database.is_saving());
    assert_eq!(saved.records, 2);
    // Each with a key, its format, and a checksum.
    assert_eq!(saved.bytes, 2 * (1 + 4 + 8 + 500));
    assert!(!saved.time.is_zero());
}

#[test]
fn a_crash_while_saving_writes_nothing() {
    let mut database = Database::temporary(FORMAT).unwrap();
    let done = write(&mut database, |records| {
        records.put(Table::World, b"a", b"b")?;
        panic!("on purpose");
    });
    assert!(matches!(done, Err(SaveError::Crashed(why)) if why == "on purpose"));
    assert!(everything(&database.reader()).unwrap().is_empty());
    // Nobody knows what else is wrong.
    let done = write(&mut database, |_| Ok(()));
    assert!(matches!(done, Err(SaveError::Crashed(_))));
}

#[test]
fn no_damaged_byte_goes_unnoticed() {
    let folder = Folder::new();
    let mut rng = Rng::new(Seed(2));
    let mut database = open(&folder.world());
    let mut model = Model::new();
    for index in 0..60 {
        let table = Table::ALL[index % Table::ALL.len()];
        let most = [30, 3000][index % 2];
        model.insert((table, bytes(&mut rng, 20)), bytes(&mut rng, most));
    }
    let records = model.clone();
    write(&mut database, move |writer| {
        for ((table, key), data) in &records {
            writer.put(*table, key, data)?;
        }
        Ok(())
    })
    .unwrap();
    drop(database);
    let file = folder.world().join("world.db");
    let good = fs::read(&file).unwrap();

    let mut noticed = 0;
    let anywhere = (0..800).map(|_| rng.below(good.len() as u32) as usize);
    let mut places: Vec<_> = anywhere.collect();
    // Also in each place where a key or the name of a table is, because they are only a small part
    // of the file. With another key, a record would seem to have never been there.
    let keys = model.keys().map(|(_, key)| &key[..]);
    let names = "world materials fields generators players field_values chunks".split(' ');
    let names = names.map(str::as_bytes);
    for text in keys.filter(|key| key.len() > 3).chain(names) {
        let found = (good.windows(text.len()).enumerate()).filter(|(_, bytes)| *bytes == text);
        places.extend(found.map(|(at, _)| at + rng.below(text.len() as u32) as usize));
    }
    assert!(places.len() > 800 + 2 * (40 + 7), "{}", places.len());
    for place in places {
        let mut bad = good.clone();
        bad[place] ^= 1 << rng.below(8);
        fs::write(&file, &bad).unwrap();
        match Database::open(&folder.world(), FORMAT) {
            Ok(database) => {
                let reader = database.reader();
                // Single records are found in another way than all of them.
                let one_by_one = model.keys().map(|(table, key)| {
                    let record = reader.get(*table, key)?;
                    Ok(record.map(|record| ((*table, key.clone()), record.data)))
                });
                let one_by_one: Result<Vec<_>, SaveError> = one_by_one.collect();
                let one_by_one = one_by_one.map(|all| all.into_iter().flatten().collect());
                let mut is_noticed = false;
                for found in [everything(&reader), one_by_one] {
                    match found {
                        Ok(found) => assert!(found == model, "byte {place} changes what is read"),
                        Err(SaveError::Damaged(_)) => is_noticed = true,
                        Err(error) => panic!("byte {place}: {error}"),
                    }
                }
                noticed += u32::from(is_noticed);
            }
            Err(error) => {
                noticed += 1;
                assert!(
                    matches!(
                        error,
                        OpenError::Damaged(_) | OpenError::Foreign(_) | OpenError::Newer { .. }
                    ),
                    "byte {place}: {error}"
                );
                assert!(
                    fs::read(&file).unwrap() == bad,
                    "byte {place}: it was changed"
                );
            }
        }
        for rest in ["world.db-wal", "world.db-shm"] {
            let _ = fs::remove_file(folder.world().join(rest));
        }
    }
    assert!(noticed > 150, "only {noticed} were noticed");
}

#[test]
fn a_record_that_has_been_cut_off_is_damaged() {
    let folder = Folder::new();
    let mut database = open(&folder.world());
    let put = |records: &mut Records| records.put(Table::Chunks, b"a", b"1");
    write(&mut database, put).unwrap();
    drop(database);
    let raw = rusqlite::Connection::open(folder.world().join("world.db")).unwrap();
    let count = "SELECT length(record) FROM chunks";
    let length: u32 = raw.query_row(count, [], |row| row.get(0)).unwrap();
    for length in (0..length).rev() {
        let sql = "UPDATE chunks SET record = substr(record, 1, ?1)";
        assert_eq!(raw.execute(sql, [length]), Ok(1));
        let read = open(&folder.world()).reader().get(Table::Chunks, b"a");
        assert!(
            matches!(read, Err(SaveError::Damaged(_))),
            "{length}: {read:?}"
        );
    }
}

/// Without it, nobody could notice a missing record any more.
#[test]
fn a_table_that_has_lost_its_checksum_is_damaged() {
    let folder = Folder::new();
    let mut database = open(&folder.world());
    let put = |records: &mut Records| records.put(Table::Chunks, b"a", b"1");
    write(&mut database, put).unwrap();
    drop(database);
    let raw = rusqlite::Connection::open(folder.world().join("world.db")).unwrap();
    let sql = "DELETE FROM sums WHERE name = 'chunks'";
    assert_eq!(raw.execute(sql, []), Ok(1));
    drop(raw);
    let opened = Database::open(&folder.world(), FORMAT).map(drop);
    assert!(matches!(opened, Err(OpenError::Damaged(_))), "{opened:?}");
}

#[test]
fn nobody_else_can_open_it_meanwhile() {
    let folder = Folder::new();
    let database = open(&folder.world());
    let second = Database::open(&folder.world(), FORMAT);
    assert!(matches!(second, Err(OpenError::Open(_))));
    drop(database);
    open(&folder.world());
}

#[test]
fn a_newer_format_is_refused_and_an_older_one_is_known() {
    let folder = Folder::new();
    let put = |database: &mut Database, key: &'static [u8]| {
        write(database, |records| records.put(Table::World, key, b"data")).unwrap();
    };
    put(&mut open(&folder.world()), b"old");
    let error = Database::open(&folder.world(), FORMAT - 1).err().unwrap();
    let OpenError::Newer { found, known, .. } = error else {
        panic!("{error}");
    };
    assert_eq!((found, known), (FORMAT, FORMAT - 1));

    // Whoever only looks does not keep the older version out.
    let mut newer = Database::open(&folder.world(), FORMAT + 1).unwrap();
    drop(newer);
    drop(open(&folder.world()));
    newer = Database::open(&folder.world(), FORMAT + 1).unwrap();
    put(&mut newer, b"new");
    let format = |key| {
        newer
            .reader()
            .get(Table::World, key)
            .unwrap()
            .unwrap()
            .format
    };
    assert_eq!((format(b"old"), format(b"new")), (FORMAT, FORMAT + 1));
    drop(newer);
    let error = Database::open(&folder.world(), FORMAT).err().unwrap();
    assert!(matches!(error, OpenError::Newer { .. }));
}

#[test]
fn only_worlds_are_opened() {
    let folder = Folder::new();
    let world = folder.world();
    let refused = |what: &str| {
        let error = Database::open(&world, FORMAT).err().expect(what);
        assert!(matches!(error, OpenError::Foreign(_)), "{what}: {error}");
        fs::remove_dir_all(&world).unwrap();
    };

    // For example a folder that somebody has chosen by mistake.
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("homework.txt"), "").unwrap();
    refused("a folder with something else");

    fs::create_dir_all(&world).unwrap();
    fs::write(
        world.join("world.db"),
        "a completely different file".repeat(100),
    )
    .unwrap();
    refused("another file");

    fs::create_dir_all(&world).unwrap();
    let other = rusqlite::Connection::open(world.join("world.db")).unwrap();
    other.execute_batch("CREATE TABLE a(b)").unwrap();
    drop(other);
    refused("the database of another program");

    fs::write(&world, "").unwrap();
    let error = Database::open(&world, FORMAT).err().unwrap();
    assert!(matches!(error, OpenError::Folder { .. }), "{error}");
    fs::remove_file(&world).unwrap();

    // Only the lock, because the program was killed before it could do more.
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("lock"), "").unwrap();
    open(&world);
}

#[test]
fn temporary_ones_leave_nothing_behind() {
    let database = Database::temporary(FORMAT).unwrap();
    let folder = database.folder().to_owned();
    assert!(folder.join("world.db").exists());
    let second = Database::temporary(FORMAT).unwrap();
    assert!(folder.exists(), "it is still in use");
    assert_ne!(second.folder(), folder);

    // A reader may be the last one who uses it.
    let reader = database.reader();
    reader.all(Table::World).unwrap();
    drop(database);
    assert!(reader.all(Table::World).unwrap().is_empty());
    drop(reader);
    assert!(!folder.exists());

    // What a program leaves when it is killed.
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("lock"), "").unwrap();
    fs::write(folder.join("world.db"), "").unwrap();
    let _third = Database::temporary(FORMAT).unwrap();
    assert!(!folder.exists());
    assert!(second.folder().exists());
}

/// So nobody loses the last saves by copying only that.
#[test]
fn a_closed_world_is_a_single_file() {
    let folder = Folder::new();
    let mut database = open(&folder.world());
    let put = |records: &mut Records| records.put(Table::World, b"a", b"1");
    write(&mut database, put).unwrap();
    let reader = database.reader();
    assert!(reader.get(Table::World, b"a").unwrap().is_some());
    drop(database);
    let files = fs::read_dir(folder.world()).unwrap();
    let files = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    assert_eq!(
        files.collect::<BTreeSet<_>>(),
        ["lock", "world.db"].map(str::to_owned).into()
    );
    drop(reader);
}

#[test]
fn a_copy_is_a_world_like_the_original() {
    let folder = Folder::new();
    let mut database = open(&folder.world());
    write(&mut database, |records| {
        records.put(Table::World, b"a", b"1")
    })
    .unwrap();
    database.copy("before").unwrap();
    write(&mut database, |records| {
        records.put(Table::World, b"a", b"2")
    })
    .unwrap();

    let copied = |name: &str| {
        let other = Folder::new();
        fs::create_dir_all(other.world()).unwrap();
        let from = folder.world().join(format!("{name}.db"));
        fs::copy(from, other.world().join("world.db")).unwrap();
        let record = open(&other.world()).reader().get(Table::World, b"a");
        record.unwrap().unwrap().data
    };
    assert_eq!(copied("before"), b"1");
    // Only the newest one stays, also if the game has crashed while it made another one.
    fs::write(folder.world().join("before.unfinished"), "half of it").unwrap();
    database.copy("before").unwrap();
    assert_eq!(copied("before"), b"2");
    let files = fs::read_dir(folder.world()).unwrap();
    let copies = files.filter(|file| {
        let name = file.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with("before")
    });
    assert_eq!(copies.count(), 1);
}
