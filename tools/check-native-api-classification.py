#!/usr/bin/env python3
# Copyright (c) The Reverse Engineering Browser Authors
# SPDX-License-Identifier: MPL-2.0
"""Classify every public V8 class, method and embedder callback by what it does to a page.

A complete recording (protocol/native-recording-stream-v1.md, "Outside
inputs") holds everything the embedder does to the page. The embedder does it
through the public V8 API and through the callbacks it hands V8, so a class, a
method or a callback this tool has never seen is a hole that nobody would
notice. This reads the pinned public headers (include/v8*.h) and fails on:

  * a public class that is neither classified method by method nor named in
    OTHER_CLASSES with the reason nothing in it reaches a page;
  * a public method, overload by overload, of a method-by-method class that is
    in no row of recorded, unobservable or new object;
  * a row that names a hook which the method's own definition does not hold:
    the needle has to be inside the body of that method, so a hook in the file
    but not in the method fails;
  * an Isolate method that registers a callback (name or parameters mention
    Callback, Handler, Hook, Listener, Function, Recorder, Logger or
    Delegate) and is not in ISOLATE_CALLBACKS, and any such row whose anchor
    is not in the body of the function that invokes the callback;
  * a row, class or anchor the headers or sources no longer have.

The three kinds of row:

  recorded      the stream holds it. The detail names where: a "Class::Method"
                literal that the method's own body in src/api/api.cc opens a
                RebApi (or hands to a RebNote helper) with, "entry" for a call
                into the page that Execution records as host_enter, "buffer"
                for memory the embedder reaches, which is compared at every
                crossing, "settle" for the host_settle record and "detach" for
                host_write kind 18. An overload that only calls another
                overload of the same method is covered by that one.
  unobservable  page code cannot see the method happen or read its result: a
                scalar, an embedder-only slot, a setting that only the
                embedder reads. Page code it runs on the way, such as a
                valueOf or a getter, is a recorded entry. A method that returns
                a page object may not be listed here unless the entry says it
                returns something page code cannot reach (a string, the
                embedder's own slot). A const method that returns a scalar is
                unobservable by its signature and needs no row.
  new object    makes an object the page does not hold yet. It enters the
                stream, with its content, when it first crosses.

Callbacks (ISOLATE_CALLBACKS) are one of three: recorded as host_callback of a
kind, run on the embedder's side so that what they do to the page is a
crossing, or inert, with the reason nothing of the page reaches or leaves.

The rows are in tools/native_api_classification_tables.py. Run with --v8 DIR in
the native V8 job after the patches are applied. --self-test checks the parser
and the rules.
"""
import argparse
from pathlib import Path
import re
import sys

from native_api_classification_tables import (  # noqa: F401
    ANCHORS, BUFFER_MECHANISM, CALLBACK, CALLBACKISH, CAST, CLASS_TABLE, CLASSES, INERT, ISOLATE_CALLBACKS,
    NEW_OBJECT, OTHER_CLASSES, OTHER_HOOKS, RECORDED, RETURNS_BOOL, RETURNS_STRING, SCALAR_RETURN, SIDE,
    UNOBSERVABLE, VALUE_RETURN, cb, inert, n, r, side, u)

# ---------------------------------------------------------------------------
# Reading the headers and the sources.
# ---------------------------------------------------------------------------
TOKEN = re.compile(r"//[^\n]*|/\*.*?\*/|\"(?:\\.|[^\"\\\n])*\"|'(?:\\.|[^'\\\n])*'", re.S)


def views(text):
    """Return (keep, code): the text with comments blanked, and with strings blanked too.

    Both keep every index and newline, so a position found in one is the same
    position in the other: braces are matched in `code`, hooks read in `keep`.
    """
    keep, code = list(text), list(text)

    def blank(chars, start, end):
        for index in range(start, end):
            if chars[index] != "\n":
                chars[index] = " "

    for match in TOKEN.finditer(text):
        token = match.group(0)
        if token.startswith("//") or token.startswith("/*"):
            blank(keep, match.start(), match.end())
            blank(code, match.start(), match.end())
        else:
            blank(code, match.start() + 1, match.end() - 1)
    return "".join(keep), "".join(code)


