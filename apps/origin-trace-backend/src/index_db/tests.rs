use super::*;
use std::{io::Write, time::Duration};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS lines(
    start INTEGER PRIMARY KEY, end INTEGER NOT NULL, seen INTEGER NOT NULL)";

fn open(path: &Path) -> Sidecar {
    Sidecar::open(path, ".test-v1", "test-v1", SCHEMA).unwrap()
}
fn far() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
fn append(path: &Path, bytes: &[u8]) {
    let mut file = File::options().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

fn fold_all(sidecar: &mut Sidecar, path: &Path) -> Position {
    fold_until(sidecar, path, far())
}
fn fold_until(sidecar: &mut Sidecar, path: &Path, deadline: Instant) -> Position {
    let mut file = File::open(path).unwrap();
    let position = sidecar.check(&mut file).unwrap();
    fold_file(sidecar, &mut file, &position, u64::MAX, deadline)
}
/// Folds `budget` bytes at a time until the whole file was read.
fn fold_in_steps(sidecar: &mut Sidecar, path: &Path, budget: u64) -> Position {
    let mut file = File::open(path).unwrap();
    let mut budget = budget;
    loop {
        let position = sidecar.check(&mut file).unwrap();
        let next = fold_file(sidecar, &mut file, &position, budget, far());
        if next.scanned_to == next.file_end {
            return next;
        }
        if next.indexed_to == position.indexed_to && !next.long_line {
            // The budget ended inside a line, which a larger one reads.
            budget += budget;
        }
    }
}
fn fold_file(
    sidecar: &mut Sidecar,
    file: &mut File,
    position: &Position,
    budget: u64,
    deadline: Instant,
) -> Position {
    try_fold(sidecar, file, position, budget, deadline).unwrap()
}
fn try_fold(
    sidecar: &mut Sidecar,
    file: &mut File,
    position: &Position,
    budget: u64,
    deadline: Instant,
) -> Result<Position> {
    sidecar.fold(
        file,
        position,
        budget,
        deadline,
        64,
        &mut |tx: &Transaction<'_>, line: &[u8], start: u64, end: u64| {
            tx.execute(
                "INSERT INTO lines VALUES (?1, ?2, ?3)",
                params![start as i64, end as i64, line.len() as i64],
            )
            .sql()?;
            Ok(())
        },
    )
}
/// Each folded line: its range and how many of its bytes the fold saw, up to
/// one more than a record may have.
fn lines(sidecar: &Sidecar) -> Vec<(i64, i64, i64)> {
    sidecar
        .connection()
        .prepare("SELECT start, end, min(seen, 65) FROM lines ORDER BY start")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}
fn count(sidecar: &Sidecar) -> i64 {
    sidecar
        .connection()
        .query_row("SELECT count(*) FROM lines", [], |row| row.get(0))
        .unwrap()
}

/// A fold its deadline stopped has not read what remains, however few
/// bytes it spans, so the position is behind until a fold reads it; a
/// remainder a fold did read without a newline is a record being written.
#[test]
fn only_a_fold_that_read_to_the_end_is_caught_up() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, b"a\nbb\n").unwrap();
    let mut sidecar = Sidecar::open(&path, ".test-v1", "test-v1", SCHEMA).unwrap();
    let stopped = fold_until(&mut sidecar, &path, Instant::now());
    assert_eq!(
        (stopped.indexed_to, stopped.scanned_to, count(&sidecar)),
        (0, 0, 0)
    );
    assert!(
        !stopped.caught_up(64),
        "two unread records are not a record being written"
    );
    let read = fold_all(&mut sidecar, &path);
    assert_eq!((read.indexed_to, count(&sidecar)), (5, 2));
    assert!(read.caught_up(0));
    append(&path, b"partial");
    assert!(!fold_until(&mut sidecar, &path, Instant::now()).caught_up(64));
    let partial = fold_all(&mut sidecar, &path);
    assert_eq!((partial.indexed_to, partial.scanned_to), (5, 12));
    assert!(partial.caught_up(64) && !partial.caught_up(0));
}

