"""A small Wasm module builder and parser for the Wasm flow model.

This file is shared by the executor, which runs real module bytes with values,
and by the decoder, which only reads module bytes. The decoder never imports
the executor, so it cannot borrow the executor's answers.

The subset is what the model needs: i32 values and a few reference values, void
functions, one memory, one funcref table, tags without payload, and these
control instructions: block, loop, if, else, br, br_if, br_table, return, call,
call_indirect, return_call, return_call_indirect, try_table (catch, catch_ref,
catch_all and catch_all_ref), throw and throw_ref, and the reference
instructions ref.null, ref.func, ref.i31, br_on_null, br_on_non_null, br_on_cast,
br_on_cast_fail, call_ref and return_call_ref. The legacy exception instructions
are covered by the engine tests in the V8 patch, which build real modules.

Every function is `() -> ()`, type 0, with these locals: 0 to 3 are i32, 4 is
`(ref null 0)`, 5 is eqref and 6 is exnref. Types 1 to 3 exist for loops whose
back edge carries a reference: `(ref 0)`, `(ref i31)` and eqref.
"""

# Opcodes (one byte each; the model has no prefixed opcodes).
UNREACHABLE, NOP, BLOCK, LOOP, IF, ELSE = 0x00, 0x01, 0x02, 0x03, 0x04, 0x05
THROW, THROW_REF = 0x08, 0x0A
END, BR, BR_IF, BR_TABLE, RETURN = 0x0B, 0x0C, 0x0D, 0x0E, 0x0F
CALL, CALL_INDIRECT, RETURN_CALL, RETURN_CALL_INDIRECT = 0x10, 0x11, 0x12, 0x13
CALL_REF, RETURN_CALL_REF = 0x14, 0x15
TRY_TABLE = 0x1F
I32_CONST = 0x41
REF_NULL, REF_IS_NULL, REF_FUNC, BR_ON_NULL, BR_ON_NON_NULL = 0xD0, 0xD1, 0xD2, 0xD5, 0xD6
GC_PREFIX = 0xFB
# Prefixed opcodes carry the prefix in bits 8 and up, so they do not meet the others.
BR_ON_CAST, BR_ON_CAST_FAIL, REF_I31 = 0xFB18, 0xFB19, 0xFB1C

# Value and heap types by their one byte codes.
T_I32 = 0x7F
T_EXNREF, T_EQREF = 0x69, 0x6D
H_FUNC, H_EXN = 0x70, 0x74
H_ANY, H_EQ, H_I31, H_STRUCT, H_NONE = 0x6E, 0x6D, 0x6C, 0x6B, 0x71
# Block types the model uses besides void.
BT_VOID = b'\x40'
BT_REF_FUNC0 = b'\x64\x00'         # (ref 0)
BT_REF_I31 = b'\x64\x6c'           # (ref i31)
BT_REF_NULL_STRUCT = b'\x63\x6b'   # (ref null struct)
BT_EQREF = b'\x6d'
BT_EXNREF = b'\x69'
BT_LOOP_FUNC, BT_LOOP_I31, BT_LOOP_EQ = b'\x01', b'\x02', b'\x03'     # types 1 to 3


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


CLAUSE_KIND = {'catch': 0, 'catch_ref': 1, 'catch_all': 2, 'catch_all_ref': 3}
CLAUSE_NAME = {v: k for k, v in CLAUSE_KIND.items()}


def clause_has_tag(kind):
    return kind in ('catch', 'catch_ref')


def clause_is_catch_all(kind):
    return kind in ('catch_all', 'catch_all_ref')


def clause_pushes_exnref(kind):
    return kind in ('catch_ref', 'catch_all_ref')


