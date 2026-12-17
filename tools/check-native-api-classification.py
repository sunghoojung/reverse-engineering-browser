#!/usr/bin/env python3
# Copyright (c) The Reverse Engineering Browser Authors
# SPDX-License-Identifier: MPL-2.0
"""Classify every public V8 API method that touches the objects of a page.

A complete recording (protocol/native-recording-stream-v1.md, "Outside
inputs") holds everything the embedder does to the page. The embedder does it
through the public V8 API, so a method this tool has never seen is a hole that
nobody would notice. This reads the pinned public headers and fails on any
method of Object, Array, Map, Set, Function, Promise, Proxy, Context, the
buffer classes and the typed arrays that is not one of:

  recorded      the stream holds it. The detail names where: a "Class::Method"
                literal that src/api/api.cc opens an i::RebApiScope with (or
                hands to a RebNote helper), "entry" for a call into the page
                that Execution records as host_enter, "buffer" for memory the
                embedder reaches that is compared at every crossing, "settle"
                for the host_settle record.
  unobservable  page code cannot see the method happen or read its result: a
                bool, a number, a string, a pointer or an embedder-only slot.
                A method that returns a page object may not be listed here
                unless the entry says it returns something page code cannot
                reach (a string, the embedder's own slot).
  new object    makes an object the page does not hold yet. It enters the
                stream, with its content, when it first crosses.

Run with --v8 DIR in the native V8 job after the patches are applied. A check
that the recorded names still exist in api.cc keeps a rename in a patch from
silently dropping a hook. --self-test checks the parser and the rules.
"""

import argparse
from pathlib import Path
import re
import sys

RECORDED = "recorded"
UNOBSERVABLE = "unobservable"
NEW_OBJECT = "new object"

# A method whose result is one of these hands the embedder a page value.
VALUE_RETURN = re.compile(
    r"\b(?:MaybeLocal|Local)<\s*(?:Value|Object|Array|Function|Promise|Proxy|Map|Set|Name|String|Symbol|"
    r"Number|Integer|BigInt|Boolean|ArrayBuffer|SharedArrayBuffer|ArrayBufferView|TypedArray)\s*>")

# class name -> (header, name shown) ; nested classes use their own entry.
CLASSES = {
    "Object": ("v8-object.h", "Object"),
    "Array": ("v8-container.h", "Array"),
    "Map": ("v8-container.h", "Map"),
    "Set": ("v8-container.h", "Set"),
    "Function": ("v8-function.h", "Function"),
    "Promise": ("v8-promise.h", "Promise"),
    "Resolver": ("v8-promise.h", "Promise::Resolver"),
    "Proxy": ("v8-proxy.h", "Proxy"),
    "Context": ("v8-context.h", "Context"),
    "ArrayBuffer": ("v8-array-buffer.h", "ArrayBuffer"),
    "SharedArrayBuffer": ("v8-array-buffer.h", "SharedArrayBuffer"),
    "ArrayBufferView": ("v8-array-buffer.h", "ArrayBufferView"),
    "DataView": ("v8-array-buffer.h", "DataView"),
    "TypedArray": ("v8-typed-array.h", "TypedArray"),
}

# Where each kind of mechanism is anchored, so a hook that is deleted shows up.
ANCHORS = {
    "entry": ("src/execution/execution.cc", "RebHostEntry"),
    "buffer": ("src/execution/reb-host-inputs.cc", "RebHostInputs::CompareWatched"),
    "detach": ("src/api/api.cc", "RebHostInputs::NoteBufferDetach"),
    "settle": ("src/api/api.cc", "RebHostInputs::NoteSettle"),
}

