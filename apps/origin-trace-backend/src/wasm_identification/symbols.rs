//! Reading symbol names: Rust legacy and v0 manglings and demangled paths,
//! told apart from C++ names, the crate a symbol belongs to, and the tokens a
//! name splits into.
const RUST_CRATES: [&str; 18] = [
    "core",
    "alloc",
    "std",
    "compiler_builtins",
    "dlmalloc",
    "wee_alloc",
    "hashbrown",
    "wasm_bindgen",
    "js_sys",
    "web_sys",
    "serde",
    "serde_json",
    "getrandom",
    "rand",
    "rand_core",
    "console_error_panic_hook",
    "once_cell",
    "log",
];

/// Segments of a legacy-mangled name (`_ZN...E`) that ends at its `E`. An
/// Itanium function name carries parameter types after the `E`
/// (`_ZN4core6Engine4stepEv`), which no Rust legacy symbol does, so such a
/// name is not read as one.
fn mangled_segments(name: &str) -> Option<Vec<&str>> {
    let mut rest = name
        .strip_prefix("_ZN")
        .or_else(|| name.strip_prefix("__ZN"))?;
    let mut segments = Vec::new();
    loop {
        if rest == "E" {
            return (!segments.is_empty()).then_some(segments);
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || segments.len() >= 64 {
            return None;
        }
        let length: usize = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        if rest.len() < length || !rest.is_char_boundary(length) {
            return None;
        }
        segments.push(&rest[..length]);
        rest = &rest[length..];
    }
}

fn rust_hash(segment: &str) -> bool {
    segment.len() == 17
        && segment.starts_with('h')
        && segment[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The crate a Rust symbol belongs to, from its legacy mangling or its
/// demangled path, and whether the symbol is certainly Rust. A mangled name
/// counts only with its `17h<hash>` segment: a C++ namespace that happens to
/// be called `core` or `log` names no crate.
///
/// A legacy name may carry the `.llvm.<n>` suffix LLVM adds to promoted
/// local symbols. A v0 name (`_R...`) is always Rust. A demangled name
/// without its `::h<hash>` tail that has a parameter list, a `const`
/// qualifier or a destructor is C++ as wasm-ld writes it into the name
/// section, so it names no crate.
pub(super) fn rust_crate(name: &str) -> (Option<&str>, bool) {
    let name = match name.rfind(".llvm.") {
        Some(at)
            if at + 6 < name.len()
                && name[at + 6..].bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            &name[..at]
        }
        _ => name,
    };
    if let Some(found) = v0_symbol(name) {
        let known =
            found.and_then(|found| RUST_CRATES.iter().find(|known| **known == found).copied());
        return (known, true);
    }
    if let Some(segments) = mangled_segments(name) {
        if !segments.last().is_some_and(|last| rust_hash(last)) {
            return (None, false);
        }
        let first = segments[0]
            .trim_start_matches('_')
            .trim_start_matches("$LT$");
        let first = first.split("..").next().unwrap_or(first);
        let known = RUST_CRATES.iter().find(|known| **known == first).copied();
        return (known, true);
    }
    if name.starts_with("_Z") {
        return (None, false);
    }
    let certain = name.rsplit("::").next().is_some_and(rust_hash) && name.contains("::");
    let Some(outside) = outside_angles(name) else {
        // Unbalanced brackets, as C++ `operator<` leaves them, are no Rust path.
        return (None, certain);
    };
    if !certain && (outside.contains('(') || outside.ends_with(" const") || outside.contains('~')) {
        return (None, false);
    }
    let known = demangled_paths(name)
        .into_iter()
        .filter(|path| path.contains("::"))
        .find_map(|path| {
            let crate_name = path.split("::").next().unwrap_or("");
            RUST_CRATES
                .iter()
                .find(|known| **known == crate_name)
                .copied()
        });
    (known, certain)
}

/// The text of `name` outside every `<...>`, or `None` when the brackets do
/// not balance. Rust generic arguments hold parentheses that are no parameter
/// list (`drop_in_place<(String, u32)>`, `<() as Debug>`, `Fn(u8) -> u8`), so
/// the C++ parameter-list rule reads only what is outside them.
fn outside_angles(name: &str) -> Option<String> {
    let mut depth = 0usize;
    let mut out = String::new();
    let mut characters = name.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '-' if characters.peek() == Some(&'>') => {
                characters.next();
                if depth == 0 {
                    out.push_str("->");
                }
            }
            '<' => depth += 1,
            '>' => depth = depth.checked_sub(1)?,
            _ if depth == 0 => out.push(character),
            _ => {}
        }
    }
    (depth == 0).then_some(out)
}

