//! What a clear, an import and a failed read leave behind, and how a turn
//! answers the writes it commits together.
use super::{
    super::{
        Field, Function, MAX_COMMENT_BYTES,
        tests::{OTHER, SHA, fixture},
    },
    *,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn edit(function: u32, field: Field, text: &str, expected: Option<&str>) -> Edit {
    Edit {
        function,
        offset: None,
        field,
        text: text.into(),
        expected: expected.map(str::to_owned),
        origin: Default::default(),
    }
}

#[test]
fn a_cleared_name_stays_cleared_when_the_old_document_holds_another() {
    let f = fixture();
    f.name(7, "seven", Value::Null).unwrap();
    f.name(8, "eight", Value::Null).unwrap();
    f.save_library(
        json!([{"sha256": SHA, "functions": [{"function": 7, "name": "sept"}, {"function": 8, "name": "huit"}]},
            {"sha256": OTHER, "functions": [{"function": 7, "name": "other"}]}]),
        "keep me",
    );
    f.name(1, "one", Value::Null).unwrap();
    // A clear that conflicts changes neither place.
    assert_eq!(f.name(7, "", json!("stale")).unwrap_err().status, 409);
    assert_eq!(
        f.document()["wasm_modules"][0]["functions"][0]["name"],
        "sept"
    );
    let cleared = f.name(7, "", json!("seven")).unwrap();
    assert_eq!(
        [&cleared["name"], &cleared["changed"]],
        [&Value::Null, &json!(true)]
    );
    assert_eq!(f.store.names().function(SHA, 7), None);
    f.name(2, "two", Value::Null).unwrap();
    let names = Store::new(f.analyst.clone()).names();
    assert_eq!(names.function(SHA, 7), None);
    // Only the cleared function's old name went.
    assert_eq!(names.function(SHA, 8), Some("eight"));
    assert_eq!(names.function(OTHER, 7), Some("other"));
    assert_eq!(
        f.document()["wasm_modules"],
        json!([{"sha256": SHA, "functions": [{"function": 8, "name": "huit"}]}])
    );
}

/// The slower backend has read the old document when the other finishes the
/// move and clears a name.
#[test]
fn an_import_that_read_the_document_before_a_clear_does_not_bring_the_name_back() {
    let f = fixture();
    f.save_library(
        json!([{"sha256": SHA, "functions": [{"function": 1, "name": "one"}, {"function": 2, "name": "two"}]}]),
        "",
    );
    let other = Store::new(f.analyst.clone());
    *lock(&f.store.after_load) = Some(Box::new(move || {
        let clear = edit(1, Field::Name, "", Some("one"));
        let applied = other.apply(SHA, vec![clear]).unwrap();
        assert_eq!(
            applied.outcomes,
            [Outcome::Saved {
                previous: "one".into()
            }]
        );
    }));
    f.name(3, "three", Value::Null).unwrap();
    assert!(lock(&f.store.after_load).is_none(), "the other backend ran");
    for names in [f.store.names(), Store::new(f.analyst.clone()).names()] {
        assert_eq!(names.function(SHA, 1), None);
        assert_eq!(names.function(SHA, 2), Some("two"));
        assert_eq!(names.function(SHA, 3), Some("three"));
    }
    assert!(f.document().get("wasm_modules").is_none());
}

#[test]
fn a_same_length_or_shorter_text_cannot_push_the_module_past_its_bound() {
    let f = fixture();
    f.name(0, "x", Value::Null).unwrap();
    let plain = "a".repeat(MAX_COMMENT_BYTES - 1);
    let mut module = Module::default();
    for function in 0.. {
        if !matches!(
            module.apply(&edit(function, Field::Comment, &plain, None)),
            Outcome::Saved { .. }
        ) {
            break;
        }
    }
    let full = serialize(&module, SHA).unwrap();
    std::fs::write(f.file(SHA), &full).unwrap();
    let count = module.functions.len();
    for text in [
        "\"".repeat(MAX_COMMENT_BYTES - 1),
        "\"".repeat(MAX_COMMENT_BYTES - 2),
    ] {
        let applied = f
            .store
            .apply(SHA, vec![edit(0, Field::Comment, &text, None)])
            .unwrap();
        let fresh = Store::new(f.analyst.clone()).names();
        assert_eq!(fresh.view(SHA).status, Status::Ready);
        assert_eq!(fresh.module(SHA).unwrap().functions.len(), count);
        assert_eq!(applied.outcomes, [Outcome::Limit("module_bytes")]);
    }
    // What makes the file smaller is still saved.
    let shorter = f.store.apply(SHA, vec![edit(0, Field::Comment, "a", None)]);
    assert!(matches!(
        shorter.unwrap().outcomes[0],
        Outcome::Saved { .. }
    ));
}

#[cfg(unix)]
#[test]
fn a_read_that_failed_once_is_read_again() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return; // The superuser reads any mode.
    }
    let mode = |path: &std::path::Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let f = fixture();
    f.name(1, "one", Value::Null).unwrap();
    f.save_library(
        json!([{"sha256": OTHER, "functions": [{"function": 5, "name": "five"}]}]),
        "",
    );
    let store = Store::new(f.analyst.clone());
    mode(&f.file(SHA), 0);
    mode(&f.analyst.path, 0);
    let names = store.names();
    assert_eq!(names.view(SHA).status, Status::Malformed);
    assert_eq!(names.unusable_document(), Some(Status::Unavailable));
    let etag = super::super::modules(&names).1;
    // Neither file changed: only the reason they could not be read is gone.
    mode(&f.file(SHA), 0o600);
    mode(&f.analyst.path, 0o600);
    let names = store.names();
    assert_eq!(names.function(SHA, 1), Some("one"));
    assert_eq!(names.function(OTHER, 5), Some("five"));
    assert_ne!(super::super::modules(&names).1, etag);
    assert!(Arc::ptr_eq(&names, &store.names()));
}

