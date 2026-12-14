//! A live session follows the saved invocation site set in a stable slot
//! table.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[tokio::test]
async fn js_invocation_live_session_follows_the_saved_set_in_a_stable_slot_table() {
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let source = "window.a=function(x){};window.b=function(y){};window.c=function(z){};";
    let units = source
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<u8>>();
    let site = |name: &str| {
        let anchor = source.find(&format!("({name})")).unwrap();
        format!(
            r#"{{"anchor_offset":{anchor},"artifact_id":"3","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}"#,
            hex::encode(Sha256::digest(source.as_bytes())),
            units.len() / 2,
            hex::encode(Sha256::digest(&units))
        )
    };
    let slot = |name: &str, armed: bool| {
        let entry = site(name);
        let at = entry.find(r#""artifact_id""#).unwrap();
        format!(r#"{}"armed":{armed},{}"#, &entry[..at], &entry[at..])
    };
    let v1 = |names: &[&str]| {
        format!(
            r#"{{"sites":[{}],"version":1}}"#,
            names
                .iter()
                .map(|name| site(name))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let v2 = |slots: &[(&str, bool)]| {
        format!(
            r#"{{"sites":[{}],"version":2}}"#,
            slots
                .iter()
                .map(|(name, armed)| slot(name, *armed))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    std::fs::write(&store, v1(&["x", "y"])).unwrap();
    // The launcher's private copy and the generation file Brave polls.
    let armed = directory.path().join("armed.json");
    let generation = directory.path().join("generation");
    std::fs::write(&armed, v1(&["x", "y"])).unwrap();
    std::fs::write(&generation, "0\n").unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
        "--js-invocation-session-generation".into(),
        generation.display().to_string(),
    ])
    .await;
    let list = || async {
        serde_json::from_slice::<Value>(
            &assert_contract_response(
                server.get("/api/js-invocation-sites").await,
                "get",
                "/api/js-invocation-sites",
                200,
            )
            .await,
        )
        .unwrap()
    };
    let published = || {
        (
            std::fs::read_to_string(&armed).unwrap(),
            std::fs::read_to_string(&generation).unwrap(),
        )
    };
    let slots = |set: &Value| {
        set["session"]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slot| slot["armed"].as_bool().unwrap())
            .collect::<Vec<_>>()
    };
    // The saved set equals the startup table, so nothing is published.
    let first = list().await;
    assert_eq!(first["session"]["live"], true);
    assert_eq!(first["session"]["count"], 2);
    assert_eq!(first["session"]["revision"], 0);
    assert!(
        first["next_capture"]
            .as_str()
            .unwrap()
            .starts_with("This capture arms")
    );
    assert_eq!(published(), (v1(&["x", "y"]), "0\n".into()));

    // Removing disarms its slot in place; slot 1 keeps its site.
    let source_sha256 = first["sites"][1]["site"]["source_sha256"].clone();
    let anchor_y = first["sites"][1]["site"]["anchor_offset"].clone();
    let removed = serde_json::from_slice::<Value>(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"remove","source_sha256":source_sha256,"anchor_offset":anchor_y}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(slots(&removed["set"]), [true, false]);
    assert_eq!(removed["set"]["session"]["count"], 1);
    assert_eq!(removed["set"]["sites"][0]["armed_in_capture"], true);
    assert_eq!(
        published(),
        (v2(&[("x", true), ("y", false)]), "1\n".into())
    );

    // Another writer's change reaches the capture at the next listing: a new
    // site takes the next slot and a returning one its old slot.
    std::fs::write(&store, v1(&["z", "y"])).unwrap();
    let revised = list().await;
    assert_eq!(slots(&revised), [false, true, true]);
    assert_eq!(revised["session"]["revision"], 2);
    assert_eq!(
        published(),
        (v2(&[("x", false), ("y", true), ("z", true)]), "2\n".into())
    );
    // An unchanged set publishes nothing.
    list().await;
    assert_eq!(published().1, "2\n");

    // Clearing disarms every slot and keeps them.
    let cleared = serde_json::from_slice::<Value>(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"clear","confirm":true}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(slots(&cleared["set"]), [false, false, false]);
    assert_eq!(cleared["set"]["session"]["count"], 0);
    assert_eq!(
        published(),
        (
            v2(&[("x", false), ("y", false), ("z", false)]),
            "3\n".into()
        )
    );

    // A table that cannot be published is reported, the capture keeps the
    // table it has, and the next listing retries.
    std::fs::remove_file(&generation).unwrap();
    std::fs::create_dir(&generation).unwrap();
    std::fs::write(&store, v1(&["x"])).unwrap();
    let failed = list().await;
    assert!(
        failed["session"]["revision_error"]
            .as_str()
            .unwrap()
            .contains("could not follow"),
        "{failed}"
    );
    assert_eq!(slots(&failed), [false, false, false]);
    assert_eq!(failed["sites"][0]["armed_in_capture"], false);
    std::fs::remove_dir(&generation).unwrap();
    let recovered = list().await;
    assert_eq!(recovered["session"]["revision_error"], Value::Null);
    assert_eq!(slots(&recovered), [true, false, false]);
    assert_eq!(
        published(),
        (v2(&[("x", true), ("y", false), ("z", false)]), "4\n".into())
    );
    drop(server);

    // Without a generation file the capture keeps its startup sites.
    std::fs::write(&armed, v1(&["x"])).unwrap();
    let fixed = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
    ])
    .await;
    std::fs::write(&store, v1(&["y"])).unwrap();
    let kept = serde_json::from_slice::<Value>(
        &assert_contract_response(
            fixed.get("/api/js-invocation-sites").await,
            "get",
            "/api/js-invocation-sites",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(kept["session"]["live"], false);
    assert_eq!(kept["sites"][0]["armed_in_capture"], false);
    assert!(
        kept["next_capture"]
            .as_str()
            .unwrap()
            .starts_with("Tracking starts with the next capture")
    );
    assert_eq!(std::fs::read_to_string(&armed).unwrap(), v1(&["x"]));
}
