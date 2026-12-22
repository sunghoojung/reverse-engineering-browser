//! The manifest and blobs read back: what a store that lost, changed or
//! corrupted something reads as, and that a read cut short carries on.
use super::*;
use std::time::Duration;

fn sha(content: &[u8]) -> String {
    hex::encode(Sha256::digest(content))
}

fn line(id: u64, content: &[u8]) -> String {
    let digest = sha(content);
    format!(
        "{{\"protocol_version\":1,\"artifact_id\":\"{id}\",\"session_id\":\"1\",\"navigation_id\":\"0\",\"frame_id\":\"0\",\"parent_artifact_id\":\"0\",\"creator_event_id\":\"0\",\"kind\":\"javascript\",\"url\":\"https://page.invalid/a.js\",\"mime_type\":\"text/javascript\",\"byte_size\":{},\"sha256\":\"{digest}\",\"sensitive\":false,\"content_path\":\"blobs/{digest}.bin\"}}\n",
        content.len()
    )
}

/// A store folder with one blob and one manifest line per content. Every
/// content is unique to its test (the proof cache is shared by sha).
fn store_of(contents: &[&[u8]]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join("blobs")).unwrap();
    let mut manifest = String::new();
    for (index, content) in contents.iter().enumerate() {
        std::fs::write(
            directory
                .path()
                .join("blobs")
                .join(format!("{}.bin", sha(content))),
            content,
        )
        .unwrap();
        manifest.push_str(&line(index as u64 + 1, content));
    }
    std::fs::write(directory.path().join(MANIFEST_FILE), manifest).unwrap();
    directory
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn blob(directory: &tempfile::TempDir, content: &[u8]) -> PathBuf {
    directory
        .path()
        .join("blobs")
        .join(format!("{}.bin", sha(content)))
}

#[test]
fn an_intact_store_is_not_called_checked_until_its_blobs_are_read_back() {
    let directory = store_of(&[b"intact one", b"intact two"]);
    let store = read(directory.path(), false, soon());
    assert_eq!(store.scan.entries, 2);
    assert!(store.scan.done);
    assert_eq!((store.scan.missing, store.scan.changed), (0, 0));
    assert_eq!(store.contents(), Contents::NotChecked);
    assert_eq!(store.qualifier(), Some(QUALIFIER));
    // Asked to, every blob is read and hashed.
    let store = read(directory.path(), true, soon());
    assert_eq!(store.contents(), Contents::Checked);
    assert_eq!(store.qualifier(), None);
    // And a later answer that did not ask still says so, while the files are
    // the ones that were read.
    let store = read(directory.path(), false, soon());
    assert_eq!(store.contents(), Contents::Checked);
}

#[test]
fn a_file_changed_after_it_was_proven_is_not_called_checked_again() {
    let directory = store_of(&[b"proven then changed"]);
    assert_eq!(
        read(directory.path(), true, soon()).contents(),
        Contents::Checked
    );
    // Same size, other bytes. The modification time and inode may not move
    // on a fast clock, so the size alone is not what the proof rests on: the
    // deep read hashes it again when asked.
    let path = blob(&directory, b"proven then changed");
    std::fs::write(&path, b"PROVEN THEN CHANGED").unwrap();
    let verified = read(directory.path(), true, soon());
    assert_eq!(verified.contents(), Contents::Mismatch(1));
    assert_eq!(verified.deep.unwrap().mismatched, 1);
}

#[test]
fn a_blob_that_is_missing_or_not_the_size_the_entry_names_is_counted() {
    let directory = store_of(&[b"gone", b"shortened", b"linked", b"fine"]);
    std::fs::remove_file(blob(&directory, b"gone")).unwrap();
    std::fs::write(blob(&directory, b"shortened"), b"short").unwrap();
    // A link is not the file the receiver stored.
    let elsewhere = directory.path().join("elsewhere");
    std::fs::write(&elsewhere, b"linked").unwrap();
    std::fs::remove_file(blob(&directory, b"linked")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, blob(&directory, b"linked")).unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!(store.scan.entries, 4);
    assert_eq!((store.scan.missing, store.scan.changed), (1, 2));
    assert!(store.scan.first.as_deref().unwrap().contains("missing"));
    assert_eq!(store.contents(), Contents::NotChecked);
}

