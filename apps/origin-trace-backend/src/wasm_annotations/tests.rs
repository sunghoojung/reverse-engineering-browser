//! Tests of the annotation store: one entry per write, many writers, the
//! closed file, its bounds, and the move of names saved by older versions.
use super::*;
use crate::{
    wasm_names::{self, Status},
    workspace::{self, Kind},
};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(super) const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

pub(super) struct Fixture {
    pub(super) root: tempfile::TempDir,
    pub(super) analyst: Arc<workspace::Store>,
    pub(super) store: Store,
}
pub(super) fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let analyst = Arc::new(workspace::Store::new(
        root.path().join("analyst.json"),
        Kind::Analyst,
    ));
    let store = Store::new(analyst.clone());
    Fixture {
        root,
        analyst,
        store,
    }
}
impl Fixture {
    pub(super) fn file(&self, sha: &str) -> std::path::PathBuf {
        self.root
            .path()
            .join(format!("analyst.json{FOLDER_SUFFIX}/{sha}.json"))
    }
    pub(super) fn save_library(&self, wasm: Value, other: &str) {
        let generation = self.analyst.load().unwrap()["generation"].clone();
        let document = json!({"document_kind": wasm_names::KIND, "contract_version": 2,
            "scope": "local-analyst-library", "requests": [], "artifacts": [], "vm_programs": [],
            "wasm_modules": wasm});
        self.analyst
            .replace(&json!({"action": "replace_local_analyst_workspace",
                "expected_generation": generation,
                "folders": [{"id": 1, "name": "Analyst Workspace", "parent_id": null}],
                "files": [
                    {"id": 1, "folder_id": 1, "name": wasm_names::FILE_NAME, "kind": "scratchpad",
                        "language": "json", "content": document.to_string()},
                    {"id": 2, "folder_id": 1, "name": "notes.md", "kind": "scratchpad",
                        "language": "markdown", "content": other}]}))
            .unwrap();
    }
    pub(super) fn document(&self) -> Value {
        let library = self.analyst.load().unwrap();
        let file = library["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["name"] == wasm_names::FILE_NAME)
            .unwrap()
            .clone();
        serde_json::from_str(file["content"].as_str().unwrap()).unwrap()
    }
    pub(super) fn set(&self, entries: Value) -> crate::error::Result<Value> {
        action(
            &self.store,
            self.root.path(),
            &json!({"action": "set_wasm_annotations", "sha256": SHA, "entries": entries}),
            &AtomicBool::new(false),
            None,
        )
    }
    pub(super) fn name(
        &self,
        function: u32,
        name: &str,
        expected: Value,
    ) -> crate::error::Result<Value> {
        set_function_name(
            &self.store,
            &json!({"action": "set_wasm_function_name", "sha256": SHA, "function": function,
                "name": name, "expected_name": expected}),
        )
    }
}

#[test]
fn one_write_changes_one_entry_and_conflicts_only_there() {
    let f = fixture();
    let saved = f.name(3, "  encode_payload ", Value::Null).unwrap();
    assert_eq!(saved["schema"], "wasm-function-name-result-v2");
    assert_eq!(saved["name"], "encode_payload");
    assert_eq!(saved["revision"], 1);
    // A write that read nothing about function 3 is not stale because of it.
    assert_eq!(f.name(4, "decode", Value::Null).unwrap()["revision"], 2);
    let stale = f.name(3, "other", Value::Null).unwrap_err();
    assert_eq!(stale.status, 409);
    assert!(stale.message.contains("encode_payload"));
    let answer = f
        .set(json!([
            {"function": 3, "name": "other", "expected_name": null,
                "comment": "  first line\r\nsecond ", "expected_comment": null},
            {"function": 3, "offset": 77, "comment": "reads the opcode"},
            {"function": 4, "name": "decode"}]))
        .unwrap();
    assert_eq!(
        [&answer["saved"], &answer["unchanged"], &answer["conflicts"]],
        [2, 1, 1]
    );
    assert_eq!(
        answer["not_saved"],
        json!([{"function": 3, "field": "name", "status": "conflict",
            "analyst_name": "encode_payload"}])
    );
    let names = f.store.names();
    let entry = &names.module(SHA).unwrap().functions[&3];
    assert_eq!(entry.name.as_deref(), Some("encode_payload"));
    assert_eq!(entry.comment.as_deref(), Some("first line\nsecond"));
    assert_eq!(entry.instructions[&77], "reads the opcode");
    // Clearing every part of an entry removes it; nothing else moves.
    f.set(json!([{"function": 3, "name": "", "comment": ""},
        {"function": 3, "offset": 77, "comment": ""}]))
        .unwrap();
    let names = f.store.names();
    let left: Vec<_> = names.module(SHA).unwrap().functions.keys().collect();
    assert_eq!(left, [&4]);
    assert_eq!(
        f.name(4, "decode", json!("decode")).unwrap()["changed"],
        false
    );
}

#[test]
fn a_malformed_request_saves_none_of_its_entries() {
    let f = fixture();
    for bad in [
        json!([]),
        json!([{"function": 1}]),
        json!([{"function": 1, "name": "ok"}, {"function": 1, "name": "again"}]),
        json!([{"function": 1, "name": "ok"}, {"function": 2, "offset": 4, "name": "x"}]),
        json!([{"function": 1, "name": "ok"}, {"function": 2, "name": "a\u{202e}b"}]),
        json!([{"function": 1, "name": "ok"}, {"function": 2, "comment": "a\u{0000}"}]),
        json!([{"function": 1, "name": "ok"}, {"function": 2, "expected_name": "x", "comment": "c"}]),
        json!([{"function": 1, "name": "ok"}, {"function": 4294967296u64, "name": "x"}]),
        json!([{"function": 1, "name": "ok", "note": 1}]),
        json!([{"function": 1, "comment": "Bearer 0123456789abcdef0123456789"}]),
        Value::Array(vec![json!({"function": 1, "name": "x"}); MAX_ENTRIES + 1]),
    ] {
        assert_eq!(f.set(bad.clone()).unwrap_err().status, 400, "{bad}");
    }
    assert!(!f.file(SHA).exists());
}

/// Each writer reads back its own and the others' names at the end; the file
/// is replaced fewer times than it is written, and never loses an entry.
#[test]
fn concurrent_writers_lose_nothing_across_stores() {
    let f = fixture();
    // Two stores over one library stand for two backend processes: they share
    // only the files and the lease.
    let second = Store::new(f.analyst.clone());
    std::thread::scope(|scope| {
        for writer in 0..8u32 {
            let store = if writer % 2 == 0 { &f.store } else { &second };
            scope.spawn(move || {
                for step in 0..20u32 {
                    let function = writer * 100 + step;
                    let edit = Edit {
                        function,
                        offset: None,
                        field: Field::Name,
                        text: format!("w{writer}_{step}"),
                        expected: Some(String::new()),
                        origin: Default::default(),
                    };
                    let applied = store.apply(SHA, vec![edit]).unwrap();
                    assert!(matches!(applied.outcomes[0], Outcome::Saved { .. }));
                }
            });
        }
    });
    for store in [&f.store, &second, &Store::new(f.analyst.clone())] {
        let names = store.names();
        assert_eq!(names.module(SHA).unwrap().functions.len(), 160);
        assert_eq!(names.function(SHA, 719), Some("w7_19"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: std::path::PathBuf| {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode(f.file(SHA)), 0o600);
        assert_eq!(mode(f.file(SHA).parent().unwrap().into()), 0o700);
    }
}

#[test]
fn names_are_the_same_value_until_a_file_changes() {
    let f = fixture();
    f.name(1, "one", Value::Null).unwrap();
    let first = f.store.names();
    assert!(Arc::ptr_eq(&first, &f.store.names()));
    let (_, etag) = modules(&first);
    f.name(1, "two", json!("one")).unwrap();
    let next = f.store.names();
    assert!(!Arc::ptr_eq(&first, &next));
    assert_ne!(modules(&next).1, etag);
    assert_eq!(
        first.function(SHA, 1),
        Some("one"),
        "a reader keeps its view"
    );
}

#[test]
fn a_file_that_is_not_exactly_the_contract_joins_nothing_and_stays() {
    let f = fixture();
    f.name(1, "one", Value::Null).unwrap();
    let good = std::fs::read_to_string(f.file(SHA)).unwrap();
    for bad in [
        good.replace("\"function\":1", "\"function\":1.0"),
        good.replace(
            "\"name\":\"one\"",
            "\"name\":\"one\",\"n\\u0061me\":\"two\"",
        ),
        good.replace("\"name\":\"one\"", "\"name\":\"one\",\"note\":\"x\""),
        good.replace("\"name\":\"one\"", "\"name\":\" one\""),
        good.replace("\"name\":\"one\"", "\"comment\":\"\""),
        good.replace(",\"name\":\"one\"", ""),
        good.replace(SHA, OTHER),
        good.replace("\"contract_version\":2", "\"contract_version\":3"),
        // Version 1 had no marks, and a mark belongs to a text.
        good.replace("\"contract_version\":2", "\"contract_version\":1"),
        good.replace("\"name_at_ms\"", "\"comment_at_ms\""),
        good.replace(
            "\"name_at_ms\"",
            "\"name_carried_from\":\"x\",\"name_at_ms\"",
        ),
        good.replace("\"name_at_ms\"", "\"comment_carried_from\""),
        good[..good.len() / 2].to_owned(),
    ] {
        assert_ne!(bad, good);
        std::fs::write(f.file(SHA), &bad).unwrap();
        let names = f.store.names();
        assert_eq!(names.view(SHA).status, Status::Malformed, "{bad}");
        assert_eq!(names.function(SHA, 1), None);
        assert_eq!(names.unreadable(), 1);
        assert_eq!(f.name(2, "two", Value::Null).unwrap_err().status, 409);
        assert_eq!(std::fs::read_to_string(f.file(SHA)).unwrap(), bad);
    }
    // A crash leaves at most a private temporary file, which is never read.
    std::fs::write(f.file(SHA), &good).unwrap();
    std::fs::write(f.file(SHA).with_file_name(".reb-workspace-1-1.tmp"), "{").unwrap();
    assert_eq!(f.name(2, "two", Value::Null).unwrap()["changed"], true);
}

#[test]
fn bounds_refuse_one_entry_and_keep_the_others() {
    let f = fixture();
    let long = "\"".repeat(MAX_COMMENT_BYTES);
    let fits = MAX_INSTRUCTION_COMMENT_BYTES / MAX_COMMENT_BYTES;
    let mut entries: Vec<Value> = [1, 3]
        .iter()
        .flat_map(|function| (0..=fits).map(move |at| (function, at)))
        .map(|(function, at)| json!({"function": function, "offset": at, "comment": long}))
        .collect();
    entries.extend(
        (0..=MAX_INSTRUCTION_COMMENTS)
            .map(|at| json!({"function": 2, "offset": at, "comment": "\""})),
    );
    entries.push(json!({"function": 1, "name": "\"".repeat(80), "comment": long}));
    let answer = f.set(Value::Array(entries)).unwrap();
    assert_eq!(answer["refused"], 3);
    assert_eq!(answer["saved"], 2 * fits + MAX_INSTRUCTION_COMMENTS + 2);
    // Any one function fits a page, and the page an MCP result, whole.
    let names = f.store.names();
    let page = |after, limit| {
        let query = Query::new(Some("annotated"), after, limit, true).unwrap();
        let page = list(&names, &Source::Digest(SHA), &query).unwrap();
        let pretty = serde_json::to_string_pretty(&page).unwrap().len();
        assert!(pretty < 131_072, "{pretty}");
        page
    };
    let first = page(None, 1000);
    assert_eq!(first["rows"].as_array().unwrap().len(), 1);
    assert_eq!(first["next_after"], 1);
    let second = page(Some(1), 1000);
    assert_eq!(second["rows"][0]["function"], 2);
    let third = page(Some(2), 1000);
    assert_eq!(third["rows"][0]["function"], 3);
    assert_eq!(third["next_after"], Value::Null);
    // The stored weight really bounds the file.
    let module = names.module(SHA).unwrap();
    assert!(std::fs::metadata(f.file(SHA)).unwrap().len() as usize <= module.weight + 4096);
    let mut full = Module {
        weight: MAX_MODULE_BYTES - 10,
        ..Module::default()
    };
    let edit = Edit {
        function: 9,
        offset: None,
        field: Field::Name,
        text: "x".into(),
        expected: None,
        origin: Default::default(),
    };
    assert_eq!(full.apply(&edit), Outcome::Limit("module_bytes"));
    assert!(full.functions.is_empty());
}

#[test]
fn names_an_older_version_saved_show_at_once_and_move_with_the_first_write() {
    let f = fixture();
    f.save_library(
        json!([{"sha256": SHA, "functions": [{"function": 1, "name": "one"}, {"function": 2, "name": "two"}]},
            {"sha256": OTHER, "functions": [{"function": 5, "name": "five"}]}]),
        "keep me",
    );
    let names = f.store.names();
    assert_eq!(names.function(SHA, 2), Some("two"));
    assert_eq!(names.function(OTHER, 5), Some("five"));
    assert!(!f.file(SHA).exists(), "a read moves nothing");
    // The first write, to any module, moves them all and keeps the library.
    assert_eq!(f.name(1, "uno", json!("one")).unwrap()["changed"], true);
    let document = f.document();
    assert_eq!(document["contract_version"], 1);
    assert!(document.get("wasm_modules").is_none());
    assert!(
        f.analyst.load().unwrap()["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["content"] == "keep me")
    );
    let names = f.store.names();
    assert_eq!(names.function(SHA, 1), Some("uno"));
    assert_eq!(names.function(SHA, 2), Some("two"));
    assert_eq!(names.function(OTHER, 5), Some("five"));
    // Moving a name is no write of it, so only the one written now has a time.
    assert!(
        names.module(OTHER).unwrap().functions[&5].marks.is_empty(),
        "a moved name has no known age"
    );
    assert_eq!(names.module(SHA).unwrap().functions[&1].marks.len(), 1);
    // A cleared name does not come back from the old document.
    f.name(2, "", json!("two")).unwrap();
    assert_eq!(Store::new(f.analyst.clone()).names().function(SHA, 2), None);
}

#[test]
fn a_crash_between_the_two_files_finishes_later_and_a_clash_keeps_both() {
    let f = fixture();
    f.name(1, "one", Value::Null).unwrap();
    f.name(7, "seven", Value::Null).unwrap();
    // As a crash after the module file was written leaves it (function 1), and
    // as an older build renaming function 7 leaves it.
    f.save_library(
        json!([{"sha256": SHA, "functions": [{"function": 1, "name": "one"}, {"function": 7, "name": "sept"}]}]),
        "",
    );
    assert_eq!(f.store.names().function(SHA, 7), Some("seven"));
    f.name(3, "three", Value::Null).unwrap();
    assert_eq!(
        f.document()["wasm_modules"],
        json!([{"sha256": SHA, "functions": [{"function": 7, "name": "sept"}]}]),
        "the name that differs is kept where it is"
    );
    let generation = f.analyst.load().unwrap()["generation"].clone();
    f.name(4, "four", Value::Null).unwrap();
    assert_eq!(f.analyst.load().unwrap()["generation"], generation);
    // An unusable document stops nothing, and every read says so.
    let mut library = f.analyst.load().unwrap();
    let files: Vec<Value> = library["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            json!({"id": file["id"], "folder_id": 1, "name": file["name"], "kind": file["kind"],
            "language": file["language"], "content": "{}"})
        })
        .collect();
    f.analyst
        .replace(&json!({"action": "replace_local_analyst_workspace",
            "expected_generation": library["generation"].take(), "folders": library["folders"].take(), "files": files}))
        .unwrap();
    let names = f.store.names();
    assert_eq!(names.summary(0)["names_document"], "malformed");
    assert_eq!(names.function(SHA, 7), Some("seven"));
    assert_eq!(f.name(5, "five", Value::Null).unwrap()["changed"], true);
}

/// The marks of 256 long instruction comments would push one row past what an
/// MCP result holds, so that row keeps its text and says what it left out.
#[test]
fn a_row_too_large_with_its_marks_drops_the_instruction_marks() {
    let f = fixture();
    let text = "\"".repeat(MAX_INSTRUCTION_COMMENT_BYTES / MAX_INSTRUCTION_COMMENTS);
    let long = "\"".repeat(MAX_COMMENT_BYTES);
    let edits = (0..MAX_INSTRUCTION_COMMENTS)
        .map(|at| (Some(at as u64), text.clone()))
        .chain([(None, long)])
        .map(|(offset, text)| Edit {
            function: 1,
            offset,
            field: Field::Comment,
            text,
            expected: None,
            origin: Origin::Carried(OTHER.into()),
        })
        .collect();
    f.store.apply(SHA, edits).unwrap();
    let query = Query::new(None, None, 1, true).unwrap();
    let page = list(&f.store.names(), &Source::Digest(SHA), &query).unwrap();
    let pretty = serde_json::to_string_pretty(&page).unwrap().len();
    assert!(pretty < 131_072, "{pretty}");
    let row = &page["rows"][0];
    assert_eq!(row["instruction_marks_omitted"], true);
    assert_eq!(row["instructions"][0]["analyst_comment"], text.as_str());
    assert!(row["instructions"][0].get("updated_at_ms").is_none());
}

#[test]
fn each_entry_says_when_it_was_written_and_where_a_carry_took_it_from() {
    let f = fixture();
    let row = |f: &Fixture| {
        let query = Query::new(None, None, 10, true).unwrap();
        list(&f.store.names(), &Source::Digest(SHA), &query).unwrap()["rows"][0].clone()
    };
    let write = |text: &str, origin| {
        let edits = vec![Edit {
            function: 1,
            offset: None,
            field: Field::Comment,
            text: text.into(),
            expected: None,
            origin,
        }];
        f.store.apply(SHA, edits).unwrap();
    };
    // A file of version 1, as the store wrote it before it kept marks.
    f.name(1, "one", Value::Null).unwrap();
    let old = format!(
        "{{\"document_kind\":\"reb-wasm-annotations\",\"contract_version\":1,\"module_sha256\":\"{SHA}\",\"revision\":4,\"updated_at_ms\":5,\"functions\":[{{\"function\":1,\"name\":\"one\",\"instructions\":[{{\"offset\":9,\"comment\":\"nine\"}}]}}]}}\n"
    );
    std::fs::write(f.file(SHA), old).unwrap();
    let loaded = row(&f);
    assert_eq!(loaded["analyst_name"], "one");
    assert!(loaded.get("name_updated_at_ms").is_none());
    assert!(loaded["instructions"][0].get("updated_at_ms").is_none());

    let before = crate::validation::now_ms();
    write("copied", Origin::Carried(OTHER.into()));
    let carried = row(&f);
    assert_eq!(carried["comment_carried_from"], OTHER);
    assert!(carried["comment_updated_at_ms"].as_u64().unwrap() >= before);
    // The entries the write did not name keep having no mark.
    assert!(carried.get("name_updated_at_ms").is_none());
    let stored = std::fs::read_to_string(f.file(SHA)).unwrap();
    assert!(stored.contains("\"contract_version\":2"), "{stored}");

    // The same text again is no write: neither younger nor less carried.
    std::thread::sleep(std::time::Duration::from_millis(3));
    write("copied", Origin::Write);
    assert_eq!(row(&f), carried);
    write("mine", Origin::Write);
    let written = row(&f);
    assert!(written.get("comment_carried_from").is_none());
    assert!(written["comment_updated_at_ms"].as_u64() > carried["comment_updated_at_ms"].as_u64());
    write("", Origin::Write);
    assert!(row(&f).get("comment_updated_at_ms").is_none());
    assert!(
        !std::fs::read_to_string(f.file(SHA))
            .unwrap()
            .contains("comment_at_ms")
    );
}
