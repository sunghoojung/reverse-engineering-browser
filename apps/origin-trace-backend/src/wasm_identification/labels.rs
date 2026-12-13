//! Suggested labels and toolchain conclusions from names: the exact name,
//! algorithm token and runtime tables, and the labeler that applies them to
//! imports, exports and symbols with the record each rests on.
use super::{
    Conclusions, Confidence, Evidence, LABEL_TEXT_BYTES, MAX_SUGGESTIONS_PER_FUNCTION, Suggestion,
    bounded,
    module::Import,
    symbols::{rust_crate, tokens},
};
use std::collections::HashMap;

#[rustfmt::skip]
const ALGORITHM_TOKENS: [(&str, &str, &str); 46] = [
    ("sha1", "SHA-1", "crypto"),
    ("sha224", "SHA-224", "crypto"),
    ("sha256", "SHA-256", "crypto"),
    ("sha384", "SHA-384", "crypto"),
    ("sha512", "SHA-512", "crypto"),
    ("sha2", "SHA-2", "crypto"),
    ("sha3", "SHA-3", "crypto"),
    ("keccak", "Keccak", "crypto"),
    ("md4", "MD4", "crypto"),
    ("md5", "MD5", "crypto"),
    ("ripemd160", "RIPEMD-160", "crypto"),
    ("aes", "AES", "crypto"),
    ("rijndael", "AES", "crypto"),
    ("chacha", "ChaCha", "crypto"),
    ("chacha20", "ChaCha20", "crypto"),
    ("salsa20", "Salsa20", "crypto"),
    ("poly1305", "Poly1305", "crypto"),
    ("blake2", "BLAKE2", "crypto"),
    ("blake2b", "BLAKE2b", "crypto"),
    ("blake2s", "BLAKE2s", "crypto"),
    ("blake3", "BLAKE3", "crypto"),
    ("hmac", "HMAC", "crypto"),
    ("pbkdf2", "PBKDF2", "crypto"),
    ("hkdf", "HKDF", "crypto"),
    ("argon2", "Argon2", "crypto"),
    ("scrypt", "scrypt", "crypto"),
    ("bcrypt", "bcrypt", "crypto"),
    ("curve25519", "Curve25519", "crypto"),
    ("x25519", "X25519", "crypto"),
    ("ed25519", "Ed25519", "crypto"),
    ("secp256k1", "secp256k1", "crypto"),
    ("p256", "P-256", "crypto"),
    ("rsa", "RSA", "crypto"),
    ("ecdsa", "ECDSA", "crypto"),
    ("ecdh", "ECDH", "crypto"),
    ("crc32", "CRC-32", "checksum"),
    ("crc32c", "CRC-32C", "checksum"),
    ("adler32", "Adler-32", "checksum"),
    ("siphash", "SipHash", "hash_mix"),
    ("murmur3", "MurmurHash3", "hash_mix"),
    ("murmurhash3", "MurmurHash3", "hash_mix"),
    ("xxhash", "xxHash", "hash_mix"),
    ("xxh3", "XXH3", "hash_mix"),
    ("fnv1a", "FNV-1a", "hash_mix"),
    ("base64", "Base64", "encoding"),
    ("hex", "hex encoding", "encoding"),
];