#[test]
fn a_module_with_nothing_left_does_not_count_toward_the_module_limit() {
    let f = fixture();
    f.name(1, "one", Value::Null).unwrap();
    let digest = |at: usize| format!("{at:064x}");
    let write = |at: usize, named: bool| {
        let mut module = Module {
            revision: 2,
            ..Module::default()
        };
        if named {
            module.apply(&edit(1, Field::Name, "n", None));
        }
        let bytes = serialize(&module, &digest(at)).unwrap();
        std::fs::write(f.file(&digest(at)), bytes).unwrap();
    };
    (0..MAX_MODULES).for_each(|at| write(at, false));
    let name = |sha: &str| {
        f.store
            .apply(sha, vec![edit(1, Field::Name, "new", Some(""))])
    };
    assert_eq!(super::super::modules(&f.store.names()).0["total"], 1);
    assert_eq!(name(OTHER).unwrap().revision, 1);
    // Two hold a name now. Naming the rest reaches the bound, and an emptied
    // module is no way past it.
    (2..MAX_MODULES).for_each(|at| write(at, true));
    for refused in [digest(0), "c".repeat(64)] {
        let error = name(&refused).unwrap_err();
        assert_eq!(
            (error.status, error.reason.code),
            (400, Code::ResourceLimit)
        );
    }
    // A module that already counts is written as before.
    let again = edit(2, Field::Name, "more", Some(""));
    assert_eq!(f.store.apply(&digest(9), vec![again]).unwrap().revision, 3);
}

#[test]
fn each_write_of_a_shared_turn_gets_its_own_result() {
    let f = fixture();
    f.name(1, "one", Value::Null).unwrap();
    let writes = [
        vec![edit(1, Field::Name, "uno", Some("stale"))],
        vec![edit(2, Field::Name, "two", Some(""))],
        vec![
            edit(3, Field::Name, "three", Some("")),
            edit(1, Field::Name, "one", Some("")),
        ],
        vec![edit(2, Field::Name, "due", Some(""))],
    ];
    let saved = || Outcome::Saved {
        previous: String::new(),
    };
    let conflict = |current: &str| Outcome::Conflict {
        current: current.into(),
    };
    let writer = lock(&f.store.writers)[SHA].clone();
    let results: Vec<Applied> = std::thread::scope(|scope| {
        let turn = lock(&writer.turn);
        let mut running = Vec::new();
        for edits in writes {
            let store = &f.store;
            running.push(scope.spawn(move || store.apply(SHA, edits).unwrap()));
            while lock(&writer.waiting).len() < running.len() {
                std::thread::yield_now();
            }
        }
        drop(turn);
        running
            .into_iter()
            .map(|write| write.join().unwrap())
            .collect()
    });
    let outcomes: Vec<_> = results.iter().map(|r| r.outcomes.clone()).collect();
    assert_eq!(
        outcomes,
        [
            vec![conflict("one")],
            vec![saved()],
            vec![saved(), Outcome::Unchanged],
            vec![conflict("two")],
        ]
    );
    assert!(results.iter().all(|r| r.revision == 2), "one replacement");
    let functions: BTreeMap<u32, Function> = f.store.names().module(SHA).unwrap().functions.clone();
    assert_eq!(functions.len(), 3);
}
