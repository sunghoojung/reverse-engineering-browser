"""One interpreter with everything the session holds of it: its handlers, what they call, and the order they ran in.

`dispatch` builds one for Wasm and `scripts` one for JavaScript, and `report` prints either."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field
from typing import NamedTuple

from .machine import Site
from .place import View


@dataclass
class Handler:
    """What one choice runs: a function, or a piece of the interpreter's own code."""

    key: object                 # what the order names it by
    what: str                   # `f12 op_add`, or where its code stands
    title: str                  # heads its code in the file
    slots: list = field(default_factory=list)       # of a function table or a br_table
    opcodes: list = field(default_factory=list)     # the numbers in the program that select it
    others: bool = False        # and so does any number that selects no handler
    count: int = 0
    split: dict = field(default_factory=dict)       # slot to how often, when it has several
    code: str | None = None     # None: this level withholds it
    note: str = ""              # why there is no code, or what the code leaves out
    calls: list = field(default_factory=list)       # functions it calls that are no handlers, by key


@dataclass
class Helper:
    """A function that handlers call and that is no handler."""

    what: str
    code: str | None
    note: str = ""


class Step(NamedTuple):
    """One choice."""

    key: object                 # of the handler
    depth: int = 0              # of the stack, so a machine that runs inside a handler stands apart
    slot: object = None         # what the choice was made with, when the evidence says
    thread: object = None       # only where threads are mixed


@dataclass
class Run:
    """What was chosen in one recorded thread, in order. Text stands where choices are missing."""

    title: str
    steps: list                 # Step, or text
    whole: bool = True


@dataclass
class Machine:
    site: Site
    handlers: list
    runs: list
    unit: str = "handler functions"     # or arms
    empty: list = field(default_factory=list)       # slots that lead to nothing the kit can name
    chosen_empty: int = 0
    helpers: dict = field(default_factory=dict)     # key to Helper
    shared: list = field(default_factory=list)      # (title, code) of code that several handlers go on in
    holes: str | None = None    # why the counts and the order are not everything
    unplaced: str | None = None     # why some choices that are there could not be given to a handler
    selected: str = ""          # how the program's number becomes the choice, in a sentence
    known: dict = field(default_factory=dict)       # number in the program to handler key
    rest: object = None         # the handler of every other number: the `default` of a switch
    view: View | None = field(default_factory=View)     # None: the number is read in a way no buffer can be tried with
    unread: str = ""            # why, then
    words: int = 1              # bytes of a unit, when the code loads whole words
    fields: dict = field(default_factory=dict)      # handler key to the bit fields its code takes from the unit
    calls: dict = field(default_factory=dict)       # handler key to (runs, {function: calls}), from a recording
    began: dict = field(default_factory=dict)       # handler key to (stream, step, its name there) of its first run
    constants: frozenset = frozenset()              # numbers that stand in the handlers' code

    def handler(self, key: object) -> Handler | None:
        return next((one for one in self.handlers if one.key == key), None)

    def counted(self) -> Counter:
        """How often each handler was chosen, from the order."""
        return Counter(step.key for run in self.runs for step in run.steps if isinstance(step, Step))
