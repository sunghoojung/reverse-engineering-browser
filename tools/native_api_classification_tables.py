# Copyright (c) The Reverse Engineering Browser Authors
# SPDX-License-Identifier: MPL-2.0
"""The classification of the public V8 API for tools/check-native-api-classification.py.

Every class, method and embedder callback of the pinned headers has a row
here: recorded, unobservable, a new object, recorded as a host_callback, run
on the embedder's side, or inert, each with the reason. The checker in
tools/check-native-api-classification.py reads the headers and the patched
sources and fails when a row, a class or a hook is missing or stale. Its
module docstring explains what the three kinds of row mean.
"""

import re

RECORDED = "recorded"
UNOBSERVABLE = "unobservable"
NEW_OBJECT = "new object"
CALLBACK = "callback"
SIDE = "side"
INERT = "inert"

# A method whose result is one of these hands the embedder a page value.
VALUE_RETURN = re.compile(
    r"\b(?:MaybeLocal|Local)<\s*(?:Value|Object|Array|Function|Promise|Proxy|Map|Set|Name|String|Symbol|"
    r"Number|Integer|BigInt|Boolean|ArrayBuffer|SharedArrayBuffer|ArrayBufferView|TypedArray|RegExp|Date|"
    r"Module|Script|UnboundScript|Message|StackTrace|StackFrame|External|Data|FixedArray|Private|"
    r"Numeric|Int32|Uint32|NumberObject|BigIntObject|BooleanObject|StringObject|SymbolObject|"
    r"WasmModuleObject|WasmMemoryObject|DataView)\s*>")

# What a const method may return for it to be unobservable by its signature.
SCALAR_RETURN = re.compile(
    r"^(?:bool|int|int32_t|uint32_t|int64_t|uint64_t|double|size_t|float|char|void\s*\*|const\s+\w+\s*\*|"
    r"Maybe<(?:bool|int|int32_t|uint32_t|int64_t|uint64_t|double|size_t)>|"
    r"(?:[A-Za-z_:]*(?:Mode|State|Type|Status|Kind|Level|Phase|Policy|Flags?)))$")


def r(detail, path="src/api/api.cc"):
    return (RECORDED, detail, path)


def u(reason, returns_value=False):
    return (UNOBSERVABLE, reason, returns_value)


def n(reason="makes an object the page does not hold yet"):
    return (NEW_OBJECT, reason)


def group(row, names):
    return {name: row for name in names.split()}


EMBEDDER_SLOT = "an internal field, pointer or slot only the embedder writes; page code has no way to reach it"
RETURNS_BOOL = "returns a bool; page code it runs, such as a proxy trap, is recorded as an entry"
RETURNS_NUMBER = "returns a number or a size; page code cannot see it asked"
RETURNS_STRING = "returns a string, which the recording holds by value when it matters"
RETURNS_PRIMITIVE = "returns a primitive; the valueOf or toString it runs is a recorded entry"
CAST = "a cast; nothing happens in the page"
SETUP = "configures what an instance gets later; nothing in a page changes until an instance is made"
NEW = n()
COPY_OUT = "copies bytes or characters out; nothing changes in the page"