# Hooks outside those classes that the same stream relies on: the queue of
# microtasks and a streaming compilation are inputs of the page that no object
# of it receives, and the callbacks V8 calls directly run on the embedder's
# side so what they do to the page is a crossing. A rename or a deleted hook
# shows up here.
OTHER_HOOKS = (
    ("src/execution/microtask-queue.cc", '"MicrotaskQueue::EnqueueMicrotask"'),
    ("src/wasm/wasm-js.cc", '"WasmStreaming::OnBytesReceived"'),
    ("src/wasm/wasm-js.cc", '"WasmStreaming::Finish"'),
    ("src/wasm/wasm-js.cc", '"WasmStreaming::Abort"'),
    ("src/wasm/wasm-js.cc", '"WasmStreaming::SetUrl"'),
    ("src/wasm/wasm-js.cc", '"WasmStreaming::SetHasCompiledModuleBytes"'),
    ("src/wasm/wasm-js.cc", '"WasmModuleCompilation::Finish"'),
    ("src/execution/messages.cc", "RebHostSideScope"),
    ("src/execution/isolate.cc", "RebHostSideScope"),
    ("src/runtime/runtime-promise.cc", "RebHostSideScope"),
    ("src/execution/microtask-queue.cc", "RebHostSideScope"),
    ("src/objects/source-text-module.cc", "RebHostCallbackScope"),
    ("src/objects/synthetic-module.cc", "RebHostCallbackScope"),
)

CLASS_TABLE = {}


def table(name, rows):
    CLASS_TABLE[name] = rows


def r(detail):
    return (RECORDED, detail)


def u(reason, returns_value=False):
    return (UNOBSERVABLE, reason, returns_value)


def n(reason="makes an object the page does not hold yet"):
    return (NEW_OBJECT, reason)


EMBEDDER_SLOT = "an internal field, pointer or slot only the embedder writes; page code has no way to reach it"
RETURNS_BOOL = "returns a bool; page code it runs, such as a proxy trap, is recorded as an entry"
RETURNS_NUMBER = "returns a number or a size; page code cannot see it asked"
RETURNS_STRING = "returns a string, which the recording holds by value when it matters"
CAST = "a cast; nothing happens in the page"

