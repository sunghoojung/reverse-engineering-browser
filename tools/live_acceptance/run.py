"""One live session's run: its fixture, evidence reads and trusted input."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
import shutil
import subprocess
import time
from typing import Callable

from live_acceptance.evidence import ApiError, Session, find_rows, request_records, row_tabs
from live_acceptance.fixture import Fixture
from live_acceptance.report import Report


def brotli_encoder() -> tuple[Callable[[bytes], bytes] | None, str]:
    """A brotli encoder: the Python module when installed, else the brotli CLI."""
    try:
        import brotli  # type: ignore[import-not-found]

        return brotli.compress, "the Python brotli module"
    except ImportError:
        pass
    tool = shutil.which("brotli")
    if tool:
        def encode(data: bytes) -> bytes:
            return subprocess.run([tool, "-c"], input=data, capture_output=True, check=True).stdout

        return encode, tool
    return None, "no brotli encoder: neither the Python brotli module nor a brotli executable on PATH"


@dataclass
class Options:
    brotli: Callable[[bytes], bytes] | None = None
    brotli_source: str = ""
    # The Brave under test, for a page an area runs again without a session.
    brave: Path | None = None


@dataclass
class Run:
    kind: str
    fixture: Fixture
    report: Report
    session: Session
    options: Options
    _rows: list[dict] | None = None
    _records: tuple | None = None
    click_unavailable: str | None = None
    notes: list[str] = field(default_factory=list)
    # What a drive measured for its verify, by area name.
    measurements: dict[str, object] = field(default_factory=dict)

    @property
    def api(self):
        return self.session.api

    def url(self, path: str) -> str:
        return self.fixture.origin + path

    def open(self, path: str) -> bool:
        try:
            self.api.open_url(self.url(path))
            return True
        except (ApiError, OSError) as error:
            self.report.failed("setup", f"open {path}", str(error))
            return False

    def wait(self, issue: str, names: list[str], timeout: float = 60,
             why: Callable[[], str] | None = None) -> bool:
        """Wait for page beacons; one FAIL names any that never arrived, and what `why` says of it."""
        missing = self.fixture.wait_beacons(names, timeout)
        if missing:
            self.report.failed(issue, "page", "beacon never arrived: " + ", ".join(sorted(missing))
                               + (f". {why()}" if why else ""))
        return not missing

    def result(self, name: str) -> tuple[bool, object]:
        """A REB.run result: (ok, value or error text)."""
        value = self.fixture.beacon(name)
        if not isinstance(value, dict):
            return False, f"no result for {name}"
        return bool(value.get("ok")), value.get("value") if value.get("ok") else value.get("error")

    def rows(self, refresh: bool = False) -> list[dict]:
        if self._rows is None or refresh:
            self._rows = self.api.rows()
        return self._rows

    def records(self, refresh: bool = False):
        if self._records is None or refresh:
            self._records = request_records(self.api)
        return self._records

    def forget(self) -> None:
        """Drop cached evidence, so a read taken while pages ran is not verified."""
        self._rows = None
        self._records = None

    def tab_of(self, target: str) -> str | None:
        """The tab of a document the fixture served: the tab its own row names."""
        for row in find_rows(self.rows(), target=target):
            tabs = row_tabs(row)
            if row.get("tab_id") not in (None, "0"):
                return row["tab_id"]
            if tabs:
                return sorted(tabs)[0]
        return None

    def click(self, issue: str, case: str, **target: object) -> bool:
        """A trusted click through `session_action`, which needs Accessibility."""
        if self.click_unavailable:
            return False
        try:
            self.api.action({"action": "click", **target})
            return True
        except ApiError as error:
            # No Accessibility permission for the app that runs reb-api, or not macOS.
            if error.code == "dependency_unavailable" or error.status == 501:
                self.click_unavailable = str(error)
            self.notes.append(f"{issue} {case}: trusted click failed: {error}")
            return False
        except OSError as error:
            self.notes.append(f"{issue} {case}: trusted click failed: {error}")
            return False

    def open_box(self) -> dict | None:
        """The dialog or box that is open in the browser now."""
        return self.api.get("/api/browser/tabs").get("dialog")

    def in_the_way(self) -> str:
        """What keeps a click from working, for a page that did not get one."""
        try:
            tabs = self.api.get("/api/browser/tabs")
        except (ApiError, OSError) as error:
            return f"the browser's tabs could not be read: {error}"
        box = tabs.get("dialog")
        found = [f"a dialog of kind {box['kind']} is open ({box.get('title', 'no title')}): {box.get('note', '')}"] if box else []
        if tabs.get("browser_marks"):
            found.append(f"the browser marks {tabs['browser_marks']}")
        return "; ".join(found) or "no dialog is open and the browser marks no blocked popup"

    def saved_download(self, issue: str, name: str, content: bytes) -> None:
        """A download of a fresh profile lands in the session folder without a question.

        Every session here has a fresh profile. In another one macOS puts the question where to save
        on the browser's window, where it takes every click and key until it is answered."""
        saved = Path(self.session.document["session_dir"]) / "downloads" / name

        def arrived() -> bool:
            return saved.is_file() and saved.read_bytes() == content

        deadline = time.monotonic() + 15
        while not arrived() and time.monotonic() < deadline:
            time.sleep(0.5)
        problems = [] if arrived() else [f"{name} is not in the session's downloads folder"]
        try:
            box = self.open_box()
            if box and box.get("blocks_input"):
                problems.append(f"the browser asks: {box}")
                # Later steps click, so it must not stay.
                self.api.post("/api/browser/actions", {"action": "answer_dialog", "accept": False})
        except ApiError as error:
            self.notes.append(f"{issue} a download's save question: {error}")
        self.report.check(issue, "a download in a fresh profile", problems,
                          "saved in the session's downloads folder, and the browser asked nothing")

    def holding_box(self) -> dict | None:
        """The browser's own box that lies on its window now, when one is open."""
        box = self.open_box() or {}
        return box if box.get("holds_window") else None

    def asked_download(self, issue: str, path: str, name: str, behind: str) -> None:
        """Where to save a file is asked in a box that takes every click and key of the window.

        A click must be refused with its name, and Escape must close it. A fresh profile asks only
        where it cannot save, so its downloads folder takes no file while the page at `path` sends
        `name`. The page has a button called `behind`."""
        case = "a download's save question"
        if self.click_unavailable:
            return
        folder = Path(self.session.document["session_dir"]) / "downloads"
        folder.chmod(0o500)
        try:
            self.open(path)
            deadline = time.monotonic() + 15
            while not (box := self.holding_box()) and time.monotonic() < deadline:
                time.sleep(0.5)
            if not box:
                self.report.failed(issue, case, "the browser did not ask where to save a file it cannot save")
                return
            problems = []
            try:
                self.api.action({"action": "click", "role": "button", "name": behind})
                problems.append("a click behind it was not refused")
            except ApiError as error:
                if error.code != "dialog_open":
                    problems.append(f"a click behind it answered {error.code}: {error}")
            closed = 0
            while box and closed < 8:
                self.api.action({"action": "press", "key": "Escape"})
                closed += 1
                time.sleep(1)
                box = self.holding_box()
            if box:
                problems.append(f"Escape did not close it: {box}")
            if (folder / name).exists():
                problems.append(f"{name} was saved although nobody said where")
            self.report.check(issue, case, problems, "a click is refused while it is open, and Escape closed it")
        except ApiError as error:
            if error.code == "dependency_unavailable" or error.status == 501:
                self.click_unavailable = str(error)
            self.notes.append(f"{issue} {case}: {error}")
        finally:
            folder.chmod(0o700)
