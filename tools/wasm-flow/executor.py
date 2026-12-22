"""Runs real Wasm module bytes with values and writes the stream the V8 hooks write.

The executor is the truth the decoder is checked against: it records every
instruction it executes in `World.truth`. Its comments name the hook that does
the same job in the V8 patch (liftoff-compiler.cc unless a file is named).
"""
# ruff: noqa: F403, F405  (opcode and record-kind constants are star-imported on purpose)
import hashlib
import struct
import threading

from stream import *
from wasmmod import *

PROLOGUE = 0xFFFFFFFF      # module offset of a function's prologue
NO_CALLER = 0xFFFFFFFF     # wasm_enter: the caller is not JavaScript
REASON_TERMINATION, REASON_OVERFLOW = 1, 2
TRAP_OOB, TRAP_UNREACHABLE, TRAP_DIV0, TRAP_TABLE_OOB, TRAP_NULL, TRAP_REM0 = 2, 1, 6, 4, 5, 7
TRAP_NULL_DEREF, TRAP_RETHROW_NULL = 8, 9

# Ablation switches used by cases.py to show that each element is needed.
ABL = set()


class InFlight(Exception):
    """An exception in flight. `kind`: trap, overflow, term, wasm or host.

    trap and overflow are not catchable by Wasm; term is catchable by nobody;
    wasm and host are. `n` counts the Wasm frames of the current unbroken run
    that the search has removed so far.
    """

    def __init__(s, kind, tag=None):
        s.kind, s.tag, s.n = kind, tag, 0


class Instance:
    def __init__(s, no, mod, bind):
        s.no, s.mod, s.bind = no, mod, bind
        s.mem = bytearray(65536)
        s.table = list(mod.table)


class Stack:
    """A machine stack the model runs Wasm on: the central stack, or a stack that JSPI made for
    WebAssembly.promising(export). A JSPI stack runs in a thread of its own so that it can stop in
    the middle of a call and go on later; exactly one thread runs at a time and each hands the
    turn over by releasing a semaphore, so the order of everything is fixed."""

    def __init__(s, central=False):
        s.central = central
        s.frames = 0                    # Wasm frames standing on this stack now
        s.sem = threading.Semaphore(0)  # released to give this stack the turn
        s.wait = None                   # released when this stack suspends or ends
        s.mode = 'value'                # how it was resumed: with a value or by rejection
        s.number = None                 # in the stream, from its first suspension or resumption
        s.done, s.error, s.crash = False, None, None


class Promise:
    """What a suspending import returned: a promise that a later step settles."""

    def __init__(s):
        s.stack = None                  # the stack that is waiting for it


