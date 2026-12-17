"""Hand-made cases. Each one decodes back to the executed sequence from the stream
alone. The ablation cases remove one element from the stream and show two
executions with different instruction sequences then leave identical words."""
# ruff: noqa: F403, F405  (opcode and record-kind constants are star-imported on purpose)
import sys

from decoder import decode
from executor import *
from stream import *
from wasmmod import *


def run(bodies, imports, bind_fn, entry, fuel=10 ** 6, max_depth=40, table=(), ntags=2, calls=1):
    w = World(fuel=fuel, max_depth=max_depth)
    m = parse_module(build_module([('h', 'i%d' % i) for i in range(imports)], bodies, list(table), ntags))
    inst = w.instantiate(m, bind_fn(w))
    for _ in range(calls):
        try:
            w.call_export(inst, entry)
        except InFlight as e:
            if e.kind == 'term':
                break
    return w


def decode_ok(w):
    seq, status, notes = decode(w.st.final())
    return seq == w.truth and status == 'ok', status


def check(name, w):
    ok, status = decode_ok(w)
    print('%-38s decode==truth: %-5s status=%s instr=%d decisions=%d records=%d' %
          (name, ok, status, len(w.truth), w.st.decisions, w.st.records))
    return ok


def sig(w):
    """The words after the last registration: module bytes may differ between the variants."""
    return tuple(w.st.final()[w.mark:])


def ambiguous(ablate, mk):
    """mk(variant) -> World; the two variants execute different instruction sequences."""
    ABL.clear()
    full_differ = sig(mk('A')) != sig(mk('B'))
    ABL.update(ablate)
    wa, wb = mk('A'), mk('B')
    same = sig(wa) == sig(wb)
    ABL.clear()
    differ = wa.truth != wb.truth
    needed = differ and same and full_differ
    print('  ablate %-30s truths differ=%s, words identical without it=%s, words differ with it=%s => %s' %
          (','.join(sorted(ablate)), differ, same, full_differ, 'NEEDED' if needed else 'NOT SHOWN'))
    return needed


def nothing(w):
    return []


