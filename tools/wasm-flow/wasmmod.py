"""A small Wasm module builder and parser for the Wasm flow model.

This file is shared by the executor, which runs real module bytes with values,
and by the decoder, which only reads module bytes. The decoder never imports
the executor, so it cannot borrow the executor's answers.

The subset is what the model needs: i32 values, void functions, one memory, one
funcref table, tags without payload, and these control instructions: block,
loop, if, else, br, br_if, br_table, return, call, call_indirect, return_call,
return_call_indirect, try_table and throw. The legacy exception instructions
are covered by the engine tests in the V8 patch, which build real modules.
"""

# Opcodes (one byte each; the model has no prefixed opcodes).
UNREACHABLE, NOP, BLOCK, LOOP, IF, ELSE = 0x00, 0x01, 0x02, 0x03, 0x04, 0x05
THROW = 0x08
END, BR, BR_IF, BR_TABLE, RETURN = 0x0B, 0x0C, 0x0D, 0x0E, 0x0F
CALL, CALL_INDIRECT, RETURN_CALL, RETURN_CALL_INDIRECT = 0x10, 0x11, 0x12, 0x13
TRY_TABLE = 0x1F
I32_CONST = 0x41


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
        if (n == 0 and not b & 0x40) or (n == -1 and b & 0x40):
            out.append(b)
            return bytes(out)
        out.append(b | 0x80)


def rd_uleb(b, p):
    r = s = 0
    while True:
        x = b[p]
        p += 1
        r |= (x & 0x7F) << s
        s += 7
        if not x & 0x80:
            return r, p


def rd_sleb(b, p):
    r = s = 0
    while True:
        x = b[p]
        p += 1
        r |= (x & 0x7F) << s
        s += 7
        if not x & 0x80:
            if x & 0x40:
                r -= 1 << s
            return r, p


SIMPLE = {0x45, 0x46, 0x47, 0x49, 0x4B, 0x6A, 0x6B, 0x6C, 0x6E, 0x70, 0x71, 0x73, 0x76,
          0x1A, 0x1B, NOP, UNREACHABLE, RETURN}


class Asm:
    """Function body builder. Each method appends one instruction."""

    def __init__(s):
        s.b = bytearray()

    def raw(s, *bs):
        s.b += bytes(bs)
        return s

    def const(s, v):
        s.b.append(I32_CONST)
        s.b += sleb(v)
        return s

    def lget(s, i):
        s.b += bytes([0x20]) + uleb(i)
        return s

    def lset(s, i):
        s.b += bytes([0x21]) + uleb(i)
        return s

    def load(s, off=0):
        s.b += bytes([0x28, 2]) + uleb(off)
        return s

    def store(s, off=0):
        s.b += bytes([0x36, 2]) + uleb(off)
        return s

    def block(s):
        s.b += bytes([BLOCK, 0x40])
        return s

    def loop(s):
        s.b += bytes([LOOP, 0x40])
        return s

    def if_(s):
        s.b += bytes([IF, 0x40])
        return s

    def else_(s):
        s.b.append(ELSE)
        return s

    def end(s):
        s.b.append(END)
        return s

    def br(s, d):
        s.b += bytes([BR]) + uleb(d)
        return s

    def br_if(s, d):
        s.b += bytes([BR_IF]) + uleb(d)
        return s

    def br_table(s, ds, dflt):
        s.b.append(BR_TABLE)
        s.b += uleb(len(ds))
        for d in ds:
            s.b += uleb(d)
        s.b += uleb(dflt)
        return s

    def call(s, f):
        s.b += bytes([CALL]) + uleb(f)
        return s

    def call_indirect(s):
        s.b += bytes([CALL_INDIRECT, 0, 0])
        return s

    def return_call(s, f):
        s.b += bytes([RETURN_CALL]) + uleb(f)
        return s

    def return_call_indirect(s):
        s.b += bytes([RETURN_CALL_INDIRECT, 0, 0])
        return s

    def throw(s, tag):
        s.b += bytes([THROW]) + uleb(tag)
        return s

    def try_table(s, clauses):
        s.b += bytes([TRY_TABLE, 0x40]) + uleb(len(clauses))
        for c in clauses:
            if c[0] == 'catch':
                s.b += bytes([0]) + uleb(c[1]) + uleb(c[2])
            else:
                s.b += bytes([2]) + uleb(c[1])
        return s