# class name -> (header, name shown); the shown name is how api.cc qualifies it.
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
    **{name: ("v8-typed-array.h", name) for name in (
        "Uint8Array Uint8ClampedArray Int8Array Uint16Array Int16Array Uint32Array Int32Array Float16Array "
        "Float32Array Float64Array BigInt64Array BigUint64Array").split()},
    "Value": ("v8-value.h", "Value"),
    "Name": ("v8-primitive.h", "Name"),
    "String": ("v8-primitive.h", "String"),
    "Symbol": ("v8-primitive.h", "Symbol"),
    "Number": ("v8-primitive.h", "Number"),
    "Integer": ("v8-primitive.h", "Integer"),
    "Int32": ("v8-primitive.h", "Int32"),
    "Uint32": ("v8-primitive.h", "Uint32"),
    "BigInt": ("v8-primitive.h", "BigInt"),
    "Boolean": ("v8-primitive.h", "Boolean"),
    "NumberObject": ("v8-primitive-object.h", "NumberObject"),
    "BigIntObject": ("v8-primitive-object.h", "BigIntObject"),
    "BooleanObject": ("v8-primitive-object.h", "BooleanObject"),
    "StringObject": ("v8-primitive-object.h", "StringObject"),
    "SymbolObject": ("v8-primitive-object.h", "SymbolObject"),
    "Date": ("v8-date.h", "Date"),
    "RegExp": ("v8-regexp.h", "RegExp"),
    "External": ("v8-external.h", "External"),
    "Private": ("v8-object.h", "Private"),
    "PropertyDescriptor": ("v8-object.h", "PropertyDescriptor"),
    "Exception": ("v8-exception.h", "Exception"),
    "TryCatch": ("v8-exception.h", "TryCatch"),
    "Message": ("v8-message.h", "Message"),
    "StackTrace": ("v8-debug.h", "StackTrace"),
    "StackFrame": ("v8-debug.h", "StackFrame"),
    "Script": ("v8-script.h", "Script"),
    "UnboundScript": ("v8-script.h", "UnboundScript"),
    "UnboundModuleScript": ("v8-script.h", "UnboundModuleScript"),
    "ScriptOrModule": ("v8-script.h", "ScriptOrModule"),
    "Module": ("v8-script.h", "Module"),
    "ModuleRequest": ("v8-script.h", "ModuleRequest"),
    "ScriptCompiler": ("v8-script.h", "ScriptCompiler"),
    "JSON": ("v8-json.h", "JSON"),
    "MicrotaskQueue": ("v8-microtask-queue.h", "MicrotaskQueue"),
    "Template": ("v8-template.h", "Template"),
    "FunctionTemplate": ("v8-template.h", "FunctionTemplate"),
    "ObjectTemplate": ("v8-template.h", "ObjectTemplate"),
    "DictionaryTemplate": ("v8-template.h", "DictionaryTemplate"),
    "Signature": ("v8-template.h", "Signature"),
    "FixedArray": ("v8-data.h", "FixedArray"),
    "Data": ("v8-data.h", "Data"),
    "ValueSerializer": ("v8-value-serializer.h", "ValueSerializer"),
    "ValueDeserializer": ("v8-value-serializer.h", "ValueDeserializer"),
    "WasmMemoryObject": ("v8-wasm.h", "WasmMemoryObject"),
    "WasmModuleObject": ("v8-wasm.h", "WasmModuleObject"),
    "WasmStreaming": ("v8-wasm.h", "WasmStreaming"),
    "WasmModuleCompilation": ("v8-wasm.h", "WasmModuleCompilation"),
    "Isolate": ("v8-isolate.h", "Isolate"),
}

# Classes with no method that reaches a page, each with the reason.
INSPECTOR = ("a debugger channel the embedder drives; what it evaluates or calls runs through Execution, so "
             "the page code it runs is a recorded entry, and the contract names it as a limit")
PROFILER = "observes the heap or the CPU; the embedder cannot read or change a page object through it"
STATS = "numbers about memory, time or the machine; nothing of a page"
SCOPE = "a scope or a handle of the embedder's own bookkeeping; it holds no page state"
IMPLEMENTED = ("an interface the embedder implements; V8 calls it, and what it does to the page is a crossing "
               "of its own (an API call or a callback entry)")
CODE_INPUT = "source or code cache the embedder hands the compiler; the compiled script is recorded as js_script"
OTHER_CLASSES = {}
for _names, _reason in (
    ("StringView StringBuffer V8ContextInfo V8DebuggerId V8StackFrame V8StackTrace V8InspectorSession "
     "Inspectable EvaluateResult DeepSerializedValue DeepSerializationResult V8InspectorClient V8StackTraceId "
     "V8URLBreakpoint V8EmbedderState V8Inspector Channel ManagedChannel", INSPECTOR),
    ("CpuProfileDeoptInfo CpuProfileNode OutputStream CpuProfile DiscardedSamplesDelegate CpuProfilingOptions "
     "CpuProfiler HeapGraphEdge HeapGraphNode HeapSnapshot ActivityControl AllocationProfile EmbedderGraph "
     "HeapProfiler CodeEvent CodeEventHandler", PROFILER),
    ("MeasureMemoryDelegate SharedMemoryStatistics HeapStatistics HeapSpaceStatistics HeapObjectStatistics "
     "HeapCodeStatistics Recorder LongTaskStats RegisterState Unwinder ExternalMemoryAccounter", STATS),
    ("HandleScope EscapableHandleScopeBase EscapableHandleScope SealHandleScope Locker Unlocker "
     "BackupIncumbentScope DisallowJavascriptExecutionScope AllowJavascriptExecutionScope "
     "SuppressMicrotaskExecutionScope MicrotasksScope EmbedderStateScope Scope CreateParams "
     "ExtensionConfiguration ResourceConstraints IsolateGroup StrongRootAllocatorBase "
     "PersistentHandleVisitor TypecheckWitness V8 CppHeapCreateParams SourceLocation", SCOPE),
    ("Allocator ExternalStringResourceBase ExternalStringResource ExternalOneByteStringResource "
     "ExternalResourceVisitor SharedMemoryUsageRecorder Delegate Extension EmbedderRootsHandler "
     "ExternalSourceStream FlexibleExternalSourceStream ConsumeCodeCacheTask ScriptStreamingTask "
     "StreamedSource CppHeap", IMPLEMENTED),
    ("CachedData CompileHintsCollector StartupData SnapshotCreator ScriptOrigin Location", CODE_INPUT),
    ("Utf8Value ValueView PrimitiveArray CompiledWasmModule WasmMemoryMapDescriptor", COPY_OUT),
    ("CFunction CFunctionInfo CTypeInfoBuilder", "fast API calls; --reb-recording turns every one of them off"),
    ("NativeRecordingSink NativeInputSource", "the recorder's own interface; it is the stream, not a page input"),
    ("BackingStore", "the memory a buffer holds; reached through ArrayBuffer::GetBackingStore, the buffer row"),
    ("CppHeapExternal", "a pointer the embedder keeps for its own C++ objects"),
    ("SharedValueConveyor", "carries shared objects between isolates; page state moves only through the serializer"),
    ("Primitive Numeric", "a base of the primitives, with no method of its own"),
):
    for _name in _names.split():
        OTHER_CLASSES[_name] = _reason

