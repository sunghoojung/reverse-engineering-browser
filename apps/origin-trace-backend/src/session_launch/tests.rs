//! Option checks and the launcher output and refusal readers.

use super::*;

#[test]
fn options_reject_unsafe_or_incomplete_combinations() {
    let ok = StartOptions::from_json(&json!({"url":"https://example.test/","wasm_dispatch":true}));
    assert!(ok.validate().is_ok());
    for (value, message) in [
        (json!({"url":"file:///etc/passwd"}), "HTTP"),
        (
            json!({"url":"https://user:pw@example.test/"}),
            "credentials",
        ),
        (
            json!({"guest_adapter":"/tmp/a.json","wasm_dispatch":false}),
            "requires wasm_dispatch",
        ),
        (
            json!({"guest_adapter":"a.json","wasm_dispatch":true}),
            "absolute",
        ),
        (json!({"canvas_images":true}), "confirm_sensitive_capture"),
        (json!({"category_mask":0}), "category_mask"),
        (json!({"duration_seconds":59}), "duration_seconds"),
        (
            json!({"duration_seconds":3_155_760_001_u64}),
            "until it is ended",
        ),
        (
            json!({"duration_seconds":u64::from(u32::MAX) + 60}),
            "until it is ended",
        ),
        (json!({"request_content":true}), "confirm_sensitive_capture"),
        (
            json!({"request_content":true,"confirm_sensitive_capture":true,"category_mask":1024}),
            "256 and 1024",
        ),
        (
            json!({"request_stacks":true,"category_mask":256}),
            "request_stacks needs Network and Artifact",
        ),
        (
            json!({"promise_stacks":true,"request_stacks":false}),
            "requires request_stacks",
        ),
        (
            json!({"js_invocation_saved_sites":true,"category_mask":1024}),
            "VM category",
        ),
        (
            json!({"js_invocation_digests":true,"confirm_sensitive_capture":true}),
            "requires js_invocation_sites",
        ),
        (
            json!({"js_invocation_digests":true,"js_invocation_saved_sites":true}),
            "confirm_sensitive_capture",
        ),
        (
            json!({"js_invocation_sites":"/tmp/s.json","js_invocation_saved_sites":true}),
            "not both",
        ),
        (json!({"js_invocation_sites":"s.json"}), "absolute"),
        (
            json!({"wasm_samples_per_function":2,"wasm_dispatch":false,"wasm_call_indirect":false}),
            "require wasm_dispatch",
        ),
        (
            json!({"wasm_samples_per_function":0,"wasm_dispatch":true}),
            "from 1 to 1024",
        ),
        (
            json!({"wasm_every_record":true,"wasm_dispatch":false,"wasm_call_indirect":false}),
            "require wasm_dispatch",
        ),
        (
            json!({"wasm_every_record":true,"wasm_samples_per_indirect_site":2,"wasm_call_indirect":true}),
            "takes no wasm_samples_per_function or wasm_samples_per_indirect_site",
        ),
        (
            json!({"wasm_function_allow":[1,1],"wasm_dispatch":true}),
            "unique",
        ),
        (
            json!({"wasm_function_allow":[16777216],"wasm_dispatch":true}),
            "16777216",
        ),
        (
            json!({"wasm_module_allowlist":["abcd"],"wasm_call_indirect":true}),
            "64-character",
        ),
        (
            json!({"wasm_samples_per_function":2,"wasm_dispatch":true,"category_mask":512}),
            "Artifact category",
        ),
    ] {
        let error = StartOptions::from_json(&value).validate().unwrap_err();
        assert!(error.contains(message), "{value}: {error}");
    }
    let effective = StartOptions::from_json(&json!({"quiet":true})).effective();
    assert!(effective["shields_lists"].is_null(), "off unless named");
    assert_eq!(effective["wasm_dispatch"], true);
    assert!(effective["wasm_samples_per_function"].is_null());
    assert!(effective["wasm_samples_per_indirect_site"].is_null());
    assert_eq!(effective["wasm_function_allow"], json!([]));
    assert_eq!(effective["wasm_function_deny"], json!([]));
    assert_eq!(effective["wasm_module_allowlist"], json!([]));
    assert_eq!(effective["category_mask"], 4095);
    assert_eq!(effective["timeout_seconds"], 180);
    assert!(effective.get("url").is_none());
    // A content session has no budget or media choice to show.
    let bodies = StartOptions::from_json(&json!({
        "request_content":true,"confirm_sensitive_capture":true
    }));
    assert!(bodies.validate().is_ok());
    for removed in [
        "request_content_budget_mib",
        "response_body_budget_mib",
        "response_media",
    ] {
        assert!(bodies.effective().get(removed).is_none(), "{removed}");
    }
    // Every switch an agent can name is shown with the app's default.
    // Content capture defaults on only for a confirmed start.
    for (key, on) in [
        ("wasm_call_indirect", true),
        ("request_stacks", true),
        ("document_start", true),
        ("request_content", false),
        ("canvas_images", false),
        ("js_invocation_saved_sites", false),
        ("js_invocation_digests", false),
        ("browser_internal", false),
        ("extension_traffic", false),
        ("fresh_profile", false),
        ("promise_stacks", false),
        ("native_debugger", false),
    ] {
        assert_eq!(effective[key], on, "{key}");
    }
    // The pausing debugger is on only when a start names it.
    let pausing = StartOptions::from_json(&json!({"native_debugger":true}));
    assert!(pausing.validate().is_ok());
    assert_eq!(pausing.effective()["native_debugger"], true);
    assert!(
        effective.get("duration_seconds").is_none(),
        "a session runs until it is ended"
    );
    let limited = StartOptions::from_json(&json!({"duration_seconds":7200}));
    assert!(limited.validate().is_ok());
    assert_eq!(limited.effective()["duration_seconds"], 7200);
    let confirmed = StartOptions::from_json(
        &json!({"confirm_sensitive_capture":true,"js_invocation_saved_sites":true}),
    );
    assert!(confirmed.validate().is_ok());
    for key in ["request_content", "canvas_images", "js_invocation_digests"] {
        assert_eq!(confirmed.effective()[key], true, "{key}");
    }
    // Digests go with content, and need sites to digest.
    let no_sites = StartOptions::from_json(&json!({"confirm_sensitive_capture":true}));
    assert!(no_sites.validate().is_ok());
    assert_eq!(no_sites.effective()["js_invocation_digests"], false);
    // A mask without a default's categories leaves it off; named
    // switches win over every default.
    let narrow =
        StartOptions::from_json(&json!({"category_mask":256,"confirm_sensitive_capture":true}));
    assert!(narrow.validate().is_ok(), "{:?}", narrow.validate());
    for key in [
        "wasm_dispatch",
        "wasm_call_indirect",
        "request_stacks",
        "request_content",
        "canvas_images",
    ] {
        assert_eq!(narrow.effective()[key], false, "{key}");
    }
    let named = StartOptions::from_json(&json!({"wasm_dispatch":false,"wasm_call_indirect":false,
        "quiet":false,"request_stacks":false,"document_start":false,"request_content":false,
        "canvas_images":false,"confirm_sensitive_capture":true,"js_invocation_saved_sites":true,
        "js_invocation_digests":false}));
    assert!(named.validate().is_ok());
    for key in [
        "wasm_dispatch",
        "wasm_call_indirect",
        "quiet",
        "request_stacks",
        "document_start",
        "request_content",
        "canvas_images",
        "js_invocation_digests",
    ] {
        assert_eq!(named.effective()[key], false, "{key}");
    }
    // A default request is dropped by a Brave without the flag; a named
    // one is strict.
    assert!(StartOptions::from_json(&json!({})).request_stacks_if_supported);
    assert!(!StartOptions::from_json(&json!({"request_stacks":true})).request_stacks_if_supported);
    let named = StartOptions::from_json(&json!({"document_start":true,
        "js_invocation_sites":"/tmp/s.json","js_invocation_digests":true,
        "confirm_sensitive_capture":true}));
    assert!(named.validate().is_ok());
    let effective = named.effective();
    assert_eq!(effective["document_start"], true);
    assert_eq!(effective["js_invocation_sites"], "/tmp/s.json");
    assert_eq!(effective["js_invocation_digests"], true);
    let budget = StartOptions::from_json(&json!({
        "wasm_dispatch": true,
        "wasm_samples_per_function": 2,
        "wasm_function_allow": [1, 2],
        "wasm_module_allowlist": ["AA"],
    }));
    assert!(budget.validate().is_err());
    let digest = "ab".repeat(32);
    let budget = StartOptions::from_json(&json!({
        "wasm_call_indirect": true,
        "wasm_samples_per_indirect_site": 1,
        "wasm_function_deny": [4],
        "wasm_module_allowlist": [digest],
    }));
    assert!(
        budget.validate().is_ok(),
        "{}",
        budget.validate().unwrap_err()
    );
    let effective = budget.effective();
    assert_eq!(effective["wasm_samples_per_indirect_site"], 1);
    assert_eq!(effective["wasm_function_deny"], json!([4]));
    assert_eq!(effective["wasm_module_allowlist"][0], digest);
    assert_eq!(effective["wasm_every_record"], false);
    let every = StartOptions::from_json(&json!({"wasm_dispatch": true, "wasm_every_record": true,
        "wasm_function_deny": [4]}));
    assert!(
        every.validate().is_ok(),
        "{}",
        every.validate().unwrap_err()
    );
    assert_eq!(every.effective()["wasm_every_record"], true);
}