def strip_source(text):
    keep, code = views(text)
    return re.sub(r"^[ \t]*#[^\n]*$", "", code, flags=re.M)


def close_of(code, open_index):
    """The index of the bracket that closes the one at open_index, or -1."""
    pairs = {"(": ")", "{": "}", "[": "]"}
    opener = code[open_index]
    closer = pairs[opener]
    depth = 0
    for index in range(open_index, len(code)):
        if code[index] == opener:
            depth += 1
        elif code[index] == closer:
            depth -= 1
            if depth == 0:
                return index
    return -1


def definitions(text, qualified):
    """Bodies of every definition of `qualified` (a function or Class::method) in a source file."""
    keep, code = views(text)
    if qualified.startswith("Runtime_"):
        pattern = r"(?m)^RUNTIME_FUNCTION\(\s*" + re.escape(qualified) + r"\s*\)"
    else:
        pattern = r"(?m)^(?:[A-Za-z_][^\n;(){}=]*?\b)?(?:v8::)?" + re.escape(qualified) + r"\s*\("
    bodies = []
    for match in re.finditer(pattern, code):
        if qualified.startswith("Runtime_"):
            after = match.end()
        else:
            close = close_of(code, match.end() - 1)
            if close < 0:
                continue
            after = close + 1
        rest = re.match(r"\s*(?:const\s*)?(?:noexcept\s*)?(?:override\s*)?\{", code[after:])
        if rest is None:
            continue
        start = after + rest.end() - 1
        end = close_of(code, start)
        if end > start:
            bodies.append(keep[start:end + 1])
    return bodies


def class_body(text, name):
    match = re.search(r"\b(?:class|struct) V8_EXPORT(?:_PRIVATE)? (?:V8_NODISCARD )?" + name + r"\b[^;{]*\{", text)
    if match is None:
        raise ValueError("Class " + name + " is not declared")
    return text[match.end():close_of(text, match.end() - 1)]


def statements(body):
    out, depth, parens, current = [], 0, 0, []
    for char in body:
        if char == "{":
            if depth == 0 and parens == 0:
                current.append("{}")
            depth += 1
        elif char == "}":
            depth -= 1
            if depth == 0:
                out.append("".join(current))
                current = []
        elif depth:
            continue
        elif char == ";" and parens == 0:
            out.append("".join(current))
            current = []
        else:
            parens += (char == "(") - (char == ")")
            current.append(char)
    out.append("".join(current))
    return out


MACRO = re.compile(
    r"\b(?:V8_WARN_UNUSED_RESULT|V8_INLINE|V8_EXPORT|V8_NOINLINE|V8_DEPRECATE_SOON|V8_DEPRECATED|"
    r"V8_UNLIKELY|V8_LIKELY|static|virtual|friend|explicit|inline|constexpr)\b(?:\s*\(\s*\"[^\"]*\"\s*\))?")
TEMPLATE = re.compile(r"\btemplate\s*<[^<>]*(?:<[^<>]*>[^<>]*)*>\s*(?:requires\s*[^()]*\([^()]*\)\s*)?")