#[test]
fn folds_appends_reopens_and_rebuilds_a_replaced_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, b"a\nbb\npartial").unwrap();
    let mut sidecar = Sidecar::open(&path, ".test-v1", "test-v1", SCHEMA).unwrap();
    assert!(sidecar.temporary_reason().is_none());
    let first = fold_all(&mut sidecar, &path);
    assert_eq!((first.indexed_to, count(&sidecar)), (5, 2));
    assert!(!first.caught_up(0) && first.caught_up(64));
    append(&path, b"\n");
    assert_eq!(fold_all(&mut sidecar, &path).indexed_to, 13);
    assert_eq!(count(&sidecar), 3);
    drop(sidecar);
    let mut sidecar = Sidecar::open(&path, ".test-v1", "test-v1", SCHEMA).unwrap();
    let reopened = fold_all(&mut sidecar, &path);
    assert!(reopened.reopened);
    assert_eq!(
        (reopened.epoch.clone(), count(&sidecar)),
        (first.epoch.clone(), 3)
    );
    // A same-length rewrite changes the anchors.
    std::fs::write(&path, b"x\nyy\npartial\n").unwrap();
    let rebuilt = fold_all(&mut sidecar, &path);
    assert_ne!(rebuilt.epoch, first.epoch);
    assert_eq!(count(&sidecar), 3);
    // Another layout rebuilds rather than reading old rows.
    drop(sidecar);
    let mut sidecar = Sidecar::open(&path, ".test-v1", "test-v2", SCHEMA).unwrap();
    assert!(
        !sidecar
            .check(&mut File::open(&path).unwrap())
            .unwrap()
            .reopened
    );
    assert_eq!(count(&sidecar), 0);
    drop(sidecar);
    remove(&path, ".test-v1").unwrap();
    assert!(!sidecar_path(&path, ".test-v1").exists());
}

/// A store rewritten in place while a fold reads it, as a copy over it
/// does, is indexed again rather than left described by the rows of the
/// file it replaced: from byte 0 or after an indexed prefix, and whether
/// the new file is longer or shorter than what the fold read.
#[test]
fn a_store_rewritten_during_a_fold_is_indexed_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    for indexed in [&b""[..], b"a\n"] {
        for replacement in [&b"x\nyy\nzzz\nwwww\n"[..], b"x\n"] {
            remove(&path, ".test-v1").unwrap();
            std::fs::write(&path, indexed).unwrap();
            let mut sidecar = Sidecar::open(&path, ".test-v1", "test-v1", SCHEMA).unwrap();
            assert_eq!(
                fold_all(&mut sidecar, &path).indexed_to,
                indexed.len() as u64
            );
            std::fs::write(&path, [indexed, b"bb\ncc\n"].concat()).unwrap();
            let mut file = File::open(&path).unwrap();
            let position = sidecar.check(&mut file).unwrap();
            let mut rewritten = false;
            let after = sidecar
                .fold(
                    &mut file,
                    &position,
                    u64::MAX,
                    Instant::now() + std::time::Duration::from_secs(5),
                    64,
                    &mut |tx: &Transaction<'_>, _: &[u8], start: u64, end: u64| {
                        if !std::mem::replace(&mut rewritten, true) {
                            std::fs::write(&path, replacement).unwrap();
                        }
                        tx.execute(
                            "INSERT INTO lines VALUES (?1, ?2, 0)",
                            params![start as i64, end as i64],
                        )
                        .sql()?;
                        Ok(())
                    },
                )
                .unwrap();
            assert!(rewritten);
            // An index that holds nothing yet describes the new file too.
            assert_eq!(
                after.epoch == position.epoch,
                indexed.is_empty(),
                "{indexed:?} {replacement:?}"
            );
            assert_eq!((after.indexed_to, count(&sidecar)), (0, 0));
            let rebuilt = fold_all(&mut sidecar, &path);
            assert_eq!(rebuilt.indexed_to, replacement.len() as u64);
            assert_eq!(
                count(&sidecar) as usize,
                replacement.iter().filter(|byte| **byte == b'\n').count()
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn databases_are_private_and_a_read_only_directory_uses_a_temporary_one() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, b"a\n").unwrap();
    let sidecar = Sidecar::open(&path, ".test-v1", "test-v1", SCHEMA).unwrap();
    let mode = sidecar_path(&path, ".test-v1")
        .metadata()
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    drop(sidecar);
    remove(&path, ".test-v1").unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut sidecar = Sidecar::open(&path, ".test-v1", "test-v1", SCHEMA).unwrap();
    assert!(sidecar.temporary_reason().is_some());
    assert!(!sidecar_path(&path, ".test-v1").exists());
    assert_eq!(fold_all(&mut sidecar, &path).indexed_to, 2);
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    // A link at the database path is never followed.
    let target = root.path().join("elsewhere");
    std::fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, sidecar_path(&path, ".link-v1")).unwrap();
    let linked = Sidecar::open(&path, ".link-v1", "test-v1", SCHEMA).unwrap();
    assert!(linked.temporary_reason().is_some());
    assert_eq!(std::fs::read(&target).unwrap(), b"");
}