# Where each kind of mechanism is anchored. (path, function, needle): the
# needle has to be in the body of that function, so a hook that is deleted or
# moved out of it shows up. A function of None means any body in the file.
ANCHORS = {
    "entry": ("src/api/api.cc", None, r"Execution::|i::Module::Evaluate\w*\("),
    "settle": ("src/api/api.cc", None, r"RebHostInputs::NoteSettle\("),
    "detach": ("src/api/api.cc", None, r"RebHostInputs::NoteBufferDetach\("),
    # Not hooked in the method: the memory is compared where each crossing
    # begins and ends.
    "buffer": None,
}
BUFFER_MECHANISM = (
    ("src/execution/reb-host-inputs.cc", "RebHostInputs::BeginCall", "WatchBuffers("),
    ("src/execution/reb-host-inputs.cc", "RebHostInputs::EndCall", "CompareWatched("),
)

# Hooks outside those classes that the same stream relies on. Each is
# (path, function, needle) with the needle in the body of the function.
OTHER_HOOKS = (
    ("src/objects/source-text-module.cc", "SourceTextModule::PrepareInstantiate", "RebHostCallbackScope"),
    ("src/objects/synthetic-module.cc", "SyntheticModule::Evaluate", "RebHostCallbackScope"),
    ("src/execution/isolate.cc", "Isolate::MayAccess", "RebHostCallbackScope"),
    ("src/runtime/runtime-promise.cc", "Runtime_RunMicrotaskCallback", "RebHostSideScope"),
)


CLASS_TABLE = {}


def table(name, rows):
    CLASS_TABLE[name] = rows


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
    "GetInternalField": u(EMBEDDER_SLOT, True),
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
    "GetCreationContext": u("returns a context, which page code cannot name", True),
    "GetCreationContextChecked": u("returns a context, which page code cannot name", True),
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
    "GetEmbedderDataV2": u(EMBEDDER_SLOT, True),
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




# ---------------------------------------------------------------------------
# The rest of the page-facing classes. A const method that returns a scalar
# needs no row; "*" gives every other method of a class one reason, and the
# value-return guard still applies to it.
# ---------------------------------------------------------------------------
PRIMITIVE_NEW = n("a primitive or a wrapper the page does not hold yet")
STRING_NEW = n("a string the page does not hold yet; its characters are recorded when it crosses")
ERROR_NEW = n("a new error object")
HOST_DATA = "data the embedder compiled into a module or script; page code cannot reach it"

table("Value", {
    "Cast": u(CAST),
    "GetHash": u("a hash number page code cannot read"),
    "InstanceOf": u(RETURNS_BOOL),
    **group(u(RETURNS_PRIMITIVE, True),
            "ToArrayIndex ToBigInt ToBoolean ToDetailString ToInt32 ToInteger ToNumber ToNumeric ToPrimitive "
            "ToString ToUint32"),
    "ToObject": n("wraps a primitive in an object nothing else holds, or returns the object it was given"),
    "TypeOf": u(RETURNS_STRING, True),
})
for _name in ("Uint8Array Uint8ClampedArray Int8Array Uint16Array Int16Array Uint32Array Int32Array Float16Array "
              "Float32Array Float64Array BigInt64Array BigUint64Array").split():
    table(_name, {"Cast": u(CAST), "New": NEW})