def all_cases():
    ok = True

    # C1: an empty loop, interrupted after different numbers of iterations
    loop = [bytes(Asm().loop().br(0).end().b)]
    ok &= check('C1 empty loop, interrupt', run(loop, 0, nothing, 0, fuel=50))
    ok &= ambiguous({'tick_br'}, lambda v: run(loop, 0, nothing, 0, fuel=50 if v == 'A' else 80))

    # C2: decision-free recursion, stack overflow at depth 6 and at depth 12
    rec = [bytes(Asm().call(0).b)]
    ok &= check('C2 recursion overflow', run(rec, 0, nothing, 0, max_depth=6))
    ok &= ambiguous({'tick_entry', 'depth', 'unwind_n'},
                    lambda v: run(rec, 0, nothing, 0, max_depth=6 if v == 'A' else 12))

    # C3: two host calls at one site; the host re-enters on call #1 or on call #2
    def mk3(v):
        f = bytes(Asm().call(0).b)                      # f = call h
        k = bytes(Asm().call(1).call(1).b)              # k = call f; call f
        g = bytes(Asm().const(1).if_().end().b)         # g = if (1) {}

        def binds(w):
            cnt = [0]

            def h(w, inst, pc):
                cnt[0] += 1
                if cnt[0] == (1 if v == 'A' else 2):
                    w.call_export(inst, 3, caller=pc)
            return [('host', h)]
        return run([f, k, g], 1, binds, 2)
    ok &= check('C3 re-entry in call #1', mk3('A'))
    ok &= check('C3 re-entry in call #2', mk3('B'))

    # C3b: the host throws on call #2 or on call #1; the caller has a try_table
    def mk3b(v):
        f = bytes(Asm().call(0).call(0).b)
        k = bytes(Asm().try_table([('catch', 0, 0)]).call(1).end().b)

        def binds(w):
            cnt = [0]

            def h(w, inst, pc):
                cnt[0] += 1
                if cnt[0] == (2 if v == 'A' else 1):
                    raise InFlight('wasm', (inst.no, 0))
            return [('host', h)]
        return run([f, k], 1, binds, 2)
    ok &= check('C3b host throws on call #2', mk3b('A'))
    ok &= check('C3b host throws on call #1', mk3b('B'))
    ok &= ambiguous({'sep'}, mk3b)

    # C4: an unconditional tail-call loop entered from a Wasm frame
    f0, f1, fe = (bytes(Asm().return_call(1).b), bytes(Asm().return_call(0).b), bytes(Asm().call(0).b))
    ok &= check('C4 tail-call loop, interrupt', run([f0, f1, fe], 0, nothing, 2, fuel=30))
    ok &= ambiguous({'tick_entry'}, lambda v: run([f0, f1, fe], 0, nothing, 2, fuel=30 if v == 'A' else 52))

    # C5: a br_table with no target but the default, back to its loop: only the symbol counts
    c5 = [bytes(Asm().loop().const(0).br_table([], 0).end().b)]
    ok &= check('C5 br_table loop, interrupt', run(c5, 0, nothing, 0, fuel=40))
    ok &= ambiguous({'bt1'}, lambda v: run(c5, 0, nothing, 0, fuel=40 if v == 'A' else 70))

    # C6: a tail call from a frame the host called: wasm_enter is written again
    t0, t1 = bytes(Asm().return_call(1).b), bytes(Asm().const(1).if_().end().b)
    ok &= check('C6 tail call from a host frame', run([t0, t1], 0, nothing, 0))

    # C7: a host exception caught by a try_table of the caller
    inner = bytes(Asm().call(0).b)
    outer = bytes(Asm().try_table([('catch', 0, 0)]).call(1).end().const(1).if_().end().b)

    def b7(w):
        def h(w, inst, pc):
            raise InFlight('wasm', (inst.no, 0))
        return [('host', h)]
    ok &= check('C7 host throw caught by try_table', run([inner, outer], 1, b7, 2))

    # C8: no clause matches in the inner try_table, the outer catch_all takes it; and an uncaught one
    inner = bytes(Asm().try_table([('catch', 1, 0)]).throw(0).end().b)
    outer = bytes(Asm().try_table([('catch_all', 0)]).call(0).end().const(1).if_().end().b)
    ok &= check('C8 no match, then catch_all', run([inner, outer], 0, nothing, 1))
    ok &= check('C8 uncaught, host catches', run([inner], 0, nothing, 0))

    # C9: one instruction passes once and then traps, with no decision between the two
    g = bytes(Asm().const(8).load().lset(0).const(8).lget(0).const(1).raw(0x6A).store()
              .const(7).const(1).lget(0).raw(0x6B).raw(0x6E).raw(0x1A).b)

    def mk9(v):
        pre = Asm().const(8).const(1).store() if v == 'B' else Asm()
        return run([g, bytes(pre.call(0).call(0).b)], 0, nothing, 1)
    ok &= check('C9 pass then trap, same site (A)', mk9('A'))
    ok &= check('C9 trap on the first pass (B)', mk9('B'))
    ok &= ambiguous({'tick_entry', 'sep'}, mk9)

    # C10: br_table with one target and with thousands of targets, and a host-bound import
    # table of 3000 targets (a symbol of 12 bits that crosses word boundaries)
    def table_body(n, pick):
        a = Asm()
        for _ in range(n + 1):
            a.block()
        a.const(pick).br_table(list(range(n)), n)
        for _ in range(n + 1):
            a.end()
        return bytes(a.b)
    for n, pick in ((1, 0), (1, 5), (3000, 0), (3000, 2999), (3000, 100000)):
        ok &= check('C10 br_table %d targets, index %d' % (n, pick), run([table_body(n, pick)], 0, nothing, 0))

    # C11: instances come and go between calls; one module serves two instances, and a
    # cross-instance import is a direct Wasm-to-Wasm call (and an import call returns with a bit)
    w = World()
    m2 = parse_module(build_module([], [bytes(Asm().const(1).if_().end().b)], [], 2))
    i2 = w.instantiate(m2, [])
    m1 = parse_module(build_module([('h', 'x')], [bytes(Asm().call(0).call(0).b)], [], 2))
    i1 = w.instantiate(m1, [('wasm', i2, 0)])
    w.call_export(i1, 1)
    i3 = w.instantiate(m2, [])      # same module bytes: a new instance, no second module record
    w.call_export(i3, 0)
    w.call_export(i1, 1)
    ok &= check('C11 instances between calls', w)
    ok &= (len(w.module_numbers) == 2)

    # C12: 600 imports continue the wasm_instance record
    w = World()
    imps = [('h', 'i%d' % i) for i in range(600)]
    callee = parse_module(build_module([], [bytes(Asm().const(1).if_().end().b)], [], 2))
    ic = w.instantiate(callee, [])
    m = parse_module(build_module(imps, [bytes(Asm().call(7).call(599).call(300).b)], [], 2))
    binds = [('host', lambda w, inst, pc: None)] * 600
    binds[599] = ('wasm', ic, 0)
    binds[300] = ('wasm', ic, 0)
    inst = w.instantiate(m, binds)
    w.call_export(inst, 600)
    ok &= check('C12 600 imports', w)
    print('ALL OK' if ok else 'FAILURES')
    return ok


if __name__ == '__main__':
    sys.exit(0 if all_cases() else 1)
