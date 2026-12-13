//! Names and labels: every name of a module read and labeled once, Rust and
//! C++ symbol forms told apart, crafted names read in linear time, and the
//! per-function label limit.
use super::super::symbols::rust_crate;
use super::*;

#[test]
fn every_name_of_a_module_is_read_and_labeled() {
    let count = 70_000;
    let names = (0..count as u32)
        .map(|index| (index, format!("core::fmt::f{index}")))
        .collect::<Vec<_>>();
    let bytes = raw::module(&[raw::names(&names)]);
    let report = identify(&bytes, 0, 8).unwrap();
    assert_eq!(report["toolchain"]["name_section"]["function_names"], count);
    let omissions = report["omissions"].to_string();
    assert!(!omissions.contains("limit"), "{omissions}");
    assert_eq!(report["summary"]["suggestions"], count);
    assert_eq!(report["functions"]["labeled_functions"], count);
    assert_eq!(
        report["functions"]["suggestion_window"]["total_rows"],
        count
    );
    assert!(report["limits"].get("max_stored_records").is_none());
    assert!(report["limits"].get("deadline_ms").is_none());
    assert!(report["limits"].get("max_input_bytes").is_none());
}

#[test]
fn itanium_names_in_a_core_namespace_are_not_rust() {
    let exports = raw::vector(&[
        [raw::name("_ZN4core6Engine4stepEv"), vec![0, 0]].concat(),
        [raw::name("_ZN3log6Logger5writeEv"), vec![0, 1]].concat(),
    ]);
    let mut producers = raw::name("producers");
    producers.extend(raw::vector(&[[
        raw::name("language"),
        raw::vector(&[[raw::name("C++14"), raw::name("")].concat()]),
    ]
    .concat()]));
    let mut sections = raw::functions(2, &[]);
    sections.insert(2, raw::section(7, &exports));
    sections.push(raw::section(0, &producers));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    assert!(conclusion(&report, "rust").is_none(), "{report:#}");
    assert!(conclusion(&report, "c_cpp").is_some());
    assert!(
        labels(&report, 0).is_empty() && labels(&report, 1).is_empty(),
        "{report:#}"
    );
    // A hashed legacy symbol still is Rust.
    assert_eq!(
        rust_crate("_ZN4core9panicking5panic17h0123456789abcdefE"),
        (Some("core"), true)
    );
    assert_eq!(rust_crate("_ZN4core9panicking5panicE"), (None, false));
}

#[test]
fn a_function_exported_and_named_alike_is_labeled_once() {
    let exports = raw::vector(
        &(0..40u32)
            .map(|index| {
                [
                    raw::name(&format!("__wbindgen_x{index}")),
                    vec![0],
                    raw::leb(u64::from(index)),
                ]
                .concat()
            })
            .collect::<Vec<_>>(),
    );
    let names = (0..40u32)
        .map(|index| (index, format!("__wbindgen_x{index}")))
        .collect::<Vec<_>>();
    let mut sections = raw::functions(40, &[]);
    sections.insert(2, raw::section(7, &exports));
    sections.push(raw::names(&names));
    let report = identify(&raw::module(&sections), 0, SUGGESTION_PAGE).unwrap();
    assert_eq!(report["summary"]["suggestions"], 40);
    assert_eq!(labels(&report, 7), ["wasm-bindgen runtime: x7"]);
}

#[test]
fn rust_name_forms_and_crafted_names() {
    // No panic on a crafted length; the name is still a v0 symbol.
    assert_eq!(rust_crate("_RC18446744073709551615abc"), (None, true));
    for name in [
        "core::ptr::drop_in_place<(alloc::string::String, u32)>",
        "<() as core::fmt::Debug>::fmt",
        "<T as core::any::Any>::type_id",
        "<&mut W as core::fmt::Write>::write_str",
    ] {
        assert_eq!(rust_crate(name), (Some("core"), false), "{name}");
    }
    for name in [
        "std::terminate()",
        "std::exception::~exception()",
        "log::Logger::write(char const*)",
        "core::Engine::step()",
        "std::bad_alloc::what() const",
        "std::operator<<(std::ostream&, char const*)",
    ] {
        assert_eq!(rust_crate(name).0, None, "{name}");
    }
}

