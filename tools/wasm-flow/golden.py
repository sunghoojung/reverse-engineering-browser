"""The cctest vectors of the V8 patch: what V8 must write for a set of scenarios.

Every scenario is run by the model (executor.py) with hosts that do what a tape says,
and the words it writes are decoded again by decoder.py, which must give back the
instruction sequence the executor ran. The V8 cctest replays the same scenario with
C++ hosts that read the same tape and compares the Wasm records and decisions V8 wrote
with the items printed here. So V8's words decode, by the checked decoder, to the
sequence of an interpreter that shares no code with V8.

    python3 -I tools/wasm-flow/golden.py > test/cctest/wasm/test-reb-wasm-flow-data.h

`check.py` regenerates the header and compares it with the one inside the patch.

Item text (the same in the cctest, test-reb-wasm-flow.cc):

    b:0110                  decisions between two Wasm records, oldest first
    module#1:sha=..:len=n   wasm_module (the blob number is left out)
    inst#2:mod=1:imports=h,3.7,h   wasm_instance: h is a host function, 3.7 is function 7 of instance 3
    enter:1.4:caller=none   wasm_enter (function 4 of instance 1; caller is a bytecode offset or none)
    callee:1.2   callee_host   trap:1.2:DivByZero@77:frames=2   land:1.2:handler=40:above=1
    unwind:3   stop:1.2:term@P:frames=1 (term or ovf, @P is the prologue)   grow:0:1:2
    suspend:1:frames=2 (stack number, Wasm frames it holds)   resume:1

Other record kinds (stream_begin, blobs, and what other lanes add) are not Wasm and are
left out; decisions on both sides of one are joined.
"""
import argparse
import hashlib
import os
import re
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import fuzz
from decoder import decode
from executor import InFlight, World
from stream import MASK48, decisions_of, header, is_record
from wasmmod import (BT_EQREF, BT_EXNREF, BT_LOOP_EQ, BT_LOOP_FUNC, BT_LOOP_I31, BT_REF_FUNC0, BT_REF_I31, H_EQ,
                     H_EXN, H_I31, H_NONE, H_STRUCT, Asm, build_module, name, parse_module, section, sleb, uleb, vec)

TRAP_NAMES = {1: 'Unreachable', 2: 'MemOutOfBounds', 4: 'TableOutOfBounds', 5: 'NullFunc',
              6: 'DivByZero', 7: 'RemByZero', 8: 'NullDeref', 9: 'RethrowNull'}
REASON = {1: 'term', 2: 'ovf'}
WASM_KINDS = range(0x20, 0x2C)


def ref_text(ref):
    return '%d.%d' % (ref >> 20, ref & 0xFFFFF)


def format_record(kind, payload, words):
    if kind == 0x20:
        return 'module#%d:sha=%s:len=%d' % (payload, struct.pack('<4Q', *words[:4]).hex(), words[4])
    if kind == 0x21:
        imports = ['h' if not w >> 63 else ref_text(w & MASK48) for w in words[1:]]
        return 'inst#%d:mod=%d:imports=%s' % (payload, words[0], ','.join(imports))
    if kind == 0x22:
        return 'enter:%s:caller=%s' % (ref_text(payload), 'none' if words[0] == 0xFFFFFFFF else words[0])
    if kind == 0x23:
        return 'callee:' + ref_text(payload)
    if kind == 0x24:
        return 'callee_host'
    if kind in (0x25, 0x28):
        offset, reason = words[0] & 0xFFFFFFFF, words[0] >> 32
        at = 'P' if offset == 0xFFFFFFFF else str(offset)
        name = (TRAP_NAMES.get(reason, 'T%d' % reason) if kind == 0x25 else REASON.get(reason, 'R%d' % reason))
        return '%s:%s:%s@%s:frames=%d' % ('trap' if kind == 0x25 else 'stop', ref_text(payload), name, at, words[1])
    if kind == 0x26:
        return 'land:%s:handler=%d:above=%d' % (ref_text(payload), words[0], words[1])
    if kind == 0x27:
        return 'unwind:%d' % payload
    if kind == 0x29:
        new = 'refused' if words[1] == (1 << 64) - 1 else str(words[1])
        return 'grow:%d:%d:%s' % (payload, words[0], new)
    if kind == 0x2A:
        return 'suspend:%d:frames=%d' % (payload, words[0])
    return 'resume:%d' % payload


def items_of(words):
    """The canonical items of a stream: Wasm records and the decisions between them."""
    items, run, i = [], '', 0
    words = list(words)
    if words and words[-1] == 0:
        words.pop()
    while i < len(words):
        w = words[i]
        if not is_record(w) and w >> 63 == 0:
            run += ''.join(str(b) for b in decisions_of(w))
            i += 1
            continue
        if w >> 62 == 3:       # a one word JavaScript entry: not Wasm
            i += 1
            continue
        kind, count, payload = header(w)
        rec = words[i + 1:i + 1 + count]
        i += 1 + count
        if kind not in WASM_KINDS:
            continue
        if run:
            items.append('b:' + run)
            run = ''
        items.append(format_record(kind, payload, rec))
    if run:
        items.append('b:' + run)
    return items


CHECK_ITEMS, CHECK_OVERFLOW, CHECK_MEASURE, CHECK_OVERFLOW_LARGE = 0, 1, 2, 3


class Scenario:
    def __init__(self, name, modules, steps, tape=(), items=None, check=CHECK_ITEMS, nimports=None):
        """steps: ('new', module index, [one binding per import]) and, each a call from the embedder,
        ('call', instance number, function index), ('calljs', ...) the same from a JavaScript
        function (the stream then names a JavaScript caller, which the model cannot, so the cctest
        reads every caller as none), ('callp', ...) WebAssembly.promising(export)(), ('callpjs', ...)
        the same from a JavaScript function (callers read as none, like calljs), and
        ('settle', k, 'value' or 'reject') for the k-th promise a host returned, then a microtask
        checkpoint. A binding is ('host',), ('wasm', instance number, function index),
        ('suspending',) WebAssembly.Suspending(a host function) or ('promising', instance number,
        function index) a host function that calls WebAssembly.promising(an export). A call also ends in
        a microtask checkpoint.
        tape: one list of actions per host call, in the order the calls begin: ('mem', a, b),
        ('reenter', instance, function, propagate), ('throw',), ('terminate',), ('suspend',) the host
        returns a pending promise, ('settle', k, mode) it settles one, ('checkpoint',) it runs
        microtasks. `items` are written by hand for what the model does not run; without them the
        model runs the scenario and writes them. `check` CHECK_OVERFLOW: the run ends in a stack overflow
        whose depth is the machine's, so the cctest checks the shape of the items and not the items.
        CHECK_OVERFLOW_LARGE: the same with frames so large that only a few fit.
        CHECK_MEASURE: the model runs it for its counts of instructions and decisions only; the cctest
        measures the cost of recording on it and compares the decisions. `nimports`: the imports of each
        module that the model does not run (by hand), which the model cannot count."""
        self.name, self.modules, self.steps, self.tape = name, list(modules), list(steps), list(tape)
        self.items = items
        self.by_hand = items is not None or check in (CHECK_OVERFLOW, CHECK_OVERFLOW_LARGE)
        self.nimports = nimports
        self.check = check
        self.stats = None


def run_scenario(sc):
    """Runs the scenario in the model. Returns the world."""
    w = World(fuel=10 ** 9, max_depth=10 ** 6)
    mods = [parse_module(b) for b in sc.modules]
    insts = []
    calls = [0]

    def host(w, inst, pc):
        n = calls[0]
        calls[0] += 1
        result = None
        for op in sc.tape[n] if n < len(sc.tape) else []:
            if op[0] == 'suspend':
                result = w.new_promise()
            elif op[0] == 'settle':
                w.settle(op[1], op[2])
            elif op[0] == 'checkpoint':
                w.drain()
            elif op[0] == 'mem':
                struct.pack_into('<I', inst.mem, 0, op[1])
                struct.pack_into('<I', inst.mem, 4, op[2])
            elif op[0] == 'reenter':
                try:
                    w.call_export(insts[op[1] - 1], op[2])
                except InFlight as e:
                    if e.kind == 'term' or op[3]:
                        raise
            elif op[0] == 'throw':
                raise InFlight('host')
            elif op[0] == 'terminate':
                w.fuel = -1
            else:
                raise ValueError(op)
        return result

    def binding(b):
        if b[0] == 'host':
            return ('host', host)
        if b[0] == 'suspending':
            return ('suspending', host)
        if b[0] == 'promising':
            return ('promising', insts[b[1] - 1], b[2])
        return ('wasm', insts[b[1] - 1], b[2])
    for step in sc.steps:
        if step[0] == 'new':
            insts.append(w.instantiate(mods[step[1]], [binding(b) for b in step[2]]))
        elif step[0] == 'settle':
            w.settle(step[1], step[2])
            if not drained(w):
                break
        else:
            try:
                if step[0] in ('callp', 'callpjs'):
                    w.call_promising(insts[step[1] - 1], step[2])
                else:
                    w.call_export(insts[step[1] - 1], step[2])
            except InFlight as e:
                if e.kind == 'term':
                    break
            if not drained(w):
                break
    return w


