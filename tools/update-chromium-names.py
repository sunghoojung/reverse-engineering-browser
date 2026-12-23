#!/usr/bin/env python3
"""Keep the names of the Chromium enums the browser records by number.

The probes store some Chromium enum values as they are: cookie reasons as bit
numbers, net errors, resource types and others. Chromium renumbers several of
these enums whenever a value is added or removed, so a list copied by hand
names an old browser's values. The one copy is
apps/research-ui/evidence_models_chromium.js: the page loads it, and the
backend compiles it in (src/chromium_names.rs).

  --check              the file names the pinned version (part of `make lint`)
  --check --source S   and says exactly what the Chromium tree S says
  --write --source S   write it from S, a Chromium tree with Brave in S/brave
  --write --download   write it from the pinned version's files on GitHub
"""

import argparse
import json
from pathlib import Path
import re
import sys
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "apps/research-ui/evidence_models_chromium.js"
HEAD = """// Names of the Chromium enum values the browser records by number, at the
// version browser/config/chromium.rev pins. Written by
// tools/update-chromium-names.py from that version's source: do not edit. The
// backend compiles this file in, so it is the one copy of these names. A part
// of the evidence models; loads after evidence_models.js.
"""
OPEN, CLOSE = "const chromiumNames = Object.freeze(", ");\n"

COOKIE_STATUS = "net/cookies/cookie_inclusion_status.h"
COOKIE_CONSTANTS = "net/cookies/cookie_constants.h"
NET_ERRORS = "net/base/net_error_list.h"
# Brave adds its own net errors in front of Chromium's list.
BRAVE_NET_ERRORS = "brave/chromium_src/net/base/net_error_list.h"


def lowered(prefix):
    return lambda name: name.removeprefix(prefix).lower() if name.startswith(prefix) else None


def directive(name):
    """ScriptSrcElem is the directive script-src-elem."""
    return re.sub(r"(?<=[a-z])(?=[A-Z])", "-", name).lower()


# Section, file, enum and what each value is called. A dictionary is our own
# wording for each value; a value it does not know stops the tool, so a new one
# is named by a person. None leaves a value out.
DOCUMENT, OTHER = "doc", "other"
ENUMS = (
    ("cookie_exclusions", COOKIE_STATUS, "ExclusionReason", lowered("EXCLUDE_")),
    ("cookie_warnings", COOKIE_STATUS, "WarningReason", lowered("WARN_")),
    ("cookie_priorities", COOKIE_CONSTANTS, "CookiePriority", {
        "COOKIE_PRIORITY_LOW": "Low", "COOKIE_PRIORITY_MEDIUM": "Medium", "COOKIE_PRIORITY_HIGH": "High"}),
    ("cookie_effective_same_site", COOKIE_CONSTANTS, "CookieEffectiveSameSite", {
        "NO_RESTRICTION": "None", "LAX_MODE": "Lax", "STRICT_MODE": "Strict",
        "LAX_MODE_ALLOW_UNSAFE": "Lax-allowing-unsafe", "UNDEFINED": "Undefined", "COUNT": None}),
    ("cookie_source_schemes", COOKIE_CONSTANTS, "CookieSourceScheme", {
        "kUnset": "unset", "kNonSecure": "non_secure", "kSecure": "secure"}),
    # As the Fetch policy names, which DevTools shows.
    ("referrer_policies", "net/url_request/referrer_policy.h", "ReferrerPolicy", {
        "CLEAR_ON_TRANSITION_FROM_SECURE_TO_INSECURE": "no-referrer-when-downgrade",
        "REDUCE_GRANULARITY_ON_TRANSITION_CROSS_ORIGIN": "strict-origin-when-cross-origin",
        "ORIGIN_ONLY_ON_TRANSITION_CROSS_ORIGIN": "origin-when-cross-origin",
        "NEVER_CLEAR": "unsafe-url", "ORIGIN": "origin", "CLEAR_ON_TRANSITION_CROSS_ORIGIN": "same-origin",
        "ORIGIN_CLEAR_ON_TRANSITION_FROM_SECURE_TO_INSECURE": "strict-origin", "NO_REFERRER": "no-referrer"}),
    ("csp_directives", "services/network/public/mojom/content_security_policy.mojom", "CSPDirectiveName", directive),
    # Traffic's class of each type; `other` is then classed by MIME type.
    ("resource_type_classes", "third_party/blink/public/mojom/loader/resource_load_info.mojom", "ResourceType", {
        "kMainFrame": DOCUMENT, "kSubFrame": DOCUMENT, "kStylesheet": "css", "kScript": "js", "kImage": "img",
        "kFontResource": "font", "kSubResource": OTHER, "kObject": OTHER, "kMedia": "media", "kWorker": "js",
        "kSharedWorker": "js", "kPrefetch": OTHER, "kFavicon": "img", "kXhr": "xhr", "kPing": OTHER,
        "kServiceWorker": "js", "kCspReport": OTHER, "kPluginResource": OTHER,
        "kNavigationPreloadMainFrame": DOCUMENT, "kNavigationPreloadSubFrame": DOCUMENT, "kJson": OTHER}),
    # The other enum of that name, which a memory_cache_reuse record holds.
    ("memory_cache_type_classes", "third_party/blink/renderer/platform/loader/fetch/resource.h", "ResourceType", {
        "kImage": "img", "kCSSStyleSheet": "css", "kScript": "js", "kFont": "font", "kRaw": OTHER,
        "kSVGDocument": OTHER, "kXSLStyleSheet": OTHER, "kLinkPrefetch": OTHER, "kTextTrack": OTHER,
        "kAudio": "media", "kVideo": "media", "kManifest": OTHER, "kSpeculationRules": OTHER, "kMock": OTHER,
        "kDictionary": OTHER}),
)
# A limit the C++ core states as a number, and the section whose last value it is.
LIMITS = (("include/reb/network_scope.hpp", r"kMemoryCacheReuseResourceTypeLimit = (\d+);", "memory_cache_type_classes"),)


