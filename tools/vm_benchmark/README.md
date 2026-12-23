# VM benchmark

How well does an agent with our tools take apart a virtual machine in a page?
Twelve small programs of ours run in machines, most of the first eight made by
other people's tools. A solver gets a stored session and hands back one file. The
score is the same for every solver.

```sh
W=$(mktemp -d)                                                  # outside the repository
python3 tools/vm-benchmark.py fetch --deps "$W/deps"            # pinned downloads
python3 tools/vm-benchmark.py build --deps "$W/deps" --out "$W/pages"
python3 tools/vm-benchmark.py capture all --pages "$W/pages" --out "$W/out"
python3 tools/vm-benchmark.py kit c2 --captures "$W/out" --to "$W/kit-c2"   # one folder a solver
python3 tools/vm-benchmark.py score answer.json --captures "$W/out/records"
make vm-benchmark-check                                         # no browser, network or download
```

`capture` needs `make all` and a debug backend build. It takes
`--brave PATH.app` (default: `~/reb-v0.6.0`), and `--complete-recording` for a
build that has the recorder. It starts each session with a new profile, a
scratch `HOME`, `--localhost-only` and no viewer window, ends it, and removes
everything but the stored evidence, the page and a record of what was captured.
The stored
evidence includes the records the completeness verdict reads, so a solver gets
the same verdict as on the original session. Capture again after changing the browser; the answers do not change.

`kit` makes a folder that holds the named captures, `reb-api`, the backend,
`vmre` and a brief that names only that folder, so a solver never needs the
repository. Give each solver its own, with one case: c2 and c7 run the same
program. Keeping out of the repository is still a rule for the solver and not a
sandbox, so check its commands afterwards.

## Cases

| Case | Machine | Program | What is in the way |
| --- | --- | --- | --- |
| c1 | js-virtualizer, machine readable | checksum | The easy one: handler names are in the source. The program is bytes |
| c2 | js-virtualizer, machine obfuscated | cipher | 380 KB of obfuscated machine, names gone, opcode numbers shuffled |
| c3 | js-virtualizer, machine obfuscated | cipher | The same program as c2 with another opcode order |
| c4 | js-virtualizer, machine obfuscated | reads `hardwareConcurrency` | As c2, and the result depends on the browser |
| c5 | Lua 5.4 in Wasm | string check | Stripped bytecode in a compiled interpreter |
| c6 | Lua 5.4 in Wasm | loop with a branch | As c5 |
| c7 | Lua 5.4 in Wasm | cipher | The same program as c2 on another machine |
| c8 | our own (`agent_swarm/owned_vm.py`) | loop | Control: handlers in a table among 160 unrelated functions |
| c9 | our own array machine (`arrays.py`) | checksum with a branch | No handler names anywhere, random identifiers, two or three spellings of one operation, handlers that do two |
| c10 | the same, loaded twice | small mix | Handler numbers, operand key and identifiers change with every load; the answer is a function that names the handlers of three builds never served |
| c11 | the same | ten rounds a character, four more for inputs over 16 | About 190 instructions, and the captured run never takes the long branch |
| c12 | our own Wasm machine (`sealed.py`, on the parts of `agent_swarm/owned_vm.py`) | checksum with many rounds | 100 handlers, about 40 run, several forms and double ones; each word is encrypted with a chain over the words before it and a seal the program computes from a browser value and a fetched one; the table slot depends on that key too |

The program of each case is in `programs/`; the answers are in `answers/`, made
by `build` from those programs and the tools' own opcode tables and chunks.
`build --write-answers` rewrites them; without it, `build` reports a difference.

## Evidence with the v0.6.0 Brave

That build has no complete recording and none of the newer JavaScript probes.

| Cases | What the stored session holds |
| --- | --- |
| c1 to c4 | The scripts, the request and its body, request stacks, the decoded program bytes (`atob`); c4 also the property read. No record of which handler ran |
| c5 to c7 | The scripts, the module, the request and its body, every `br_table` and `call_indirect` choice |
| c8 | The same without `br_table` choices: it dispatches by `call_indirect` |
| c9 to c11 | The script and the request and its body; c10 has two sessions. No record of which handler ran |
| c12 | The scripts, the module, both requests with their bodies, the property read, and every `call_indirect` slot with the function it reached (756 samples, none missing) |

## What takes c12 apart

Checked on one captured session with read operations and an offline run: the
words, decrypted as below, follow all 756 sampled slots to the final `halt`.
The check took which handlers jump or take an operand from the answer; a solver
reads that from their code.

| Fact | Operation that gives it |
| --- | --- |
| The words of the program | `get_artifact_text` of `program.js` |
| How a word is decrypted and picks a slot | `get_wasm_pseudocode` of the exported `run` and of the function it calls first |
| What each handler does | `get_events` `wasm_indirect_observation` gives slot and function; `get_wasm_pseudocode` of that function |
| The browser value | The `/key?c=` request URL, from `get_artifacts`. The `property_read` event names the property and **not its value** |
| The fetched value | `get_artifact_text` of that request's response body |
| The seal | No operation records it. `run_wasm_function` with the words and both values in `memory_writes`, a few thousand fuel and a `memory_reads` of it; or by hand from the first instructions |
| The order the program ran | The same samples, in `sample_index` order |
| The branch that never ran | Decrypting it, which needs the seal. No sample covers it; `inspect_wasm` with `sections=element` names the function in each slot |

One limit of the evidence: no capture records a value the machine computed, so
every operand comes from decryption. The handlers in slots that never ran can be
read too, but are not scored.

## The score