def drained(w):
    """Runs the microtasks. False when termination ended one, which ends the scenario."""
    try:
        w.drain()
    except InFlight as e:
        if e.kind == 'term':
            return False
        raise
    return True


def finish(sc):
    if sc.by_hand:
        sc.items = sc.items or []
        sc.stats = (0, 0, 0)
        return None
    w = run_scenario(sc)
    seq, status, notes = decode(w.st.final())
    assert status == 'ok' and seq == w.truth, (sc.name, status)
    sc.items = [] if sc.check == CHECK_MEASURE else items_of(w.st.final())
    sc.stats = (len(w.truth), w.st.decisions, w.st.records)
    return w


def module(nimports, bodies, table=(), ntags=2, start=None, memory_max=None):
    return build_module([('h', 'x%d' % i) for i in range(nimports)], [bytes(b.b) for b in bodies],
                        list(table), ntags, start, memory_max)


HOST = ('host',)


def calls(inst, *fns):
    return [('call', inst, f) for f in fns]


def hand_scenarios():
    out = []

    # if: taken without else, not taken without else, else branch, then branch
    m = module(0, [Asm().const(1).if_().end(), Asm().const(0).if_().end(),
                   Asm().const(0).if_().else_().end(), Asm().const(1).if_().else_().end()])
    out.append(Scenario('site_if', [m], [('new', 0, [])] + calls(1, 0, 1, 2, 3)))

    # br_if taken and not taken, to a block
    m = module(0, [Asm().block().const(1).br_if(0).end(), Asm().block().const(0).br_if(0).end()])
    out.append(Scenario('site_br_if', [m], [('new', 0, [])] + calls(1, 0, 1)))

    # br to a loop: a tick on every back edge; the host ends the run on its third call
    m = module(1, [Asm().loop().call(0).br(0).end()])
    out.append(Scenario('site_br_loop', [m], [('new', 0, [HOST])] + calls(1, 1),
                        [[], [], [('terminate',)]]))

    # A counted loop ends the run, called from a JavaScript function: the last decision of the loop
    # is a 0, and so is the return bit of the JavaScript function that follows it, so no value tells
    # the two apart. Only the number of decisions that the model has for the run does.
    m = module(0, [Asm().loop().lget(0).const(1).raw(0x6A).lset(0).lget(0).const(3).raw(0x49).br_if(0).end()])
    out.append(Scenario('site_loop_end_js', [m], [('new', 0, []), ('calljs', 1, 0)]))

    # br_table: no target but the default, one target, three targets; the default and a target
    def table_body(n, pick):
        a = Asm()
        for _ in range(n + 1):
            a.block()
        a.const(pick).br_table(list(range(n)), n)
        for _ in range(n + 1):
            a.end()
        return a
    m = module(0, [table_body(0, 9), table_body(1, 0), table_body(1, 5), table_body(3, 2), table_body(3, 7),
                   table_body(7, 6), table_body(8, 8)])
    out.append(Scenario('site_br_table', [m], [('new', 0, [])] + calls(1, 0, 1, 2, 3, 4, 5, 6)))

    # the return bit: after a direct call, an import call and an indirect call
    m = module(1, [Asm().call(2).call(2), Asm().call(0), Asm().const(1).call_indirect()],
               table=[0, 1, 2])
    out.append(Scenario('site_call_return', [m], [('new', 0, [HOST])] + calls(1, 1, 3)))

    # call_indirect names its callee: a host function, a function of the instance, an import of
    # another instance; and a trap that names none because the checks fail
    m_callee = module(0, [Asm().const(1).if_().end()])
    m = module(2, [Asm().const(0).call_indirect(), Asm().const(1).call_indirect(),
                   Asm().const(2).call_indirect(), Asm().const(3).call_indirect(),
                   Asm().const(40).call_indirect(), Asm().const(1).if_().end()],
               table=[0, 1, 7, 2])
    out.append(Scenario('site_call_indirect', [m_callee, m],
                        [('new', 0, []), ('new', 1, [HOST, ('wasm', 1, 0)])] + calls(2, 2, 3, 4, 5, 6)))

    # tail calls: a function, a function of the table, a host function and an import of another instance;
    # the frame a host entered is replaced, so wasm_enter comes again
    m = module(2, [Asm().return_call(4), Asm().const(1).if_().end(), Asm().return_call(0),
                   Asm().return_call(1), Asm().const(0).return_call_indirect(), Asm().const(1).return_call_indirect()],
               table=[1, 4])
    m_callee = module(0, [Asm().const(1).if_().end()])
    out.append(Scenario('site_tail_calls', [m_callee, m],
                        [('new', 0, []), ('new', 1, [HOST, ('wasm', 1, 0)])] + calls(2, 2, 4, 5, 6, 7)))

    # a tail call loop that a host call ends, entered from a Wasm frame
    f0 = Asm().call(0).return_call(2)
    f1 = Asm().return_call(1)
    f2 = Asm().return_call(1)
    m = module(1, [f0, f1, f2, Asm().call(1)])
    out.append(Scenario('site_tail_loop', [m], [('new', 0, [HOST])] + calls(1, 4),
                        [[], [], [('terminate',)]]))

    # termination at a prologue, and at the header of a loop that is entered by falling into it (the
    # back edge is site_br_loop): the host asks for it and the next stack check ends the run there
    m = module(1, [Asm().call(0).call(2), Asm()])
    out.append(Scenario('site_term_prologue', [m], [('new', 0, [HOST])] + calls(1, 1), [[('terminate',)]]))
    m = module(1, [Asm().call(0).loop().end()])
    out.append(Scenario('site_term_loop_entry', [m], [('new', 0, [HOST])] + calls(1, 1), [[('terminate',)]]))

    # try_table: a host exception caught by catch_all in the caller
    inner = Asm().call(0)
    outer = Asm().try_table([('catch_all', 0)]).call(1).end().const(1).if_().end()
    m = module(1, [inner, outer])
    out.append(Scenario('site_try_table_host_throw', [m], [('new', 0, [HOST])] + calls(1, 2, 2),
                        [[('throw',)], []]))

    # try_table clauses: the second of three, the first, none then the outer catch_all, none and uncaught
    a = Asm().try_table([('catch', 1, 0), ('catch', 0, 0), ('catch_all', 0)]).throw(0).end()
    b = Asm().try_table([('catch', 1, 0), ('catch', 0, 0), ('catch_all', 0)]).throw(1).end()
    c = Asm().try_table([('catch_all', 0)]).try_table([('catch', 1, 0)]).throw(0).end().end()
    d = Asm().try_table([('catch', 1, 0)]).throw(0).end()
    e = Asm().call(3).const(1).if_().end()
    m = module(0, [a, b, c, d, e])
    out.append(Scenario('site_try_table_clauses', [m], [('new', 0, [])] + calls(1, 0, 1, 2, 3)))

    # an exception unwinding three frames of one run, and a host in the middle of two runs
    m = module(1, [Asm().throw(0), Asm().call(1), Asm().call(2), Asm().call(0)])
    out.append(Scenario('site_throw_unwind', [m], [('new', 0, [HOST])] + calls(1, 3, 4),
                        [[('reenter', 1, 2, True)], []]))

    # traps, and what the trap reports of the stack
    div = Asm().const(7).const(0).raw(0x6E).raw(0x1A)
    rem = Asm().const(7).const(0).raw(0x70).raw(0x1A)
    oob = Asm().const(0x1FFFF).load().raw(0x1A)
    toob = Asm().const(100).call_indirect()
    m = module(0, [Asm().raw(0x00), div, rem, oob, toob, Asm().call(0), Asm().call(5)], table=[0, 1])
    out.append(Scenario('site_traps', [m], [('new', 0, [])] + calls(1, 0, 1, 2, 3, 4, 6)))

    # a host that enters Wasm again in its first call, and in its second call
    m = module(1, [Asm().call(0), Asm().call(1).call(1), Asm().const(1).if_().end()])
    out.append(Scenario('site_host_reentry', [m], [('new', 0, [HOST])] + calls(1, 2, 2),
                        [[('reenter', 1, 3, False)], [], [], [('reenter', 1, 3, False)]]))

    # a host that throws in its second call and in its first call, under a try_table with catch_all
    m = module(1, [Asm().call(0).call(0), Asm().try_table([('catch_all', 0)]).call(1).end()])
    out.append(Scenario('site_host_throw', [m], [('new', 0, [HOST])] + calls(1, 2, 2),
                        [[], [('throw',)], [('throw',)]]))

    # instances between calls: the module bytes are written once; and an import of another instance
    callee = module(0, [Asm().const(1).if_().end()])
    caller = module(1, [Asm().call(0).call(0)])
    out.append(Scenario('site_instances', [callee, caller],
                        [('new', 0, []), ('new', 1, [('wasm', 1, 0)])] + calls(2, 1) +
                        [('new', 0, [])] + calls(3, 0) + calls(2, 1)))

    # 600 imports continue the wasm_instance record
    callee = module(0, [Asm().const(1).if_().end()])
    imps = [HOST] * 600
    imps[599] = ('wasm', 1, 0)
    imps[300] = ('wasm', 1, 0)
    caller = module(600, [Asm().call(7).call(599).call(300)])
    out.append(Scenario('site_many_imports', [callee, caller], [('new', 0, []), ('new', 1, imps)] + calls(2, 600)))
    return out


