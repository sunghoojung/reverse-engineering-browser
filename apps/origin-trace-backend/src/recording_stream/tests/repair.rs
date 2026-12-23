//! The index of a stream is a cache of it, so nothing that happens to the
//! index stands in the way of the recording: a damaged, half-written or
//! foreign one is built again, and one that cannot be beside the recording is
//! kept elsewhere. The same as `index_db` promises for the other indexes.
use super::{
    files::{Disk, StreamSpec},
    reader::{all_steps, looped, open},
};
use crate::recording_stream::{
    error::Reason,
    reader::{StreamReader, index_path},
    service::Service,
    steps::Detail,
};
use rusqlite::Connection;
use std::{
    fs::{self, File},
    io::{Seek, SeekFrom, Write},
    path::Path,
    time::{Duration, Instant},
};

fn recorded() -> Disk {
    let (words, _) = looped(40, 6);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    disk
}

/// Everything an index is asked for, from the beginning and by function.
fn answers(reader: &StreamReader) -> String {
    let indexed = reader.indexed().unwrap();
    let functions = indexed.index.functions(None, None, None, 1000).unwrap();
    let sites: Vec<_> = functions
        .iter()
        .map(|(key, _)| {
            (
                indexed.index.sites(*key).unwrap(),
                indexed.index.call_sites(*key).unwrap(),
            )
        })
        .collect();
    let steps = all_steps(reader, Detail::Instruction, 500).len();
    format!("{functions:?} {sites:?} {steps}")
}

/// Builds the index of a session once and closes it, with everything in the
/// one file.
fn built(disk: &Disk) -> String {
    let reader = open(disk, 1);
    reader.build(None).unwrap();
    let answers = answers(&reader);
    drop(reader);
    sql(disk, "PRAGMA wal_checkpoint(TRUNCATE)");
    answers
}

fn sql(disk: &Disk, sql: &str) {
    let connection = Connection::open(index_path(disk.session(), 1)).unwrap();
    // A pragma answers with rows, which a batch steps over.
    connection.execute_batch(sql).unwrap();
}

/// Overwrites the first page of a table, which no other table shares.
fn damage_table(index: &Path, table: &str) {
    overwrite(index, first_page(index, table));
}

fn overwrite(index: &Path, (from, size): (u64, usize)) {
    let mut file = File::options().write(true).open(index).unwrap();
    file.seek(SeekFrom::Start(from)).unwrap();
    file.write_all(&vec![0xa5; size]).unwrap();
}