#[test]
fn complete_recording_turns_on_what_it_implies_and_refuses_contradictions() {
    // Off unless a start names it.
    let plain = StartOptions::from_json(&json!({}));
    assert_eq!(plain.effective()["complete_recording"], false);
    assert!(!plain.wasm_every_record);
    // Named with the consent, it turns on request content and request stacks,
    // and its request stacks are strict. It takes no Wasm samples: its
    // stream holds every branch.
    let complete = StartOptions::from_json(
        &json!({"complete_recording":true,"confirm_sensitive_capture":true}),
    );
    assert!(
        complete.validate().is_ok(),
        "{}",
        complete.validate().unwrap_err()
    );
    for key in ["complete_recording", "request_content", "request_stacks"] {
        assert_eq!(complete.effective()[key], true, "{key}");
    }
    for key in ["wasm_dispatch", "wasm_call_indirect", "wasm_every_record"] {
        assert_eq!(complete.effective()[key], false, "{key}");
    }
    assert!(!complete.request_stacks_if_supported);
    // Sampling asked for beside it is taken, and keeps every record.
    for (named, taken) in [
        (
            "wasm_every_record",
            ["wasm_dispatch", "wasm_call_indirect"].as_slice(),
        ),
        ("wasm_dispatch", &["wasm_dispatch"]),
        ("wasm_call_indirect", &["wasm_call_indirect"]),
    ] {
        let mut value = json!({"complete_recording":true,"confirm_sensitive_capture":true});
        value[named] = json!(true);
        let asked = StartOptions::from_json(&value);
        asked.validate().unwrap();
        let ran = asked.effective();
        for key in ["wasm_dispatch", "wasm_call_indirect"] {
            assert_eq!(ran[key], taken.contains(&key), "{named}: {key}");
        }
        assert_eq!(ran["wasm_every_record"], true, "{named}");
    }
    // Named alone it still turns request content on, so the missing consent is
    // the refusal, and it names the mode and the passive-observation rule.
    for (value, message) in [
        (json!({"complete_recording":true}), "passive observation"),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"request_content":false}),
            "cannot start with request_content false",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"request_stacks":false}),
            "cannot start with request_stacks false",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"wasm_dispatch":true,"wasm_every_record":false}),
            "cannot start with wasm_every_record false",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"wasm_samples_per_function":4}),
            "keeps every Wasm record",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"wasm_function_deny":[4]}),
            "keeps every Wasm record",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"wasm_module_allowlist":["a".repeat(64)]}),
            "keeps every Wasm record",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"category_mask":1792}),
            "category_mask must be 4095",
        ),
        (
            json!({"complete_recording":true,"confirm_sensitive_capture":true,"category_mask":1280}),
            "category_mask must be 4095",
        ),
    ] {
        let error = StartOptions::from_json(&value).validate().unwrap_err();
        assert!(error.contains(message), "{value}: {error}");
    }
    // Anything but a true boolean never turns it on.
    for value in [json!(null), json!("true"), json!(1)] {
        let options = StartOptions::from_json(
            &json!({"complete_recording":value,"confirm_sensitive_capture":true}),
        );
        assert!(
            !options.complete_recording && !options.wasm_every_record,
            "{value}"
        );
    }
    // The default request stacks stay droppable by an older Brave; a complete
    // recording never is.
    assert!(StartOptions::from_json(&json!({})).request_stacks_if_supported);
}

