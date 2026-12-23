# Build organization

Run `make` from the repository root. The root [Makefile](../Makefile) defines
the default goal and includes these files in order:

| File | Responsibility |
| --- | --- |
| `config.mk` | Compiler flags, build directories, source lists for lint, platform defaults |
| `native.mk` | Explicit native link dependencies, compilation, generated header dependencies |
| `workflows.mk` | Product launch, evidence fixtures, local services, Brave integration commands |
| `quality.mk` | Build regression check, linters, sanitizers, cleanup |

Existing command names and executable paths remain the public interface.
Implementation objects mirror source paths inside `BUILD_DIR`; compiler-generated
`.d` files track direct and transitive project headers. Only the decoder
executable adds zlib to its link command. `make native-probe-compile` compiles
the tracked browser queue without a separate test source.

`make bootstrap-dev-tools` installs the same pinned `clang-format` and Ruff
versions used by CI into `~/.local/share/reb-tools`, and installs missing
`shellcheck` and `actionlint` formulae with Homebrew. Make prefers those pinned
local tools automatically. `make deob-benchmark` builds the Rust worker and runs
the bounded semantic corpus with timing, memory, transformation, and
changed-source coverage evidence.

`make lint` checks formatting and Clippy warnings for all three Rust manifests.
The deobfuscation worker includes all targets so its regression-test code is
checked along with the production executable.

Use a separate build directory for a different compiler or set of flags:

```sh
make BUILD_DIR=build/debug OPT_CXXFLAGS='-O0 -g' all
```

Make does not detect changes to command-line flag values in an existing build
directory. Changes to the native rules or compiler configuration files do
invalidate native objects. `make sanitize` uses its own clean build directory.

On macOS every native object and executable is built with
`-mmacosx-version-min` set to `LSMinimumSystemVersion` from
[apps/research-ui/macos/Info.plist](../apps/research-ui/macos/Info.plist),
because the app bundle ships them. An edit to that file rebuilds them.

`make native-build-test` runs `scripts/check-native-build.sh`, which builds and
runs two independent executables in a
temporary directory, checks that a repeat build does no work, and verifies that
an artifact header change invalidates its consumer without rebuilding the event
demo. On macOS it also verifies that an `Info.plist` edit invalidates the
demo. `make check` includes this regression check, the deobfuscation semantic
benchmark, and the Rust test suites of the backend, the deobfuscator worker and
the shared `reb-js-lexer` crate. It also
runs the source-facts HTTP/CLI integration test against the built Rust/Oxc worker;
`CARGO_TARGET_DIR` is honored when locating that helper.

`make native-proxy-policy-check` compiles and runs the preparation-only native
proxy/container policy suite without Chromium, Cargo, sockets, or a browser.
It is included in `make check` and `make sanitize`; it does not establish real
browser routing or isolation. See the versioned native proxy-container contract.

`origin-trace-backend` builds the Rust HTTP service, VM analyzer, and API CLI.
`ui` starts that service after deterministic evidence generation. App builds
bundle Rust executables and static UI assets, with no Python runtime dependency.

`make check` also runs `native-only-check` (the shipped UI in a LinkeDOM model,
removed-control absence and launch-script refusal of retired CDP options; it
installs the pinned `tools/ui-startup-deps` lockfile on first use) and runs each
ignored Rust integration test by exact name, failing unless exactly one test
passed. `make quickjs-binding-check` checks the pinned public QuickJS module.
`make rendered-ui-check` is the macOS rendered acceptance of the packaged app;
it needs full Xcode for XCTest. `make webkit-layout-check` checks the layout of
the same UI in an offscreen WebKit view first, without a window or focus. CI runs
it after `make check` on macOS.
