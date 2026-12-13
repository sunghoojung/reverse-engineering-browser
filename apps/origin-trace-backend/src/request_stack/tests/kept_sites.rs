//! Kept observation sites: dropped when the event store or the manifest is
//! replaced or rewritten, and a pending site waiting on the manifest lines its
//! lookups covered.
use super::*;
use crate::request_stack::observation_sites::{AFTER_MANIFEST_READ, FileMark, MARK_HEAD};

/// Review round 2, B: a store replaced under the same name (same session,
/// renderer and script IDs, other sources) drops every kept site before
/// any is used, so a page never presents the old function as resolved.
#[test]
fn a_replaced_store_drops_kept_sites_before_any_is_used() {
    let root = tempfile::tempdir().unwrap();
    let (store, artifacts) = (
        root.path().join("events.jsonl"),
        root.path().join("artifacts"),
    );
    let manifest = artifacts.join("manifest.jsonl");
    let version = |name: &str, script: u32| {
        format!("document.body.onclick = function {name}(event) {{ return {script}; }};\n")
    };
    let (a, b) = (version("handlerA", 7), version("renameBB", 7));
    let start = a.find("(event)").unwrap() as u32;
    assert_eq!(start, b.find("(event)").unwrap() as u32);
    let records = |source: &str| {
        vec![
            store_event(
                1,
                "network",
                "script_identity",
                &identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes()),
            ),
            listener_record(2, 7, start),
            listener_record(3, 7, start + 1),
        ]
    };
    write_store(&store, &records(&a));
    append(
        &manifest,
        &source_artifact(&artifacts, "360", "https://app.test/bundle0.js?v=1", &a),
    );
    let index = Mutex::new(RequestIndex::new(&store));
    caught_up(&index);
    let sites = std::sync::Mutex::new(ObservationSites::default());
    let read = |page: &mut Vec<Value>| {
        ObservationSites::annotate(&sites, &store, &artifacts, &index, page, true);
        page.iter()
            .map(|e| e["debugger_observation"]["site"]["resolution"].clone())
            .collect::<Vec<_>>()
    };
    let first = read(&mut vec![listener_record(2, 7, start)]);
    assert_eq!(
        (&first[0]["function_name"], &first[0]["artifact_id"]),
        (&json!("handlerA"), &json!("360"))
    );
    // Store B is written over the same file; its source lands as artifact 900.
    write_store(&store, &records(&b));
    append(
        &manifest,
        &source_artifact(&artifacts, "900", "https://app.test/bundle0.js?v=2", &b),
    );
    caught_up(&index);
    // A page whose only site is kept, then one with a kept and a new site.
    for mut page in [
        vec![listener_record(2, 7, start)],
        vec![
            listener_record(2, 7, start),
            listener_record(3, 7, start + 1),
        ],
    ] {
        let sites = read(&mut page);
        assert_eq!(sites[0]["function_name"], "renameBB", "{}", sites[0]);
        for site in sites {
            assert_eq!(
                (&site["artifact_id"], &site["url"]),
                (&json!("900"), &json!("https://app.test/bundle0.js?v=2")),
                "{site}"
            );
        }
    }
    let events = event_indexes(&store);
    let direct = observation_document(&store, &artifacts, &index, &events, Some(9), 42, 2).unwrap();
    assert_eq!(
        direct["observation"]["site"]["resolution"]["function_name"],
        "renameBB"
    );
}

/// One listener on script 7 and the source it names, as two stores whose
/// sources differ only in the function's name.
struct TwoStores {
    root: tempfile::TempDir,
    store: std::path::PathBuf,
    artifacts: std::path::PathBuf,
    a: String,
    b: String,
    start: u32,
}

impl TwoStores {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (store, artifacts) = (
            root.path().join("events.jsonl"),
            root.path().join("artifacts"),
        );
        let version = |name: &str| {
            format!("document.body.onclick = function {name}(event) {{ return 7; }};\n")
        };
        let (a, b) = (version("handlerA"), version("renameBB"));
        let start = a.find("(event)").unwrap() as u32;
        Self {
            root,
            store,
            artifacts,
            a,
            b,
            start,
        }
    }

    /// Twelve listeners of another script first, so the identity record
    /// lies past the first 4 KiB, then the listener and its identity.
    fn records(&self, source: &str) -> Vec<Value> {
        let mut records: Vec<Value> = (1..=12).map(|n| listener_record(n, 8, 0)).collect();
        records.push(listener_record(13, 7, self.start));
        records.push(store_event(
            14,
            "network",
            "script_identity",
            &identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes()),
        ));
        records
    }

    fn site(
        &self,
        sites: &std::sync::Mutex<ObservationSites>,
        index: &Mutex<RequestIndex>,
    ) -> Value {
        let mut page = vec![listener_record(13, 7, self.start)];
        ObservationSites::annotate(sites, &self.store, &self.artifacts, index, &mut page, true);
        page[0]["debugger_observation"]["site"]["resolution"].clone()
    }
}

