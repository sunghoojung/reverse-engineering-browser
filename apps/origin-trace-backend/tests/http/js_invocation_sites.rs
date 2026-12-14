//! JavaScript invocation sites: the saved set, its session and stale script
//! versions, and the real worker.
use crate::support::source_facts::put_source_facts_artifact;
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Command};

/// Stands in for the analysis worker: it answers an index request with the
/// index the test writes, and notes each request in `index-requests`.
#[cfg(unix)]
fn invocation_site_worker(directory: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let worker = directory.join("invocation-site-worker");
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\nrequest=$(/bin/cat)\ncase \"$request\" in *'\"operation\":\"invocation_site_index\"'*) ;; *) exit 2;; esac\nprintf x >> '{0}/index-requests'\nexec /bin/cat '{0}/index.json'\n",
            directory.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    worker
}

/// What the worker indexes in `source`: a function whose `(` is at each
/// anchor, the first bound to `window.hsw`.
fn invocation_site_index(source: &str, anchors: &[usize]) -> Value {
    let functions = anchors
        .iter()
        .enumerate()
        .map(|(index, &anchor)| {
            let bindings = if index == 0 {
                json!([{"global":true,"segments":["hsw"],"text":"window.hsw"}])
            } else {
                json!([])
            };
            json!({"kind":"function","anchor_byte":anchor,"start":anchor - 8,"end":anchor + 3,
                "definition_start":anchor - 8,"unsupported":null,"bindings":bindings})
        })
        .collect::<Vec<_>>();
    json!({"schema":"reb-invocation-site-index-v1","ok":true,"error":null,
        "source_bytes":source.len(),
        "index":{"source_bytes":source.len(),"functions":functions,"initializers":[]}})
}

