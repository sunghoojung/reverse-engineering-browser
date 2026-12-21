//! The files a live session hands to Brave's native probes: the Wasm guest
//! adapter and the JavaScript dispatch sites.
//!
//! Brave accepts one spelling of each: the bytes its own JSON writer gives,
//! with sorted keys, no whitespace and no trailing newline. Any other spelling,
//! or a broken rule, refuses the whole capture, and Brave reports nothing, so
//! the session would wait out its start timeout without a reason. The launcher
//! runs each file through here first: a broken one is refused with its cause,
//! and Brave gets the exact spelling of a good one.
use crate::{durable, vm, vm_pack};
use serde_json::Value;
use std::{collections::BTreeSet, io::Read, path::Path, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum NativeProbeFile {
    /// native-wasm-guest-adapter-v1 or v2
    GuestAdapter,
    /// native-js-dispatch-sites-v1
    JsDispatchSites,
    /// native-js-dispatch-sites-v1 with only its `switch` and `indexed-call`
    /// sites, for a browser that refuses a file naming any other shape
    JsDispatchCallSites,
}

/// Brave reads every number with `FindInt`, a 32-bit signed integer.
const LARGEST_INTEGER: u64 = i32::MAX as u64;

macro_rules! schema {
    ($file:literal) => {
        LazyLock::new(|| {
            jsonschema::validator_for(
                &serde_json::from_str(include_str!(concat!("../../../protocol/", $file)))
                    .expect("schema document"),
            )
            .expect("schema validator")
        })
    };
}
static ADAPTER_V1: LazyLock<jsonschema::Validator> =
    schema!("native-wasm-guest-adapter-v1.schema.json");
static ADAPTER_V2: LazyLock<jsonschema::Validator> =
    schema!("native-wasm-guest-adapter-v2.schema.json");
static DISPATCH_SITES: LazyLock<jsonschema::Validator> =
    schema!("native-js-dispatch-sites-v1.schema.json");

impl NativeProbeFile {
    fn limit(self) -> usize {
        match self {
            Self::GuestAdapter => 8192,
            Self::JsDispatchSites | Self::JsDispatchCallSites => 131_072,
        }
    }
}

/// Checks `input` and writes the one spelling Brave accepts to `output`, as a
/// private file. An error completes "<the file> ...".
pub fn prepare(kind: NativeProbeFile, input: &Path, output: &Path) -> Result<(), String> {
    let mut bytes = Vec::new();
    std::fs::File::open(input)
        .and_then(|file| file.take(kind.limit() as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("cannot be read: {error}"))?;
    let bytes = canonical(kind, &bytes)?;
    durable::write_private(output, &bytes)
        .map_err(|error| format!("cannot be copied for the browser: {}", error.message))
}

/// The bytes Brave's parser accepts for a file that meets its rules.
pub fn canonical(kind: NativeProbeFile, bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > kind.limit() {
        return Err(format!("is longer than {} bytes", kind.limit()));
    }
    let mut document = vm_pack::parse(bytes)
        .map_err(|_| "is not one JSON object with unique keys and whole numbers".to_owned())?;
    let schema = match (kind, document["version"].as_u64()) {
        (NativeProbeFile::GuestAdapter, Some(1)) => &ADAPTER_V1,
        (NativeProbeFile::GuestAdapter, Some(2)) => &ADAPTER_V2,
        (NativeProbeFile::GuestAdapter, _) => return Err("needs \"version\" 1 or 2".into()),
        (NativeProbeFile::JsDispatchSites | NativeProbeFile::JsDispatchCallSites, _) => {
            &DISPATCH_SITES
        }
    };
    if let Some(error) = schema.iter_errors(&document).next() {
        let place = error.instance_path.to_string();
        let place = if place.is_empty() { "/" } else { &place };
        let cause = error.to_string().chars().take(300).collect::<String>();
        return Err(format!("is not valid at {place}: {cause}"));
    }
    integers(&document, "")?;
    match kind {
        NativeProbeFile::GuestAdapter => adapter_order(&document)?,
        NativeProbeFile::JsDispatchSites => dispatch_sites(&document)?,
        NativeProbeFile::JsDispatchCallSites => {
            dispatch_sites(&document)?;
            let sites = document["sites"].as_array_mut().expect("checked schema");
            sites.retain(|site| site["shape"] == "switch" || site["shape"] == "indexed-call");
            if sites.is_empty() {
                return Err("names no switch or indexed-call site".into());
            }
        }
    }
    vm::canonical(&document).map_err(|error| format!("cannot be written: {error}"))
}

fn integers(value: &Value, place: &str) -> Result<(), String> {
    match value {
        Value::Number(number) if number.as_u64().is_some_and(|n| n > LARGEST_INTEGER) => {
            Err(format!(
                "is not valid at {place}: {number} is above {LARGEST_INTEGER}, the largest integer the browser reads"
            ))
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(index, item)| integers(item, &format!("{place}/{index}"))),
        Value::Object(fields) => fields
            .iter()
            .try_for_each(|(key, item)| integers(item, &format!("{place}/{key}"))),
        _ => Ok(()),
    }
}

fn rising(values: impl Iterator<Item = Option<u64>>) -> bool {
    let values = values.collect::<Vec<_>>();
    values.windows(2).all(|pair| pair[0] < pair[1])
}

/// The order rules JSON Schema cannot state. Both hold for every site.
fn adapter_order(document: &Value) -> Result<(), String> {
    let one = std::slice::from_ref(document);
    let sites = document["sites"].as_array().map_or(one, Vec::as_slice);
    if !rising(sites.iter().map(|site| site["function_index"].as_u64())) {
        return Err("must list its sites by rising function_index, each function once".into());
    }
    let imports = |site: &Value| {
        let offsets = site["import_call_offsets"].as_array();
        rising(offsets.into_iter().flatten().map(Value::as_u64))
    };
    if !sites.iter().all(imports) {
        return Err("must list import_call_offsets in rising order, each offset once".into());
    }
    Ok(())
}

fn dispatch_sites(document: &Value) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for (index, site) in document["sites"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let place = format!("is not valid at /sites/{index}");
        let anchor = site["anchor_offset"].as_u64();
        if anchor >= site["source_length"].as_u64() {
            return Err(format!("{place}: anchor_offset is not below source_length"));
        }
        if site["artifact_id"]
            .as_str()
            .is_none_or(|id| id.parse::<u64>().is_err())
        {
            return Err(format!(
                "{place}: artifact_id is above the largest artifact ID"
            ));
        }
        if !seen.insert((site["source_sha256"].as_str(), anchor)) {
            return Err(format!(
                "{place}: an earlier site names the same source_sha256 and anchor_offset"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "native_probe_file/tests.rs"]
mod tests;
