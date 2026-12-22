"""Every set of bytes a page hands to WebAssembly leaves one record with its outcome."""

from __future__ import annotations

import base64
import hashlib

from live_acceptance.binary import _name, _section, wasm_dispatch, wasm_import_caller
from live_acceptance.fixture import Fixture, bytes_response
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "#633"
NAME = "modules"
# A header, then a section V8 does not know with a length past the end.
INVALID = b"\0asm\x01\0\0\0\x63\x7f"
LOADED = wasm_dispatch() + _section(0, _name("reb-modules") + b"loaded")
VALIDATED = wasm_import_caller() + _section(0, _name("reb-modules") + b"validated")

INDEX = document("module records", f"""<script>
const bytes = text => Uint8Array.from(atob(text), letter => letter.charCodeAt(0));
REB.run('modules:loaded', async () => {{
  const invalid = bytes('{base64.b64encode(INVALID).decode()}');
  let refused = '';
  try {{ new WebAssembly.Module(invalid); }} catch (error) {{ refused = error.name + ': ' + error.message; }}
  const validated = [WebAssembly.validate(bytes('{base64.b64encode(VALIDATED).decode()}')),
                     WebAssembly.validate(invalid)];
  const loaded = new Uint8Array(await (await fetch('/modules/loaded.wasm')).arrayBuffer());
  const first = new WebAssembly.Module(loaded);
  // The store must hold the bytes before a second load can name them.
  await REB.sleep(3000);
  const second = await WebAssembly.compile(loaded);
  return {{refused, validated, exports: [first, second].map(module => WebAssembly.Module.exports(module).length)}};
}});
</script>""")


def install(fx: Fixture, _options: Options) -> None:
    fx.page("/modules/index.html", INDEX)
    fx.route("/modules/loaded.wasm", lambda _r: bytes_response(LOADED, "application/wasm"))


def drive(run: Run) -> None:
    run.open("/modules/index.html")
    run.wait(ISSUE, ["modules:loaded"], 60)


def module_records(run: Run, source: bytes) -> list[dict]:
    digest = hashlib.sha256(source).hexdigest()
    found = []
    for event in run.api.events("script_compiled"):
        record = event.get("compiled_script") or {}
        if record.get("kind") == "wasm_module" and record.get("sha256") == digest:
            found.append({**record, "event": event["sequence_number"]})
    return found


def stored(run: Run, source: bytes) -> bool:
    digest = hashlib.sha256(source).hexdigest()
    return any(artifact.get("sha256") == digest and run.api.content(artifact["artifact_id"]) == source
               for artifact in run.api.artifacts())


def shape(records: list[dict]) -> list[tuple]:
    return [(record["origin"], record["outcome"]) for record in records]


def verify(run: Run) -> None:
    report = run.report
    ok, value = run.result("modules:loaded")
    if not ok or not isinstance(value, dict):
        report.failed(ISSUE, "module page", str(value))
        return

    records = module_records(run, INVALID)
    want = [("webassembly_module", "invalid"), ("webassembly_validate", "invalid")]
    problems = [] if sorted(shape(records)) == sorted(want) else [f"records {shape(records)}, expected {want}"]
    if not stored(run, INVALID):
        problems.append("the invalid bytes are not stored")
    errors = [run.api.content(artifact["artifact_id"]).decode("utf-8", "replace")
              for artifact in run.api.artifacts(kind="wasm_error")]
    # The page's message starts with the call's name; V8's reason is the rest.
    reason = value["refused"].rpartition("): ")[2]
    if not reason or not any(reason in error for error in errors):
        problems.append(f"no wasm_error artifact holds {reason!r}: {errors}")
    report.check(ISSUE, "invalid Wasm bytes", problems, f"two records, the bytes, and V8's text {reason!r}")

    records = module_records(run, VALIDATED)
    problems = [] if shape(records) == [("webassembly_validate", "validated")] else [f"records {shape(records)}"]
    if value["validated"] != [True, False] or not stored(run, VALIDATED):
        problems.append(f"the page read {value['validated']}, bytes stored: {stored(run, VALIDATED)}")
    report.check(ISSUE, "WebAssembly.validate", problems, "one validated record with its bytes")

    records = module_records(run, LOADED)
    want = [("webassembly_module", "compiled"), ("webassembly_compile", "compiled")]
    problems = [] if shape(records) == want else [f"records {shape(records)}, expected {want}"]
    if [record["retention"] for record in records] != ["queued", "duplicate"]:
        problems.append(f"retentions {[record['retention'] for record in records]}, expected queued then duplicate")
    if not stored(run, LOADED):
        problems.append("the module's bytes are not stored")
    report.check(ISSUE, "module loaded twice", problems, "two records and one copy of the bytes")
