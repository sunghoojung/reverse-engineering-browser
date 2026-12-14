//! Tests of native Wasm dispatch and call_indirect rows: exact sites,
//! scope, retention and the C++ producer golden. Module and event builders
//! are shared with the native module and native guest tests.
use super::*;

#[path = "tests/query.rs"]
mod query;

fn module() -> Vec<u8> {
    hex::decode("0061736d010000000104016000000302010005030100010a1d011b01017f0340200041016a210041002d00001a41000e020000000b0b").unwrap()
}
/// Owned handler-table loop: function 1 dispatches table 0, whose slots
/// hold functions 0 and 2. The C++ golden producer names its site.
pub(crate) const INDIRECT_MODULE: &str = r#"(module (memory 1)
      (type $t (func (param i32) (result i32)))
      (table 2 funcref)
      (func $inc (type $t) (i32.add (local.get 0) (i32.const 1)))
      (func (export "run") (param $code i32) (param $len i32) (result i32)
        (local $pc i32) (local $acc i32)
        (block $exit (loop $again
          (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
          (local.set $acc (call_indirect (type $t) (local.get $acc)
            (i32.load8_u (i32.add (local.get $code) (local.get $pc)))))
          (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
          (br $again)))
        (local.get $acc))
      (func $dbl (type $t) (i32.shl (local.get 0) (i32.const 1)))
      (elem (i32.const 0) func $inc $dbl))"#;
const INDIRECT_SITE: u32 = 94;
fn indirect_event(slot: u32, resolution: u32, callee: u32) -> Value {
    let mut bytes = [0u8; 128];
    bytes[..4].copy_from_slice(&[1, 0, 128, 0]);
    for (at, value) in [
        (4, 1),
        (8, INDIRECT_SITE),
        (16, slot),
        (20, callee),
        (24, resolution),
    ] {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut event = event(0);
    event["type"] = json!("wasm_indirect_observation");
    event["payload"] = json!(hex::encode(bytes));
    event
}
#[test]
fn native_wasm_indirect_exact_site_table_and_callee() {
    let bytes = wat::parse_str(INDIRECT_MODULE).unwrap();
    let event = indirect_event(1, 0, 2);
    let scope = artifact(&event);
    let read = |events: &[Value]| collect_indirect(&scope, Module::parse(&bytes).as_mut(), events);
    let output = read(std::slice::from_ref(&event));
    assert_eq!((output.count, output.invalid), (1, 0));
    let row = &output.rows[0];
    assert_eq!(row["instruction"], "call_indirect");
    assert_eq!(
        (row["table_index"].clone(), row["slot"].clone()),
        (json!(0), json!(1))
    );
    assert_eq!(
        (
            row["resolution"].clone(),
            row["callee_function_index"].clone()
        ),
        (json!("resolved"), json!(2))
    );
    let trap = read(&[indirect_event(u32::MAX, 2, 0)]);
    assert_eq!(trap.rows[0]["resolution"], "out-of-bounds");
    assert!(trap.rows[0]["callee_function_index"].is_null());
    // Wrong table, a non-site offset, a callee on a null entry, an unknown
    // resolution, a callee past the function space, the reserved sample index and
    // a reserved byte are each rejected.
    for (offset, value) in [
        (12, 1u32),
        (8, INDIRECT_SITE - 1),
        (24, 1),
        (24, 5),
        (20, 3),
        (28, u32::MAX),
        (32, 1),
    ] {
        let mut bad = event.clone();
        let mut payload = hex::decode(bad["payload"].as_str().unwrap()).unwrap();
        payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        bad["payload"] = json!(hex::encode(payload));
        assert_eq!(read(&[bad]).invalid, 1, "payload offset {offset}");
    }
    for field in ["session_id", "navigation_id", "frame_id"] {
        let mut bad = event.clone();
        bad[field] = json!("2");
        assert_eq!(read(&[bad]).invalid, 1, "{field}");
    }
    let output = collect_indirect(&artifact(&event), None, std::slice::from_ref(&event));
    assert_eq!((output.count, output.undecodable), (0, 1));
}
fn read(artifact: &Value, bytes: &[u8], events: &[Value]) -> Observations {
    collect(artifact, Module::parse(bytes).as_mut(), events)
}
fn leb(mut value: usize, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        out.push(if value == 0 { byte } else { byte | 0x80 });
        if value == 0 {
            break;
        }
    }
}
/// The `module()` fixture with `nops` extra instructions before its loop.
/// Returns the module and the module byte offset of its br_table.
pub(crate) fn padded_module(nops: usize) -> (Vec<u8>, u32) {
    let original = module();
    let mut body = vec![1, 1, 0x7f];
    body.extend(std::iter::repeat_n(0x01, nops));
    body.extend_from_slice(&original[30..]);
    let mut entry = Vec::new();
    leb(body.len(), &mut entry);
    let site_in_entry = entry.len() + 3 + nops + 17;
    entry.extend_from_slice(&body);
    let mut section = vec![1];
    let site_in_section = section.len() + site_in_entry;
    section.extend_from_slice(&entry);
    let mut bytes = original[..23].to_vec();
    bytes.push(0x0a);
    leb(section.len(), &mut bytes);
    let site = bytes.len() + site_in_section;
    bytes.extend_from_slice(&section);
    assert_eq!(bytes[site], 0x0e);
    (bytes, site as u32)
}
fn artifact(event: &Value) -> Value {
    json!({"kind":"wasm","artifact_id":event["artifact_id"],"session_id":event["session_id"],"navigation_id":event["navigation_id"],"frame_id":event["frame_id"]})
}
pub(crate) fn event(selector: u32) -> Value {
    let mut bytes = [0u8; 128];
    bytes[..4].copy_from_slice(&[1, 0, 128, 0]);
    bytes[8..12].copy_from_slice(&47u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&selector.to_le_bytes());
    bytes[16..20].copy_from_slice(&2u32.to_le_bytes());
    json!({"protocol_version":3,"session_id":"1","sequence_number":"1","process_id":1,"thread_id":1,"monotonic_time_ns":"1","navigation_id":"1","frame_id":"1","artifact_id":"1","parent_event_id":"0","flags":0,"payload_size":128,"payload_encoding":"hex","payload_truncated":false,"category":"vm","type":"wasm_dispatch_observation","payload":hex::encode(bytes)})
}
#[test]
fn overflow_identities_are_not_observations() {
    let mut event = event(0);
    let mut bytes = [0u8; 32];
    bytes[0] = 1;
    bytes[2] = 32;
    bytes[4] = 1;
    bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&47u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&2u32.to_le_bytes());
    event["type"] = json!("wasm_dispatch_overflow");
    event["payload_size"] = json!(32);
    event["payload"] = json!(hex::encode(bytes));
    let scope = artifact(&event);
    let output = read(&scope, &module(), std::slice::from_ref(&event));
    assert_eq!((output.count, output.invalid, output.rows.len()), (0, 0, 0));
}
#[test]
fn native_wasm_exact_site_and_scope() {
    let event = event(u32::MAX);
    let artifact = artifact(&event);
    let output = read(&artifact, &module(), std::slice::from_ref(&event));
    assert_eq!(output.count, 1);
    assert_eq!(output.rows[0]["is_default"], true);
    assert_eq!(output.rows[0]["selected_arm"], 2);
    for field in [
        "payload_size",
        "payload_encoding",
        "payload_truncated",
        "protocol_version",
        "thread_id",
        "monotonic_time_ns",
        "parent_event_id",
        "flags",
    ] {
        for value in [None, Some(Value::Null), Some(json!([]))] {
            let mut bad = event.clone();
            if let Some(value) = value {
                bad[field] = value;
            } else {
                bad.as_object_mut().unwrap().remove(field);
            }
            assert_eq!(read(&artifact, &module(), &[bad]).count, 0, "field {field}");
        }
    }
    for field in ["session_id", "navigation_id", "frame_id"] {
        let mut bad = event.clone();
        bad[field] = json!("2");
        assert_eq!(read(&artifact, &module(), &[bad]).count, 0);
    }
    for (offset, value) in [(4, 1u32), (8, 46), (16, 3), (20, u32::MAX), (24, 1)] {
        let mut bad = event.clone();
        let mut bytes = hex::decode(bad["payload"].as_str().unwrap()).unwrap();
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        bad["payload"] = json!(hex::encode(bytes));
        assert_eq!(read(&artifact, &module(), &[bad]).count, 0);
    }
    let mut handlers = vec![
        json!({"source":{"byte_offset":47},"opcode":null,"label":"br_table default","sample_count":0}),
        json!({"source":{"byte_offset":70},"opcode":null,"label":"br_table default","sample_count":0}),
    ];
    output.attach(&mut handlers);
    assert_eq!(handlers[0]["native_wasm_sample_count"], 1);
    assert_eq!(handlers[0]["sample_count"], 0);
    assert!(handlers[1].get("native_wasm_sample_count").is_none());
}
#[test]
fn native_wasm_imported_function_index_and_retention() {
    let original = module();
    let mut bytes = original[..14].to_vec();
    bytes.extend_from_slice(&[2, 7, 1, 1, b'm', 1, b'f', 0, 0]);
    bytes.extend_from_slice(&original[14..]);
    let mut index = Module::parse(&bytes).unwrap();
    assert_eq!(index.function(1).unwrap().br_tables.get(&56), Some(&2));
    assert!(index.function(0).is_none(), "imported function has no body");
    let mut event = event(0);
    let mut payload = hex::decode(event["payload"].as_str().unwrap()).unwrap();
    payload[4..8].copy_from_slice(&1u32.to_le_bytes());
    payload[8..12].copy_from_slice(&56u32.to_le_bytes());
    event["payload"] = json!(hex::encode(&payload));
    let artifact = artifact(&event);
    assert_eq!(
        read(&artifact, &bytes, std::slice::from_ref(&event)).count,
        1
    );
    payload[4..8].copy_from_slice(&0u32.to_le_bytes());
    let mut wrong = event.clone();
    wrong["payload"] = json!(hex::encode(payload));
    assert_eq!(read(&artifact, &bytes, &[wrong]).count, 0);
    let events = (1..=4097)
        .map(|i| {
            let mut event = event.clone();
            event["sequence_number"] = json!(i.to_string());
            event
        })
        .collect::<Vec<_>>();
    let output = read(&artifact, &bytes, &events);
    assert_eq!(output.count, 4097);
    assert_eq!(output.rows.len(), 4096);
}
// Modules are not bounded by an instruction count that silently
// discards every record.
#[test]
fn native_wasm_large_module_keeps_exact_site_observations() {
    let (bytes, site) = padded_module(1_000_001);
    assert_eq!(padded_module(0), (module(), 47));
    let mut event = event(0);
    let mut payload = hex::decode(event["payload"].as_str().unwrap()).unwrap();
    payload[8..12].copy_from_slice(&site.to_le_bytes());
    event["payload"] = json!(hex::encode(&payload));
    let artifact = artifact(&event);
    let output = read(&artifact, &bytes, std::slice::from_ref(&event));
    assert_eq!((output.count, output.invalid), (1, 0));
    payload[8..12].copy_from_slice(&(site - 1).to_le_bytes());
    event["payload"] = json!(hex::encode(&payload));
    let output = read(&artifact, &bytes, std::slice::from_ref(&event));
    assert_eq!(
        (output.count, output.invalid),
        (0, 1),
        "a nop is not a site"
    );
    let output = collect(&artifact, None, std::slice::from_ref(&event));
    assert_eq!(
        (output.count, output.invalid, output.undecodable),
        (0, 0, 1),
        "an undecodable module is reported, not dropped"
    );
}
/// A workspace document whose full observation sits past 16 MiB in its
/// module satisfies both copies of its versioned schema, the standalone one
/// vm_pack checks and the OpenAPI one. The bound is V8's largest module, 1 GiB,
/// as in every decoder; only indexes stay below 16 Mi. The document comes from
/// the product path on a small module, then names the farther site, so the
/// test stays fast; native_wasm_large_module_keeps_exact_site_observations
/// covers decoding past one byte of a large module.
#[test]
fn native_wasm_workspace_schema_accepts_an_offset_past_16_mib() {
    use sha2::{Digest, Sha256};
    let bytes = module();
    let event = event(0);
    let root = tempfile::tempdir().unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    std::fs::create_dir(root.path().join("blobs")).unwrap();
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
    let mut manifest = artifact(&event);
    for (key,value) in json!({"protocol_version":1,"parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"unknown","url":"fixture://native-wasm-offset-bound","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")}).as_object().unwrap() {manifest[key]=value.clone();}
    std::fs::write(root.path().join("manifest.jsonl"), format!("{manifest}\n")).unwrap();
    let events = root.path().join("events.jsonl");
    std::fs::write(&events, format!("{event}\n")).unwrap();
    crate::vm::store(root.path(), &events).unwrap();
    let document: Value = serde_json::from_slice(
        &std::fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        document["workspaces"][0]["native_wasm_observations"][0]["module_byte_offset"],
        47
    );
    let standalone: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let openapi =
        json!({"$ref":"#/components/schemas/VmOpcodeWorkspace","components":spec["components"]});
    let validators =
        [&standalone, &openapi].map(|schema| jsonschema::validator_for(schema).unwrap());
    for (offset, valid) in [
        (16_777_215u32, true),
        (16_777_216, true),
        ((1 << 30) - 1, true),
        (1 << 30, false),
    ] {
        let mut farther = document.clone();
        farther["workspaces"][0]["native_wasm_observations"][0]["module_byte_offset"] =
            json!(offset);
        for validator in &validators {
            let errors = validator
                .iter_errors(&farther)
                .map(|error| error.to_string())
                .collect::<Vec<_>>();
            assert_eq!(errors.is_empty(), valid, "{offset}: {errors:?}");
        }
    }
}
#[test]
fn every_schema_copy_bounds_module_offsets_at_one_gib() {
    // Each module offset in a workspace or an event-query decode, with its
    // count per schema so a renamed field cannot pass by not being found.
    // LiveWasmObservation is the live peer's own contract, bounded at 65535
    // (protocol/live-wasm-instance-v1.md), so it is not walked here.
    fn maxima(schema: &Value, found: &mut Vec<String>) {
        match schema {
            Value::Object(map) => {
                for (key, value) in map {
                    let bound = match key.as_str() {
                        "module_byte_offset" => Some(&value["maximum"]),
                        "host_import_call_offsets" => Some(&value["items"]["maximum"]),
                        _ => None,
                    };
                    if let Some(bound) = bound {
                        assert_eq!(bound, &json!(1_073_741_823), "{key}: {value}");
                        found.push(key.clone());
                    }
                    maxima(value, found);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| maxima(item, found)),
            _ => {}
        }
    }
    let standalone: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let schemas = &spec["components"]["schemas"];
    for (name, schema, offsets) in [
        ("standalone workspace", &standalone, 6),
        ("OpenAPI workspace", &schemas["VmOpcodeWorkspace"], 6),
        (
            "WasmObservationDecode",
            &schemas["WasmObservationDecode"],
            2,
        ),
    ] {
        let mut found = Vec::new();
        maxima(schema, &mut found);
        assert_eq!(found.len(), offsets, "{name}: {found:?}");
    }
}
/// OpenAPI clients read the VmOpcodeWorkspace component; vm_pack and the
/// producer tests read protocol/vm-opcode-workspace-v2.schema.json. The
/// component is a copy of that file and must be the same schema, every
/// keyword, bound, required list and description, with each `$ref` pointing
/// into the component's own `$defs`. The only allowed differences are
/// `$schema` and `$id`, which name the standalone document, and `x-source`,
/// which names the file the component copies. Every other difference is
/// reported by its JSON pointer.
#[test]
fn openapi_workspace_copy_is_the_standalone_schema() {
    const PREFIX: &str = "#/components/schemas/VmOpcodeWorkspace/$defs/";
    fn point_into_component(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, item) in map.iter_mut() {
                    if key == "$ref" {
                        let target = item.as_str().unwrap();
                        let name = target.strip_prefix("#/$defs/").unwrap_or_else(|| {
                            panic!("standalone $ref outside its own $defs: {target}")
                        });
                        *item = json!(format!("{PREFIX}{name}"));
                    } else {
                        point_into_component(item);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(point_into_component),
            _ => {}
        }
    }
    fn differences(expected: &Value, copy: &Value, at: String, found: &mut Vec<String>) {
        match (expected, copy) {
            (Value::Object(left), Value::Object(right)) => {
                for key in left
                    .keys()
                    .chain(right.keys().filter(|k| !left.contains_key(*k)))
                {
                    let here = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                    match (left.get(key), right.get(key)) {
                        (Some(l), Some(r)) => differences(l, r, here, found),
                        (Some(_), None) => {
                            found.push(format!("{here}: only in the standalone schema"))
                        }
                        _ => found.push(format!("{here}: only in the OpenAPI copy")),
                    }
                }
            }
            (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
                for (index, (l, r)) in left.iter().zip(right).enumerate() {
                    differences(l, r, format!("{at}/{index}"), found);
                }
            }
            _ if expected != copy => {
                found.push(format!("{at}: standalone {expected}, OpenAPI {copy}"))
            }
            _ => {}
        }
    }
    let mut expected: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let copy = &spec["components"]["schemas"]["VmOpcodeWorkspace"];
    let object = expected.as_object_mut().unwrap();
    assert!(object.remove("$schema").is_some() && object.remove("$id").is_some());
    object.insert(
        "x-source".to_owned(),
        json!("protocol/vm-opcode-workspace-v2.schema.json"),
    );
    point_into_component(&mut expected);
    let mut found = Vec::new();
    differences(&expected, copy, String::new(), &mut found);
    assert!(
        found.is_empty(),
        "protocol/openapi.json VmOpcodeWorkspace is not a copy of protocol/vm-opcode-workspace-v2.schema.json:\n{}",
        found.join("\n")
    );
}
#[test]
fn native_wasm_direct_caller_names_the_calling_function() {
    let bytes = wat::parse_str(
        r#"(module
                (func (result i32) (call 1))
                (func (result i32)
                  (block (result i32)
                    (br_table 0 0 (i32.const 0)))))"#,
    )
    .unwrap();
    let mut parsed = Module::parse(&bytes).unwrap();
    assert_eq!(parsed.function_count(), 2);
    let (offset, count) = parsed
        .function(1)
        .unwrap()
        .br_tables
        .iter()
        .map(|(site, arms)| (*site, *arms))
        .next()
        .unwrap();
    let event = |version: u8, kind: u8, caller: u32, sequence: &str| {
        let mut payload = [0u8; 128];
        payload[0] = version;
        payload[2] = 128;
        payload[4..8].copy_from_slice(&1u32.to_le_bytes());
        payload[8..12].copy_from_slice(&offset.to_le_bytes());
        payload[16..20].copy_from_slice(&count.to_le_bytes());
        payload[32] = kind;
        payload[36..40].copy_from_slice(&caller.to_le_bytes());
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence,"process_id":1,"thread_id":1,"monotonic_time_ns":"1","navigation_id":"1","frame_id":"1","artifact_id":"1","parent_event_id":"0","flags":0,"payload_size":128,"payload_encoding":"hex","payload_truncated":false,"category":"vm","type":"wasm_dispatch_observation","payload":hex::encode(payload)})
    };
    let artifact = artifact(&event(3, 1, 0, "1"));
    let same = event(3, 1, 0, "1");
    let output = read(&artifact, &bytes, std::slice::from_ref(&same));
    assert_eq!(output.count, 1);
    assert_eq!(output.rows[0]["function_index"], 1);
    assert_eq!(
        output.rows[0]["direct_caller"],
        json!({"kind":"same-instance","function_index":0})
    );
    assert_eq!(same["parent_event_id"], "0");
    let unknown = event(3, 0, 0, "2");
    let output = read(&artifact, &bytes, std::slice::from_ref(&unknown));
    assert_eq!(
        output.rows[0]["direct_caller"],
        json!({"kind":"unknown","function_index":null})
    );
    let unwalked = event(1, 0, 0, "3");
    let output = read(&artifact, &bytes, std::slice::from_ref(&unwalked));
    assert!(output.rows[0].get("direct_caller").is_none());
    for (version, kind, caller) in [(3u8, 0u8, 1u32), (3, 1, 2), (3, 2, 0), (2, 1, 0)] {
        let bad = event(version, kind, caller, "4");
        assert_eq!(
            read(&artifact, &bytes, std::slice::from_ref(&bad)).count,
            0,
            "version {version} kind {kind} caller {caller}"
        );
    }
    let both = [event(3, 1, 0, "5"), event(3, 1, 1, "6")];
    let output = read(&artifact, &bytes, &both);
    assert_eq!(output.count, 2);
    assert_eq!(output.rows[0]["direct_caller"]["function_index"], 0);
    assert_eq!(output.rows[1]["direct_caller"]["function_index"], 1);
    let imported = wat::parse_str(
        r#"(module
                (import "m" "f" (func))
                (func (result i32)
                  (block (result i32)
                    (br_table 0 0 (i32.const 0)))))"#,
    )
    .unwrap();
    let mut imported_module = Module::parse(&imported).unwrap();
    assert!(imported_module.function(0).is_none());
    assert_eq!(imported_module.function_count(), 2);
    let (import_offset, import_count) = imported_module
        .function(1)
        .unwrap()
        .br_tables
        .iter()
        .map(|(site, arms)| (*site, *arms))
        .next()
        .unwrap();
    let mut payload = [0u8; 128];
    payload[0] = 3;
    payload[2] = 128;
    payload[4..8].copy_from_slice(&1u32.to_le_bytes());
    payload[8..12].copy_from_slice(&import_offset.to_le_bytes());
    payload[16..20].copy_from_slice(&import_count.to_le_bytes());
    payload[32] = 1;
    let mut import_event = event(3, 1, 0, "7");
    import_event["payload"] = json!(hex::encode(payload));
    let output = read(&artifact, &imported, std::slice::from_ref(&import_event));
    assert_eq!(output.count, 1, "an imported function is a real caller");
    assert_eq!(
        output.rows[0]["direct_caller"],
        json!({"kind":"same-instance","function_index":0})
    );
}
#[test]
#[ignore = "requires actual C++ producer; make check supplies REB_NATIVE_WASM_GOLDEN"]
fn native_wasm_cpp_golden() {
    let exe = std::env::var("REB_NATIVE_WASM_GOLDEN").expect("actual C++ producer required");
    for case in [
        "default",
        "arm",
        "wide-identities",
        "envelope-version",
        "reserved",
        "version",
        "size",
        "truncated",
        "big-endian",
        "sample-index",
        "offset",
        "function",
        "count",
        "flags",
        "parent",
        "identity",
        "legacy-v1",
        "invocation",
        "invocation-legacy",
        "invocation-mismatch",
        "caller-same-instance",
        "caller-unknown",
        "caller-unknown-index",
        "caller-kind",
        "caller-v2",
    ] {
        let process = std::process::Command::new(&exe)
            .args(["--case", case])
            .output()
            .expect("run C++ producer");
        assert!(
            process.status.success(),
            "C++ case {case}: {}",
            String::from_utf8_lossy(&process.stderr)
        );
        let event: Value = serde_json::from_slice(&process.stdout).expect("EventToJson output");
        let output = read(&artifact(&event), &module(), std::slice::from_ref(&event));
        let accepted = matches!(
            case,
            "default"
                | "arm"
                | "wide-identities"
                | "legacy-v1"
                | "invocation"
                | "caller-same-instance"
                | "caller-unknown"
        );
        assert_eq!(output.count, u64::from(accepted), "C++ case {case}");
        if accepted {
            // Version 2 names the JavaScript invocation the instruction ran
            // in; version 1 and not-observed records omit the field.
            assert_eq!(
                output.rows[0].get("js_invocation"),
                (case == "invocation")
                    .then(|| json!({"state":"inside","invocation_id":"7"}))
                    .as_ref(),
                "C++ case {case}"
            );
            let caller = match case {
                "caller-same-instance" => Some(json!({"kind":"same-instance","function_index":0})),
                "caller-unknown" => Some(json!({"kind":"unknown","function_index":null})),
                _ => None,
            };
            assert_eq!(
                output.rows[0].get("direct_caller"),
                caller.as_ref(),
                "C++ case {case}"
            );
            assert_eq!(event["parent_event_id"], "0", "C++ case {case}");
        }
        if matches!(
            case,
            "default" | "arm" | "wide-identities" | "caller-same-instance" | "caller-unknown"
        ) {
            use sha2::{Digest, Sha256};
            let root = tempfile::tempdir().unwrap();
            let bytes = module();
            let hash = hex::encode(Sha256::digest(&bytes));
            std::fs::create_dir(root.path().join("blobs")).unwrap();
            std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
            let mut manifest = artifact(&event);
            for (key,value) in json!({"protocol_version":1,"parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"unknown","url":"fixture://native-wasm-golden","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")}).as_object().unwrap() {manifest[key]=value.clone();}
            std::fs::write(root.path().join("manifest.jsonl"), format!("{manifest}\n")).unwrap();
            let events = root.path().join("events.jsonl");
            std::fs::write(&events, format!("{event}\n")).unwrap();
            crate::vm::store(root.path(), &events).unwrap();
            let document: Value = serde_json::from_slice(
                &std::fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                document["workspaces"][0]["native_wasm_observation_count"], 1,
                "golden product path {case}"
            );
            assert_eq!(
                document["workspaces"][0]["native_wasm_observations"][0]["monotonic_time_ns"],
                event["monotonic_time_ns"],
                "physical row carries the accepted event time {case}"
            );
            let schema: Value = serde_json::from_str(include_str!(
                "../../../../protocol/vm-opcode-workspace-v2.schema.json"
            ))
            .unwrap();
            jsonschema::validator_for(&schema)
                .unwrap()
                .validate(&document)
                .unwrap();
            if case == "wide-identities"
                && let Ok(path) = std::env::var("REB_NATIVE_WASM_WORKSPACE_OUTPUT")
            {
                std::fs::write(path, serde_json::to_vec(&document).unwrap()).unwrap();
            }
            if case == "wide-identities" {
                super::super::export_golden_evidence(
                    root.path(),
                    "REB_NATIVE_WASM_EVIDENCE_OUTPUT",
                );
            }
        }
    }
    // call_indirect records from the same producer, read against the
    // owned module whose site the producer names.
    let bytes = wat::parse_str(INDIRECT_MODULE).unwrap();
    for (case, accepted) in [
        ("indirect-resolved", true),
        ("indirect-out-of-bounds", true),
        ("indirect-wide-identities", true),
        ("indirect-table", false),
        ("indirect-offset", false),
        ("indirect-reserved", false),
        ("indirect-resolution", false),
        ("indirect-callee", false),
        ("indirect-sample-index", false),
        ("indirect-invocation", true),
        ("indirect-invocation-mismatch", false),
    ] {
        let process = std::process::Command::new(&exe)
            .args(["--case", case])
            .output()
            .expect("run C++ producer");
        assert!(process.status.success(), "C++ case {case}");
        let event: Value = serde_json::from_slice(&process.stdout).expect("EventToJson output");
        let output = collect_indirect(
            &artifact(&event),
            Module::parse(&bytes).as_mut(),
            std::slice::from_ref(&event),
        );
        assert_eq!(output.count, u64::from(accepted), "C++ case {case}");
        if case == "indirect-resolved" {
            use sha2::{Digest, Sha256};
            let root = tempfile::tempdir().unwrap();
            let hash = hex::encode(Sha256::digest(&bytes));
            std::fs::create_dir(root.path().join("blobs")).unwrap();
            std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
            let mut manifest = artifact(&event);
            for (key,value) in json!({"protocol_version":1,"parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"unknown","url":"fixture://native-wasm-golden","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")}).as_object().unwrap() {manifest[key]=value.clone();}
            std::fs::write(root.path().join("manifest.jsonl"), format!("{manifest}\n")).unwrap();
            let events = root.path().join("events.jsonl");
            std::fs::write(&events, format!("{event}\n")).unwrap();
            crate::vm::store(root.path(), &events).unwrap();
            let document: Value = serde_json::from_slice(
                &std::fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
            )
            .unwrap();
            let workspace = &document["workspaces"][0];
            assert_eq!(
                workspace["native_wasm_indirect_observation_count"], 1,
                "{workspace:#}"
            );
            assert_eq!(
                workspace["observed_claims"][0]["static_claim"]["state"],
                "agrees"
            );
            let schema: Value = serde_json::from_str(include_str!(
                "../../../../protocol/vm-opcode-workspace-v2.schema.json"
            ))
            .unwrap();
            jsonschema::validator_for(&schema)
                .unwrap()
                .validate(&document)
                .unwrap();
        }
    }
}