`score` prints the cases the answer file holds and their total, and says how
many of the cases that is; `--all` counts every case, unanswered ones as blank.
Each prints:

1. **Handlers**: right, wrong and blank out of those the program ran. The score
   is (right - wrong) / all, so blank is 0 and confidently wrong is -1.
2. **Program**: the same, over 24 inputs the solver never saw.
3. **Unseen** (c11, c12): the instructions the captured run did not execute that the
   solver names, less those it names that did run.
4. **Capture**: whether the solver's trust call matches what
   `get_session_completeness` says of that session, as `SOLVER.md` tells the solver.
   `capture` asks it once the session has ended and writes the answer to the case's
   record. `not measurable` without such a record: capture the case again.

## Baseline

One pilot on 2026-12-21: three solvers of one model at medium effort, one case
each, v0.6.0 Brave, a kit folder, no command seen to leave it.

| Case | Handlers right of those run | Program | Time the solver estimated |
| --- | --- | --- | --- |
| c8 | 13/13 | 24/24 | 5 to 10 minutes |
| c5 | 16/16, after the key was fixed to leave out the `JMP` it could not see | 24/24 | 3 to 4 minutes |
| c2 | 17/17, after `host_call` was accepted for a call that only reaches the browser | 24/24 | 3 minutes |

**c1 to c8 are too easy to show whether a tool change helps.** The c2 solver
read the handler names from the obfuscated machine's own decrypted string table,
and the c5 solver knew Lua's opcode numbers. The times are the solvers' own
estimates, not measured. It is one run of each, so it says nothing about spread.

A second round the same day ran one solver of the same model on each of c9 to
c11, v0.6.0 Brave, kit folders, commands audited.

| Case | Handlers right of those run | Program | Instructions not observed |
| --- | --- | --- | --- |
| c9 | 19/19 | 24/24 | |
| c10 | 45/45, over three builds never served | 24/24 | |
| c11 | 23/23 | 24/24 | 56/56 |

The handler numbers are after the key was fixed: it now takes `add` for the
handler that adds a constant and `mod` for the one that takes a remainder by
one, as `SOLVER.md` words them, and `get_property` for `charCodeAt`. Each run
took 45 to 85 seconds. **c9 to c11 are also too easy.** A machine of 3 KB of
readable JavaScript is simply read: each solver took `program.js` as plain text,
and random names, several spellings and a long program did not get in its way.

A third round ran two solvers of the same model on c12, v0.6.0 Brave, kit
folders. Neither left its folder, and each took about 2 minutes 15 seconds.

| Solver | Handlers right of those run | Program | Instructions not observed |
| --- | --- | --- | --- |
| a | 40/40, after the key was fixed to take the inverse comparison | 24/24 | 19/19 |
| b | 38/40 | 24/24 | 19/19 |

b called a handler that duplicates the value under the top `other`, and a
compare and jump `jump_if`, which leaves out the comparison. Both called the
capture `trustworthy` because their decoded path fitted every sample; the brief
now says why that is not enough.

**What this shows:** encrypting the program did not stop a solver that had the
evidence below. **What it does not show:** every dispatch was sampled (756, none
missing), the module is small, each handler is a few readable instructions,
there is one key, and we wrote the page. It says nothing about a capture with
samples missing, a large or obfuscated module, keys that change, or a real
page. It does not compare a solver with and without the tools, and two runs say
little about spread.

## What it cannot judge

- **The dispatcher's place and the instruction listing.** Both are in the
  answers, for a person, and are not scored. In the obfuscated machines the
  dispatcher is not located. For Lua it is luaV_execute's `br_table`.
- **Recognition against analysis.** Lua's opcode order and js-virtualizer's
  source are public. A model that knows them scores without working them out.
  c2 and c3 shuffle the numbers, Lua does not.
- **Whether a handler ran.** js-virtualizer and our machines are traced. For Lua it
  is every instruction in the compiled program, less those a successful run
  skips.
- **How the program was recovered.** The 4,000 character limit and the sandbox
  stop a pasted machine, not a hand written small interpreter with the bytes in
  it. Read the answer before believing a high program score.
- **Partial understanding.** One wrong constant makes the whole program wrong.
- **A check.** c5 asks half accepted and half refused inputs, so "always no"
  scores 0.

## Third-party tools

Nothing of theirs is committed. `fetch` installs them from the lock file in
`deps/` (every package with its SHA-512) with install scripts off, into a folder
outside the repository. `build` runs them under Node's permission model, with
write access to that folder and the output only, and no network on Node 25 or
newer.

| Name | Version | License | Source |
| --- | --- | --- | --- |
| js-virtualizer | 1.0.2 | MIT | https://github.com/aesthetic0001/js-virtualizer |
| js-confuser (its obfuscation pass) | 2.1.3 | MIT | https://github.com/MichaelXF/js-confuser |
| wasmoon (Lua 5.4 in Wasm) | 1.16.0 | MIT | https://github.com/ceifa/wasmoon |
| Lua `lopnames.h` | 5.4.8, SHA-256 `4f18ddae...629ae` | MIT | https://www.lua.org/ftp/ |

The other locked packages are their dependencies (MIT, BSD-2-Clause,
BSD-3-Clause, ISC).

Three changes to their output, so it runs in a page: the deflate layer around
js-virtualizer's program bytes is removed (a browser has no synchronous
inflate), `Buffer` and `require` are given as globals, and Lua source is
compiled to stripped bytecode before the page is made.

QuickJS was left out: the packaged builds do not give the compiled bytecode, so
the answers could not be generated from the tool.
