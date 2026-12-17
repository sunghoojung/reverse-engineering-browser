"""Rebuilds the executed instruction sequence from stream words and nothing else.

It reads module bytes from `wasm_module_bytes` blobs (checking their SHA-256),
imports from `wasm_instance` records, and the decisions and records that stand
in execution order. It never evaluates a value and never sees the executor.
Four states: idle (no Wasm frame), run (the top frame executes), host (the top
frame called a host function) and flight (an exception is being delivered).

JSPI: wasm_suspend names the stack and how many Wasm frames it holds. The decoder sets those
frames aside, the top ones of its stack, and goes on from the frame below, as if the host that
started the stack had returned. wasm_resume puts them back on top of whatever is there now, and
the frame on top goes on as a frame whose host call returns (or throws). A stack that is still
suspended when the stream ends is no fault.
"""
# ruff: noqa: F403, F405  (opcode and record-kind constants are star-imported on purpose)
import hashlib
import struct

from stream import *
from wasmmod import *

PROLOGUE = 0xFFFFFFFF
KNOWN = {KIND_WASM_MODULE, KIND_WASM_INSTANCE, KIND_WASM_ENTER, KIND_WASM_CALLEE,
         KIND_WASM_CALLEE_HOST, KIND_WASM_TRAP, KIND_WASM_LAND, KIND_WASM_UNWIND,
         KIND_WASM_STOP, KIND_WASM_GROW, KIND_WASM_SUSPEND, KIND_WASM_RESUME, *COMMON_KINDS}
AMBIENT = {KIND_WASM_MODULE, KIND_WASM_INSTANCE, KIND_WASM_GROW, *COMMON_KINDS}


class DecodeError(Exception):
    pass


class Run(list):
    """The decoded instruction sequence, with what else the stream said that the sequence does not
    show: `enters`, one (instance, function index, caller word) for each wasm_enter."""

    def __init__(s, *a):
        super().__init__(*a)
        s.enters = []


class Partial(Exception):
    """The stream ends where the next decision or record is due."""


class Frame:
    __slots__ = ('inst', 'fi', 'mod', 'f', 'host', 'pc', 'fresh')

    def __init__(s, insts, ref, host):
        s.inst, s.fi = ref >> 20, ref & 0xFFFFF
        if s.inst not in insts:
            raise DecodeError('function reference to unknown instance %d' % s.inst)
        s.mod = insts[s.inst][0]
        if not s.mod.nimports <= s.fi < s.mod.nimports + len(s.mod.funcs):
            raise DecodeError('function reference %#x is not a defined function' % ref)
        s.f = s.mod.funcs[s.fi - s.mod.nimports]
        s.pc, s.host, s.fresh = s.f.first, host, True

    @property
    def ref(s):
        return funcref(s.inst, s.fi)