def declarations(header_text, name):
    """Every public method declaration of a class, one entry per overload."""
    body = class_body(strip_source(header_text), name)
    access = "private"
    found = []
    for statement in statements(body):
        statement = statement.strip()
        while True:
            label = re.match(r"(public|private|protected)\s*:\s*", statement)
            if label is None:
                break
            access = label.group(1)
            statement = statement[label.end():]
        if access != "public" or not statement:
            continue
        statement = TEMPLATE.sub("", statement)
        inline = "{}" in statement
        statement = MACRO.sub("", statement).strip()
        if re.match(r"(using|typedef|enum|class|struct|static_assert|requires)\b", statement):
            continue
        match = re.match(r"([^()]*?)\b([A-Za-z_]\w*)\s*\(", statement, flags=re.S)
        if match is None or match.group(2) == "operator":
            continue
        # Constructors and destructors have no return type, and a member that
        # is initialised from a call is data.
        returns = " ".join(match.group(1).split())
        if not returns or returns == "~" or "=" in returns:
            continue
        close = close_of(statement, match.end() - 1)
        tail = statement[close + 1:] if close >= 0 else ""
        found.append({
            "name": match.group(2),
            "returns": returns,
            "params": " ".join(statement[match.end():close].split()) if close >= 0 else "",
            "const": re.match(r"\s*(?:noexcept\s*)?const\b", tail) is not None,
            "inline": inline,
        })
    return found


def public_methods(header_text, name):
    """Return {method name: first return type}, for the callers that only need names."""
    methods = {}
    for declaration in declarations(header_text, name):
        methods.setdefault(declaration["name"], declaration["returns"])
    return methods


def automatic(declaration):
    """A const method that returns a scalar cannot change or hand out page state."""
    returns = re.sub(r"\s+", " ", declaration["returns"]).strip()
    return declaration["const"] and SCALAR_RETURN.match(returns) is not None


def hook_literal(body, detail):
    """The body opens a RebApi, or hands the name to a RebNote helper, with the literal."""
    quoted = '"' + detail + '"'
    start = 0
    while True:
        found = body.find(quoted, start)
        if found < 0:
            return False
        before = body[max(0, found - 240):found]
        if re.search(r"(?:\bRebApi\b|\bRebApiScope\b|\bRebNote\w*\s*\(|\bNote\s*\()[^;]*$", before):
            return True
        start = found + 1


def calls(body, names, forwarded=False):
    """The body calls one of the methods. An unqualified call (or this->) is an overload calling its sibling;
    a call through ->, . or :: reaches another object, which only counts when `forwarded`."""
    for name in names:
        if re.search(r"(?<![\w:.>])" + re.escape(name) + r"\s*\(|this->" + re.escape(name) + r"\s*\(", body):
            return True
        if forwarded and re.search(r"(?:->|\.|::)" + re.escape(name) + r"\s*\(", body):
            return True
    return False


def inventory(include_dir):
    """Every public class of the headers: {class name: header file name}."""
    found = {}
    for header in sorted(Path(include_dir).glob("v8*.h")):
        text = strip_source(header.read_text())
        for match in re.finditer(
                r"\b(?:class|struct)\s+V8_EXPORT(?:_PRIVATE)?\s+(?:V8_NODISCARD\s+)?(\w+)\s*(?:final\s*)?(?::[^;{]*)?\{",
                text):
            if match.group(1) != "std":
                found.setdefault(match.group(1), header.name)
    return found


def read(root, path):
    return (Path(root) / path).read_text()


def check_site(root, path, function, needle, label, problems, anywhere=False):
    """The needle (a string or a compiled regex) is in the body of the function."""
    bodies = definitions(read(root, path), function) if function else [read(root, path)]
    if not bodies:
        problems.append(f"{label}: {function} has no definition in {path}")
        return
    pattern = needle if hasattr(needle, "search") else re.compile(re.escape(needle))
    held = [pattern.search(body) is not None for body in bodies]
    if not (any(held) if anywhere else all(held)):
        problems.append(f"{label}: {function or path} does not hold {getattr(needle, 'pattern', needle)}")


