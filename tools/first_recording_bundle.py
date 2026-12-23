"""Makes the bundle that tools/first-real-recording.py serves with bundle.html.

It has the shape obfuscators give one: a rotated table of strings, names without
meaning, flattened control flow and code that never runs. The text is the same
every time, so two runs of the page can be compared, and at 2.5 MB it is better
made than stored.
"""
import base64
import random

MODULES = 2600
TURN = 137


def make_bundle(modules=MODULES):
    pick = random.Random(1999)
    words = [base64.b64encode(pick.randbytes(pick.randrange(6, 24))).decode() for _ in range(modules)]
    words += ["length", "charCodeAt", "push"]
    names = {word: at for at, word in enumerate(words)}
    # The page turns the table back before it reads from it.
    table = words[-TURN:] + words[:-TURN]

    def text(word):
        return f"_0x4a({hex(names[word] + 0x1f3)})"

    out = ["var _0x3b=[" + ",".join(f'"{word}"' for word in table) + "];",
           "(function(_0x1,_0x2){while(--_0x2){_0x1.push(_0x1.shift());}})(_0x3b,", f"{TURN + 1});",
           "function _0x4a(_0x1){return _0x3b[_0x1-0x1f3];}\n", "var _0x5c={"]
    for at in range(modules):
        out.append(module(pick, at, words[at], text))
    out.append("};var _0x6d={},_0x7e=[],_0x8f=0;"
               "function _0x9a(_0x1){if(_0x6d[_0x1])return _0x6d[_0x1].value||0;var _0xm=_0x6d[_0x1]={seed:seed,value:0};"
               "_0x5c[_0x1](_0xm,_0x9a,_0x7e);return _0xm.value;}"
               f"for(var _0xz=0;_0xz<{modules};_0xz++)_0x8f=(_0x8f*31+_0x9a(_0xz))%1000003;"
               "answer(step(_0x8f,_0x7e.length),step(_0x8f,Math.floor(Math.random()*1000)));\n")
    return "".join(out)


def module(pick, at, word, text):
    """One module: five steps in a shuffled order behind a dispatcher, and three dead functions."""
    order = list(range(5))
    pick.shuffle(order)
    a, b, c = (pick.randrange(1, 1 << 16) for _ in range(3))
    needs = pick.randrange(at) if at else None
    steps = [
        f"_0xa=(_0xa^{hex(a)})%0xf4243;",
        f"for(var _0xi=0x0;_0xi<{pick.randrange(3, 9)};_0xi++){{_0xa=(_0xa*0x1f+{hex(b)}+_0xi)%0xf4243;}}",
        f"_0xa=(_0xa+{text(word)}[{text('length')}]*{text(word)}[{text('charCodeAt')}](_0xa%0x6))%0xf4243;",
        ";" if needs is None else
        f"if((_0xa&0x7)===0x0){{_0xa=(_0xa+_0xr({needs}))%0xf4243;}}else{{_0xs[{text('push')}](_0xa&0xff);}}",
        f"_0xa=_0xa>{hex(c)}?_0xa-{hex(c)}:_0xa+{hex(c % 977)};",
    ]
    cases = "".join(f"case'{hex(order[k])}':{steps[k]}continue;" for k in pick.sample(range(5), 5))
    dead = "".join(
        f"function _0x{pick.randrange(1 << 20):x}(_0x1,_0x2){{return _0x1===_0x2?_0x1[{text('length')}]:"
        f"{{'{pick.randbytes(6).hex()}':_0x2+{hex(pick.randrange(1 << 24))},"
        f"'{pick.randbytes(6).hex()}':[_0x1,{pick.randrange(1 << 20)}]}};}}" for _ in range(3))
    flow = "|".join(hex(k) for k in order)
    return (f"{hex(at)}:function(_0xm,_0xr,_0xs){{{dead}var _0xa=_0xm.seed+{at},_0xo='{flow}'.split('|'),_0xk=0x0;"
            f"while(!![]){{switch(_0xo[_0xk++]){{{cases}}}break;}}_0xm.value=_0xa;}},\n")
