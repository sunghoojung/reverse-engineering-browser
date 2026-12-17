"""Random worlds: two modules, three or more instances, hosts that re-enter, throw and
perturb a PRNG kept in Wasm memory. Every world must decode from its words alone.

Run: python3 -I fuzz.py [cases] [first seed]
"""
# ruff: noqa: F403, F405  (opcode and record-kind constants are star-imported on purpose)
import random
import signal
import struct
import sys

from decoder import decode
from executor import *
from stream import *
from wasmmod import *


def rand_value(a):
    """Leaves a pseudo-random u32 on the operand stack (an LCG kept in memory[4])."""
    a.const(4).const(4).load().const(1103515245).raw(0x6C).const(12345).raw(0x6A).store()
    a.const(4).load().const(16).raw(0x76)


class Gen:
    def __init__(s, rng, nimp, nfun, tsize, ntags=2):
        s.r, s.nimp, s.nfun, s.tsize, s.ntags = rng, nimp, nfun, tsize, ntags

    def stmts(s, a, nest, loops, fidx, budget):
        for _ in range(s.r.randint(1, 3)):
            if budget[0] <= 0:
                return
            budget[0] -= 1
            s.stmt(a, nest, loops, fidx, budget)

    def stmt(s, a, nest, loops, fidx, budget):
        r = s.r
        k = r.random()
        if k < 0.10:
            rand_value(a)
            a.const(1).raw(0x71).if_()
            s.stmts(a, nest + 1, loops, fidx, budget)
            if r.random() < .6:
                a.else_()
                s.stmts(a, nest + 1, loops, fidx, budget)
            a.end()
        elif k < 0.18 and nest >= 0:
            a.block()
            s.stmts(a, nest + 1, loops, fidx, budget)
            rand_value(a)
            a.const(3).raw(0x71).br_if(r.randint(0, nest))
            s.stmts(a, nest + 1, loops, fidx, budget)
            a.end()
        elif k < 0.26 and loops < 3:
            ctr = loops
            a.const(r.randint(1, 4)).lset(ctr)
            a.loop()
            s.stmts(a, nest + 1, loops + 1, fidx, budget)
            a.lget(ctr).const(1).raw(0x6B).lset(ctr).lget(ctr).br_if(0)
            a.end()
        elif k < 0.30 and loops < 3:        # an unconditional back edge with a data-dependent exit
            a.block().loop()
            s.stmts(a, nest + 2, loops + 1, fidx, budget)
            rand_value(a)
            a.const(7).raw(0x71).raw(0x45).br_if(1)
            a.br(0)
            a.end().end()
        elif k < 0.35:                      # br_table, sometimes with no target but the default
            m = r.randint(2, 4)
            for _ in range(m):
                a.block()
            rand_value(a)
            a.const(7).raw(0x71)
            a.br_table([r.randint(0, m - 1) for _ in range(r.choice([0, 1, 2, 3, 4]))], r.randint(0, m - 1))
            for j in range(m):
                a.end()
                s.stmts(a, nest + m - j - 1, loops, fidx, budget)
        elif k < 0.45 and fidx + 1 < s.nfun:
            a.call(s.nimp + r.randint(fidx + 1, s.nfun - 1))
        elif k < 0.50:
            a.call(r.randint(0, s.nimp - 1))
        elif k < 0.58 and s.tsize:
            rand_value(a)
            a.const(s.tsize + 1).raw(0x70)
            a.call_indirect()
        elif k < 0.64:
            cl = []
            if r.random() < .7:
                cl.append(('catch', r.randint(0, s.ntags - 1), r.randint(0, nest)))
            if r.random() < .5:
                cl.append(('catch', r.randint(0, s.ntags - 1), r.randint(0, nest)))
            if r.random() < .5:
                cl.append(('catch_all', r.randint(0, nest)))
            a.try_table(cl)
            s.stmts(a, nest + 1, loops, fidx, budget)
            if r.random() < .6:
                a.throw(r.randint(0, s.ntags - 1))
            a.end()
        elif k < 0.67:
            a.throw(r.randint(0, s.ntags - 1))
        elif k < 0.71:
            rand_value(a)
            rand_value(a)
            a.const(3).raw(0x71).raw(0x6E).raw(0x1A)      # a division that traps sometimes
        elif k < 0.74:
            rand_value(a)
            a.const(0x1FFFF).raw(0x71).load().raw(0x1A)   # a load that traps sometimes
        elif k < 0.76:
            rand_value(a)
            rand_value(a)
            rand_value(a)
            a.raw(0x1B).raw(0x1A)
        elif k < 0.77:
            a.raw(0x00) if r.random() < .3 else a.raw(0x01)
        elif k < 0.79:
            a.raw(0x0F)
        elif k < 0.93:
            s.ref_stmt(a, nest, loops, fidx, budget)
        else:
            a.raw(0x01)

    # -- reference values: local 4 is (ref null 0), local 5 eqref, local 6 exnref. Every idiom
    # leaves the operand stack as it found it, so a branch of the others never carries a value.
    def any_func(s):
        return s.r.randint(0, s.nimp + s.nfun - 1)

    def set_funcref(s, a):
        if s.r.random() < .25:
            a.ref_null(0)
        else:
            a.ref_func(s.any_func())
        a.lset(4)

    def set_eqref(s, a):
        if s.r.random() < .25:
            a.ref_null(H_EQ)
        else:
            rand_value(a)
            a.ref_i31()
        a.lset(5)

    def exit_when_counted_out(s, a):
        """Counts local 3 down and leaves the loop (depth 1: the block around it) at zero."""
        a.lget(3).const(1).raw(0x6B).lset(3).lget(3).raw(0x45).br_if(1)

    def ref_stmt(s, a, nest, loops, fidx, budget):
        r = s.r
        k = r.randrange(16)
        if k == 0:
            s.set_funcref(a)
        elif k == 1:
            s.set_eqref(a)
        elif k == 2:        # br_on_null to an enclosing construct, decided by the data
            if r.random() < .6:
                s.set_funcref(a)
            a.block()
            s.stmts(a, nest + 1, loops, fidx, budget)
            a.lget(4).br_on_null(r.randint(0, nest)).raw(0x1A)
            s.stmts(a, nest + 1, loops, fidx, budget)
            a.end()
        elif k == 3:        # br_on_non_null carries the reference to the end of its block
            if r.random() < .6:
                s.set_funcref(a)
            a.block(BT_REF_FUNC0).lget(4).br_on_non_null(0).ref_func(s.any_func()).end().raw(0x1A)
        elif k in (4, 5):   # br_on_cast and br_on_cast_fail on the eqref, to a type chosen at random
            if r.random() < .6:
                s.set_eqref(a)
            to = r.choice([H_I31, H_STRUCT, H_NONE, H_EQ])
            flags = r.choice([1, 3])        # the source is nullable; the target is or is not
            a.block(BT_EQREF).lget(5)
            if k == 4:
                a.br_on_cast(0, flags, H_EQ, to).raw(0x1A).ref_null(H_EQ)
            else:
                a.br_on_cast_fail(0, flags, H_EQ, to)
            a.end().raw(0x1A)
        elif k == 6:        # casts that V8 settles while it compiles: the stack type says the answer
            s.static_cast(a)
        elif k == 7:        # a loop whose back edge is a br_on_* V8 settles while it compiles
            s.static_loop(a)
        elif k in (8, 9):   # call_ref: a function, an import, or null (a trap)
            if r.random() < .6:
                s.set_funcref(a)
            a.lget(4).call_ref(0)
        elif k in (10, 11):  # catch_ref and catch_all_ref, and throw_ref of what they caught
            cl = []
            for _ in range(r.randint(1, 3)):
                if r.random() < .6:
                    cl.append(('catch_ref', r.randint(0, s.ntags - 1), 0))
                else:
                    cl.append(('catch_all_ref', 0))
            a.block(BT_EXNREF).try_table(cl)
            s.stmts(a, 0, loops, fidx, budget)      # nest 0: nothing in it may branch out of the wrapper
            if r.random() < .7:
                a.throw(r.randint(0, s.ntags - 1))
            a.end().ref_null(H_EXN).end().lset(6)
            if r.random() < .6:
                a.lget(6).throw_ref()
        elif k == 12:       # a rethrow of what an earlier catch kept, or of nothing: a trap
            a.lget(6).throw_ref()
        elif k in (13, 14):
            if r.random() < .6:
                s.set_funcref(a)
            a.lget(4).raw(REF_IS_NULL).if_()
            s.stmts(a, nest + 1, loops, fidx, budget)
            a.else_()
            s.stmts(a, nest + 1, loops, fidx, budget)
            a.end()
        else:
            a.lget(5).raw(REF_IS_NULL).raw(0x1A)

    def static_cast(s, a):
        r = s.r
        v = r.randint(0, 99)
        k = r.randrange(8)
        if k == 0:          # br_on_cast of an i31 to struct: never taken
            a.block(BT_EQREF).const(v).ref_i31().br_on_cast(0, 1, H_EQ, H_STRUCT).end().raw(0x1A)
        elif k == 1:        # br_on_cast of an i31 to i31: always taken
            a.block(BT_REF_I31).const(v).ref_i31()
            if r.random() < .5:
                a.br_on_cast(0, 0, H_I31, H_I31)
            else:
                a.br_on_cast(0, 1, H_EQ, H_I31)
            a.raw(0x1A).const(v).ref_i31().end().raw(0x1A)
        elif k == 2:        # br_on_cast_fail of an i31 to struct: always taken
            a.block(BT_EQREF).const(v).ref_i31().br_on_cast_fail(0, 1, H_EQ, H_STRUCT).raw(0x1A).ref_null(H_EQ)
            a.end().raw(0x1A)
        elif k == 3:        # br_on_cast_fail of an i31 to i31: never taken
            a.block(BT_EQREF).const(v).ref_i31().br_on_cast_fail(0, 1, H_EQ, H_I31).end().raw(0x1A)
        elif k == 4:        # br_on_non_null of a function: always taken
            a.block(BT_REF_FUNC0).ref_func(s.any_func()).br_on_non_null(0).ref_func(s.any_func())
            a.end().raw(0x1A)
        elif k == 5:        # br_on_null of a function: never taken
            a.block().ref_func(s.any_func()).br_on_null(0).raw(0x1A).end()
        elif k == 6:        # a null of a type that only null has: the answer depends on the target alone
            a.block(BT_EQREF).ref_null(H_NONE).br_on_cast(0, 1 | r.choice([0, 2]), H_EQ, H_I31)
            a.raw(0x1A).ref_null(H_EQ).end().raw(0x1A)
        else:
            a.block(BT_EQREF).ref_null(H_NONE).br_on_cast_fail(0, 1 | r.choice([0, 2]), H_EQ, H_I31)
            a.raw(0x1A).ref_null(H_EQ).end().raw(0x1A)

    def static_loop(s, a):
        r = s.r
        v = r.randint(0, 99)
        a.const(r.randint(2, 4)).lset(3)
        a.block()
        k = r.randrange(3)
        if k == 0:
            a.ref_func(s.any_func()).loop(BT_LOOP_FUNC).raw(0x1A)
            s.exit_when_counted_out(a)
            a.ref_func(s.any_func()).br_on_non_null(0)
        elif k == 1:
            a.const(v).ref_i31().loop(BT_LOOP_I31).raw(0x1A)
            s.exit_when_counted_out(a)
            a.const(v).ref_i31().br_on_cast(0, 0, H_I31, H_I31).raw(0x1A)
        else:
            a.ref_null(H_EQ).loop(BT_LOOP_EQ).raw(0x1A)
            s.exit_when_counted_out(a)
            a.const(v).ref_i31().br_on_cast_fail(0, 1, H_EQ, H_STRUCT).raw(0x1A)
        a.end().end()

    def func(s, fidx):
        a = Asm()
        budget = [s.r.randint(3, 14)]
        s.stmts(a, 0, 0, fidx, budget)
        if s.r.random() < .15 and fidx + 1 < s.nfun:
            a.return_call(s.nimp + s.r.randint(fidx + 1, s.nfun - 1))
        elif s.r.random() < .08 and s.tsize:
            rand_value(a)
            a.const(s.tsize + 1).raw(0x70)
            a.return_call_indirect()
        elif s.r.random() < .08:
            # A function after this one, an import or null, so that no tail call loop runs until the fuel is gone.
            roll = s.r.random()
            if roll < .15:
                a.ref_null(0)
            elif roll < .35 or fidx + 1 >= s.nfun:
                a.ref_func(s.r.randint(0, s.nimp - 1))
            else:
                a.ref_func(s.nimp + s.r.randint(fidx + 1, s.nfun - 1))
            a.lset(4).lget(4).return_call_ref(0)
        return bytes(a.b)


