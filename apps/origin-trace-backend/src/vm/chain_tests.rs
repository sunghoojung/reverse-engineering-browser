//! Tests for publishing the analysis document chain: failed writes,
//! unremovable dependants and concurrent writers.
use super::publish::CHAIN;
use super::*;

fn inputs(root: &Path, events: &[&str]) -> std::path::PathBuf {
    std::fs::write(root.join("manifest.jsonl"), "").unwrap();
    let store = root.join("events.jsonl");
    std::fs::write(&store, events.concat()).unwrap();
    store
}
fn read(root: &Path, index: usize) -> Option<Value> {
    durable::read_private(&root.join(CHAIN[index]), 1 << 26)
        .unwrap()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
}
/// Every present dependant names the present document it was derived from.
fn linked(root: &Path) -> [bool; 3] {
    let [analysis, workspace, links] = [0, 1, 2].map(|index| read(root, index));
    if let Some(workspace) = &workspace {
        assert_eq!(
            workspace["analysis_digest"],
            analysis.as_ref().unwrap()["document_digest"]
        );
    }
    if let Some(links) = &links {
        assert_eq!(
            links["workspace_document_digest"],
            workspace.as_ref().unwrap()["document_digest"]
        );
    }
    [analysis.is_some(), workspace.is_some(), links.is_some()]
}
#[test]
fn failed_chain_write_never_leaves_a_document_naming_a_replaced_source() {
    for (failing, failing_name) in CHAIN.iter().enumerate() {
        let root = tempfile::tempdir().unwrap();
        let store = inputs(root.path(), &[]);
        let first = store_documents(root.path(), &store).unwrap();
        assert_eq!(linked(root.path()), [true; 3]);
        inputs(root.path(), &["{\"x\":1}\n"]);
        let mut next = build_documents(
            &mut Kept::default(),
            root.path(),
            &store,
            &Progress::default(),
        )
        .unwrap();
        assert_ne!(next.analysis.digest(), first.analysis.digest());
        let result = publish(root.path(), &mut next, &mut |path, source| {
            if path.ends_with(failing_name) {
                Err(crate::error::Error::new(500, "Synthetic write failure"))
            } else {
                durable::write_private_from(path, source)
            }
        });
        assert_eq!(result.is_err(), failing == 0);
        let present = linked(root.path());
        assert_eq!(present, [true, failing > 1, false], "{failing}");
        let analysis = read(root.path(), 0).unwrap();
        assert_eq!(
            analysis["document_digest"],
            if failing == 0 { &first } else { &next }.analysis.digest()
        );
        // A failed analysis write fails the whole call instead.
        assert_eq!(next.opcode_workspace.is_ok(), failing != 1);
        assert_eq!(next.host_links.is_ok(), failing == 0);
    }
}
#[cfg(target_os = "macos")]
#[test]
fn an_unremovable_dependant_keeps_the_previous_chain() {
    use std::os::unix::ffi::OsStrExt;
    for stuck in [1, 2] {
        let root = tempfile::tempdir().unwrap();
        let store = inputs(root.path(), &[]);
        let first = store_documents(root.path(), &store).unwrap();
        let path = root.path().join(CHAIN[stuck]);
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(
            unsafe { libc::chflags(path.as_ptr(), libc::UF_IMMUTABLE as _) },
            0
        );
        inputs(root.path(), &["{\"x\":1}\n"]);
        let next = store_documents(root.path(), &store);
        assert_eq!(unsafe { libc::chflags(path.as_ptr(), 0) }, 0);
        let next = next.unwrap();
        assert_eq!(linked(root.path()), [true, true, stuck == 2], "{stuck}");
        assert_eq!(
            read(root.path(), 0).unwrap()["document_digest"],
            first.analysis.digest()
        );
        assert_ne!(next.analysis.digest(), first.analysis.digest());
        assert_eq!(next.opcode_workspace.is_ok(), stuck == 2);
        assert!(next.host_links.is_err());
    }
}
#[test]
fn chain_publication_waits_for_another_writer() {
    let root = tempfile::tempdir().unwrap();
    let store = inputs(root.path(), &[]);
    let held = crate::workspace_lease::Lease::acquire(&root.path().join(CHAIN[0])).unwrap();
    let path = root.path().to_owned();
    let writer = std::thread::spawn(move || store_documents(&path, &store).map(|_| ()));
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!writer.is_finished());
    assert_eq!(linked(root.path()), [false; 3]);
    drop(held);
    writer.join().unwrap().unwrap();
    assert_eq!(linked(root.path()), [true; 3]);
}