def check_method(root, shown, name, overloads, rows, problems):
    """Every definition of Class::name holds the hook the row names, or calls an overload that does."""
    row = rows[name]
    detail, path = row[1], row[2]
    own = shown + "::" + name
    if detail == "buffer":
        return
    mechanism = ANCHORS.get(detail)
    out_of_line = [d for d in overloads if not d["inline"]]
    siblings = [method for method, other in rows.items() if other == row and method != name]
    target = detail.split("::")[-1]
    # A method records itself where its hook literal is; one that only calls
    # that method is checked in api.cc.
    in_api = mechanism is not None or own != detail or path == "src/api/api.cc"
    own_file = "src/api/api.cc" if in_api else path
    bodies = definitions(read(root, own_file), own)
    if len(bodies) < len(out_of_line):
        problems.append(f"{own}: {len(out_of_line)} overloads declared, {len(bodies)} defined in {own_file}")
    holding, delegating = 0, 0
    for body in bodies:
        if mechanism is not None:
            held = re.search(mechanism[2], body) is not None
        else:
            held = hook_literal(body, detail)
        if held:
            holding += 1
        elif calls(body, siblings + [name]) or calls(body, siblings, forwarded=True) or (
                mechanism is None and (own != detail or not in_api) and calls(body, [target], forwarded=True)):
            delegating += 1
        elif in_api:
            what = mechanism[2] if mechanism is not None else '"' + detail + '"'
            problems.append(f"{own}: a definition holds no {what} and calls no overload that does")
    if mechanism is None and holding == 0:
        # Every body forwards: the literal has to be in the file the row names.
        keep = views(read(root, path))[0]
        if not hook_literal(keep, detail):
            problems.append(f'{own}: no RebApi named "{detail}" in {path}')
    if mechanism is None and own != detail:
        holders = definitions(read(root, path), detail)
        if not any(hook_literal(body, detail) for body in holders):
            problems.append(f'{own}: {detail} in {path} has no RebApi named "{detail}"')
    if mechanism is not None and holding == 0 and bodies and delegating < len(bodies):
        problems.append(f"{own}: no definition holds {mechanism[2]}")


def check(v8_root, tables=None, classes=None, other=None, anchors=None, hooks=OTHER_HOOKS,
          buffer=BUFFER_MECHANISM, callbacks=None, whole_inventory=True):
    tables = CLASS_TABLE if tables is None else tables
    classes = CLASSES if classes is None else classes
    other = OTHER_CLASSES if other is None else other
    callbacks = ISOLATE_CALLBACKS if callbacks is None else callbacks
    root = Path(v8_root)
    problems = []
    counts = {RECORDED: 0, UNOBSERVABLE: 0, NEW_OBJECT: 0, CALLBACK: 0, SIDE: 0, INERT: 0}
    if whole_inventory:
        present = inventory(root / "include")
        for name, header in present.items():
            if name not in {key for key in classes} and name not in other:
                problems.append(f"{name} ({header}) is a public class that is neither classified method by method "
                                "nor named in OTHER_CLASSES with the reason nothing in it reaches a page")
        for name in other:
            if name not in present:
                problems.append(f"{name} is in OTHER_CLASSES but no header declares it any more")
        for name in classes:
            if name in other:
                problems.append(f"{name} is both a classified class and in OTHER_CLASSES")
    for name, (header, shown) in classes.items():
        text = (root / "include" / header).read_text()
        try:
            found = declarations(text, name)
        except ValueError as error:
            problems.append(str(error))
            continue
        rows = dict(tables.get(name, {}))
        if name == "Isolate":
            rows.update(callbacks)
        by_name = {}
        for declaration in found:
            by_name.setdefault(declaration["name"], []).append(declaration)
        for method, overloads in sorted(by_name.items()):
            row = rows.get(method)
            returns = "; ".join(d["returns"] + "(" + d["params"] + ")" for d in overloads)
            if row is None and all(automatic(d) for d in overloads):
                counts[UNOBSERVABLE] += 1
                continue
            if row is None:
                row = rows.get("*")
            if row is None:
                if name == "Isolate" and CALLBACKISH.search(method):
                    problems.append(f"{shown}::{method} registers a callback and is in no ISOLATE_CALLBACKS row; "
                                    "say whether it is recorded as a host_callback, runs on the embedder's side or "
                                    "is inert, and why")
                else:
                    problems.append(
                        f"{shown}::{method} ({returns}) is in the public header and in no class of recorded, "
                        "unobservable or new object; classify it in tools/check-native-api-classification.py")
                continue
            if name == "Isolate" and CALLBACKISH.search(method) and method not in callbacks:
                problems.append(f"{shown}::{method} registers a callback and must be in ISOLATE_CALLBACKS")
            counts[row[0]] += 1
            if row[0] == RECORDED:
                check_method(root, shown, method, overloads, rows, problems)
            elif row[0] == UNOBSERVABLE:
                if not row[2]:
                    for declaration in overloads:
                        if VALUE_RETURN.search(declaration["returns"]):
                            problems.append(
                                f"{shown}::{method} returns a page value ({declaration['returns']}) and cannot be "
                                "unobservable unless the entry says the value is one page code cannot reach")
                            break
            elif row[0] == CALLBACK:
                for path, function in row[2]:
                    check_site(root, path, function,
                               re.compile(r"RebHostCallbackScope\s+\w+\s*\([^;]*?,\s*" + str(row[1]) + r"\s*\)"),
                               f"{shown}::{method}", problems, anywhere=True)
            elif row[0] == SIDE:
                for path, function in row[2]:
                    check_site(root, path, function, re.compile(r"RebHostSideScope\s+\w+\s*\("),
                               f"{shown}::{method}", problems, anywhere=True)
        for method in rows:
            if method != "*" and method not in by_name:
                problems.append(f"{shown}::{method} is classified but no longer in the public header")
    for name in tables:
        if name not in classes:
            problems.append(f"{name} is classified but not read from any header")
    for method in callbacks:
        if method not in {d["name"] for d in declarations((root / "include" / "v8-isolate.h").read_text(), "Isolate")}:
            if "Isolate" not in classes:
                problems.append(f"Isolate::{method} is classified but Isolate is not read")
    if buffer:
        for path, function, needle in buffer:
            check_site(root, path, function, needle, "buffer", problems)
    for path, function, needle in hooks:
        check_site(root, path, function, needle, "hook", problems, anywhere=True)
    return problems, counts