class Mod2:
    """A module with the types, locals and opcodes that wasmmod.build_module has not, for what the model
    cannot run. Function i exports as f<i>, the memory as mem; the funcref table has table_size entries
    and `elem` fills it from index 0. `offsets[i]` is the module offset of function i's first instruction."""

    def __init__(self, table_size=1, memory=(1, None, False)):
        """memory: (pages, maximum or None, shared)."""
        self.types, self.funcs, self.tags, self.elem = [], [], [], []
        self.imports = []       # type index of each import, named h.x<i>; they come first in the index space
        self.table_size = table_size
        self.memory = memory
        self.offsets = []

    def import_func(self, type_index):
        self.imports.append(type_index)
        return len(self.imports) - 1

    def type(self, params=b'', results=b''):
        """Each of params and results is one byte per value type."""
        self.types.append(bytes([0x60]) + uleb(len(params)) + params + uleb(len(results)) + results)
        return len(self.types) - 1

    def func(self, type_index, body, locals_vector=b'\x00'):
        """Returns the function's index, imports included."""
        self.funcs.append((type_index, locals_vector, bytes(body)))
        return len(self.imports) + len(self.funcs) - 1

    def build(self):
        sec = section(1, vec(self.types))
        if self.imports:
            sec += section(2, vec([name('h') + name('x%d' % i) + bytes([0]) + uleb(t)
                                   for i, t in enumerate(self.imports)]))
        sec += section(3, vec([uleb(t) for t, _, _ in self.funcs]))
        sec += section(4, vec([bytes([0x70, 0]) + uleb(self.table_size)]))
        pages, maximum, shared = self.memory
        limits = bytes([0]) + uleb(pages) if maximum is None else bytes([3 if shared else 1]) + uleb(pages) + uleb(maximum)
        sec += section(5, vec([limits]))
        if self.tags:
            sec += section(13, vec([bytes([0]) + uleb(t) for t in self.tags]))
        sec += section(7, vec([name('f%d' % i) + bytes([0]) + uleb(len(self.imports) + i)
                               for i in range(len(self.funcs))] + [name('mem') + bytes([2, 0])]))
        if self.elem:
            sec += section(9, vec([bytes([0, 0x41, 0, 0x0B]) + vec([uleb(x) for x in self.elem])]))
        prefix = b'\0asm\1\0\0\0' + sec
        codes = [(loc, loc + body + b'\x0b') for _, loc, body in self.funcs]
        entries = [uleb(len(code)) + code for _, code in codes]
        content = uleb(len(entries)) + b''.join(entries)
        at = len(prefix) + 1 + len(uleb(len(content))) + len(uleb(len(entries)))
        self.offsets = []
        for (loc, code), entry in zip(codes, entries):
            self.offsets.append(at + len(uleb(len(code))) + len(loc))
            at += len(entry)
        return prefix + section(10, content)


def registered(raw, imports=0):
    """The items that creating the module's first instance writes; `imports` host functions."""
    return ['module#1:sha=%s:len=%d' % (hashlib.sha256(raw).hexdigest(), len(raw)),
            'inst#1:mod=1:imports=' + ','.join(['h'] * imports)]


I32, ANYREF = 0x7F, 0x6E