SIMPLE = {0x45, 0x46, 0x47, 0x48, 0x49, 0x4B, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x70, 0x71, 0x73, 0x75, 0x76,
          0x1A, 0x1B, NOP, UNREACHABLE, RETURN, THROW_REF, REF_IS_NULL}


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

    def block(s, bt=BT_VOID):
        s.b += bytes([BLOCK]) + bt
        return s

    def loop(s, bt=BT_VOID):
        s.b += bytes([LOOP]) + bt
        return s

    def if_(s, bt=BT_VOID):
        s.b += bytes([IF]) + bt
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

    def throw_ref(s):
        s.b.append(THROW_REF)
        return s

    def try_table(s, clauses):
        s.b += bytes([TRY_TABLE, 0x40]) + uleb(len(clauses))
        for c in clauses:
            if c[0] in ('catch', 'catch_ref'):
                s.b += bytes([CLAUSE_KIND[c[0]]]) + uleb(c[1]) + uleb(c[2])
            else:
                s.b += bytes([CLAUSE_KIND[c[0]]]) + uleb(c[1])
        return s

    def ref_null(s, ht):
        s.b += bytes([REF_NULL, ht])
        return s

    def ref_func(s, f):
        s.b += bytes([REF_FUNC]) + uleb(f)
        return s

    def ref_i31(s):
        s.b += bytes([GC_PREFIX, 0x1C])
        return s

    def br_on_null(s, d):
        s.b += bytes([BR_ON_NULL]) + uleb(d)
        return s

    def br_on_non_null(s, d):
        s.b += bytes([BR_ON_NON_NULL]) + uleb(d)
        return s

    def br_on_cast(s, d, flags, ht_from, ht_to):
        """flags: bit 0 the source is nullable, bit 1 the target is nullable."""
        s.b += bytes([GC_PREFIX, 0x18, flags]) + uleb(d) + bytes([ht_from, ht_to])
        return s

    def br_on_cast_fail(s, d, flags, ht_from, ht_to):
        s.b += bytes([GC_PREFIX, 0x19, flags]) + uleb(d) + bytes([ht_from, ht_to])
        return s

    def call_ref(s, t=0):
        s.b += bytes([CALL_REF]) + uleb(t)
        return s

    def return_call_ref(s, t=0):
        s.b += bytes([RETURN_CALL_REF]) + uleb(t)
        return s


def section(i, body):
    return bytes([i]) + uleb(len(body)) + body


def vec(items):
    return uleb(len(items)) + b''.join(items)


def name(s):
    s = s.encode()
    return uleb(len(s)) + s


# Types 1 to 3: a loop whose back edge carries a reference takes it as its parameter.
TYPES = [bytes([0x60, 0, 0]),
         bytes([0x60, 1, 0x64, 0x00, 0]),       # ((ref 0)) -> ()
         bytes([0x60, 1, 0x64, 0x6C, 0]),       # ((ref i31)) -> ()
         bytes([0x60, 1, T_EQREF, 0])]          # (eqref) -> ()
# Locals: four i32, then (ref null 0), eqref and exnref.
LOCALS = vec([uleb(4) + bytes([T_I32]), uleb(1) + bytes([0x63, 0x00]),
              uleb(1) + bytes([T_EQREF]), uleb(1) + bytes([T_EXNREF])])


def build_module(imports, bodies, table, ntags=1, start=None, memory_max=None):
    """imports: [(module, field)]; every function is `() -> ()` with the locals above. `start`
    is the index of a function that runs when an instance is made; `memory_max` limits the
    memory (in pages) so that memory.grow can be refused."""
    sec = section(1, vec(TYPES))
    sec += section(2, vec([name(m) + name(f) + bytes([0]) + uleb(0) for m, f in imports]))
    sec += section(3, vec([uleb(0)] * len(bodies)))
    sec += section(4, vec([bytes([0x70, 0]) + uleb(max(1, len(table)))]))
    sec += section(5, vec([bytes([0]) + uleb(1)] if memory_max is None else
                          [bytes([1]) + uleb(1) + uleb(memory_max)]))
    sec += section(13, vec([bytes([0]) + uleb(0)] * ntags))
    # Every function is exported as f<k> (k counts from the first function that is not
    # an import) and the memory as mem, so that a host written outside Python can reach it.
    sec += section(7, vec([name('f%d' % i) + bytes([0]) + uleb(len(imports) + i)
                           for i in range(len(bodies))] + [name('mem') + bytes([2, 0])]))
    if start is not None:
        sec += section(8, uleb(start))
    # Active segment for the table, and a declarative one so that ref.func may name any function.
    segments = []
    if table:
        segments.append(bytes([0, 0x41, 0, 0x0B]) + vec([uleb(t) for t in table]))
    segments.append(bytes([3, 0]) + vec([uleb(i) for i in range(len(imports) + len(bodies))]))
    sec += section(9, vec(segments))
    codes = []
    for body in bodies:
        code = LOCALS + bytes(body) + b'\x0b'
        codes.append(uleb(len(code)) + code)
    sec += section(10, vec(codes))
    return b'\0asm\1\0\0\0' + sec


