// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

//! Compiled script text keeps each lone surrogate as its own three-byte
//! sequence (protocol/native-compiled-scripts-v3.md), which is not valid
//! UTF-8. Every reader of such an artifact shows U+FFFD for it and says so,
//! never changing the stored bytes or their digest.
use crate::support::source_facts::{
    put_source_facts_artifact, source_facts_document, source_facts_worker,
};
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};

/// The script V8 compiled: `var s = '\ud800'; // find me`.
const STORED: &[u8] = b"var s = '\xED\xA0\x80'; // find me\n";
/// What a reader shows: the same length, one U+FFFD for the surrogate.
const SHOWN: &str = "var s = '\u{FFFD}'; // find me\n";

async fn read(server: &Server, template: &str, path: &str) -> Value {
    let bytes = assert_contract_response(server.get(path).await, "get", template, 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn text_pages_and_search_show_a_replacement_and_say_so() {
    let server = Server::start().await;
    put_source_facts_artifact(&server, STORED, "javascript");
    assert_eq!(SHOWN.len(), STORED.len());

    let text = "/api/artifacts/{artifact_id}/text";
    let page = read(&server, text, "/api/artifacts/7/text").await;
    assert_eq!(page["text"], SHOWN);
    assert_eq!(page["lone_surrogates"], 1);
    assert_eq!(page["replacements"], 0, "a surrogate is not damage");
    assert_eq!(page["length"], STORED.len());
    assert_eq!(page["complete"], true);
    assert!(
        page["lone_surrogates_note"]
            .as_str()
            .is_some_and(|note| note.contains("U+FFFD") && note.contains("retained bytes"))
    );
    // The stored bytes are exact: hex shows the surrogate's own three bytes.
    let hexed = read(&server, text, "/api/artifacts/7/text?encoding=hex").await;
    assert_eq!(hexed["text"], hex::encode(STORED));
    assert_eq!(hexed["lone_surrogates"], 0);
    assert!(hexed.get("lone_surrogates_note").is_none());
    // A page that ends inside the three bytes waits for them, then goes on.
    let cut = read(&server, text, "/api/artifacts/7/text?length=10").await;
    assert_eq!(cut["text"], "var s = '\u{FFFD}");
    assert_eq!(cut["next_offset"], 12);
    assert_eq!(cut["lone_surrogates"], 1);
    let rest = read(&server, text, "/api/artifacts/7/text?offset=12").await;
    assert_eq!(rest["text"], "'; // find me\n");
    assert_eq!(rest["lone_surrogates"], 0);
    assert!(rest.get("lone_surrogates_note").is_none());
    // Content reads keep the bytes whole, so a client can rebuild the text.
    let response = server.get("/api/artifacts/7/content").await;
    let bytes =
        assert_contract_response(response, "get", "/api/artifacts/{artifact_id}/content", 200)
            .await;
    assert_eq!(bytes, STORED);

    let search = "/api/artifacts/search";
    let found = read(&server, search, "/api/artifacts/search?q=%EF%BF%BD").await;
    assert_eq!(found["total_matches"], 1, "a surrogate matches U+FFFD");
    let row = &found["matches"][0];
    assert_eq!(
        (row["byte_offset"].as_u64(), row["byte_length"].as_u64()),
        (Some(9), Some(3))
    );
    assert_eq!(
        (row["column"].as_u64(), row["utf16_length"].as_u64()),
        (Some(10), Some(1))
    );
    assert_eq!(row["match"], "\u{FFFD}");
    assert_eq!(row["before"], "var s = '");
    assert_eq!(row["after"], "'; // find me");
    assert_eq!(found["files"][0]["lone_surrogates"], 1);
    assert_eq!(found["files"][0]["valid_utf8"], false);
    let coverage = &found["coverage"];
    assert_eq!(coverage["with_lone_surrogates_count"], 1);
    assert_eq!(coverage["with_lone_surrogates"], json!(["7"]));
    assert_eq!(coverage["not_valid_utf8_count"], 1);
    assert!(
        coverage["lone_surrogates_note"]
            .as_str()
            .is_some_and(|note| note.contains("U+FFFD"))
    );
    // Text after the surrogate is found at its stored byte offset.
    let after = read(&server, search, "/api/artifacts/search?q=find").await;
    assert_eq!(after["matches"][0]["byte_offset"], 18);
    assert_eq!(after["matches"][0]["utf16_column"], 17);
    assert!(after["coverage"].get("lone_surrogates_note").is_some());
    // Other damage is still only counted as not valid UTF-8.
    let plain = Server::start().await;
    put_source_facts_artifact(&plain, b"var s = 1; // find me\n", "javascript");
    let none = read(&plain, search, "/api/artifacts/search?q=find").await;
    assert_eq!(none["files"][0]["lone_surrogates"], 0);
    assert_eq!(none["coverage"]["with_lone_surrogates_count"], 0);
    assert!(none["coverage"].get("lone_surrogates_note").is_none());
}

#[tokio::test]
async fn source_format_shows_the_replacement_and_names_the_count() {
    let server = Server::start().await;
    let artifact = put_source_facts_artifact(&server, STORED, "javascript");
    let route = "/api/source-format";
    let result = read(
        &server,
        route,
        "/api/source-format?session_id=11&artifact_id=7",
    )
    .await;
    assert_eq!(result["status"], "formatted");
    assert!(result["text"].as_str().unwrap().contains('\u{FFFD}'));
    assert_eq!(result["lone_surrogates"], 1);
    assert!(
        result["lone_surrogates_note"]
            .as_str()
            .is_some_and(|note| note.contains("U+FFFD"))
    );
    // The identity is the stored artifact's, digest and size included.
    assert_eq!(result["source"]["sha256"], artifact["sha256"]);
    assert_eq!(result["source"]["byte_size"], STORED.len());
    // Anchors count UTF-16 units, one for the surrogate as for its display.
    let plain = Server::start().await;
    put_source_facts_artifact(&plain, SHOWN.as_bytes(), "javascript");
    let shown = read(
        &plain,
        route,
        "/api/source-format?session_id=11&artifact_id=7",
    )
    .await;
    assert_eq!(shown["text"], result["text"]);
    assert_eq!(shown["anchors"], result["anchors"]);
    assert!(shown.get("lone_surrogates").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn source_facts_and_the_artifact_map_read_the_text_and_say_so() {
    let directory = tempfile::tempdir().unwrap();
    let response = directory.path().join("response.json");
    let worker = source_facts_worker(
        directory.path(),
        &format!("/bin/cat '{}'", response.display()),
    );
    let server =
        Server::start_with_args(&["--deobfuscator".into(), worker.display().to_string()]).await;
    put_source_facts_artifact(&server, STORED, "javascript");
    // The worker is given the shown text, so its ranges are byte ranges of the
    // stored text too.
    std::fs::write(&response, source_facts_document(SHOWN).to_string()).unwrap();
    let facts = read(
        &server,
        "/api/source-facts",
        "/api/source-facts?session_id=11&artifact_id=7",
    )
    .await;
    assert_eq!(facts["source_bytes"], STORED.len());
    assert_eq!(facts["lone_surrogates"], 1);
    assert!(facts["lone_surrogates_note"].as_str().is_some());
    let rows = read(
        &server,
        "/api/source-facts/rows",
        "/api/source-facts/rows?session_id=11&artifact_id=7&table=bindings",
    )
    .await;
    assert_eq!(rows["lone_surrogates"], 1);
    let map = read(
        &server,
        "/api/artifact-map",
        "/api/artifact-map?artifact_id=7",
    )
    .await;
    assert_eq!(
        map["facts"]["source"], "javascript_lexer",
        "the text is lexed, not left unclassified"
    );
}