/// Exactly named runtime and library functions. The label never claims
/// more than the name: `malloc` is some C allocator, not a specific one.
#[rustfmt::skip]
const EXACT: [(&str, &str, &str, &str, Confidence); 74] = {
    use Confidence::{High, Medium};
    [
        ("__wbindgen_malloc", "wasm-bindgen allocator: malloc", "allocator", "wasm-bindgen", High),
        ("__wbindgen_realloc", "wasm-bindgen allocator: realloc", "allocator", "wasm-bindgen", High),
        ("__wbindgen_free", "wasm-bindgen allocator: free", "allocator", "wasm-bindgen", High),
        ("__wbindgen_exn_store", "wasm-bindgen exception store", "runtime", "wasm-bindgen", High),
        ("__wbindgen_add_to_stack_pointer", "wasm-bindgen shadow stack adjustment", "runtime", "wasm-bindgen", High),
        ("__wbindgen_start", "wasm-bindgen start function", "entry", "wasm-bindgen", High),
        ("__rust_alloc", "Rust global allocator: alloc", "allocator", "Rust", High),
        ("__rust_dealloc", "Rust global allocator: dealloc", "allocator", "Rust", High),
        ("__rust_realloc", "Rust global allocator: realloc", "allocator", "Rust", High),
        ("__rust_alloc_zeroed", "Rust global allocator: alloc_zeroed", "allocator", "Rust", High),
        ("__rg_alloc", "Rust allocator shim: alloc", "allocator", "Rust", High),
        ("__rg_dealloc", "Rust allocator shim: dealloc", "allocator", "Rust", High),
        ("__rg_realloc", "Rust allocator shim: realloc", "allocator", "Rust", High),
        ("__rg_alloc_zeroed", "Rust allocator shim: alloc_zeroed", "allocator", "Rust", High),
        ("rust_begin_unwind", "Rust panic handler", "runtime", "Rust", High),
        ("__rust_start_panic", "Rust panic start", "runtime", "Rust", High),
        ("malloc", "C allocator: malloc", "allocator", "libc", Medium),
        ("free", "C allocator: free", "allocator", "libc", Medium),
        ("calloc", "C allocator: calloc", "allocator", "libc", Medium),
        ("realloc", "C allocator: realloc", "allocator", "libc", Medium),
        ("aligned_alloc", "C allocator: aligned_alloc", "allocator", "libc", Medium),
        ("posix_memalign", "C allocator: posix_memalign", "allocator", "libc", Medium),
        ("memalign", "C allocator: memalign", "allocator", "libc", Medium),
        ("dlmalloc", "dlmalloc: malloc", "allocator", "dlmalloc", High),
        ("dlfree", "dlmalloc: free", "allocator", "dlmalloc", High),
        ("dlrealloc", "dlmalloc: realloc", "allocator", "dlmalloc", High),
        ("dlcalloc", "dlmalloc: calloc", "allocator", "dlmalloc", High),
        ("sbrk", "libc: sbrk heap growth", "allocator", "libc", Medium),
        ("memcpy", "libc: memcpy", "libc", "libc", Medium),
        ("memmove", "libc: memmove", "libc", "libc", Medium),
        ("memset", "libc: memset", "libc", "libc", Medium),
        ("memcmp", "libc: memcmp", "libc", "libc", Medium),
        ("bcmp", "libc: bcmp", "libc", "libc", Medium),
        ("strlen", "libc: strlen", "libc", "libc", Medium),
        ("strcmp", "libc: strcmp", "libc", "libc", Medium),
        ("strncmp", "libc: strncmp", "libc", "libc", Medium),
        ("strcpy", "libc: strcpy", "libc", "libc", Medium),
        ("strncpy", "libc: strncpy", "libc", "libc", Medium),
        ("strchr", "libc: strchr", "libc", "libc", Medium),
        ("strrchr", "libc: strrchr", "libc", "libc", Medium),
        ("strstr", "libc: strstr", "libc", "libc", Medium),
        ("strerror", "libc: strerror", "libc", "libc", Medium),
        ("printf", "libc stdio: printf", "libc", "libc", Medium),
        ("fprintf", "libc stdio: fprintf", "libc", "libc", Medium),
        ("snprintf", "libc stdio: snprintf", "libc", "libc", Medium),
        ("vfprintf", "libc stdio: vfprintf", "libc", "libc", Medium),
        ("vsnprintf", "libc stdio: vsnprintf", "libc", "libc", Medium),
        ("puts", "libc stdio: puts", "libc", "libc", Medium),
        ("fwrite", "libc stdio: fwrite", "libc", "libc", Medium),
        ("fflush", "libc stdio: fflush", "libc", "libc", Medium),
        ("abort", "libc: abort", "libc", "libc", Medium),
        ("exit", "libc: exit", "libc", "libc", Medium),
        ("__errno_location", "libc: errno location", "libc", "libc", Medium),
        ("qsort", "libc: qsort", "libc", "libc", Medium),
        ("_start", "WASI command entry (_start)", "entry", "WASI", Medium),
        ("_initialize", "WASI reactor initializer (_initialize)", "entry", "WASI", Medium),
        ("__wasm_call_ctors", "Static constructors (__wasm_call_ctors)", "entry", "LLVM", High),
        ("main", "C main entry", "entry", "libc", Medium),
        ("__main_argc_argv", "C main entry (argc, argv)", "entry", "libc", Medium),
        ("__main_void", "C main entry (no arguments)", "entry", "libc", Medium),
        ("__original_main", "C main entry (original)", "entry", "libc", Medium),
        ("stackSave", "Emscripten stack helper: stackSave", "runtime", "Emscripten", High),
        ("stackRestore", "Emscripten stack helper: stackRestore", "runtime", "Emscripten", High),
        ("stackAlloc", "Emscripten stack helper: stackAlloc", "runtime", "Emscripten", High),
        ("__cxa_allocate_exception", "C++ ABI: allocate exception", "runtime", "C++ ABI", Medium),
        ("__cxa_throw", "C++ ABI: throw", "runtime", "C++ ABI", Medium),
        ("__cxa_begin_catch", "C++ ABI: begin catch", "runtime", "C++ ABI", Medium),
        ("__cxa_end_catch", "C++ ABI: end catch", "runtime", "C++ ABI", Medium),
        ("__cxa_atexit", "C++ ABI: atexit", "runtime", "C++ ABI", Medium),
        ("__cxa_pure_virtual", "C++ ABI: pure virtual call", "runtime", "C++ ABI", Medium),
        ("_Znwm", "C++ operator new", "allocator", "C++ ABI", Medium),
        ("_Znwj", "C++ operator new", "allocator", "C++ ABI", Medium),
        ("_ZdlPv", "C++ operator delete", "allocator", "C++ ABI", Medium),
        ("go_scheduler", "TinyGo scheduler", "runtime", "TinyGo", High),
    ]
};