table("Name", {"Cast": u(CAST), "GetIdentityHash": u("a hash number page code cannot read")})
table("String", {
    "Cast": u(CAST),
    "Concat": u(RETURNS_STRING, True),
    "Empty": u(RETURNS_STRING, True),
    **group(u(EMBEDDER_SLOT), "GetExternalOneByteStringResource GetExternalStringResource "
                              "GetExternalStringResourceBase"),
    "InternalizeString": u(RETURNS_STRING, True),
    "MakeExternal": u("moves the characters outside the heap; page code reads the same characters"),
    **group(STRING_NEW, "NewExternalOneByte NewExternalTwoByte NewFromOneByte NewFromTwoByte NewFromUtf8 "
                        "NewFromUtf8Literal"),
    **group(u(COPY_OUT), "Write WriteOneByte WriteOneByteV2 WriteV2"),
})
table("Symbol", {
    "Cast": u(CAST),
    "Description": u(RETURNS_STRING, True),
    **group(n("a symbol the page does not hold yet"), "For ForApi New"),
    **group(u("a well-known symbol every realm holds", True),
            "GetAsyncDispose GetAsyncIterator GetDispose GetHasInstance GetIsConcatSpreadable GetIterator "
            "GetMatch GetReplace GetSearch GetSplit GetToPrimitive GetToStringTag GetUnscopables"),
})
table("Number", {"Cast": u(CAST), "New": PRIMITIVE_NEW})
table("Integer", {"Cast": u(CAST), "New": PRIMITIVE_NEW, "NewFromUnsigned": PRIMITIVE_NEW})
table("Int32", {"Cast": u(CAST)})
table("Uint32", {"Cast": u(CAST)})
table("Boolean", {"Cast": u(CAST), "New": PRIMITIVE_NEW})
table("BigInt", {"Cast": u(CAST), **group(PRIMITIVE_NEW, "New NewFromUnsigned NewFromWords"),
                 "ToWordsArray": u(COPY_OUT)})
for _name in ("NumberObject", "BigIntObject", "BooleanObject", "StringObject", "SymbolObject"):
    table(_name, {"Cast": u(CAST), "New": PRIMITIVE_NEW, "ValueOf": u(RETURNS_PRIMITIVE, True)})
table("Date", {
    "Cast": u(CAST), "New": PRIMITIVE_NEW, "Parse": u(RETURNS_NUMBER, True),
    **group(u(RETURNS_STRING, True), "ToISOString ToUTCString"),
})
table("RegExp", {
    "Cast": u(CAST), "New": NEW, "NewWithBacktrackLimit": NEW,
    "Exec": r("RegExp::Exec"),
    "GetFlags": u(RETURNS_NUMBER), "GetSource": u(RETURNS_STRING, True),
})
table("External", {"Cast": u(CAST), "New": NEW, "Value": u(EMBEDDER_SLOT)})
table("Private", {"Cast": u(CAST), "ForApi": NEW, "New": NEW, "Name": u(RETURNS_STRING, True)})
table("PropertyDescriptor", {
    "*": u("a record the embedder fills in and hands to Object::DefineProperty; it is not a page object", True)})
table("Exception", {
    "CaptureStackTrace": r("Exception::CaptureStackTrace"),
    "CreateMessage": NEW,
    "GetStackTrace": u("returns the stack of an exception the embedder holds", True),
    **group(ERROR_NEW, "Error RangeError ReferenceError SyntaxError TypeError WasmCompileError WasmLinkError "
                       "WasmRuntimeError WasmSuspendError"),
})
table("TryCatch", {
    **group(u("the embedder reads the exception it caught, which crossed as the exception of the call that threw it",
              True), "Exception Message StackTrace"),
    "ReThrow": u("throws the caught exception again; it is the recorded exception of the call", True),
    **group(u("the embedder's own catch state"), "Reset SetCaptureMessage SetVerbose"),
})
table("Message", {
    **group(u(RETURNS_STRING, True), "Get GetScriptResourceName GetSource GetSourceLine"),
    "GetScriptOrigin": u("returns what the embedder gave the compiler"),
    "GetStackTrace": u("returns the stack of an exception the embedder holds", True),
    "PrintCurrentStackTrace": u("writes to a stream the embedder gave"),
})
table("StackTrace", {
    **group(u("reads which script is running; the answer is a number or a string", True),
            "CurrentScriptData CurrentScriptId CurrentScriptIdsAndContexts CurrentScriptNameOrSourceURL"),
    "CurrentStackTrace": n("a description of the current stack nothing else holds"),
    "GetFrame": u("a frame of a stack trace the embedder holds", True),
})
table("StackFrame", {
    **group(u(RETURNS_STRING, True), "GetFunctionName GetLocation GetScriptName GetScriptNameOrSourceURL "
                                     "GetScriptSource GetScriptSourceMappingURL")})