#[cfg(unix)]
#[tokio::test]
async fn js_invocation_site_routes_keep_the_saved_set_exact_bounded_and_private() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let worker = invocation_site_worker(directory.path());
    let store = directory.path().join("app/js-invocation-sites-v1.json");
    let server = Server::start_with_args(&[
        "--deobfuscator".into(),
        worker.display().to_string(),
        "--js-invocation-site-store".into(),
        store.display().to_string(),
    ])
    .await;
    // One function past the 256 one capture can arm.
    let source = (0..257)
        .map(|index| format!("f{index}=function(a){{return a}};"))
        .collect::<String>();
    put_source_facts_artifact(&server, source.as_bytes(), "javascript");
    let anchors = source
        .match_indices('(')
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();
    std::fs::write(
        directory.path().join("index.json"),
        invocation_site_index(&source, &anchors).to_string(),
    )
    .unwrap();
    let set = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let list = set(assert_contract_response(
        server.get("/api/js-invocation-sites").await,
        "get",
        "/api/js-invocation-sites",
        200,
    )
    .await);
    assert_eq!(
        (list["count"].as_u64(), list["limit"].as_u64()),
        (Some(0), Some(48_806_446))
    );
    assert_eq!(list["session"]["state"], "not_armed");
    assert!(
        list["next_capture"]
            .as_str()
            .unwrap()
            .contains("not the open page")
    );
    assert_eq!(
        server.get("/api/js-invocation-sites?x=1").await.status(),
        400
    );

    // Resolving saves nothing.
    let resolved = set(assert_contract_response(
        server
            .get("/api/js-invocation-sites/resolve?session_id=11&artifact_id=7&name=window.hsw")
            .await,
        "get",
        "/api/js-invocation-sites/resolve",
        200,
    )
    .await);
    assert_eq!(resolved["status"], "resolved", "{resolved}");
    assert_eq!(resolved["site"]["anchor_offset"], anchors[0]);
    assert_eq!(resolved["site"]["artifact_id"], "7");
    assert!(!store.exists());
    for (query, status) in [
        ("session_id=11&artifact_id=7", 400),
        ("session_id=11&artifact_id=7&name=hsw&byte_offset=2", 400),
        ("session_id=11&artifact_id=7&name=1x", 400),
        ("session_id=12&artifact_id=7&name=hsw", 404),
        ("session_id=11&artifact_id=7&name=hsw&extra=1", 400),
    ] {
        let response = server
            .get(&format!("/api/js-invocation-sites/resolve?{query}"))
            .await;
        assert_contract_response(response, "get", "/api/js-invocation-sites/resolve", status).await;
    }

    let action = |body: Value| server.action("/api/js-invocation-sites/actions", body);
    let added = set(assert_contract_response(
        action(json!({"action":"add","session_id":"11","artifact_id":"7","name":"window.hsw"}))
            .await,
        "post",
        "/api/js-invocation-sites/actions",
        200,
    )
    .await);
    assert_eq!(added["added"], true);
    assert_eq!(added["set"]["count"], 1);
    let entry = &added["set"]["sites"][0];
    assert_eq!(entry["label"], "window.hsw");
    assert_eq!(entry["source_url"], "https://example.test/source.js");
    assert_eq!(entry["session_id"], "11");
    assert_eq!(entry["retained"]["state"], "matches");
    // The saved script is found behind any number of newer artifacts, and a
    // newer version at its URL is named beside it.
    let manifest = server.root.path().join("artifacts/manifest.jsonl");
    let blob = |bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        (hash, bytes.len())
    };
    let filler = blob(b"other();");
    let version = blob(b"f0=function(a){return a+1};");
    let mut appended = String::new();
    for id in 8..=6_008u64 {
        let (url, (hash, size)) = if id == 6_008 {
            ("https://example.test/source.js".to_owned(), &version)
        } else {
            (format!("https://cdn.example.test/{id}.js"), &filler)
        };
        appended.push_str(&format!("{}\n", json!({
            "protocol_version":1,"artifact_id":id.to_string(),"session_id":"11","navigation_id":"13",
            "frame_id":"17","parent_artifact_id":"0","creator_event_id":"19",
            "execution_context_id":"23","capture_origin":"dynamic_javascript",
            "kind":"javascript","url":url,"mime_type":"text/javascript",
            "byte_size":size,"sha256":hash,"sensitive":false,
            "content_path":format!("blobs/{hash}.bin")})));
    }
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&manifest)
        .unwrap();
    std::io::Write::write_all(&mut file, appended.as_bytes()).unwrap();
    drop(file);
    let listed = set(assert_contract_response(
        server.get("/api/js-invocation-sites").await,
        "get",
        "/api/js-invocation-sites",
        200,
    )
    .await);
    let retained = &listed["sites"][0]["retained"];
    assert_eq!(retained["state"], "matches", "{retained}");
    assert_eq!(retained["other_version_artifact_id"], "6008", "{retained}");
    // The file is the browser's exact format, user-only, in a private folder.
    let text = std::fs::read_to_string(&store).unwrap();
    assert_eq!(
        text,
        format!(r#"{{"sites":[{}],"version":1}}"#, entry["site"])
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&store), 0o600);
    assert_eq!(
        mode(
            &directory
                .path()
                .join("app/js-invocation-sites-v1.labels.json")
        ),
        0o600
    );
    assert_eq!(mode(store.parent().unwrap()), 0o700);

    let duplicate = action(
        json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":anchors[0]}),
    )
    .await;
    let bytes =
        assert_contract_response(duplicate, "post", "/api/js-invocation-sites/actions", 409).await;
    assert!(String::from_utf8_lossy(&bytes).contains("already saved"));
    for &anchor in &anchors[1..256] {
        let response = action(json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":anchor,"label":format!("f at {anchor}")})).await;
        assert_eq!(
            set(assert_contract_response(
                response,
                "post",
                "/api/js-invocation-sites/actions",
                200
            )
            .await)["added"],
            true
        );
    }
    // Past the old one-byte slot range: the set has no fixed count.
    let past = action(
        json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":anchors[256]}),
    )
    .await;
    let past =
        set(assert_contract_response(past, "post", "/api/js-invocation-sites/actions", 200).await);
    assert_eq!(
        (past["added"].clone(), past["set"]["count"].clone()),
        (json!(true), json!(257))
    );
    // A refused resolution saves nothing and returns its reason.
    let refused = set(assert_contract_response(
        action(json!({"action":"add","session_id":"11","artifact_id":"7","byte_offset":1})).await,
        "post",
        "/api/js-invocation-sites/actions",
        200,
    )
    .await);
    assert_eq!(
        (
            refused["added"].as_bool(),
            refused["resolution"]["reason"].as_str()
        ),
        (Some(false), Some("no_function"))
    );
    assert_eq!(refused["set"]["count"], 257);
    // Every query above was answered from one index of these bytes.
    assert_eq!(
        std::fs::read_to_string(directory.path().join("index-requests")).unwrap(),
        "x"
    );

    let sha = entry["site"]["source_sha256"].clone();
    let removed =
        action(json!({"action":"remove","source_sha256":sha,"anchor_offset":anchors[0]})).await;
    assert_eq!(
        set(
            assert_contract_response(removed, "post", "/api/js-invocation-sites/actions", 200)
                .await
        )["set"]["count"],
        256
    );
    let missing =
        action(json!({"action":"remove","source_sha256":sha,"anchor_offset":anchors[0]})).await;
    assert_contract_response(missing, "post", "/api/js-invocation-sites/actions", 404).await;
    let unconfirmed = action(json!({"action":"clear"})).await;
    assert_contract_response(unconfirmed, "post", "/api/js-invocation-sites/actions", 400).await;
    let cleared = set(assert_contract_response(
        action(json!({"action":"clear","confirm":true})).await,
        "post",
        "/api/js-invocation-sites/actions",
        200,
    )
    .await);
    assert_eq!(
        (
            cleared["cleared"].as_u64(),
            cleared["set"]["count"].as_u64()
        ),
        (Some(256), Some(0))
    );
    assert!(!store.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn js_invocation_site_set_reports_the_session_and_stale_script_versions() {
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let saved_source = "window.hsw=function(aGh){return aGh};";
    let anchor = saved_source.find("(aGh").unwrap();
    let site = |artifact: &str| {
        let raw = saved_source.as_bytes();
        let units = saved_source
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>();
        format!(
            r#"{{"anchor_offset":{anchor},"artifact_id":"{artifact}","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}"#,
            hex::encode(Sha256::digest(raw)),
            units.len() / 2,
            hex::encode(Sha256::digest(&units))
        )
    };
    let file = format!(r#"{{"sites":[{}],"version":1}}"#, site("3"));
    std::fs::write(&store, &file).unwrap();
    std::fs::write(
        directory.path().join("js-invocation-sites-v1.labels.json"),
        json!({"version":1,"sites":[{"anchor_offset":anchor,"label":"window.hsw",
            "session_id":"2","source_sha256":serde_json::from_str::<Value>(&site("3")).unwrap()["source_sha256"],
            "source_url":"https://example.test/source.js"}]})
        .to_string(),
    )
    .unwrap();
    let armed = directory.path().join("armed.json");
    std::fs::write(&armed, &file).unwrap();
    for (state, digests, expected, expected_digests) in [
        (None, true, "armed", true),
        (
            Some("browser_unsupported"),
            true,
            "browser_unsupported",
            false,
        ),
    ] {
        let mut args = vec![
            "--js-invocation-site-store".to_owned(),
            store.display().to_string(),
            "--js-invocation-session-sites".into(),
            armed.display().to_string(),
        ];
        if let Some(state) = state {
            args.extend(["--js-invocation-session-state".into(), state.into()]);
        }
        if digests {
            args.push("--js-invocation-session-digests".into());
        }
        let server = Server::start_with_args(&args).await;
        // This session retained a newer version of the saved script's URL.
        put_source_facts_artifact(
            &server,
            b"window.hsw=function(aGh,v2){return aGh};",
            "javascript",
        );
        let list: Value = serde_json::from_slice(
            &assert_contract_response(
                server.get("/api/js-invocation-sites").await,
                "get",
                "/api/js-invocation-sites",
                200,
            )
            .await,
        )
        .unwrap();
        assert_eq!(list["session"]["state"], expected);
        assert_eq!(list["session"]["digests"], expected_digests);
        assert_eq!(list["session"]["count"], 1);
        assert_eq!(list["session"]["sites"][0]["label"], "window.hsw");
        let retained = &list["sites"][0]["retained"];
        assert_eq!(retained["state"], "other_version", "{list}");
        assert_eq!(retained["other_version_artifact_id"], "7");
    }
    // A site file the browser would refuse is reported, not silently used.
    std::fs::write(&store, "{\"sites\":[],\"version\":1}").unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
    ])
    .await;
    assert_contract_response(
        server.get("/api/js-invocation-sites").await,
        "get",
        "/api/js-invocation-sites",
        500,
    )
    .await;
}

#[tokio::test]
#[ignore = "requires REB_SOURCE_FACTS_TEST_WORKER pointing to the built Rust worker"]
async fn js_invocation_sites_real_worker_resolves_names_and_positions() {
    let worker =
        std::env::var("REB_SOURCE_FACTS_TEST_WORKER").expect("Set the built Rust worker path");
    assert!(Path::new(&worker).is_file(), "Build the Rust worker first");
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let server = Server::start_with_args(&[
        "--deobfuscator".into(),
        worker,
        "--js-invocation-site-store".into(),
        store.display().to_string(),
    ])
    .await;
    // Decoys in a string, a template and a comment never match the name.
    let source = "\u{feff}var s='window.hsw=function(a){}';`window.hsw=function(b){}`;/* window.hsw=function(c){} */\n\
                  (function(){window.hsw=function(aGh,jR,qN){if(0===aGh)return Mk().then(function(){return awb(jR)});return x=>x}})();\n\
                  o.dup=function(d){};if(z){o.dup=function(e){}}";
    let bytes = source.as_bytes();
    put_source_facts_artifact(&server, bytes, "javascript");
    let resolve = |query: String| {
        let server = &server;
        async move {
            let response = server
                .get(&format!(
                    "/api/js-invocation-sites/resolve?session_id=11&artifact_id=7&{query}"
                ))
                .await;
            serde_json::from_slice::<Value>(
                &assert_contract_response(response, "get", "/api/js-invocation-sites/resolve", 200)
                    .await,
            )
            .unwrap()
        }
    };
    let anchor = source.find("(aGh").unwrap();
    for name in ["window.hsw", "hsw", "self.hsw", "globalThis.hsw"] {
        let named = resolve(format!("name={name}")).await;
        assert_eq!(named["status"], "resolved", "{name}: {named}");
        assert_eq!(named["function"]["byte_offset"], anchor);
        assert_eq!(named["function"]["line"], 2);
    }
    let named = resolve("name=window.hsw".into()).await;
    // The site equals what the Python tool writes for the same bytes and `(`.
    let path = directory.path().join("glue.js");
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/native-js-invocation-site.py"))
        .arg(format!("{}:7:{anchor}", path.display()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(r#"{{"sites":[{}],"version":1}}"#, named["site"])
    );
    let several = resolve("name=o.dup".into()).await;
    assert_eq!(
        (several["status"].as_str(), several["reason"].as_str()),
        (Some("refused"), Some("ambiguous"))
    );
    assert_eq!(several["candidate_count"], 2);
    assert!(
        several["candidates"][1]["context"]
            .as_str()
            .unwrap()
            .contains("o.dup=function(e)")
    );
    let none = resolve("name=window.dup".into()).await;
    assert_eq!(none["reason"], "no_match");
    assert_eq!(
        (
            none["candidate_relation"].as_str(),
            none["candidate_count"].as_u64()
        ),
        (Some("same_final_name"), Some(2))
    );
    let inner = resolve(format!("byte_offset={}", source.find("awb").unwrap())).await;
    assert_eq!(
        inner["function"]["byte_offset"],
        source.find("(){return awb").unwrap()
    );
    let head = resolve(format!(
        "byte_offset={}",
        source.find("window.hsw=function(aGh").unwrap()
    ))
    .await;
    assert_eq!(head["function"]["byte_offset"], anchor);
    let arrow = resolve(format!("byte_offset={}", source.find("x=>x").unwrap())).await;
    assert_eq!(arrow["reason"], "unsupported_function");
    assert!(
        arrow["message"]
            .as_str()
            .unwrap()
            .contains("bare parameter")
    );
    let top = resolve(format!("byte_offset={}", source.find("var s").unwrap())).await;
    assert_eq!(top["reason"], "no_function");
    let added: Value = serde_json::from_slice(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"add","session_id":"11","artifact_id":"7","name":"window.hsw"}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(added["added"], true);
    assert_eq!(
        std::fs::read_to_string(&store).unwrap(),
        format!(r#"{{"sites":[{}],"version":1}}"#, named["site"])
    );
}