/// A line longer than any record hides only itself, at any place and across
/// any number of folds, whatever it holds.
#[test]
fn a_line_past_the_record_limit_hides_only_itself() {
    let long = "x".repeat(200);
    for budget in [1, 7, 64, 65, 150, u64::MAX] {
        for text in [
            format!("{long}\na\nbb\n"),
            format!("a\n{long}\nbb\n"),
            format!("a\nbb\n{long}\n"),
            format!("a\n{long}\n{long}\nbb\n"),
            format!("a\n{long}\nbb"),
            format!("a\nbb\n{long}"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("store.jsonl");
            std::fs::write(&path, &text).unwrap();
            let mut sidecar = open(&path);
            let position = fold_in_steps(&mut sidecar, &path, budget);
            // The bytes are what a scan of the whole file splits it into.
            let mut at = 0;
            let complete: Vec<_> = text
                .split_inclusive('\n')
                .filter(|line| line.ends_with('\n'))
                .map(|line| {
                    let start = at;
                    at += line.len() as i64;
                    (start, at, (line.len() as i64 - 1).min(65))
                })
                .collect();
            assert_eq!(lines(&sidecar), complete, "{budget} {text:?}");
            assert_eq!(position.indexed_to, at as u64);
            assert_eq!(position.scanned_to, text.len() as u64);
            assert!(position.caught_up(64), "{budget} {text:?}");
            assert_eq!(position.long_line, text.ends_with(&long));
            // Reopened, the anchors the folds committed still describe the file.
            drop(sidecar);
            let mut sidecar = open(&path);
            let reopened = fold_all(&mut sidecar, &path);
            assert!(reopened.reopened, "{budget} {text:?}");
            assert_eq!(reopened.epoch, position.epoch);
            // An unterminated long line is read again whole, and still passes.
            append(&path, b"\nccc\n");
            fold_in_steps(&mut sidecar, &path, budget);
            assert_eq!(
                lines(&sidecar).last().unwrap(),
                &(text.len() as i64 + 1, text.len() as i64 + 5, 3)
            );
        }
    }
}

/// A line too long to be a record that no newline ends yet is not indexed, so
/// the store can be replaced under it.
#[test]
fn a_store_replaced_during_a_long_line_is_read_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    for before in ["", "a\n"] {
        let long = format!("{before}{}", "x".repeat(300));
        for (after, folded) in [("b\n".repeat(20), 20), ("b\n".repeat(200), 200)] {
            std::fs::write(&path, &long).unwrap();
            let mut sidecar = open(&path);
            assert!(fold_all(&mut sidecar, &path).long_line);
            std::fs::write(&path, format!("{before}{after}")).unwrap();
            let read = fold_all(&mut sidecar, &path);
            assert!(!read.long_line);
            assert_eq!(read.indexed_to, read.file_end);
            assert_eq!(count(&sidecar) as usize, folded + before.len() / 2);
            drop(sidecar);
            remove(&path, ".test-v1").unwrap();
        }
    }
}

/// An index whose file is not one this version wrote, in any way, is deleted
/// and built again when it is opened.
#[test]
fn an_unusable_index_file_is_built_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, "a\n".repeat(20_000)).unwrap();
    let index = sidecar_path(&path, ".test-v1");
    let build = || {
        remove(&path, ".test-v1").unwrap();
        let mut sidecar = open(&path);
        fold_all(&mut sidecar, &path);
        sidecar
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
    };
    let sql = |sql: &str| {
        Connection::open(&index)
            .unwrap()
            .execute_batch(sql)
            .unwrap()
    };
    let damages: [(&str, &dyn Fn()); 6] = [
        ("garbage", &|| {
            std::fs::write(&index, vec![b'x'; 40_000]).unwrap()
        }),
        ("cut off", &|| {
            let file = File::options().write(true).open(&index).unwrap();
            file.set_len(index.metadata().unwrap().len() / 3).unwrap();
        }),
        ("another program's", &|| {
            std::fs::remove_file(&index).unwrap();
            sql("CREATE TABLE theirs(a); INSERT INTO theirs VALUES (1);");
        }),
        ("a table is gone", &|| sql("DROP TABLE lines")),
        ("a table is another", &|| {
            sql("DROP TABLE lines; CREATE TABLE lines(start INTEGER)");
        }),
        ("a log of another", &|| {
            std::fs::write(index.with_file_name("store.jsonl.test-v1-wal"), [1; 5000]).unwrap();
        }),
    ];
    for (name, damage) in damages {
        build();
        damage();
        let mut sidecar = open(&path);
        fold_all(&mut sidecar, &path);
        assert_eq!(count(&sidecar), 20_000, "{name}");
        assert!(sidecar.temporary_reason().is_none(), "{name}");
    }
}

