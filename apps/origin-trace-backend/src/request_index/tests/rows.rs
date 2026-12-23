//! How rows read: schemes and memory cache, browser-internal rows, clients,
//! extensions and workers, script initiators and the Traffic model.
use super::fixtures::{fixture, renderer_answered, reuse};
use super::*;

#[test]
fn renderer_answered_rows_name_their_scheme_and_memory_cache() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    renderer_answered(&mut store);
    write(&path, &store);
    let document = page(&mut RequestIndex::new(&path), "limit=50&sort=start");
    let rows = document["requests"].as_array().unwrap();
    let summary = |row: &Value| {
        json!([
            row["path"],
            row["target_kind"],
            row["status"],
            row["type"],
            row["memory_cache"],
            row["static_data"],
            row["from_service_worker"],
            row["loader_observed"],
            row["initiator"],
            row["race_network"],
            row["end_lost"]
        ])
    };
    let expected = [
        json!([
            "data:text/plain,hi",
            "url",
            200,
            "other",
            false,
            false,
            false,
            true,
            "renderer",
            false,
            false
        ]),
        json!([
            "https://cdn.example.test/logo.png?v=2",
            "url",
            200,
            "img",
            true,
            false,
            false,
            false,
            "renderer",
            false,
            false
        ]),
        json!([
            "data:", "host", 200, "css", true, true, false, false, "renderer", false, false
        ]),
        json!([
            "https://sw.example.test/api?id=7",
            "url",
            "failed",
            "other",
            false,
            false,
            true,
            true,
            "renderer",
            false,
            false
        ]),
        // The worker's network error, not the race attempt's 200.
        json!([
            "race.example.test",
            "host",
            "failed",
            "xhr",
            false,
            false,
            true,
            true,
            "renderer",
            true,
            false
        ]),
        json!([
            "lost.example.test",
            "host",
            "incomplete",
            "other",
            false,
            false,
            false,
            false,
            "renderer",
            false,
            true
        ]),
        json!([
            "archive.example.test",
            "host",
            "finished",
            "img",
            true,
            true,
            false,
            false,
            "renderer",
            false,
            false
        ]),
    ];
    assert_eq!(rows.iter().map(summary).collect::<Vec<_>>(), expected);
    assert_eq!(rows[4]["error_code"], -2);
    assert_eq!(rows[4]["interrupted"], false);
    // The Failed filter and count follow what the page received.
    let failed = page(&mut RequestIndex::new(&path), "limit=50&failed=1");
    assert_eq!(failed["matching"], 2);
    assert_eq!(rows[1]["resource_size"], 5120);
    assert_eq!(rows[1]["transfer_size"], 0);
    assert_eq!(rows[1]["host"], "cdn.example.test");
    assert_eq!(rows[0]["host"], "data:");
    assert!(rows.iter().all(|row| row["tab_ids"] == json!(["3"])));
    // A malformed reuse payload names no target and is no memory-cache row.
    let mut bad = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let mut payload = reuse(1, false, b"cdn.example.test");
    payload[5] = 4;
    bad.push(
        51,
        34,
        "memory_cache_reuse",
        &payload,
        json!({"scheme_class": 2, "loader_kind": 16}),
    );
    write(&path, &bad);
    let document = page(&mut RequestIndex::new(&path), "limit=50");
    assert_eq!(document["requests"][0]["memory_cache"], false);
    assert_eq!(document["requests"][0]["path"], UNIDENTIFIED);
}

#[test]
fn scheme_class_decides_browser_internal() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    store.push(
        43,
        1,
        "request_initiated",
        b"GET newtab",
        json!({"scheme_class": 16}),
    );
    store.push(
        43,
        2,
        "request_initiated",
        b"GET intranet",
        json!({"scheme_class": 2}),
    );
    store.push(43, 3, "request_initiated", b"GET resources", json!({}));
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "sort=capture&order=asc");
    let internal: Vec<_> = document["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["browser_internal"].as_bool().unwrap())
        .collect();
    assert_eq!(internal, [true, false, true]);
    assert_eq!(page(&mut index, "hide_internal=1")["hidden_internal"], 2);
}