def hand_built_scenarios():
    """Scenarios of instructions that the model does not run. Their items are derived by hand from the contract."""
    out = []

    # Legacy exceptions: every clause shape, a delegate and a rethrow.
    m = Mod2()
    t0 = m.type()
    m.tags = [t0, t0]
    try_catch0 = bytes([0x06, 0x40, 0x08, 0, 0x07, 0, 0x0B])
    try_all = bytes([0x06, 0x40, 0x08, 0, 0x19, 0x0B])
    try_second = bytes([0x06, 0x40, 0x08, 1, 0x07, 0, 0x19, 0x0B])
    try_none = bytes([0x06, 0x40, 0x08, 1, 0x07, 0, 0x0B])
    # delegate 0: the inner try hands the exception to the try that holds it.
    delegating = bytes([0x06, 0x40]) + bytes([0x06, 0x40, 0x08, 0, 0x18, 0]) + bytes([0x19, 0x0B])
    # an exception rethrown out of a catch goes to the outer try.
    rethrowing = bytes([0x06, 0x40]) + bytes([0x06, 0x40, 0x08, 0, 0x07, 0, 0x09, 0, 0x0B]) + bytes([0x19, 0x0B])
    for body in (try_catch0, try_all, try_second, try_none, delegating, rethrowing):
        m.func(t0, body)
    raw = m.build()
    o = m.offsets
    inner = 2   # the inner try follows the outer try opcode and its block type
    items = registered(raw) + [
        'enter:1.0:caller=none', 'b:1', 'land:1.0:handler=%d:above=0' % o[0], 'b:0',
        'enter:1.1:caller=none', 'b:1', 'land:1.1:handler=%d:above=0' % o[1], 'b:0',
        'enter:1.2:caller=none', 'b:1', 'land:1.2:handler=%d:above=0' % o[2], 'b:01',
        'enter:1.3:caller=none', 'b:1', 'land:1.3:handler=%d:above=0' % o[3], 'b:1', 'unwind:1',
        'enter:1.4:caller=none', 'b:1', 'land:1.4:handler=%d:above=0' % (o[4] + inner), 'b:0',
        'enter:1.5:caller=none', 'b:1', 'land:1.5:handler=%d:above=0' % (o[5] + inner), 'b:0',
        'land:1.5:handler=%d:above=0' % o[5], 'b:0']
    out.append(Scenario('hand_legacy_exceptions', [raw], [('new', 0, [])] + calls(1, 0, 1, 2, 3, 4, 5), items=items))

    # call_ref and return_call_ref name their callee; a null-checked branch on table.get is decided by the data.
    m = Mod2()
    t0 = m.type()
    m.func(t0, bytes([0xD2, 2, 0x14, 0]))
    m.func(t0, bytes([0xD2, 2, 0x15, 0]))
    m.func(t0, bytes([0x41, 1, 0x04, 0x40, 0x0B]))
    raw = m.build()
    items = registered(raw) + [
        'enter:1.0:caller=none', 'b:1', 'callee:1.2', 'b:110',
        'enter:1.1:caller=none', 'b:1', 'callee:1.2', 'enter:1.2:caller=none', 'b:11']
    out.append(Scenario('hand_call_ref', [raw], [('new', 0, [])] + calls(1, 0, 1), items=items))

    m = Mod2(table_size=2)
    t0 = m.type()
    m.elem = [4]
    non_null = bytes([0x41, 0, 0x25, 0])
    null = bytes([0x41, 1, 0x25, 0])
    m.func(t0, bytes([0x02, 0x40]) + non_null + bytes([0xD5, 0, 0x1A, 0x0B]))
    m.func(t0, bytes([0x02, 0x40]) + null + bytes([0xD5, 0, 0x1A, 0x0B]))
    m.func(t0, bytes([0x02, 0x64, 0x70]) + non_null + bytes([0xD6, 0, 0xD2, 4, 0x0B, 0x1A]))
    m.func(t0, bytes([0x02, 0x64, 0x70]) + null + bytes([0xD6, 0, 0xD2, 4, 0x0B, 0x1A]))
    m.func(t0, bytes([0x41, 1, 0x04, 0x40, 0x0B]))
    raw = m.build()
    items = registered(raw) + [
        'enter:1.0:caller=none', 'b:10', 'enter:1.1:caller=none', 'b:11',
        'enter:1.2:caller=none', 'b:11', 'enter:1.3:caller=none', 'b:10']
    out.append(Scenario('hand_br_on_null', [raw], [('new', 0, [])] + calls(1, 0, 1, 2, 3), items=items))

    # br_on_cast and br_on_cast_fail from anyref to (ref i31), with a taken and a not taken branch each;
    # the entry calls the cast function, so a return bit follows its bits.
    m = Mod2()
    t0 = m.type()
    t1 = m.type(bytes([ANYREF]))
    cast = bytes([0x02, 0x64, 0x6C, 0x20, 0, 0xFB, 0x18, 1, 0, 0x6E, 0x6C, 0x1A, 0x41, 0, 0xFB, 0x1C, 0x0B, 0x1A])
    m.func(t1, cast)
    m.func(t0, bytes([0x41, 5, 0xFB, 0x1C, 0x10, 0]))
    m.func(t0, bytes([0xD0, 0x6E, 0x10, 0]))
    fail = bytes([0x02, 0x6E, 0x20, 0, 0xFB, 0x19, 1, 0, 0x6E, 0x6C, 0x0B, 0x1A])
    m.func(t1, fail)
    m.func(t0, bytes([0x41, 5, 0xFB, 0x1C, 0x10, 3]))
    m.func(t0, bytes([0xD0, 0x6E, 0x10, 3]))
    raw = m.build()
    items = registered(raw) + [
        'enter:1.1:caller=none', 'b:1110', 'enter:1.2:caller=none', 'b:1100',
        'enter:1.4:caller=none', 'b:1100', 'enter:1.5:caller=none', 'b:1110']
    out.append(Scenario('hand_br_on_cast', [raw], [('new', 0, [])] + calls(1, 1, 2, 4, 5), items=items))

    # Blocks that take and give two values: br_if, if, br_table and a call that returns two values.
    m = Mod2()
    t0 = m.type()
    t1 = m.type(b'', bytes([I32, I32]))
    t2 = m.type(bytes([I32, I32]), bytes([I32, I32]))
    two = bytes([0x41, 1, 0x41, 2])
    tail = bytes([0x1A, 0x1A, 0x41, 3, 0x41, 4, 0x0B, 0x1A, 0x1A])
    m.func(t0, bytes([0x02, t1]) + two + bytes([0x41, 1, 0x0D, 0]) + tail)
    m.func(t0, bytes([0x02, t1]) + two + bytes([0x41, 0, 0x0D, 0]) + tail)
    m.func(t0, bytes([0x41, 7, 0x41, 8, 0x41, 1, 0x04, t2, 0x05, 0x0B, 0x1A, 0x1A]))
    m.func(t0, bytes([0x41, 7, 0x41, 8, 0x41, 0, 0x04, t2, 0x05, 0x0B, 0x1A, 0x1A]))
    m.func(t0, bytes([0x02, t1]) + two + bytes([0x41, 0, 0x0E, 1, 0, 0, 0x0B, 0x1A, 0x1A]))
    m.func(t0, bytes([0x02, t1]) + two + bytes([0x41, 5, 0x0E, 1, 0, 0, 0x0B, 0x1A, 0x1A]))
    m.func(t0, bytes([0x10, 7, 0x1A, 0x1A]))
    m.func(t1, bytes([0x41, 3, 0x41, 4]))
    raw = m.build()
    items = registered(raw) + [
        'enter:1.0:caller=none', 'b:11', 'enter:1.1:caller=none', 'b:10',
        'enter:1.2:caller=none', 'b:11', 'enter:1.3:caller=none', 'b:10',
        'enter:1.4:caller=none', 'b:10', 'enter:1.5:caller=none', 'b:11',
        'enter:1.6:caller=none', 'b:110']
    out.append(Scenario('hand_multi_value', [raw], [('new', 0, [])] + calls(1, 0, 1, 2, 3, 4, 5, 6), items=items))

    # A legacy exception through nested tries. Each landing is named by the try that the throwing instruction
    # sits in (the innermost one whose body, not its handler, holds it). A delegate lands too: the landing names
    # the delegating try, and the one symbol that follows is the target try's (its width from the target's clauses,
    # its value the clause taken); a delegate to the caller has no target try, so no symbol follows, and the frame
    # is removed by the next unwind. A rethrow in a catch body lands in the try around it.
    m = Mod2()
    t0 = m.type()
    m.tags = [t0, t0]
    TRY, CATCH, THROW, RETHROW, DELEGATE, CATCH_ALL, END, EMPTY = 0x06, 0x07, 0x08, 0x09, 0x18, 0x19, 0x0B, 0x40
    # try (try (try throw 0 delegate 1) catch 1 end) catch 0 end: the delegate skips the middle try, so the
    # landing names the innermost try and its symbol is the outer try's clause 0.
    skipping = bytes([TRY, EMPTY, TRY, EMPTY, TRY, EMPTY, THROW, 0, DELEGATE, 1, CATCH, 1, END, CATCH, 0, END])
    # try (try (try throw 0 catch 0 rethrow 0 end) catch 1 end) catch_all end: the rethrow misses the
    # middle try's only clause, which rethrows it into the outer try.
    rethrowing = bytes([TRY, EMPTY, TRY, EMPTY, TRY, EMPTY, THROW, 0, CATCH, 0, RETHROW, 0, END,
                        CATCH, 1, 0x01, END, CATCH_ALL, END])
    # try throw 0 delegate 0: the exception is forwarded to the caller of the function: the landing names the
    # try, no symbol follows, and the unwind that comes next removes the frame.
    to_caller = bytes([TRY, EMPTY, THROW, 0, DELEGATE, 0])
    for body in (skipping, rethrowing, to_caller):
        m.func(t0, body)
    raw = m.build()
    o = m.offsets
    items = registered(raw) + [
        'enter:1.0:caller=none', 'b:1', 'land:1.0:handler=%d:above=0' % (o[0] + 4), 'b:0',
        'enter:1.1:caller=none', 'b:1', 'land:1.1:handler=%d:above=0' % (o[1] + 4), 'b:0',
        'land:1.1:handler=%d:above=0' % (o[1] + 2), 'b:1', 'land:1.1:handler=%d:above=0' % o[1], 'b:0',
        'enter:1.2:caller=none', 'b:1', 'land:1.2:handler=%d:above=0' % o[2], 'unwind:1']
    out.append(Scenario('hand_legacy_nest', [raw], [('new', 0, [])] + calls(1, 0, 1, 2), items=items))

    # Values of every width that stay live across a call_indirect to a Wasm function and to a host function:
    # the code that names the callee must give every register back. A value that comes back changed ends in
    # `unreachable`, which is a trap record the expected items do not have.
    F64, F32, V128, I64 = 0x7C, 0x7D, 0x7B, 0x7E
    m = Mod2(table_size=2)
    t0 = m.type()
    host = m.import_func(t0)
    m.elem = [1, host]
    v128_a, v128_b = bytes(range(1, 17)), bytes(0xF0 - i for i in range(16))
    def f64(x):
        return bytes([0x44]) + struct.pack('<d', x)

    def f32(x):
        return bytes([0x43]) + struct.pack('<f', x)

    def v128(x):
        return bytes([0xFD, 0x0C]) + x

    def i64(x):
        return bytes([0x42]) + sleb(x)
    callee = (f64(100.0) + f64(3.0) + bytes([0xA0, DROP]) + f32(1.0) + f32(2.0) + bytes([0x92, DROP]) +
              i64(5) + i64(6) + bytes([0x7C, DROP]) + v128(v128_a) + v128(v128_b) + bytes([0xFD, 0xAE, 0x01, DROP]))
    m.func(t0, callee)
    values = [(F64, f64(1.5), 0x61), (F64, f64(-2.25e10), 0x61), (F32, f32(3.5), 0x5B), (F32, f32(-7.125), 0x5B),
              (V128, v128(v128_a), None), (V128, v128(v128_b), None),
              (I64, i64(0x0123456789ABCDEF), 0x51), (I64, i64(-1), 0x51), (I64, i64(-2 ** 63), 0x51)]
    locals_vector = vec([uleb(2) + bytes([F64]), uleb(2) + bytes([F32]), uleb(2) + bytes([V128]),
                         uleb(3) + bytes([I64])])
    for index in (0, 1):
        body = b''
        for i, (_, const, _) in enumerate(values):
            body += const + bytes([0x21, i])
        for i in range(len(values)):
            body += bytes([0x20, i])
        body += bytes([0x41, index, 0x11, t0, 0])
        for i in reversed(range(len(values))):
            _, _, eq = values[i]
            compare = bytes([eq]) if eq else bytes([0xFD, 0x23, 0xFD, 0x63])
            body += bytes([0x20, i]) + compare + bytes([0x45, 0x04, 0x40, 0x00, 0x0B])
        m.func(t0, body, locals_vector)
    raw = m.build()
    zeros = '0' * (1 + len(values))     # the call's return bit and one bit for each check
    items = registered(raw, 1) + [
        'enter:1.2:caller=none', 'b:1', 'callee:1.1', 'b:1' + zeros,
        'enter:1.3:caller=none', 'b:1', 'callee_host', 'b:' + zeros]
    out.append(Scenario('hand_live_values_across_calls', [raw], [('new', 0, [HOST])] + calls(1, 2, 3),
                        items=items, nimports=[1]))

    # memory.grow that the maximum refuses: the record says so, and the code goes on.
    m = Mod2(memory=(1, 2, False))
    t0 = m.type()
    m.func(t0, bytes([0x41, 1, 0x40, 0, DROP]) * 2)
    raw = m.build()
    items = registered(raw) + ['enter:1.0:caller=none', 'b:1', 'grow:0:1:2', 'grow:0:2:refused']
    out.append(Scenario('hand_memory_grow_refused', [raw], [('new', 0, [])] + calls(1, 0), items=items))

    # memory.atomic.wait32 that never gets its wake-up: termination ends the wait. Here the host asks for it
    # before the wait, which the wait notices when it starts; the cctest also ends a blocked wait from
    # another thread and compares with these same items. The stop is at the wait instruction.
    m = Mod2(memory=(1, 1, True))
    t0 = m.type()
    m.import_func(t0)
    m.func(t0, bytes([0x10, 0, 0x41, 0, 0x41, 0, 0x42, 0x7F, 0xFE, 0x01, 0x02, 0x00, DROP]))
    raw = m.build()
    items = registered(raw, 1) + [
        'enter:1.1:caller=none', 'b:10', 'stop:1.1:term@%d:frames=1' % (m.offsets[0] + 8), 'unwind:1']
    out.append(Scenario('hand_atomic_wait_terminated', [raw], [('new', 0, [HOST])] + calls(1, 1),
                        [[('terminate',)]], items=items, nimports=[1]))

    # A recursion whose frames are so large that a few fill the stack: the stop is in a prologue.
    m = Mod2()
    t0 = m.type()
    m.func(t0, bytes([0x10, 0]), vec([uleb(20000) + bytes([I64])]))
    out.append(Scenario('site_big_frames', [m.build()], [('new', 0, []), ('call', 1, 0)], items=[],
                        check=CHECK_OVERFLOW_LARGE))
    return out