/// Damage a query finds after the index was opened is repaired by the next
/// use, in the same process.
#[test]
fn an_index_damaged_under_an_open_backend_is_built_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, "a\n".repeat(200_000)).unwrap();
    let mut indexed = Indexed::new(&path, ".test-v1", "test-v1", SCHEMA);
    let fold = |indexed: &mut Indexed| {
        let (mut file, position) = indexed.open().unwrap().unwrap();
        fold_file(indexed.sidecar(), &mut file, &position, u64::MAX, far())
    };
    let first = fold(&mut indexed);
    let connection = indexed.connection().unwrap();
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA cache_size=1; PRAGMA shrink_memory")
        .unwrap();
    let index = sidecar_path(&path, ".test-v1");
    let length = index.metadata().unwrap().len();
    let mut file = File::options().write(true).open(&index).unwrap();
    file.seek(SeekFrom::Start(length / 8 / 4096 * 4096))
        .unwrap();
    file.write_all(&vec![0; (length / 4 * 3) as usize]).unwrap();
    drop(file);
    let before = suspected();
    let read = connection
        .query_row("SELECT sum(end) FROM lines", [], |row| row.get::<_, i64>(0))
        .sql();
    let crate::error::Error {
        message, reason, ..
    } = read.unwrap_err();
    assert_eq!(reason.code, crate::error::Code::IndexUnavailable);
    assert!(
        message.contains(".events-v1") && message.contains("deleted"),
        "{message}"
    );
    assert!(suspected() > before);
    let again = fold(&mut indexed);
    assert_ne!(again.epoch, first.epoch);
    assert_eq!(count(indexed.sidecar()), 200_000);
}

/// Rows that do not describe the store are found when one is read, and the
/// index is built again.
#[test]
fn a_row_that_is_not_a_line_of_the_store_builds_the_index_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, b"a\nbb\nccc\n").unwrap();
    let mut indexed = Indexed::new(&path, ".test-v1", "test-v1", SCHEMA);
    for (start, end) in [(0, 3), (1, 1), (5, 2), (-4, 2), (0, i64::MAX), (0, 9)] {
        let (mut file, position) = indexed.open().unwrap().unwrap();
        fold_file(indexed.sidecar(), &mut file, &position, u64::MAX, far());
        assert_eq!(count(indexed.sidecar()), 3);
        let parse = |line: &[u8]| (!line.contains(&b'\n')).then(|| line.to_vec());
        let connection = indexed.connection().unwrap();
        assert_eq!(record(connection, &mut file, 2, 5, parse).unwrap(), b"bb");
        let error = record(connection, &mut file, start, end, parse).unwrap_err();
        assert_eq!(error.status, 500);
        let (_, rebuilt) = indexed.open().unwrap().unwrap();
        assert_ne!(rebuilt.epoch, position.epoch, "{start} {end}");
        assert_eq!(rebuilt.indexed_to, 0);
    }
}

/// An edit that keeps the length and both ends of the store is known by its
/// times, also after a restart. An append is not an edit.
#[test]
fn a_store_edited_in_place_is_indexed_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    let text = "a\n".repeat(10_000);
    std::fs::write(&path, &text).unwrap();
    for reopen in [false, true] {
        let mut sidecar = open(&path);
        let first = fold_all(&mut sidecar, &path);
        append(&path, b"a\n");
        assert_eq!(fold_all(&mut sidecar, &path).epoch, first.epoch);
        if reopen {
            drop(sidecar);
            sidecar = open(&path);
            assert_eq!(fold_all(&mut sidecar, &path).epoch, first.epoch);
        }
        // The second edit puts the store's modification time back.
        let mut epoch = first.epoch;
        for put_back in [false, true] {
            let mut file = File::options().write(true).open(&path).unwrap();
            let modified = file.metadata().unwrap().modified().unwrap();
            file.seek(SeekFrom::Start(9_000)).unwrap();
            file.write_all(if put_back { b"yyyy" } else { b"xxxx" })
                .unwrap();
            if put_back {
                file.set_modified(modified).unwrap();
            }
            drop(file);
            if reopen {
                drop(sidecar);
                sidecar = open(&path);
            }
            let after = fold_all(&mut sidecar, &path);
            assert_ne!(after.epoch, epoch, "{reopen} {put_back}");
            assert_eq!(after.indexed_to, after.file_end);
            assert_eq!(fold_all(&mut sidecar, &path).epoch, after.epoch);
            epoch = after.epoch;
        }
        std::fs::write(&path, &text).unwrap();
        remove(&path, ".test-v1").unwrap();
    }
}

