//! Routes, operations and CLI options retired with the CDP Traffic ledger
//! stay gone.
use crate::support::Server;
use serde_json::Value;
use std::process::Command;

// The CDP Traffic ledger behind these reads is gone, and native network
// records keep no bodies to rebuild it. They are not routes or operations.
#[tokio::test]
async fn retired_network_catalog_and_request_routes_are_absent() {
    let server = Server::start_with_helper_canaries(true).await;
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    for (path, id) in [
        ("/api/network/catalog", "get_api_observation_catalog"),
        ("/api/network/request", "get_network_request"),
    ] {
        assert!(spec["paths"].get(path).is_none(), "{path}");
        assert!(!spec.to_string().contains(id), "{id}");
        assert_eq!(server.get(path).await.status(), 404, "{path}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let listing = String::from_utf8(output.stdout).unwrap();
    assert!(!listing.contains("get_api_observation_catalog"));
    assert!(!listing.contains("get_network_request"));
    let deobfuscation = &spec["paths"]["/api/deobfuscation"]["get"];
    assert!(
        deobfuscation["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|parameter| parameter["name"] != "script_id")
    );
    let response = server.get("/api/deobfuscation?script_id=1").await;
    assert_eq!(response.status(), 400, "live script input is gone");
}

#[tokio::test]
async fn retired_cdp_routes_are_gone_for_every_method_and_subpath() {
    let server = Server::start_with_helper_canaries(true).await;
    for path in [
        "/api/debugger",
        "/api/debugger/actions",
        "/api/debugger/source?script_id=1",
        "/api/debugger/unknown",
    ] {
        for method in [
            reqwest::Method::GET,
            reqwest::Method::POST,
            reqwest::Method::PUT,
        ] {
            let response = server
                .client
                .request(method, format!("{}{path}", server.url))
                .body("{\"action\":\"pause\"}")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 410);
            let value: Value = response.json().await.unwrap();
            assert_eq!(value["code"], "debugger_unavailable");
        }
    }
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[test]
fn retired_cdp_cli_options_are_rejected() {
    for flag in [
        "--devtools-active-port",
        "--debugger-transport",
        "--capture-network-content",
        "--capture-target-limit",
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"))
            .arg(flag)
            .arg("unused")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{flag}");
    }
}