#[test]
fn v0_names_with_a_c_before_the_crate_root_are_rust() {
    // A closure (NC) and an impl disambiguator (XsC_) come before the root.
    assert_eq!(
        rust_crate("_RNCNvCs1234_3std4main0B3_"),
        (Some("std"), true)
    );
    assert_eq!(
        rust_crate("_RNvXsC_NtCs1234_4core3fmtNtB5_9Formatter3pad"),
        (Some("core"), true)
    );
    // A v0 name whose crate cannot be read is still certainly Rust.
    assert_eq!(rust_crate("_RNvNtB2_3fmt5write"), (None, true));
    assert_eq!(rust_crate("_ReadFile"), (None, false));
}

#[test]
fn a_crafted_v0_name_of_many_roots_is_read_in_linear_time() {
    // Every `C` is tried as a crate root, and a `Cs` with no `_` after it
    // must not search the rest of the name each time.
    let name = format!("_RN{}", "Cs".repeat(500_000));
    let started = Instant::now();
    assert_eq!(rust_crate(&name), (None, true));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // A disambiguator of the longest u64 still parses.
    assert_eq!(
        rust_crate("_RNvCsLygHFpkZqpB_4core3fmt"),
        (Some("core"), true)
    );
}

#[test]
fn a_nested_qualified_path_takes_its_top_level_trait() {
    let name = "<<alloc::vec::Vec<u8> as core::ops::Deref>::Target as alloc::Foo>::bar";
    assert_eq!(rust_crate(name), (Some("alloc"), false));
}

#[test]
fn labels_past_the_per_function_limit_are_counted() {
    let exports = raw::vector(
        &["malloc", "free", "calloc", "realloc", "memcpy", "memset"]
            .iter()
            .map(|name| [raw::name(name), vec![0, 0]].concat())
            .collect::<Vec<_>>(),
    );
    let mut sections = raw::functions(1, &[]);
    sections.insert(2, raw::section(7, &exports));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    assert_eq!(labels(&report, 0).len(), MAX_SUGGESTIONS_PER_FUNCTION);
    let expected =
        "Per-function label limit of 4 reached; 2 further labels are counted, not listed.";
    assert!(
        omission_lines(&report).contains(&expected.to_owned()),
        "{report:#}"
    );
}

#[test]
fn demangled_cpp_names_are_not_rust_and_rust_symbol_forms_are() {
    let cpp = [
        "std::terminate()",
        "std::exception::~exception()",
        "log::Logger::write(char const*)",
        "core::Engine::step()",
        "std::bad_alloc::what() const",
    ];
    let names = cpp
        .iter()
        .enumerate()
        .map(|(index, name)| (index as u32, (*name).to_owned()))
        .collect::<Vec<_>>();
    let mut sections = raw::functions(cpp.len(), &[]);
    sections.push(raw::names(&names));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    assert!(conclusion(&report, "rust").is_none(), "{report:#}");
    // A C or C++ producer explains an unhashed `core::` path too.
    let mut sections = raw::functions(1, &[]);
    sections.push(raw::names(&[(0, "core::fmt::write".into())]));
    sections.push(producers_section("language", &["C++14"]));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    assert!(conclusion(&report, "rust").is_none(), "{report:#}");
    assert!(labels(&report, 0).is_empty());
    for (name, crate_name) in [
        (
            "_ZN4core3fmt5write17h0123456789abcdefE.llvm.1234567890",
            "core",
        ),
        ("_RNvNtCs1234abcd_4core3fmt5write", "core"),
        (
            "_RNvMs_NtCsdpfyVJ4iRU_5alloc7raw_vecINtB4_6RawVecpE7reserve",
            "alloc",
        ),
    ] {
        assert_eq!(rust_crate(name), (Some(crate_name), true), "{name}");
    }
    assert_eq!(rust_crate("_ReadFile"), (None, false));
}