def section(i, body):
    return bytes([i]) + uleb(len(body)) + body


def vec(items):
    return uleb(len(items)) + b''.join(items)


def name(s):
    s = s.encode()
    return uleb(len(s)) + s


def build_module(imports, bodies, table, ntags=1):
    """imports: [(module, field)]; every function is `() -> ()` with one i32 local."""
    sec = section(1, vec([bytes([0x60, 0, 0])]))
    sec += section(2, vec([name(m) + name(f) + bytes([0]) + uleb(0) for m, f in imports]))
    sec += section(3, vec([uleb(0)] * len(bodies)))
    sec += section(4, vec([bytes([0x70, 0]) + uleb(max(1, len(table)))]))
    sec += section(5, vec([bytes([0]) + uleb(1)]))
    sec += section(13, vec([bytes([0]) + uleb(0)] * ntags))
    # Every function is exported as f<k> (k counts from the first function that is not
    # an import) and the memory as mem, so that a host written outside Python can reach it.
    sec += section(7, vec([name('f%d' % i) + bytes([0]) + uleb(len(imports) + i)
                           for i in range(len(bodies))] + [name('mem') + bytes([2, 0])]))
    if table:
        sec += section(9, vec([bytes([0, 0x41, 0, 0x0B]) + vec([uleb(t) for t in table])]))
    codes = []
    for body in bodies:
        code = vec([uleb(4) + bytes([0x7F])]) + bytes(body) + b'\x0b'
        codes.append(uleb(len(code)) + code)
    sec += section(10, vec(codes))
    return b'\0asm\1\0\0\0' + sec


class Op:
    __slots__ = ('off', 'code', 'next', 'a', 'b')

    def __init__(s, off, code, nxt, a=None, b=None):
        s.off, s.code, s.next, s.a, s.b = off, code, nxt, a, b


class Ctl:
    """One control construct. `kind` is func, block, loop, if or try_table."""
    __slots__ = ('kind', 'start', 'body', 'else_off', 'end', 'clauses')

    def __init__(s, kind, start, body):
        s.kind, s.start, s.body = kind, start, body
        s.else_off = s.end = None
        s.clauses = []   # try_table: ('catch', tag, depth) or ('catch_all', None, depth)


class Func:
    def __init__(s):
        s.ops = {}
        s.ctl_at = {}    # opcode offset -> tuple of the open constructs before it, outermost first
        s.first = 0
        s.loop_at_body = {}


class Module:
    pass


def parse_module(buf):
    m = Module()
    m.bytes = bytes(buf)
    m.imports, m.table, m.exports = [], [], {}
    p = 8
    bodies = []
    while p < len(buf):
        sid = buf[p]
        ln, q = rd_uleb(buf, p + 1)
        end = q + ln
        if sid == 2:
            n, q = rd_uleb(buf, q)
            for _ in range(n):
                n_mod, q = rd_uleb(buf, q)
                mod = bytes(buf[q:q + n_mod]).decode()
                q += n_mod
                n_fld, q = rd_uleb(buf, q)
                fld = bytes(buf[q:q + n_fld]).decode()
                q += n_fld
                q += 1
                _, q = rd_uleb(buf, q)
                m.imports.append((mod, fld))
        elif sid == 7:
            n, q = rd_uleb(buf, q)
            for _ in range(n):
                n_nm, q = rd_uleb(buf, q)
                nm = bytes(buf[q:q + n_nm]).decode()
                q += n_nm
                q += 1
                i, q = rd_uleb(buf, q)
                m.exports[nm] = i
        elif sid == 9:
            n, q = rd_uleb(buf, q)
            for _ in range(n):
                q += 4
                k, q = rd_uleb(buf, q)
                for _ in range(k):
                    t, q = rd_uleb(buf, q)
                    m.table.append(t)
        elif sid == 10:
            n, q = rd_uleb(buf, q)
            for _ in range(n):
                sz, q = rd_uleb(buf, q)
                bodies.append((q, q + sz))
                q += sz
        p = end
    m.nimports = len(m.imports)
    m.funcs = [parse_func(m.bytes, a, z) for a, z in bodies]
    return m