#[test]
fn a_blob_with_the_right_size_and_other_bytes_is_found_only_by_reading_it() {
    let directory = store_of(&[b"flipped bits here"]);
    std::fs::write(blob(&directory, b"flipped bits here"), b"flipped bits HERE").unwrap();
    let cheap = read(directory.path(), false, soon());
    assert_eq!((cheap.scan.missing, cheap.scan.changed), (0, 0));
    assert_eq!(cheap.contents(), Contents::NotChecked);
    let deep = read(directory.path(), true, soon());
    assert_eq!(deep.contents(), Contents::Mismatch(1));
}

/// One such line makes every read of an artifact by its id fail, so what the
/// check calls a record is what those reads take for one.
#[test]
fn a_line_the_reads_of_an_artifact_refuse_is_damage_and_so_is_an_id_listed_twice() {
    let directory = store_of(&[b"refused one", b"refused two", b"refused three"]);
    let path = directory.path().join(MANIFEST_FILE);
    let manifest = std::fs::read_to_string(&path).unwrap();
    // As long as it was, and of a version nobody wrote.
    let of_the_future = manifest.replacen("\"protocol_version\":1", "\"protocol_version\":9", 2);
    let of_the_future =
        of_the_future.replacen("\"protocol_version\":9", "\"protocol_version\":1", 1);
    std::fs::write(&path, &of_the_future).unwrap();
    let scan = read(directory.path(), true, soon()).scan;
    assert_eq!((scan.entries, scan.damaged, scan.repeated), (2, 1, 0));
    let damage = scan.first_damage.unwrap();
    assert!(damage.starts_with("line 2: "), "{damage}");
    std::fs::write(&path, format!("{manifest}{}", line(2, b"refused two"))).unwrap();
    let scan = read(directory.path(), false, soon()).scan;
    assert_eq!((scan.entries, scan.damaged, scan.repeated), (4, 0, 1));
    let damage = scan.first_damage.unwrap();
    assert_eq!(damage, "artifact 2 is listed more than once");
}

#[test]
fn lines_that_do_not_read_are_damage_and_a_torn_last_line_is_too() {
    let directory = store_of(&[b"damage one"]);
    let manifest = directory.path().join(MANIFEST_FILE);
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str("not json\n");
    // A digest that is not a SHA-256, and a path that leaves the blob folder.
    text.push_str("{\"artifact_id\":\"9\",\"byte_size\":1,\"sha256\":\"zz\",\"content_path\":\"blobs/zz.bin\"}\n");
    text.push_str(&format!(
        "{{\"artifact_id\":\"9\",\"byte_size\":1,\"sha256\":\"{}\",\"content_path\":\"../manifest.jsonl\"}}\n",
        "a".repeat(64)
    ));
    std::fs::write(&manifest, &text).unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!((store.scan.entries, store.scan.damaged), (1, 3));
    assert!(!store.scan.torn);
    text.push_str("{\"artifact_id\":\"10\",\"byt");
    std::fs::write(&manifest, &text).unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!((store.scan.entries, store.scan.damaged()), (1, 4));
    assert!(store.scan.torn && store.scan.done);
}

#[test]
fn a_line_longer_than_any_record_is_skipped_and_the_next_one_still_reads() {
    let directory = store_of(&[b"after the long line"]);
    let manifest = directory.path().join(MANIFEST_FILE);
    let good = std::fs::read(&manifest).unwrap();
    let mut text = vec![b'x'; LINE_BYTES + 4096];
    text.push(b'\n');
    text.extend_from_slice(&good);
    std::fs::write(&manifest, text).unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!((store.scan.entries, store.scan.damaged), (1, 1));
}

