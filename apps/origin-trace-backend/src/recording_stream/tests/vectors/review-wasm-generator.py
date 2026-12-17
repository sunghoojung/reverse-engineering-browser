#!/usr/bin/env python3
"""Independent Wasm recording-stream generator + reference executor, written for the review of
the recording reader (PR #634). Its vectors are in review-wasm.txt; see export-review-wasm.py.

Shares no code with the PR. Semantics are taken from protocol/native-recording-stream-v1.md
as changed by PR #632 (return bit after every non-tail call, wasm_enter after a tail call out of a
host-entered frame, landing at every try_table, etc.).

Usage: wfuzz.py <out_dir> <first_seed> <count> [features]
Writes <out_dir>/c<seed>/recording/{manifest.json,streams/1/0.rebr} and expected.txt
expected.txt: one line per executed instruction: "S <instance> <func> <offset>"
"""
import hashlib, json, os, random, struct, sys

MASK64 = (1 << 64) - 1
NONE32 = 0xFFFFFFFF


# ---------------------------------------------------------------- LEB / module bytes
def uleb(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def sleb(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if (n == 0 and not (b & 0x40)) or (n == -1 and (b & 0x40)):
            out.append(b)
            return bytes(out)
        out.append(b | 0x80)


def section(sid, payload):
    return bytes([sid]) + uleb(len(payload)) + payload


# ---------------------------------------------------------------- instruction tree
class Ins:
    """Flat instruction. op: str; imm: tuple."""

    def __init__(self, op, *imm):
        self.op = op
        self.imm = imm
        self.off = None  # module offset, set at serialisation


SIMPLE = {
    'nop': b'\x01', 'unreachable': b'\x00', 'drop': b'\x1a', 'return': b'\x0f',
    'else': b'\x05', 'end': b'\x0b', 'i32.eqz': b'\x45', 'i32.add': b'\x6a', 'i32.sub': b'\x6b',
    'i32.and': b'\x71', 'i32.div_s': b'\x6d', 'i32.lt_s': b'\x48',
    'block': b'\x02\x40', 'loop': b'\x03\x40', 'if': b'\x04\x40',
}


def encode(ins):
    op, imm = ins.op, ins.imm
    if op in SIMPLE:
        return SIMPLE[op]
    if op == 'br': return b'\x0c' + uleb(imm[0])
    if op == 'br_if': return b'\x0d' + uleb(imm[0])
    if op == 'br_table':
        targets, default = imm
        return b'\x0e' + uleb(len(targets)) + b''.join(uleb(t) for t in targets) + uleb(default)
    if op == 'call': return b'\x10' + uleb(imm[0])
    if op == 'call_indirect': return b'\x11' + uleb(0) + uleb(0)
    if op == 'return_call': return b'\x12' + uleb(imm[0])
    if op == 'return_call_indirect': return b'\x13' + uleb(0) + uleb(0)
    if op == 'throw': return b'\x08' + uleb(imm[0])
    if op == 'local.get': return b'\x20' + uleb(imm[0])
    if op == 'local.set': return b'\x21' + uleb(imm[0])
    if op == 'local.tee': return b'\x22' + uleb(imm[0])
    if op == 'global.get': return b'\x23' + uleb(imm[0])
    if op == 'global.set': return b'\x24' + uleb(imm[0])
    if op == 'i32.const': return b'\x41' + sleb(imm[0])
    if op == 'try_table':
        catches = imm[0]  # list of (kind, tag, label); kind 'tag' | 'all'
        b = b'\x1f\x40' + uleb(len(catches))
        for kind, tag, label in catches:
            if kind == 'tag':
                b += b'\x00' + uleb(tag) + uleb(label)
            else:
                b += b'\x02' + uleb(label)
        return b
    raise ValueError(op)


# ---------------------------------------------------------------- module
NLOCALS = 4


class Module:
    def __init__(self, funcs, table, ntags):
        self.funcs = funcs  # list of list[Ins]; function index = 1 + i (index 0 is the host import)
        self.table = table  # list of function indices (0 = host import)
        self.ntags = ntags
        self.bytes = None
        self.code_ranges = []

    def build(self):
        out = bytearray(b'\0asm\x01\x00\x00\x00')
        out += section(1, b'\x01\x60\x00\x00')
        out += section(2, b'\x01' + b'\x01h' + b'\x01f' + b'\x00\x00')
        out += section(3, uleb(len(self.funcs)) + b'\x00' * len(self.funcs))
        out += section(4, b'\x01\x70\x00' + uleb(len(self.table)))
        out += section(13, uleb(self.ntags) + b'\x00\x00' * self.ntags)
        out += section(6, b'\x01\x7f\x01\x41\x00\x0b')
        exports = b''.join(bytes([len(('f%d' % (i + 1)).encode())]) + ('f%d' % (i + 1)).encode() + b'\x00' + uleb(i + 1)
                           for i in range(len(self.funcs)))
        out += section(7, uleb(len(self.funcs)) + exports)
        out += section(9, b'\x01\x00\x41\x00\x0b' + uleb(len(self.table)) + b''.join(uleb(t) for t in self.table))
        # code section: need offsets, so assemble manually
        bodies = []
        for fi, body in enumerate(self.funcs):
            enc = [encode(i) for i in body]
            local_decl = b'\x01' + uleb(NLOCALS) + b'\x7f'
            payload = local_decl + b''.join(enc)
            bodies.append((local_decl, enc, payload))
        code_payload_len = len(uleb(len(self.funcs))) + sum(len(uleb(len(p))) + len(p) for _, _, p in bodies)
        header = bytes([10]) + uleb(code_payload_len)
        base = len(out) + len(header) + len(uleb(len(self.funcs)))
        pos = base
        for fi, (local_decl, enc, payload) in enumerate(bodies):
            pos += len(uleb(len(payload)))
            pos += len(local_decl)
            for ins, e in zip(self.funcs[fi], enc):
                ins.off = pos
                pos += len(e)
        out += header + uleb(len(self.funcs))
        for local_decl, enc, payload in bodies:
            out += uleb(len(payload)) + payload
        assert len(out) == pos, (len(out), pos)
        self.bytes = bytes(out)
        return self.bytes


# ---------------------------------------------------------------- generator
class Gen:
    def __init__(self, rng, nfuncs, ntags, table_size, feats):
        self.r = rng
        self.nfuncs = nfuncs
        self.ntags = ntags
        self.table_size = table_size
        self.feats = feats

    def func_body(self, fi, table):
        """fi: index among defined funcs (module func index = fi+1). Calls only go to higher indices (DAG)
        except the designated recursive function."""
        r = self.r
        body = []
        # labels: stack of kinds for tracking depth
        def callable_targets(indirect):
            if indirect:
                slots = [s for s, f in enumerate(table) if f == 0 or f - 1 > fi]
                return slots
            return [f for f in range(fi + 2, self.nfuncs + 1)] + [0]

        def stmt(depth, loopdepth, labels, budget):
            # labels: list of 'block'|'loop'|'if'|'try'; innermost last
            n = r.randrange(0, 12)
            if budget[0] <= 0:
                n = 11
            budget[0] -= 1
            if n == 0:
                body.append(Ins('nop'))
            elif n == 1 and depth < 4:  # block
                body.append(Ins('block'))
                labels.append('block')
                for _ in range(r.randrange(1, 4)): stmt(depth + 1, loopdepth, labels, budget)
                labels.pop()
                body.append(Ins('end'))
            elif n == 2 and depth < 4 and loopdepth < NLOCALS:  # counted loop
                body.append(Ins('i32.const', r.randrange(1, 4)))
                body.append(Ins('local.set', loopdepth))
                body.append(Ins('loop'))
                labels.append('loop')
                for _ in range(r.randrange(1, 3)): stmt(depth + 1, loopdepth + 1, labels, budget)
                body.extend([Ins('local.get', loopdepth), Ins('i32.const', 1), Ins('i32.sub'), Ins('local.tee', loopdepth)])
                # br_if to this loop: depth 0
                body.append(Ins('br_if', 0))
                labels.pop()
                body.append(Ins('end'))
            elif n == 3 and depth < 4:  # if/else
                cond(loopdepth)
                body.append(Ins('if'))
                labels.append('if')
                for _ in range(r.randrange(1, 3)): stmt(depth + 1, loopdepth, labels, budget)
                if r.random() < 0.6:
                    body.append(Ins('else'))
                    for _ in range(r.randrange(1, 3)): stmt(depth + 1, loopdepth, labels, budget)
                labels.pop()
                body.append(Ins('end'))
            elif n == 4 and labels:  # br_if to random label
                cond(loopdepth)
                body.append(Ins('br_if', r.randrange(0, len(labels))))
            elif n == 5 and labels and r.random() < 0.3:  # unconditional br (then dead code is avoided by wrapping)
                body.append(Ins('block'))
                body.append(Ins('br', min(len(labels), r.randrange(0, len(labels) + 1))))
                body.append(Ins('end'))
            elif n == 6 and len(labels) >= 1 and depth < 5:  # br_table
                k = r.randrange(0, 4)
                body.append(Ins('local.get', r.randrange(0, NLOCALS)))
                tl = [r.randrange(0, len(labels) + 1) for _ in range(k)]
                body.append(Ins('br_table', tl, r.randrange(0, len(labels) + 1)))
            elif n == 7:  # calls
                kind = r.randrange(0, 5)
                if kind == 0 or not self.feats.get('indirect'):
                    ts = callable_targets(False)
                    if ts:
                        body.append(Ins('call', r.choice(ts)))
                elif kind == 1:
                    slots = callable_targets(True)
                    if slots:
                        body.append(Ins('i32.const', r.choice(slots)))
                        body.append(Ins('call_indirect'))
                elif kind == 3 and r.random() < 0.15:
                    body.append(Ins('call', fi + 1))  # unbounded self recursion: stack overflow
                else:
                    body.append(Ins('call', 0))
            elif n == 8 and self.feats.get('exc') and depth < 4:  # try_table
                ncl = r.randrange(0, 3)
                cls = []
                # labels visible outside = current labels; catch label depths are relative to try_table position
                for _ in range(ncl):
                    if r.random() < 0.25 and labels is not None:
                        cls.append(('all', 0, r.randrange(0, len(labels) + 1)))
                    else:
                        cls.append(('tag', r.randrange(0, self.ntags), r.randrange(0, len(labels) + 1)))
                body.append(Ins('try_table', cls))
                labels.append('try')
                for _ in range(r.randrange(1, 3)): stmt(depth + 1, loopdepth, labels, budget)
                labels.pop()
                body.append(Ins('end'))
            elif n == 9 and self.feats.get('exc') and r.random() < 0.4:
                cond(loopdepth)
                body.append(Ins('if'))
                body.append(Ins('throw', r.randrange(0, self.ntags)))
                body.append(Ins('end'))
            elif n == 10 and self.feats.get('trap') and r.random() < 0.15:
                cond(loopdepth)
                body.append(Ins('if'))
                if r.random() < 0.5:
                    body.append(Ins('unreachable'))
                else:
                    body.extend([Ins('i32.const', 1), Ins('i32.const', 0), Ins('i32.div_s'), Ins('drop')])
                body.append(Ins('end'))
            elif n == 11:
                body.append(Ins('nop'))

        def cond(loopdepth):
            c = r.randrange(0, 4)
            if c == 0:
                body.append(Ins('i32.const', r.randrange(0, 2)))
            elif c == 1:
                body.append(Ins('local.get', r.randrange(0, NLOCALS)))
                body.append(Ins('i32.const', 1))
                body.append(Ins('i32.and'))
            elif c == 2:
                body.append(Ins('global.get', 0))
                body.append(Ins('i32.const', r.randrange(1, 4)))
                body.append(Ins('i32.and'))
            else:
                body.append(Ins('global.get', 0))
                body.append(Ins('global.get', 0))
                body.append(Ins('i32.add'))
                body.append(Ins('i32.const', 4))
                body.append(Ins('i32.and'))
            # bump the global occasionally to make data-dependent decisions vary across calls
        # global bump at function entry so it varies
        body.extend([Ins('global.get', 0), Ins('i32.const', 1), Ins('i32.add'), Ins('global.set', 0)])
        budget = [r.randrange(3, 14)]
        for _ in range(r.randrange(1, 5)):
            stmt(0, 0, [], budget)
        # a possible tail call at the end
        if self.feats.get('tail') and r.random() < 0.25:
            if r.random() < 0.5:
                ts = callable_targets(False)
                if ts:
                    body.append(Ins('return_call', r.choice(ts)))
            else:
                slots = callable_targets(True)
                if slots:
                    body.append(Ins('i32.const', r.choice(slots)))
                    body.append(Ins('return_call_indirect'))
        body.append(Ins('end'))
        return body


# ---------------------------------------------------------------- reference executor + stream writer
class Trap(Exception):
    pass


class Stream:
    def __init__(self):
        self.words = []
        self.pending = 1

    def bit(self, v):
        self.pending = (self.pending << 1) | (1 if v else 0)
        if self.pending >> 62:  # marker would reach bit 62 -> that word holds 62 decisions
            self.flush()

    def bits(self, width, value):
        for s in range(width - 1, -1, -1):
            self.bit((value >> s) & 1)

    def flush(self):
        if self.pending != 1:
            self.words.append(self.pending)
            self.pending = 1

    def rec(self, kind, payload, words=()):
        self.flush()
        assert payload < (1 << 48) and len(words) < 256
        self.words.append((1 << 63) | (kind << 56) | (len(words) << 48) | payload)
        self.words.extend(w & MASK64 for w in words)

    def next_index(self):
        return len(self.words)


def fnref(instance, func):
    return (instance << 20) | func


def width_for(n):
    return max(1, n.bit_length())


class Frame:
    def __init__(self, fi, host_entered):
        self.fi = fi  # defined-function ordinal (module index fi+1)
        self.pc = 0
        self.ctl = []  # entries: dict(kind,start,end,else_,catches)
        self.locals = [0] * NLOCALS
        self.vals = []
        self.host_entered = host_entered
        self.pending_ret_bit = False  # set when frame is parked at a non-tail call to be completed


class Exec:
    MAXDEPTH = 12

    def __init__(self, mod, stream, steps, instance=1):
        self.mod = mod
        self.s = stream
        self.steps = steps
        self.inst = instance
        self.glob = 0
        self.frames = []
        # matching tables
        self.match = []
        for body in mod.funcs:
            m = {}
            stack = []
            for idx, ins in enumerate(body):
                if ins.op in ('block', 'loop', 'if', 'try_table'):
                    stack.append([idx, None])
                elif ins.op == 'else':
                    stack[-1][1] = idx
                elif ins.op == 'end':
                    if stack:
                        start, els = stack.pop()
                        m[start] = (idx, els)
            self.match.append(m)

    def ref(self, f):  # f: frame
        return fnref(self.inst, f.fi + 1)

    def step(self, f, idx):
        if len(self.steps) > 3000:
            raise GiveUp()
        self.steps.append((self.inst, f.fi + 1, self.mod.funcs[f.fi][idx].off))

    # ---- entering a function
    def push(self, fi, host_entered, callee_rec=None):
        """Called after any callee record. Appends wasm_enter (if host entered) and the prologue bit."""
        fr = Frame(fi, host_entered)
        if host_entered:
            self.s.rec(0x22, fnref(self.inst, fi + 1), [NONE32])
        self.s.bit(1)
        self.frames.append(fr)
        if len(self.frames) > self.MAXDEPTH:
            # stack overflow in the prologue: counts the frame (prologue bit appended)
            self.s.rec(0x28, fnref(self.inst, fi + 1), [NONE32 | (2 << 32), len(self.frames)])
            raise Overflow()
        return fr

    # ---- running
    def run_export(self, fi):
        self.frames = []
        try:
            self.push(fi, True)
            self.loop()
        except Overflow:
            self.unwind_all()
        except Trap:
            self.unwind_all()
        except Uncaught:
            self.unwind_all()
        self.frames = []

    def unwind_all(self):
        if self.frames:
            self.s.rec(0x27, len(self.frames))
        self.frames = []

    def loop(self):
        while self.frames:
            f = self.frames[-1]
            body = self.mod.funcs[f.fi]
            if f.pending_ret_bit:
                f.pending_ret_bit = False
                self.s.bit(0)
                f.pc += 1
                continue
            ins = body[f.pc]
            self.exec_one(f, body, ins)

    def stack_labels(self, f):
        return f.ctl

    def do_branch(self, f, depth):
        """Branch to label depth in frame f. Returns after setting f.pc / popping f."""
        body = self.mod.funcs[f.fi]
        if depth == len(f.ctl):  # function-level label: return
            self.frames.pop()
            self.after_return()
            return
        tgt = f.ctl[-1 - depth]
        if tgt['kind'] == 'loop':
            del f.ctl[len(f.ctl) - depth:]  # keep the loop itself
            f.pc = tgt['start'] + 1
        else:
            del f.ctl[len(f.ctl) - 1 - depth:]
            f.pc = tgt['end'] + 1

    def after_return(self):
        # the callee frame is gone; caller frame (if any) parked at a non-tail call -> return bit
        pass  # handled by caller's pending_ret_bit flag consumed in loop()

    def pop_val(self, f):
        return f.vals.pop()

    def exec_one(self, f, body, ins):
        op, imm = ins.op, ins.imm
        idx = f.pc
        m = self.match[f.fi]
        if op in ('nop',):
            self.step(f, idx); f.pc += 1
        elif op == 'i32.const':
            self.step(f, idx); f.vals.append(imm[0]); f.pc += 1
        elif op == 'local.get':
            self.step(f, idx); f.vals.append(f.locals[imm[0]]); f.pc += 1
        elif op == 'local.set':
            self.step(f, idx); f.locals[imm[0]] = f.vals.pop(); f.pc += 1
        elif op == 'local.tee':
            self.step(f, idx); f.locals[imm[0]] = f.vals[-1]; f.pc += 1
        elif op == 'global.get':
            self.step(f, idx); f.vals.append(self.glob); f.pc += 1
        elif op == 'global.set':
            self.step(f, idx); self.glob = f.vals.pop() & 0xFFFFFFFF; f.pc += 1
        elif op == 'drop':
            self.step(f, idx); f.vals.pop(); f.pc += 1
        elif op in ('i32.add', 'i32.sub', 'i32.and', 'i32.lt_s'):
            self.step(f, idx)
            b = f.vals.pop(); a = f.vals.pop()
            if op == 'i32.add': v = (a + b) & 0xFFFFFFFF
            elif op == 'i32.sub': v = (a - b) & 0xFFFFFFFF
            elif op == 'i32.and': v = a & b
            else: v = 1 if sx(a) < sx(b) else 0
            f.vals.append(v); f.pc += 1
        elif op == 'i32.eqz':
            self.step(f, idx); f.vals.append(1 if f.vals.pop() == 0 else 0); f.pc += 1
        elif op == 'i32.div_s':
            self.step(f, idx)
            b = f.vals.pop(); a = f.vals.pop()
            if b == 0:
                self.trap(f, ins, 5)  # reason value arbitrary non-zero
            f.vals.append((sx(a) // sx(b)) & 0xFFFFFFFF); f.pc += 1
        elif op == 'unreachable':
            self.step(f, idx)
            self.trap(f, ins, 7)
        elif op in ('block', 'loop', 'try_table'):
            self.step(f, idx)
            end, els = m[idx]
            f.ctl.append({'kind': 'loop' if op == 'loop' else ('try' if op == 'try_table' else 'block'),
                          'start': idx, 'end': end, 'catches': imm[0] if op == 'try_table' else None,
                          'off': ins.off})
            f.pc += 1
        elif op == 'if':
            cond = f.vals.pop()
            self.s.bit(1 if cond else 0)
            self.step(f, idx)
            end, els = m[idx]
            f.ctl.append({'kind': 'block', 'start': idx, 'end': end, 'catches': None})
            if cond:
                f.pc += 1
            else:
                if els is not None:
                    f.pc = els + 1
                else:
                    f.pc = end  # the end executes
        elif op == 'else':
            self.step(f, idx)
            ctl = f.ctl.pop()
            f.pc = ctl['end'] + 1
        elif op == 'end':
            self.step(f, idx)
            if idx == len(body) - 1:
                self.frames.pop()  # function end: return
            else:
                f.ctl.pop()
                f.pc += 1
        elif op == 'br':
            tgt_depth = imm[0]
            if tgt_depth < len(f.ctl) and f.ctl[-1 - tgt_depth]['kind'] == 'loop':
                self.s.bit(1)
            self.step(f, idx)
            self.do_branch(f, tgt_depth)
        elif op == 'br_if':
            cond = f.vals.pop()
            self.s.bit(1 if cond else 0)
            self.step(f, idx)
            if cond:
                self.do_branch(f, imm[0])
            else:
                f.pc += 1
        elif op == 'br_table':
            targets, default = imm
            i = f.vals.pop()
            n = len(targets)
            clamped = min(i, n)
            self.s.bits(width_for(n), clamped)
            self.step(f, idx)
            self.do_branch(f, targets[clamped] if clamped < n else default)
        elif op == 'return':
            self.step(f, idx)
            self.frames.pop()
        elif op == 'call':
            self.step(f, idx)
            self.do_call(f, imm[0], tail=False, indirect=False)
        elif op == 'call_indirect':
            slot = f.vals.pop()
            self.step(f, idx)
            self.do_call(f, self.mod.table[slot], tail=False, indirect=True)
        elif op == 'return_call':
            self.step(f, idx)
            self.do_call(f, imm[0], tail=True, indirect=False)
        elif op == 'return_call_indirect':
            slot = f.vals.pop()
            self.step(f, idx)
            self.do_call(f, self.mod.table[slot], tail=True, indirect=True)
        elif op == 'throw':
            self.step(f, idx)
            self.throw(f, imm[0])
        else:
            raise NotImplementedError(op)

    def do_call(self, f, target, tail, indirect):
        host = (target == 0)
        if indirect:
            if host:
                self.s.rec(0x24, 0)
            else:
                self.s.rec(0x23, fnref(self.inst, target))
        if tail:
            was_host_entered = f.host_entered
            self.frames.pop()
            if host:
                return  # the host returns to the caller, whose own return bit (if any) follows
            self.push(target - 1, was_host_entered)
            return
        if host:
            self.s.bit(0)
            f.pc += 1
            return
        f.pending_ret_bit = True
        self.push(target - 1, False)

    # ---- exceptions
    def trap(self, f, ins, reason):
        self.s.rec(0x25, self.ref(f), [ins.off | (reason << 32), len(self.frames)])
        raise Trap()

    def throw(self, f, tag):
        """Throw a wasm exception with tag from the top frame f (the throw instruction already stepped)."""
        while True:
            # find innermost try in the top frame, else go to outer frames
            top = len(self.frames) - 1
            found = None
            for fi_idx in range(top, -1, -1):
                fr = self.frames[fi_idx]
                for ci in range(len(fr.ctl) - 1, -1, -1):
                    if fr.ctl[ci]['kind'] == 'try':
                        found = (fi_idx, ci)
                        break
                if found:
                    break
            if not found:
                raise Uncaught()
            fi_idx, ci = found
            fr = self.frames[fi_idx]
            ent = fr.ctl[ci]
            removed = top - fi_idx
            self.s.rec(0x26, self.ref(fr), [ent['off'], removed])
            del self.frames[fi_idx + 1:]
            catches = ent['catches']
            n = len(catches)
            taken = n
            for k, (kind, ctag, label) in enumerate(catches):
                if kind == 'all' or ctag == tag:
                    taken = k
                    break
            self.s.bits(width_for(n), taken)
            if taken == n:
                # no clause: the exception goes on from this frame, outside this try
                del fr.ctl[ci:]
                # (rethrown: continue the search; the frame stays, ctl above removed)
                # mark pc irrelevant
                continue
            kind, ctag, label = catches[taken]
            # label depth is relative to the try_table's outside: pop through the try entry
            del fr.ctl[ci:]
            self.do_branch(fr, label)
            return


def sx(v):
    v &= 0xFFFFFFFF
    return v - (1 << 32) if v & 0x80000000 else v


class Overflow(Exception):
    pass


class GiveUp(Exception):
    pass


class Uncaught(Exception):
    pass


# ---------------------------------------------------------------- stream container
def blob(s, number, kind, data):
    s.rec(0x04, kind, [number, len(data)])
    for i in range(0, len(data), 2040):
        chunk = data[i:i + 2040]
        words = [int.from_bytes(chunk[j:j + 8].ljust(8, b'\0'), 'little') for j in range(0, len(chunk), 8)]
        s.rec(0x05, len(chunk), words)
    s.rec(0x06, 0)


def make_case(seed, feats):
    r = random.Random(seed)
    nfuncs = r.randrange(2, 7)
    ntags = r.randrange(1, 3)
    table_size = r.randrange(2, 6)
    table = [r.choice([0] + list(range(1, nfuncs + 1))) for _ in range(table_size)]
    g = Gen(r, nfuncs, ntags, table_size, feats)
    funcs = [g.func_body(fi, table) for fi in range(nfuncs)]
    mod = Module(funcs, table, ntags)
    data = mod.build()
    s = Stream()
    steps = []
    s.rec(0x01, 1, [1000, 0x000f_0007_0001_0002, 0xabcd, 3])
    blob(s, 1, 3, data)
    digest = hashlib.sha256(data).digest()
    s.rec(0x20, 1, [int.from_bytes(digest[i:i + 8], 'little') for i in range(0, 32, 8)] + [len(data), 1])
    s.rec(0x21, 1, [1, 0])  # instance 1 of module 1, one import: host
    ex = Exec(mod, s, steps)
    try:
        for _ in range(r.randrange(1, 5)):
            if r.random() < 0.3:
                s.rec(0x02, 0, [5000])
            ex.run_export(r.randrange(0, nfuncs))
    except GiveUp:
        return None
    s.flush()
    idx = s.next_index()
    s.rec(0x08, 1, [idx])
    s.flush()
    return data, s.words, steps


def write_case(dirpath, words, steps):
    rec = os.path.join(dirpath, 'recording', 'streams', '1')
    os.makedirs(rec, exist_ok=True)
    body = b''.join(struct.pack('<Q', w) for w in words)
    hdr = b'REBCHNK1' + struct.pack('<IIQQQQ', 1, 0, 1, 0, 0, len(words)) + b'\0' * 16
    assert len(hdr) == 64
    with open(os.path.join(rec, '0.rebr'), 'wb') as f:
        f.write(hdr + body)
    manifest = {
        'schema': 'reb-recording-manifest-v1', 'session_id': '42', 'closed': True, 'incomplete': [],
        'streams': [{'stream': 1, 'process_id': 501, 'thread_id': 7, 'thread_kind': 1, 'state': 'ended',
                     'words': len(words), 'discarded_words': 0,
                     'chunks': [{'words': len(words), 'sha256': hashlib.sha256(body).hexdigest()}]}]}
    with open(os.path.join(dirpath, 'recording', 'manifest.json'), 'w') as f:
        json.dump(manifest, f)
    with open(os.path.join(dirpath, 'expected.txt'), 'w') as f:
        for inst, fn, off in steps:
            f.write('S %d %d %d\n' % (inst, fn, off))


if __name__ == '__main__':
    out, first, count = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    featnames = sys.argv[4].split(',') if len(sys.argv) > 4 else ['indirect', 'exc', 'trap', 'tail']
    feats = {k: True for k in featnames}
    os.makedirs(out, exist_ok=True)
    for seed in range(first, first + count):
        got = make_case(seed, feats)
        if got is None:
            continue
        data, words, steps = got
        write_case(os.path.join(out, 'c%06d' % seed), words, steps)
    print('wrote', count, 'cases')