#[test]
fn light_recording_keeps_request_content_and_takes_no_wasm_samples() {
    let plain = StartOptions::from_json(&json!({}));
    assert_eq!(plain.effective()["light_recording"], false);
    assert!(plain.wasm_dispatch);
    let light =
        StartOptions::from_json(&json!({"light_recording":true,"confirm_sensitive_capture":true}));
    light.validate().unwrap();
    let ran = light.effective();
    assert_eq!(ran["light_recording"], true);
    assert_eq!(ran["request_content"], true);
    for key in [
        "complete_recording",
        "wasm_dispatch",
        "wasm_call_indirect",
        "wasm_every_record",
    ] {
        assert_eq!(ran[key], false, "{key}");
    }
    for (change, message) in [
        (json!({"complete_recording":true}), "two different"),
        (json!({"request_content":false}), "request_content false"),
        (json!({"wasm_dispatch":true}), "no Wasm samples"),
        (json!({"wasm_call_indirect":true}), "no Wasm samples"),
        (json!({"wasm_function_deny":[4]}), "no Wasm samples"),
        (
            json!({"category_mask":512}),
            "light_recording records every category",
        ),
        (
            json!({"category_mask":1280}),
            "light_recording records every category",
        ),
        (
            json!({"category_mask":1281}),
            "light_recording records every category",
        ),
        (
            json!({"confirm_sensitive_capture":false}),
            "passive observation",
        ),
    ] {
        let mut value = json!({"light_recording":true,"confirm_sensitive_capture":true});
        for (key, new) in change.as_object().unwrap() {
            value[key] = new.clone();
        }
        let error = StartOptions::from_json(&value).validate().unwrap_err();
        assert!(error.contains(message), "{value}: {error}");
    }
    for value in [json!(null), json!("true"), json!(1)] {
        assert!(!StartOptions::from_json(&json!({"light_recording":value})).light_recording);
    }
}