#[test]
fn a_manifest_that_is_absent_holds_nothing_and_a_link_is_not_followed() {
    let directory = tempfile::tempdir().unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!(store.manifest, Manifest::Absent);
    assert_eq!(store.contents(), Contents::Nothing);
    assert_eq!(store.qualifier(), None);
    let target = directory.path().join("elsewhere");
    std::fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, directory.path().join(MANIFEST_FILE)).unwrap();
    assert!(matches!(
        read(directory.path(), false, soon()).manifest,
        Manifest::Unreadable(_)
    ));
}

#[test]
fn a_read_that_runs_out_of_time_says_so_and_carries_on_where_it_stopped() {
    let contents: Vec<Vec<u8>> = (0..300)
        .map(|index| format!("resumable blob number {index}").into_bytes())
        .collect();
    let refs: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let directory = store_of(&refs);
    // A deadline that has passed stops it at its first look at the clock.
    let first = read(directory.path(), false, Instant::now());
    assert!(!first.scan.done, "{first:?}");
    assert!(first.scan.entries > 0 && first.scan.entries < 300);
    let second = read(directory.path(), false, soon());
    assert!(second.scan.done);
    // Nothing is counted twice across the two reads.
    assert_eq!(second.scan.entries, 300);
    let manifest = std::fs::metadata(directory.path().join(MANIFEST_FILE)).unwrap();
    assert_eq!(second.scan.offset(), manifest.len());
}

