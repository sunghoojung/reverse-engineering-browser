"""The every-record and tables session kinds."""

from __future__ import annotations

import json
from pathlib import Path
import tempfile
import unittest

from live_acceptance import console_tables, driver, guest_tables, tracked, wasm_every
from live_acceptance_tests.support import OPTIONS, request


class WasmEveryRecordStore(unittest.TestCase):
    """The every-record area counts the store as it grows and finds a repeated or missing ordinal."""

    @staticmethod
    def record(kind: str, process: int, index: int, offset: int) -> bytes:
        payload = bytearray(128)
        payload[offset:offset + 4] = index.to_bytes(4, "little")
        return json.dumps({"process_id": process, "monotonic_time_ns": str(1_000 + index), "category": "vm",
                           "type": kind, "payload_encoding": "hex", "payload": payload.hex()},
                          separators=(",", ":")).encode() + b"\n"

    def test_counts_a_growing_store_and_names_holes(self):
        dispatch, indirect = "wasm_dispatch_observation", "wasm_indirect_observation"
        lines = [self.record(dispatch, 7, index, 20) for index in range(3)]
        lines += [self.record(indirect, 7, index, 28) for index in (0, 2, 2)]
        lines.append(self.record("wasm_dispatch_overflow", 7, 0, 20))
        lines.append(self.record(dispatch, 8, 0, 20))
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "events.jsonl"
            whole = b"".join(lines)
            tail = wasm_every.Tail(path)
            tail.read()
            self.assertEqual(tail.counted, 0, "a store not yet written counts nothing")
            # A line cut mid-write is counted once it is whole.
            path.write_bytes(whole[:len(lines[0]) + 20])
            tail.read()
            self.assertEqual(tail.counted, 1)
            path.write_bytes(whole)
            tail.read()
            self.assertEqual(tail.counted, 7)
            decoded = wasm_every.decode(path)
        streams = decoded.streams
        self.assertEqual(streams[dispatch].count, 4)
        self.assertEqual(streams[dispatch].holes(), {})
        self.assertEqual(streams[dispatch].repeats, 0)
        self.assertEqual(streams[indirect].count, 3)
        self.assertEqual(streams[indirect].repeats, 1)
        self.assertEqual(streams[indirect].holes(), {7: 1})
        self.assertEqual(decoded.losses, {"wasm_dispatch_overflow": 1})
        self.assertEqual(decoded.total(), 7)

    def test_the_kind_starts_with_every_record(self):
        kind = driver.KINDS["wasm-every"]
        self.assertEqual(kind.flags, [*driver.CONTENT_FLAGS, "--wasm-every-record"])
        self.assertEqual(kind.areas, [wasm_every])
        self.assertNotIn("--wasm-every-record", driver.KINDS["content"].flags, "the paced area keeps its windows")


class TablesKind(unittest.TestCase):
    """The tables session arms 300 sites and a guest limit past 256 from files it writes before launch."""

    def test_arguments_write_the_site_file_and_the_adapter(self):
        tool = tracked.site_tool()
        with tempfile.TemporaryDirectory() as root:
            arguments = driver.KINDS["tables"].arguments(Path(root))
            self.assertEqual(arguments[0::2], ["--js-invocation-sites", "--guest-adapter"])
            sites_text = Path(arguments[1]).read_text(encoding="utf-8")
            adapter_text = Path(arguments[3]).read_text(encoding="utf-8")
        sites = json.loads(sites_text)["sites"]
        self.assertEqual(len(sites), tracked.SITES)
        self.assertGreater(tracked.SITES, 256)
        self.assertEqual(sites_text, tool.sites_text(tracked.sites()), "the file is the tool's canonical text")
        raw = tracked.SCRIPT.encode()
        for index, site in enumerate(sites):
            self.assertEqual(raw[site["byte_offset"]:site["byte_offset"] + 6], b"(value", index)
            self.assertTrue(raw[:site["byte_offset"]].endswith(tracked.function_name(index).encode()), index)
        recipe = json.loads(adapter_text)
        original = json.loads((guest_tables.FIXTURE / "adapter.json").read_text(encoding="utf-8"))
        self.assertEqual(recipe.pop("sample_limit"), guest_tables.SAMPLE_LIMIT)
        original.pop("sample_limit")
        self.assertEqual(recipe, original, "only the sample limit changes")
        self.assertEqual(adapter_text, json.dumps(json.loads(adapter_text), sort_keys=True, separators=(",", ":")))
        self.assertEqual(driver.KINDS["tables"].areas, [tracked, console_tables, guest_tables])

    def test_reports_map_each_frame_to_its_document(self):
        found = [{"record": "injected", "text": "", "document_id": "9"},
                 {"record": "report", "text": "start ?0", "document_id": "9"},
                 {"record": "report", "text": "start ?12", "document_id": "21"},
                 {"record": "report", "text": "again ?0", "document_id": "9"},
                 {"record": "refused", "text": "start ?5", "document_id": "4"}]
        self.assertEqual(console_tables.reports(found, "start"), {0: "9", 12: "21"})
        self.assertEqual(console_tables.reports(found, "again"), {0: "9"})

    def test_guest_packages_serve_only_installed_files(self):
        fixture = driver.build_fixture([guest_tables], OPTIONS).start()
        try:
            for path in ("/guest-tables/node_modules/../adapter.json", "/guest-tables/node_modules/%2e%2e/adapter.json",
                         "/guest-tables/node_modules/missing.mjs"):
                status, _, _ = request(fixture.port, path)
                self.assertEqual(status, 404, path)
            status, _, body = request(fixture.port, "/guest-tables/index.html")
            self.assertEqual(status, 200)
            self.assertIn(json.dumps(guest_tables.SOURCE).encode(), body)
        finally:
            fixture.stop()