const ASSEMBLYSCRIPT_RUNTIME: [&str; 10] = [
    "__new",
    "__pin",
    "__unpin",
    "__collect",
    "__rtti_base",
    "__setArgumentsLength",
    "__alloc",
    "__retain",
    "__release",
    "__instanceof",
];

const LINKER_SYMBOLS: [&str; 14] = [
    "__wasm_call_ctors",
    "__heap_base",
    "__data_end",
    "__dso_handle",
    "__stack_pointer",
    "__indirect_function_table",
    "__wasm_apply_data_relocs",
    "__global_base",
    "__memory_base",
    "__table_base",
    "__stack_low",
    "__stack_high",
    "__heap_end",
    "__tls_base",
];

const GO_STD: [&str; 19] = [
    "fmt.",
    "strings.",
    "strconv.",
    "sync.",
    "sync/",
    "sort.",
    "errors.",
    "reflect.",
    "unicode/",
    "unicode.",
    "encoding/",
    "internal/",
    "math.",
    "math/",
    "os.",
    "time.",
    "io.",
    "bytes.",
    "bufio.",
];

/// What a wasm-bindgen import name calls in JavaScript: the name between
/// `__wbg_` and the trailing hash, or the whole rest when there is no hash.
fn bindgen_target(rest: &str) -> &str {
    if let Some((head, hash)) = rest.rsplit_once('_')
        && (8..=16).contains(&hash.len())
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !head.is_empty()
    {
        return head;
    }
    rest
}

/// What a suggestion says about a function: its category, the library it
/// belongs to and how strongly the cited record supports it.
#[derive(Clone, Copy)]
struct Kind(&'static str, &'static str, Confidence);

/// The record a suggestion or conclusion rests on.
struct Site<'a> {
    function: Option<u32>,
    source: &'static str,
    offset: usize,
    shown: &'a str,
}