fn trim_path(path: &str) -> &str {
    let mut path = path.trim();
    loop {
        let next = path
            .trim_start_matches('&')
            .trim_start_matches("mut ")
            .trim_start_matches("dyn ");
        if next == path {
            return path;
        }
        path = next;
    }
}

/// The paths a demangled Rust name names a crate by: for `<X as Trait>::f`
/// the trait's path, then the self type's; otherwise the name itself. A
/// leading `&`, `mut ` or `dyn ` is not part of a path.
fn demangled_paths(name: &str) -> Vec<&str> {
    let Some(inner) = name.strip_prefix('<') else {
        return vec![trim_path(name)];
    };
    // The first `<...>` group, balanced, ending before its `>`.
    let mut depth = 1usize;
    let mut close = None;
    let bytes = inner.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'-' if bytes.get(at + 1) == Some(&b'>') => at += 1,
            b'<' => depth += 1,
            b'>' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(at);
                    break;
                }
            }
            _ => {}
        }
        at += 1;
    }
    let Some(close) = close else {
        return Vec::new();
    };
    let group = &inner[..close];
    // Only the ` as ` outside any nested `<...>` separates self type from
    // trait: `<<Vec<u8> as Deref>::Target as alloc::Foo>` names alloc.
    let mut depth = 0usize;
    let mut split = None;
    let bytes = group.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'-' if bytes.get(at + 1) == Some(&b'>') => at += 1,
            b'<' => depth += 1,
            b'>' => depth = depth.saturating_sub(1),
            b' ' if depth == 0 && group[at..].starts_with(" as ") => {
                split = Some(at);
                break;
            }
            _ => {}
        }
        at += 1;
    }
    match split {
        Some(split) => vec![trim_path(&group[split + 4..]), trim_path(&group[..split])],
        None => vec![trim_path(group)],
    }
}

/// A Rust v0 symbol (`_R` and a path tag) and, when one parses, its crate:
/// the identifier after a crate root `C` and its optional `s<base62>_`
/// disambiguator. A closure (`NC`) or an impl disambiguator (`XsC_`) can put
/// a `C` before the crate root, so each `C` is tried until one parses. `_R`
/// must be followed by a path tag, so a C name such as `_ReadFile` is not
/// read as one; any name that is one is certainly Rust, crate or not.
fn v0_symbol(name: &str) -> Option<Option<&str>> {
    let rest = name
        .strip_prefix("_R")
        .or_else(|| name.strip_prefix("__R"))?;
    if !rest.starts_with(['C', 'N', 'M', 'X', 'Y', 'I', 'B']) {
        return None;
    }
    Some(
        rest.match_indices('C')
            .find_map(|(at, _)| crate_root(&rest[at + 1..])),
    )
}

/// The crate name of a v0 crate root, read from just after its `C`.
fn crate_root(after: &str) -> Option<&str> {
    let mut at = 0;
    if after.starts_with('s') {
        // A disambiguator is a base-62 u64, at most 11 digits, then `_`.
        // Looking no further keeps a crafted name of many `Cs` linear, since
        // every `C` of the name is tried as a root.
        at += after.bytes().take(13).position(|b| b == b'_')? + 1;
    }
    let digits = after[at..].bytes().take_while(u8::is_ascii_digit).count();
    let length: usize = after[at..at + digits].parse().ok()?;
    at += digits;
    if after[at..].starts_with('_') {
        at += 1;
    }
    // A crafted length near usize::MAX must not overflow the end.
    after
        .get(at..at.checked_add(length)?)
        .filter(|crate_name| !crate_name.is_empty())
}

/// Lowercased alphanumeric tokens, split at punctuation and at a lowercase
/// to uppercase step, so `sha256Update` and `crypto/sha256.block` both
/// yield `sha256`.
pub(super) fn tokens(name: &str) -> Vec<String> {
    let source = mangled_segments(name).map_or_else(|| name.to_owned(), |parts| parts.join(" "));
    let mut out = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for character in source.chars() {
        if !character.is_ascii_alphanumeric() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            previous_lower = false;
            continue;
        }
        if character.is_ascii_uppercase() && previous_lower && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
        current.push(character.to_ascii_lowercase());
        if out.len() >= 64 {
            break;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}