/// Evidence made read-only after it was indexed keeps its index: a copy of
/// it is read and extended in a private temporary folder.
#[cfg(unix)]
#[test]
fn a_read_only_folder_starts_from_the_index_it_has() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, b"a\nbb\n").unwrap();
    let mut sidecar = open(&path);
    let first = fold_all(&mut sidecar, &path);
    drop(sidecar);
    let index = sidecar_path(&path, ".test-v1");
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    append(&path, b"ccc\n");
    mode(&index, 0o400);
    mode(root.path(), 0o500);
    let mut indexed = Indexed::new(&path, ".test-v1", "test-v1", SCHEMA);
    let (mut file, position) = indexed.open().unwrap().unwrap();
    assert!(indexed.temporary_reason().is_some());
    assert_eq!(
        (position.epoch.as_str(), position.indexed_to),
        (first.epoch.as_str(), 5)
    );
    fold_file(indexed.sidecar(), &mut file, &position, u64::MAX, far());
    assert_eq!(count(indexed.sidecar()), 3);
    // A damaged index that cannot be deleted is built in the folder too.
    mode(root.path(), 0o700);
    mode(&index, 0o600);
    std::fs::write(&index, vec![b'x'; 9000]).unwrap();
    mode(root.path(), 0o500);
    let mut sidecar = open(&path);
    assert!(sidecar.temporary_reason().is_some());
    fold_all(&mut sidecar, &path);
    assert_eq!(count(&sidecar), 3);
    mode(root.path(), 0o700);
}

/// A disk that fills while an index grows leaves the store readable: the
/// index moves to a temporary folder with what it had, and to memory when
/// that fills too. What it had beside the store stays for a later backend.
#[test]
fn an_index_whose_disk_fills_is_kept_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, "a\n".repeat(1000)).unwrap();
    let mut indexed = Indexed::new(&path, ".test-v1", "test-v1", SCHEMA);
    let fold = |indexed: &mut Indexed| {
        again(|| {
            let (mut file, position) = indexed.open()?.unwrap();
            try_fold(indexed.sidecar(), &mut file, &position, u64::MAX, far())
        })
    };
    // SQLite then fails as it does on a full disk.
    let fill = |indexed: &Indexed| {
        let connection = indexed.connection().unwrap();
        connection
            .query_row("PRAGMA max_page_count=1", [], |_| Ok(()))
            .unwrap();
    };
    let first = fold(&mut indexed).unwrap();
    for (lines, place) in [(20_000, "a temporary folder"), (20_000, "memory")] {
        fill(&indexed);
        append(&path, "b\n".repeat(lines).as_bytes());
        let position = fold(&mut indexed).unwrap();
        assert_eq!(position.indexed_to, path.metadata().unwrap().len());
        assert_eq!(
            indexed.temporary_reason().unwrap(),
            format!(
                "The index cannot be written beside the evidence, so it is kept in {place} until the backend stops: the disk is full"
            )
        );
        if place != "memory" {
            assert_eq!(position.epoch, first.epoch);
        }
    }
    assert_eq!(count(indexed.sidecar()), 41_000);
    drop(indexed);
    let left = open(&path);
    assert!(left.reopened);
    assert_eq!(count(&left), 1000);
}

/// The time a caller gives is for reading the store. An open that waits, for
/// a lock here, does not use it up and leave nothing folded.
#[test]
fn a_slow_open_does_not_use_up_the_time_to_fold() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.jsonl");
    std::fs::write(&path, b"a\nbb\n").unwrap();
    drop(open(&path));
    let held = Connection::open(sidecar_path(&path, ".test-v1")).unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        held.execute_batch("ROLLBACK").unwrap();
    });
    let mut indexed = Indexed::new(&path, ".test-v1", "test-v1", SCHEMA);
    let (mut file, position, deadline) = indexed
        .open_by(Instant::now() + Duration::from_millis(100))
        .unwrap()
        .unwrap();
    assert!(deadline > Instant::now());
    fold_file(indexed.sidecar(), &mut file, &position, u64::MAX, deadline);
    assert_eq!(count(indexed.sidecar()), 2);
    release.join().unwrap();
}