def make_world(seed, fuel, host_p=0.5, log=None, host_is_native=False):
    """`log`, when given, gets one list of host actions per host call, in call order:
    ('mem', a, b), ('reenter', instance number, function index, propagate), ('throw',).
    `host_is_native`: the hosts are not JavaScript, so no JavaScript frame is below a
    function that a host calls and the caller of a re-entry is none."""
    rng = random.Random(seed)
    hrng = random.Random(seed ^ 0x5A5A)
    w = World(fuel=fuel, max_depth=rng.choice([6, 12, 40]))
    mods = []
    for mi in range(2):
        nimp = 3 if mi == 0 else 2
        nfun = rng.randint(3, 6)
        tsize = rng.randint(2, nfun + 1)
        g = Gen(rng, nimp, nfun, tsize)
        bodies = [g.func(i) for i in range(nfun)]
        # A table entry may be an import: a host function or a function of another instance.
        table = [rng.randint(0, nimp + nfun - 1) for _ in range(tsize)]
        mods.append(parse_module(build_module([('h', 'x%d' % i) for i in range(nimp)], bodies, table, 2)))
    targets = []        # (instance, function index) the host may re-enter

    open_calls = []

    def emit(op):
        if log is not None:
            open_calls[-1].append(op)

    def entry(fn):
        """The function as an import: one log entry per call."""
        if log is None:
            return fn

        def logged(w, inst, pc):
            cur = []
            log.append(cur)
            open_calls.append(cur)
            try:
                fn(w, inst, pc)
            finally:
                open_calls.pop()
        return logged

    def h_rand(w, inst, pc):
        a, b = hrng.getrandbits(32), hrng.getrandbits(32)
        struct.pack_into('<I', inst.mem, 0, a)
        struct.pack_into('<I', inst.mem, 4, b)      # perturbs the Wasm PRNG
        emit(('mem', a, b))

    def h_reenter(w, inst, pc):
        h_rand(w, inst, pc)
        if hrng.random() < host_p:
            tgt = hrng.choice(targets)
            caller = hrng.getrandbits(16)
            try:
                w.call_export(tgt[0], tgt[1], caller=None if host_is_native else caller)
            except InFlight as e:
                prop = e.kind == 'term' or hrng.random() >= .6
                emit(('reenter', tgt[0].no, tgt[1], prop))
                if prop:
                    raise           # a termination cannot be caught; otherwise the host lets it go
                return
            emit(('reenter', tgt[0].no, tgt[1], False))

    def h_throw(w, inst, pc):
        h_rand(w, inst, pc)
        if hrng.random() < .4:
            emit(('throw',))
            raise InFlight('host')
        if hrng.random() < .3:
            h_reenter(w, inst, pc)

    i2 = w.instantiate(mods[1], [('host', entry(h_throw)), ('host', entry(h_reenter))])
    i1 = w.instantiate(mods[0], [('host', entry(h_rand)), ('host', entry(h_reenter)), ('wasm', i2, 2)])
    for inst in (i1, i2):
        targets += [(inst, inst.mod.nimports + k) for k in range(len(inst.mod.funcs))]
    return w, mods, targets, hrng, entry(h_throw), entry(h_reenter)