class Mismatch(Exception):
    pass


def pin(name):
    return (ROOT / f"browser/config/{name}.rev").read_text(encoding="utf-8").strip()


def enum_values(text, name):
    """The (enumerator, value) pairs of a C++ or Mojo enum, without its aliases.

    An alias is an enumerator set to another one, such as kMaxValue or
    MAX_EXCLUSION_REASON: it names no value of its own.
    """
    text = re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.S)
    bodies = re.findall(rf"\benum\s+(?:class\s+)?{name}\b\s*(?::\s*[\w:]+\s*)?\{{(.*?)\}}", text, re.S)
    if len(bodies) != 1:
        raise Mismatch(f"{len(bodies)} enums are named {name}, not one")
    pairs, following = [], 0
    for item in filter(None, (part.strip() for part in bodies[0].split(","))):
        matched = re.fullmatch(r"(\w+)(?:\s*=\s*([-\w]+))?", item)
        if not matched:
            raise Mismatch(f"{name} holds {item!r}, which this tool cannot read")
        label, given = matched.groups()
        if given is not None and not re.fullmatch(r"-?\d+", given):
            if given not in dict(pairs):
                raise Mismatch(f"{name}::{label} is {given}, which is no value of it")
            continue
        value = following if given is None else int(given)
        if value in (known for _, known in pairs):
            raise Mismatch(f"{name} gives {value} two names")
        pairs.append((label, value))
        following = value + 1
    return pairs


def named_values(text, name, wording):
    out = {}
    for label, value in enum_values(text, name):
        if isinstance(wording, dict) and label not in wording:
            raise Mismatch(f"{name}::{label} is new: say what it is called in {Path(__file__).name}")
        word = wording[label] if isinstance(wording, dict) else wording(label)
        if word is not None:
            out[str(value)] = word
        elif not isinstance(wording, dict):
            raise Mismatch(f"{name}::{label} has no name")
    return out


def net_errors(*texts):
    found = [pair for text in texts for pair in re.findall(r"^NET_ERROR\((\w+),\s*(-\d+)\)", text, re.M)]
    out = {code: name for name, code in found}
    if len(out) != len(found) or not out:
        raise Mismatch(f"{len(found)} net errors have {len(out)} codes")
    return dict(sorted(out.items(), key=lambda pair: -int(pair[0])))


def names(read, version):
    """Everything the file holds, from `read`, which returns a source file's text."""
    out = {"chromium": version}
    for section, path, enum, wording in ENUMS:
        try:
            out[section] = named_values(read(path), enum, wording)
        except Mismatch as error:
            raise Mismatch(f"{path}: {error}") from error
    out["net_errors"] = net_errors(read(NET_ERRORS), read(BRAVE_NET_ERRORS))
    return out


def rendered(value):
    return HEAD + OPEN + json.dumps(value, indent=1) + CLOSE