class World:
    def __init__(s, fuel=10 ** 9, max_depth=40):
        s.st = Stream()
        s.truth = []
        s.enters = []       # (instance, function index, caller word) of every wasm_enter written
        s.hits = {}         # clause kind -> landings that took a clause of that kind, for the fuzzer's coverage
        s.fuel, s.max_depth, s.depth = fuel, max_depth, 0
        s.insts = []
        s.module_numbers = {}
        s.mark = 0          # words before this are registrations
        s.central = Stack(True)
        s.cur = s.central   # the stack that runs now
        s.jobs = []         # microtasks: (stack, 'value' or 'reject') to resume, oldest first
        s.pending = []      # promises that suspending imports returned, in order
        s.stacks = 0        # JSPI stacks numbered so far

    # -- registration: module bytes once per stream, instances with imports
    def instantiate(s, mod, bind):
        """bind[i]: ('host', fn) or ('wasm', instance, function index)."""
        assert len(bind) == mod.nimports
        digest = hashlib.sha256(mod.bytes).digest()
        if digest not in s.module_numbers:
            blob = s.st.blob(BLOB_WASM_MODULE_BYTES, mod.bytes)
            s.module_numbers[digest] = len(s.module_numbers) + 1
            s.st.record(KIND_WASM_MODULE, s.module_numbers[digest],
                        list(struct.unpack('<4Q', digest)) + [len(mod.bytes), blob])
        inst = Instance(len(s.insts) + 1, mod, bind)
        s.insts.append(inst)
        imports = [1 << 63 | funcref(b[1].no, b[2]) if b[0] == 'wasm' else 0 for b in bind]
        for i in range(0, max(1, len(imports)), 254):
            s.st.record(KIND_WASM_INSTANCE, inst.no, [s.module_numbers[digest]] + imports[i:i + 254])
        s.mark = len(s.st.words)
        if mod.start is not None:       # the start function runs once the instance is registered
            run_function(s, inst, mod.start, True, None)
        return inst

    def call_export(s, inst, fi, caller=None):
        """JavaScript or a host calls an export. `caller` is its bytecode offset, or None. A call
        from JavaScript runs on the central stack, whichever stack its caller stood on."""
        prev, s.cur = s.cur, s.central
        try:
            run_function(s, inst, fi, True, caller)
        finally:
            s.cur = prev

    # -- JSPI (suspend and resume are the hooks in suspend_stack and resume_jspi_stack)
    def stack_number(s, stack):
        if stack.number is None:
            s.stacks += 1
            stack.number = s.stacks
        return stack.number

    def _run_stack(s, stack, go):
        """Gives `stack` the turn until it suspends or ends."""
        prev = s.cur
        stack.wait = threading.Semaphore(0)
        s.cur = stack
        go()
        stack.wait.acquire()
        s.cur = prev
        if stack.crash is not None:
            raise stack.crash
        if stack.done and stack.error is not None and stack.error.kind == 'term':
            # Termination is catchable by nobody: the unwinder walks across the stack switch (it
            # takes the promise wrapper's handler only for an exception JavaScript can catch), so
            # the exception goes on in whatever resumed or started the stack. Its Wasm frames
            # there, if any, form a run of their own.
            stack.error = None
            raise InFlight('term')

    def call_promising(s, inst, fi, caller=None):
        """WebAssembly.promising(export)(): the export runs on a new stack until it suspends or
        ends. A failure rejects the promise it returns and goes no further."""
        stack = Stack()

        def body():
            try:
                run_function(s, inst, fi, True, caller)
            except InFlight as e:
                stack.error = e
            except BaseException as e:      # a bug in the model: say so in the caller
                stack.crash = e
            stack.done = True
            stack.wait.release()
        thread = threading.Thread(target=body, daemon=True)
        s._run_stack(stack, thread.start)

    def new_promise(s):
        p = Promise()
        s.pending.append(p)
        return p

    def suspend(s, stack, promise):
        """A suspending import returned `promise`, or a value (None). The stack stops here and
        the rest of the world goes on from where the stack was entered or last resumed."""
        s.rec(KIND_WASM_SUSPEND, s.stack_number(stack), stack.frames)
        s.depth -= stack.frames
        if promise is None:
            s.jobs.append((stack, 'value'))     # PromiseResolve(value): already settled
        else:
            promise.stack = stack
        stack.wait.release()
        stack.sem.acquire()
        if stack.mode == 'reject':
            raise InFlight('host')

    def settle(s, k, mode):
        """A host resolves ('value') or rejects ('reject') the k-th promise; the stack that waits
        for it resumes at the next microtask checkpoint."""
        s.jobs.append((s.pending[k].stack, mode))

    def drain(s):
        """A microtask checkpoint."""
        while s.jobs:
            stack, mode = s.jobs.pop(0)
            s.rec(KIND_WASM_RESUME, s.stack_number(stack))
            s.depth += stack.frames
            stack.mode = mode
            s._run_stack(stack, stack.sem.release)

    def rec(s, kind, payload, *words):
        s.st.record(kind, payload, words)


def signed(v):
    return v - (1 << 32) if v >= 1 << 31 else v


def frames(w):
    return 0 if 'depth' in ABL else w.depth


def stack_check(w, inst, fi, off):
    """The stack guard: termination arrives here (Runtime_WasmStackGuard)."""
    w.fuel -= 1
    if w.fuel < 0:
        w.rec(KIND_WASM_STOP, funcref(inst.no, fi), off | REASON_TERMINATION << 32, frames(w))
        raise InFlight('term')