def parse_func(b, a, z):
    f = Func()
    ng, q = rd_uleb(b, a)
    for _ in range(ng):
        _, q = rd_uleb(b, q)
        q += 1
    f.first = q
    top = Ctl('func', q, q)
    top.end = z - 1
    stack = [top]
    while q < z:
        off = q
        code = b[q]
        q += 1
        f.ctl_at[off] = tuple(stack)
        if code in (BLOCK, LOOP, IF):
            q += 1
            c = Ctl({BLOCK: 'block', LOOP: 'loop', IF: 'if'}[code], off, q)
            f.ops[off] = Op(off, code, q, a=c)
            if code == LOOP:
                f.loop_at_body[q] = off
            stack.append(c)
            continue
        if code == TRY_TABLE:
            q += 1
            n, q = rd_uleb(b, q)
            cl = []
            for _ in range(n):
                k = b[q]
                q += 1
                if k == 0:
                    t, q = rd_uleb(b, q)
                    d, q = rd_uleb(b, q)
                    cl.append(('catch', t, d))
                else:
                    d, q = rd_uleb(b, q)
                    cl.append(('catch_all', None, d))
            c = Ctl('try_table', off, q)
            c.clauses = cl
            f.ops[off] = Op(off, code, q, a=c)
            stack.append(c)
            continue
        if code == ELSE:
            f.ops[off] = Op(off, code, q)
            stack[-1].else_off = off
            continue
        if code == END:
            f.ops[off] = Op(off, code, q)
            stack[-1].end = off
            if len(stack) > 1:
                stack.pop()
            continue
        if code in (BR, BR_IF, CALL, RETURN_CALL, THROW, 0x20, 0x21, 0x22):
            v, q = rd_uleb(b, q)
            op = Op(off, code, q, a=v)
        elif code in (0x28, 0x36):
            _, q = rd_uleb(b, q)
            o, q = rd_uleb(b, q)
            op = Op(off, code, q, a=o)
        elif code == I32_CONST:
            v, q = rd_sleb(b, q)
            op = Op(off, code, q, a=v)
        elif code == BR_TABLE:
            n, q = rd_uleb(b, q)
            ds = []
            for _ in range(n):
                d, q = rd_uleb(b, q)
                ds.append(d)
            d, q = rd_uleb(b, q)
            op = Op(off, code, q, a=ds, b=d)
        elif code in (CALL_INDIRECT, RETURN_CALL_INDIRECT):
            _, q = rd_uleb(b, q)
            _, q = rd_uleb(b, q)
            op = Op(off, code, q)
        elif code in SIMPLE:
            op = Op(off, code, q)
        else:
            raise ValueError('opcode %#x' % code)
        f.ops[off] = op
    return f


# Static facts both sides may read. None of them looks at a value.
RET = -1


def label_pc(stack, depth):
    """Where a branch to `depth` continues, and the construct it names."""
    c = stack[len(stack) - 1 - depth]
    if c.kind == 'func':
        return RET, c
    return (c.body if c.kind == 'loop' else c.end + 1), c


def if_false_pc(c):
    return c.else_off + 1 if c.else_off is not None else c.end


def is_func_end(f, pc):
    st = f.ctl_at[pc]
    return len(st) == 1 and pc == st[0].end


def table_width(n):
    """Bits of a br_table symbol with n targets besides the default."""
    return max(1, n.bit_length())


def landing_width(n):
    """Bits of a landing symbol for a handler with n clauses; 0 for none."""
    return n.bit_length()


def enclosing_tries(f, site):
    """try_table constructs whose body holds `site`, innermost first."""
    return [c for c in reversed(f.ctl_at[site]) if c.kind == 'try_table']
