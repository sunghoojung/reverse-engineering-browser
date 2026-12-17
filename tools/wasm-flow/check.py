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
import fuzz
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


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--cases', type=int, default=300, help='random worlds (default 300)')
    ap.add_argument('--seed', type=int, default=0, help='first seed (default 0)')
    args = ap.parse_args(argv)
    check_writer()
    ok = cases.all_cases()
    bad, tot = fuzz.fuzz(args.cases, args.seed)
    print('fuzz: %d worlds from seed %d, %d mismatches' % (args.cases, args.seed, bad))
    fuzz.report(tot)
    return 0 if ok and not bad else 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
