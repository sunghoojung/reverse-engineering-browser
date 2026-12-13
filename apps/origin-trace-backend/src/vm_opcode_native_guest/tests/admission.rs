//! Which native guest samples are admitted: value binding, recipe versions,
//! envelope and adapter rejection, parent dispatch, encoder limits, module
//! decoding, and instance and capture caps.
use super::*;

#[test]
fn native_guest_values_are_bound_and_fail_closed() {
    let f = Fixture::new();
    let rows = f.read();
    assert_eq!(rows.count, 1);
    assert_eq!(rows.rows[0]["instruction_pointer"], 1);
    assert_eq!(rows.rows[0]["opcode"], 5);
    assert_eq!(rows.rows[0]["is_default"], true);
    assert_eq!(rows.rows[0]["interpretation"], "explicit-adapter");
    for offset in [4, 8, 16, 24, 32, 40, 48, 56, 64, 72, 76, 80, 88, 92, 96] {
        let mut f = Fixture::new();
        mutate(&mut f.events[1], |p| p[offset] ^= 1);
        assert_eq!(f.read().count, 0, "offset {offset}");
    }
    for key in ["session_id", "navigation_id", "frame_id", "parent_event_id"] {
        let mut f = Fixture::new();
        f.events[1][key] = json!("99");
        assert_eq!(f.read().count, 0, "{key}");
    }
    for key in ["process_id", "thread_id"] {
        let mut f = Fixture::new();
        f.events[1][key] = json!(99);
        assert_eq!(f.read().count, 0, "{key}");
    }
    let mut f = Fixture::new();
    f.events.remove(0);
    assert_eq!(f.read().count, 0);
}
/// The fixture's v1 recipe as site 0 of a version 2 recipe whose site 1
/// is another dispatcher function at another offset.
fn two_sites(hash: &Value) -> Value {
    let mut site = recipe(hash);
    let map = site.as_object_mut().unwrap();
    for key in ["version", "sample_limit", "module_sha256"] {
        map.remove(key);
    }
    let mut second = site.clone();
    second["function_index"] = json!(3);
    second["dispatch_module_offset"] = json!(99);
    json!({"version":2,"sample_limit":16,"module_sha256":hash,"sites":[site,second]})
}
/// Rewrites the marker as version 3, naming `site`.
fn name_site(f: &mut Fixture, site: u32) {
    mutate(&mut f.events[0], |p| {
        p[0] = 3;
        put32(p, 80, site);
    });
}
#[test]
fn native_guest_version_two_recipe_names_each_site() {
    // Only a marker naming the sampled dispatcher's own site is admitted.
    let mut f = Fixture::new();
    f.set_recipe(two_sites(&f.module["sha256"].clone()));
    name_site(&mut f, 0);
    let rows = f.read();
    assert_eq!(rows.count, 1);
    assert_eq!(rows.rows[0]["host_import_call_offsets"], json!([]));
    name_site(&mut f, 1);
    assert_eq!(f.read().count, 0, "marker names the other site");
    name_site(&mut f, 8);
    assert_eq!(f.read().count, 0, "ninth site");
    // A version 2 marker reserved the site bytes.
    let mut f = Fixture::new();
    f.set_recipe(two_sites(&f.module["sha256"].clone()));
    mutate(&mut f.events[0], |p| {
        p[0] = 2;
        put32(p, 80, 1);
    });
    assert_eq!(f.read().count, 0);
    // Malformed version 2 recipes are refused.
    let hash = Fixture::new().module["sha256"].clone();
    let site = two_sites(&hash)["sites"][0].clone();
    let with = |sites: Vec<Value>| json!({"version":2,"sample_limit":16,"module_sha256":hash,"sites":sites});
    let numbered = |n: u32| {
        let mut s = site.clone();
        s["function_index"] = json!(n);
        s
    };
    let mut per_site = site.clone();
    per_site["sample_limit"] = json!(16);
    let mut over = with(vec![site.clone()]);
    over["sample_limit"] = json!(SAMPLE_LIMIT_MAX + 1);
    let mut mixed = with(vec![site.clone()]);
    mixed["function_index"] = json!(0);
    // Each marker names the site that would otherwise match the sample.
    for (label, r, marker) in [
        ("no site", with(vec![]), 0),
        ("nine sites", with((0..9).map(numbered).collect()), 0),
        ("duplicate", with(vec![site.clone(), site.clone()]), 0),
        ("out of order", with(vec![numbered(3), site.clone()]), 1),
        ("per-site budget", with(vec![per_site]), 0),
        ("budget", over, 0),
        ("version 1 keys", mixed, 0),
    ] {
        let mut f = Fixture::new();
        f.set_recipe(r);
        name_site(&mut f, marker);
        assert_eq!(f.read().count, 0, "{label}");
    }
    // A one-site version 2 recipe reads exactly like its version 1 form.
    let mut f = Fixture::new();
    f.set_recipe(with(vec![site]));
    name_site(&mut f, 0);
    let rows = f.read();
    assert_eq!(rows.count, 1);
    assert_eq!(rows.rows[0]["opcode"], 5);
}
#[test]
fn native_guest_envelope_and_adapter_rejections() {
    for key in [
        "payload_size",
        "payload_encoding",
        "flags",
        "payload_truncated",
        "monotonic_time_ns",
    ] {
        let mut f = Fixture::new();
        f.events[1].as_object_mut().unwrap().remove(key);
        assert_eq!(f.read().count, 0, "missing {key}");
    }
    for offset in [0, 2] {
        let mut f = Fixture::new();
        mutate(&mut f.events[1], |p| p[offset] ^= 1);
        assert_eq!(f.read().count, 0);
    }
    let mut f = Fixture::new();
    mutate(&mut f.events[0], |p| p[72] = 1);
    assert_eq!(f.read().count, 0);
    for (path, value) in [
        ("/version", json!(2)),
        ("/sample_limit", json!(0)),
        ("/sample_limit", json!(SAMPLE_LIMIT_MAX + 1)),
        ("/pc/local_index", json!(999)),
        ("/pc/value_type", json!("i64")),
        ("/pc/adjustment", json!("-0")),
        ("/opcode/width", json!(3)),
        ("/opcode/endian", json!("native")),
        ("/bytecode/memory_index", json!(1)),
        ("/import_call_offsets", json!([47])),
        ("/module_sha256", json!("0".repeat(64))),
    ] {
        let mut f = Fixture::new();
        let mut r = recipe(&f.module["sha256"]);
        *r.pointer_mut(path).unwrap() = value;
        f.set_recipe(r);
        assert_eq!(f.read().count, 0, "{path}");
    }
    for index in [0, 1] {
        let mut f = Fixture::new();
        f.aux[index]["execution_context_id"] = json!("99");
        assert_eq!(f.read().count, 0, "cross-context child {index}");
    }
    let mut f = Fixture::new();
    f.module["execution_context_id"] = json!("0");
    assert_eq!(f.read().count, 0);
    let mut f = Fixture::new();
    f.aux.push(f.aux[1].clone());
    assert_eq!(f.read().count, 0);
    let f = Fixture::new();
    fs::write(
        f.root
            .path()
            .join(f.aux[1]["content_path"].as_str().unwrap()),
        [0, 0],
    )
    .unwrap();
    assert_eq!(f.read().count, 0);
}
#[test]
fn native_guest_invocation_version_2_names_a_prior_parent_dispatch() {
    let mut f = Fixture::new();
    mutate(&mut f.events[0], |p| {
        p[0] = 2;
        p[64] = 5;
    });
    let rows = f.read();
    assert_eq!(rows.count, 1);
    assert_eq!(rows.rows[0]["parent_invocation_id"], "5");
    // Bytes past the parent dispatch stay reserved, version 1 reserved the
    // dispatch itself, and a dispatch must precede its marker (sequence 1).
    for (version, offset) in [(2, 80), (2, 72), (1, 72), (3, 127)] {
        let mut f = Fixture::new();
        mutate(&mut f.events[0], |p| {
            p[0] = version;
            p[64] = 5;
            p[offset] = 1;
        });
        assert_eq!(f.read().count, 0, "version {version} offset {offset}");
    }
    // Marker 9 may name dispatch 3 of parent 5, but never without a parent.
    for parent in [5, 0] {
        let mut f = Fixture::new();
        f.events[0]["sequence_number"] = json!("9");
        f.events[1]["parent_event_id"] = json!("9");
        f.events[1]["sequence_number"] = json!("10");
        f.aux[0]["creator_event_id"] = json!("9");
        f.aux[1]["creator_event_id"] = json!("10");
        mutate(&mut f.events[0], |p| {
            p[0] = 2;
            p[64] = parent;
            p[72] = 3;
        });
        assert_eq!(f.read().count, u64::from(parent != 0), "parent {parent}");
    }
}
#[test]
fn native_guest_large_module_keeps_exact_site_samples() {
    let (bytes, site) = crate::vm_opcode::native_wasm::tests::padded_module(1_000_001);
    let f = Fixture::with_module(bytes, 0, site);
    let rows = f.read();
    assert_eq!((rows.count, rows.invalid), (1, 0));
    assert_eq!(rows.rows[0]["module_byte_offset"], site);
}
#[test]
fn native_guest_import_offsets_strictly_increase_over_real_calls() {
    // Two `call 0` instructions to an imported function at 41 and 43.
    let mut bytes = wasm();
    bytes[24] += 4;
    bytes[26] += 4;
    bytes.splice(32..32, [0x10, 0, 0x10, 0]);
    bytes.splice(14..14, [2, 7, 1, 1, b'h', 1, b'f', 0, 0]);
    for (offsets, accepted) in [
        (json!([]), true),
        (json!([41, 43]), true),
        (json!([43, 41]), false),
        (json!([41, 41]), false),
        (json!([41, 42]), false),
        (json!([7]), false),
    ] {
        let mut f = Fixture::with_module(bytes.clone(), 1, 60);
        let mut r = recipe(&f.module["sha256"]);
        r["function_index"] = json!(1);
        r["dispatch_module_offset"] = json!(60);
        r["import_call_offsets"] = offsets.clone();
        f.set_recipe(r);
        assert_eq!(f.read().count, u64::from(accepted), "{offsets}");
    }
}
#[test]
fn native_guest_limits_match_the_native_encoder() {
    let header = include_str!(
        "../../../../../browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_wasm_guest.h"
    );
    assert!(header.contains(&format!("kNativeGuestAdapterLimit = {MAX_ADAPTER_BYTES};")));
    assert!(header.contains(&format!(
        "kNativeGuestSnapshotLimit = {MAX_SNAPSHOT_BYTES};"
    )));
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/native-wasm-guest-adapter-v1.schema.json"
    ))
    .unwrap();
    assert!(
        schema["description"]
            .as_str()
            .unwrap()
            .contains(&format!("at most {MAX_ADAPTER_BYTES} UTF-8 bytes"))
    );
    // The version 2 schema states the same site bound and shared budget,
    // and accepts a recipe this reader admits.
    assert!(header.contains(&format!("kNativeGuestSiteLimit = {MAX_SITES};")));
    let v2: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/native-wasm-guest-adapter-v2.schema.json"
    ))
    .unwrap();
    assert_eq!(v2["properties"]["sites"]["maxItems"], MAX_SITES);
    assert_eq!(
        v2["properties"]["sample_limit"]["maximum"],
        SAMPLE_LIMIT_MAX
    );
    assert!(
        v2["$defs"]["site"]["properties"]
            .get("sample_limit")
            .is_none()
    );
    let validator = jsonschema::validator_for(&v2).unwrap();
    let hash = Fixture::new().module["sha256"].clone();
    let mut shared = two_sites(&hash);
    assert!(validator.is_valid(&shared));
    let site = shared["sites"][0].clone();
    shared["sites"] = json!(vec![site; MAX_SITES + 1]);
    assert!(!validator.is_valid(&shared));
    // An oversized adapter is refused before it is parsed.
    let mut f = Fixture::new();
    let mut encoded = crate::vm::canonical(&recipe(&f.module["sha256"])).unwrap();
    encoded.resize(MAX_ADAPTER_BYTES + 1, b' ');
    f.aux[0] = artifact(f.root.path(), 2, "wasm_guest_adapter", &encoded, 1, 1);
    assert!(evidence::content(f.root.path(), &f.aux[0], MAX_ADAPTER_BYTES).is_err());
    assert_eq!(f.read().count, 0);
}
#[test]
fn native_guest_undecodable_module_is_counted_not_dropped() {
    let f = Fixture::new();
    let rows = collect(f.root.path(), &f.module, &f.bytes, None, &f.aux, &f.events);
    assert_eq!((rows.count, rows.invalid, rows.undecodable), (0, 0, 1));
}
#[test]
fn native_guest_instance_invocation_and_snapshot_lifecycle() {
    let mut f = Fixture::new();
    let mut inv = f.events[0].clone();
    let mut sample = f.events[1].clone();
    inv["sequence_number"] = json!("3");
    inv["monotonic_time_ns"] = json!("3");
    sample["sequence_number"] = json!("4");
    sample["monotonic_time_ns"] = json!("4");
    sample["parent_event_id"] = json!("3");
    mutate(&mut inv, |p| {
        put64(p, 8, 9);
        put64(p, 16, 10);
        put64(p, 64, 8);
    });
    mutate(&mut sample, |p| {
        put64(p, 24, 9);
        put64(p, 32, 10);
        put64(p, 56, 4);
    });
    f.aux.push(artifact(
        f.root.path(),
        4,
        "bytecode_buffer",
        &[99, 5],
        1,
        4,
    ));
    f.events.extend([inv, sample]);
    let rows = f.read();
    assert_eq!(rows.count, 2);
    assert_eq!(rows.rows[0]["instance_id"], "7");
    assert_eq!(rows.rows[1]["instance_id"], "9");
    assert_eq!(rows.rows[1]["parent_invocation_id"], "8");
    let saved = f.aux[0]["creator_event_id"].clone();
    f.aux[0]["creator_event_id"] = json!("99");
    assert_eq!(f.read().count, 0);
    f.aux[0]["creator_event_id"] = saved;
    let saved = f.events[0].clone();
    f.events.remove(0);
    assert_eq!(
        f.read().count,
        0,
        "lost adapter creator cannot rebind to later invocation"
    );
    f.events.insert(0, saved);
    // Reusing another activation's bytecode artifact is not an observation of this dispatch.
    mutate(&mut f.events[3], |p| put64(p, 56, 3));
    assert_eq!(f.read().count, 1);
    // A lost parent never binds to the last surviving invocation.
    f.events[3]["parent_event_id"] = json!("99");
    assert_eq!(f.read().count, 1);
    // Navigation changes invalidate the child even if module bytes and tokens match.
    f.events[3]["parent_event_id"] = json!("3");
    f.events[3]["navigation_id"] = json!("99");
    assert_eq!(f.read().count, 1);
}
#[test]
fn native_guest_noncanonical_recipe_and_capture_caps() {
    let mut f = Fixture::new();
    let mut r = recipe(&f.module["sha256"]);
    r["pc"]["adjustment"] = json!("9223372036854775808");
    f.set_recipe(r);
    assert_eq!(f.read().count, 0);
    let mut f = Fixture::new();
    mutate(&mut f.events[1], |p| put32(p, 20, 16));
    assert_eq!(f.read().count, 0);
    let mut f = Fixture::new();
    let r = recipe(&f.module["sha256"]);
    let mut encoded = crate::vm::canonical(&r).unwrap();
    encoded.push(b' ');
    f.aux[0] = artifact(f.root.path(), 2, "wasm_guest_adapter", &encoded, 1, 1);
    let digest = hex::decode(f.aux[0]["sha256"].as_str().unwrap()).unwrap();
    mutate(&mut f.events[0], |p| p[32..64].copy_from_slice(&digest));
    mutate(&mut f.events[1], |p| p[96..].copy_from_slice(&digest));
    assert_eq!(f.read().count, 0);
    let mut f = Fixture::new();
    let mut r = recipe(&f.module["sha256"]);
    r["unknown"] = json!(true);
    f.set_recipe(r);
    assert_eq!(f.read().count, 0);
}