#[test]
fn frameless_scripts_link_to_clients_and_extensions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let context = json!({"browser_context_id_high": "3", "browser_context_id_low": "4"});
    let with = |extra: Value| {
        let mut fields = context.clone();
        for (key, value) in extra.as_object().unwrap() {
            fields[key] = value.clone();
        }
        fields
    };
    // An update check linked to its version's two client tabs.
    let update = store.push(2, 900, "request_started", b"GET sw.test", context.clone());
    let mut set = vec![0u8; 128];
    set[0..2].copy_from_slice(&1u16.to_le_bytes());
    set[2..4].copy_from_slice(&128u16.to_le_bytes());
    set[4] = 19;
    set[8..16].copy_from_slice(&78u64.to_le_bytes());
    set[16..20].copy_from_slice(&2u32.to_le_bytes());
    set[20..22].copy_from_slice(&2u16.to_le_bytes());
    set[24..28].copy_from_slice(&6u32.to_le_bytes());
    set[28..32].copy_from_slice(&7u32.to_le_bytes());
    store.push(2, 0, "tab_set", &set, json!({"tab_id": 6, "frame_id": "0"}));
    let mut link = vec![0u8; 24];
    link[0..2].copy_from_slice(&1u16.to_le_bytes());
    link[2..4].copy_from_slice(&24u16.to_le_bytes());
    link[4] = 3;
    link[8..16].copy_from_slice(&78u64.to_le_bytes());
    link[16..20].copy_from_slice(&2u32.to_le_bytes());
    store.push(
        2,
        900,
        "request_tab_link",
        &link,
        with(json!({"parent_event_id": update})),
    );
    // An extension's service-worker script recorded by opt-in.
    let id = "abcdefghijklmnopabcdefghijklmnop";
    let script = store.push(2, 901, "request_started", b"GET ext.test", context.clone());
    let mut extension = vec![1, 0, 40, 0, 6, 0, 0, 0];
    extension.extend_from_slice(id.as_bytes());
    store.push(
        2,
        901,
        "request_extension_link",
        &extension,
        with(json!({"parent_event_id": script})),
    );
    store.push(41, 2, "request_initiated", b"GET lost.test", json!({}));
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "sort=capture&order=asc");
    let tabs: Vec<_> = document["facets"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| {
            (
                tab["tab_id"].as_str().unwrap().to_owned(),
                tab["count"].as_u64().unwrap(),
            )
        })
        .collect();
    let scope = format!("extension:{id}");
    assert_eq!(
        tabs,
        [
            ("6".into(), 1),
            ("7".into(), 1),
            (scope.clone(), 1),
            ("0".into(), 1)
        ]
    );
    let rows = document["requests"].as_array().unwrap();
    assert_eq!(rows[0]["tab_ids"], json!(["6", "7"]));
    assert_eq!(rows[0]["extension_id"], Value::Null);
    assert_eq!(rows[1]["extension_id"], id);
    assert_eq!(rows[1]["records"], 2);
    assert_eq!(page(&mut index, &format!("tab_id={scope}"))["matching"], 1);
    assert_eq!(page(&mut index, "tab_id=7")["matching"], 1);
    assert_eq!(page(&mut index, "tab_id=unattributed")["matching"], 1);
}

