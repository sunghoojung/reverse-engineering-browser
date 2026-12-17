//! Truncated, damaged and unknown input: the reader ends cleanly on every
//! prefix of a stream, and a damaged stream ends in a named error or in a
//! decode of something else, never in a panic or a hang.
use super::{
    decode::{Decoded, decode_source},
    js_cases::{countdown_world, wasm_and_js},
    reader::looped_world,
};
use crate::recording_stream::source::{MemorySource, ProducerGone};

fn streams() -> Vec<(&'static str, Vec<u64>)> {
    vec![
        ("wasm loop", looped_world(12, 2).finish().0),
        ("javascript countdown", countdown_world(6, false).finish().0),
        ("javascript and wasm", wasm_and_js(true, true).finish().0),
    ]
}

/// A stream being written is read at every length it has had.
#[test]
fn every_prefix_of_a_stream_ends_cleanly() {
    for (name, words) in streams() {
        for cut in 0..=words.len() {
            let prefix = &words[..cut];
            for (source, decoded) in [
                ("trusted", decode_source(&MemorySource(prefix.to_vec()))),
                (
                    "producer gone",
                    decode_source(&ProducerGone(MemorySource(prefix.to_vec()))),
                ),
            ] {
                assert!(
                    decoded.is_end(),
                    "{name} cut at {cut} of {} ({source}): {:?}",
                    words.len(),
                    decoded.status
                );
            }
        }
    }
}

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn damaged(words: &[u64], rng: &mut u64) -> Vec<u64> {
    let mut out = words.to_vec();
    for _ in 0..1 + xorshift(rng) % 3 {
        let at = (xorshift(rng) % out.len() as u64) as usize;
        match xorshift(rng) % 4 {
            0 => out[at] ^= 1 << (xorshift(rng) % 64),
            1 => out[at] = xorshift(rng),
            2 => {
                out.remove(at);
            }
            _ => out.insert(at, xorshift(rng)),
        }
    }
    out
}

#[test]
fn damaged_streams_never_panic_or_hang() {
    let mut rng = 0x9e37_79b9_7f4a_7c15u64;
    for (name, words) in streams() {
        let mut errors = 0;
        let trials = 400;
        for trial in 0..trials {
            let words = damaged(&words, &mut rng);
            let decoded: Decoded = decode_source(&MemorySource(words));
            match &decoded.status {
                Ok(_) => {}
                Err(error) => {
                    errors += 1;
                    assert!(
                        !matches!(
                            error.reason,
                            crate::recording_stream::error::Reason::Io
                                | crate::recording_stream::error::Reason::Index
                        ),
                        "{name} trial {trial}: {error}"
                    );
                }
            }
        }
        // Damage is mostly seen: a reader that decoded everything it was
        // given would be guessing.
        assert!(
            errors > trials / 4,
            "{name}: only {errors} of {trials} were refused"
        );
    }
}