#[test]
fn launcher_refusals_name_the_option_to_change() {
    let cause = "Brave does not define --reb-js-invocation-capture (from REB_NATIVE_JS_INVOCATION_SITES); turn it off with unset REB_NATIVE_JS_INVOCATION_SITES.";
    let named = with_option_names(cause);
    assert!(named.starts_with(cause));
    assert!(named.ends_with(
        "(For this start: REB_NATIVE_JS_INVOCATION_SITES is the option js_invocation_sites or js_invocation_saved_sites.)"
    ));
    // A longer switch that starts with a known one is not mistaken for it.
    assert_eq!(
        with_option_names("REB_NATIVE_WASM_DISPATCH_EXTRA is unknown"),
        "REB_NATIVE_WASM_DISPATCH_EXTRA is unknown"
    );
    assert_eq!(with_option_names("Brave is missing"), "Brave is missing");
    assert!(
        with_option_names("turn it off with REB_COMPLETE_RECORDING=0.").ends_with(
            "(For this start: REB_COMPLETE_RECORDING is the option complete_recording.)"
        )
    );
    assert!(
        with_option_names("turn that capture off with REB_NATIVE_REQUEST_STACKS=0.")
            .ends_with("(For this start: REB_NATIVE_REQUEST_STACKS is the option request_stacks.)")
    );
    assert!(
        with_option_names("or start with a fresh profile (Fresh profile in New Live Session…, or REB_FRESH_PROFILE=1).")
            .ends_with("(For this start: REB_FRESH_PROFILE is the option fresh_profile.)")
    );
}

