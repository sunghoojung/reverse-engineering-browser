# Parity with the official Brave

A server can decide what program to send, and a program can decide what to do,
from what the browser looks like. A capture shows what an ordinary visitor gets
only as far as the research browser looks like the Brave ordinary visitors run.

The research browser gets there by being the same thing: built from what Brave
ships, with nothing a page can see changed by accident, measured, and kept
current. Nothing here overrides a value a page reads. An old engine with a new
version string is easier to tell apart than an honest old one, and
[the architecture](../architecture/technical-architecture.md#build-and-update-pipeline)
rules it out.

## What a page can tell apart today

Measured on 2026-12-21, Apple silicon, five runs each: the paired v0.6.0 browser
against the official Brave v1.99.57 for Apple silicon, both Chromium
157.0.8103.79. The page reads 91 facts, listed with their meaning in
[`facts.py`](../../tools/brave_parity/facts.py).

**The same:** the user agent and client hints, every navigator field,
`navigator.brave`, every global, interface, property and CSS property of a page
and a worker (about 22,000 names), the text of native functions, `Error.stack`
and its limit, permissions, codecs, the step of `performance.now()` (100 µs),
WebGL identity and pixels, text widths, request headers and their order for
twelve kinds of request, and the TLS ClientHello. This holds with no launch
flags, with capture as low as a session goes, and with the default capture.

**Different:**

| What a page sees | Official | Ours | Cause | Fix |
| --- | --- | --- | --- | --- |
| Known ad and tracker scripts from another site | Blocked | Loaded | The browser has no Shields filter lists. Brave's update server answers a build without Brave's service key with status 403, and the launcher's `--disable-component-update` kept Brave from reading lists already in the profile | [Prepare the lists](#give-sessions-the-filter-lists) once; no rebuild |
| Building and laying out 4000 elements | 13 ms | 120 ms | The v0.6.0 build is not an official one, which leaves Chromium's and V8's debug checks (`DCHECK`) in and optimization out. Compiling scripts takes 4 to 6 times as long, most other work about twice | Next build: `dcheck_always_on=false`, now in the distribution script |
| Calls before a stack overflow | 14,100 | 11,300 | The same build | The same |
| A hot Wasm loop | 9 ms | 9 ms with low capture, 34 ms with the default | Wasm dispatch capture keeps every Wasm function in V8's first compiler. The official Brave started with `--liftoff-only` alone takes 31 ms | Per session: `REB_NATIVE_WASM_DISPATCH=0 REB_NATIVE_WASM_CALL_INDIRECT=0`. Otherwise a V8 change |
| 200,000 WebGL parameter reads | 9 ms | 62 ms, or 100 ms while WebGL is captured | The debug checks, then the WebGL probe | The build; the probe's share stays |

The times are medians on a busy machine. The ratios are what to read. That the
debug checks cause the build row is a reading of the build arguments, of the
check texts compiled into the browser, and of Chromium's own note that they "can
halve overall performance". No run separates them from the missing optimization;
the next build does.

**Not decided by this check:**

- Brave gives canvas, audio, plugins, processor count, voices, window sizes and
  a few others a new disguise on every start, in both browsers. The check sees
  that both vary. It cannot see a difference underneath.
- HTTP/2 and HTTP/3 settings: the loopback server speaks HTTP/1.1 and reads
  only the first message of TLS.
- Studies: the official Brave downloads a list of experiments and the research
  browser does not. On that day an official profile that had its list read the
  same as a new one.
- Anything a page reads later than the first half minute, or only after a click.

## Run the check

It needs macOS, Python 3.10 or newer and two browsers. Windows open for a few
seconds a run. Every run gets a new temporary profile, and pages come only from
loopback. Keep other work off the machine, or the times mean little.

Get the official Brave of the pinned version, check it, and copy it out of the
disk image into a scratch folder. Do not install it: it would become the
default for links, or replace your own Brave.

```sh
VERSION=$(cat browser/config/brave-core.rev)
curl -fLO "https://github.com/brave/brave-browser/releases/download/$VERSION/Brave-Browser-arm64.dmg"
curl -fLO "https://github.com/brave/brave-browser/releases/download/$VERSION/Brave-Browser-arm64.dmg.sha256"
shasum -a 256 -c Brave-Browser-arm64.dmg.sha256
hdiutil attach -nobrowse -readonly -mountpoint ./brave-image Brave-Browser-arm64.dmg
ditto "brave-image/Brave Browser.app" "Brave Browser.app" && hdiutil detach ./brave-image
spctl -a -vv "Brave Browser.app"   # must name Brave Software, Inc.
```

Then collect both and compare. `--session` starts the browser through the real
launcher and needs the helpers of `make check`; leave it out for any browser
without the project's switches.

```sh
CHECK="python3 tools/check-brave-parity.py"
$CHECK components --browser "Brave Browser.app" --out lists
$CHECK collect --browser "Brave Browser.app" --components lists --out runs/official.json --runs 5
$CHECK collect --browser "$RESEARCH_BRAVE" --components lists --session default --out runs/ours.json --runs 5
$CHECK compare runs/official.json runs/ours.json
```

`compare` prints each difference with its cause and exits 1 when one has none.
Causes live in
[`known-differences.json`](../../tools/brave_parity/known-differences.json), each
bound to the browser or the session it was measured in. For a new difference,
find the cause before adding it: collect the research browser without
`--session` to separate the build from the launcher, then add one launcher flag
at a time with `--flag=--name`. Remove an entry when a build removes its
difference.

Both browsers get three flags so they start unattended:
`--no-first-run`, `--no-default-browser-check` and `--use-mock-keychain`. The
session launcher passes the same three.

A value that could describe the machine is stored as a digest under
`parity.key`, made beside the first collection. Two collections compare only
under the same key. Do not commit either.

## Give sessions the filter lists

```sh
python3 tools/check-brave-parity.py components \
  --browser "Brave Browser.app" --out ~/.config/origin-trace/brave-components
```

This starts the official Brave with an empty profile, waits about five minutes
for the lists it downloads by itself, and keeps those Shields reads (12 MB). From
then on every session, from the app, `make live` or an agent, copies them into
its profile, and Shields blocks what the official Brave blocks. The session
summary says which lists it used and from when. Another folder is
`REB_BRAVE_COMPONENTS=/path`; an empty value starts without lists, and a
localhost-only session never uses them.

With the lists, a script that Shields blocks does not run, so a session holds no
evidence of what it would have done. That is what a visitor of the page gets.
Start without lists to study such a script.

Prepare the folder again with each refresh, or monthly: move the old one away
first. Nothing downloads lists during a session.

## Stay current

```sh
python3 tools/check-brave-currency.py
```

It reads the pins, asks GitHub for Brave's stable desktop releases, downloads
only the upstream files the patches touch, and replays all patches on them in
order. `--target v1.100.58` asks about one release. The
[Brave currency](../../.github/workflows/brave-currency.yml) workflow runs it
every Monday and writes the report to its job summary, nowhere else. It is green
when it could measure, however far behind the pin is.

A patch that applies can still fail to compile or mean something else, so the
report is a lower bound on the work. On 2026-12-21:

| Brave | Chromium | Files that need a hand (of 273) | Patches that apply untouched (of 120) |
| --- | --- | --- | --- |
| v1.99.57, the pin | 157 | 0 | 120 |
| v1.100.58, one version on | 158 | 33 | 87 |
| v1.101.67, stable that day | 159 | 61 | 66 |

The pin was 6 desktop releases, two Chromium versions and 33 days behind. V8 is
where the work is: 29 of the 33 files, then 42 of the 61.

### Recommended cadence

Brave moved to Chromium 157, 158 and 159 within about three weeks (12 November
to 3 December 2026), and its installs update themselves. The user agent carries
the major version, so a page sees an old browser from its first request.

1. **Every Chromium version: move the pins and patches, without a build.** The
   patch work about doubles with each version skipped, and it needs no Brave
   checkout: CI compiles the V8 half.
2. **Every second version, about monthly: build and pair.** That keeps captures
   at most two versions behind. Build at once when a page under study treats the
   old version differently, or for a security fix in the wild.
3. **After each build:** run the parity check against the official Brave of the
   same version before the release, and prepare the filter lists again.

One refresh costs the maintainer one build on the Mac that builds Brave: 150 GiB
free, a download of the new source, and a compile that takes hours because a new
Chromium leaves little of the compiler cache usable. After it come the
acceptance session and the paired release. The patch work before it can be done
by an agent from the currency report, following the
[maintenance procedure](../../.agents/skills/reb-brave-verify/references/fork-maintenance.md).
What an agent cannot do is find the compile errors in the Chromium and Brave
halves; expect a few rounds of those on the build day.
