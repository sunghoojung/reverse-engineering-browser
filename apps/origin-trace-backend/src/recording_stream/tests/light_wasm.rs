//! What version 3 of a light stream says of WebAssembly: which module or
//! instance the browser handed the page, by the page's call that made it, and
//! the bytes of a module that no call of the page made.
use super::{
    files::{Disk, StreamSpec},
    inputs::{S, UNDEF, error_of_case, int, obj, read, short},
    light::{crossing, light},
};
use crate::recording_stream::{
    error::Reason,
    reader::{StreamReader, index_path},
    registry::Begin,
};

const MODULE: &[u8] = b"\0asm\x01\0\0\0";
const NO_CONTENT: u8 = 0x08;
const UNDESCRIBED: u8 = 0x40;
const COMPILED: u64 = 0;
const INSTANTIATED: u64 = 1;

/// The first words of a light stream of version 3: entity 1 is a callback and
/// entity 2 a promise of the page.
fn light3() -> S {
    let mut s = light();
    s.w.words[0] += 1;
    s.entity(8, NO_CONTENT, UNDEF, &[]);
    s
}

/// V8 went on with the page's call `call`.
fn went_on(s: &mut S, call: u64, what: u64) -> u64 {
    s.rec(0x39, what << 8 | 12, &[&[call]])
}

/// The record of `MODULE` with its bytes left out.
fn no_bytes(s: &mut S) {
    s.w.module_record(MODULE, 0);
}

fn wasm(s: &mut S, extra: &[u64]) -> u64 {
    s.entity(10, NO_CONTENT, short(b"Wasm"), extra)
}

fn settle(s: &mut S, value: u64) {
    s.rec(0x37, 0, &[&[obj(8, 2), value]]);
}

/// The page compiles one module twice and instantiates it, and takes one that
/// another agent posted.
fn asynchronous() -> Vec<u64> {
    let mut s = light3();
    // Call 2 ends before call 1. The page had the bytes.
    went_on(&mut s, 2, COMPILED);
    no_bytes(&mut s);
    let first = wasm(&mut s, &[int(1), int(1), int(2)]);
    settle(&mut s, obj(10, first));
    // The same bytes make another object of the same module.
    went_on(&mut s, 1, COMPILED);
    let second = wasm(&mut s, &[int(1), int(1), int(1)]);
    settle(&mut s, obj(10, second));
    // The start function calls an import between the two ends of call 3.
    went_on(&mut s, 3, COMPILED);
    crossing(&mut s);
    went_on(&mut s, 3, INSTANTIATED);
    let instance = wasm(&mut s, &[int(2), int(1), int(3)]);
    settle(&mut s, obj(10, instance));
    // A posted copy of what the page made: the replay has it by its number.
    let copy = wasm(&mut s, &[int(1), int(1), int(0), UNDEF, int(0), UNDEF]);
    s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
    s.ret(0, 1, &[&[obj(10, copy)]]);
    // Another agent's module, with its URL and the imports it was compiled
    // with.
    let posted = s.w.module(b"\0asm\x01\0\0\0\0\x02\x01x");
    let url = s.string1(b"https://site.test/a.wasm");
    let constants = short(b"text");
    let entity = wasm(
        &mut s,
        &[int(1), int(posted.into()), int(0), url, int(3), constants],
    );
    s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
    s.ret(0, 1, &[&[obj(10, entity)]]);
    // A call that failed brings no module.
    went_on(&mut s, 4, COMPILED);
    settle(&mut s, UNDEF);
    s.words()
}

#[test]
fn asynchronous_wasm_is_held() {
    let (v, report) = read(asynchronous());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.verdict, "inputs_complete", "{v:#?}");
    assert!(v.inputs.held && v.unknown_records == 0);
}

/// The records of `instantiate` of bytes and then of `instantiateStreaming`, in
/// the order V8 wrote them in the job of its own tests. The objects that a
/// result names follow its slots.
#[test]
fn both_objects_of_an_instantiation_are_held_in_the_order_v8_writes_them() {
    let both = |s: &mut S, call: u64, module: Option<u64>| {
        went_on(s, call, INSTANTIATED);
        s.entity(8, NO_CONTENT, UNDEF, &[]);
        let promise = s.entities;
        let result = s.entity(3, 0, short(b"Object"), &[]);
        let next = result + 1;
        let (module, instance) = match module {
            Some(known) => (known, next),
            None => (next, next + 1),
        };
        let name = s.string1(b"instance");
        let slots = [short(b"module"), obj(10, module), name, obj(10, instance)];
        s.rec(0x31, result, &[&[0], &slots]);
        if module == next {
            wasm(s, &[int(1), int(1), int(call as i64)]);
        }
        wasm(s, &[int(2), int(1), int(call as i64)]);
        s.rec(0x37, 0, &[&[obj(8, promise), obj(3, result)]]);
    };
    let mut s = light3();
    // The compilation settles a promise of V8's own. The reaction to it, in the
    // browser's checkpoint, instantiates.
    went_on(&mut s, 1, COMPILED);
    no_bytes(&mut s);
    let module = wasm(&mut s, &[int(1), int(1), int(1)]);
    settle(&mut s, obj(10, module));
    s.rec(0x34, 0x104, &[&[UNDEF, UNDEF, 0]]);
    both(&mut s, 1, Some(module));
    s.rec(0x35, 0, &[&[UNDEF]]);
    // Here nothing is settled at the end of the compilation, and the start
    // function calls an import before the instantiation ends.
    went_on(&mut s, 2, COMPILED);
    crossing(&mut s);
    both(&mut s, 2, None);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.verdict, "inputs_complete", "{v:#?}");
}