table("Script", {
    "Compile": n("a compiled script; its source is recorded as js_script when it compiles"),
    "Run": r("entry"),
    **group(u("returns what the embedder compiled", True), "GetUnboundScript GetResourceName"),
    **group(u("bookkeeping of the compiler; page code cannot see it"),
            "GetCompileHintsCollector GetProducedCompileHints"),
})
table("UnboundScript", {
    "BindToCurrentContext": n("a script bound to this context; its source was recorded when it compiled"),
    **group(u(RETURNS_NUMBER), "GetColumnNumber GetLineNumber"),
    **group(u(RETURNS_STRING, True), "GetScriptName GetSourceMappingURL GetSourceURL"),
})
table("UnboundModuleScript", {**group(u(RETURNS_STRING, True), "GetSourceMappingURL GetSourceURL")})
table("ScriptOrModule", {**group(u(HOST_DATA, True), "GetResourceName HostDefinedOptions")})
table("Module", {
    "Cast": u(CAST),
    "CreateSyntheticModule": n("a module the embedder makes; its exports are written with SetSyntheticModuleExport"),
    "Evaluate": r("entry"), "EvaluateForImportDefer": r("entry"),
    "InstantiateModule": u("links the module; the embedder's resolve callback is a host_callback of kind 14"),
    "SetSyntheticModuleExport": r("Module::SetSyntheticModuleExport"),
    "GetModuleNamespace": r("Module::GetModuleNamespace"),
    "GetException": u("the exception a failed module left; the evaluation that threw it is an entry", True),
    **group(u(HOST_DATA, True), "GetModuleRequests GetResourceName GetStalledTopLevelAwaitMessages "
                                "GetSyntheticModuleHostDefinedOptions GetUnboundModuleScript"),
    "SourceOffsetToLocation": u(RETURNS_NUMBER),
})
table("ModuleRequest", {"Cast": u(CAST), **group(u(HOST_DATA, True), "GetImportAssertions GetImportAttributes "
                                                                      "GetPhase GetSpecifier")})
table("ScriptCompiler", {
    **group(n("a compiled script; its source is recorded as js_script when it compiles"),
            "Compile CompileFunction CompileModule CompileUnboundScript"),
    **group(u("bookkeeping of the compiler or a code cache; page code cannot see it"),
            "CachedDataVersionTag CompileOptionsIsValid CreateCodeCache CreateCodeCacheForFunction "
            "StartConsumingCodeCache StartConsumingCodeCacheOnBackground"),
    "StartStreaming": u("starts a background compile; the script it finishes is recorded as js_script"),
})
table("JSON", {
    "Parse": n("an object parsed from a string the embedder gave"),
    "Stringify": u("returns a string; the toJSON it runs is a recorded entry", True),
})
table("MicrotaskQueue", {
    "EnqueueMicrotask": r("MicrotaskQueue::EnqueueMicrotask", "src/execution/microtask-queue.cc"),
    "New": u(EMBEDDER_SLOT),
    "PerformCheckpoint": u("runs the queued microtasks; each one is a recorded entry of kind 4"),
    **group(u("registers a callback that runs on the embedder's side after a checkpoint (MicrotaskQueue::OnCompleted)"),
            "AddMicrotasksCompletedCallback RemoveMicrotasksCompletedCallback"),
    **group(u("a setting only the embedder reads: it decides when a checkpoint runs"),
            "GetMicrotasksPolicy SetMicrotasksPolicy"),
    "Trace": u("garbage collection bookkeeping"),
})
table("Template", {"*": u(SETUP)})
table("FunctionTemplate", {
    "*": u(SETUP), "Cast": u(CAST),
    "GetFunction": n("the function a template makes in a context; it crosses as a callback entity"),
    "NewRemoteInstance": n("an object the page does not hold yet"),
})
table("ObjectTemplate", {
    "*": u(SETUP), "Cast": u(CAST),
    "NewInstance": n("an object the page does not hold yet"),
})
table("DictionaryTemplate", {"Cast": u(CAST), "New": u(SETUP),
                             "NewInstance": n("an object the page does not hold yet")})