#[test]
fn worker_rows_join_every_linked_tab() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let worker = store.push(51, 5, "request_initiated", b"GET sw.test", json!({}));
    let mut set = vec![0u8; 128];
    set[0..2].copy_from_slice(&1u16.to_le_bytes());
    set[2..4].copy_from_slice(&128u16.to_le_bytes());
    set[4] = 19;
    set[8..16].copy_from_slice(&77u64.to_le_bytes());
    set[16..20].copy_from_slice(&2u32.to_le_bytes());
    set[20..22].copy_from_slice(&2u16.to_le_bytes());
    set[24..28].copy_from_slice(&3u32.to_le_bytes());
    set[28..32].copy_from_slice(&5u32.to_le_bytes());
    let set_sequence = store.push(2, 0, "tab_set", &set, json!({"tab_id": 3}));
    let mut link = vec![0u8; 24];
    link[0..2].copy_from_slice(&1u16.to_le_bytes());
    link[2..4].copy_from_slice(&24u16.to_le_bytes());
    link[4] = 3;
    link[8..16].copy_from_slice(&77u64.to_le_bytes());
    link[16..20].copy_from_slice(&2u32.to_le_bytes());
    store.push(
        2,
        0,
        "request_tab_link",
        &link,
        json!({"initiator_process_id": 51,
        "initiator_request_id": 5, "parent_event_id": set_sequence}),
    );
    store.push(
        41,
        1,
        "request_initiated",
        b"GET page.test",
        json!({"tab_id": 3}),
    );
    store.push(41, 2, "request_initiated", b"GET lost.test", json!({}));
    assert_ne!(worker, "0");
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "sort=capture&order=asc");
    let tabs: Vec<_> = document["facets"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| {
            (
                tab["tab_id"].as_str().unwrap().to_owned(),
                tab["count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(tabs, [("3".into(), 2), ("5".into(), 1), ("0".into(), 1)]);
    let row = &document["requests"][0];
    assert_eq!(row["tab_ids"], json!(["3", "5"]));
    assert_eq!(
        row["tab_link"],
        json!({"kind": 3, "count": 2, "complete": true})
    );
    // The link counts as a record but has no request ID to read it by.
    assert_eq!(
        (&row["records"], &row["members"]),
        (
            &json!(2),
            &json!([{"session_id": "1", "process_id": 51, "request_id": "5", "records": 1}])
        )
    );
    assert_eq!(page(&mut index, "tab_id=5")["matching"], 1);
    assert_eq!(page(&mut index, "tab_id=3")["matching"], 2);
    let lost = page(&mut index, "tab_id=unattributed");
    assert_eq!(
        (
            lost["matching"].as_u64(),
            lost["requests"][0]["tab_ids"].clone()
        ),
        (Some(1), json!([]))
    );
}

#[test]
fn navigations_script_started_read_as_script() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let context =
        json!({"tab_id": 3, "browser_context_id_high": "5", "browser_context_id_low": "6"});
    let start = store.push(
        7,
        950,
        "request_started",
        b"GET www.example.test",
        context.clone(),
    );
    let mut link = vec![1u8, 0, 128, 0, 41, 0, 0, 0, 9];
    link.resize(128, 0);
    store.push(
        7,
        950,
        "navigation_initiator_link",
        &link,
        merge(context.clone(), json!({"parent_event_id": start})),
    );
    store.push(
        7,
        951,
        "request_started",
        b"GET typed.example.test",
        context,
    );
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "sort=capture&order=asc");
    assert_eq!(document["requests"][0]["initiator"], "script");
    assert_eq!(document["requests"][0]["initiator_frame"], Value::Null);
    assert_eq!(document["requests"][1]["initiator"], "browser");
}

/// A `script_identity` payload whose source was retained, of the given
/// version: from 2 on it names the thread and its isolate.
fn script_identity(version: u8, script: u32, thread: u8, isolate: u64) -> Vec<u8> {
    let mut identity = vec![0u8; 128];
    identity[..8].copy_from_slice(&[version, 0, 128, 0, 1, 0x02, 0, 0]);
    identity[8..12].copy_from_slice(&script.to_le_bytes());
    identity[24] = 9;
    identity[32] = 14;
    identity[40..72].fill(isolate as u8 | 1);
    identity[72] = thread;
    identity[80..88].copy_from_slice(&isolate.to_le_bytes());
    identity
}

#[test]
fn script_rows_carry_their_innermost_frame_and_identity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let initiated = store.push(41, 1, "request_initiated", b"GET api.test", json!({}));
    let mut stack = vec![0u8; 128];
    stack[4] = 1;
    stack[64] = 1;
    stack[68..72].copy_from_slice(&7u32.to_le_bytes());
    stack[72..76].copy_from_slice(&30u32.to_le_bytes());
    store.push(
        41,
        1,
        "request_initiator_stack",
        &stack,
        json!({"parent_event_id": initiated}),
    );
    let identity = script_identity(1, 7, 0, 0);
    store.push(41, 0, "script_identity", &identity, json!({}));
    store.push(41, 2, "request_initiated", b"GET parser.test", json!({}));
    // A dedicated worker's version 3 stack names script 7 of its own isolate.
    let worker_initiated = store.push(41, 3, "request_initiated", b"GET w.test", json!({}));
    let mut worker_stack = stack.clone();
    worker_stack[0] = 3;
    worker_stack[80] = 2;
    worker_stack[88..96].copy_from_slice(&0x77u64.to_le_bytes());
    store.push(
        41,
        3,
        "request_initiator_stack",
        &worker_stack,
        json!({"parent_event_id": worker_initiated}),
    );
    let worker_identity = script_identity(2, 7, 2, 0x77);
    store.push(41, 0, "script_identity", &worker_identity, json!({}));
    // A worker stack with no script on it is the worker's loader.
    let loader_initiated = store.push(41, 4, "request_initiated", b"GET l.test", json!({}));
    let mut loader = vec![0u8; 128];
    loader[0] = 3;
    loader[4] = 2;
    loader[80] = 3;
    loader[88..96].copy_from_slice(&0x78u64.to_le_bytes());
    store.push(
        41,
        4,
        "request_initiator_stack",
        &loader,
        json!({"parent_event_id": loader_initiated}),
    );
    // A worker past the renderer's stack table limit walked nothing.
    let limited_initiated = store.push(41, 5, "request_initiated", b"GET u.test", json!({}));
    let mut limited = loader.clone();
    limited[4] = 6;
    store.push(
        41,
        5,
        "request_initiator_stack",
        &limited,
        json!({"parent_event_id": limited_initiated}),
    );
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "sort=capture&order=asc");
    let (script, parser) = (&document["requests"][0], &document["requests"][1]);
    assert_eq!(script["initiator"], "script");
    assert_eq!(
        script["initiator_frame"],
        json!({"session_id": "1", "process_id": 41, "isolate_key": "0", "thread": 0,
            "frame": hex::encode(&stack[64..80]), "identity": hex::encode(&identity)})
    );
    assert_eq!(parser["initiator_frame"], Value::Null);
    let (worker, loader) = (&document["requests"][2], &document["requests"][3]);
    assert_eq!(worker["initiator"], "worker_script");
    assert_eq!(
        worker["initiator_frame"],
        json!({"session_id": "1", "process_id": 41, "isolate_key": "119", "thread": 2,
            "frame": hex::encode(&worker_stack[64..80]),
            "identity": hex::encode(&worker_identity)})
    );
    assert_eq!(loader["initiator"], "worker_loader");
    let limited = &document["requests"][4];
    assert_eq!(
        (&limited["initiator"], &limited["initiator_frame"]),
        (&json!("worker_unwalked"), &Value::Null)
    );
    // Identities of the same script ID stay apart per isolate.
    let (identities, _) = index.identities("1", 41).unwrap();
    assert_eq!(identities.len(), 2);
    assert_eq!(identities[&(0x77, 7)], hex::encode(&worker_identity));
}