#[test]
fn launcher_output_names_the_session_or_its_failure() {
    let log = "noise\nOrigin Trace live session 1234\nEvidence store: x\n";
    assert_eq!(ready(log).as_deref(), Some("1234"));
    assert_eq!(ready("Origin Trace live session ../x\n"), None);
    assert_eq!(
        failure("a\nREB_LIVE_SESSION_FAILURE: Brave is missing\n").as_deref(),
        Some("Brave is missing")
    );
    assert_eq!(failure(log), None);
}

#[test]
fn a_launcher_that_says_no_left_out_count_is_not_read_as_zero() {
    let said = |count: &str| {
        dispatch_sites_left_out(&format!(
            "noise\nREB_LIVE_SESSION_JS_DISPATCH_LEFT_OUT: {count}\nOrigin Trace live session 1\n"
        ))
    };
    assert_eq!(said("0"), Some(0));
    assert_eq!(said("12"), Some(12));
    for malformed in ["", "-1", "+1", "two", "1 2", "4294967296"] {
        assert_eq!(said(malformed), None, "{malformed}");
    }
    assert_eq!(
        dispatch_sites_left_out("Origin Trace live session 1\n"),
        None
    );
}

/// An agent names a folder the researcher prepared, never a place of its own.
#[test]
fn filter_lists_are_named_and_never_a_path() {
    for name in ["default", "2026-12", "a.b_c-D", &"x".repeat(64)] {
        let named = StartOptions::from_json(&json!({"shields_lists":name}));
        assert!(named.validate().is_ok(), "{name}: {:?}", named.validate());
        assert_eq!(named.effective()["shields_lists"], name);
    }
    for name in [
        "",
        ".",
        "..",
        "../default",
        "a/b",
        "/tmp/lists",
        "~",
        ".hidden",
        "-lists",
        "two words",
        "d\u{e9}faut",
        "a\0b",
        &"x".repeat(65),
    ] {
        let error = StartOptions::from_json(&json!({"shields_lists":name}))
            .validate()
            .unwrap_err();
        assert!(error.contains("not a path"), "{name}: {error}");
    }
    let local = StartOptions::from_json(&json!({"shields_lists":"default","localhost_only":true}));
    let error = local.validate().unwrap_err();
    assert!(error.contains("localhost_only"), "{error}");
}

/// The named folder is one of the researcher's own, not a link out of the root.
#[cfg(unix)]
#[test]
fn a_named_filter_list_folder_is_a_real_folder_of_the_root() {
    let home = std::env::temp_dir().join(format!("reb-shields-lists-{}", std::process::id()));
    let root = shields_lists_root(&home);
    std::fs::create_dir_all(root.join("default")).unwrap();
    std::fs::write(root.join("file"), "").unwrap();
    std::os::unix::fs::symlink(root.join("default"), root.join("link")).unwrap();
    let found = |name| shields_lists_folder(&home, name);
    assert_eq!(found("default").unwrap(), root.join("default"));
    for name in ["file", "link", "missing"] {
        let error = found(name).unwrap_err();
        assert!(
            error.contains(&format!("shields-lists/{name} is not a folder")),
            "{error}"
        );
    }
    std::fs::remove_dir_all(&home).unwrap();
}