table("Signature", {"Cast": u(CAST), "New": u(SETUP)})
table("FixedArray", {"Cast": u(CAST), "Get": u(HOST_DATA, True)})
table("Data", {"*": u(CAST)})
table("ValueSerializer", {
    "*": u("serializes into the embedder's own buffer; the getters it runs on the page's objects are recorded entries "
           "and nothing changes in the page")})
table("ValueDeserializer", {
    "ReadValue": n("objects built from bytes the embedder gave"),
    "*": u("reads the embedder's own bytes or settings")})
table("WasmMemoryObject", {"Cast": u(CAST), "Buffer": r("WasmMemoryObject::Buffer")})
table("WasmModuleObject", {
    "Cast": u(CAST),
    **group(n("a module the embedder compiled from bytes it gave; its bytes are recorded with the module"),
            "Compile FromCompiledModule"),
    "GetCompiledModule": u("the compiled bytes of a module the page holds, copied out"),
})
WASM_JS = "src/wasm/wasm-js.cc"
table("WasmStreaming", {
    **group(u("a callback that tells the embedder more code can be cached"), "SetMoreFunctionsCanBeSerializedCallback"),
    "Unpack": u(EMBEDDER_SLOT),
    **{method: r("WasmStreaming::" + method, WASM_JS)
       for method in ("OnBytesReceived", "Abort", "Finish", "SetUrl", "SetHasCompiledModuleBytes")},
})
table("WasmModuleCompilation", {
    "Finish": r("WasmModuleCompilation::Finish", WASM_JS),
    **group(u("collects the module's bytes before there is an isolate; they are recorded with the module when "
              "Finish makes it"), "OnBytesReceived Abort SetUrl SetHasCompiledModuleBytes"),
    "SetMoreFunctionsCanBeSerializedCallback": u("a callback that tells the embedder more code can be cached"),
})


# ---------------------------------------------------------------------------
# Isolate: callbacks and everything else.
# ---------------------------------------------------------------------------
def cb(kind, *sites):
    """host_callback of `kind`: RebHostCallbackScope with it is in each function."""
    return (CALLBACK, kind, sites)


def side(*sites):
    """Runs on the embedder's side: RebHostSideScope is in each function."""
    return (SIDE, None, sites)


def inert(reason):
    return (INERT, reason)


ISOLATE_CC = "src/execution/isolate.cc"
WASM_JS_CC = "src/wasm/wasm-js.cc"
GC_CALLBACK = ("runs inside a garbage collection, where the embedder may not read or change a page object")
TELEMETRY = "a telemetry or diagnostics sink: V8 tells the embedder, and nothing returns to the page"
UNREGISTER = "unregisters a callback; nothing happens in the page"
RECORDER_OWN = ("the recorder's own observation callback (patches 0020 to 0031): it reads the page's execution and "
                "never writes it")
PROCESS_DIES = "runs as the process stops; nothing returns to the page"

