# Windows 11 and Linux: build guide and support status

**The packaged Origin Trace + instrumented Brave application is a macOS
product. Native Windows support requires a port, not just a different build
command.** The C++ tools, Rust backend and browser-based development UI already
have Linux CI coverage. On x86-64 Linux the instrumented browser also builds
from source and `make live` runs a capture session whose workspace opens in an
ordinary browser; that route is a local development build with no package, no
Origin Trace app and no Linux CI for the browser. Windows users can try the
smaller development workflow inside WSL 2; it does not produce a Windows
executable or the complete research browser.

This guide addresses [issue #53](https://github.com/sunghoojung/reverse-engineering-browser/issues/53).
It was checked against source revision
[`e264787`](https://github.com/sunghoojung/reverse-engineering-browser/tree/e264787)
on 2026-10-13. Windows and WSL have **not** been build-tested for this guide.
The WSL instructions are an adaptation of the Linux targets, not a verified
Windows release. The implementation and CI links below identify the supported
boundaries. The Linux browser route was added later and carries its own
[verification note](#what-was-verified-on-linux).

## Choose a route

| Goal | Current route | Limit |
| --- | --- | --- |
| Use the complete packaged product | [macOS release and setup](../../README.md#install) | Apple silicon app pair |
| Develop native helpers, backend, or shared web UI on Linux | [Linux instructions below](#linux-and-wsl-2-development-workflow) | CI covers Linux tools/backend; rendered UI acceptance runs only in the macOS app |
| Explore the same development UI from Windows 11 | WSL 2, then the Linux instructions | Linux processes inside WSL; this specific setup is unverified |
| Run native Windows Origin Trace or capture from a Windows custom Brave | [Porting work below](#what-a-native-windows-port-needs) | No supported build, installer, or Windows CI job yet |
| Build the instrumented browser and capture on x86-64 Linux | [Linux browser build below](#linux-the-instrumented-browser-and-a-live-session) | Local component build; workspace in a browser tab; no Origin Trace app, package, or browser CI |

A successful `make ui` shows deterministic demo evidence. It does not enable
native fingerprint probes in ordinary Chrome/Edge/Brave. Viewing the UI in a
Windows browser does not turn that browser into the capture target.

## Linux and WSL 2 development workflow

### 1. Windows only: enter a Linux environment

Follow Microsoft's [WSL installation guide](https://learn.microsoft.com/en-us/windows/wsl/install).
For a machine without WSL, run this in an administrator PowerShell window:

```powershell
wsl --install -d Ubuntu
```

Restart if requested, launch Ubuntu, and finish creating your Linux user.
Check the distribution is using version 2 with `wsl --list --verbose` in
PowerShell. Existing WSL users can use their existing WSL 2 Linux distribution.

Run all remaining shell commands in **Linux/Ubuntu**, not PowerShell, Command
Prompt, Git Bash, or a Windows Python/Node installation. A native Linux machine
can start at step 2.

### 2. Install the small-workspace dependencies

For Ubuntu/Debian, the base packages are:

```sh
sudo apt-get update
sudo apt-get install --yes \
  build-essential git python3 python3-venv curl ca-certificates \
  pkg-config zlib1g-dev
```

Also install, **inside Linux/WSL**:

- A current stable Rust toolchain through the official
  [Rust installation instructions](https://rust-lang.org/tools/install/).
  Both crates use edition 2024, and locked Oxc dependencies can require a newer
  compiler than the distribution's packaged Rust. Keep the committed Cargo
  lockfiles; do not remove them to work around an old compiler.
- [Node.js](https://nodejs.org/en/download) 22 or newer for test tooling and the
  development workflows. Node 24 is a useful common choice. The separate Brave
  bootstrap is stricter: it currently requires Node `>=24.16.0` and `<25`.

If Rust is already managed with rustup, select an updated stable toolchain for
this terminal:

```sh
rustup toolchain install stable
export RUSTUP_TOOLCHAIN=stable
```

Check the tools resolve to Linux executables and are available:

```sh
command -v c++ make git python3 node cargo
c++ --version
node --version
rustc --version
cargo --version
```

The small workspace does not need Xcode, Visual Studio, pnpm, or the massive
Brave/Chromium checkout. Cargo downloads its locked dependencies on the first
build, so that build needs network access and space for Rust build outputs.

### 3. Clone onto the Linux filesystem

```sh
mkdir -p ~/src
cd ~/src
git clone https://github.com/sunghoojung/reverse-engineering-browser.git
cd reverse-engineering-browser
git rev-parse HEAD
```

In WSL, keep the checkout and session/workspace stores under your Linux home
(e.g. `~/src`), rather than `/mnt/c`. Microsoft's
[filesystem guidance](https://learn.microsoft.com/en-us/windows/wsl/filesystems)
recommends this for Linux performance; this project also relies on Unix file
ownership, permissions, locks and local sockets. Network shares and mounted
Windows filesystems are not validated evidence/workspace stores.

### 4. Build and run the development UI

**Use a development checkout.** `make e2e` and `make ui` overwrite
`build/sessions/demo.jsonl`, `build/sessions/origin-trace.jsonl` and
`build/sessions/request-signals.jsonl`, and delete/recreate
`build/sessions/artifacts`. Keep real evidence elsewhere before running them.

From the repository root:

```sh
make all
make origin-trace-backend deob-worker-build
make e2e
make ui
```

`make all` builds the standalone C++ tools. The next target builds the Rust
backend/analysis binaries and deobfuscation worker. `make e2e` generates and
checks synthetic event, trace, signal and artifact fixtures. `make ui` runs that
fixture setup again and starts the backend with demo evidence at:

```text
http://127.0.0.1:7319
```

Open that address in a browser; stop the foreground server with Ctrl+C.
Do not open `apps/research-ui/index.html` as a file; the interactive workspace
needs its backend.

For WSL, try the same address in your Windows browser. Microsoft's
[WSL networking documentation](https://learn.microsoft.com/en-us/windows/wsl/networking#accessing-linux-networking-apps-from-windows-localhost)
describes Windows-to-Linux localhost forwarding. If it does not connect, first
check `curl --fail http://127.0.0.1:7319/` inside WSL and the server's terminal
output. Then check your WSL localhost-forwarding configuration. Do not expose
the backend on `0.0.0.0` or forward it to a LAN: the backend intentionally accepts
only loopback hosts.

This route lets you inspect demo evidence and work on shared UI/backend code.
It does not provide the macOS menu bar, native save/close dialogs, automatic
packaged session launcher, or a working custom Windows browser. Features that
need a live custom browser, captured evidence or platform integration remain
unavailable until those dependencies are present and verified.

### 5. Validate development changes

The repository handoff gate is:

```sh
make lint
make check
make e2e
make sanitize
git diff --check
```

`make lint` additionally needs clang-format, Ruff, ShellCheck, actionlint and
Rust's rustfmt/Clippy components. Follow the pinned versions and install steps
in [CI](../../.github/workflows/ci.yml): clang-format `18.1.8`, Ruff `0.12.8`,
actionlint `1.7.7`, plus ShellCheck. Install the Python tools in a virtual
environment and put its `bin` directory on `PATH`. The existing
`make bootstrap-dev-tools` helper falls back to **Homebrew** when ShellCheck or
actionlint is missing; it is not a complete Ubuntu installer.

Rendered UI acceptance runs in the packaged macOS app (`make rendered-ui-check`);
Linux has no rendered UI gate. WSL browser/sandbox/display behavior has not been
verified here; do not disable browser security to make a failing test pass.

A missing tool, skipped test, or sanitizer restriction is not a passing check.
The [validation contract](../../AGENTS.md#validation) describes what to report.

## Linux: the instrumented browser and a live session

This builds Brave Browser Development from the pinned source on x86-64 Linux
and runs a capture session against it. There is no Origin Trace app on Linux:
the session's own backend serves the workspace on loopback, and the launcher
opens that address in the default browser.

### Requirements

- Everything in [the development workflow](#linux-and-wsl-2-development-workflow),
  with Node `>=24.16.0 <25` and pnpm for the Brave bootstrap.
- Upstream Brave's
  [Linux build dependencies](https://github.com/brave/brave-browser/wiki/Linux-Development-Environment),
  including `gperf`.
- g++ 14 or later for the backend's vendored Triskel engine. Where the default
  compiler is older, name it for the cc crate only, as CI does:
  `export CXX_x86_64_unknown_linux_gnu=g++-14`.
- Unprivileged user namespaces, which Chromium's sandbox uses. Do not pass
  `--no-sandbox` to work around a host that disables them.
- The disk space the [browser guide](../../browser/README.md) asks for, and
  time: a first build is about 18,000 compile steps.

### Build and run

```sh
./scripts/bootstrap-brave.sh --init
./scripts/sync-browser-integration.sh
make brave-doctor
make brave-foundation-check
./scripts/brave-toolchain.sh build
make live
```

The Linux output directory is `out/Component` and the executable is
`browser/worktree/src/out/Component/brave`. Set `REB_BRAVE_WORKTREE` to keep the
checkout elsewhere, and `REB_BRAVE_JOBS` to bound local compile jobs on a
machine with little memory. Run `./scripts/sync-browser-integration.sh` again
after editing an overlay or a patch; `brave-toolchain.sh build` does not.

`make live` prints `Origin Trace workspace: http://127.0.0.1:<port>/...` and
opens it with `xdg-open`. `REB_OPEN_UI=0` only prints the address, for a host
without a desktop. Closing Brave ends the session. App data that macOS keeps
under `~/Library/Application Support/Origin Trace` lives under
`${XDG_DATA_HOME:-~/.local/share}/origin-trace`.

### What differs from macOS

- **Process ids.** A sandboxed Linux renderer runs in its own PID namespace and
  sees itself as process 1, while the browser process admits a record only when
  it carries the renderer's real process id. Renderer sinks therefore stamp
  [`NativeOsProcessId()`](../../browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_os_process_id.h),
  which is the id the zygote was told, and the same value as `getpid()` on
  macOS.
- **Credential storage.** The browser starts with `--password-store=basic`
  where macOS uses the mock keychain, so the research profile never reaches the
  desktop keyring.
- **Probe image locations.** In a component build the V8 probes are in
  `libv8.so` and the browser-side switches in the `brave` executable; the
  launcher's preflight looks there.
- **Evidence folder modes.** Evidence guards refuse a store folder that group
  or others can write. Several Linux desktops default to umask 002, so make
  recipes run with those write bits masked.
- **Browser control.** Trusted clicks and the download prompt are implemented
  for macOS only; the backend reports them as unavailable.

### What was verified on Linux

Checked at source revision
[`3928d99`](https://github.com/sunghoojung/reverse-engineering-browser/tree/3928d99)
on 2026-12-27, on one machine: Linux Mint 22.3 (Ubuntu 24.04 base), x86-64,
g++ 13.3 for the C++ tools and g++ 14 for the backend.

- `make brave-foundation-check` passed and the full component build completed.
- A live session recorded canvas, WebGL, navigator, script, request-stack and
  network records from both the browser and renderer processes, with no named
  gaps, queue drops or sequence gaps, and shut down cleanly.
- `LIVE_ACCEPTANCE_SESSION=content make live-acceptance-check` reported 56
  passed, 0 failed, 9 manual. One manual case is the macOS-only browser
  control.

Not verified: the other live acceptance sessions, arm64 Linux, other
distributions, Wayland-only desktops, WSL 2, and any packaged or distributable
build.

## Why native Windows does not work yet

These are source-inspected blockers, not results from a Windows compilation:

- **Native application:** [build-research-app.sh](../../scripts/build-research-app.sh)
  exits on non-macOS hosts. The shell uses Swift/AppKit/WKWebView under
  [apps/research-ui/macos](../../apps/research-ui/macos/), `xcrun`, `.app`
  resources and `codesign`. It cannot be rebuilt unchanged as a Windows app.
- **Standalone transport and helpers:**
  [local_ipc.cpp](../../src/transport/local_ipc.cpp), the broker and artifact
  receiver use POSIX headers/APIs, Unix-domain sockets,
  file descriptors, Unix ownership/modes and `/dev/urandom`. The Makefiles use
  Unix commands and GCC/Clang flags; there is no equivalent MSVC build route.
- **Backend and safe saves:**
  [native_console.rs](../../apps/origin-trace-backend/src/native_console.rs)
  and its modules unconditionally import `std::os::unix`, and its
  [process.rs](../../apps/origin-trace-backend/src/native_console/process.rs)
  uses Unix process groups and sends POSIX signals. It is part of the
  backend, so building the Rust crate alone does not bypass the port. Other
  platform guards fail closed: for example,
  [workspace_lease.rs](../../apps/origin-trace-backend/src/workspace_lease.rs)
  rejects non-Unix cooperative saves, and safe evidence clearing is unsupported
  on non-Unix in [evidence.rs](../../apps/origin-trace-backend/src/evidence.rs).
- **Browser integration:** the probe/artifact socket clients and
  [native_local_ipc_client.cc](../../browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_local_ipc_client.cc)
  have `IS_POSIX` implementations and non-POSIX failure/no-op stubs. Even if
  those files compile on Windows, capture is not implemented there. Newer
  [native_console_session.cc](../../browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_console_session.cc)
  and [native_console_io.cc](../../browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_console_io.cc)
  have unguarded POSIX dependencies and are included by the browser target.
- **Launch, packaging and tests:** [run-live-session.sh](../../scripts/run-live-session.sh)
  knows the macOS bundle and the Linux executable, and nothing for Windows. CI
  has Ubuntu/macOS jobs and macOS release packaging, not a Windows build or
  native Windows runtime acceptance suite.

Windows support in upstream Brave, Rust or C++ does not automatically port
these project-owned boundaries. Git Bash, MSYS2 or changing the compiler cannot
supply the missing application, ownership and lifecycle implementations.

## Building the instrumented Brave browser

Upstream [Brave supports Windows](https://github.com/brave/brave-browser/wiki/Windows-Development-Environment)
and [Linux](https://github.com/brave/brave-browser/wiki/Linux-Development-Environment).
Those guides build upstream Brave; they do not establish support for this
repository's overlays, services and companion app.

The project's current pins are:

- [Brave](../../browser/config/brave-core.rev): `v1.99.57`
- [Chromium](../../browser/config/chromium.rev): `157.0.8103.79`
- [V8](../../browser/config/v8.rev): `307108153d1e35e6e74528ee55f97b0cd59bf182`

Treat those files as authoritative if they change. Do not substitute today's
upstream main branch or mix a browser with an unrelated companion revision.

[brave-toolchain.sh](../../scripts/brave-toolchain.sh) selects the host's GN
binary and output directory on macOS and on x86-64 Linux, and checks Xcode only
on macOS. It has no Windows branch. The integrated builder and the distribution
scripts still require Apple silicon macOS and package macOS bundles.

There is no validated full-browser command sequence for Windows in this guide.
Porting contributors should first establish an upstream build using the
requirements corresponding to the pinned source, then adapt the project tooling
and compile/test the overlays on that platform. Consult the
[upstream Chromium Windows prerequisites](https://chromium.googlesource.com/chromium/src/+/main/docs/windows_build_instructions.md)
for the Visual Studio/SDK requirements when planning a native Windows port;
current upstream requirements can drift from the pinned revision.

The project's Brave initialization guard requires at least 150 GiB free;
200–250 GiB is recommended in the [browser guide](../../browser/README.md).
Recheck upstream requirements before provisioning a porting machine. That large
checkout is unnecessary for the Linux demo workflow above.

WSL builds Linux programs, not a native Windows package. Using a Windows
`brave.exe` with Linux helpers would additionally cross filesystem, socket,
process-lifecycle and debugger boundaries that the current launcher does not
support. Cross-compiling from Linux would still require the Windows port and
Windows runtime tests; it is not a shortcut around these blockers.

## What a native Windows port needs

The evidence formats, shared web UI, much of the analysis code and the Chromium
renderer/Mojo design can be reused. A staged port could:

1. Add Windows implementations for local IPC, debugger transport, randomness,
   file ownership/ACL checks, locking, atomic safe saves and evidence access.
   Preserve authentication, versioned records, bounded I/O and fail-closed
   behavior; do not replace private local transports with unauthenticated LAN
   listeners.
2. Port the Rust/C++ process supervision and Console boundaries, including
   descendant cleanup, cancellation and profile ownership. Make the browser
   overlay transport functional on Windows rather than silently accepting its
   current no-op stubs.
3. Start with the shared browser UI and backend. Then implement a Windows
   launcher/native host if packaged parity is needed, preserving the existing
   unsaved-work protections and explicit capture controls.
4. Make bootstrap, pin verification, overlay synchronization, GN/toolchain
   selection, executable discovery and packaging platform-aware. Keep the
   generated upstream checkout out of Git.
5. Add Windows CI and real Windows acceptance for capture-to-evidence delivery,
   artifacts, Console, debugger, saves, failure/retry, cleanup and privacy
   controls. Verify the exact packaged browser/companion pair before claiming
   Windows support.

A Linux full-product port can build on the browser route above. It still needs
a native host or package in place of the macOS app, browser control for the
backend (trusted clicks and the download prompt are macOS-only), a Linux job in
CI that compiles the overlays, and the rest of the live acceptance sessions.