table("Object", {
    "Set": r('Object::Set'),
    "CreateDataProperty": r('Object::CreateDataProperty'),
    "DefineOwnProperty": r('Object::DefineOwnProperty'),
    "DefineProperty": r('Object::DefineProperty'),
    "Get": r('Object::Get'),
    "GetPropertyAttributes": u(RETURNS_NUMBER),
    "GetOwnPropertyDescriptor": r('Object::GetOwnPropertyDescriptor'),
    "Has": u(RETURNS_BOOL),
    "Delete": r('Object::Delete'),
    "SetAccessorProperty": r('Object::SetAccessorProperty'),
    "SetNativeDataProperty": r('Object::SetNativeDataProperty'),
    "SetLazyDataProperty": r('Object::SetLazyDataProperty'),
    "HasPrivate": u(RETURNS_BOOL),
    "SetPrivate": r('Object::SetPrivate'),
    "DeletePrivate": r('Object::DeletePrivate'),
    "GetPrivate": r('Object::Get'),
    "GetPropertyNames": r('Object::GetPropertyNames'),
    "GetOwnPropertyNames": r('Object::GetPropertyNames'),
    "GetPrototype": r('Object::GetPrototype'),
    "SetPrototype": r('Object::SetPrototype'),
    "FindInstanceInPrototypeChain": r('Object::FindInstanceInPrototypeChain'),
    "ObjectProtoToString": u("returns a string; the Symbol.toStringTag getters it runs are entries", True),
    "GetConstructorName": u(RETURNS_STRING, True),
    "SetIntegrityLevel": r('Object::SetIntegrityLevel'),
    "InternalFieldCount": u(EMBEDDER_SLOT),
    "GetInternalField": u(EMBEDDER_SLOT),
    "SetInternalField": u(EMBEDDER_SLOT),
    "GetAlignedPointerFromInternalField": u(EMBEDDER_SLOT),
    "SetAlignedPointerInInternalField": u(EMBEDDER_SLOT),
    "Unwrap": u(EMBEDDER_SLOT),
    "Wrap": u(EMBEDDER_SLOT),
    "WrapGlobal": u(EMBEDDER_SLOT),
    "CheckGlobalWrappable": u(RETURNS_BOOL),
    "HasOwnProperty": u(RETURNS_BOOL),
    "HasRealNamedProperty": u(RETURNS_BOOL),
    "HasRealIndexedProperty": u(RETURNS_BOOL),
    "HasRealNamedCallbackProperty": u(RETURNS_BOOL),
    "GetRealNamedPropertyInPrototypeChain": r('Object::GetRealNamedPropertyInPrototypeChain'),
    "GetRealNamedPropertyAttributesInPrototypeChain": u(RETURNS_NUMBER),
    "GetRealNamedProperty": r('Object::GetRealNamedProperty'),
    "GetRealNamedPropertyAttributes": u(RETURNS_NUMBER),
    "HasNamedLookupInterceptor": u(RETURNS_BOOL),
    "HasIndexedLookupInterceptor": u(RETURNS_BOOL),
    "GetIdentityHash": u("a hash number page code cannot read"),
    "Clone": n("a copy nothing else holds"),
    "GetCreationContext": u("returns a context, which page code cannot name"),
    "GetCreationContextChecked": u("returns a context, which page code cannot name"),
    "GetAlignedPointerFromEmbedderDataInCreationContext": u(EMBEDDER_SLOT),
    "IsCallable": u(RETURNS_BOOL),
    "IsConstructor": u(RETURNS_BOOL),
    "IsApiWrapper": u(RETURNS_BOOL),
    "IsUndetectable": u(RETURNS_BOOL),
    "IsCodeLike": u(RETURNS_BOOL),
    "CallAsFunction": r('entry'),
    "CallAsConstructor": r('entry'),
    "PreviewEntries": r('Object::PreviewEntries'),
    "New": n(),
    "Cast": u(CAST),
})
table("Array", {
    "Length": u(RETURNS_NUMBER),
    "New": n(),
    "Iterate": r('Array::Iterate'),
    "Cast": u(CAST),
})
table("Map", {
    "Size": u(RETURNS_NUMBER),
    "Clear": r('Map::Clear'),
    "Get": r('Map::Get'),
    "Set": r('Map::Set'),
    "Has": u(RETURNS_BOOL),
    "Delete": r('Map::Delete'),
    "AsArray": r('Map::AsArray'),
    "New": n(),
    "Cast": u(CAST),
})
table("Set", {
    "Size": u(RETURNS_NUMBER),
    "Clear": r('Set::Clear'),
    "Add": r('Set::Add'),
    "Has": u(RETURNS_BOOL),
    "Delete": r('Set::Delete'),
    "AsArray": r('Set::AsArray'),
    "New": n(),
    "Cast": u(CAST),
})
table("Function", {
    "New": n("a function the embedder made; it crosses as a callback entity"),
    "NewInstance": r('entry'),
    "NewInstanceWithSideEffectType": r('entry'),
    "Call": r('entry'),
    "SetName": r('Function::SetName'),
    "GetName": u(RETURNS_STRING, True),
    "GetInferredName": u(RETURNS_STRING, True),
    "GetDebugName": u(RETURNS_STRING, True),
    "GetScriptLineNumber": u(RETURNS_NUMBER),
    "GetScriptColumnNumber": u(RETURNS_NUMBER),
    "GetScriptLocation": u(RETURNS_NUMBER),
    "GetScriptStartPosition": u(RETURNS_NUMBER),
    "ScriptId": u(RETURNS_NUMBER),
    "GetBoundFunction": r('Function::GetBoundFunction'),
    "FunctionProtoToString": u(RETURNS_STRING, True),
    "Experimental_IsNopFunction": u(RETURNS_BOOL),
    "GetScriptOrigin": u("returns what the embedder gave the compiler"),
    "Cast": u(CAST),
})
table("Promise", {
    "Catch": r('Promise::Catch'),
    "Then": r('Promise::Then'),
    "HasHandler": u(RETURNS_BOOL),
    "Result": r('Promise::Result'),
    "State": u(RETURNS_NUMBER),
    "MarkAsHandled": u("clears the flag that reports an unhandled rejection; no JavaScript reads it"),
    "MarkAsSilent": u("hides a promise from the debugger; no JavaScript reads it"),
    "Cast": u(CAST),
})
table("Resolver", {
    "New": n("a promise nothing else holds"),
    "GetPromise": n("the promise of a resolver the embedder made"),
    "Resolve": r('settle'),
    "Reject": r('settle'),
    "Cast": u(CAST),
})
table("Proxy", {
    "GetTarget": r('Proxy::GetTarget'),
    "GetHandler": r('Proxy::GetHandler'),
    "IsRevoked": u(RETURNS_BOOL),
    "Revoke": r('Proxy::Revoke'),
    "New": n(),
    "Cast": u(CAST),
})
table("Context", {
    "Global": r('Context::Global'),
    "DetachGlobal": r('Context::DetachGlobal'),
    "New": r('Context::New'),
    "FromSnapshot": r('Context::FromSnapshot'),
    "NewRemoteContext": n(),
    "SetSecurityToken": r('Context::SetSecurityToken'),
    "UseDefaultSecurityToken": r('Context::UseDefaultSecurityToken'),
    "GetSecurityToken": r('Context::GetSecurityToken'),
    "Enter": u("changes which context the embedder's next call runs in; the call is what the stream holds"),
    "Exit": u("changes which context the embedder's next call runs in; the call is what the stream holds"),
    "DeepFreeze": r('Context::DeepFreeze'),
    "GetMicrotaskQueue": u("returns the queue, not a page object"),
    "SetMicrotaskQueue": u("the microtask checkpoints that run the queue are entries"),
    "GetNumberOfEmbedderDataFields": u(EMBEDDER_SLOT),
    "GetEmbedderDataV2": u(EMBEDDER_SLOT),
    "SetEmbedderDataV2": u(EMBEDDER_SLOT),
    "GetEmbedderData": u(EMBEDDER_SLOT, True),
    "GetExtrasBindingObject": u("shared with the embedder's native extras only; page code cannot reach it", True),
    "SetEmbedderData": u(EMBEDDER_SLOT),
    "GetAlignedPointerFromEmbedderData": u(EMBEDDER_SLOT),
    "SetAlignedPointerInEmbedderData": u(EMBEDDER_SLOT),
    "AllowCodeGenerationFromStrings": r('Context::AllowCodeGenerationFromStrings'),
    "IsCodeGenerationFromStringsAllowed": u(RETURNS_BOOL),
    "SetErrorMessageForCodeGenerationFromStrings": r('Context::SetErrorMessageForCodeGenerationFromStrings'),
    "SetErrorMessageForWasmCodeGeneration": r('Context::SetErrorMessageForWasmCodeGeneration'),
    "GetDataFromSnapshotOnce": n("an object the embedder put into the snapshot, never the page"),
    "SetAbortScriptExecution": u("registers a callback; an abort shows as a terminated entry"),
    "SetTemporalHostSystemUTCEpochNanosecondsCallback": u("registers a callback; each answer is a host_read of kind 8"),
    "SetPromiseHooks": u("registers callbacks that observe; what they write is recorded as writes"),
    "HasTemplateLiteralObject": u(RETURNS_BOOL),
    "Cast": u(CAST),
})
table("ArrayBuffer", {
    "ByteLength": u(RETURNS_NUMBER),
    "MaxByteLength": u(RETURNS_NUMBER),
    "MaybeNew": n(),
    "New": n(),
    "NewBackingStore": n("memory nothing else holds"),
    "NewResizableBackingStore": n("memory nothing else holds"),
    "IsDetachable": u(RETURNS_BOOL),
    "WasDetached": u(RETURNS_BOOL),
    "IsImmutable": u(RETURNS_BOOL),
    "CopyArrayBufferBytes": u("copies bytes out; nothing changes in the page"),
    "Detach": r('detach'),
    "SetDetachKey": r('ArrayBuffer::SetDetachKey'),
    "GetBackingStore": r('buffer'),
    "IsResizableByUserJavaScript": u(RETURNS_BOOL),
    "Data": r('buffer'),
    "Cast": u(CAST),
})
table("SharedArrayBuffer", {
    "ByteLength": u(RETURNS_NUMBER),
    "MaxByteLength": u(RETURNS_NUMBER),
    "MaybeNew": n(),
    "New": n(),
    "NewBackingStore": n("memory nothing else holds"),
    "GetBackingStore": r('buffer'),
    "Data": r('buffer'),
    "CopyArrayBufferBytes": u("copies bytes out; nothing changes in the page"),
    "Cast": u(CAST),
})
table("ArrayBufferView", {
    "Buffer": r('ArrayBufferView::Buffer'),
    "ByteOffset": u(RETURNS_NUMBER),
    "ByteLength": u(RETURNS_NUMBER),
    "CopyContents": u("copies bytes out; nothing changes in the page"),
    "GetContents": r('buffer'),
    "HasBuffer": u(RETURNS_BOOL),
    "Cast": u(CAST),
})
table("DataView", {
    "New": n(),
    "Cast": u(CAST),
})
table("TypedArray", {
    "Length": u(RETURNS_NUMBER),
    "Cast": u(CAST),
})