/// A matched rule: the toolchain it supports, if any, and the label.
type Rule = (Option<(&'static str, Confidence)>, String, Kind);

pub(super) fn tool(id: &'static str, confidence: Confidence) -> Option<(&'static str, Confidence)> {
    Some((id, confidence))
}

pub(super) fn text(value: &str) -> String {
    bounded(value, LABEL_TEXT_BYTES)
}

pub(super) struct Labeler<'a> {
    pub(super) suggestions: Vec<Suggestion>,
    /// Hashes of the labels each function already has, so a function that
    /// is both exported and named under one name gets its label once.
    pub(super) per_function: HashMap<u32, Vec<u64>>,
    /// Labels a function had past `MAX_SUGGESTIONS_PER_FUNCTION`.
    pub(super) beyond_per_function: usize,
    /// The producers section declares C or C++.
    pub(super) cpp_declared: bool,
    pub(super) conclusions: &'a mut Conclusions,
}

fn label_hash(label: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    label.hash(&mut hasher);
    hasher.finish()
}

impl Labeler<'_> {
    fn suggest(&mut self, site: &Site<'_>, label: String, kind: Kind) {
        let Some(function) = site.function else {
            return;
        };
        let hash = label_hash(&label);
        let labels = self.per_function.entry(function).or_default();
        if labels.contains(&hash) {
            return;
        }
        if labels.len() >= MAX_SUGGESTIONS_PER_FUNCTION {
            self.beyond_per_function += 1;
            return;
        }
        labels.push(hash);
        self.suggestions.push(Suggestion {
            function,
            label,
            category: kind.0,
            library: kind.1,
            confidence: kind.2,
            source: site.source,
            byte_offset: site.offset,
        });
    }

    fn conclude(&mut self, site: &Site<'_>, id: &'static str, confidence: Confidence) {
        let evidence = Evidence {
            source: site.source,
            byte_offset: site.offset,
            detail: format!("{} {}", site.source, site.shown),
            function_index: site.function,
        };
        self.conclusions.add(id, confidence, evidence);
    }

    fn apply(&mut self, site: &Site<'_>, rule: Option<Rule>) {
        if let Some((toolchain, label, kind)) = rule {
            if let Some((id, confidence)) = toolchain {
                self.conclude(site, id, confidence);
            }
            if !label.is_empty() {
                self.suggest(site, label, kind);
            }
        }
    }

    /// Imports name their host module, which most toolchains fix.
    pub(super) fn import(&mut self, import: &Import<'_>) {
        use Confidence::{High, Medium};
        let (module, name) = (import.module, import.name);
        let shown = text(&format!("{module}.{name}"));
        let site = Site {
            function: import.function,
            source: "import",
            offset: import.offset,
            shown: &shown,
        };
        let bindgen_module = matches!(
            module,
            "wbg" | "__wbindgen_placeholder__" | "__wbindgen_externref_xform__"
        );
        let rule: Option<Rule> = if let Some(rest) = name.strip_prefix("__wbg_") {
            let label = format!("JS glue: {}", text(bindgen_target(rest)));
            Some((
                tool("wasm_bindgen", High),
                label,
                Kind("js_glue", "wasm-bindgen", High),
            ))
        } else if let Some(rest) = name.strip_prefix("__wbindgen_") {
            let label = format!("wasm-bindgen intrinsic: {}", text(rest));
            Some((
                tool("wasm_bindgen", High),
                label,
                Kind("runtime", "wasm-bindgen", High),
            ))
        } else if bindgen_module {
            let label = format!("JS glue: {}", text(name));
            Some((
                tool("wasm_bindgen", High),
                label,
                Kind("js_glue", "wasm-bindgen", Medium),
            ))
        } else {
            match module {
                "wasi_snapshot_preview1" | "wasi_unstable" => {
                    let label = format!("WASI {}", text(name));
                    Some((tool("wasi", High), label, Kind("wasi", "WASI", High)))
                }
                "gojs" | "go" => Some(match name.strip_prefix("syscall/js.") {
                    Some(rest) => {
                        let label = format!("Go syscall/js bridge: {}", text(rest));
                        (tool("go", High), label, Kind("js_glue", "Go", High))
                    }
                    None => {
                        let label = format!("Go runtime host call: {}", text(name));
                        (tool("go", High), label, Kind("runtime", "Go", High))
                    }
                }),
                "dotnet" => {
                    let label = format!(".NET runtime import: {}", text(name));
                    Some((tool("dotnet", High), label, Kind("runtime", ".NET", High)))
                }
                "js_code" => {
                    let label = format!("Kotlin js() code: {}", text(name));
                    Some((
                        tool("kotlin", Medium),
                        label,
                        Kind("js_glue", "Kotlin/Wasm", Medium),
                    ))
                }
                "dart2wasm" => {
                    let label = format!("Dart JS interop: {}", text(name));
                    Some((tool("dart", High), label, Kind("js_glue", "Dart", High)))
                }
                "wasm:js-string" => {
                    let label = format!("JS String Builtin: {}", text(name));
                    Some((None, label, Kind("js_glue", "JS String Builtins", High)))
                }
                _ => Self::host_import(module, name),
            }
        };
        self.apply(&site, rule);
    }

    /// Imports from a shared host module such as `env`, named by convention.
    fn host_import(module: &str, name: &str) -> Option<Rule> {
        use Confidence::{High, Low, Medium};
        let emscripten = |label: String, category, confidence| {
            Some((
                tool("emscripten", confidence),
                label,
                Kind(category, "Emscripten", confidence),
            ))
        };
        if name.starts_with("emscripten_") || name.starts_with("_emscripten_") {
            emscripten(
                format!("Emscripten runtime: {}", text(name)),
                "runtime",
                High,
            )
        } else if let Some(rest) = name.strip_prefix("__syscall_") {
            emscripten(
                format!("Emscripten syscall: {}", text(rest)),
                "syscall",
                High,
            )
        } else if name.starts_with("_embind_") || name.starts_with("_emval_") {
            emscripten(
                format!("Emscripten embind: {}", text(name)),
                "js_glue",
                High,
            )
        } else if let Some(rest) = name.strip_prefix("invoke_") {
            emscripten(
                format!("Emscripten invoke wrapper: {}", text(rest)),
                "runtime",
                Medium,
            )
        } else if let Some(rest) = name.strip_prefix("syscall/js.") {
            let label = format!("TinyGo syscall/js bridge: {}", text(rest));
            Some((
                tool("tinygo", Medium),
                label,
                Kind("js_glue", "TinyGo", Medium),
            ))
        } else if name.starts_with("mono_wasm_") {
            let label = format!(".NET runtime import: {}", text(name));
            Some((
                tool("dotnet", Medium),
                label,
                Kind("runtime", ".NET", Medium),
            ))
        } else if module == "env" && matches!(name, "abort" | "trace" | "seed") {
            let label = match name {
                "abort" => "Abort handler (AssemblyScript names it env.abort)",
                "trace" => "AssemblyScript trace",
                _ => "AssemblyScript random seed",
            };
            let kind = Kind("runtime", "AssemblyScript", Low);
            Some((tool("assemblyscript", Low), label.into(), kind))
        } else if name.starts_with("__cxa_") {
            let label = format!("C++ ABI: {}", text(name));
            Some((None, label, Kind("runtime", "C++ ABI", Medium)))
        } else {
            None
        }
    }

    /// Exports and name-section names share one vocabulary.
    pub(super) fn symbol(
        &mut self,
        name: &str,
        function: Option<u32>,
        source: &'static str,
        offset: usize,
    ) {
        use Confidence::{Low, Medium};
        let shown = text(name);
        let site = Site {
            function,
            source,
            offset,
            shown: &shown,
        };
        let exact = EXACT.iter().find(|(exact, ..)| *exact == name);
        if let Some((_, label, category, library, confidence)) = exact {
            let toolchain = match *library {
                "wasm-bindgen" => tool("wasm_bindgen", *confidence),
                "Rust" => tool("rust", *confidence),
                "Emscripten" => tool("emscripten", *confidence),
                "TinyGo" => tool("tinygo", *confidence),
                _ => None,
            };
            let kind = Kind(category, library, *confidence);
            self.apply(&site, Some((toolchain, (*label).into(), kind)));
        }
        if LINKER_SYMBOLS.contains(&name) {
            self.conclude(&site, "llvm_wasm_ld", Medium);
        }
        if ASSEMBLYSCRIPT_RUNTIME.contains(&name) {
            let label = format!("AssemblyScript runtime: {}", text(name));
            let kind = Kind("runtime", "AssemblyScript", Medium);
            self.apply(&site, Some((tool("assemblyscript", Medium), label, kind)));
        }
        if name == "getsp" {
            let kind = Kind("runtime", "Go", Medium);
            let label = "Go stack pointer helper".into();
            self.apply(&site, Some((tool("go", Medium), label, kind)));
        }
        if (name == "_start" || name == "_initialize") && source == "export" {
            self.conclude(&site, "wasi", Low);
        }
        // An exactly named symbol already carries its most specific label.
        if exact.is_none() {
            let rule = Self::symbol_rule(name, source, self.cpp_declared);
            self.apply(&site, rule);
        }
        // The most specific algorithm a name mentions: `sha2::sha256` is SHA-256.
        let algorithm = tokens(name)
            .iter()
            .filter_map(|token| ALGORITHM_TOKENS.iter().find(|(key, ..)| key == token))
            .max_by_key(|(key, ..)| key.len());
        if let Some((_, algorithm, category)) = algorithm {
            let label = format!("Name suggests {algorithm}");
            self.suggest(&site, label, Kind(category, "name", Low));
        }
    }

    /// Prefix and namespace rules for an export or a name-section name.
    fn symbol_rule(name: &str, source: &'static str, cpp_declared: bool) -> Option<Rule> {
        use Confidence::{High, Low, Medium};
        let named = |id, confidence, label: String, kind| Some((tool(id, confidence), label, kind));
        if let Some(rest) = name.strip_prefix("__wbindgen_") {
            let label = format!("wasm-bindgen runtime: {}", text(rest));
            named(
                "wasm_bindgen",
                High,
                label,
                Kind("runtime", "wasm-bindgen", High),
            )
        } else if let Some(rest) = name.strip_prefix("__wbg_") {
            let label = match rest.strip_suffix("_free") {
                Some(object) => format!("wasm-bindgen object destructor: {}", text(object)),
                None => format!("wasm-bindgen glue: {}", text(bindgen_target(rest))),
            };
            named(
                "wasm_bindgen",
                High,
                label,
                Kind("export_glue", "wasm-bindgen", High),
            )
        } else if name.starts_with("emscripten_") || name.starts_with("_emscripten_") {
            let confidence = if source == "export" { High } else { Medium };
            let label = format!("Emscripten runtime: {}", text(name));
            named(
                "emscripten",
                confidence,
                label,
                Kind("runtime", "Emscripten", High),
            )
        } else if name.starts_with("dynCall_") {
            let label = format!("Emscripten dynCall thunk: {}", text(name));
            named(
                "emscripten",
                High,
                label,
                Kind("runtime", "Emscripten", High),
            )
        } else if let Some(rest) = name.strip_prefix("asyncify_") {
            let label = format!("Binaryen Asyncify: {}", text(rest));
            named("asyncify", High, label, Kind("runtime", "Binaryen", High))
        } else if name.starts_with("emmalloc_") {
            let label = format!("Emscripten emmalloc: {}", text(name));
            named(
                "emscripten",
                Medium,
                label,
                Kind("allocator", "Emscripten", High),
            )
        } else if name.starts_with("mono_wasm_")
            || (source == "export" && name.starts_with("mono_"))
        {
            let label = format!(".NET runtime: {}", text(name));
            named("dotnet", Medium, label, Kind("runtime", ".NET", Medium))
        } else if name.starts_with("__wasi_") || name.starts_with("__wasilibc_") {
            let label = format!("wasi-libc: {}", text(name));
            named(
                "wasi_libc",
                Medium,
                label,
                Kind("libc", "wasi-libc", Medium),
            )
        } else if let Some(path) = name.strip_prefix("~lib/") {
            let category = if path.starts_with("rt/") {
                "runtime"
            } else {
                "std"
            };
            let label = format!("AssemblyScript std library: {}", text(path));
            named(
                "assemblyscript",
                High,
                label,
                Kind(category, "AssemblyScript", High),
            )
        } else if let Some(rest) = name.strip_prefix("syscall/js.") {
            let label = format!("Go syscall/js: {}", text(rest));
            named("go", Medium, label, Kind("js_glue", "Go", Medium))
        } else if name.starts_with("runtime.") {
            let label = format!("Go runtime: {}", text(name));
            named("go", Medium, label, Kind("runtime", "Go", Medium))
        } else if name.starts_with("crypto/") {
            let label = format!("Go crypto library: {}", text(name));
            Some((None, label, Kind("crypto", "Go", Medium)))
        } else if GO_STD.iter().any(|prefix| name.starts_with(prefix)) && !name.contains("::") {
            let label = format!("Go standard library: {}", text(name));
            Some((None, label, Kind("std", "Go", Low)))
        } else if ["_ZNSt3__", "_ZNKSt3__", "std::__1::", "std::__2::"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            let label = "libc++ standard library".into();
            named("c_cpp", Medium, label, Kind("std", "libc++", Medium))
        } else {
            let (crate_name, certain) = rust_crate(name);
            // A module whose producers declare C or C++ explains a namespace
            // like `std::` or `log::` without a hash as C++.
            if !certain && cpp_declared {
                return None;
            }
            let confidence = if certain { High } else { Medium };
            match crate_name {
                Some(crate_name) => {
                    let category = match crate_name {
                        "core" | "alloc" | "std" | "compiler_builtins" => "std",
                        "dlmalloc" | "wee_alloc" => "allocator",
                        "wasm_bindgen" | "js_sys" | "web_sys" => "js_glue",
                        _ => "library",
                    };
                    let label = format!("Rust {crate_name} library");
                    named(
                        "rust",
                        confidence,
                        label,
                        Kind(category, "Rust", confidence),
                    )
                }
                // A certainly-Rust symbol of a crate this table does not
                // know supports the toolchain but labels nothing.
                None if certain => Some((tool("rust", High), String::new(), Kind("", "", High))),
                None => None,
            }
        }
    }
}