def run_function(w, inst, fi, host_flag, caller):
    """One Wasm frame. A tail call replaces it, so the loop stands for the frame."""
    while True:
        f = inst.mod.funcs[fi - inst.mod.nimports]
        ref = funcref(inst.no, fi)
        if host_flag:    # prologue pre-check: the caller's frame is not a Wasm frame
            word = NO_CALLER if caller is None else caller
            w.rec(KIND_WASM_ENTER, ref, word)
            w.enters.append((inst.no, fi, word))
        w.depth += 1
        on = w.cur
        on.frames += 1
        if 'tick_entry' not in ABL:
            w.st.bit(1)  # prologue decision, before the stack check
        tail_host = None
        try:
            if w.depth > w.max_depth:   # Runtime_ThrowWasmStackOverflow / WasmStackGuard
                w.rec(KIND_WASM_STOP, ref, PROLOGUE | REASON_OVERFLOW << 32, frames(w))
                raise InFlight('overflow')
            stack_check(w, inst, fi, PROLOGUE)
            nxt = exec_body(w, inst, fi, f)
            if nxt is not None and nxt[0] == 'host':
                tail_host = nxt
        except InFlight as e:
            e.n += 1
            if host_flag:       # the run ends at the frame JavaScript called
                w.rec(KIND_WASM_UNWIND, 0 if 'unwind_n' in ABL else e.n)
                e.n = 0
            raise
        finally:
            w.depth -= 1
            on.frames -= 1
        if nxt is None:
            return
        if tail_host:           # the frame is gone before the host function runs
            tail_host[1](w, tail_host[2], tail_host[3])
            return
        inst, fi = nxt


def host_function(b):
    """What an import binding runs. ('host', fn) is a JavaScript function that fn stands for;
    ('suspending', fn) is WebAssembly.Suspending(that function); ('promising', instance, function
    index) is a host function that calls WebAssembly.promising(an export). It cannot be the
    promising function itself: V8 links an imported exported function as a direct Wasm call, which
    stays on the caller's stack and starts none of its own."""
    if b[0] == 'host':
        return b[1]
    if b[0] == 'suspending':
        return lambda w, inst, pc: suspending_call(w, b[1], inst, pc)
    return lambda w, inst, pc: w.call_promising(b[1], b[2])


def suspending_call(w, fn, inst, pc):
    """The wrapper of a suspending import: refuses to suspend when the caller stands on the
    central stack (JavaScript frames may lie between), before the function runs; else runs it
    and suspends the stack, whatever it returned (PromiseResolve and PerformPromiseThen)."""
    stack = w.cur
    if stack.central:
        raise InFlight('host')          # a SuspendError
    promise = fn(w, inst, pc)
    w.suspend(stack, promise)


def deliver_in_frame(w, inst, fi, f, site, e):
    """Wasm exceptions reaching a call site: Isolate::UnwindAndFindHandler lands in
    the innermost try_table around `site`; its code tests the clauses."""
    st = w.st
    if e.kind in ('wasm', 'host'):
        for t in enclosing_tries(f, site):
            st.record(KIND_WASM_LAND, funcref(inst.no, fi), [t.start, 0 if 'unwind_n' in ABL else e.n])
            held = e
            e = InFlight(held.kind, held.tag)       # what a catch_ref clause keeps is not the one in flight
            k = None
            for i, c in enumerate(t.clauses):
                if clause_is_catch_all(c[0]) or (e.kind == 'wasm' and e.tag == (inst.no, c[1])):
                    k = i
                    break
            st.bits(k if k is not None else len(t.clauses), landing_width(len(t.clauses)))
            if k is not None:
                tgt, cc = label_pc(f.ctl_at[t.start], t.clauses[k][2])
                if cc.kind == 'loop':       # Liftoff Loop: the stack check follows the label
                    stack_check(w, inst, fi, cc.start)
                w.hits[t.clauses[k][0]] = w.hits.get(t.clauses[k][0], 0) + 1
                pushed = [('exn', e)] if clause_pushes_exnref(t.clauses[k][0]) else []
                return tgt, cc, pushed
            site = t.start      # no clause matched: rethrown into the next try
    raise e


def cast_ok(value, heap_type, nullable):
    """Whether a reference passes a cast to `heap_type`. The model's values are null, a function,
    an i31 and an exception, so a few lines say it all (V8's lattice is never needed to read the
    stream: the decision is one bit whatever decided it)."""
    if value is None:
        return nullable
    if value[0] == 'i':
        return heap_type in (H_ANY, H_EQ, H_I31)
    if value[0] == 'f':
        return heap_type == H_FUNC
    return heap_type == H_EXN