def decode(words):
    """Returns (instructions, status, notes). instructions is [(instance, function, offset)].

    status: 'ok' (every word read, no frame left), 'partial' (the stream ends
    mid-run) or 'decode error: ...'. notes lists what the reader stepped over.
    """
    r = Reader(words)
    blobs, cur_blob, modules, insts, notes = {}, [None], {}, {}, {}
    out, stk = Run(), []
    suspended = {}      # stack number -> its Wasm frames, bottom first

    def note(k):
        notes[k] = notes.get(k, 0) + 1

    def absorb(kind, payload, body):
        if kind == KIND_STREAM_BEGIN:
            if len(body) < 4 or not body[3] & COVERS_WASM:
                raise DecodeError('stream_begin does not say that Wasm is covered')
            note(kind)
        elif kind == KIND_BLOB_BEGIN:
            cur_blob[0] = [body[0], payload, body[1], bytearray()]
        elif kind == KIND_BLOB_DATA:
            if cur_blob[0] is None:
                raise DecodeError('blob data outside a blob')
            packed = struct.pack('<%dQ' % len(body), *body)
            if payload > len(packed) or len(packed) - payload >= 8 or any(packed[payload:]):
                raise DecodeError('blob data is not its bytes padded with zeros to a word')
            cur_blob[0][3] += packed[:payload]
        elif kind == KIND_BLOB_END:
            b = cur_blob[0]
            if b is None or len(b[3]) != b[2]:
                raise DecodeError('blob length mismatch')
            if b[1] == BLOB_WASM_MODULE_BYTES:
                blobs[b[0]] = bytes(b[3])
            cur_blob[0] = None
        elif kind == KIND_WASM_MODULE:
            data = blobs.get(body[5])
            if data is None or len(data) != body[4]:
                raise DecodeError('module %d has no matching bytes' % payload)
            if hashlib.sha256(data).digest() != struct.pack('<4Q', *body[:4]):
                raise DecodeError('module %d bytes do not match their SHA-256' % payload)
            modules[payload] = parse_module(data)
        elif kind == KIND_WASM_INSTANCE:
            mod = modules.get(body[0])
            if mod is None:
                raise DecodeError('instance %d names unknown module %d' % (payload, body[0]))
            imports = [(w >> 20 & (1 << 28) - 1, w & 0xFFFFF) if w >> 63 else None for w in body[1:]]
            if payload in insts:                # continuation of the same instance
                if insts[payload][0] is not mod:
                    raise DecodeError('instance %d continues with another module' % payload)
                insts[payload][1].extend(imports)
            else:
                insts[payload] = (mod, imports)
        else:
            note(kind)

    def rec():
        """The next record that is not bookkeeping, or None when decisions or the end stand next."""
        while True:
            p = r.peek()
            if p is None:
                return None
            kind, payload, body = p
            if kind == 'truncated':
                raise Partial()
            if kind == 'js_entry' or kind not in KNOWN:
                note('not understood: %s' % (kind if kind == 'js_entry' else '%#x' % kind))
                r.skip()
            elif kind in AMBIENT:
                absorb(kind, payload, body)
                r.skip()
            else:
                return p

    def take(n):
        try:
            return r.take(n)
        except EOFError:
            if r.i >= len(r.w):
                raise Partial()
            raise DecodeError('a record stands where %d decisions were due (word %d)' % (n, r.i))

    def want(kinds):
        m = rec()
        return m if m is not None and m[0] in kinds else None

    def resume(fr):
        """A call of `fr` returned (or its tail callee did): read the return bit and step on."""
        if take(1) != 0:
            raise DecodeError('return bit is not 0')
        fr.pc = fr.f.ops[fr.pc].next

    def ret():
        fr = stk.pop()
        if not stk:
            return 'idle'
        if fr.host:
            return 'host'
        resume(stk[-1])
        return 'run'

    def land(ref, off, n):
        for _ in range(n):
            if stk.pop().host:
                raise DecodeError('a landing run crosses a host boundary')
        fr = stk[-1] if stk else None
        if fr is None or fr.ref != ref:
            raise DecodeError('landing frame mismatch')
        op = fr.f.ops.get(off)
        if op is None or op.code != TRY_TABLE:
            raise DecodeError('landing handler %#x is not a try_table' % off)
        t = op.a
        k = take(landing_width(len(t.clauses)))
        if k > len(t.clauses):
            raise DecodeError('landing symbol %d out of range' % k)
        if k == len(t.clauses):
            return 'flight'
        tgt, _ = label_pc(fr.f.ctl_at[off], t.clauses[k][2])
        if tgt == RET:
            return ret()
        fr.pc = tgt
        return 'run'

    def unwind(n):
        for i in range(n):
            fr = stk.pop()
            if fr.host != (i == n - 1):
                raise DecodeError('an unwound run does not end at the frame the host called')
        return 'host' if stk else 'idle'

    def suspend(number, body):
        """The stack's frames are the top `body[0]` of ours. The first of them, the one a host
        began, is the bottom of the stack: the frame that a wasm_enter began."""
        if len(body) != 1:
            raise DecodeError('wasm_suspend does not carry its frame count')
        n = body[0]
        if n > len(stk):
            raise DecodeError('stack %d holds %d Wasm frames and only %d stand' % (number, n, len(stk)))
        if number in suspended:
            raise DecodeError('stack %d suspends while it is suspended' % number)
        run = stk[len(stk) - n:]
        if run and (not run[0].host or any(fr.host for fr in run[1:])):
            raise DecodeError('the frames of stack %d are not one run that a host began' % number)
        del stk[len(stk) - n:]
        suspended[number] = run
        return 'host' if stk else 'idle'

    def resume_stack(number):
        run = suspended.pop(number, None)
        if run is None:
            raise DecodeError('stack %d resumes and is not suspended' % number)
        stk.extend(run)
        return 'host' if stk else 'idle'

    state = 'idle'
    try:
        while True:
            if state != 'run':
                kinds = {'idle': (KIND_WASM_ENTER, KIND_WASM_SUSPEND, KIND_WASM_RESUME),
                         'host': (KIND_WASM_ENTER, KIND_WASM_LAND, KIND_WASM_UNWIND, KIND_WASM_SUSPEND,
                                  KIND_WASM_RESUME),
                         'flight': (KIND_WASM_LAND, KIND_WASM_UNWIND)}[state]
                m = rec()
                if m is None:
                    if state == 'idle':
                        if r.at_end():
                            return out, 'ok', notes
                        raise DecodeError('decisions with no Wasm frame')
                    if state == 'host':
                        resume(stk[-1])
                        state = 'run'
                        continue
                    raise Partial()
                if m[0] not in kinds:
                    raise DecodeError('record %#x in state %s' % (m[0], state))
                kind, payload, body = m
                r.skip()
                if kind == KIND_WASM_ENTER:
                    stk.append(Frame(insts, payload, True))
                    out.enters.append((payload >> 20, payload & 0xFFFFF, body[0]))
                    state = 'run'
                elif kind == KIND_WASM_UNWIND:
                    state = unwind(payload)
                elif kind == KIND_WASM_SUSPEND:
                    state = suspend(payload, body)
                elif kind == KIND_WASM_RESUME:
                    state = resume_stack(payload)
                else:
                    state = land(payload, body[0], body[1])
                continue

            fr = stk[-1]
            f = fr.f
            if fr.fresh:
                fr.fresh = False
                if take(1) != 1:
                    raise DecodeError('prologue decision is not 1')
                m = want((KIND_WASM_STOP,))
                if m is not None and m[2][0] & 0xFFFFFFFF == PROLOGUE and m[1] == fr.ref:
                    check_stop(m, fr, stk)
                    r.skip()
                    state = 'flight'
                    continue
            if fr.pc in f.loop_at_body:
                m = want((KIND_WASM_STOP,))
                # A stop at the head may belong to a later loop with no decision between.
                if m is not None and m[2][0] & 0xFFFFFFFF == f.loop_at_body[fr.pc] and m[1] == fr.ref:
                    check_stop(m, fr, stk)
                    r.skip()
                    state = 'flight'
                    continue
            op = f.ops[fr.pc]
            c = op.code
            cur = fr.pc
            out.append((fr.inst, fr.fi, cur))
            m = want((KIND_WASM_TRAP,))
            # A trap at the head may belong to a later instruction: no decision stands between
            # two passes of one instruction, because every entry, back edge and landing has one.
            if m is not None and m[1] == fr.ref and m[2][0] & 0xFFFFFFFF == cur and m[2][1] == len(stk):
                r.skip()
                state = 'flight'
                continue
            if c in (NOP, TRY_TABLE, BLOCK, LOOP):
                fr.pc = op.next
            elif c == IF:
                fr.pc = op.next if take(1) else if_false_pc(op.a)
            elif c == ELSE:
                fr.pc = f.ctl_at[cur][-1].end + 1
            elif c == END:
                if is_func_end(f, cur):
                    state = ret()
                else:
                    fr.pc = op.next
            elif c in (BR, BR_IF, BR_TABLE):
                if c == BR_IF:
                    if not take(1):
                        fr.pc = op.next
                        continue
                    d = op.a
                elif c == BR_TABLE:
                    n = len(op.a)
                    idx = take(table_width(n))
                    if idx > n:
                        raise DecodeError('br_table symbol %d out of range' % idx)
                    d = op.a[idx] if idx < n else op.b
                else:
                    d = op.a
                tgt, cc = label_pc(f.ctl_at[cur], d)
                if c == BR and cc.kind == 'loop' and take(1) != 1:
                    raise DecodeError('loop decision is not 1')
                if tgt == RET:
                    state = ret()
                else:
                    fr.pc = tgt
            elif c in (BR_ON_NULL, BR_ON_NON_NULL, BR_ON_CAST, BR_ON_CAST_FAIL):
                # One decision, 1 when the branch is taken, however V8 settled it. The reader
                # never needs V8's type lattice.
                if take(1):
                    tgt, _ = label_pc(f.ctl_at[cur], op.a)
                    if tgt == RET:
                        state = ret()
                    else:
                        fr.pc = tgt
                else:
                    fr.pc = op.next
            elif c == RETURN:
                state = ret()
            elif c in (CALL, RETURN_CALL, CALL_INDIRECT, RETURN_CALL_INDIRECT, CALL_REF, RETURN_CALL_REF):
                tail = c in (RETURN_CALL, RETURN_CALL_INDIRECT, RETURN_CALL_REF)
                if c in (CALL_INDIRECT, RETURN_CALL_INDIRECT, CALL_REF, RETURN_CALL_REF):
                    m = want((KIND_WASM_CALLEE, KIND_WASM_CALLEE_HOST))
                    if m is None:
                        raise DecodeError('indirect call at %#x without a callee record' % cur)
                    r.skip()
                    target = m[1] if m[0] == KIND_WASM_CALLEE else None
                else:
                    target = funcref(fr.inst, op.a)
                    if op.a < fr.mod.nimports:
                        b = insts[fr.inst][1][op.a]
                        target = funcref(*b) if b else None
                if target is None:      # a host function runs
                    if tail:
                        stk.pop()
                        state = 'host' if stk else 'idle'
                    else:
                        state = 'host'
                elif tail:
                    host = stk.pop().host
                    if host:            # the new frame's caller is still not a Wasm frame
                        m = want((KIND_WASM_ENTER,))
                        if m is None or m[1] != target:
                            raise DecodeError('tail call from a host-entered frame without wasm_enter')
                        r.skip()
                        out.enters.append((target >> 20, target & 0xFFFFF, m[2][0]))
                    stk.append(Frame(insts, target, host))
                else:
                    stk.append(Frame(insts, target, False))
            elif c in (THROW, THROW_REF):
                state = 'flight'
            elif c == UNREACHABLE:
                raise DecodeError('unreachable without a trap record')
            else:
                fr.pc = op.next
    except Partial:
        return out, 'partial', notes
    except DecodeError as e:
        return out, 'decode error: %s' % e, notes


def check_stop(m, fr, stk):
    if m[1] != fr.ref or m[2][1] != len(stk):
        raise DecodeError('stop record does not match the frame')
    if m[2][0] >> 32 not in (1, 2):
        raise DecodeError('stop reason %d' % (m[2][0] >> 32))