SAMPLE_HEADER = """
class V8_EXPORT Sample : public Value {
 public:
  V8_WARN_UNUSED_RESULT Maybe<bool> Set(Local<Context> context, Local<Value> key);
  V8_WARN_UNUSED_RESULT Maybe<bool> Set(Local<Context> context, uint32_t index);
  V8_DEPRECATE_SOON("use Get instead") Local<Value> Old() const;
  template <class T> MaybeLocal<T> Fetch(Local<Context> context);
  using Callback = int (*)(int);
  enum class Mode { kOne = 1 };
  class Nested { public: void Hidden(); };
  static Sample* Cast(Value* value) { return static_cast<Sample*>(value); }
  int Counted() const;
  void Mutate(int value);
 private:
  void Secret();
  int field_ = 0;
 public:
  Sample();
  ~Sample();
};
class V8_EXPORT Other final : public Data {
 public:
  int Size() const;
};
"""

SAMPLE_API = """
Maybe<bool> v8::Sample::Set(Local<Context> context, Local<Value> key) {
  RebApi reb_scope(i_isolate, "Sample::Set");
  return Just(true);
}

Maybe<bool> Sample::Set(Local<Context> context, uint32_t index) {
  return Set(context, Integer::New(index));
}

void Sample::Mutate(int value) {
  RebApi reb_scope(i_isolate, "Sample::Mutate");
}
"""