def strip_source(text):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r"//[^\n]*", "", text)
    text = re.sub(r'"(?:\\.|[^"\\])*"', '""', text)
    text = re.sub(r"^[ \t]*#[^\n]*$", "", text, flags=re.M)
    return text


def class_body(text, name):
    match = re.search(r"\bclass V8_EXPORT " + name + r"\b[^;{]*\{", text)
    if match is None:
        raise ValueError("Class " + name + " is not declared")
    depth, index = 1, match.end()
    while depth:
        depth += (text[index] == "{") - (text[index] == "}")
        index += 1
    return text[match.end():index - 1]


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
    r"V8_UNLIKELY|V8_LIKELY|static|virtual|friend|explicit|inline|constexpr|const)\b(?:\s*\(\s*\"\"\s*\))?")
TEMPLATE = re.compile(r"\btemplate\s*<[^<>]*(?:<[^<>]*>[^<>]*)*>\s*(?:requires\s*[^()]*\([^()]*\)\s*)?")


def public_methods(header_text, name):
    """Return {method name: first return type} for the public methods of a class."""
    body = class_body(strip_source(header_text), name)
    access = "private"
    methods = {}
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
        statement = MACRO.sub("", statement).strip()
        if re.match(r"(using|typedef|enum|class|struct|static_assert|requires)\b", statement):
            continue
        match = re.match(r"([^()]*?)\b([A-Za-z_]\w*)\s*\(", statement, flags=re.S)
        if match is None or match.group(2) == "operator":
            continue
        # Constructors and destructors have no return type, and a member that
        # is initialised from a call is data.
        if not match.group(1).strip() or match.group(1).strip() == "~" or "=" in match.group(1):
            continue
        methods.setdefault(match.group(2), " ".join(match.group(1).split()))
    return methods


