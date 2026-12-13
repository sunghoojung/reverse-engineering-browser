//! Document-start rules, the browser's origin grammar, the published read
//! contract, and reads that never start or retire a session.
use super::*;
use crate::native_console::document_start::{document_start_limits, document_start_unsupported};

#[test]
fn document_start_rules_refuse_anything_that_could_widen_their_scope() {
    let rule = |extra: Value| {
        let mut script =
            json!({"origin":"https://fixture.test","frame":"top","source":"report('x');"});
        for (key, value) in extra.as_object().unwrap() {
            if value.is_null() {
                script.as_object_mut().unwrap().remove(key);
            } else {
                script[key] = value.clone();
            }
        }
        validate_document_start(&json!([script]))
    };
    assert!(rule(json!({})).is_ok());
    assert!(rule(json!({"path_prefix":"/lab/"})).is_ok());
    assert!(rule(json!({"frame":"child"})).is_ok());
    for refused in [
        json!({"origin":"fixture.test"}),
        json!({"origin":"ftp://fixture.test"}),
        json!({"origin":"https://fixture.test/"}),
        json!({"origin":"https://Fixture.test"}),
        json!({"origin":"https://*.fixture.test"}),
        json!({"origin":"https://user:secret@fixture.test"}),
        json!({"origin":"https://fixture.test/path"}),
        json!({"origin":"https://fixture.test?a=b"}),
        json!({"origin":"https://"}),
        json!({"frame":"any"}),
        json!({"frame":Value::Null}),
        json!({"path_prefix":"lab"}),
        json!({"path_prefix":"/lab?a=b"}),
        json!({"path_prefix":"/lab#a"}),
        json!({"source":""}),
        json!({"source":Value::Null}),
        json!({"origin":Value::Null}),
        json!({"unexpected":"field"}),
    ] {
        assert!(rule(refused.clone()).is_err(), "{refused}");
    }
    // No script count or snippet budget: an empty set is refused, but many
    // scripts and a large snippet are armed, and only the 4 GiB a record
    // names applies (checked where the command is serialized).
    let script = json!({"origin":"https://fixture.test","frame":"top","source":"report('x');"});
    assert!(validate_document_start(&json!([])).is_err());
    assert!(validate_document_start(&json!(script)).is_err());
    let many: Vec<Value> = (0..1000).map(|_| script.clone()).collect();
    assert_eq!(
        validate_document_start(&json!(many))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1000
    );
    let long = json!({"origin":"https://fixture.test","frame":"top","source":"a".repeat(80 * 1024 * 1024)});
    assert!(validate_document_start(&json!([long, long])).is_ok());
    // Neither an origin nor a path prefix has a length bound.
    let host = format!("https://{}.test", "a".repeat(4096));
    let prefix = format!("/{}", "p".repeat(1024 * 1024));
    assert!(
        validate_document_start(
            &json!([{"origin":host,"frame":"top","path_prefix":prefix,"source":"report(1);"}])
        )
        .is_ok()
    );
    assert_eq!(
        validate_script_ids(&json!(["1", "20"])).unwrap(),
        json!(["1", "20"])
    );
    for refused in [
        json!([]),
        json!(["1", "1"]),
        json!(["01"]),
        json!([1]),
        json!("1"),
    ] {
        assert!(validate_script_ids(&refused).is_err(), "{refused}");
    }
    // The normalized command keeps exactly the declared rule.
    let armed = validate_document_start(&json!([{"origin":"http://127.0.0.1:8080","frame":"child","path_prefix":"/lab/","source":"report(1);"}])).unwrap();
    assert_eq!(
        armed,
        json!([{"origin":"http://127.0.0.1:8080","frame":"child","path_prefix":"/lab/","source":"report(1);"}])
    );
}

