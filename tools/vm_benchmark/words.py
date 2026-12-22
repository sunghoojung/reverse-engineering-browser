"""The words a solver names handlers with, and which word each machine's opcode accepts."""

from __future__ import annotations

VOCABULARY = (
    "load_constant load_variable store_variable move get_property set_property new_object new_array "
    "call host_call return jump jump_if test compare_eq compare_ne compare_lt compare_le compare_gt compare_ge "
    "add sub mul div mod pow and or xor not negate shl shr concat length loop_prepare loop_step typeof "
    "duplicate drop swap mix halt nop other").split()


def _table(text: str) -> dict[str, tuple[str, ...]]:
    """`MNEMONIC word|word` pairs, one per entry."""
    return {name: tuple(words.split("|")) for name, words in (entry.split(":") for entry in text.split())}


# A word is right when it says what the handler does. Where its code and what the
# program uses it for cannot tell two words apart, both count: a call that only
# ever reaches the browser is also a host call, and a copy between registers is
# also how a variable is read or written.
# js-virtualizer's own opcode names (src/utils/constants.js).
JSV = _table("""
LOAD_BYTE:load_constant LOAD_BOOL:load_constant LOAD_DWORD:load_constant LOAD_FLOAT:load_constant
LOAD_STRING:load_constant LOAD_ARRAY:new_array|load_constant LOAD_OBJECT:new_object SETUP_OBJECT:new_object
SETUP_ARRAY:new_array INIT_CONSTRUCTOR:call|new_object FUNC_CALL:call|host_call FUNC_ARRAY_CALL:call|host_call
FUNC_ARRAY_CALL_AWAIT:call|host_call
VFUNC_CALL:call VFUNC_SETUP_CALLBACK:other VFUNC_RETURN:return JUMP_UNCONDITIONAL:jump JUMP_EQ:jump_if
JUMP_NOT_EQ:jump_if SET:load_constant|move SET_REF:move|load_variable|store_variable SET_PROP:set_property
GET_PROP:get_property SET_INDEX:set_property GET_INDEX:get_property WRITE_EXT:store_variable
SET_NULL:load_constant SET_UNDEFINED:load_constant EQ_COERCE:compare_eq EQ:compare_eq NOT_EQ_COERCE:compare_ne
NOT_EQ:compare_ne LESS_THAN:compare_lt LESS_THAN_EQ:compare_le GREATER_THAN:compare_gt
GREATER_THAN_EQ:compare_ge TEST:test|other TEST_NEQ:not|test ADD:add SUBTRACT:sub MULTIPLY:mul DIVIDE:div
MODULO:mod POWER:pow AND:and BNOT:not OR:or XOR:xor SHIFT_LEFT:shl SHIFT_RIGHT:shr NOT:not NEGATE:negate
PLUS:other INCREMENT:add DECREMENT:sub TYPEOF:typeof VOID:other DELETE:other NOP:nop END:halt|return""")

# Lua 5.4 opcode names (lopnames.h).
LUA = _table("""
MOVE:move|load_variable|store_variable LOADI:load_constant LOADF:load_constant LOADK:load_constant LOADKX:load_constant
LOADFALSE:load_constant LFALSESKIP:load_constant LOADTRUE:load_constant LOADNIL:load_constant
GETUPVAL:load_variable SETUPVAL:store_variable GETTABUP:get_property|load_variable GETTABLE:get_property
GETI:get_property GETFIELD:get_property SETTABUP:set_property|store_variable SETTABLE:set_property
SETI:set_property SETFIELD:set_property NEWTABLE:new_object SELF:get_property ADDI:add ADDK:add SUBK:sub
MULK:mul MODK:mod POWK:pow DIVK:div IDIVK:div BANDK:and BORK:or BXORK:xor SHRI:shr SHLI:shl ADD:add SUB:sub
MUL:mul MOD:mod POW:pow DIV:div IDIV:div BAND:and BOR:or BXOR:xor SHL:shl SHR:shr UNM:negate BNOT:not
NOT:not LEN:length CONCAT:concat CLOSE:other TBC:other JMP:jump EQ:compare_eq|compare_ne LT:compare_lt
LE:compare_le EQK:compare_eq|compare_ne EQI:compare_eq|compare_ne LTI:compare_lt LEI:compare_le GTI:compare_gt GEI:compare_ge TEST:test
TESTSET:test CALL:call|host_call TAILCALL:call|host_call RETURN:return RETURN0:return RETURN1:return FORLOOP:loop_step
FORPREP:loop_prepare TFORPREP:loop_prepare TFORCALL:loop_step|call TFORLOOP:loop_step SETLIST:set_property
CLOSURE:new_object VARARG:other VARARGPREP:other""")


INVERSE = {"compare_lt": "compare_ge", "compare_ge": "compare_lt", "compare_le": "compare_gt",
           "compare_gt": "compare_le", "compare_eq": "compare_ne", "compare_ne": "compare_eq"}


def or_inverse(found: list[str]) -> list[str]:
    """For a handler that jumps when its comparison fails: naming the opposite comparison, the one
    under which it jumps, is as right."""
    return found + [f"{INVERSE[compare]}+{jump}" for compare, _, jump in (word.partition("+") for word in found)
                    if compare in INVERSE and jump]


def known(word: str) -> bool:
    """One word, or `a+b` for a handler that does two operations."""
    return all(part in VOCABULARY for part in word.split("+"))


def owned(name: str) -> tuple[str, ...]:
    """The words for a handler of our own machine (tools/agent_swarm/owned_vm.py)."""
    base = name.removesuffix("_const")
    base = {"eq": "compare_eq", "ne": "compare_ne", "lt_u": "compare_lt", "lt_s": "compare_lt",
            "gt_u": "compare_gt", "div_u": "div", "div_s": "div", "rem_u": "mod", "shr_u": "shr", "shr_s": "shr",
            "dup": "duplicate", "push": "load_constant", "load_local": "load_variable|move",
            "store_local": "store_variable|move", "jump_if_zero": "jump_if", "host_call": "host_call|call",
            "halt": "halt|return"}.get(base, base)
    if base.startswith("mix_"):
        base = "mix"
    return tuple(base.split("|"))