def recorded_literal_exists(api_text, literal):
    """The literal opens an i::RebApiScope or reaches one through a RebNote helper."""
    quoted = '"' + literal + '"'
    start = 0
    while True:
        found = api_text.find(quoted, start)
        if found < 0:
            return False
        before = api_text[max(0, found - 160):found]
        if re.search(r"\bRebApi\b|RebApiScope|RebNoteContextWrite\(|RebNoteGlobalReuse\(", before):
            return True
        start = found + 1


def check(v8_root, tables=None, classes=None, anchors=None, hooks=OTHER_HOOKS):
    tables = CLASS_TABLE if tables is None else tables
    classes = CLASSES if classes is None else classes
    anchors = ANCHORS if anchors is None else anchors
    root = Path(v8_root)
    api_text = (root / "src/api/api.cc").read_text()
    problems, counts = [], {RECORDED: 0, UNOBSERVABLE: 0, NEW_OBJECT: 0}
    for name, (header, shown) in classes.items():
        text = (root / "include" / header).read_text()
        try:
            methods = public_methods(text, name)
        except ValueError as error:
            problems.append(str(error))
            continue
        rows = tables.get(name, {})
        for method, returns in sorted(methods.items()):
            row = rows.get(method)
            if row is None:
                problems.append(
                    f"{shown}::{method} ({returns}) is in the public header and in no class of "
                    "recorded, unobservable or new object; classify it in "
                    "tools/check-native-api-classification.py")
                continue
            counts[row[0]] += 1
            if row[0] == RECORDED:
                detail = row[1]
                if detail in anchors:
                    path, needle = anchors[detail]
                    if needle not in (root / path).read_text():
                        problems.append(f"{shown}::{method}: {detail} needs {needle} in {path}")
                elif not recorded_literal_exists(api_text, detail):
                    problems.append(
                        f'{shown}::{method}: src/api/api.cc has no RebApiScope named "{detail}"')
            elif row[0] == UNOBSERVABLE and VALUE_RETURN.search(returns) and not row[2]:
                problems.append(
                    f"{shown}::{method} returns a page value ({returns}) and cannot be unobservable "
                    "unless the entry says the value is one page code cannot reach")
        for method in rows:
            if method not in methods:
                problems.append(f"{shown}::{method} is classified but no longer in the public header")
    for name in tables:
        if name not in classes:
            problems.append(f"{name} is classified but not read from any header")
    if hooks:
        for path, needle in hooks:
            if needle not in (root / path).read_text():
                problems.append(f"{path} lost {needle}, which the recording relies on")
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
#if V8_FLAG
  int Counted() const;