class Op:
    __slots__ = ('off', 'code', 'next', 'a', 'b')

    def __init__(s, off, code, nxt, a=None, b=None):
        s.off, s.code, s.next, s.a, s.b = off, code, nxt, a, b


class Ctl:
    """One control construct. `kind` is func, block, loop, if or try_table."""
    __slots__ = ('kind', 'start', 'body', 'else_off', 'end', 'clauses', 'params', 'results')

    def __init__(s, kind, start, body, params=0, results=0):
        s.kind, s.start, s.body = kind, start, body
        s.else_off = s.end = None
        s.clauses = []   # try_table: (kind, tag or None, depth), kind as in CLAUSE_KIND
        s.params, s.results = params, results     # values a branch to a loop (params) or another label (results) carries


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
    m.start = None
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
        elif sid == 8:
            m.start, q = rd_uleb(buf, q)
        elif sid == 9:
            n, q = rd_uleb(buf, q)
            for _ in range(n):
                flag = buf[q]
                q += 1
                if flag == 0:
                    q += 3          # i32.const 0 end
                elif flag == 3:
                    q += 1          # declarative: element kind
                else:
                    raise ValueError('element segment flag %d' % flag)
                k, q = rd_uleb(buf, q)
                for _ in range(k):
                    t, q = rd_uleb(buf, q)
                    if flag == 0:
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


def skip_block_type(b, q):
    """Past a block type: void, one value type, a reference type (two bytes) or a type index."""
    return q + (2 if b[q] in (0x63, 0x64) else 1)


def block_arity(b, q):
    """(params, results) of the block type at q. Types 1 to 3 take one reference and give none."""
    t = b[q]
    if t == 0x40:
        return 0, 0
    if t < 0x40:
        return (0, 0) if t == 0 else (1, 0)
    return 0, 1


def parse_func(b, a, z):
    f = Func()
    ng, q = rd_uleb(b, a)
    for _ in range(ng):
        _, q = rd_uleb(b, q)
        q += 2 if b[q] in (0x63, 0x64) else 1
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
            params, results = block_arity(b, q)
            q = skip_block_type(b, q)
            c = Ctl({BLOCK: 'block', LOOP: 'loop', IF: 'if'}[code], off, q, params, results)
            f.ops[off] = Op(off, code, q, a=c)
            if code == LOOP:
                f.loop_at_body[q] = off
            stack.append(c)
            continue
        if code == TRY_TABLE:
            q = skip_block_type(b, q)
            n, q = rd_uleb(b, q)
            cl = []
            for _ in range(n):
                k = CLAUSE_NAME[b[q]]
                q += 1
                if clause_has_tag(k):
                    t, q = rd_uleb(b, q)
                    d, q = rd_uleb(b, q)
                    cl.append((k, t, d))
                else:
                    d, q = rd_uleb(b, q)
                    cl.append((k, None, d))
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
        if code in (BR, BR_IF, CALL, RETURN_CALL, THROW, 0x20, 0x21, 0x22,
                    CALL_REF, RETURN_CALL_REF, REF_FUNC, BR_ON_NULL, BR_ON_NON_NULL):
            v, q = rd_uleb(b, q)
            op = Op(off, code, q, a=v)
        elif code == REF_NULL:
            ht, q = rd_sleb(b, q)
            op = Op(off, code, q, a=ht & 0x7F)
        elif code == GC_PREFIX:
            sub, q = rd_uleb(b, q)
            code = GC_PREFIX << 8 | sub
            if code in (BR_ON_CAST, BR_ON_CAST_FAIL):
                flags = b[q]
                q += 1
                d, q = rd_uleb(b, q)
                ht1, q = rd_sleb(b, q)
                ht2, q = rd_sleb(b, q)
                op = Op(off, code, q, a=d, b=(flags, ht1 & 0x7F, ht2 & 0x7F))
            elif code == REF_I31:
                op = Op(off, code, q)
            else:
                raise ValueError('opcode %#x' % code)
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
