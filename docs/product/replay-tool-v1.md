# The replay tool, v1

`reb-replay` runs the page code of a complete recording again, offline, and
writes what the live run could not afford to write: the values of a guest VM at
each dispatch. It is a small program built from the same patched V8 as the
browser. It answers every outside input from the recording, has no network code,
and says for every run whether it was the same run.

The idea, and what it can never do, are in
[Reading values from a replay](value-replay-v1.md). This page is the design of
the program.

## Where it lives

V8 patch `0039` adds the directory `src/reb-replay/` and two GN targets in V8's
root `BUILD.gn`:

- `v8:reb_replay`, the library: stream decoder, replayer, global builder, value
  reader;
- `v8:reb-replay`, the program.

The cctests of patches `0031`, `0033` and `0036` had this code inside them. They
now use the library, so the tests and the program run the same code. The
standalone V8 jobs build the program and run it on every recording the cctests
write.

A replay needs the V8 revision, patches and flags that recorded, so the program
is built by the browser build, from the same checkout and arguments. It is not a
second product with its own V8.

## Command line

```text
reb-replay --recording DIR --out DIR [--stream DIR] [--global FILE]
           [--values FILE] [--until-word N]
reb-replay --describe-global FILE --out DIR
```

| Input | What it is |
| --- | --- |
| `--recording` | A recording folder: `manifest.json`, the chunks and the blobs of one stream, or a session's `recording/` with `--stream` naming one |
| `--global` | A dump made by `tools/global-shape` for the browser build and kind of global that recorded. Without it the page gets V8's own global and the functions the stream names on it |
| `--values` | A recipe: which places to pause at and what to read there |

There is no other input. Script and Wasm module text come from the stream's own
blobs, by digest.

| Output | What it is |
| --- | --- |
| `recording/` | The replay's own complete recording, in the format of the original, so the existing reader indexes it |
| `values.jsonl` | One line for each pause: the word of the stream it stands at, the site, the values |
| `replay.json` | The verdict and what it rests on |

## What "matched" means

The replay records itself. Its stream is compared with the recording while it
runs, word by word, and the run **matched** only when every word was compared and
both ended together. Three kinds of words are left out of the comparison, and
counted in `replay.json`:

- the recorder's own clock (`stream_begin`, `time`, `task_begin`, `checkpoint`);
- the two machine addresses of a stack overflow record;
- the flag hash in `stream_begin`, which is reported when it differs.

| Verdict | Exit code | Meaning |
| --- | --- | --- |
| `matched` | 0 | The same run. The values are the live run's |
| `left` | 3 | A word differs. The verdict names the first one, the record it is in and the page code that was running. Values read before that word are kept and marked unproved |
| `refused` | 4 | The replay cannot go on, or cannot start, and says at which word and why |
| usage error | 2 | A bad argument or an unreadable file |

A changed input that alters no decision and nothing the page hands out cannot be
seen by any replay. The digests of the chunk files are what protect against that,
and the program checks them first.

## What it refuses

Before running:

- a recording whose chunks are missing, damaged or do not end with `stream_end`;
- a coverage word without JavaScript or without outside inputs;
- another V8 version;
- a script whose text the stream does not hold;
- a global dump that is malformed or was cut short.

While running, at the word that needs it:

- a value the stream marks as not kept, when the page is about to receive it;
- memory shared with another thread, and dropped crossings;
- a record this version has no player for, by its name;
- **a global the dump does not have, or has only as a digest**: the refusal names
  the path, such as `navigator.gpu`, and the page code that read it.

It never guesses. A default value would send the page another way, and the
difference would show up somewhere unrelated.

## The global

One dump for each browser build and kind of global gives the shape. What a dump
cannot say is taken from the recording where the recording shows it: a class
whose objects answered through an interceptor has one, and a plain property that
was answered by a call is made at first use. The rest is in
[What a rebuilt global cannot do](#what-a-rebuilt-global-cannot-do).

## Values

The recipe is the Wasm guest adapter
([v2](../../protocol/native-wasm-guest-adapter-v2.schema.json)) and the JavaScript
dispatch site file ([v1](../../protocol/native-js-dispatch-sites-v1.schema.json)),
wrapped in one object that adds the one thing neither can say: which names,
locals and memory to read besides the bookmark and the opcode.

A pause is V8's own breakpoint, set when the script or module is compiled. It
sits in a copy of the bytecode, so the stream does not change.

## Beside the session

`tools/replay-recording.py` runs the program on a session's recording and stores
the result under `<session>/recording-replays/<n>/`, never under `recording/` or
in the event store. Every folder has a `replay.json` that says it was produced by
a replay and from which recording. A command-line tool is enough for now: no real
recording has been replayed yet, so an API operation would fix a contract before
anyone knows which question it should answer.

## A light recording

An inputs-only recording is one more kind of input, not a second program. The
player only reads the outside input records, and the comparison only needs to skip
what the recording does not hold. Three things have to be in that contract:

1. the text of every script and module, as `js_script` and `wasm_module` have it;
2. the number of each script, since function entities name their script by it;
3. something to compare the path against, such as a digest of the decisions
   between two crossings. Without it a replay is proved only at the crossings.
