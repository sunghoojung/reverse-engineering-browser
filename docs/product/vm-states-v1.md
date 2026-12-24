# The states of a guest VM, v1

A guest VM is an interpreter that a page brings along, in JavaScript or in
WebAssembly. It has a program of its own, and often registers, a stack and a memory
of its own. This part of Origin Trace shows what such a VM held at every step of its
run, and works out by itself which value is what.

It is built on [light recordings](replay-tool-v1.md#a-light-recording) and the
[replay tool](replay-tool-v1.md). The page runs close to its own speed while it is
recorded. The heavy work, looking at everything the VM can reach at each of its
steps, happens later and offline.

## From a page to its states

1. Record a page you own or are authorized to test, with `light_recording` (or
   `complete_recording`), and end the session.
2. Start the job: "Find the VMs" under
   [States](../../apps/research-ui/README.md#states) in the VM workspace, or `vm_state_action` `start`.
   It plays the recording again through
   [`tools/replay-recording.py`](../../tools/replay-recording.py), which takes the
   network and the rest of the machine away from the recorded code.
3. The job reads from the steps of that replay which places of the code choose
   between many handlers. It has a short look, of 4,096 steps, at the six likeliest,
   and at the next 24 when none of them is a VM for sure. With none in a thread it
   goes on to the next thread. "No guest VM was found" is said only when every thread
   was searched. When none was found and a thread could not be replayed, or its replay
   left the recording, the job has failed, and says at which word of the recording and
   why: a VM can still be there.
4. Where registers, a stack or a program are found, the recording is played once
   more and every step is kept, in `states.bin`
   ([format](../../protocol/vm-states-v1.md)). When the short look already had every
   step, it is the one that stays. When the long replay fails or is stopped, the short
   look stays as well, and says that it holds the first steps only.

The replays stand in the session's `recording-replays/`, user-only, and go with the
session's folder. When a search found a VM, it takes the place of the older ones: the
replays that such jobs made for the same places of the same thread, with no more steps of
any, are removed, and their numbers answer which replay replaced them. A replay that a
person made with `tools/replay-recording.py` is never removed. One job runs at a time, in
one backend and on one session: a second backend on the same session is told so
(`states-job.lock` in that folder). A replay that ended without a verdict or was refused
cannot be read, so the job removes it. When the backend or the launcher dies, the replay
program ends with it.

What a search came to is kept beside its replay: its outcome, the threads that could not be
searched and the places that were not looked at. So that is still said after the backend
was started again. Of a replay that has nothing of the kind only the places it followed are
known, and the screen says no more than that.

## What is found, and how

Names are never looked at: an obfuscated page has none that mean anything. What
counts is how values change over some thousand steps.

| Role | What it does |
| --- | --- |
| Position | A number that walks through a list, and what it lands on tells which handler runs |
| Program | The list, text or bytes it walks through |
| Instruction | What was fetched from the program for this step |
| Registers | A list whose changing slot is the one the instruction names, or variables of their own when each instruction names one of them |
| Stack | A list that gets longer and shorter at the same end, its last item, or the slots beside a pointer that goes up and down, whichever way it grows |
| Variables | Slots that an instruction names and that are not where it computes |
| Memory | A list or bytes where a register or a pointer says which slot changes |
| Output, scratch, counter, flag, handlers | What only grows, what every instruction overwrites, what counts, what takes two values, and the table the dispatcher calls from |

This covers every way a page can build one that we know of:

- a `switch`, a ladder of `if`s, a table of functions, or handlers that call the next;
- a program in a list of numbers, in a typed array, in a text, as one list for each
  instruction, or in the memory of a WebAssembly module;
- registers in a list, on an object, in a `Map`, in variables of their own, or in
  memory;
- operands cut out of one number, or standing behind the operation, and taken by the
  handler or, with the operation, before the choice.

One interpreter often runs several programs: one for each function of the guest, or
several scripts one after the other. Each is a program of its own here, with its own
places, and a place is written `1:20` (program 1, place 20). An instruction that goes
to another program says so. A program that is decrypted where it stands, at its first run
or before each run and put back after it, is one program.

In WebAssembly nothing has a name or a type. There are locals, one memory and what
the dispatcher picked, and each write is explained by an address: a pointer, plus a
slot number from the instruction times the size of a slot.

Each role has what was counted for it (`why`) and how sure that makes it:

- **strong**: it held on nearly every step that was looked at;
- **likely**: it held on most, or one part of it was not worked out;
- **unsure**: a guess, shown as one.

When the search names the wrong value, choose another: `position` and `program` take
the ID of any value, `operation_offset` how far from the position the operation stands,
and everything else is worked out again from there. Nothing is stored: the choice is
part of the question. Where a second distance fits nearly as well, the answer is unsure
and names it, and every role that rests on it is unsure too. That is so for a program
without a single jump, where nothing tells the operation from what stands beside it.

A machine is never surer than what is known of its instructions. In JavaScript it is
strong only when a rule was worked out for half of its steps, and unsure below one in ten.
In WebAssembly the dispatcher is seen to read the program, so below one in ten it is
likely. `note` says so. Two rules that both fit count here: which of them it is says
nothing about whether this is a machine.

A kind of place that this reader does not know (a newer replay program may write one) is
passed over with everything below it, and `passed_over` says how much that was.

A place that chooses between handlers and is no VM, such as a tokenizer, is shown as
"none", with the reason and with its values.

## What an instruction did

For each operation the search looks for the one rule that gives what the
instruction stored: a value, a conversion of one (`x | 0`, `x & 255`, `!x`), or two values
and an operator, such as `registers[3] = registers[1] ^ 77`. A rule is taken only when it
gives the stored value on every run that was looked at, and it is computed again at each
step that is shown. Where it does not give the value, or no rule was found, the answer
says what changed and `understood` is false. It is also false when anything else changed
that is not known to be the interpreter's own: a second value of the program, a pointer
that moved and that the words do not say (`tape[p++] = r`), a local of the dispatcher that
nobody knows the use of. `wrote` names it. And it is false when more was taken off the
stack than the rule used, which the answer then says.

Many rules are tried, so one can fit by chance, above all after few runs or with small
numbers. How likely that is follows from how many were tried and how many different
results they had to give. Below one in a thousand the rule is told as a fact. Below one
in two it is told with `maybe`. Above that it is not told. Each answer has the number of
runs behind it (`checks`).

Speaking against chance is not enough: `registers[3] % 129` cannot be told from
`registers[3]` when the values were all smaller. So a rule that would be a fact is held
against every other rule that such an instruction can have, on all of its runs. When one
of them fits as well and says something else, both are told with `maybe`, and the step is
not understood. A second rule that means the same, or that would leave a value on the
stack without a use, does not count.

A jump is held to the same: its condition is looked for among all the runs, those that
jumped and those that did not. When none is found the answer says that it can jump and
that it is not known why. One that jumped each time it ran is told as that (`goes to 36, as
each time it ran`) and is not understood when it can have a condition all the same: when
it ran fewer than 16 times, or when it names more than the place it goes to.

That is also how a value is followed. `trace_vm_value` goes back over the
instructions that made it, to the constants and inputs it came from, and forward to
the ones that use it. A write that leaves a value as it was (`a ^ 0`) changes
nothing in the states and is found by its rule.

When the guest calls a function of its own, register 1 of that function is another value
than register 1 of its caller. A step therefore says which call it is in, and a value is
followed inside its call: a row that ends in `call` came in with the call.

## Speed and size

Measured on the pages of our own that the lane was built with, and on one made-up
run, on an Apple M-series laptop.

| | |
| --- | --- |
| The whole job, seven VMs in JavaScript and WebAssembly (Lua and QuickJS among them) | 1 to 11 seconds |
| States of 2,077 steps of Lua in WebAssembly, memory 16 MiB | 0.5 MB |
| Reading a run of 1,000,000 steps, once | 0.1 s |
| Finding its roles and rules, once, for a VM of the size of these | 0.5 s |
| The same for the worst we could build, on a busy machine | 4.5 s, 400 MB |
| Any step of it, with what changed since any other | 0.1 ms |
| A page of 100 steps | 0.5 ms |

The states of a long run are kept in files without a name that the system maps, so
they do not have to fit into memory. The four machines read last stay open.

A page can hold anything, so the search has limits. They bound how long it takes and not
how long the run may be:

| What is held against the instructions | At most |
| --- | --- |
| Steps the roles are worked out from | 3 windows of 4,096 |
| Lists that a program is looked for in, with the numbers that may be its position | 1,024 lists, 256 numbers, 1,024 pairs of them |
| Lists that can be the registers, a stack or a memory, the busiest first | 128 |
| In WebAssembly, locals and globals, and words of the memory | 1,024 and 64 |
| Locals and globals that are listed when no role was found for them | 64 |

`note` says what was left out, or `why` of the value itself. A position or a program that
you choose is looked at whatever its place in that order.

Everyone who asks for the same machine at once waits for one search. It ends when the last
of them has gone, and at the end of the backend. While it runs it holds none of the places
that the other reads need.

## What it cannot do

- Values that live only in locals of a WebAssembly function other than the
  dispatcher's are not reached. Registers in locals of its own function are: they are
  listed as values nobody knows the use of, and a step names those that changed, but no
  rule is worked out for them. The machine is unsure in both cases, and says why.
- A value set and used up inside one instruction is not seen: the state is read once
  for each step, at the dispatcher.
- A program whose operations stand nowhere in the clear, such as one with a key that
  rolls on, has no operation to show. In WebAssembly it is `sealed`: its operations are
  numbered by the handler the dispatcher picked, and the numbers and slots that stand
  behind them are worked out from what each place of the program did. In JavaScript the machine is unsure,
  and `note` says that the program may be decrypted as it runs and that the operation
  shown is then the wrong one. What each step changed is right all the same, but nothing
  says which list is the registers.
- A list that gets longer at one end and shorter at the other is a queue, and one where
  both happen at its front is a stack with its top there. Each is listed as a value nobody
  knows the use of, with that as the reason. An instruction that takes from it is never
  called understood.
- An instruction that changes two values of the program is told by one rule. The other
  value is named with what it became, and the step is not called understood.
- Two rules that gave the same on every run cannot be told apart, so a short run, or one
  whose values are all small, has more steps with a `maybe`. A sum that was never more than
  65,535 is one of them: nothing says whether the machine keeps 8 or 16 bits of it or all
  (`maybe top = next + top, or (next + top) & 255`). Where a loop ends by its count, `i < n`
  and `i !== n` are the same as well. One thing is not said: whether a machine keeps 32 bits
  of a sum, `(a + b) | 0`, shows only once one was more than that. Until then the rule is the
  plain sum.
- A rule can still fit by chance. Machines that were built to provoke it ran 1.9 million
  steps, and none of the 1.36 million that were called understood had a wrong rule. That is
  no proof for a machine nobody thought of: `checks` says how many runs speak for a rule.
- A register that always held the same as a variable, when the number that names it is
  always 0, cannot be told from that variable. Such a rule has a `maybe`.
- An interpreter that a compiler made from C keeps much in locals of its function between
  two steps. Each that changes, and is no copy of what the instruction worked with, is
  named, and no such step is called understood. With the rules that few places in a program
  leave open, that makes 2 steps in a hundred of a small loop in Lua, and 50 of a program in
  QuickJS.
- In a `sealed` program, numbers that the handlers keep beside the registers in the memory
  can be taken for registers. Nothing that works on them is called understood.
- A variable of a WebAssembly machine at a fixed address is found by how its writes line
  up with the instructions. In 1 of 15 runs of a made-up machine they did not suffice, and
  the variables were missing.
- Two runs that take turns in one place, such as a script that is loaded twice or
  threads of the guest, are told apart when each goes on for some steps. At the step
  where the other goes on, the answer says what changed and not what the instruction
  did. When they change after every step, no VM is found, or an unsure one.
- Handlers that each choose the next have no one dispatcher. Such a program shows as
  several places with a part of the run each.
- A replay that left the recording shows a run of its own from there on. Every answer
  has the verdict of its replay.
- What was too much to keep at one step is counted in `left_out`.

## Who may start it

The job runs captured code, so [SAFETY.md](../../SAFETY.md) sets the rules: only on
a request that says so (`confirm_offline_execution`), only for a target the
session's authorization covers, for an agent only at Full access, never on a
schedule, and never from an analysis. The values are captured content, so through
`reb-api mcp` every read of them is listed at Full access only.

## Setting it up

A release needs no setting up on a Mac that has Apple's Command Line Tools. From v0.6.2
on, Origin Trace carries `reb-replay` and the dumps of the browser's globals in
`Contents/Resources/reb-replay/`, and the job finds them there, from the app and over
MCP. The program plays only what the browser it was built with recorded, so it is the one
of the browser the release is paired with
([how a release gets it](../development/paired-release.md#the-replay-program)).

| What runs the job | What it takes |
| --- | --- |
| A released Origin Trace, its window or its `reb-api` | nothing, but the Command Line Tools |
| `reb-api` or `make live` of a source checkout, with the released browser | `make replay-program`, once for each release. It downloads the program of the browser that the checkout pins, checks it against that pin and leaves it in `build/reb-replay/`. A released `Origin Trace.app` beside the browser does as well |
| An app built with `make app`, and any browser you built | `reb-replay` of that build, beside the browser |
| v0.6.1 and before | its browser was published without the program. Build it from the same sources, and put it beside the browser |

`tools.missing` says when there is none. When the recording is of another browser build
than the program, `tools.other_build` says so, and the screen does before the click. The
two are compared by the
[digest of their V8 sources](../../protocol/native-recording-stream-v1.md#the-digest-of-the-sources):
the browser writes it into each recording, and `replay-program.json` beside the program
of a release has it. A job can be started all the same, because a replay that matches is
as good as any. One that fails repeats that the recording is of another build, before
the program's own reason. When there are several programs, the one of the recording's
browser is taken.

One you built goes beside the browser:

```text
Brave Browser Development.app
Origin Trace.app
reb-replay/
  reb-replay
  icudtl.dat           the data of its V8, which stand beside it in the build's folder
  snapshot_blob.bin
  window.json          the dump of a page's global, `full.json` of the collector
  worker.json          the dump of a dedicated worker's global
  shared-worker.json
  service-worker.json
  audio-worklet.json
```

The backend looks in the app it is part of, in `reb-replay/` and `Origin Trace.app`
beside Origin Trace and beside the browser the session uses (the app and `reb-api` say
which), and in `build/` of a source checkout. A program that stands where the browser's
build left it, in the same output folder, is found too.
`node tools/global-shape/collect.mjs --page full --constants` makes the dumps, in the
browser that records. The page's is `full.json` there and has to be renamed; those of
the workers have their names. Each kind of thread needs the dump of its own global: with
one that is not there the thread is not replayed, the job says which file is missing, and
it does not say that the thread has no VM. Only the dumps of the kinds a page uses have
to be there.

The dumps of a release are made on one Mac. Only the WebGL extensions in them are the
machine's, and by the browser's sources these are the same on every Mac with Apple
silicon; a virtual machine has fewer
([what of a dump is the machine's](value-replay-v1.md#what-of-a-dump-is-the-machines)).
They are of a page in a secure context that is not cross-origin isolated. A page served
over plain HTTP from another host than this one, or one that is isolated, has other
objects, and its replay leaves the recording where it looks for them.
`--replay-global` then names a dump of your own.

`--replay-program`, `--replay-global`, `--replay-worker-global` and `--replay-launcher`
(or `REB_REPLAY_PROGRAM`, `REB_REPLAY_GLOBAL`, `REB_REPLAY_WORKER_GLOBAL` and
`REB_REPLAY_LAUNCHER`, which the app passes on) name others. `--replay-worker-global`
takes several files with a `:` between them. The launcher, `tools/replay-recording.py`,
is in the app. It needs Python 3 at `/usr/bin/python3`, which comes with Apple's Command
Line Tools and with Xcode. On a Mac that has neither, `tools.missing` says so and names
`xcode-select --install`.
Without the program every read still works on replays that are there, and
`tools.missing` says why no job can start.

## Where the code is

- `src/reb-replay/` in V8 patch `0048`: follows a dispatcher and writes the file.
- `apps/origin-trace-backend/src/vm_state/`: reads the file (`machine`), finds the
  roles (`finder`, `finder_wasm`) and the rules (`meaning`), and answers (`view`,
  `listing`, `trace`, `picture`).
- `apps/origin-trace-backend/src/vm_replay/`: the job, and the machines kept open.
- `apps/origin-trace-backend/src/app/vm_states.rs`: the routes.
- `apps/research-ui/vm_states*.js`: the screen.