#[test]
fn a_deep_read_that_runs_out_of_time_reports_how_far_it_got() {
    let contents: Vec<Vec<u8>> = (0..300)
        .map(|index| format!("deep resumable blob {index}").into_bytes())
        .collect();
    let refs: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let directory = store_of(&refs);
    let partial = read(directory.path(), true, Instant::now());
    match partial.contents() {
        Contents::Checking { checked, of } => assert!(checked < of, "{checked} of {of}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(partial.qualifier(), Some(QUALIFIER));
    let finished = read(directory.path(), true, soon());
    assert_eq!(finished.contents(), Contents::Checked);
    assert_eq!(finished.deep.unwrap().entries, 300);
}

#[test]
fn entries_appended_after_a_read_are_read_from_where_it_ended() {
    let directory = store_of(&[b"appended first"]);
    assert_eq!(read(directory.path(), false, soon()).scan.entries, 1);
    let later = b"appended later";
    std::fs::write(blob(&directory, later), later).unwrap();
    let manifest = directory.path().join(MANIFEST_FILE);
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str(&line(2, later));
    std::fs::write(&manifest, text).unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!((store.scan.entries, store.scan.done), (2, true));
}

#[test]
fn the_ids_of_the_entries_are_kept_in_manifest_order_and_an_id_that_is_no_number_is_damage() {
    let directory = store_of(&[b"id one", b"id two", b"id three"]);
    let store = read(directory.path(), false, soon());
    assert_eq!(store.scan.ids.as_slice(), [1, 2, 3]);
    assert_eq!(store.scan.ids.as_slice().len() as u64, store.scan.entries);
    // A deep read lists none: the cheap read of the same manifest has them.
    let deep = read(directory.path(), true, soon()).deep.unwrap();
    assert!(deep.ids.as_slice().is_empty());
    let manifest = directory.path().join(MANIFEST_FILE);
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    for id in ["artifact-4", "0", "-1", ""] {
        text.push_str(&line(9, b"id one").replace(
            "\"artifact_id\":\"9\"",
            &format!("\"artifact_id\":\"{id}\""),
        ));
    }
    std::fs::write(&manifest, text).unwrap();
    let store = read(directory.path(), false, soon());
    assert_eq!((store.scan.entries, store.scan.damaged), (3, 4));
    assert_eq!(store.scan.ids.as_slice(), [1, 2, 3]);
}

#[test]
fn a_blob_that_looks_right_and_cannot_be_read_is_not_counted_as_missing_or_changed() {
    use std::os::unix::fs::PermissionsExt;
    // Root reads whatever the mode says.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let directory = store_of(&[b"readable blob", b"unreadable blob"]);
    let path = blob(&directory, b"unreadable blob");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let cheap = read(directory.path(), false, soon());
    assert_eq!((cheap.scan.missing, cheap.scan.changed), (0, 0));
    let deep = read(directory.path(), true, soon());
    let found = deep.deep.as_ref().unwrap();
    // The deep read could not read it: it is not proven, and not Checked.
    assert_eq!((found.changed, found.mismatched, found.proven), (1, 0, 1));
    assert_ne!(deep.contents(), Contents::Checked);
    assert!(
        found
            .first
            .as_deref()
            .unwrap()
            .contains("cannot be read back")
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// The remembered read of `directory`'s manifest, for a test to age.
fn remembered(directory: &tempfile::TempDir, change: impl FnOnce(&mut Remembered)) {
    let mut all = locked(&REMEMBERED_PASSES);
    let path = directory.path().join(MANIFEST_FILE);
    change(all.iter_mut().find(|known| known.path == path).unwrap());
}

#[test]
fn a_finished_read_is_kept_until_the_store_changes_and_made_again_only_after_a_while() {
    // More lines than the clock is looked at for, so a read can stop short.
    let contents: Vec<Vec<u8>> = (0..300)
        .map(|index| format!("kept blob number {index}").into_bytes())
        .collect();
    let refs: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let directory = store_of(&refs);
    let first = read(directory.path(), false, soon());
    assert!(first.scan.done && first.scan.entries == 300);
    // A blob changed in place leaves the manifest and the blobs folder as they
    // were, and a finished read is not made again for every answer.
    std::fs::write(blob(&directory, &contents[299]), b"short").unwrap();
    let again = read(directory.path(), false, soon());
    assert_eq!((again.scan.changed, again.scan.entries), (0, 300));
    // It is made again once it is older than RECHECK, and the older answer
    // stays until the new read has finished.
    remembered(&directory, |known| {
        known.scan_done_at = Some(Instant::now() - RECHECK - Duration::from_secs(1));
    });
    let held = read(directory.path(), false, Instant::now());
    assert_eq!((held.scan.changed, held.scan.done), (0, true));
    let rechecked = read(directory.path(), false, soon());
    assert_eq!((rechecked.scan.changed, rechecked.scan.done), (1, true));
    // And that finish is the new read's own time: not stale at once.
    let next = read(directory.path(), false, Instant::now());
    assert_eq!((next.scan.changed, next.scan.done), (1, true));
    // A blob removed changes the blobs folder, so it is seen at once.
    std::thread::sleep(Duration::from_millis(30));
    std::fs::remove_file(blob(&directory, &contents[10])).unwrap();
    let removed = read(directory.path(), false, soon());
    assert_eq!((removed.scan.missing, removed.scan.changed), (1, 1));
    // The manifest growing starts a new read of it.
    std::thread::sleep(Duration::from_millis(30));
    let manifest = directory.path().join(MANIFEST_FILE);
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str(&line(301, b"one more blob"));
    std::fs::write(&manifest, text).unwrap();
    assert_eq!(read(directory.path(), false, soon()).scan.entries, 301);
}

#[test]
fn a_read_that_is_not_finished_carries_on_however_long_ago_it_was_made() {
    let contents: Vec<Vec<u8>> = (0..300)
        .map(|index| format!("slow poller blob number {index}").into_bytes())
        .collect();
    let refs: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let directory = store_of(&refs);
    let first = read(directory.path(), false, Instant::now());
    assert!(!first.scan.done && first.scan.entries > 0);
    // The poller comes back much later than the old thirty seconds.
    remembered(&directory, |known| {
        known.scan_done_at = None;
        known.deep_done_at = None;
    });
    let second = read(directory.path(), false, Instant::now());
    assert!(
        second.scan.entries > first.scan.entries,
        "{first:?} {second:?}"
    );
    let last = read(directory.path(), false, soon());
    assert!(last.scan.done && last.scan.entries == 300);
}
