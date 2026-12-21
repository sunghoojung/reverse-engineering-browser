# Agent swarm: load test and scripted playbook

Both run many `reb-api mcp` clients against one private backend that serves a
session made here. The session holds an owned virtual machine in Wasm
(`owned_vm.py`): 48 handlers in a function table, a real recording of its
program from the model in `tools/wasm-flow`, and a second build with other
numbers, five more functions and two changed handlers. Nothing in it was
captured from a page. No browser, model or network takes part.

```sh
make agent-swarm-check      # short and fixed; part of make check
make agent-swarm-stress     # 8 and then 32 clients, four minutes each, release build
python3 tools/agent-swarm.py playbook --workers 1 4 8 --reading-seconds 1
python3 tools/agent-swarm.py fixture DIRECTORY   # keep the session and look at it
```

## The load

Each client mixes paged function lists, readable code, graphs, value flow,
instruction rows, search, the recording, a module diff, library identification,
its own names and comments, writes to six functions everybody writes, a pasted
credential and a carry. Ten more clients are killed in the middle of a call.
The run fails when any of these does not hold:

- every write was stored or refused with a reason, and none got lost;
- no reader saw a name without its comment, or an older state after a newer one;
- a carry copied only text somebody wrote;
- a read that started after a write was confirmed saw it (one client counts on
  one function, two others read it 10 times after each of 40 counts);
- afterwards all reads finish, no lock is held and no temporary file is left. Before
  that, 60 slow reads are hung up in the middle, so one that keeps its reader
  permit shows.

Measured on an Apple M4 with a release build, four minutes each, 1,552 functions written: 8
clients made 171,613 calls (714 a second), 32 made 340,363 (1,414 a second). No
error, no broken promise, and the backend held at most 64 MiB. For 32 clients the
99th percentile of a write was 78 ms.

A refusal that should happen (a conflict, a pasted credential) is counted
apart from an error. Any error fails the run.

## The playbook

`playbook.py` plays the roles of the
[agent swarm playbook](../../docs/development/agent-swarm-playbook.md), each on
its own connection at that role's permission. The workers read the readable code
with a small parser and make each mistake in `FAULTS` once. The run fails unless
every handler has the right, tested name in both builds, every mistake was made and
caught, and no right note was rejected.

| Mistake made | How many | Caught by |
| --- | --- | --- |
| Wrong effect (operands swapped, wrong instruction length) | 2 | the offline run |
| Signed called unsigned, or the other way round | 3 | the offline run |
| A memory write left out | 1 | the offline run, which compares all of memory |
| Wrong name (another effect's, or one that says too much) | 2 | the name rule |
| False observation | 3 | the reviewer's own count |
| Captured bytes pasted into a note | 3 | the whole-line match |
| Wrong byte range | 1 | the citation check |
| Pasted credential | 1 | the store |
| Worker dies with a claim | 1 | the lead gives it back once it is old |
| Worker writes after its claim was given away | 1 | the store refuses the note, and no name was written |

All 18 were caught in each of the nine runs measured below, no right note was
rejected, and all 48 handlers got the right name in both builds. These are the
mistakes we thought of. The playbook lists what a scripted review
[cannot catch](../../docs/development/agent-swarm-playbook.md#what-this-review-cannot-catch).

Separately, the reviewer was given every handler with every other handler's
description, each operator replaced by each other one, and each part left out:
3,398 wrong descriptions. It accepted one, `s1 <=u 0` for `s1 == 0`, which means
the same.

The accepted notes also give the order of all 4,609 recorded steps. That checks
instruction lengths and jumps, not what a handler computes: the recording holds no values.

| Workers | First build, no reading time | First build, 1 s a function | Next build, 1 s a function |
| --- | --- | --- | --- |
| 1 | 25 s | 67 s | 20 s |
| 4 | 22 s | 29 s | 22 s |
| 8 | 22 s | 26 to 46 s (four runs) | 20 to 37 s |

The reviewer sets the floor: it runs each function many times and there is one
reviewer, so beyond four workers little is gained. In the next build 50 of 54 notes
were carried and four functions had to be read, but all are tested again.

It shows that the steps and the operations hold together. It does **not** show
how well a model reads code. `--reading-seconds` stands for that time.