ISOLATE_CALLBACKS = {
    "AddBeforeCallEnteredCallback": inert(
        "runs as a call into V8 begins, before its entry record; the entry that follows is the record"),
    "AddCallCompletedCallback": side((ISOLATE_CC, "Isolate::FireCallCompletedCallbackInternal")),
    **group(inert(GC_CALLBACK), "AddGCEpilogueCallback AddGCPrologueCallback SetEmbedderRootsHandler"),
    **group(side(("src/execution/messages.cc", "MessageHandler::ReportMessageNoExceptions")),
            "AddMessageListener AddMessageListenerWithErrorLevel"),
    "AddMicrotasksCompletedCallback": side(("src/execution/microtask-queue.cc", "MicrotaskQueue::OnCompleted")),
    "AddNearHeapLimitCallback": cb(17, ("src/heap/heap.cc", "Heap::InvokeNearHeapLimitCallback")),
    **group(inert(UNREGISTER),
            "RemoveBeforeCallEnteredCallback RemoveCallCompletedCallback RemoveGCEpilogueCallback "
            "RemoveGCPrologueCallback RemoveMessageListeners RemoveMicrotasksCompletedCallback "
            "RemoveNearHeapLimitCallback"),
    "SetAbortOnUncaughtExceptionCallback": inert("answers a bool that decides whether the process aborts"),
    **group(inert(TELEMETRY),
            "SetAddCrashKeyCallback SetCrashKeyStringCallbacks SetAddHistogramSampleFunction SetCounterFunction "
            "SetCreateHistogramFunction SetEventLogger SetMetricsRecorder SetUseCounterCallback "
            "SetFilterETWSessionByURLCallback SetFilterETWSessionByURL2Callback SetJitCodeEventHandler "
            "SetCompiledScriptCallback SetDynamicScriptCompiledFromEmbedderCallback"),
    "SetAllowWasmCodeGenerationCallback": cb(2, ("src/wasm/wasm-module.cc", "IsWasmCodegenAllowed")),
    "SetArrayBufferDetachCallback": side(("src/objects/js-array-buffer.cc", "JSArrayBuffer::DetachInternal")),
    "SetExceptionPropagationCallback": side((ISOLATE_CC, "Isolate::ReportExceptionFunctionCallback"),
                                            (ISOLATE_CC, "Isolate::ReportExceptionPropertyCallback")),
    "SetFailedAccessCheckCallbackFunction": cb(8, (ISOLATE_CC, "Isolate::ReportFailedAccessCheck")),
    **group(inert(PROCESS_DIES), "SetFatalErrorHandler SetOOMErrorHandler"),
    "SetGetExternallyAllocatedMemoryInBytesCallback": inert("returns a number to the garbage collector's heuristics"),
    "SetHostCreateShadowRealmContextCallback": cb(12, (ISOLATE_CC, "Isolate::RunHostCreateShadowRealmContextCallback")),
    **group(cb(3, (ISOLATE_CC, "Isolate::RunHostImportModuleDynamicallyCallback")),
            "SetHostImportModuleDynamicallyCallback SetHostImportModuleWithPhaseDynamicallyCallback"),
    "SetHostInitializeImportMetaObjectCallback": cb(4, (ISOLATE_CC, "Isolate::RunHostInitializeImportMetaObjectCallback")),
    "SetIsJSApiWrapperNativeErrorCallback": cb(13, (ISOLATE_CC, "Isolate::IsJSApiWrapperNativeError")),
    **group(inert(RECORDER_OWN),
            "SetJsDispatchCallbacks SetJsInvocationCallbacks SetRuntimeBufferCallback SetWasmBrTableDispatchCallback "
            "SetWasmCallIndirectDispatchCallback SetWasmDispatchScopeCallback SetWasmExecutionCallbacks "
            "SetWasmGuestDispatchCallback SetWasmModuleBytesCallback"),
    "SetModifyCodeGenerationFromStringsCallback": cb(1, ("src/codegen/compiler.cc", "ModifyCodeGenerationFromStrings"),
                                                     ("src/builtins/builtins-function.cc",
                                                      "GetDynamicFunctionArgumentString")),
    "SetPrepareStackTraceCallback": cb(9, (ISOLATE_CC, "Isolate::RunPrepareStackTraceCallback")),
    "SetPromiseHook": side((ISOLATE_CC, "Isolate::RunPromiseHook")),
    "SetPromiseRejectCallback": side((ISOLATE_CC, "Isolate::ReportPromiseReject")),
    "SetReleaseCppHeapCallbackForTesting": inert("tests only"),
    "SetSharedArrayBufferConstructorEnabledCallback": cb(5, (ISOLATE_CC, "Isolate::IsSharedArrayBufferConstructorEnabled")),
    "SetWasmAsyncResolvePromiseCallback": inert(
        "runs from a task outside page code, where the embedder's API calls are already its own; settling the "
        "promise is a host_settle"),
    "SetWasmCustomDescriptorsEnabledCallback": cb(10, (ISOLATE_CC, "Isolate::IsWasmCustomDescriptorsEnabled")),
    "SetWasmInstanceCallback": cb(7, (WASM_JS_CC, "WebAssemblyInstanceImpl")),
    "SetWasmModuleCallback": cb(6, (WASM_JS_CC, "WebAssemblyModuleImpl")),
    "SetWasmLoadSourceMapCallback": cb(11, ("src/wasm/wasm-code-manager.cc", "WasmCode::TryLoadSourceMap")),
    "SetWasmStreamingCallback": inert(
        "the callback is a v8::Function the embedder made, and every call of it is a host_call"),
}
CALLBACKISH = re.compile(r"Callback|Handler|Hook|Listener|Function$|Recorder|Logger|Delegate")