def run_case(seed, fuel):
    w, mods, targets, hrng, h_throw, h_reenter = make_world(seed, fuel)
    stopped = False
    for k in range(4):
        if k == 2 and hrng.random() < .5:   # an instance made later: records between decisions
            i3 = w.instantiate(mods[1], [('host', h_throw), ('host', h_reenter)])
            targets.extend((i3, i3.mod.nimports + j) for j in range(len(i3.mod.funcs)))
        tgt = hrng.choice(targets)
        try:
            w.call_export(tgt[0], tgt[1])
        except InFlight as e:
            if e.kind == 'term':
                stopped = True
                break
    seq, status, notes = decode(w.st.final())
    return w, seq, status, stopped


def fuzz(n, first=0, verbose=True):
    """Returns (failures, totals). Prints at most five mismatches."""
    bad = 0
    tot = dict(worlds=0, instr=0, decisions=0, records=0, words=0, stops=0, traps=0, kinds={}, ops={})

    def onalarm(*a):
        raise TimeoutError()
    if hasattr(signal, 'SIGALRM'):
        signal.signal(signal.SIGALRM, onalarm)
    for seed in range(first, first + n):
        fuel = random.Random(seed).choice([40, 200, 5000, 50000])
        if hasattr(signal, 'alarm'):
            signal.alarm(20)
        try:
            w, seq, status, stopped = run_case(seed, fuel)
        except TimeoutError:
            print('TIMEOUT seed', seed, 'fuel', fuel)
            bad += 1
            continue
        finally:
            if hasattr(signal, 'alarm'):
                signal.alarm(0)
        ok = seq == w.truth and status == 'ok' and seq.enters == w.enters
        if not ok:
            bad += 1
            if bad <= 5 and verbose:
                d = next((i for i, (a, b) in enumerate(zip(seq, w.truth)) if a != b), min(len(seq), len(w.truth)))
                print('MISMATCH seed', seed, 'fuel', fuel, 'status', status, 'decoded', len(seq),
                      'truth', len(w.truth), 'first difference at', d, 'decoded', seq[d:d + 2], 'truth', w.truth[d:d + 2])
        words = w.st.final()
        tot['worlds'] += 1
        tot['instr'] += len(w.truth)
        tot['decisions'] += w.st.decisions
        tot['records'] += w.st.records
        tot['words'] += len(words)
        tot['stops'] += stopped
        for inst_no, fi, pc in w.truth:
            mod = w.insts[inst_no - 1].mod
            code = mod.funcs[fi - mod.nimports].ops[pc].code
            tot['ops'][code] = tot['ops'].get(code, 0) + 1
        for clause_kind, n in w.hits.items():
            tot['ops'][clause_kind] = tot['ops'].get(clause_kind, 0) + n
        for x in words:
            if is_record(x):
                kind = header(x)[0]
                tot['kinds'][kind] = tot['kinds'].get(kind, 0) + 1
    return bad, tot