def model_scenarios():
    """Scenarios the model runs that stress widths: br_table of thousands of targets, every width of a
    br_table symbol across word boundaries, and every width of a landing symbol."""
    out = []

    def wide(n, pick):
        return Asm().block().const(pick).br_table([0] * n, 0).end()
    picks = [(4095, 0), (4095, 4094), (4095, 4095), (4095, 99999), (4096, 0), (4096, 4095), (4096, 4096),
             (3000, 2999), (3000, 1500)]
    m = module(0, [wide(n, p) for n, p in picks])
    out.append(Scenario('site_br_table_wide', [m], [('new', 0, [])] + calls(1, *range(len(picks)))))

    # A loop of 150 br_tables whose index grows by `step`: every symbol width from 1 to 16 bits meets
    # every offset in a 62 bit word, and so does the loop's own bit.
    iterations = 150
    bodies = []
    for width in range(1, 17):
        n = 1 if width == 1 else 1 << (width - 1)
        step = max(1, 2 * n // iterations)
        bodies.append(Asm().loop().block().lget(0).const(step).raw(0x6C).br_table([0] * n, 0).end()
                      .lget(0).const(1).raw(0x6A).lset(0).lget(0).const(iterations).raw(0x49).br_if(0).end())
    m = module(0, bodies)
    out.append(Scenario('site_word_boundaries', [m], [('new', 0, [])] + calls(1, *range(len(bodies)))))

    # Landing symbols of 1 to 4 bits: k clauses, the last of them catch_all; and k clauses none of which match.
    bodies = []
    for k in range(1, 10):
        bodies.append(Asm().try_table([('catch', 1, 0)] * (k - 1) + [('catch_all', 0)]).throw(0).end())
    for k in (1, 3, 4, 7, 8, 9):
        bodies.append(Asm().try_table([('catch', 1, 0)] * k).throw(0).end())
    m = module(0, bodies)
    out.append(Scenario('site_landing_widths', [m], [('new', 0, [])] + calls(1, *range(len(bodies)))))

    out += reference_scenarios()

    # A loop for the cctest to time, with the model's counts of what it executed.
    work = Asm().const(1).if_().end()
    spin = (Asm().loop().lget(0).const(1).raw(0x6A).lset(0).lget(0).const(1).raw(0x71).if_().end().call(0)
            .lget(0).const(20000).raw(0x49).br_if(0).end())
    m = module(0, [work, spin])
    out.append(Scenario('site_overhead', [m], [('new', 0, []), ('call', 1, 1)], check=CHECK_MEASURE))

    # Stack overflow: the depth is the machine's, so the cctest checks the shape of the stream.
    m = module(0, [Asm().call(0)])
    out.append(Scenario('site_stack_overflow', [m], [('new', 0, []), ('call', 1, 0)], check=CHECK_OVERFLOW))
    # The same with a loop in every frame, which Liftoff gives a stack check of its own at the loop header.
    # The frame is allocated before the prologue check, so the loop check stands at the same stack pointer
    # as the prologue check of the same frame and never fails first: the overflow is still a stop in the
    # prologue of the frame that does not fit.
    m = module(0, [Asm().loop().call(0).end()])
    out.append(Scenario('site_stack_overflow_loop', [m], [('new', 0, []), ('call', 1, 0)], check=CHECK_OVERFLOW))
    return out


DROP = 0x1A
SUSP, HOST_IMPORT = ('suspending',), ('host',)


def promising(inst, fi):
    return ('promising', inst, fi)


def tail_host_scenarios():
    """A tail call to a host function removes the caller's frame, and the host function that
    stands in its place is no Wasm frame: the frames that a trap counts are the same whether that
    host function or the embedder entered the function that traps."""
    out = []
    trap = Asm().raw(0x00)

    # The frame a host entered tail-calls a host function, which enters a function that traps.
    m = module(1, [Asm().return_call(0), trap])
    steps = [('new', 0, [HOST])]
    tape = [[('reenter', 1, 2, True)]]
    out.append(Scenario('site_tail_host_reenter', [m], steps + calls(1, 1), tape))
    # The same, called from a JavaScript function: the callers are JavaScript offsets.
    out.append(Scenario('site_tail_host_reenter_js', [m], steps + [('calljs', 1, 1)], tape))
    # The same through a table entry, which names the host callee.
    m = module(1, [Asm().const(0).return_call_indirect(), trap], table=[0])
    out.append(Scenario('site_tail_host_indirect_reenter', [m], steps + calls(1, 1), tape))
    # A Wasm frame stands below: A calls B, B tail-calls the host function, which enters K and
    # takes the trap. K sees two Wasm frames, A and itself; the host function then returns to A.
    m = module(1, [Asm().call(2), Asm().return_call(0), trap])
    out.append(Scenario('site_tail_host_under_wasm', [m], steps + calls(1, 1), [[('reenter', 1, 3, False)]]))
    return out


def jspi_scenarios():
    """JSPI: what a reader must do with wasm_suspend and wasm_resume. A stack that runs
    WebAssembly.promising(export) holds only Wasm frames, the first of them entered by a host; it
    suspends at a suspending import and resumes from a microtask, with anything on the stack below
    (a host that runs microtasks), or by rejection."""
    out = []
    S1 = [('suspend',)]

    # One stack suspends and resumes; a settled promise, and one that is not a promise at all.
    m = module(1, [Asm().call(0)])
    steps = [('new', 0, [SUSP]), ('callp', 1, 1)]
    out.append(Scenario('jspi_basic', [m], steps + [('settle', 0, 'value')], [S1]))
    out.append(Scenario('jspi_not_a_promise', [m], steps, [[]]))
    # Three frames on the stack when it suspends.
    m = module(1, [Asm().call(2), Asm().call(3), Asm().call(0)])
    out.append(Scenario('jspi_frames', [m], steps + [('settle', 0, 'value')], [S1]))

    # A Wasm function calls a promising export: the new stack suspends and the caller goes on.
    m1 = module(1, [Asm().call(0)])
    m2 = module(1, [Asm().call(0).const(1).if_().end()])
    out.append(Scenario('jspi_from_wasm', [m1, m2], [
        ('new', 0, [SUSP]), ('new', 1, [promising(1, 1)]), ('call', 2, 1), ('settle', 0, 'value')], [S1]))

    # Two stacks, the second started by the first, suspend in that order and resume the other way.
    m1 = module(1, [Asm().call(2), Asm().call(0)])
    m2 = module(2, [Asm().call(3), Asm().call(0).call(1)])
    out.append(Scenario('jspi_out_of_order', [m1, m2], [
        ('new', 0, [SUSP]), ('new', 1, [promising(1, 1), SUSP]), ('callp', 2, 2),
        ('settle', 1, 'value'), ('settle', 0, 'value')], [S1, S1]))

    # A stack that has resumed starts another, which suspends below it.
    m2 = module(2, [Asm().call(1).call(0)])
    out.append(Scenario('jspi_started_after_resume', [m1, m2], [
        ('new', 0, [SUSP]), ('new', 1, [promising(1, 1), SUSP]), ('callp', 2, 2),
        ('settle', 0, 'value'), ('settle', 1, 'value')], [S1, S1]))

    # Rejection: caught by a try_table in the resumed frame, and not caught.
    m = module(1, [Asm().try_table([('catch_all', 0)]).call(0).end().const(1).if_().end(), Asm().call(0)])
    out.append(Scenario('jspi_reject', [m], [
        ('new', 0, [SUSP]), ('callp', 1, 1), ('callp', 1, 2), ('settle', 0, 'reject'), ('settle', 1, 'reject')],
        [S1, S1]))

    # A tail call before the suspension: the frame that suspends was begun by a wasm_enter.
    m = module(1, [Asm().return_call(2), Asm().call(0)])
    out.append(Scenario('jspi_tail_before_suspend', [m], steps + [('settle', 0, 'value')], [S1]))
    # A tail call to the suspending import itself: the stack holds no Wasm frame when it suspends.
    m = module(1, [Asm().return_call(0)])
    out.append(Scenario('jspi_tail_to_suspending', [m], steps + [('settle', 0, 'value')], [S1]))

    # A suspending import on the central stack is refused, before its function runs: a host
    # function that a JSPI stack called enters a function that calls the suspending import.
    m = module(2, [Asm().call(0), Asm().call(1)])
    out.append(Scenario('jspi_refused', [m], [('new', 0, [HOST_IMPORT, SUSP]), ('callp', 1, 2)],
                        [[('reenter', 1, 3, True)]]))

    # A host function that runs microtasks resumes the stack on top of the Wasm frame that
    # called it, and the stack's frames count with that frame; a trap after the resumption.
    for label, tail in (('jspi_resume_under_wasm', Asm().call(0)),
                        ('jspi_resume_under_wasm_trap', Asm().call(0).raw(0x00))):
        m = module(2, [tail, Asm().call(1)])
        out.append(Scenario(label, [m], [('new', 0, [SUSP, HOST_IMPORT]), ('callp', 1, 2), ('call', 1, 3)],
                            [S1, [('settle', 0, 'value'), ('checkpoint',)]]))

    # Termination crosses the stack switch, which the unwinder walks across when JavaScript cannot catch
    # the exception: in a stack that WebAssembly.promising started, and in one a microtask resumed. The
    # stop counts the frames of the stack, and the unwind removes them; nothing rejects a promise.
    m = module(1, [Asm().call(0).call(2), Asm()])
    out.append(Scenario('jspi_terminate_start', [m], [('new', 0, [HOST_IMPORT]), ('callp', 1, 1)],
                        [[('terminate',)]]))
    m = module(2, [Asm().call(0).call(1).call(3), Asm()])
    out.append(Scenario('jspi_terminate_resumed', [m], [
        ('new', 0, [SUSP, HOST_IMPORT]), ('callp', 1, 2), ('settle', 0, 'value')], [S1, [('terminate',)]]))

    # JavaScript runs Wasm while the stack is suspended, and the stack resumes after it: the
    # function that JavaScript calls enters on the central stack, whose frames are not the stack's.
    m = module(1, [Asm().call(0), Asm()])
    out.append(Scenario('jspi_js_between', [m], [
        ('new', 0, [SUSP]), ('callpjs', 1, 1), ('calljs', 1, 2), ('settle', 0, 'value')], [S1]))
    return out


def reference_scenarios():
    """What the model runs of reference instructions, and of branches that name a label no block holds.
    Every br_on_* appends one decision however V8 decides it, and a loop that is left only by a
    counter would never end if a static br_on_* appended none."""
    out = []

    # br_table with an index whose top bit is set, or that is all ones: no target, so the default.
    picks = [(0, -2 ** 31), (0, -1), (1, -2 ** 31), (1, -1), (3, -2 ** 31), (3, -1), (3, 0x7FFFFFFF), (3, 3)]
    m = module(0, [Asm().block().const(v).br_table([0] * n, 0).end() for n, v in picks])
    out.append(Scenario('site_br_table_extreme_index', [m], [('new', 0, [])] + calls(1, *range(len(picks)))))

    # br_if and br_table to the label of the function itself, taken and not taken.
    m = module(0, [Asm().const(1).br_if(0), Asm().const(0).br_if(0), Asm().const(0).br_table([], 0),
                   Asm().const(1).br_table([0, 0], 0), Asm().const(7).br_table([0, 0], 0),
                   Asm().block().const(1).br_if(1).end(), Asm().block().const(0).br_table([1], 1).end()])
    out.append(Scenario('site_function_label', [m], [('new', 0, [])] + calls(1, *range(7))))

    # The reference branches, each decided by the data at run time.
    def casts(local_is_i31):
        bodies = []
        for flags in (1, 3):
            for to in (H_I31, H_STRUCT, H_NONE, H_EQ):
                for fail in (False, True):
                    a = Asm()
                    if local_is_i31:
                        a.const(5).ref_i31().lset(5)
                    a.block(BT_EQREF).lget(5)
                    if fail:
                        a.br_on_cast_fail(0, flags, H_EQ, to)
                    else:
                        a.br_on_cast(0, flags, H_EQ, to).raw(DROP).ref_null(H_EQ)
                    a.end().raw(DROP)
                    bodies.append(a)
        return bodies
    bodies = [Asm().block().lget(4).br_on_null(0).raw(DROP).end(),
              Asm().ref_func(0).lset(4).block().lget(4).br_on_null(0).raw(DROP).end(),
              Asm().ref_func(0).lset(4).block(BT_REF_FUNC0).lget(4).br_on_non_null(0).ref_func(0).end().raw(DROP),
              Asm().block(BT_REF_FUNC0).lget(4).br_on_non_null(0).ref_func(0).end().raw(DROP)]
    bodies += casts(True) + casts(False)
    m = module(0, bodies)
    out.append(Scenario('site_ref_branches', [m], [('new', 0, [])] + calls(1, *range(len(bodies)))))

    # The reference branches that V8 decides while it compiles: the type of the operand says the answer.
    v = 7
    bodies = [
        Asm().block(BT_EQREF).const(v).ref_i31().br_on_cast(0, 1, H_EQ, H_STRUCT).end().raw(DROP),
        Asm().block(BT_REF_I31).const(v).ref_i31().br_on_cast(0, 0, H_I31, H_I31).raw(DROP)
        .const(v).ref_i31().end().raw(DROP),
        Asm().block(BT_REF_I31).const(v).ref_i31().br_on_cast(0, 1, H_EQ, H_I31).raw(DROP)
        .const(v).ref_i31().end().raw(DROP),
        Asm().block(BT_EQREF).const(v).ref_i31().br_on_cast_fail(0, 1, H_EQ, H_STRUCT).raw(DROP)
        .ref_null(H_EQ).end().raw(DROP),
        Asm().block(BT_EQREF).const(v).ref_i31().br_on_cast_fail(0, 1, H_EQ, H_I31).end().raw(DROP),
        Asm().block(BT_REF_FUNC0).ref_func(0).br_on_non_null(0).ref_func(0).end().raw(DROP),
        Asm().block().ref_func(0).br_on_null(0).raw(DROP).end()]
    for flags in (1, 3):
        bodies.append(Asm().block(BT_EQREF).ref_null(H_NONE).br_on_cast(0, flags, H_EQ, H_I31).raw(DROP)
                      .ref_null(H_EQ).end().raw(DROP))
        bodies.append(Asm().block(BT_EQREF).ref_null(H_NONE).br_on_cast_fail(0, flags, H_EQ, H_I31).raw(DROP)
                      .ref_null(H_EQ).end().raw(DROP))
    m = module(0, bodies)
    out.append(Scenario('site_ref_static_branches', [m], [('new', 0, [])] + calls(1, *range(len(bodies)))))

    # A loop whose back edge is a br_on_* that V8 decides while it compiles, left by a counter.
    def static_loop(kind, n):
        a = Asm().const(n).lset(3).block()

        def count_down():
            return a.lget(3).const(1).raw(0x6B).lset(3).lget(3).raw(0x45).br_if(1)
        if kind == 0:
            a.ref_func(0).loop(BT_LOOP_FUNC).raw(DROP)
            count_down()
            a.ref_func(0).br_on_non_null(0)
        elif kind == 1:
            a.const(v).ref_i31().loop(BT_LOOP_I31).raw(DROP)
            count_down()
            a.const(v).ref_i31().br_on_cast(0, 0, H_I31, H_I31).raw(DROP)
        else:
            a.ref_null(H_EQ).loop(BT_LOOP_EQ).raw(DROP)
            count_down()
            a.const(v).ref_i31().br_on_cast_fail(0, 1, H_EQ, H_STRUCT).raw(DROP)
        return a.end().end()
    bodies = [static_loop(k, n) for k in range(3) for n in (2, 5)]
    m = module(0, bodies)
    out.append(Scenario('site_ref_static_loops', [m], [('new', 0, [])] + calls(1, *range(len(bodies)))))

    # call_ref and return_call_ref: a function, a host import and null (a trap).
    m = module(1, [Asm().const(1).if_().end(),
                   Asm().ref_func(1).call_ref(0), Asm().ref_func(0).call_ref(0), Asm().lget(4).call_ref(0),
                   Asm().ref_func(1).return_call_ref(0), Asm().ref_func(0).return_call_ref(0),
                   Asm().lget(4).return_call_ref(0), Asm().ref_func(2).lset(4).lget(4).call_ref(0)])
    out.append(Scenario('site_call_ref', [m], [('new', 0, [HOST])] + calls(1, *range(2, 9))))

    # An import that is a function of another instance, called through call_indirect, call_ref and
    # their tail forms. The callee module is instantiated twice and the caller imports the second
    # instance, so that the stream must name instance 2 (not the caller's 3, and not the first copy of
    # the same module).
    m_callee = module(0, [Asm().const(1).if_().end()])
    m = module(1, [Asm().const(0).call_indirect(), Asm().ref_func(0).call_ref(0),
                   Asm().const(0).return_call_indirect(), Asm().ref_func(0).return_call_ref(0)],
               table=[0])
    out.append(Scenario('site_callee_other_instance', [m_callee, m],
                        [('new', 0, []), ('new', 0, []), ('new', 1, [('wasm', 2, 0)])] + calls(3, 1, 2, 3, 4)))

    # catch_ref and catch_all_ref keep the exception, throw_ref throws it again; null is a trap.
    def keep(clauses, throw_tag):
        return (Asm().block(BT_EXNREF).try_table(clauses).throw(throw_tag).end().ref_null(H_EXN).end().lset(6))
    bodies = [keep([('catch_ref', 0, 0)], 0).lget(6).throw_ref(),
              keep([('catch_ref', 1, 0), ('catch_all_ref', 0)], 0).lget(6).throw_ref(),
              Asm().block().try_table([('catch_all', 0)]).raw(0x02, 0x40).end()   # placeholder removed below
              ]
    bodies[2] = (Asm().block().try_table([('catch_all', 0)]).block(BT_EXNREF).try_table([('catch_all_ref', 0)])
                 .throw(1).end().ref_null(H_EXN).end().lset(6).lget(6).throw_ref().end().end())
    bodies += [Asm().lget(6).throw_ref(),
               keep([('catch_ref', 1, 0)], 0).lget(6).throw_ref(),
               Asm().block(BT_EXNREF).try_table([('catch_ref', 0, 0)]).end().ref_null(H_EXN).end().raw(DROP)]
    m = module(0, bodies)
    out.append(Scenario('site_catch_ref_throw_ref', [m], [('new', 0, [])] + calls(1, *range(len(bodies)))))

    # A start function whose import enters an instance made before it, while the new instance is still
    # being made; the same function then runs as an export.
    callee = module(0, [Asm().const(1).if_().end()])
    starter = module(1, [Asm().call(0)], start=1)
    out.append(Scenario('site_start_reenters', [callee, starter],
                        [('new', 0, []), ('new', 1, [HOST]), ('call', 2, 1)],
                        [[('reenter', 1, 0, False)], []]))
    return out


FUZZ_SEEDS = range(0, 200)
FUZZ_WORLDS = 24


def fuzz_scenario(seed):
    """One random world of fuzz.py as a scenario, or None when it stops (overflow, termination)
    or is too long for a test. Hosts are native: no JavaScript frame stands below a re-entry."""
    log = []
    w, mods, targets, hrng, h_throw, h_reenter = fuzz.make_world(seed, 6000, log=log, host_is_native=True)
    w.max_depth = 200
    # make_world instantiates module 1 first; the scenario does so too
    steps = [('new', 1, [HOST, HOST]), ('new', 0, [HOST, HOST, ('wasm', 1, 2)])]
    module_bytes = [mods[0].bytes, mods[1].bytes]
    for k in range(4):
        if k == 2 and hrng.random() < .5:
            i3 = w.instantiate(mods[1], [('host', h_throw), ('host', h_reenter)])
            targets.extend((i3, i3.mod.nimports + j) for j in range(len(i3.mod.funcs)))
            steps.append(('new', 1, [HOST, HOST]))
        tgt = hrng.choice(targets)
        steps.append(('call', tgt[0].no, tgt[1]))
        try:
            w.call_export(tgt[0], tgt[1])
        except InFlight as e:
            return None if e.kind in ('term', 'overflow') else _again(seed, module_bytes, steps, log, w, True)
    return _again(seed, module_bytes, steps, log, w, False)


def _again(seed, module_bytes, steps, log, w, threw):
    if any(is_record(x) and header(x)[0] == 0x28 for x in w.st.final()) or not 25 <= len(w.truth) <= 6000:
        return None
    sc = Scenario('fuzz_%d' % seed, module_bytes, steps, log)
    w2 = finish(sc)
    # The tape replays what the logging run did.
    assert w2.st.final() == w.st.final(), seed
    return sc


def all_scenarios():
    hand = hand_scenarios() + model_scenarios() + hand_built_scenarios() + tail_host_scenarios() + jspi_scenarios()
    for sc in hand:
        finish(sc)
    fuzzed = []
    for seed in FUZZ_SEEDS:
        sc = fuzz_scenario(seed)
        if sc is not None:
            fuzzed.append(sc)
        if len(fuzzed) == FUZZ_WORLDS:
            break
    return hand, fuzzed


# --- the sha-256 vectors -------------------------------------------------------------------

SHA_LENGTHS = [0, 1, 3, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 1000, 4097]


def sha_message(n):
    return bytes((i * 7 + 3) & 0xFF for i in range(n))


# --- the C++ header --------------------------------------------------------------------------

def segments(data, least=64):
    """`data` as [(bytes, repeat)]: a run of at least `least` equal bytes is one segment repeated."""
    out, plain, i = [], bytearray(), 0
    while i < len(data):
        j = i
        while j < len(data) and data[j] == data[i]:
            j += 1
        if j - i >= least:
            if plain:
                out.append((bytes(plain), 1))
                plain = bytearray()
            out.append((bytes([data[i]]), j - i))
        else:
            plain += data[i:j]
        i = j
    if plain:
        out.append((bytes(plain), 1))
    return out or [(b'\0', 0)]


def cstr(s):
    return '"' + s.replace('\\', '\\\\').replace('"', '\\"') + '"'


def render():
    hand, fuzzed = all_scenarios()
    out = []
    out.append('''// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Generated by tools/wasm-flow/golden.py. Do not edit: run it again.
// Each scenario is what the Wasm flow model ran, with the Wasm records and
// decisions that the model wrote. The item text is described in golden.py.

#ifndef V8_TEST_CCTEST_TEST_REB_WASM_FLOW_DATA_H_
#define V8_TEST_CCTEST_TEST_REB_WASM_FLOW_DATA_H_

#include <cstddef>
#include <cstdint>

namespace v8::internal::reb_wasm_flow_data {

// Module bytes are segments: |size| bytes, written |repeat| times (a long br_table repeats one byte).
struct Segment {
  const uint8_t* bytes;
  size_t size;
  size_t repeat;
};
struct Module {
  const Segment* segments;
  size_t segment_count;
  int imports;
};
// kNew: a = module, b = first import in the scenario's import list, c = count.
// kCall: a = instance number, b = function index. kCallPromising: the same through
// WebAssembly.promising. kSettle: a = the k-th promise that a host returned, b = 0 resolve or 1
// reject, then a microtask checkpoint. kCallJs: kCall from a JavaScript function.
// kCallPromisingJs: kCallPromising from a JavaScript function.
struct Step {
  int kind;
  int a;
  int b;
  int c;
};
// Imports: kind 0 host, 1 a function of an instance (a = instance, b = function index), 2 a host
// function wrapped in WebAssembly.Suspending, 3 an export wrapped in WebAssembly.promising (a, b as 1).
struct Import {
  int kind;
  int a;
  int b;
};
// Host actions of one host call: kind 0 mem (a, b stored at 0 and 4), 1 reenter (a = instance, b = function, c = propagate),
// 2 throw, 3 terminate, 4 return a pending promise, 5 settle the a-th promise (b = 0 resolve, 1 reject), 6 run microtasks.
struct Action {
  int kind;
  uint32_t a;
  uint32_t b;
  int c;
};
struct HostCall {
  const Action* actions;
  size_t count;
};
struct Scenario {
  const char* name;
  const Module* modules;
  size_t module_count;
  const Step* steps;
  size_t step_count;
  const Import* imports;
  const HostCall* tape;
  size_t tape_count;
  const char* const* items;
  size_t item_count;
  int check;  // 0: the items are the stream; 1: a stack overflow, whose depth is the machine's; 2: measure;
              // 3: a stack overflow with frames so large that few fit
  uint64_t instructions;  // what the reference interpreter executed, for check 2
  uint64_t decisions;     // and the decisions it wrote
};
struct ShaVector {
  size_t length;
  const char* hex;
};

constexpr int kNew = 0;
constexpr int kCall = 1;
constexpr int kCallPromising = 2;
constexpr int kSettle = 3;
constexpr int kCallJs = 4;
constexpr int kCallPromisingJs = 5;
constexpr int kCheckItems = 0;
constexpr int kCheckOverflow = 1;
constexpr int kCheckMeasure = 2;
constexpr int kCheckOverflowLarge = 3;
''')

    def array(ctype, name, values, per_line=16, fmt='0x%02x'):
        text = ', '.join(fmt % v for v in values)
        lines = []
        row = []
        for v in values:
            row.append(fmt % v)
            if len(row) == per_line:
                lines.append('    ' + ', '.join(row) + ',')
                row = []
        if row:
            lines.append('    ' + ', '.join(row) + ',')
        del text
        return 'const %s %s[] = {\n%s\n};\n' % (ctype, name, '\n'.join(lines) if lines else '    0')

    out.append('// SHA-256 of sha_message(length), where byte i is (7 * i + 3) mod 256.\n')
    out.append('const ShaVector kShaVectors[] = {\n%s\n};\n' % '\n'.join(
        '    {%d, %s},' % (n, cstr(hashlib.sha256(sha_message(n)).hexdigest())) for n in SHA_LENGTHS))

    names = []
    for sc in hand + fuzzed:
        n = sc.name
        names.append(n)
        mods = []
        for i, b in enumerate(sc.modules):
            segs = segments(b)
            for j, (data, repeat) in enumerate(segs):
                out.append(array('uint8_t', 'k%s_m%d_%d' % (n, i, j), list(data)))
            out.append('const Segment k%s_m%d[] = {\n%s\n};\n' % (n, i, '\n'.join(
                '    {k%s_m%d_%d, %d, %d},' % (n, i, j, len(data), repeat) for j, (data, repeat) in enumerate(segs))))
            count = sc.nimports[i] if sc.nimports else (0 if sc.by_hand else parse_module(b).nimports)
            mods.append('    {k%s_m%d, %d, %d},' % (n, i, len(segs), count))
        out.append('const Module k%s_modules[] = {\n%s\n};\n' % (n, '\n'.join(mods)))
        imports, steps = [], []
        for st in sc.steps:
            if st[0] == 'new':
                steps.append('    {kNew, %d, %d, %d},' % (st[1], len(imports), len(st[2])))
                for b in st[2]:
                    imports.append({'host': (0, 0, 0), 'suspending': (2, 0, 0)}.get(b[0]) or
                                   ((1 if b[0] == 'wasm' else 3), b[1], b[2]))
            elif st[0] == 'settle':
                steps.append('    {kSettle, %d, %d, 0},' % (st[1], 1 if st[2] == 'reject' else 0))
            else:
                kind = {'call': 'kCall', 'callp': 'kCallPromising', 'calljs': 'kCallJs',
                        'callpjs': 'kCallPromisingJs'}[st[0]]
                steps.append('    {%s, %d, %d, 0},' % (kind, st[1], st[2]))
        out.append('const Step k%s_steps[] = {\n%s\n};\n' % (n, '\n'.join(steps)))
        out.append('const Import k%s_imports[] = {\n%s\n};\n' % (n, '\n'.join(
            '    {%d, %d, %d},' % i for i in imports) if imports else '    {0, 0, 0},'))
        tape = []
        for i, call in enumerate(sc.tape):
            acts = []
            for op in call:
                if op[0] == 'mem':
                    acts.append('{0, %du, %du, 0}' % (op[1], op[2]))
                elif op[0] == 'reenter':
                    acts.append('{1, %du, %du, %d}' % (op[1], op[2], int(op[3])))
                elif op[0] == 'throw':
                    acts.append('{2, 0u, 0u, 0}')
                elif op[0] == 'suspend':
                    acts.append('{4, 0u, 0u, 0}')
                elif op[0] == 'settle':
                    acts.append('{5, %du, %du, 0}' % (op[1], 1 if op[2] == 'reject' else 0))
                elif op[0] == 'checkpoint':
                    acts.append('{6, 0u, 0u, 0}')
                else:
                    acts.append('{3, 0u, 0u, 0}')
            if acts:
                out.append('const Action k%s_a%d[] = {%s};\n' % (n, i, ', '.join(acts)))
                tape.append('    {k%s_a%d, %d},' % (n, i, len(acts)))
            else:
                tape.append('    {nullptr, 0},')
        out.append('const HostCall k%s_tape[] = {\n%s\n};\n' % (n, '\n'.join(tape) if tape else '    {nullptr, 0},'))
        out.append('const char* const k%s_items[] = {\n%s\n};\n' % (
            n, '\n'.join('    %s,' % cstr(i) for i in sc.items)))
    out.append('const Scenario kScenarios[] = {\n%s\n};\n' % '\n'.join(
        '    {"%s", k%s_modules, %d, k%s_steps, %d, k%s_imports, k%s_tape, %d, k%s_items, %d, %d, %du, %du},' % (
            sc.name, sc.name, len(sc.modules), sc.name, len(sc.steps), sc.name, sc.name, len(sc.tape), sc.name,
            len(sc.items), sc.check, sc.stats[0], sc.stats[1]) for sc in hand + fuzzed))
    out.append('constexpr size_t kScenarioCount = %d;\n' % len(hand + fuzzed))
    out.append('constexpr size_t kHandScenarioCount = %d;\n' % len(hand))
    out.append('\n}  // namespace v8::internal::reb_wasm_flow_data\n\n#endif  // V8_TEST_CCTEST_TEST_REB_WASM_FLOW_DATA_H_\n')
    return ''.join(out)


def patch_copy(patch_text, path='test/cctest/wasm/test-reb-wasm-flow-data.h'):
    """The text of `path` as a patch adds it, or None."""
    m = re.search(r'^diff --git a/%s b/%s\n(?:.*\n)*?@@ -0,0 \+1,(\d+) @@\n((?:\+.*\n|\\.*\n)*)' % (
        re.escape(path), re.escape(path)), patch_text, re.M)
    if not m:
        return None
    return ''.join(line[1:] + '\n' for line in m.group(2).split('\n') if line.startswith('+'))


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--check', help='a patch whose copy of the header must equal the generated one')
    ap.add_argument('--stats', action='store_true')
    args = ap.parse_args(argv)
    text = render()
    if args.stats:
        hand, fuzzed = all_scenarios()
        for sc in hand + fuzzed:
            print('%-28s instr=%-5d decisions=%-4d records=%-4d items=%d' % ((sc.name,) + sc.stats + (len(sc.items),)))
        return 0
    if args.check:
        copy = patch_copy(open(args.check).read())
        if copy is None:
            print('golden: the patch does not add the header')
            return 1
        if copy != text:
            print('golden: the header in the patch differs from golden.py output')
            return 1
        print('golden: the header in the patch is what golden.py writes (%d bytes)' % len(text))
        return 0
    sys.stdout.write(text)
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