/// Where that page is and how long, with nothing of it left in the log.
fn first_page(index: &Path, table: &str) -> (u64, usize) {
    let connection = Connection::open(index).unwrap();
    let busy: i64 = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .unwrap();
    assert_eq!(busy, 0);
    let (page, size): (u32, u32) = connection
        .query_row(
            "SELECT rootpage, page_size FROM sqlite_schema, pragma_page_size WHERE name = ?1",
            [table],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    (u64::from(page - 1) * u64::from(size), size as usize)
}

/// An index whose file is not one this version wrote, in any way, is deleted
/// and built again when it is opened.
#[test]
fn an_unusable_index_is_built_again() {
    let disk = recorded();
    let index = index_path(disk.session(), 1);
    let whole = built(&disk);
    let damages: [(&str, &dyn Fn()); 9] = [
        ("garbage", &|| {
            fs::write(&index, vec![b'x'; 40_000]).unwrap()
        }),
        ("cut off", &|| {
            let file = File::options().write(true).open(&index).unwrap();
            file.set_len(index.metadata().unwrap().len() / 3).unwrap();
        }),
        ("empty", &|| fs::write(&index, b"").unwrap()),
        ("another program's", &|| {
            fs::remove_file(&index).unwrap();
            sql(
                &disk,
                "CREATE TABLE theirs(a); INSERT INTO theirs VALUES (1);",
            );
        }),
        ("half made", &|| {
            sql(&disk, "DELETE FROM meta; DROP TABLE site;")
        }),
        ("a table is gone", &|| sql(&disk, "DROP TABLE site")),
        ("a table is another", &|| {
            sql(&disk, "DROP TABLE site; CREATE TABLE site(wasm INTEGER)");
        }),
        ("another version's", &|| {
            sql(
                &disk,
                "UPDATE meta SET format = 'reb-recording-index-v1/1'; UPDATE fn_stat SET steps = 7;",
            );
        }),
        // Up to layout 19 the version stood in a table of names and values.
        ("an older reader's", &|| {
            sql(
                &disk,
                "DROP TABLE meta; CREATE TABLE meta(k TEXT PRIMARY KEY, v) WITHOUT ROWID;
                 INSERT INTO meta VALUES ('version', 19); UPDATE fn_stat SET steps = 7;",
            );
        }),
    ];
    for (name, damage) in damages {
        damage();
        let reader = open(&disk, 1);
        reader.build(None).unwrap();
        assert_eq!(answers(&reader), whole, "{name}");
        assert_eq!(reader.progress().unwrap().persist_error, None, "{name}");
        drop(reader);
        assert_eq!(built(&disk), whole, "{name}");
    }
}

/// Damage that opening does not find is found by the read that meets it. The
/// next use builds the index again in the same process, whichever table it is
/// in, and an index opened with the damage already in it is no different.
#[test]
fn an_index_damaged_in_one_table_is_built_again_by_the_next_use() {
    let disk = recorded();
    let whole = built(&disk);
    let index = index_path(disk.session(), 1);
    for table in [
        "fn_stat",
        "site",
        "call_site",
        "checkpoint",
        "fact",
        "segment",
    ] {
        damage_table(&index, table);
        let reader = open(&disk, 1);
        // Nothing is met when another test's damage had every index checked.
        let met = reader
            .indexed()
            .and_then(|indexed| {
                let functions = indexed.index.functions(None, None, None, 1000)?;
                for (key, _) in functions {
                    indexed.index.sites(key)?;
                    indexed.index.call_sites(key)?;
                }
                for word in indexed.index.checkpoint_words(0, 1000)? {
                    indexed.index.bloom_at(word)?;
                }
                Ok(())
            })
            .err();
        if let Some(error) = &met {
            assert_eq!(error.reason, Reason::Index, "{table}");
            assert!(error.message.contains("recording-index"), "{error}");
        }
        reader.build(None).unwrap();
        assert_eq!(answers(&reader), whole, "{table}");
        let progress = reader.progress().unwrap();
        assert!(
            progress.complete && progress.persist_error.is_none(),
            "{table}"
        );
        let verdict = reader.verdict(None).unwrap();
        assert!(verdict.whole, "{table}: {verdict:#?}");
        drop(reader);
        assert_eq!(built(&disk), whole, "{table}");
    }
}

/// A reader that has the sound pages in memory finds the damage in the file
/// that another connection met.
#[test]
fn an_index_damaged_under_an_open_reader_is_built_again() {
    let disk = recorded();
    let whole = built(&disk);
    let index = index_path(disk.session(), 1);
    let reader = open(&disk, 1);
    assert_eq!(answers(&reader), whole);
    for table in ["fn_stat", "site"] {
        let page = first_page(&index, table);
        // The connection the reader keeps reads both tables whole.
        let functions = reader
            .with_index(|index| index.functions(None, None, None, 1000))
            .unwrap();
        for (key, _) in functions {
            reader.with_index(|index| index.sites(key)).unwrap();
        }
        overwrite(&index, page);
        let read = || {
            let indexed = reader.indexed()?;
            let functions = indexed.index.functions(None, None, None, 1000)?;
            functions
                .iter()
                .try_for_each(|(key, _)| indexed.index.sites(*key).map(drop))
        };
        // The first meets it, unless another test had this index checked.
        let _ = read();
        read().unwrap();
        reader.build(None).unwrap();
        assert_eq!(answers(&reader), whole, "{table}");
    }
}

/// Rows that are not what this version writes are found when one is read.
#[test]
fn a_checkpoint_that_is_none_builds_the_index_again() {
    let disk = recorded();
    let whole = built(&disk);
    let reader = open(&disk, 1);
    sql(&disk, "UPDATE checkpoint SET snap = x'0102'");
    let error = reader.progress().unwrap_err();
    assert_eq!(error.reason, Reason::Index);
    assert_eq!(reader.progress().unwrap().checkpoints, 0);
    reader.build(None).unwrap();
    assert_eq!(answers(&reader), whole);
    // An answer reads the index through a connection that cannot write it.
    sql(&disk, "UPDATE checkpoint SET snap = x'0102'");
    let snapshot = reader.indexed();
    assert_eq!(snapshot.err().unwrap().reason, Reason::Index);
    assert_eq!(reader.indexed().unwrap().progress.checkpoints, 0);
}

/// The listing and the worker mend an index on their own: nobody has to ask
/// twice or start the backend again.
#[test]
fn the_service_mends_a_damaged_index() {
    let disk = recorded();
    let index = index_path(disk.session(), 1);
    let service = Service::new();
    let whole = |service: &Service| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let stream = service
                .list(disk.session())
                .unwrap()
                .unwrap()
                .streams
                .remove(0);
            assert_eq!(stream.error, None);
            if stream.verdict.unwrap().whole {
                return;
            }
            assert!(Instant::now() < deadline, "the index was never built again");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    whole(&service);
    for table in ["checkpoint", "fact"] {
        // SQLite keeps pages in memory, so an open index meets the damage
        // when its connection reads the file again, as a new one does.
        service.forget(disk.session());
        damage_table(&index, table);
        whole(&service);
    }
}

/// A session made read-only after it was read keeps its index, and one that
/// never had one is still read.
#[cfg(unix)]
#[test]
fn a_read_only_session_is_indexed_elsewhere() {
    use std::os::unix::fs::PermissionsExt;
    // For root nothing is read-only.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let disk = recorded();
    let index = index_path(disk.session(), 1);
    let folder = index.parent().unwrap();
    let whole = built(&disk);
    let elsewhere = "The index cannot be written beside the evidence, so it is kept in a temporary folder until the backend stops: the folder is read-only";
    mode(&index, 0o400);
    mode(folder, 0o500);
    let reader = open(&disk, 1);
    let progress = reader.progress().unwrap();
    assert_eq!(progress.persist_error.as_deref(), Some(elsewhere));
    assert!(progress.complete, "it starts from the index the folder has");
    assert_eq!(answers(&reader), whole);
    drop(reader);
    mode(folder, 0o700);
    fs::remove_dir_all(folder).unwrap();
    mode(disk.session(), 0o500);
    let reader = open(&disk, 1);
    reader.build(None).unwrap();
    assert_eq!(answers(&reader), whole);
    let progress = reader.progress().unwrap();
    assert_eq!(progress.persist_error.as_deref(), Some(elsewhere));
    assert!(!folder.exists());
    mode(disk.session(), 0o700);
}

/// A disk that fills while an index is built leaves the recording readable:
/// the index moves to a temporary folder with what it had, and to memory when
/// that fills too.
#[test]
fn an_index_whose_disk_fills_is_kept_elsewhere() {
    let disk = recorded();
    let whole = built(&disk);
    fs::remove_file(index_path(disk.session(), 1)).unwrap();
    let reader = open(&disk, 1);
    for place in ["a temporary folder", "memory"] {
        // SQLite then fails as it does on a full disk.
        reader
            .with_index(|index| {
                index.limit_pages(1);
                Ok(())
            })
            .unwrap();
        let error = reader.build(None).unwrap_err();
        assert!(error.message.contains("the disk is full"), "{error}");
        assert_eq!(
            reader.progress().unwrap().persist_error.unwrap(),
            format!(
                "The index cannot be written beside the evidence, so it is kept in {place} until the backend stops: the disk is full"
            )
        );
    }
    reader.build(None).unwrap();
    assert_eq!(answers(&reader), whole);
    assert!(reader.verdict(None).unwrap().whole);
}