/// v0.6.1 writes version 2: a Wasm object is content the stream lacks there,
/// and nothing of version 3 is read in it.
#[test]
fn a_version_2_stream_reads_as_it_did() {
    let mut s = light();
    s.entity(10, UNDESCRIBED, short(b"Module"), &[]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.inputs.entities_not_described, 1);
    assert_eq!(v.verdict, "not_whole");

    let mut s = light();
    let at = s.w.next_index();
    no_bytes(&mut s);
    assert_eq!(error_of_case(s.words(), "a module"), (Reason::BadWord, at));

    let mut s = light();
    wasm(&mut s, &[int(1), int(1), int(1)]);
    let (reason, _) = error_of_case(s.words(), "a named module");
    assert_eq!(reason, Reason::BadWord);

    // A read of a kind the version does not have is stepped over and shown.
    for full in [false, true] {
        let mut s = light();
        went_on(&mut s, 1, COMPILED);
        let mut words = s.words();
        if full {
            words[0] -= 1;
            words[4] = 7;
        }
        let (v, _) = read(words);
        assert_eq!(v.unknown_records, 1, "full {full}");
        assert_eq!(v.verdict, "not_whole");
    }
}

#[test]
fn a_full_stream_never_leaves_the_bytes_of_a_module_out() {
    let mut s = S::new();
    no_bytes(&mut s);
    let (reason, _) = error_of_case(s.words(), "no bytes in version 1");
    assert_eq!(reason, Reason::Undefined);
}

#[test]
fn a_wasm_object_that_does_not_say_which_it_is_is_refused() {
    let refused = |why: &str, build: &dyn Fn(&mut S)| {
        let mut s = light3();
        build(&mut s);
        crossing(&mut s);
        let error = read(s.words()).1.error.expect(why);
        assert_eq!(error.reason, Reason::BadWord, "{why}: {error:?}");
        assert!(error.message.contains(why), "{why}: {error:?}");
    };
    // Module 1, which call 1 made.
    let made = |extra: &[u64]| {
        let extra = extra.to_vec();
        move |s: &mut S| {
            went_on(s, 1, COMPILED);
            no_bytes(s);
            wasm(s, &extra);
        }
    };
    refused("ends before its layout", &made(&[int(1), int(1)]));
    refused("names no module", &made(&[int(3), int(1), int(1)]));
    refused("names no module", &made(&[int(1), int(2), int(1)]));
    refused(
        "of call 2, and the last call that went on is 1",
        &made(&[int(1), int(1), int(2)]),
    );
    refused(
        "names words past its layout",
        &made(&[int(1), int(1), int(1), UNDEF, int(0), UNDEF]),
    );
    refused("a Wasm instance names no call", &|s| {
        s.w.module(MODULE);
        wasm(s, &[int(2), int(1), int(0)]);
    });
    refused("its bytes are not in the stream", &|s| {
        no_bytes(s);
        wasm(s, &[int(1), int(1), int(0), UNDEF, int(0), UNDEF]);
    });
    // Module 1, which another agent posted.
    let posted = |extra: &[u64]| {
        let extra = [&[int(1), int(1), int(0)], extra].concat();
        move |s: &mut S| {
            s.w.module(MODULE);
            wasm(s, &extra);
        }
    };
    refused("ends before its layout", &posted(&[]));
    refused(
        "not a string or undefined",
        &posted(&[int(1), int(0), UNDEF]),
    );
    refused(
        "an unknown compile-time import",
        &posted(&[UNDEF, int(64), UNDEF]),
    );
    refused("not a string", &posted(&[UNDEF, int(2), UNDEF]));
    refused("not undefined", &posted(&[UNDEF, int(1), short(b"c")]));
    refused("names no call", &|s| {
        went_on(s, 0, COMPILED);
    });
    refused("a flag its layout reserves", &|s| {
        went_on(s, 1, 2);
    });
    refused("wasm_instance stands in a light stream", &|s| {
        let module = s.w.module(MODULE);
        s.w.instance(module, &[]);
    });
}

/// Which call V8 went on with and which modules have been named come back from
/// a checkpoint, and so does the version.
#[test]
fn a_checkpoint_keeps_what_an_object_is_judged_by() {
    let mut s = light3();
    went_on(&mut s, 7, COMPILED);
    no_bytes(&mut s);
    wasm(&mut s, &[int(1), int(1), int(7)]);
    for _ in 0..40 {
        crossing(&mut s);
    }
    let cut = s.w.next_index();
    // Right only when both are still known.
    wasm(&mut s, &[int(1), int(1), int(7)]);
    wasm(&mut s, &[int(1), int(1), int(0), UNDEF, int(0), UNDEF]);
    crossing(&mut s);
    let words = s.words();
    let disk = Disk::new();
    let first = words[..cut as usize].to_vec();
    disk.write(&[StreamSpec::new(1, first, "writing")], false);
    let reader = super::reader::open(&disk, 1);
    reader.set_checkpoint_interval(16);
    assert!(reader.build(None).unwrap().error.is_none());
    drop(reader);
    assert!(index_path(disk.session(), 1).exists());
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader: StreamReader = super::reader::open(&disk, 1);
    let report = reader.build(None).unwrap();
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(reader.verdict(None).unwrap().verdict, "inputs_complete");
    // Its steps are refused like those of any light stream.
    assert_eq!(
        reader.expect_steps().unwrap_err().reason,
        Reason::StepsNotRecorded
    );
}

#[test]
fn only_a_light_version_is_light() {
    let begin = |version| Begin {
        time: 0,
        v8_version: 0,
        flag_hash: 0,
        coverage: 0,
        version,
    };
    let said: Vec<_> = (1..=3)
        .map(|version| (begin(version).light(), begin(version).names_wasm()))
        .collect();
    assert_eq!(said, [(false, false), (true, false), (true, true)]);
}