/// Two workers of one renderer each compiled a script 7, as every isolate
/// numbers its own from the same start. Each request's frame names its own
/// worker's script, whichever identity version named them and whichever came
/// last, and a record the decoder refuses replaces neither.
#[test]
fn workers_that_share_a_script_id_keep_their_own_identities() {
    for version in [2, 3] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        let mut store = Store {
            events: Vec::new(),
            sequence: 0,
        };
        let workers = [(2u8, 0x77u64), (4, 0x99)];
        for (request, (thread, isolate)) in workers.into_iter().enumerate() {
            let request = request as u64 + 1;
            let initiated = store.push(41, request, "request_initiated", b"GET w.test", json!({}));
            let mut stack = vec![0u8; 128];
            stack[0] = 3;
            stack[4] = 1;
            stack[64] = 1;
            stack[68..72].copy_from_slice(&7u32.to_le_bytes());
            stack[80] = thread;
            stack[88..96].copy_from_slice(&isolate.to_le_bytes());
            store.push(
                41,
                request,
                "request_initiator_stack",
                &stack,
                json!({"parent_event_id": initiated}),
            );
            let identity = script_identity(version, 7, thread, isolate);
            store.push(41, 0, "script_identity", &identity, json!({}));
        }
        let mut refused = script_identity(version, 7, 2, 0x77);
        refused[5] = 0;
        store.push(41, 0, "script_identity", &refused, json!({}));
        write(&path, &store);
        let mut index = RequestIndex::new(&path);
        let document = page(&mut index, "sort=capture&order=asc");
        for (row, (thread, isolate)) in document["requests"].as_array().unwrap().iter().zip(workers)
        {
            assert_eq!(
                row["initiator_frame"]["identity"],
                hex::encode(script_identity(version, 7, thread, isolate)),
                "version {version}, isolate {isolate}"
            );
        }
        let (identities, _) = index.identities("1", 41).unwrap();
        let mut keys = identities.into_keys().collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(keys, [(0x77, 7), (0x99, 7)], "version {version}");
    }
}