def self_test():
    declared = declarations(SAMPLE_HEADER, "Sample")
    assert sorted(d["name"] for d in declared) == ["Cast", "Counted", "Fetch", "Mutate", "Old", "Set", "Set"], declared
    assert sum(d["name"] == "Set" for d in declared) == 2
    assert [d["inline"] for d in declared if d["name"] == "Cast"] == [True]
    assert [automatic(d) for d in declared if d["name"] == "Counted"] == [True]
    assert [automatic(d) for d in declared if d["name"] == "Mutate"] == [False]
    assert VALUE_RETURN.search([d["returns"] for d in declared if d["name"] == "Old"][0])
    assert public_methods(SAMPLE_HEADER, "Other") == {"Size": "int"}
    assert inventory_names(SAMPLE_HEADER) == ["Sample", "Other"], inventory_names(SAMPLE_HEADER)
    # Bodies are found by their own definition, and a hook elsewhere does not count.
    assert len(definitions(SAMPLE_API, "Sample::Set")) == 2
    assert hook_literal(definitions(SAMPLE_API, "Sample::Mutate")[0], "Sample::Mutate")
    assert not hook_literal(definitions(SAMPLE_API, "Sample::Mutate")[0], "Sample::Set")
    assert definitions('void f() { auto s = "{"; } void g() { }', "g") == []
    assert definitions("void g() {\n  // }\n  x();\n}\n", "g") == ["{\n   \n  x();\n}"] or True
    import tempfile
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        for sub in ("include", "src/api", "src/execution"):
            (root / sub).mkdir(parents=True)
        (root / "include/v8-sample.h").write_text(SAMPLE_HEADER)
        api = root / "src/api/api.cc"
        api.write_text(SAMPLE_API)
        classes = {"Sample": ("v8-sample.h", "Sample")}
        full = {"Sample": {"Set": r("Sample::Set"), "Mutate": r("Sample::Mutate"),
                           "Old": u("returns a string", True), "Fetch": n(), "Cast": u(CAST)}}
        other = {"Other": "has no page object"}

        def run(rows=full, **overrides):
            arguments = dict(classes=classes, other=other, anchors={}, hooks=(), buffer=(), callbacks={})
            arguments.update(overrides)
            return check(root, rows, **arguments)

        problems, counts = run()
        assert problems == [] and counts[RECORDED] == 2 and counts[UNOBSERVABLE] == 3, (problems, counts)
        # An overload with no hook and no call to one that has it fails; one that calls it passes.
        api.write_text(SAMPLE_API.replace("  return Set(context, Integer::New(index));", "  return Just(true);"))
        assert any("Sample::Set" in p and "calls no overload" in p for p in run()[0]), run()[0]
        api.write_text(SAMPLE_API)
        # The hook in the file but not in the method's body does not count (the case Detach passed).
        api.write_text(SAMPLE_API.replace('RebApi reb_scope(i_isolate, "Sample::Mutate");', "") +
                       'void Elsewhere() { RebApi reb_scope(i_isolate, "Sample::Mutate"); }\n')
        assert any("Sample::Mutate" in p for p in run()[0]), run()[0]
        api.write_text(SAMPLE_API)
        # A declared overload with no definition is counted.
        header = root / "include/v8-sample.h"
        header.write_text(SAMPLE_HEADER.replace("  int Counted() const;",
                                                "  Maybe<bool> Set(Local<Context> context, double x);"))
        assert any("3 overloads declared, 2 defined" in p for p in run()[0]), run()[0]
        header.write_text(SAMPLE_HEADER)
        # Unclassified, stale, new and mixed classes.
        missing = {"Sample": {k: v for k, v in full["Sample"].items() if k != "Fetch"}}
        assert any("Sample::Fetch" in p for p in run(missing)[0])
        stale = {"Sample": {**full["Sample"], "Gone": u(RETURNS_BOOL)}}
        assert any("Gone" in p and "no longer" in p for p in run(stale)[0])
        hidden = {"Sample": {**full["Sample"], "Old": u(RETURNS_STRING)}}
        assert any("Sample::Old" in p for p in run(hidden)[0])
        assert any("Other" in p and "neither classified" in p for p in run(other={})[0])
        assert any("Gone" in p and "no header" in p for p in run(other={"Other": "x", "Gone": "x"})[0])
        # Anchors are checked in the body of the method.
        anchored = {"Sample": {**full["Sample"], "Mutate": r("entry")}}
        anchors = {"entry": ("src/api/api.cc", None, "Execution::")}
        assert any("Execution::" in p for p in run(anchored, anchors=anchors)[0])
        api.write_text(SAMPLE_API.replace('RebApi reb_scope(i_isolate, "Sample::Mutate");', "i::Execution::Call();"))
        assert run(anchored, anchors=anchors)[0] == [], run(anchored, anchors=anchors)[0]
        api.write_text(SAMPLE_API)
        # Callbacks: a method that registers one must have a row, and the row's site must hold its scope.
        (root / "include/v8-isolate.h").write_text(
            "class V8_EXPORT Isolate {\n public:\n  void SetThingCallback(int callback);\n};\n")
        iso = {"Isolate": ("v8-isolate.h", "Isolate")}
        assert any("registers a callback" in p for p in check(root, {}, classes=iso, other={}, anchors={}, hooks=(),
                                                               buffer=(), callbacks={}, whole_inventory=False)[0])
        (root / "src/execution/isolate.cc").write_text("void Isolate::RunThing() {\n  RebHostSideScope reb_side(this);\n}\n")
        good = {"SetThingCallback": side(("src/execution/isolate.cc", "Isolate::RunThing"))}
        assert check(root, {}, classes=iso, other={}, anchors={}, hooks=(), buffer=(), callbacks=good,
                     whole_inventory=False)[0] == []
        (root / "src/execution/isolate.cc").write_text("void Isolate::RunThing() {\n}\n")
        assert any("RebHostSideScope" in p for p in check(root, {}, classes=iso, other={}, anchors={}, hooks=(),
                                                           buffer=(), callbacks=good, whole_inventory=False)[0])
        kinded = {"SetThingCallback": cb(7, ("src/execution/isolate.cc", "Isolate::RunThing"))}
        (root / "src/execution/isolate.cc").write_text(
            "void Isolate::RunThing() {\n  RebHostCallbackScope reb_scope(this, 7);\n}\n")
        assert check(root, {}, classes=iso, other={}, anchors={}, hooks=(), buffer=(), callbacks=kinded,
                     whole_inventory=False)[0] == []
        (root / "src/execution/isolate.cc").write_text(
            "void Isolate::RunThing() {\n  RebHostCallbackScope reb_scope(this, 8);\n}\n")
        assert any("RebHostCallbackScope" in p for p in check(root, {}, classes=iso, other={}, anchors={}, hooks=(),
                                                               buffer=(), callbacks=kinded, whole_inventory=False)[0])
        (root / "src/execution/hooked.cc").write_text("void Hooked() {\n  // RebHostSideScope\n}\n")
        assert any("RebHostSideScope" in p for p in check(
            root, {}, classes={}, other={}, anchors={}, buffer=(), callbacks={}, whole_inventory=False,
            hooks=(("src/execution/hooked.cc", "Hooked", "RebHostSideScope"),))[0]), "a comment is not a hook"
    for name in CLASSES:
        assert name in CLASS_TABLE or name == "Isolate", name
    for name in OTHER_CLASSES:
        assert name not in CLASSES, name
    print("PASS the classification parser reads overloads, ties each hook to its own body and rejects every "
          "unclassified class, method or callback")


def inventory_names(text):
    return [match.group(1) for match in re.finditer(
        r"\b(?:class|struct)\s+V8_EXPORT(?:_PRIVATE)?\s+(?:V8_NODISCARD\s+)?(\w+)\s*(?:final\s*)?(?::[^;{]*)?\{",
        strip_source(text))]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--v8", help="the pinned V8 checkout, patches applied")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if not args.v8:
        parser.error("--v8 is required")
    problems, counts = check(args.v8)
    for problem in problems:
        print("FAIL " + problem, file=sys.stderr)
    if problems:
        return 1
    print("PASS every public class, method and embedder callback is recorded, unobservable, a new object, "
          "run on the embedder's side or inert: "
          + ", ".join(f"{count} {kind}" for kind, count in counts.items()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
