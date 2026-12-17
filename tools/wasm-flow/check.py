#!/usr/bin/env python3
"""Checks the Wasm flow model: the writer, the hand cases and a fixed-seed fuzz run.

`make wasm-flow-check` runs the short form. Run it long with, for example:

    python3 tools/wasm-flow/check.py --cases 30000 --seed 1000

The V8 patch (browser/integration/brave/patches/v8/0030-*.patch) must write what
executor.py writes and must read back what decoder.py reads. See the README beside
this file.
"""
import argparse
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import cases
import executor
import fuzz
import golden
import stream
from decoder import decode
from stream import Stream, decisions_of, is_record


HEADER_WORDS = len(Stream().final())     # stream_begin: its header and four words


def check_writer():
    """The word layout against a plain list of bits, for every width and around every boundary."""
    rng = random.Random(7)
    for width in range(1, 25):
        for total in list(range(0, 130, 1)) + [61 * 2 + 1, 62 * 3, 62 * 3 + 1]:
            s = Stream()
            ref = []
            n = 0
            while n < total:
                w = min(width, total - n)
                v = rng.getrandbits(w)
                s.bits(v, w)
                ref += [v >> i & 1 for i in range(w - 1, -1, -1)]
                n += w
            got = []
            for word in s.final()[HEADER_WORDS:]:
                assert not is_record(word)
                got += decisions_of(word)
            assert got == ref, (width, total)
            body = s.final()[HEADER_WORDS:]
            for word in body[:-1]:
                assert word >> 62 == 1, 'a stored word but the last holds 62 decisions'
            if total and total % 62 == 0:
                assert body[-1] >> 62 == 1      # a full word stays until another decision arrives
    s = Stream()
    s.bit(1)
    s.record(0x02, 0, [5])
    s.bit(0)
    assert s.final()[HEADER_WORDS:] == [0b11, 1 << 63 | 0x02 << 56 | 1 << 48, 5, 0b10], s.final()
    print('writer: word layout, boundaries at 62 decisions for widths 1 to 24: ok')


