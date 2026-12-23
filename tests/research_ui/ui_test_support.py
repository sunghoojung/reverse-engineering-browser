"""Read the shipped interface for focused source-contract tests."""

# Keeps PEP 604 annotations unevaluated on the macOS system Python 3.9.
from __future__ import annotations

import re
from pathlib import Path
from html.parser import HTMLParser

UI_DIRECTORY = Path(__file__).resolve().parents[2] / "apps" / "research-ui"
# A script tag that names an evidence model must be exactly this, so that tag
# order is load order. tools/evidence-models-source.mjs applies the same rule.
EVIDENCE_MODEL_TAG = re.compile(r'<script src="(evidence_models(?:_[a-z0-9_]+)?\.js)">')


class _ShippedFiles(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.stylesheets: list[str] = []
        self.names: list[str] = []
        self.evidence_models: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        values = dict(attrs)
        if tag == "script":
            text = self.get_starttag_text() or ""
            if "evidence_models" in text.lower():
                plain = EVIDENCE_MODEL_TAG.fullmatch(text)
                if not plain:
                    raise ValueError(
                        f"index.html must load an evidence model with a plain script tag, not {text}"
                    )
                self.evidence_models.append(plain.group(1))
            source = values.get("src")
            if source and Path(source).name == source:
                self.names.append(source)
        elif tag == "link" and values.get("rel") == "stylesheet":
            source = values.get("href")
            if source and Path(source).name == source:
                self.stylesheets.append(source)


def _shipped_files() -> _ShippedFiles:
    parser = _ShippedFiles()
    parser.feed((UI_DIRECTORY / "index.html").read_text(encoding="utf-8"))
    return parser


def read_ui_sources() -> str:
    parser = _shipped_files()
    return "\n".join(
        (UI_DIRECTORY / name).read_text(encoding="utf-8")
        for name in ("index.html", *parser.stylesheets, *parser.names)
    )


def read_evidence_models() -> str:
    """count_text.js, evidence_models.js and its evidence_models_*.js parts, in
    their index.html order: classic scripts that share one page scope."""
    names = _shipped_files().evidence_models
    if names[:1] != ["evidence_models.js"]:
        raise ValueError("index.html must load evidence_models.js before its parts")
    return "\n".join((UI_DIRECTORY / name).read_text(encoding="utf-8") for name in ["count_text.js", *names])
