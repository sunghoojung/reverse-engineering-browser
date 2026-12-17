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
        else:
            a.raw(0x01)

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
    tot = dict(worlds=0, instr=0, decisions=0, records=0, words=0, stops=0, traps=0, kinds={})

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
        ok = seq == w.truth and status == 'ok'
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
        for x in words:
            if is_record(x):
                kind = header(x)[0]
                tot['kinds'][kind] = tot['kinds'].get(kind, 0) + 1
    return bad, tot


def report(tot):
    """Prints the measurement: stream bytes per executed instruction (not asserted)."""
    instr = max(1, tot['instr'])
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
