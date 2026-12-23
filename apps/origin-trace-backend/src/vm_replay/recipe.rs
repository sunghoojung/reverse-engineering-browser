//! What a replay is asked to follow.
use crate::{
    recording_stream::{dispatch::Dispatcher, reader::StreamReader},
    vm_state::finder::Verdict,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A dispatcher as the recipe names it.
#[derive(Clone, Debug)]
pub struct Site {
    pub wasm: bool,
    entry: Value,
    /// What an answer says of it.
    pub told: Value,
}

impl Site {
    /// `None` for a dispatcher whose source or module the recording does not hold.
    pub fn new(reader: &StreamReader, one: &Dispatcher) -> Option<Self> {
        let told = json!({
            "form": one.form, "executions": one.executions, "handlers": one.handler_count,
            "kind": one.function.kind, "function": one.function.function, "id": one.function.id,
            "module_sha256": one.function.module_sha256,
            "offset": one.offset, "source_position": one.source_position,
            "source_range": one.source_range,
        });
        if one.function.kind == "wasm" {
            let entry = json!({
                "module_sha256": one.function.module_sha256.as_ref()?,
                "site": {"dispatch_module_offset": one.offset},
            });
            return Some(Self {
                wasm: true,
                entry,
                told,
            });
        }
        let registry = reader.registry().ok()?;
        let (text, _) = reader
            .function_text(&registry, one.function.id)
            .ok()?
            .ok()?;
        let entry = json!({"site": {
            "source_sha256": utf16_digest(&text.bytes),
            "anchor_offset": one.source_position?, "function_offset": one.function.source_start?,
        }});
        Some(Self {
            wasm: false,
            entry,
            told,
        })
    }
}

/// The recipe that follows these sites, those in JavaScript first, and what each of
/// them is by its number in the recipe.
pub fn recipe(sites: &[&Site], most_steps: Option<u64>) -> (Value, Vec<Value>) {
    let follow = most_steps.map_or(json!(true), |most| json!({"most_steps": most}));
    let of = |wasm: bool| {
        let sites = sites.iter().filter(move |site| site.wasm == wasm);
        sites.map(|site| {
            let mut entry = site.entry.clone();
            entry["follow"] = follow.clone();
            entry
        })
    };
    let mut recipe = json!({"schema": "reb-replay-values-v1"});
    for (name, wasm) in [("javascript", false), ("wasm", true)] {
        let entries: Vec<Value> = of(wasm).collect();
        if !entries.is_empty() {
            recipe[name] = json!(entries);
        }
    }
    let ordered = sites
        .iter()
        .filter(|site| !site.wasm)
        .chain(sites.iter().filter(|site| site.wasm));
    (recipe, ordered.map(|site| site.told.clone()).collect())
}

pub fn verdict_word(verdict: &Verdict) -> &'static str {
    match verdict {
        Verdict::Vm(_) => "vm",
        Verdict::No => "none",
    }
}

/// The SHA-256 of a text as V8 holds it, two bytes for each unit. The text is UTF-8
/// in which a surrogate that stands alone has its three bytes.
fn utf16_digest(text: &[u8]) -> String {
    let mut digest = Sha256::new();
    let mut out = Vec::with_capacity(1 << 16);
    let mut at = 0;
    let put = |unit: u32, out: &mut Vec<u8>| out.extend((unit as u16).to_le_bytes());
    let low = |at: usize| u32::from(text.get(at).copied().unwrap_or(0) & 0x3f);
    while at < text.len() {
        let lead = u32::from(text[at]);
        let long = match lead {
            0..=0x7f => {
                put(lead, &mut out);
                1
            }
            0xc0..=0xdf => {
                put((lead & 0x1f) << 6 | low(at + 1), &mut out);
                2
            }
            0xe0..=0xef => {
                put(
                    (lead & 0x0f) << 12 | low(at + 1) << 6 | low(at + 2),
                    &mut out,
                );
                3
            }
            _ => {
                let letter = (lead & 7) << 18 | low(at + 1) << 12 | low(at + 2) << 6 | low(at + 3);
                let above = letter.wrapping_sub(0x10000);
                put(0xd800 + (above >> 10 & 0x3ff), &mut out);
                put(0xdc00 + (above & 0x3ff), &mut out);
                4
            }
        };
        at += long;
        if out.len() >= 1 << 16 {
            digest.update(&out);
            out.clear();
        }
    }
    digest.update(&out);
    hex::encode(digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::utf16_digest;
    use sha2::{Digest, Sha256};

    #[test]
    fn a_script_is_named_by_its_units() {
        let text = "var a = 'é', b = '漢', c = '🦀'; // ".repeat(9000);
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(
            utf16_digest(text.as_bytes()),
            hex::encode(Sha256::digest(units))
        );
        // A surrogate alone, as V8's text can have one.
        let lone = hex::encode(Sha256::digest([0x61, 0, 0x00, 0xd8]));
        assert_eq!(utf16_digest(&[0x61, 0xed, 0xa0, 0x80]), lone);
    }
}