def exec_body(w, inst, fi, f):
    """Returns None, or the tail-call target: (inst, fi) or ('host', fn, inst, pc)."""
    st = w.st
    mem = inst.mem
    L = [0, 0, 0, 0, None, None, None, 0]    # i32 locals, (ref null 0), eqref, exnref
    stk = []
    heights = {}        # construct offset -> operand stack height below its parameters
    pc = f.first
    ref = funcref(inst.no, fi)

    def trap(reason, at):
        w.rec(KIND_WASM_TRAP, ref, at | reason << 32, frames(w))
        return InFlight('trap')

    def import_call(callee, tail, indirect, pc):
        """A call to an import. Returns a tail target or None."""
        b = inst.bind[callee]
        if b[0] == 'wasm':
            if indirect:
                w.rec(KIND_WASM_CALLEE, funcref(b[1].no, b[2]))
            if tail:
                return (b[1], b[2])
            run_function(w, b[1], b[2], False, pc)
        else:
            fn = host_function(b)
            if indirect:
                w.rec(KIND_WASM_CALLEE_HOST, 0)
            if tail:
                return ('host', fn, inst, pc)
            fn(w, inst, pc)
        if 'sep' not in ABL:
            st.bit(0)   # return bit: after a call returns
        return None

    def branch(d, at, loop_bit=False):
        """A branch that is taken: the values it carries move to the construct's height, then
        the stack check of a loop head. Returns the next pc, or RET when the function returns."""
        tgt, cc = label_pc(f.ctl_at[at], d)
        if loop_bit and cc.kind == 'loop' and 'tick_br' not in ABL:
            st.bit(1)       # the back edge of an unconditional loop
        if tgt == RET:
            return RET
        k = cc.params if cc.kind == 'loop' else cc.results
        vals = stk[len(stk) - k:] if k else []
        del stk[heights[cc.start]:]
        stk.extend(vals)
        if cc.kind == 'loop':
            stack_check(w, inst, fi, cc.start)
        return tgt

    while True:
        op = f.ops[pc]
        c = op.code
        w.truth.append((inst.no, fi, pc))
        cur = pc
        try:
            if c == UNREACHABLE:
                raise trap(TRAP_UNREACHABLE, pc)
            if c in (BLOCK, LOOP, TRY_TABLE):
                ctl = op.a
                heights[cur] = len(stk) - ctl.params
                pc = op.next
                if c == LOOP:
                    stack_check(w, inst, fi, cur)
                continue
            if c == NOP:
                pc = op.next
                continue
            if c == IF:
                cond = stk.pop()
                heights[cur] = len(stk)
                st.bit(1 if cond else 0)
                pc = op.next if cond else if_false_pc(op.a)
                continue
            if c == ELSE:
                pc = f.ctl_at[pc][-1].end + 1
                continue
            if c == END:
                if is_func_end(f, pc):
                    return None
                pc = op.next
                continue
            if c in (BR, BR_IF, BR_TABLE):
                if c == BR_IF:
                    cond = stk.pop()
                    st.bit(1 if cond else 0)    # taken or not
                    if not cond:
                        pc = op.next
                        continue
                    d = op.a
                elif c == BR_TABLE:
                    v = stk.pop()
                    n = len(op.a)
                    idx = v if v < n else n
                    d = op.a[idx] if idx < n else op.b
                    st.bits(idx, (n.bit_length() if 'bt1' in ABL else table_width(n)))
                else:
                    d = op.a
                pc = branch(d, pc, loop_bit=(c == BR))
                if pc == RET:
                    return None
                continue
            if c in (BR_ON_NULL, BR_ON_NON_NULL, BR_ON_CAST, BR_ON_CAST_FAIL):
                # One decision for each of these, taken or not, whether V8 settled it while it
                # compiled or settles it at run time: 1 when the branch is taken.
                value = stk[-1]
                if c == BR_ON_NULL:
                    taken = value is None
                elif c == BR_ON_NON_NULL:
                    taken = value is not None
                else:
                    flags, _, to = op.b
                    ok = cast_ok(value, to, bool(flags & 2))
                    taken = ok if c == BR_ON_CAST else not ok
                st.bit(1 if taken else 0)
                if c == BR_ON_NULL and taken:
                    stk.pop()           # the null is not carried
                elif c == BR_ON_NON_NULL and not taken:
                    stk.pop()           # the null is dropped
                if taken:
                    pc = branch(op.a, pc)
                    if pc == RET:
                        return None
                else:
                    pc = op.next
                continue
            if c == RETURN:
                return None
            if c in (CALL, RETURN_CALL, CALL_INDIRECT, RETURN_CALL_INDIRECT, CALL_REF, RETURN_CALL_REF):
                tail = c in (RETURN_CALL, RETURN_CALL_INDIRECT, RETURN_CALL_REF)
                indirect = c in (CALL_INDIRECT, RETURN_CALL_INDIRECT, CALL_REF, RETURN_CALL_REF)
                if c in (CALL_REF, RETURN_CALL_REF):
                    target = stk.pop()
                    if target is None:
                        raise trap(TRAP_NULL_DEREF, pc)
                    callee = target[2]      # a function of this instance, an import included
                elif indirect:
                    idx = stk.pop()
                    if idx >= len(inst.table):
                        raise trap(TRAP_TABLE_OOB, pc)
                    callee = inst.table[idx]
                    if callee is None:
                        raise trap(TRAP_NULL, pc)
                else:
                    callee = op.a
                if callee < inst.mod.nimports:
                    r = import_call(callee, tail, indirect, pc)
                    if r is not None:
                        return r
                else:
                    if indirect:
                        w.rec(KIND_WASM_CALLEE, funcref(inst.no, callee))
                    if tail:
                        return (inst, callee)
                    run_function(w, inst, callee, False, pc)
                    if 'sep' not in ABL:
                        st.bit(0)
                pc = op.next
                continue
            if c == THROW:
                raise InFlight('wasm', (inst.no, op.a))
            if c == THROW_REF:
                value = stk.pop()
                if value is None:
                    raise trap(TRAP_RETHROW_NULL, pc)
                raise InFlight(value[1].kind, value[1].tag)
            if c == I32_CONST:
                stk.append(op.a & 0xFFFFFFFF)
            elif c == REF_NULL:
                stk.append(None)
            elif c == REF_FUNC:
                stk.append(('f', inst.no, op.a))
            elif c == REF_I31:
                stk.append(('i', stk.pop() & 0x7FFFFFFF))
            elif c == REF_IS_NULL:
                stk.append(1 if stk.pop() is None else 0)
            elif c == 0x20:
                stk.append(L[op.a])
            elif c == 0x21:
                L[op.a] = stk.pop()
            elif c == 0x22:
                L[op.a] = stk[-1]
            elif c == 0x1A:
                stk.pop()
            elif c == 0x1B:
                cnd = stk.pop()
                b2 = stk.pop()
                a2 = stk.pop()
                stk.append(a2 if cnd else b2)
            elif c == 0x28:
                a = stk.pop() + op.a
                if a + 4 > len(mem):
                    raise trap(TRAP_OOB, pc)
                stk.append(struct.unpack_from('<I', mem, a)[0])
            elif c == 0x36:
                v = stk.pop()
                a = stk.pop() + op.a
                if a + 4 > len(mem):
                    raise trap(TRAP_OOB, pc)
                struct.pack_into('<I', mem, a, v)
            elif c == 0x45:
                stk.append(1 if stk.pop() == 0 else 0)
            else:
                b2 = stk.pop()
                a2 = stk.pop()
                if c == 0x46:
                    r = int(a2 == b2)
                elif c == 0x47:
                    r = int(a2 != b2)
                elif c == 0x48:
                    r = int(signed(a2) < signed(b2))
                elif c == 0x49:
                    r = int(a2 < b2)
                elif c == 0x4B:
                    r = int(a2 > b2)
                elif c == 0x6A:
                    r = (a2 + b2) & 0xFFFFFFFF
                elif c == 0x6B:
                    r = (a2 - b2) & 0xFFFFFFFF
                elif c == 0x6C:
                    r = (a2 * b2) & 0xFFFFFFFF
                elif c == 0x6D:
                    if b2 == 0:
                        raise trap(TRAP_DIV0, pc)
                    if a2 == 0x80000000 and b2 == 0xFFFFFFFF:
                        raise ValueError('the model has no trap for a quotient that does not fit')
                    r = abs(signed(a2)) // abs(signed(b2))
                    r = (r if (a2 ^ b2) < 0x80000000 else -r) & 0xFFFFFFFF
                elif c in (0x6E, 0x70):
                    if b2 == 0:
                        raise trap(TRAP_DIV0 if c == 0x6E else TRAP_REM0, pc)
                    r = a2 // b2 if c == 0x6E else a2 % b2
                elif c == 0x71:
                    r = a2 & b2
                elif c == 0x73:
                    r = a2 ^ b2
                elif c == 0x75:
                    r = signed(a2) >> (b2 & 31) & 0xFFFFFFFF
                elif c == 0x76:
                    r = a2 >> (b2 & 31)
                else:
                    raise ValueError(hex(c))
                stk.append(r)
            pc = op.next
        except InFlight as e:
            pc, cc, pushed = deliver_in_frame(w, inst, fi, f, cur, e)
            if pc == RET:
                return None
            del stk[heights.get(cc.start, 0):]
            stk.extend(pushed)