fn named(site: &Value) -> (Value, Value, Value) {
    (
        site["function_name"].clone(),
        site["artifact_id"].clone(),
        site["url"].clone(),
    )
}

/// Review round 3, 1: a store rewritten in place with the same length,
/// inode and first 4 KiB, its identity record later in the file naming
/// other bytes, drops the kept site: the mark anchors the bytes before
/// the length last read as well as the first ones.
#[test]
fn a_store_rewritten_past_its_first_bytes_drops_kept_sites() {
    let two = TwoStores::new();
    write_store(&two.store, &two.records(&two.a));
    append(
        &two.artifacts.join("manifest.jsonl"),
        &source_artifact(
            &two.artifacts,
            "360",
            "https://app.test/bundle0.js?v=1",
            &two.a,
        ),
    );
    let index = Mutex::new(RequestIndex::new(&two.store));
    caught_up(&index);
    let sites = std::sync::Mutex::new(ObservationSites::default());
    assert_eq!(
        named(&two.site(&sites, &index)),
        (
            json!("handlerA"),
            json!("360"),
            json!("https://app.test/bundle0.js?v=1")
        )
    );
    let (before, after) = (
        std::fs::read(&two.store).unwrap(),
        two.records(&two.b)
            .iter()
            .map(|event| format!("{event}\n"))
            .collect::<String>(),
    );
    assert_eq!(before.len(), after.len());
    assert_eq!(before[..MARK_HEAD], after.as_bytes()[..MARK_HEAD]);
    let inode = std::fs::metadata(&two.store).map(|m| std::os::unix::fs::MetadataExt::ino(&m));
    std::fs::write(&two.store, &after).unwrap();
    assert_eq!(
        inode.unwrap(),
        std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&two.store).unwrap())
    );
    append(
        &two.artifacts.join("manifest.jsonl"),
        &source_artifact(
            &two.artifacts,
            "900",
            "https://app.test/bundle0.js?v=2",
            &two.b,
        ),
    );
    caught_up(&index);
    assert_eq!(
        named(&two.site(&sites, &index)),
        (
            json!("renameBB"),
            json!("900"),
            json!("https://app.test/bundle0.js?v=2")
        )
    );
}

/// Review round 3, 2: a settled site is a fact of the artifacts it was
/// read from too. An artifacts directory replaced by one that names the
/// same bytes under another ID and URL, or no longer holds them, drops
/// the kept site before it is used, and the manifest's tag changes even
/// when its length does not.
#[test]
fn a_replaced_manifest_drops_kept_sites_before_any_is_used() {
    let two = TwoStores::new();
    write_store(&two.store, &two.records(&two.a));
    let index = Mutex::new(RequestIndex::new(&two.store));
    caught_up(&index);
    let replace = |id: &str, url: &str, source: &str| {
        let old = two.root.path().join("artifacts.old");
        let _ = std::fs::remove_dir_all(&old);
        if two.artifacts.exists() {
            std::fs::rename(&two.artifacts, &old).unwrap();
        }
        let line = source_artifact(&two.artifacts, id, url, source);
        append(&two.artifacts.join("manifest.jsonl"), &line);
    };
    let first = || replace("360", "https://app.test/bundle0.js?v=1", &two.a);
    // Same bytes, another artifact ID and URL of the same lengths.
    first();
    let sites = std::sync::Mutex::new(ObservationSites::default());
    assert_eq!(named(&two.site(&sites, &index)).1, json!("360"));
    let tag = manifest_tag(&two.artifacts);
    replace("900", "https://app.test/bundle0.js?v=2", &two.a);
    assert_ne!(manifest_tag(&two.artifacts), tag);
    assert_eq!(
        named(&two.site(&sites, &index)),
        (
            json!("handlerA"),
            json!("900"),
            json!("https://app.test/bundle0.js?v=2")
        )
    );
    // The same bytes no longer retained: another script's source only.
    first();
    let sites = std::sync::Mutex::new(ObservationSites::default());
    assert_eq!(named(&two.site(&sites, &index)).1, json!("360"));
    replace("900", "https://app.test/bundle0.js?v=2", &two.b);
    assert_eq!(
        two.site(&sites, &index),
        json!({"status": "unresolved", "reason": "source_artifact_missing"})
    );
}