#endif
 private:
  void Secret();
  int field_ = 0;
 public:
  Sample();
  ~Sample();
};
"""


def self_test():
    methods = public_methods(SAMPLE_HEADER, "Sample")
    assert sorted(methods) == ["Cast", "Counted", "Fetch", "Old", "Set"], methods
    assert VALUE_RETURN.search(methods["Old"])
    assert not VALUE_RETURN.search(methods["Counted"])
    import tempfile
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "include").mkdir()
        (root / "src/api").mkdir(parents=True)
        (root / "src/execution").mkdir(parents=True)
        (root / "include/v8-sample.h").write_text(SAMPLE_HEADER)
        api = root / "src/api/api.cc"
        api.write_text('  i::RebApiScope reb_scope(i_isolate, "Sample::Set");\n')
        classes = {"Sample": ("v8-sample.h", "Sample")}
        full = {"Sample": {"Set": r("Sample::Set"), "Old": u("returns a string", True), "Fetch": n(),
                           "Counted": u(RETURNS_NUMBER), "Cast": u(CAST)}}
        problems, counts = check(root, full, classes, {}, ())
        assert problems == [] and counts == {RECORDED: 1, UNOBSERVABLE: 3, NEW_OBJECT: 1}, (problems, counts)
        (root / "src/execution/hooked.cc").write_text("// nothing\n")
        assert any("RebHostSideScope" in p for p in check(
            root, full, classes, {}, (("src/execution/hooked.cc", "RebHostSideScope"),))[0])
        missing = {"Sample": {k: v for k, v in full["Sample"].items() if k != "Fetch"}}
        assert any("Sample::Fetch" in p for p in check(root, missing, classes, {}, ())[0])
        stale = {"Sample": {**full["Sample"], "Gone": u(RETURNS_BOOL)}}
        assert any("Gone" in p and "no longer" in p for p in check(root, stale, classes, {}, ())[0])
        hidden = {"Sample": {**full["Sample"], "Old": u(RETURNS_STRING)}}
        assert any("Sample::Old" in p for p in check(root, hidden, classes, {}, ())[0])
        api.write_text("// the hook was deleted\n")
        assert any('"Sample::Set"' in p for p in check(root, full, classes, {}, ())[0])
        # A literal in a comment-free string that no scope opens is not a hook.
        api.write_text('const char* kName = "Sample::Set";\n' + "x" * 200 + "\n")
        assert any('"Sample::Set"' in p for p in check(root, full, classes, {}, ())[0])
        for detail, (path, needle) in {"entry": ("src/execution/execution.cc", "RebHostEntry")}.items():
            api.write_text('  i::RebApiScope reb_scope(i_isolate, "Sample::Set");\n')
            (root / path).write_text("// nothing\n")
            anchored = {"Sample": {**full["Sample"], "Set": r(detail)}}
            assert any(needle in p for p in check(root, anchored, classes, {detail: (path, needle)}, ())[0])
            (root / path).write_text("RebHostEntry entry;\n")
            assert check(root, anchored, classes, {detail: (path, needle)}, ())[0] == []
    for name, (header, shown) in CLASSES.items():
        assert name in CLASS_TABLE, name
    print("PASS the classification parser finds public methods and rejects every unclassified or stale one")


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
    print("PASS every public method of the page's object classes is recorded, unobservable or a new object: "
          + ", ".join(f"{count} {kind}" for kind, count in counts.items()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