def check_mutants():
    """The checks must notice a writer that is wrong in a way the instruction sequence does not show.

    Each mutant is a change to the model's writer; a run of the fuzzer or a decode must fail. If one
    of these passed, the check would not be looking at the thing it names."""
    failures = []

    def fuzz_finds_difference(seeds=range(0, 12)):
        for seed in seeds:
            w, seq, status, _ = fuzz.run_case(seed, 5000)
            if status != 'ok' or seq != w.truth or seq.enters != w.enters:
                return True
        return False

    assert not fuzz_finds_difference(), 'the unmutated model must pass'

    # 1. wasm_enter names the wrong bytecode offset of its caller.
    real_rec = executor.World.rec

    def wrong_caller(self, kind, payload, *words):
        if kind == stream.KIND_WASM_ENTER:
            words = (words[0] ^ 1,)
        real_rec(self, kind, payload, *words)
    executor.World.rec = wrong_caller
    try:
        if not fuzz_finds_difference():
            failures.append('a wrong wasm_enter caller offset')
    finally:
        executor.World.rec = real_rec

    # 2. a blob whose last word is padded with something other than zeros.
    real_blob = Stream.blob

    def padded_with_ones(self, kind, data):
        self.blobs += 1
        self.record(stream.KIND_BLOB_BEGIN, kind, [self.blobs, len(data)])
        for i in range(0, len(data), stream.BLOB_DATA_MAX):
            chunk = data[i:i + stream.BLOB_DATA_MAX]
            padded = chunk + b'\xff' * (-len(chunk) % 8)
            self.record(stream.KIND_BLOB_DATA, len(chunk),
                        list(stream.struct.unpack('<%dQ' % (len(padded) // 8), padded)))
        self.record(stream.KIND_BLOB_END, 0)
        return self.blobs
    Stream.blob = padded_with_ones
    try:
        w, seq, status, _ = fuzz.run_case(0, 5000)
        if not status.startswith('decode error'):
            failures.append('blob padding that is not zero')
    finally:
        Stream.blob = real_blob

    # 3. stream_begin that leaves out the bit that says Wasm is covered.
    real_covers = stream.COVERS_WASM
    stream.COVERS_WASM = 0
    try:
        w, seq, status, _ = fuzz.run_case(0, 5000)
        if not status.startswith('decode error'):
            failures.append('a stream_begin without the Wasm coverage bit')
    finally:
        stream.COVERS_WASM = real_covers

    # 4 and 5. JSPI: a wasm_suspend that names one Wasm frame too many, and a stack that
    # resumes without a wasm_resume. A decode of a scenario must fail on each.
    def jspi_decodes(name='jspi_frames'):
        sc = next(s for s in golden.jspi_scenarios() if s.name == name)
        w = golden.run_scenario(sc)
        seq, status, _ = decode(w.st.final())
        return status == 'ok' and seq == w.truth

    assert jspi_decodes(), 'the unmutated JSPI scenario must decode'

    def one_frame_too_many(self, kind, payload, *words):
        if kind == stream.KIND_WASM_SUSPEND:
            words = (words[0] + 1,)
        real_rec(self, kind, payload, *words)

    def no_resume(self, kind, payload, *words):
        if kind != stream.KIND_WASM_RESUME:
            real_rec(self, kind, payload, *words)
    for name, mutant in (('a wasm_suspend with one Wasm frame too many', one_frame_too_many),
                         ('a resumption without wasm_resume', no_resume)):
        executor.World.rec = mutant
        try:
            if jspi_decodes():
                failures.append(name)
        finally:
            executor.World.rec = real_rec

    if failures:
        print('mutants: NOT noticed: %s' % ', '.join(failures))
        return False
    print('mutants: a wrong wasm_enter caller, blob padding that is not zero, a missing Wasm coverage bit, '
          'a wrong frame count in wasm_suspend and a missing wasm_resume are noticed')
    return True


def check_patch_copy():
    """The cctest data in the V8 patch is what golden.py writes now."""
    root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    patch_dir = os.path.join(root, 'browser', 'integration', 'brave', 'patches', 'v8')
    patches = sorted(f for f in os.listdir(patch_dir) if f.startswith('0030-'))
    if not patches:
        print('golden: no 0030 patch yet, the cctest data is not compared')
        return True
    with open(os.path.join(patch_dir, patches[0])) as f:
        copy = golden.patch_copy(f.read())
    if copy is None:
        print('golden: %s does not add test/cctest/wasm/test-reb-wasm-flow-data.h' % patches[0])
        return False
    if copy != golden.render():
        print('golden: the cctest data in %s differs from what golden.py writes; regenerate it' % patches[0])
        return False
    print('golden: the cctest data in %s is what golden.py writes' % patches[0])
    return True


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--cases', type=int, default=300, help='random worlds (default 300)')
    ap.add_argument('--seed', type=int, default=0, help='first seed (default 0)')
    args = ap.parse_args(argv)
    check_writer()
    ok = cases.all_cases()
    ok &= check_mutants()
    bad, tot = fuzz.fuzz(args.cases, args.seed)
    print('fuzz: %d worlds from seed %d, %d mismatches' % (args.cases, args.seed, bad))
    fuzz.report(tot)
    missing = fuzz.missing_coverage(tot) if args.cases >= 300 else []
    if missing:
        print('fuzz: no world executed %s; the generator no longer covers them' % ', '.join(missing))
        ok = False
    hand, fuzzed = golden.all_scenarios()
    print('golden: %d hand scenarios and %d random worlds for the V8 cctests: decoder and interpreter agree'
          % (len(hand), len(fuzzed)))
    shipped = check_patch_copy()
    return 0 if ok and not bad and shipped else 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