#[test]
fn rows_follow_the_traffic_model() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    write(&path, &fixture());
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "");
    let rows = document["requests"].as_array().unwrap();
    assert_eq!(document["total"], 15);
    let joined = &rows[0];
    assert_eq!(joined["id"], "S1:R41:10");
    assert_eq!(
        joined["path"],
        "https://api.example.test:8443/v1/items?page=2"
    );
    assert_eq!(joined["host"], "api.example.test:8443");
    assert_eq!(
        (&joined["status"], &joined["type"], &joined["tab_id"]),
        (&json!(200), &json!("xhr"), &json!("3"))
    );
    assert_eq!(joined["domain"], "api.example.test:8443");
    assert_eq!(joined["time"], "4.000 ms");
    assert_eq!(joined["root"]["sequence_number"], "2");
    assert_eq!(joined["members"].as_array().unwrap().len(), 2);
    assert_eq!(joined["records"], 5);
    let redirected = &rows[1];
    assert_eq!(
        (&redirected["path"], &redirected["target_kind"]),
        (&json!("cdn.example.test"), &json!("host"))
    );
    assert_eq!(
        (
            &redirected["type"],
            &redirected["status"],
            &redirected["time"]
        ),
        (&json!("wasm"), &json!(200), &json!("pending"))
    );
    assert_eq!(rows[2]["status"], "failed");
    assert_eq!(rows[3]["status"], "incomplete");
    assert_eq!(
        (&rows[4]["target_malformed"], &rows[4]["domain"]),
        (&json!(true), &json!("unknown"))
    );
    assert_eq!(
        (&rows[7]["path"], &rows[7]["target_kind"]),
        (&json!("files.example.test/upload/1"), &json!("path"))
    );
    assert_eq!(
        (&rows[8]["url_truncated"], &rows[8]["target_length"]),
        (&json!(true), &json!(400))
    );
    assert_eq!(rows[9]["method"], "EVENT");
    assert_eq!(document["failed"], 2);
    let tabs = document["facets"]["tabs"].as_array().unwrap();
    assert_eq!(
        (&tabs[0]["tab_id"], &tabs.last().unwrap()["tab_id"]),
        (&json!("3"), &json!("0"))
    );
    assert_eq!(document["index"]["complete"], true);
    let fields =
        |row: &Value, keys: &[&str]| keys.iter().map(|key| row[*key].clone()).collect::<Vec<_>>();
    let measured = [
        "transfer_size",
        "resource_size",
        "mime_type",
        "protocol",
        "initiator",
        "response_time_ns",
    ];
    assert_eq!(
        fields(joined, &measured),
        [
            json!(1234),
            json!(4567),
            json!("application/json"),
            json!("h2"),
            json!("renderer"),
            json!("4000000")
        ]
    );
    assert_eq!(
        fields(&rows[1], &["main_frame", "initiator"]),
        [json!(true), json!("browser")]
    );
    assert_eq!(rows[5]["type"], "css", "a missing start is classed by MIME");
    assert_eq!(
        fields(
            &rows[10],
            &["browser_internal", "loader_observed", "initiator", "status"]
        ),
        [
            json!(true),
            json!(false),
            json!("renderer"),
            json!("pending")
        ]
    );
    assert_eq!(
        fields(
            &rows[11],
            &[
                "from_cache",
                "type",
                "transfer_size",
                "resource_size",
                "protocol"
            ]
        ),
        [
            json!(true),
            json!("img"),
            json!(0),
            json!(43),
            json!("http/1.1")
        ]
    );
    assert_eq!(
        fields(
            &rows[12],
            &[
                "initiator",
                "from_service_worker",
                "transfer_size",
                "resource_size"
            ]
        ),
        [json!("worker"), json!(true), Value::Null, json!(12)]
    );
    assert_eq!(
        fields(&rows[13], &["type", "mime_type", "status"]),
        [json!("font"), json!("font/woff2"), json!(304)]
    );
    assert_eq!(
        fields(
            &rows[14],
            &["type", "mime_type", "protocol", "error_code", "status"]
        ),
        [
            json!("js"),
            json!("text/javascript"),
            Value::Null,
            json!(-20),
            json!("failed")
        ]
    );
    assert_eq!(rows[7]["path"], "files.example.test/upload/1");
}

