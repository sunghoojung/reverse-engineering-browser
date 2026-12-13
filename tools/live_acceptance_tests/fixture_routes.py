"""Each case's fixture routes answer as the live drivers expect."""

from __future__ import annotations

import gzip
import http.client
import json
import select
import shutil
import subprocess
import unittest

from live_acceptance import baseline, bodies, cookies, headers, limits, tabs, wasm
from live_acceptance.fixture import payload, sha256
from live_acceptance_tests.support import (ENCODER, ENCODER_SOURCE, NODE, dechunk, fixture_for_all, header_values, raw_get,
                                       read_to_end, request)


class FixtureRoutes(unittest.TestCase):
    """Each case's routes answer as the live drivers expect."""

    @classmethod
    def setUpClass(cls):
        cls.fx = fixture_for_all()
        cls.port = cls.fx.port

    @classmethod
    def tearDownClass(cls):
        cls.fx.stop()

    def get(self, path, **kwargs):
        return request(self.port, path, **kwargs)

    def test_index_links_every_page_area(self):
        status, _, body = self.get("/")
        self.assertEqual(status, 200)
        for name in ("baseline", "stacks", "headers", "cookies", "bodies", "limits", "debugger", "tabs", "volume",
                     "reserve", "wasm", "wasm-every", "tracked", "console-tables", "guest-tables"):
            self.assertIn(f"/{name}/index.html".encode(), body)

    def test_header_hops_redirect_twice_with_repeated_headers(self):
        status, sent, _ = self.get("/headers/hop1?r=1", headers={"X-Reb-Probe": "one"})
        self.assertEqual((status, header_values(sent, "Location")), (302, ["/headers/hop2?r=1"]))
        self.assertEqual(header_values(sent, "X-Reb-Multi"), ["first", "second"])
        self.assertEqual(header_values(sent, "Set-Cookie"), ["hdr_hop1=one; Path=/"])
        status, sent, _ = self.get("/headers/hop2?r=1", headers={"X-Reb-Probe": "one"})
        self.assertEqual((status, header_values(sent, "Location")), (307, ["/headers/final?r=1"]))
        status, sent, body = self.get("/headers/final?r=1", headers={"X-Reb-Probe": "one"})
        self.assertEqual(status, 200)
        self.assertIn(b"X-Reb-Probe: one", body)
        receipt = self.fx.receipts("/headers/final")[-1]
        self.assertIn(("X-Reb-Probe", "one"), receipt.request.headers)
        self.assertEqual(receipt.response_headers, sent)

    def test_large_response_header_block_stays_below_chromium_limit(self):
        _, sent, _ = self.get("/headers/large?r=1")
        receipt = self.fx.receipts("/headers/large")[-1]
        self.assertGreaterEqual(receipt.head_bytes, headers.LARGE_BLOCK_MIN)
        self.assertLess(receipt.head_bytes, 256 * 1024)
        self.assertEqual(len(header_values(sent, "X-Reb-Large-07")[0]), headers.LARGE_VALUE)
        self.assertEqual(receipt.response_headers, sent)

    def test_set_cookie_variants_and_cross_site_names(self):
        _, sent, _ = self.get("/cookies/set?r=same")
        parsed = [cookies.parse_set_cookie(line) for line in header_values(sent, "Set-Cookie")]
        self.assertEqual([c["name"] for c in parsed], [variant[0] for variant in cookies.VARIANTS])
        by_name = {c["name"]: c for c in parsed}
        self.assertEqual((by_name["srv_none_secure"]["same_site"], by_name["srv_none_secure"]["secure"]), ("None", True))
        self.assertTrue(by_name["srv_httponly"]["http_only"])
        self.assertEqual(by_name["srv_plain"]["same_site"], "Unspecified")
        origin = f"http://localhost:{self.port}"
        _, sent, _ = self.get("/cookies/set?r=cross", headers={"Origin": origin}, host="localhost")
        self.assertTrue(all(cookies.parse_set_cookie(line)["name"].endswith("_x")
                            for line in header_values(sent, "Set-Cookie")))
        self.assertEqual(header_values(sent, "Access-Control-Allow-Origin"), [origin])
        self.assertEqual(header_values(sent, "Access-Control-Allow-Credentials"), ["true"])

    def test_preflight_only_for_known_routes(self):
        asked = {"Origin": f"http://localhost:{self.port}", "Access-Control-Request-Method": "GET",
                 "Access-Control-Request-Headers": "x-reb-probe"}
        status, sent, _ = self.get("/headers/hop1", method="OPTIONS", headers=asked)
        self.assertEqual((status, header_values(sent, "Access-Control-Allow-Headers")), (204, ["x-reb-probe"]))
        self.assertEqual(self.get("/nowhere", method="OPTIONS", headers=asked)[0], 404)

    def test_pages_name_the_live_cross_site_origin(self):
        _, _, body = self.get("/cookies/index.html")
        self.assertIn(f"http://localhost:{self.port}/cookies/cross.html".encode(), body)
        _, sent, body = self.get("/debugger/index.html")
        self.assertEqual(header_values(sent, "Content-Security-Policy"), ["img-src 'self'"])
        self.assertIn(f"http://localhost:{self.port}/debugger/blocked.png".encode(), body)
        _, _, body = self.get("/meta/index.html")
        self.assertIn(f"http://localhost:{self.port}/meta/eval".encode(), body)

    def test_gzip_and_brotli_decode_to_the_recorded_bytes(self):
        _, sent, body = self.get("/bodies/gzip?r=1")
        self.assertEqual(header_values(sent, "Content-Encoding"), ["gzip"])
        self.assertEqual(gzip.decompress(body), bodies.GZIP_TEXT)
        self.assertEqual(self.fx.receipts("/bodies/gzip")[-1].decoded_body, bodies.GZIP_TEXT)
        if ENCODER is None:
            self.skipTest(f"the brotli case is not served: {ENCODER_SOURCE}")
        _, sent, body = self.get("/bodies/brotli?r=1")
        self.assertEqual(header_values(sent, "Content-Encoding"), ["br"])
        decoder = shutil.which("brotli")
        if decoder:
            plain = subprocess.run([decoder, "-d", "-c"], input=body, capture_output=True, check=True).stdout
        else:
            import brotli  # type: ignore[import-not-found]
            plain = brotli.decompress(body)
        self.assertEqual(plain, bodies.BROTLI_TEXT)

    def test_chunked_and_event_stream_bodies(self):
        head, _, wire = read_to_end(raw_get(self.port, "/bodies/chunked?r=1")).partition(b"\r\n\r\n")
        self.assertIn(b"Transfer-Encoding: chunked", head)
        self.assertEqual(dechunk(wire), b"".join(bodies.CHUNKS))
        _, sent, body = self.get("/bodies/sse?r=1")
        self.assertEqual(header_values(sent, "Content-Type"), ["text/event-stream"])
        self.assertTrue(body.startswith(b"retry: 3600000\n\n"))
        self.assertTrue(body.endswith(b"event: end\ndata: done\n\n"))
        self.assertEqual(self.fx.receipts("/bodies/sse")[-1].decoded_body, body)

    def test_redirect_and_revalidation(self):
        status, sent, _ = self.get("/bodies/redirect?r=1")
        self.assertEqual((status, header_values(sent, "Location")), (302, ["/bodies/redirect-target?r=1"]))
        status, sent, _ = self.get("/bodies/etag?r=1")
        self.assertEqual((status, header_values(sent, "ETag")), (200, [bodies.ETAG]))
        status, _, body = self.get("/bodies/etag?r=1", headers={"If-None-Match": bodies.ETAG})
        self.assertEqual((status, body), (304, b""))

    def test_aborted_download_stops_mid_body(self):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        connection.request("GET", "/bodies/abort-download?r=1")
        response = connection.getresponse()
        self.assertIn("attachment", response.getheader("Content-Disposition"))
        self.assertEqual(response.getheader("Content-Length"), str(1024 * 1024))
        with self.assertRaises(http.client.IncompleteRead) as cut:
            response.read()
        connection.close()
        self.assertEqual(len(cut.exception.partial), 64 * 1024)
        receipt = self.fx.receipts("/bodies/abort-download")[-1]
        self.assertTrue(receipt.aborted)
        self.assertFalse(receipt.completed)
        self.assertEqual(receipt.decoded_body, payload("aborted-download", 1024 * 1024)[:64 * 1024])

    def test_parallel_bodies_are_distinct(self):
        digests = {sha256(self.get(f"/bodies/parallel?i={i}")[2]) for i in range(bodies.PARALLEL)}
        self.assertEqual(len(digests), bodies.PARALLEL)

    def test_burst_then_silence_until_released(self):
        gate = "bodies:burst-release"
        self.fx.gate(gate).clear()
        raw = raw_get(self.port, "/bodies/burst?r=1")
        first_chunk = f"{bodies.BURST:x}\r\n".encode() + payload("burst", bodies.BURST) + b"\r\n"
        data = b""
        while b"\r\n\r\n" not in data or len(data.partition(b"\r\n\r\n")[2]) < len(first_chunk):
            data += raw.recv(65536)
        self.assertEqual(data.partition(b"\r\n\r\n")[2], first_chunk)
        self.assertEqual(select.select([raw], [], [], 0.5)[0], [], "the server kept writing before the release")
        self.fx.release(gate)
        wire = read_to_end(raw, data).partition(b"\r\n\r\n")[2]
        self.assertEqual(dechunk(wire), payload("burst", bodies.BURST) + payload("burst-tail", 4096))
        self.fx.gate(gate).clear()

    def test_service_worker_scripts_and_preload(self):
        for path in ("/tabs/sw/sw.js", "/tabs/sw/import.js", "/bodies/sw/sw.js"):
            status, sent, _ = self.get(path)
            self.assertEqual(status, 200)
            self.assertTrue(header_values(sent, "Content-Type")[0].startswith("text/javascript"))
        _, _, body = self.get("/bodies/sw/preload.html", headers={"Service-Worker-Navigation-Preload": "true"})
        self.assertEqual(body, bodies.PRELOAD)
        receipt = self.fx.receipts("/bodies/sw/preload.html")[-1]
        self.assertEqual(receipt.request.header("Service-Worker-Navigation-Preload"), "true")

    def test_request_bodies_and_long_targets(self):
        large = payload("five-mib", 5 * 1024 * 1024 + 7)
        self.assertEqual(self.get("/limits/json", method="POST", body=large)[0], 200)
        self.assertEqual(self.fx.receipts("/limits/json")[-1].request.body, large)
        parts = [payload("stream-a", 65536), payload("stream-b", 1000)]
        self.get("/limits/stream", method="POST", body=iter(parts))
        receipt = self.fx.receipts("/limits/stream")[-1]
        self.assertTrue(receipt.request.chunked)
        self.assertEqual(receipt.request.body, b"".join(parts))
        target = "/limits/graphql?query=" + "f" * 8200
        self.get(target)
        self.assertEqual(self.fx.receipts("/limits/graphql")[-1].request.target, target)
        status, sent, _ = self.get("/limits/post-307", method="POST", body=b"again")
        self.assertEqual((status, header_values(sent, "Location")), (307, ["/limits/post-307-target"]))
        _, _, body = self.get("/limits/script?i=3")
        self.assertEqual(body.decode(), limits.script_source(3))

    def test_tabs_routes(self):
        status, sent, _ = self.get("/tabs/redirect?n=2&r=nav")
        self.assertEqual((status, header_values(sent, "Location")), (302, ["/tabs/redirect?n=1&r=nav"]))
        _, _, body = self.get("/tabs/redirect?n=0&r=nav")
        self.assertIn(b"tabs:redirect-nav", body)
        _, sent, _ = self.get("/tabs/download?r=1")
        self.assertIn("attachment", header_values(sent, "Content-Disposition")[0])
        _, _, body = self.get(f"/tabs/sw/many-frame.html?i={tabs.MANY_TABS - 1}")
        self.assertIn(b"tabs:all-open", body)
        _, _, body = self.get("/tabs/sw/many-frame.html?i=0")
        self.assertNotIn(b"tabs:all-open", body)
        _, _, body = self.get("/tabs/sw/last.html?r=popup")
        self.assertIn(b"window.close()", body)

    def test_beacons_and_gates(self):
        self.get("/__beacon?m=probe", method="POST", body=json.dumps({"ok": True, "value": 3}).encode())
        self.assertEqual(self.fx.beacon("probe"), {"ok": True, "value": 3})
        self.assertEqual(self.fx.wait_beacons(["probe", "absent"], 0.2), {"absent"})
        status, _, body = self.get("/__wait?k=never&t=0.2")
        self.assertEqual((status, body), (504, b"timeout"))
        self.fx.release("now")
        status, _, body = self.get("/__wait?k=now&t=5")
        self.assertEqual((status, body), (200, b"go"))
        self.assertEqual(self.fx.receipts("/__beacon"), [])
        self.assertEqual(self.get("/nowhere")[0], 404)

    def test_metadata_route_sets_a_fixture_secret(self):
        _, sent, _ = self.get("/meta/echo?r=2")
        self.assertIn("reb-secret-server-cookie", header_values(sent, "Set-Cookie")[0])

    @unittest.skipUnless(NODE, "Node.js is not installed")
    def test_wasm_modules_validate_and_run(self):
        from live_acceptance.binary import wasm_dispatch, wasm_import_caller
        script = """
const [dispatch, caller, paced] = process.argv.slice(1).map(hex => Buffer.from(hex, 'hex'));
const {pick} = new WebAssembly.Instance(new WebAssembly.Module(dispatch)).exports;
let stack = '';
const imports = {env: {f: () => { stack = new Error().stack; }}};
new WebAssembly.Instance(new WebAssembly.Module(caller), imports).exports.run();
const {run} = new WebAssembly.Instance(new WebAssembly.Module(paced)).exports;
console.log(JSON.stringify({picks: [0, 1, 2, 3].map(pick), stack, runs: [0, 1, 39, 40, 41].map(run)}));
"""
        out = subprocess.run([NODE, "-e", script, wasm_dispatch().hex(), wasm_import_caller().hex(), wasm.MODULE.hex()],
                             capture_output=True, text=True, check=True).stdout
        result = json.loads(out)
        self.assertEqual(result["picks"], baseline.PICKS)
        # Selector 0 takes the br_table's first arm in every function; any other its default.
        self.assertEqual(result["runs"], [1, 2, 2, 2, 2])
        self.assertRegex(result["stack"], r"reb_inner[\s\S]*reb_run")