ISLAND = "isolate lifecycle or thread bookkeeping; no page object is involved"
HEAP_INFO = "numbers or addresses about memory, code or the heap; nothing of a page"
GC_HINT = "a hint to the garbage collector; the page can only observe garbage collection timing, which a recording does not claim to reproduce"
SETTING = ("an isolate setting the embedder makes before or between runs; it is not in the stream, and a replay "
           "makes the same setting by itself")
RECORDER_API = "the recorder's own interface for Wasm and JavaScript capture; it is not a page input"
THROW = ("throws into the page; the exception is the one the embedder's callback leaves pending and is recorded as "
         "the exception of that call's host_return")
ISOLATE_OTHER = {
    **group(u(ISLAND), "Allocate Free New new delete Initialize Deinitialize Dispose Enter Exit GetCurrent "
                       "TryGetCurrent GetGroup IsDead IsInUse InContext Freeze DiscardThreadSpecificMetadata "
                       "HasPendingBackgroundTasks IsHeapLimitIncreasedForDebugging IncreaseHeapLimitForDebugging "
                       "RestoreOriginalHeapLimit RetryCustomAllocate AutomaticallyRestoreInitialHeapLimit"),
    **group(u(HEAP_INFO), "GetHeapStatistics GetHeapSpaceStatistics GetHeapCodeAndMetadataStatistics "
                          "GetHeapObjectStatisticsAtLastGC NumberOfHeapSpaces NumberOfTrackedHeapObjectTypes "
                          "MeasureMemory GetHeapProfiler GetCppHeap GetCodeRange GetEmbeddedCodeRange CopyCodePages "
                          "GetJSEntryStubs GetStackSample DumpAndResetStats GetHashSeed GetArrayBufferAllocator "
                          "AdjustAmountOfExternalAllocatedMemory"),
    **group(u(GC_HINT), "ClearCachesForTesting ClearKeptObjects ContextDisposedNotification LowMemoryNotification "
                        "MemoryPressureNotification RequestGarbageCollectionForTesting "
                        "IsolateInBackgroundNotification IsolateInForegroundNotification"),
    **group(u("the next time the page asks the machine for an offset or the locale is a host_read"),
            "DateTimeConfigurationChangeNotification LocaleConfigurationChangeNotification"),
    **group(u(SETTING), "SetAllowAtomicsWait SetBatterySaverMode SetMemorySaverMode SetPriority SetIdle SetIsLoading "
                        "SetIsInputHandling SetStackLimit SetCaptureStackTraceForUncaughtExceptions "
                        "GetStackTraceLimit SetMicrotasksPolicy GetMicrotasksPolicy"),
    **group(u(EMBEDDER_SLOT, True), "GetData SetData GetNumberOfDataSlots GetContinuationPreservedEmbedderData "
                                    "GetContinuationPreservedEmbedderDataV2 SetContinuationPreservedEmbedderData "
                                    "SetContinuationPreservedEmbedderDataV2 GetDataFromSnapshotOnce"),
    **group(u("returns a context or the options of the running script, which page code cannot name", True),
            "GetCurrentContext GetEnteredOrMicrotaskContext GetIncumbentContext GetCurrentHostDefinedOptions"),
    **group(u(RECORDER_API), "DrainRebWasmDispatchScope RememberRebWasmDispatchScope IsRebWasmBrTableDispatch "
                             "IsRebWasmCallIndirectDispatch IsRebWasmJitless ResetWasmGuestCapture "
                             "GetCurrentJsInvocation GetCurrentWasmGuestContext GetRuntimeBufferAllocatingScript"),
    **group(u(THROW, True), "ThrowError ThrowException"),
    **group(u("ends the running script; the entry it ends is recorded as terminated"),
            "TerminateExecution CancelTerminateExecution"),
    "RequestInterrupt": u("runs embedder code between page instructions; v8-isolate.h forbids it to re-enter the "
                          "isolate, so it cannot reach a page object"),
    **group(u(RETURNS_BOOL), "HasPendingException IsExecutionTerminating"),
    "PerformMicrotaskCheckpoint": u("runs the queued microtasks; each is a recorded entry of kind 4"),
    "EnqueueMicrotask": r("MicrotaskQueue::EnqueueMicrotask", "src/execution/microtask-queue.cc"),
    "GetDefaultLocale": u("the locale string, which the configuration record holds (host_read kind 6)", True),
    "ValidateAndCanonicalizeUnicodeLocaleId": u(RETURNS_STRING, True),
    "InstallConditionalFeatures": r("Isolate::InstallConditionalFeatures"),
}
CLASS_TABLE["Isolate"] = ISOLATE_OTHER
