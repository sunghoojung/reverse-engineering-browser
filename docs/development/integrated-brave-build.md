# Integrated Brave build candidate

The native Console (#112), renderer admission (#131), worker
(#129 → #140 → #141), and proxy (#138) foundations are already integrated into
`main`, together with later native compilation and application repairs. This
guide builds a **new source candidate** from a recorded revision. A source merge
or passing repository CI does not establish that revision's pinned-browser build
or runtime acceptance; record the separate evidence below before making those
claims. Worker and proxy foundations remain dormant.

## One build path

Use a clean checkout of the intended source revision on an Apple silicon Mac with
full Xcode (including an already accepted license), C++20 and zlib, Make,
Python 3.8 or newer, Rust/Cargo, Node.js >=24.16.0 and <25, and Corepack or pnpm
11.11.0 or newer (Brave `v1.99.57` declares that minimum and its install refuses an
older pnpm, including the one a Corepack cache recorded for an earlier pin). The entrypoint never
installs system tools, accepts licenses, changes global Xcode selection, or enables
worker/proxy capture. Set `DEVELOPER_DIR` for a nonstandard full Xcode location,
and `REB_NODE_DIRECTORY` for the supported Node installation if necessary.
For initialization, first builds and unproven/incomplete builds, keep at least
150 GiB free on the Brave filesystem; 200–250 GiB is recommended. When the pins
are those of a finished build, [carry that build forward](#carrying-a-finished-build-forward)
instead: it compiles only what changed and measures the disk it needs.
A full source build takes hours. A small Linux workspace is not a build host.

From the repository root:

```sh
# Record this exact source revision with your build evidence.
git rev-parse HEAD
# First build only: downloads the pinned upstream source trees.
./scripts/build-integrated-brave.sh --init
# Later builds with the same initialized checkout:
./scripts/build-integrated-brave.sh
```

For a different build disk, set `REB_BRAVE_WORKTREE=/absolute/path/to/worktree`
for both invocations. For an already initialized checkout only, the existing
`REB_BRAVE_DIRECTORY=/absolute/path/to/src/brave` override is supported.
The wrapper refuses a mismatched `--init` destination and stops on any failure.
It checks all three upstream pins before mutation, rejects revision, integration,
remote and output overrides, and refuses unrecognized upstream edits. First-run
`--init` requires clean upstream checkouts. A missing checkout is initialized
normally. A pristine unborn Brave Git repository left before the first successful
fetch is also admitted only for `--init`: it must contain only its own `.git`, no
index entries, refs or pending operations, and only official Brave fetch remote
URLs. Custom hooks, hook/monitor configuration or configuration includes require
inspection and are refused.
This narrowly permits safe initialization to continue; a partial checkout with
user content, a wrong remote, symlinks or initialized mismatched pins still stops.
Repeated runs without `--init` accept only the exact locally recorded post-sync
state for this integration commit,
including ignored overlay/patch destinations; symlink destinations are refused.
The private source receipt is `build/integrated-brave-state.json`. Only after
all browser, native tests, companion build and signature steps succeed does the
wrapper write `build/integrated-brave-complete.json`. These are local build
receipts, not source artifacts. `make clean` keeps every
`build/integrated-brave-*` file, because they describe the upstream checkout
rather than build output.

One build, sync, bootstrap, carry or `advance-patch` uses an upstream workspace at a
time. Each takes the lock `.reb-source.lock` beside the workspace's `src/` and
refuses to start while another holds it. The wrapper passes its lock only to the
steps that change sources, so a compiler cache daemon cannot keep holding it.

### Resuming an interrupted build

Before each step that changes upstream sources (initialization, sync, and
Brave's branding and policy preparation), the wrapper names the step in
`build/integrated-brave-pending.json`. The sync intent also records the exact
planned result of every patched file and overlay. If the wrapper is interrupted,
rerun the same command. A rerun resumes only when:

- **initialization** (`--init` again): Brave-core differs from its pin only by
  the pre-initialization patches and `.env`. Chromium and V8 continue
  downloading. A rerun without `--init` is refused with that instruction.
- **sync**: nothing outside REB overlay and patch destinations changed, and every
  overlay destination still holds its pre-sync or overlay bytes. Each stack
  resumes from its applied prefix, and the result must equal the recorded plan
  before the receipt is written.
- **preparation**: Brave-core and V8 are unchanged, and every Chromium path that
  changed holds the exact bytes of a Brave-core file, as Brave's branding and
  policy copies do. The wrapper reports how many such paths it admitted.

Anything else is refused as an unexplained edit. A completed step removes the
intent. Do not edit or delete an intent to admit a checkout.

A verified repeat for the exact integration commit, upstream state, component
output path, GN args and browser executable can use an adaptive free-space
reserve: the larger of **50 GiB or the allocated size of the existing component
output**. This conservatively leaves room to duplicate the existing output during
rebuilding/linking plus a substantial minimum; it is a headroom heuristic, not a
guarantee against running out of disk. Initialization always requires 150 GiB.
Missing/stale/incomplete successful-build proof, changed source/args/browser, or
an unmeasurable output never earns the smaller reserve. The disk check runs
before downloads, synchronization or build changes. Source/pin errors still
stop the build independently of free space.
If a receipt is missing or no longer matches and no interrupted step explains
the difference, preserve the checkout and use a fresh pinned worktree. Never
stash/reset/clean or discard edits to bypass this guard. The helper does none of
those operations.

An explicit handoff can preserve an incomplete build across a tooling-only
update or exact patch-owner relocation. Both source checkouts must be clean,
the previous commit must be an ancestor, and its unchanged private receipt must
still match every upstream input. Application code, native interfaces, protocols,
pins and overlays must remain identical; ordered patch diffs must be identical
after removing only nested-checkout routing prefixes. Any changed hunk, unknown
edit or existing conflicting destination receipt is refused. This does not
transfer successful-build proof or relax the first-build disk reserve.

Keep the previous checkout and receipt, then run from the updated source:

```sh
python3 tools/check-integrated-brave-state.py adopt \
  --repository "$PWD" --brave /existing/worktree/src/brave \
  --receipt "$PWD/build/integrated-brave-state.json" \
  --previous-repository /previous/source-checkout \
  --previous-receipt /previous/source-checkout/build/integrated-brave-state.json
REB_BRAVE_DIRECTORY=/existing/worktree/src/brave ./scripts/build-integrated-brave.sh
```

The command writes a new receipt and `build/integrated-brave-handoff.json`;
it never modifies the previous receipt. Preserve an existing destination receipt
separately before requesting a handoff. Other production input changes require a fresh pinned checkout.

For a compatibility fix that changes exactly one existing patch-owned source
file, `advance-patch` can preserve an interrupted build. Both source checkouts
must be clean committed revisions with recorded ancestry. Pins, overlays,
ordered patch names and destination inventories must stay identical. All three
upstream checkouts must match the previous receipt exactly before preflight.
The command reverses the old stack and applies the new stack in a temporary
index, refuses additions/deletions/mode changes and files above 16 MiB, and
updates only the single preflighted file. Real Git index entries stay unchanged.

```sh
python3 tools/check-integrated-brave-state.py advance-patch \
  --repository "$PWD" --brave /existing/worktree/src/brave \
  --receipt "$PWD/build/integrated-brave-state.json" \
  --previous-repository /previous/source-checkout \
  --previous-receipt /previous/source-checkout/build/integrated-brave-state.json
REB_BRAVE_DIRECTORY=/existing/worktree/src/brave ./scripts/build-integrated-brave.sh
```

The previous receipt is preserved. Private before/after backups and
`build/integrated-brave-patch-advance.json` record the exact transition. A normal
failure restores only the command's own known bytes; concurrent unknown edits
are preserved and marked `needs_review`. That mark stays: a repeat refuses
until a person has inspected the destination and moved the audit aside, even if
the file later holds familiar bytes. Repeating an interrupted operation accepts
only its recorded before/after file with unchanged surrounding inputs and index
entries. Backups are published only once complete. A completed repeat is a
no-op. Preserve conflicting receipts
or audits separately; never edit them to admit an unexplained source state.
Successful-build proof and the smaller disk reserve are not inherited.

### Carrying a finished build forward

A new release often keeps the pins and only adds patches and edits overlay
files. `--carry` builds such a commit from a copy of the last finished build, and
compiles only what the changes reach. The result has the same proof as a fresh
`--init` at that commit: the same guarded steps run, and they record the same
upstream state.

```sh
# In a clean, new checkout of the commit to build:
export REB_BRAVE_WORKTREE=/absolute/path/to/new-folder
./scripts/build-integrated-brave.sh --carry /path/to/the/previous/source-checkout
```

- The previous source checkout is the one that built the finished browser, still
  at that commit, with both receipts in its `build/`.
- `REB_BRAVE_WORKTREE` names a folder that does not exist yet. Its full path must
  be **as long as the finished workspace's path**, because Siso's binary records
  hold the path. The refusal prints both lengths.
- `zstd` must be on `PATH` (`brew install zstd`).

To check everything and see the disk figures without copying anything, run:

```sh
python3 tools/check-integrated-brave-state.py carry --dry-run \
  --repository "$PWD" --brave "$REB_BRAVE_WORKTREE/src/brave" \
  --receipt "$PWD/build/integrated-brave-state.json" \
  --previous-repository /path/to/the/previous/source-checkout \
  --previous-receipt /path/to/the/previous/source-checkout/build/integrated-brave-state.json
```

What happens, in this order:

1. The changes between the two commits are checked. The finished workspace must
   hold exactly what its receipts record. It is only read, never written.
2. The workspace is copied with `clonefile`, which takes about a minute and
   almost no disk on APFS. On a filesystem that cannot clone, the copy is made
   only when there is room for all of it.
3. The copy gets its own name in Siso's records, the manifests, the depfiles and
   the absolute links, and is proven against the previous receipts again. Then the
   overlay files that the new commit no longer has are deleted from it, as a fresh
   checkout would not have them. It gets its final folder name last.
4. The normal steps run: sync, record, preparation, foundation check, full build,
   `complete`. The sync writes only the overlay files whose bytes differ, so
   every other object stays valid.
5. After each build step, Siso's records must not name one file of the previous
   workspace. A step that read one ends the build.

If the build stops after the copy was made, repeat the same command; it resumes.
If the copy itself was interrupted, remove the `.<name>.carry-partial` folder
that the message names first.

Both receipts then hold `carried_from`: the commit and the SHA-256 of both
receipts of the build that was carried, and of every build before it.
`adopt` and `advance-patch` refuse such a checkout, because they would lose that
history. Carry it again instead.

**When a fresh `--init` is still required:**

| The new commit | Why a copy cannot follow |
| --- | --- |
| Changes a pin, a pre-initialization patch or `scripts/bootstrap-brave.sh` | Initialization would give another checkout |
| Changes, removes or renames an applied patch, or adds one that sorts before the last applied one | The sync never reverses a patch. Put the change in a new patch at the end of the stack |
| Removes or renames an overlay file that is no `.cc`, `.mm` or `.h` file or that replaced one of Brave's own, or adds a patch that deletes or renames a file | The old file, or what was generated from it, would stay, or Brave's own would be missing |
| Changes anything else under `browser/` except documentation | Nothing says what it does to a finished checkout |
| Does not contain the previous commit | The changes between the two cannot be listed |

**Disk.** A carried build measures what it writes again: the objects whose
recorded inputs changed and every linked or packed file. It adds 5 GiB for what
no record names yet, and a floor for the links in progress: ten times the largest
linked file, at least 5 GiB. It prints these figures and checks them before it
starts. During each build step it also watches the disk: below the floor it stops
the build between two links, and keeps the objects made so far. The distribution
build does the same for its own output.

**Limits.** The receipts cover the Brave, Chromium and V8 checkouts and the
built browser, not the other dependencies that the pins fetch. An incremental
build also cannot find an input that a build step never declared, and it keeps
the output of a step that no longer exists. Linked files that were not made again
can hold the old folder name in debug information, which nothing reads. When a
carried browser behaves in a way its source does not explain, compare it with a
fresh `--init` build before anything else.

### Fixing a compile error

The wrapper builds only the exact recorded state of its own integration commit,
so a fix needs one of the paths above or a fresh pinned checkout.
Choose by what the fix changes:

| The fix changes | Fastest guarded path |
| --- | --- |
| Only build tooling, or only patch routing | Commit, then `adopt` and rerun the wrapper on the same checkout |
| One existing file that a patch owns, nothing else | Commit, then `advance-patch` and rerun the wrapper on the same checkout |
| An overlay file, a GN or mojom file, a new file, or several patched files | Iterate in the development loop below, then build the final candidate with `--carry` from the last finished build, or from a fresh `--init` when there is none it can follow |

`adopt` and `advance-patch` need the checkout still in its recorded state, so use
them before the development loop touches it, not after.

**Development loop.** A sync from a source checkout that holds no receipt for
the Brave checkout is not guarded, because the receipt that guards it lives in
the original source checkout's `build/`. Keep the failed checkout, its output
and the original receipts, and work from a second worktree of this repository:

```sh
git -C "$REPO" worktree add "$REPO-fix" <build commit>
cd "$REPO-fix"
git switch -c <fix branch>
export REB_BRAVE_DIRECTORY=/absolute/path/to/worktree/src/brave
# Edit the overlay under browser/integration/brave/overlay/, then:
make browser-sync              # copies the overlay; applied patches stay as they are
make brave-probe-check         # gn gen, then every integration object only
./scripts/brave-toolchain.sh build   # incremental full browser, for errors outside the probe list
```

Add the `sccache` overrides from [fast-browser-builds.md](fast-browser-builds.md)
to this checkout's `out/Component_arm64/args.gn` to make repeated compiles cheap.

Sync never reverses a patch, and it refuses a checkout whose applied patch no
longer matches the stack. To change a patch, first reverse that stack's old
patches from the original checkout, newest first, down to and including the one
you change, then let the sync apply the new versions:

```sh
stack=chromium   # chromium for src, v8 for src/v8, or empty for src/brave
changed=0047-carry-message-task-origins.patch
case "$stack" in
  chromium) tree="${REB_BRAVE_DIRECTORY}/.." ;;
  v8) tree="${REB_BRAVE_DIRECTORY}/../v8" ;;
  *) tree="${REB_BRAVE_DIRECTORY}" ;;
esac
for patch in $(find "$REPO/browser/integration/brave/patches/$stack" -maxdepth 1 \
    -name '*.patch' | LC_ALL=C sort -r); do
  git -C "$tree" apply -R "$patch" || { echo "stopped at $patch; inspect $tree"; break; }
  [ "$(basename "$patch")" = "$changed" ] && break
done
make browser-sync
```

Regenerate a changed patch against the state just before it, as the
[maintenance procedure](../../.agents/skills/reb-brave-verify/references/fork-maintenance.md)
describes; a file Brave also patches carries Brave's own uncommitted changes in
that state. When the browser builds, commit the fix, run the repository gate and
merge it. The development checkout is no longer in a recorded state and the
wrapper refuses it: build the final candidate from the merged commit in a new
`REB_BRAVE_WORKTREE`, with `--carry` or a fresh `--init`, and delete the
development checkout once that candidate passes.

The wrapper runs the existing doctor and sync, offline native foundations,
Brave's prepare-only stage, and the `components/policy:generate_policy_templates`
target before recording the compilation inputs. These stages copy branding and
policy definitions into Chromium's source tree; the source guard records
those authorized copies before the full build and still rejects unexpected
changes before preparation or after compilation. Preparation and policy generation create Brave's component GN args. It then
runs pinned probe compilation (including the native Console runtime) and the
separate proxy adapter unit-test executable before the full development browser
build. The probe list in `scripts/brave-toolchain.sh` names every overlay source
linked into the browser and every upstream browser source the three patch stacks
change, so integration compilation failures stop before the aggregate compile.
Origin Trace packaging/Console checks follow the browser build. It verifies the companion signature.
The ordinary `make native-console-check` uses the real C++ bridge and Rust HTTP
backend with a synthetic Python browser peer. Companion JavaScriptCore checks are a separate layer. Neither establishes
execution in the patched Brave renderer.
`make brave-foundation-check` can repeat only the pinned native compilation and
proxy tests; `make brave-probe-check` still compiles the probe objects alone.
The focused commands support `REB_BRAVE_OUTPUT_DIRECTORY`; this wrapper rejects
that override so the browser and focused checks both use `out/Component_arm64`.
`REB_BRAVE_JOBS` applies to both the full browser and focused native builds.
The wrapper explicitly caps Siso's local executor because pinned Brave's
`--ninja j` option only sets its remote execution limit. Existing tighter local
limits and other `SISO_LIMITS` entries are preserved.

The output is **Brave plus the matched Origin Trace companion**, including its
bundled backend, native tools and UI. They are two cooperating applications, not
one fused executable. The component browser output is under
`browser/worktree/src/out/Component_arm64/` (or the selected worktree's `src/out/`).
The default live launcher looks for `Brave Browser.app/Contents/MacOS/Brave Browser`
there; if Brave's channel gives the app a different name, set `REB_BRAVE_BINARY`
to the executable actually built in that directory. The companion is
`build/Origin Trace.app`. Use the existing [live-session path](../../browser/README.md)
and keep both from the same integration revision. Reusing an older browser
requires an explicit source-compatibility review and matched-pair acceptance as
described below. Component output is for local use and must not be copied as a
standalone portable `.app`.

## Capability and status manifest

| Capability | Source status | Runtime/build status |
| --- | --- | --- |
| Accepted main evidence pipeline, CDP debugger/worker extraction, Analyst UI, experiments and reliability repairs | Preserved from final main; integration commit ancestry records the exact base | Existing main functionality; recheck the matched candidate in a fresh live session |
| Native Console #112 and renderer probe admission #131 | Integrated into production target sources; disabled/opt-in behavior unchanged | Offline protocol/admission checks available; exact pinned browser compilation and runtime verification remain required |
| Native worker source, metadata, authority and acknowledged transfer #129/#140/#141 | Linked but dormant foundation, including disabled Blink observations and Mojo contract | No production service observer, binder/adapter, controller, broker/UI adapter or activation; no native worker end-to-end claim |
| Native proxy policy and partition adapter #138 | Separately compiled foundation; intentionally not dependencies of `:browser` | Offline policy and explicit pinned `proxy_partition_adapter_unittests`; successful preparation remains runtime-blocked; no browser routing or UI activation |
| Pinned aggregate browser | Build instructions and all source changes present | Unverified until this exact integration revision completes pinned build and live runtime gates |

The source-of-truth pins remain:

- Brave: `v1.99.57` (`browser/config/brave-core.rev`)
- Chromium: `157.0.8103.79` (`browser/config/chromium.rev`)
- V8: `307108153d1e35e6e74528ee55f97b0cd59bf182` (15.7.112.43, `browser/config/v8.rev`)

The build tooling pin is depot_tools
`1afcf0756e47f3a6ee82d7736b9fcda2d57b268e` (`browser/config/depot_tools.rev`),
which `--init` writes to Brave's ignored `.env` before Brave installs depot_tools,
together with `lean_sync=true` so a resumed `--init` does not refetch Chromium
history (see [the browser README](../../browser/README.md)).
`--init` also applies the pre-initialization stack in
`browser/integration/brave/patches/init/` before Brave reads `DEPS`; that
stack is empty at `v1.99.57`.

These pins moved from Brave `v1.95.52` (Chromium `151.0.7922.108`) in #439 by
file-level replay of every patch, without an initialized checkout, and the
v0.6.0 Brave was the first build from them. A pin change needs a fresh pinned
checkout and full build; `adopt`, `advance-patch` and `--carry` do not cover it. The
[v0.6.2 runbook](paired-release.md#build-runbook-for-v062) orders the next build
from the same pins and its acceptance.

A full browser build does **not** compile the proxy preparation-only targets by
itself. Do not add proxy dependencies to `:browser` or activate dormant worker
flags to make a build appear more complete. These require separate implemented
and reviewed runtime adapters, not a packaging switch.

## Acceptance checklist and evidence

Record `git rev-parse HEAD`, the pins and resolved upstream commits, platform,
Xcode/Node versions, build configuration, commands and exit statuses. Keep test
captures and logs local; do not commit credentials, captures, personal paths or
private session evidence. Mark unavailable, skipped and failed checks explicitly.
Source composition and bounded offline checks are not pinned-browser evidence.

Before handing off a candidate, run the repository gate:

```sh
make lint
make check
make e2e
make sanitize
git diff --check
```

On the supported build host, also establish:

- [ ] Exact upstream pin matches, clean/reviewed source state, overlay destinations
      present, and every patch preflights/applies through the supported sync.
- [ ] `make brave-doctor`, GN formatting (`gn format --dry-run` on the changed
      overlay BUILD.gn), `make brave-foundation-check`, and full Brave build pass.
- [ ] `python3 tools/check-brave-services.py --args browser/worktree/src/out/Component_arm64/args.gn`
      passes before compile. The research build leaves Talk, Wallet, VPN, Leo,
      Rewards, and News disabled. Re-enabling one requires
      `reb_enable_bundled_brave_services = true` plus that service flag in
      `args.gn`. Confirm those surfaces are absent only on the rebuilt browser;
      an already installed browser is unchanged until that rebuild.
- [ ] `make app-build`, native Console checks, and strict companion signature pass.
- [ ] Start the matched apps in a fresh disposable live session. Verify baseline
      evidence, request/profile and Canvas flows, debugger/source extraction,
      experiments, and accepted main Analyst close/Stay/Discard behavior.
- [ ] After the actual patched browser is built, run its separate native Console
      runtime gate from this repository (substitute the real executable, not the
      enclosing `.app` directory):

      ```sh
      python3 tools/check-native-console.py --binary build/reb-console \
        --browser "/absolute/path/to/Brave.app/Contents/MacOS/Brave"
      ```

      This launches a disposable profile and a local fixture, explicitly opting
      into native Console to exercise Blink/V8, timeout recovery, preview/Unicode
      limits and teardown. It is not run by the wrapper's generic Console target;
      keep it unverified until this command passes on the built browser.
- [ ] Native Console: explicit document selection and opt-in; primitive success,
      errors, navigation/close invalidation, disabled state, bounded output and
      no automatic replay. Check native sampling retry after full-queue rejection.
- [ ] Worker dormant-state smoke: native worker data does not appear as a working
      feature; current CDP extraction remains intact. Offline worker tests cover
      disabled/expired claims, malformed identity, generation/document mismatch,
      bounded pressure/drop accounting, acknowledgement, retirement and teardown.
- [ ] Proxy dormant-state smoke: ordinary groups do not claim traffic isolation;
      preparation remains blocked; adapter tests compile/run explicitly. Offline
      tests cover immutable ownership, restore, transfer and rejection cases.

Production worker enablement additionally needs real observer ownership,
parent/document/partition identity, binder disconnect/crash/navigation handling,
lease expiry/revocation, receiver acknowledgement/backpressure and broker/UI
end-to-end tests. Production proxy enablement additionally needs actual partition
creation and network routing, DNS/WebRTC/service-worker coverage, reconnect,
restore and teardown isolation tests. See the
[worker source](../../protocol/native-worker-source-v1.md),
[worker metadata](../../protocol/native-worker-observation-v1.md),
[worker transfer](../../protocol/native-worker-transfer-v1.md), and
[proxy lifecycle](../../protocol/native-proxy-containers-v1.md) contracts for the
full gates. None are waived by this aggregate build.

## Optional portable development package

Only after the component build and runtime checks pass, follow the
[distribution guide](brave-distribution.md). Its separate macOS arm64 static
build requires `sccache` and additional disk:

```sh
./scripts/build-brave-distribution.sh
./scripts/package-brave-distribution.sh <your-development-version>
```

Keep the matched Origin Trace companion with it, record the ZIP hash, and test
an extracted package. This remains an ad-hoc-signed development preview until
trusted release, signing/notarization and distribution gates pass. These local
build commands do not publish a release. Published app pairs and their recorded
validation are linked from the [project README](../../README.md).

## Reusing a browser with a newer companion

Do not assume the early integration checkpoints `54d3150a` or `cb4036e` match
current browser inputs. Later main commits changed native Console, worker and
proxy compilation, integration synchronization, and artifact-source handling.
Identical upstream pins alone do not establish source or runtime compatibility.

Use a browser built from the same reviewed source revision by default. Reusing
an older browser requires a separate comparison of all browser pins, overlays,
ordered patches, build/sync inputs, native transports and wire contracts, plus
matched-pair runtime acceptance. Rebuild the companion's backend, UI and workers
together. Record the actual browser source revision, binary hash, pins, path and
build/runtime evidence separately from the companion source revision; never
relabel an older binary as built from new source.

Let an active build finish before doing any update. Preserve its checkout,
component output and source/completion receipts. Use a separate source checkout
for companion-only work, and quit the old companion normally after saving work
and responding to its draft prompts. Do not run two controllers against an
existing session/profile or alter receipts to bypass source-preservation checks.
