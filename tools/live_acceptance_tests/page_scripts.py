"""Every page script parses, and V8 records the frames the stack cases expect."""

from __future__ import annotations

import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

from live_acceptance import driver, stacks, tabs
from live_acceptance_tests.support import NODE, fixture_for_all, request


SCRIPT = re.compile(r"<script(?P<attributes>[^>]*)>(?P<body>[\s\S]*?)</script>")


# Pages served only with a query, beside every exact .html route.
QUERY_PAGES = ("/", "/tabs/sw/last.html?r=popup", "/tabs/sw/last.html?r=nav", "/tabs/many.html?i=1",
               f"/tabs/sw/many-frame.html?i={tabs.MANY_TABS - 1}", "/tabs/redirect?n=0&r=nav")


@unittest.skipUnless(NODE, "Node.js is not installed")
class PageScripts(unittest.TestCase):
    """Every page script parses, and V8 records the frames the stack cases expect."""

    @classmethod
    def setUpClass(cls):
        cls.fx = fixture_for_all()

    @classmethod
    def tearDownClass(cls):
        cls.fx.stop()

    def test_every_page_and_served_script_parses(self):
        pages = {*QUERY_PAGES, *(path for path in self.fx.paths() if path.endswith(".html"))}
        served = [path for path in self.fx.paths() if path.endswith(".js")] + ["/__lib.js", "/limits/script?i=1"]
        self.assertGreater(self.parse(self.fx, sorted(pages), served), 40)

    def test_the_pages_of_areas_with_their_own_sessions_parse(self):
        for name, area in driver.OWN_SESSIONS.items():
            with self.subTest(area=name), area.fixture().start() as fx:
                pages = [path for path in fx.paths() if path.endswith(".html")]
                served = [path for path in fx.paths() if path.endswith(".js")]
                self.assertGreater(self.parse(fx, pages, served), 0)

    def parse(self, fx, pages: list[str], served: list[str]) -> int:
        """How many scripts these pages and routes serve, each one checked by Node.js."""
        with tempfile.TemporaryDirectory() as directory:
            files = []

            def keep(name: str, text: bytes, suffix: str = ".js") -> None:
                path = Path(directory) / (re.sub(r"[^A-Za-z0-9]+", "_", name) + suffix)
                path.write_bytes(text)
                files.append(path)

            for page in pages:
                status, _, body = request(fx.port, page)
                self.assertEqual(status, 200, page)
                for index, match in enumerate(SCRIPT.finditer(body.decode())):
                    if "src=" in match["attributes"]:
                        continue
                    if "speculationrules" in match["attributes"] or "importmap" in match["attributes"]:
                        json.loads(match["body"])
                        continue
                    module = 'type="module"' in match["attributes"]
                    keep(f"{page}_{index}", match["body"].encode(), ".mjs" if module else ".js")
            for path in served:
                status, _, body = request(fx.port, path)
                self.assertEqual(status, 200, path)
                keep(path, body, ".mjs" if path.endswith("module.js") else ".js")
            for path in files:
                checked = subprocess.run([NODE, "--check", str(path)], capture_output=True, text=True, check=False)
                self.assertEqual(checked.returncode, 0, f"{path.name}: {checked.stderr}")
            return len(files)

    def frames(self, source: str, filename: str) -> list:
        """The frames V8 records in this script at its fetch call: (file, line, async)."""
        runner = f"""
const vm = require('vm');
Error.stackTraceLimit = Infinity;
const captured = [];
const sandbox = {{
  fetch() {{
    const saved = Error.prepareStackTrace;
    Error.prepareStackTrace = (_, sites) => sites;
    const sites = new Error().stack;
    Error.prepareStackTrace = saved;
    captured.push(sites.filter(site => site.getFileName() === {json.dumps(filename)})
      .map(site => [site.getFileName(), site.getLineNumber(), site.isAsync()]));
    return Promise.resolve();
  }},
  REB: {{sleep: ms => new Promise(resolve => setTimeout(resolve, ms)), run: (_, work) => work(), beacon() {{}}}},
}};
vm.runInNewContext({json.dumps(source)}, sandbox, {{filename: {json.dumps(filename)}}});
setTimeout(() => console.log(JSON.stringify(captured)), 200);
"""
        out = subprocess.run([NODE, "-e", runner], capture_output=True, text=True, check=True).stdout
        captured = json.loads(out)
        self.assertEqual(len(captured), 1, f"{filename} called fetch {len(captured)} times")
        return captured[0]

    def test_150_frame_expectation_matches_v8(self):
        observed = self.frames(stacks.DEEP, "/stacks/deep.js")
        self.assertEqual(len(observed), 150)
        self.assertEqual([(name, line) for name, line, _ in observed], stacks.expected_deep())

    def test_recursion_expectation_matches_v8(self):
        observed = self.frames(stacks.RECURSIVE, "/stacks/recursion.js")
        self.assertEqual(len(observed), 5000)
        self.assertEqual([(name, line) for name, line, _ in observed], stacks.expected_recursion())
        kept = stacks.kept_frames(stacks.expected_recursion())
        self.assertEqual((len(kept), kept[0], kept[-1]), (stacks.FRAME_LIMIT, tuple(observed[0][:2]),
                                                          tuple(observed[-1][:2])))

    def test_await_expectation_matches_v8(self):
        observed = self.frames(stacks.AWAITS, "/stacks/await.js")
        self.assertEqual([line for _, line, is_async in observed if is_async], stacks.expected_await_lines())
