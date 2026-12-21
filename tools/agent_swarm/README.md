# Agent swarm: load test and scripted playbook

Both run many `reb-api mcp` clients against one private backend that serves a
session made here. The session holds an owned virtual machine in Wasm
(`owned_vm.py`): 42 handlers in a function table, a real recording of its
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
- afterwards all reads finish, no lock is held and no temporary file is left.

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
all handlers get the right name in both builds, the review rejects every wrong
claim and no right one, and the notes reproduce every recorded step.

Measured on the same machine. In each run the review rejected all
five wrong claims and no right one, all 42 handlers got the right name in both
builds, and the notes explained all 3,769 recorded steps.

| Workers | First build, no reading time | First build, 1 s a function | Next build, 1 s a function |
| --- | --- | --- | --- |
| 1 | 6.3 s | 55.3 s | 7.0 s |
| 4 | 6.5 s | 17.6 s | 6.8 s |
| 8 | 7.4 s | 11.8 s | 5.8 s |

Without reading time more workers do not help: the reviewer's offline runs are
the work, and there is one reviewer. The next build is short because 44 of its
notes were carried and only 4 functions had to be read.

It shows that the steps and the operations hold together. It does **not** show
how well a model reads code. `--reading-seconds` stands for that time.