/// Review round 3, 4: when another read applied fewer manifest lines than
/// this one parsed, the pending outcome waits on the lines its lookups
/// covered, so the next read parses the rest and finds the source.
#[test]
fn a_pending_site_waits_on_the_manifest_lines_its_lookups_covered() {
    let two = TwoStores::new();
    write_store(&two.store, &two.records(&two.a));
    let manifest = two.artifacts.join("manifest.jsonl");
    append(
        &manifest,
        &source_artifact(
            &two.artifacts,
            "500",
            "https://cdn.test/other.js",
            "// other\n",
        ),
    );
    let index = std::sync::Arc::new(Mutex::new(RequestIndex::new(&two.store)));
    caught_up(&index);
    let sites = std::sync::Arc::new(std::sync::Mutex::new(ObservationSites::default()));
    let missing = json!({"status": "unresolved", "reason": "source_artifact_missing"});
    assert_eq!(two.site(&sites, &index), missing);
    let parsed = std::fs::metadata(&manifest).unwrap().len();
    append(
        &manifest,
        &source_artifact(
            &two.artifacts,
            "501",
            "https://cdn.test/late.js",
            "// late\n",
        ),
    );
    let shorter = std::fs::metadata(&manifest).unwrap().len();
    append(
        &manifest,
        &source_artifact(&two.artifacts, "601", "https://app.test/app.js", &two.a),
    );
    // A second read that parsed only the next line applies it first.
    let (other, root) = (sites.clone(), two.artifacts.clone());
    AFTER_MANIFEST_READ.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            let (mut records, _) = evidence::manifest_from(&root, parsed).unwrap();
            records.truncate(1);
            let mark = FileMark::read(&root.join("manifest.jsonl"), None)
                .unwrap()
                .0;
            let mut other = other.lock().unwrap();
            assert_eq!(
                other.manifest.take(parsed, records, shorter, mark).unwrap(),
                shorter
            );
        }));
    });
    assert_eq!(two.site(&sites, &index), missing);
    assert!(AFTER_MANIFEST_READ.with(|hook| hook.borrow().is_none()));
    let site = two.site(&sites, &index);
    assert_eq!(
        named(&site),
        (
            json!("handlerA"),
            json!("601"),
            json!("https://app.test/app.js")
        ),
        "{site}"
    );
}

/// Review round 3, 6: a store another read finds replaced while this one
/// reads fails this read's sites as `site_read_failed`, none published.
/// A store another read finds only grown costs nothing.
#[test]
fn a_store_replaced_mid_read_fails_its_sites_and_one_grown_does_not() {
    for replaced in [true, false] {
        let two = TwoStores::new();
        write_store(&two.store, &two.records(&two.a));
        append(
            &two.artifacts.join("manifest.jsonl"),
            &source_artifact(
                &two.artifacts,
                "360",
                "https://app.test/bundle0.js?v=1",
                &two.a,
            ),
        );
        let index = std::sync::Arc::new(Mutex::new(RequestIndex::new(&two.store)));
        caught_up(&index);
        let sites = std::sync::Arc::new(std::sync::Mutex::new(ObservationSites::default()));
        let (other, other_index) = (sites.clone(), index.clone());
        let (store, artifacts, b_records) = (
            two.store.clone(),
            two.artifacts.clone(),
            two.records(&two.b),
        );
        AFTER_MANIFEST_READ.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                if replaced {
                    let next = store.with_extension("next");
                    write_store(&next, &b_records);
                    std::fs::rename(&next, &store).unwrap();
                } else {
                    append(&store, &format!("{}\n", listener_record(15, 8, 0)));
                }
                let mut page = vec![listener_record(15, 8, 0)];
                ObservationSites::annotate(
                    &other,
                    &store,
                    &artifacts,
                    &other_index,
                    &mut page,
                    true,
                );
            }));
        });
        let site = two.site(&sites, &index);
        if replaced {
            assert_eq!(
                site,
                json!({"status": "deferred", "reason": "site_read_failed"}),
                "{site}"
            );
            // Only the other read's site, from the new store, is kept.
            let kept = &sites.lock().unwrap().kept;
            assert!(
                kept.values()
                    .all(|kept| kept.site["resolution"]["function_name"].is_null())
            );
        } else {
            assert_eq!(named(&site).0, json!("handlerA"), "{site}");
        }
    }
}
