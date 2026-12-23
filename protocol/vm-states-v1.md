# VM states v1

`states.bin` holds what a guest VM had in its registers, its stack, its memory and
everything else its dispatcher reaches, at every dispatch of a replay.
[`reb-replay`](../docs/product/replay-tool-v1.md#values) writes it for each site of a
recipe. Where the site says `follow` it holds everything, and where it has `names` those
variables with all they hold. It stands in the folder of that replay, beside
`replay.json`, whose verdict says whether the states are those of the run that was
recorded, and whose `states_agreed` how many stand before anything that differs.

The file holds changes. A step of an interpreter changes a few cells of what may be
megabytes, so a step takes the bytes of its changes: 1,131 steps of a small stack
machine take 108 KB, and 2,077 steps of Lua in WebAssembly, whose memory is 16 MiB,
take 0.5 MB. It is read from its start: a record means what it says only after the
records before it.

## Numbers

The file starts with the eight bytes `REBSTAT1`. Then records follow, without gaps,
each with its kind in one byte.

- *unsigned*: LEB128, seven bits a byte, the lowest first, at most 64 bits.
- *signed*: an unsigned `(n << 1) ^ (n >> 63)`.
- *text*: an unsigned length in bytes, and the bytes: UTF-8 in which a surrogate that
  stands alone has its three bytes. Nothing of a text is cut.

## Records

| Kind | Name | Fields |
| --- | --- | --- |
| 1 | site | number of the site in the recipe, unsigned; one byte, 1 for WebAssembly; the SHA-256 it was found by, a text of 64 letters; the offset the recipe asked for, unsigned; the offset where V8 pauses, unsigned |
| 2 | text | text. Texts are numbered from 0 in the order they come |
| 3 | text after | number of an earlier text, unsigned; text. The next number is the earlier text with this one behind it |
| 4 | place | number of the place it is below, plus 1, or 0 and then the number of the site, unsigned; kind of its key, one byte; key, unsigned. Places are numbered from 0 |
| 5 | step | site, unsigned; words of the replay's stream since the step before, unsigned; bits of the last of them, unsigned; how many frames of the dispatcher are below this one, unsigned; one byte, and when it is 1, what the site picks by, signed |
| 6 | set | place, unsigned; value |
| 7 | items | place, unsigned; the list's new length, unsigned; number of runs, unsigned; runs |
| 8 | memory | place, unsigned; the memory's new size in bytes, unsigned; number of runs, unsigned; for each, the bytes since the end of the run before, unsigned, its length, unsigned, and its bytes |
| 9 | end | number of steps, unsigned; how often something was left out, unsigned. Nothing follows |

What a step changed comes behind its record. A file without the end record is one
whose replay was stopped: the steps it holds are whole, but for the last.

The word and the bits are the position of the step in the stream the replay wrote. By
them a step is found among the steps of the recording's reader. What a site picks by is
known in WebAssembly alone: the operand of the `br_table` or of the indirect call, on top
of the stack.

## Places

A place is a way from the dispatcher to a value: a variable, then a property, then an
item. An object that is reached in more than one way stands at the shortest, and every
other place says `same as`. The order of the search is by distance, so the shortest
way stays the same from one step to the next. With `names` the variables come in the
order of the recipe, and one that the code there does not see is absent.

| Key kind | Key |
| --- | --- |
| 0 name | a variable or a property: number of a text |
| 1 item | an item of a list, by its number |
| 2 this | 0; what `this` is in the dispatcher's function |
| 3 closure | the variables a function keeps from around it, below the function: how many scopes out |
| 4 local | a local of the WebAssembly function, by its number |
| 5 global | a global of the WebAssembly instance, by its number |
| 6 memory | a memory of the instance, by its number |
| 7 private | a private field, `#` included: number of a text |
| 8 prototype | 0; where an object of a class of the page has its methods |
| 9 entry | an entry of a `Map` or `WeakMap` whose key is neither a text nor a whole number, numbered as they were first seen |
| 10 inner | what V8 keeps of an object where no property shows it: number of a text, [one of these](#what-no-property-shows) |
| 11 symbol | a property whose key is a symbol: number of a text, its description. Two symbols can have the same |

A reader passes over a kind of key it does not know, with all that stands below it.

### What no property shows

| Text | What stands there |
| --- | --- |
| `kind` | a text: which of JavaScript's own kinds an object is, such as `Map`, `Uint8Array`, `Date`, `Error` or `Proxy`, whatever class the page made of it. Absent for a plain object and an array. For a WebAssembly value of tag 19 its type, such as `v128` or `funcref`. `not kept` for a variable that no code left can use: V8 has no value of it |
| `class` | a text: the name of what made the object, unless that is `Object`, or `Array` for an array. Also of an object of the browser |
| `value` | the time of a `Date`, or what an object such as `new Number(5)` is around. The number of a `v128`, as a text of 32 hexadecimal digits behind `0x` |
| `source`, `flags` | two texts of a `RegExp` |
| `target` | what a proxy or a bound function is of |
| `own` | an object with the properties of a `Map` itself. The names and items below the `Map` are its entries |
| `key` | below an entry: its key |
| `with`, `eval` | below the variables a function keeps: the object of a `with`, and one with the variables that an `eval` declared |

Two variables of one function can have the same name, one in a block inside the
other. The place that comes first is the inner one, which the code sees.

What a list holds stands in the list, by the records of kind 7. An item that is an
object has a place as well, and that place holds the item's properties and items, not
the item itself. The items of a list start as absent, and those from a new, smaller
length on are gone. What stands below a place stays when the place itself is set to
something else, and holds again when the object comes back.

## Values

One byte says what it is:

| Tag | Value | Then |
| --- | --- | --- |
| 0 | absent: no such property, variable or item | |
| 1, 2, 3, 4 | `undefined`, `null`, `true`, `false` | |
| 5 | a `let`, `const` or `class` before its line ran | |
| 6 | a whole number of at most 53 bits | signed |
| 7 | any other number, `-0` and `NaN` among them | 8 bytes, IEEE 754, the lowest first |
| 8 | a BigInt | number of a text: decimal, or `0x` for one of more than 64 bits |
| 9 | a 64-bit integer of WebAssembly | signed |
| 10 | a text | number of a text |
| 11 | a symbol | number of a text, its description |
| 12 | a function | number of a text, its name |
| 13 | an object | |
| 14 | a list: an array, a typed array, a buffer or a `Set` | |
| 15 | the same object as at another place. When a `kind` stands below, another view of the same bytes | place |
| 16 | a getter. Reading it would run code of the page | |
| 17 | an object of the browser | |
| 18 | left out: too many objects at one step | |
| 19 | something else, such as a promise or a generator. What it holds is not read. Its `kind` says what it is, where that has a name | |

A `Map` is an object: its texts are names, its whole numbers items and its other keys
entries. `arguments` is an object with items.

A run of items is: the items since the end of the run before, unsigned; how many it
has, unsigned; its form, one byte; its values. In form 0 each value has its tag. In
form 1 all are whole numbers, signed, with no tag. In form 2 there is one value with
its tag, and it stands at every item of the run. Every run lies inside the list's new
length.

## What is left out

The states are what the replay's code could reach at that step, with these limits:

- At one step 20,000 objects are opened, the nearest first. What lies beyond is
  tagged 18 and counted in the end record. A page that keeps its whole model at
  the object its machine is on would otherwise take hours.
- A buffer of 4,096 bytes or more that is seen by several views is written for the
  first of them. An Emscripten module has eight of its whole memory.
- What the page reaches only by code that is not on the way: a variable of a function
  that has returned and that nothing found here captured.
- What V8 gave no place. A temporary, such as the `code[pc++]` inside `switch
  (code[pc++])`, has no name, and stands nowhere but in the engine. In JavaScript V8
  pauses at a statement or a call, so the bookmark may stand at the opcode or already
  behind it.
- The operand stack of WebAssembly, but for what the dispatcher picks by.

[`tools/vm_states.py`](../tools/vm_states.py) reads the file in the plainest way, one
step after the other. The checks of the replay program use it.
