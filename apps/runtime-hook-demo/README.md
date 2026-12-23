# Runtime Hook demo labs

Three local, educational pages, built for Runtime Hooks. Origin Trace no longer
has that tool ([retired design](../../docs/product/runtime-hooks-v1.md)); the
pages stay as small owned targets for Sources, Track calls and Traffic. Use fake
inputs only.

## 1. Page callback

Run from the REB repository root:

```sh
node apps/runtime-hook-demo/lab.mjs --page callback --port 7320
```

Open `http://127.0.0.1:7320/`. The sample token
`LAB.PIXEL-42.2D` passes a toy checksum; the tampered sample fails. This is
not authentication, signing, or a real credential. The page sends no requests
and stores nothing.

In Chrome DevTools → Sources → `demo.js`, set a breakpoint on
`const weighted =` and process a sample. The paused anonymous callback
exposes `character`, `index`, and closure-local `salt`. Anonymous
JavaScript is **not** immune to ordinary DevTools breakpoints.

In a live Origin Trace session, open `http://127.0.0.1:7320/` in the captured
browser. `demo.js` is then in Sources. Put the cursor on the
`const weighted =` line and choose **More → Track calls**, or type a function's
name in the **Track function calls** pane of **Details**
([Track calls](../research-ui/README.md#track-calls-to-a-function)). Nothing in
the app replaces what a function returns.

## 2. Obfuscated worker signer: Ghostwire's stronger example

The upstream HTML and worker from `examples/obfuscated_app` are copied into
[ghostwire-worker](ghostwire-worker/) from Ghostwire commit
`c3377f8be59fc2b2f2a620bbae75714902b0c114` (MIT license; see its
`LICENSE`). Run it from the REB repository root:

```sh
node apps/runtime-hook-demo/lab.mjs --port 8766
```

Open `http://127.0.0.1:8766/`, leave the synthetic message and nonce at
their defaults, and choose **Prepare shipment**. The page posts the values to
a dedicated Web Worker. Its obfuscated, closure-local signer computes a
`ws1.` payload using an anonymous `.map((byte, index) => …)` callback and
sends the payload to `/api/submit`. The local server returns a receipt.

The example backend does **not** validate a signature; it accepts any string
payload and hashes it into a receipt. This demo is about locating and
observing the client-side transformation, not breaking authentication.

Chrome DevTools → Sources lists `signer-worker.js` under a separate worker
target. Pretty-print it, select a source location, and set a breakpoint if
you want to inspect the worker manually. Obfuscation makes finding the useful
location difficult, but normal DevTools can still debug it.

For Ghostwire's full recovery, use the upstream checkout and its pinned npm
dependencies:

```sh
git clone https://github.com/sofianeelhor/ghostwire.git
cd ghostwire
npm ci --ignore-scripts --no-audit --no-fund
python3 examples/obfuscated_app/worker_reverse.py --url http://127.0.0.1:8766/
```

Observed on 2026-09-23 with the upstream fixture: Ghostwire identified the
`/api/submit` request as a `worker` request, recovered the rotated lookup
names and 13-byte closure secret, traced the transformation, and matched the
live signer on **4/4** inputs. Its evidence and recovered implementation are
written under its own `artifacts/worker-signer-recovery/`; do not commit
those generated traces into REB.

In a live Origin Trace session, `signer-worker.js` is a retained source under
**Workers** and `/api/submit` a Traffic row whose Initiator tab holds the
recorded stack. The signer itself is closure-held: search the source for the
`const _0x379be2` statement near the start of `function _0x2a814c`.

## 3. Owned Wasm imports on the attached page

`node apps/runtime-hook-demo/lab.mjs --page imports --port 7321` serves a tiny
owned Wasm module whose sole function import is `env.clock`. **Pause before
instantiation** runs a `debugger;` statement with the import object in hand,
which a session in quiet mode, the default, ignores. **Run benign Wasm call**
calls the module. In a live Origin Trace session the module is in
Sources, where **Inspect** lists its import. The paused import-object map this
page was built for went with CDP
([retired contract](../../protocol/paused-import-object-v1.md)).