#[test]
fn rows_name_what_shields_refused_or_answered() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let fail = |store: &mut Store, request, payload: &[u8], error: i64| {
        let url = format!("GET r{request}.example.test");
        store.push(7, request, "request_started", url.as_bytes(), json!({}));
        store.push(
            7,
            request,
            "request_failed",
            payload,
            json!({"error_code": error}),
        );
    };
    fail(&mut store, 1, b"blocked_by_shields", -20);
    // The same net error from another check, and what an older browser wrote.
    fail(&mut store, 2, b"failed", -20);
    // The word alone is not enough without the error it goes with.
    fail(&mut store, 3, b"blocked_by_shields", -2);
    store.push(7, 4, "request_started", b"GET r4.example.test", json!({}));
    store.push(
        7,
        4,
        "response_started",
        b"synthetic_shields; text/javascript",
        json!({"status_code": 200}),
    );
    write(&path, &store);
    let document = page(&mut RequestIndex::new(&path), "limit=50&sort=start");
    let shields: Vec<&Value> = document["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["shields"])
        .collect();
    assert_eq!(
        json!(shields),
        json!(["blocked", null, null, "replaced"]),
        "{document:#}"
    );
}

#[test]
fn a_tab_facet_names_its_newest_document() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let document =
        |tab: u64| json!({"tab_id": tab, "loader_kind": 1, "resource_type": 0, "flags": 1});
    store.push(2, 1, "request_started", b"GET one.test", document(7));
    store.push(2, 2, "request_started", b"GET two.test", document(7));
    store.push(2, 3, "request_started", b"GET three.test", document(8));
    let image = json!({"tab_id": 7, "loader_kind": 1, "resource_type": 4, "flags": 1});
    store.push(2, 4, "request_started", b"GET image.test", image.clone());
    // A tab no document of which was recorded has no page to name.
    store.push(
        2,
        5,
        "request_started",
        b"GET image.test",
        merge(image, json!({"tab_id": 9})),
    );
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let answer = page(&mut index, "sort=capture&order=asc");
    let pages: Vec<_> = answer["facets"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| (tab["tab_id"].as_str().unwrap(), tab["page"].as_str()))
        .collect();
    assert_eq!(
        pages,
        [
            ("7", Some("two.test")),
            ("8", Some("three.test")),
            ("9", None)
        ]
    );
}

#[test]
fn a_connection_without_alpn_names_no_protocol() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    for (request, payload) in [
        (1, &b"text/html; protocol=unknown"[..]),
        (2, b"text/html; protocol=h2"),
        (3, b"text/html"),
    ] {
        store.push(
            2,
            request,
            "request_started",
            b"GET a.test",
            json!({"tab_id": 7}),
        );
        store.push(
            2,
            request,
            "response_started",
            payload,
            json!({"tab_id": 7, "status_code": 200}),
        );
    }
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    // Rows without one sort last in either direction, in capture order.
    for order in ["asc", "desc"] {
        let answer = page(&mut index, &format!("sort=protocol&order={order}"));
        let protocols: Vec<_> = answer["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["ordinal"].as_i64().unwrap(), row["protocol"].as_str()))
            .collect();
        assert_eq!(protocols, [(1, Some("h2")), (0, None), (2, None)]);
    }
}