def stored():
    text = OUTPUT.read_text(encoding="utf-8")
    if not text.startswith(HEAD + OPEN) or not text.endswith(CLOSE):
        raise Mismatch(f"{OUTPUT.relative_to(ROOT)} is not as this tool writes it")
    value = json.loads(text[len(HEAD + OPEN):-len(CLOSE)])
    if rendered(value) != text:
        raise Mismatch(f"{OUTPUT.relative_to(ROOT)} was edited by hand")
    return value


def tree(source):
    return lambda path: (source / path).read_text(encoding="utf-8")


def download(path):
    if path.startswith("brave/"):
        url = f"brave/brave-core/{pin('brave-core')}/{path.removeprefix('brave/')}"
    else:
        url = f"chromium/chromium/{pin('chromium')}/{path}"
    with urllib.request.urlopen(f"https://raw.githubusercontent.com/{url}", timeout=60) as answer:
        return answer.read().decode("utf-8")


def tree_version(source):
    """The Chromium version of a tree. Brave writes its own over chrome/VERSION,
    so git's tag at the checkout's commit says it."""
    import subprocess
    done = subprocess.run(["git", "-C", str(source), "tag", "--points-at", "HEAD"], capture_output=True, text=True)
    tags = [tag for tag in done.stdout.split() if re.fullmatch(r"\d+(\.\d+){3}", tag)]
    return tags[0] if len(tags) == 1 else None


def differences(kept, found):
    for section in found:
        if section == "chromium":
            continue
        before, after = kept.get(section, {}), found[section]
        for value in sorted({*before, *after}, key=int):
            if before.get(value) != after.get(value):
                yield f"{section} {value}: the file says {before.get(value)}, the source {after.get(value)}"


def check(source):
    kept, version = stored(), pin("chromium")
    if kept["chromium"] != version:
        raise Mismatch(f"the names are those of Chromium {kept['chromium']} and the pin is {version}: "
                       f"run {Path(__file__).name} --write with that version's source")
    for path, pattern, section in LIMITS:
        limit = re.search(pattern, (ROOT / path).read_text(encoding="utf-8"))
        last = max(map(int, kept[section]))
        if not limit or int(limit.group(1)) != last:
            raise Mismatch(f"{path} must allow every value of {section}, up to {last}")
    if source:
        found = list(differences(kept, names(tree(source), version)))
        if found:
            raise Mismatch("the names differ from the source tree:\n  " + "\n  ".join(found))


def self_test():
    """A value added in the middle renames what follows, and is never missed."""
    header = "enum class R {\n  // One, two.\n  EXCLUDE_A = 0,\n  EXCLUDE_B,\n  MAX = EXCLUDE_B\n};"
    word = lowered("EXCLUDE_")
    before = named_values(header, "R", word)
    assert before == {"0": "a", "1": "b"}, before
    after = named_values(header.replace("EXCLUDE_B,", "EXCLUDE_NEW,\n  EXCLUDE_B,"), "R", word)
    assert after == {"0": "a", "1": "new", "2": "b"}, after
    assert len(list(differences({"r": before}, {"r": after}))) == 2
    assert named_values("enum E { A = 0, // x\n B = 4, C, };", "E", str.lower) == {"0": "a", "4": "b", "5": "c"}
    assert directive("ScriptSrcV2") == "script-src-v2" and directive("BaseURI") == "base-uri"
    for bad, words in ((header, {"EXCLUDE_A": "a"}), (header.replace("EXCLUDE_B,", "OTHER,"), word),
                       ("enum R { A = 1, B = 1 };", str.lower), ("", str.lower)):
        try:
            named_values(bad, "R", words)
        except Mismatch:
            continue
        raise AssertionError(f"accepted {bad!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--write", action="store_true")
    parser.add_argument("--source", type=Path, help="a Chromium source tree at the pin")
    parser.add_argument("--download", action="store_true", help="read the pinned files from GitHub")
    options = parser.parse_args()
    try:
        if options.check:
            self_test()
            check(options.source)
            return 0
        if bool(options.source) == options.download:
            parser.error("--write needs --source or --download")
        if options.source and tree_version(options.source) not in (None, pin("chromium")):
            raise Mismatch(f"{options.source} is Chromium {tree_version(options.source)}, not the pin {pin('chromium')}")
        read = download if options.download else tree(options.source)
        OUTPUT.write_text(rendered(names(read, pin("chromium"))), encoding="utf-8")
        check(options.source)
        return 0
    except Mismatch as error:
        print(f"{Path(__file__).name}: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