#[test]
fn document_start_origins_match_the_browser_rule_case_for_case() {
    // The browser's offline check runs these same lines, so the backend
    // accepts and refuses exactly the origins the browser does.
    let cases =
        include_str!("../../../../../tools/fixtures/console-document-start/rule-origins.txt");
    let (mut accepted, mut refused) = (0, 0);
    for line in cases
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let (verdict, origin) = line.split_once(' ').unwrap();
        let rule = json!([{"origin":origin,"frame":"top","source":"report(1);"}]);
        match verdict {
            "accept" => {
                assert!(document_start_origin(origin), "accepted: {origin}");
                assert!(validate_document_start(&rule).is_ok(), "accepted: {origin}");
                accepted += 1;
            }
            "refuse" => {
                assert!(!document_start_origin(origin), "refused: {origin}");
                assert!(validate_document_start(&rule).is_err(), "refused: {origin}");
                refused += 1;
            }
            _ => panic!("unknown verdict: {line}"),
        }
    }
    assert!(
        accepted >= 20 && refused >= 60,
        "every shared origin case was read"
    );
    assert!(!document_start_origin(""));
    for path in ["/a/b-c_1.html", "/"] {
        assert!(document_start_path(path), "{path}");
    }
    for path in [
        "a",
        "../a",
        "/a?b",
        "/a#b",
        "/a b",
        "/a\u{7f}",
        "/a\n",
        "/caf\u{e9}",
    ] {
        assert!(!document_start_path(path), "{path:?}");
    }
    let long = format!("/{}", "a".repeat(1024 * 1024));
    assert!(document_start_path(&long));
}

#[test]
fn document_start_states_match_their_published_contract() {
    let armed = json!({
        "contract_version": 4, "available": true, "state": "ready", "session_id": "12",
        "limits": document_start_limits(), "unsupported": document_start_unsupported(),
        "document_start": {
            "status": "ok", "permitted": true, "generation": "2", "renderer_processes": 2,
            "pending_renderer_processes": 1,
            "scripts": [{"script_id":"1","rule":{"origin":"https://fixture.test","frame":"top","path_prefix":"/lab/"},
                "source_bytes": 24, "digest": "0123456789abcdef", "records": 3,
                "injected_documents": 1, "refused": 0}],
            "output": {"records":[{"sequence":"3","record":"report","provenance":"console-document-start-script",
                "script_id":"1","document_id":"7","frame_id":"99","top_frame":true,"time":1.0,
                "text":"kinds=string:12"}],
                "more":false,"next_sequence":"4","oldest_sequence":"1","retained":3,"retained_bytes":1120,
                "dropped":0,"unattributed":0,"stale":0},
        },
    });
    crate::validation::schema("NativeConsoleDocumentStart", &armed, 500).unwrap();
    let mut unavailable = document_start_unavailable("12", DOCUMENT_START_UNAVAILABLE);
    unavailable["available"] = json!(false);
    unavailable["limits"] = document_start_limits();
    unavailable["unsupported"] = document_start_unsupported();
    crate::validation::schema("NativeConsoleDocumentStart", &unavailable, 500).unwrap();
    crate::validation::schema(
        "NativeConsoleDocumentStartResult",
        &document_start_unavailable("12", DOCUMENT_START_BROWSER_UNSUPPORTED),
        500,
    )
    .unwrap();
    // Provenance is fixed: output can never be labeled as capture evidence.
    let mut forged = armed.clone();
    forged["document_start"]["output"]["records"][0]["provenance"] = json!("native-capture");
    assert!(crate::validation::schema("NativeConsoleDocumentStart", &forged, 500).is_err());
}

#[tokio::test]
async fn document_start_reads_never_start_or_retire_a_session() {
    let options = Options::try_parse_from(["origin-trace-backend"]).unwrap();
    let console = NativeConsole::new(&options);
    let state = console.document_start(0).await.unwrap();
    assert_eq!(state["state"], "idle");
    assert_eq!(state["session_id"], Value::Null);
    assert_eq!(state["document_start"]["permitted"], json!(false));
    assert_eq!(state["document_start"]["scripts"], json!([]));
    // Out-of-scope contexts are always stated, even with no session.
    assert!(
        state["unsupported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["context"] == "service_worker")
    );
    crate::validation::schema("NativeConsoleDocumentStart", &state, 500).unwrap();
    // Reading twice cannot launch a browser or change the reported state.
    assert_eq!(console.document_start(0).await.unwrap(), state);
    assert!(console.inner.session.lock().await.is_none());
}