# Opcodes that a run of the fuzzer must have executed, so that a change to the generator cannot
# silently stop covering them.
REQUIRED_OPS = {REF_NULL: 'ref.null', REF_FUNC: 'ref.func', REF_I31: 'ref.i31', REF_IS_NULL: 'ref.is_null',
                BR_ON_NULL: 'br_on_null', BR_ON_NON_NULL: 'br_on_non_null', BR_ON_CAST: 'br_on_cast',
                BR_ON_CAST_FAIL: 'br_on_cast_fail', CALL_REF: 'call_ref', RETURN_CALL_REF: 'return_call_ref',
                THROW_REF: 'throw_ref'}


REQUIRED_CLAUSES = ('catch', 'catch_ref', 'catch_all', 'catch_all_ref')


def missing_coverage(tot):
    """Names of the reference instructions and clause kinds that no world of the run executed."""
    out = [name for code, name in REQUIRED_OPS.items() if not tot['ops'].get(code)]
    return out + [k for k in REQUIRED_CLAUSES if not tot['ops'].get(k)]


def report(tot):
    """Prints the measurement: stream bytes per executed instruction (not asserted)."""
    instr = max(1, tot['instr'])
    ref_ops = ', '.join('%s %d' % (name, tot['ops'].get(code, 0)) for code, name in REQUIRED_OPS.items())
    print('executed: %s' % ref_ops)
    print('landings by clause: %s' % ', '.join('%s %d' % (k, tot['ops'].get(k, 0)) for k in REQUIRED_CLAUSES))
    print('worlds %d, executed instructions %d, decisions %d, records %d, clean terminations %d' %
          (tot['worlds'], tot['instr'], tot['decisions'], tot['records'], tot['stops']))
    print('stream words %d = %d bytes: %.3f bytes per executed instruction (%.3f decisions per instruction)' %
          (tot['words'], 8 * tot['words'], 8 * tot['words'] / instr, tot['decisions'] / instr))


def main(argv):
    n = int(argv[1]) if len(argv) > 1 else 3000
    first = int(argv[2]) if len(argv) > 2 else 0
    bad, tot = fuzz(n, first)
    print('cases', n, 'first seed', first, 'mismatches', bad)
    report(tot)
    return bad


if __name__ == '__main__':
    sys.exit(1 if main(sys.argv) else 0)
