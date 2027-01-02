#!/usr/bin/env python3
"""Check Fruit Ninja 1.0 bomb collision and its next ten updates in Unicorn.

Usage: python3 dev-scripts/verify-fruit-ninja-invincible.py /path/to/Fruit
Requires the Python unicorn package and a user-provided ARMv6 executable.
No game data is downloaded or redistributed. Exceptions, rendering, sound,
particles and selected engine calls are stubbed. Gameplay instructions and
soft-float arithmetic execute with stock, previous and current patch logic.
This reproduces the previous patch's blast and checks the fixed lifecycle,
including menu callbacks, deletion flags and the Thumb calling convention.
"""
import argparse, struct, pathlib, re, math
from unicorn import Uc, UC_ARCH_ARM, UC_MODE_THUMB, UC_HOOK_CODE
from unicorn.arm_const import *
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('executable', type=pathlib.Path, help='Extracted Fruit executable from Fruit Ninja 1.0')
args = parser.parse_args()
b = args.executable.read_bytes()
assert b[:4] == bytes.fromhex('cefaedfe'), 'Expected a 32-bit little-endian Mach-O executable'
sections = []
cmd = 28
for _ in range(struct.unpack_from('<I', b, 16)[0]):
    code, size = struct.unpack_from('<II', b, cmd)
    if code == 1:
        count = struct.unpack_from('<I', b, cmd + 48)[0]
        for i in range(count):
            section = struct.unpack_from('<16s16sIIIIIIIII', b, cmd + 56 + i * 68)
            sections.append(dict(seg=section[1].split(b'\x00')[0].decode(), addr=section[2], size=section[3], offset=section[4]))
            if section[0].split(b'\x00')[0] == b'__symbol_stub4':
                stubs = section
    elif code == 2:
        symoff, nsyms, stroff, _ = struct.unpack_from('<IIII', b, cmd + 8)
    elif code == 11:
        indirectoff, _ = struct.unpack_from('<II', b, cmd + 56)
    cmd += size
imports = {}
for i, addr in enumerate(range(stubs[2], stubs[2] + stubs[3], stubs[-1])):
    index = struct.unpack_from('<I', b, indirectoff + (stubs[-2] + i) * 4)[0]
    if index < nsyms:
        string_offset = struct.unpack_from('<I', b, symoff + index * 12)[0] + stroff
        imports[addr] = b[string_offset:b.index(b'\x00', string_offset)].decode()
source = pathlib.Path(__file__).resolve().parents[1] / 'src/environment/fruit_ninja_invincible.rs'
s = source.read_text()
patches = []
for addr, expected, replacement in re.findall('\\(\\s*(0x[0-9a-f_]+),\\s*\\[([^]]+)\\],\\s*(?://[^\\n]*\\n\\s*)*&\\[([^]]+)\\]', s):
    a = int(addr, 16)
    expected = bytes((int(v.strip(), 16) for v in expected.split(',') if v.strip()))
    replacement = bytes((int(v.strip(), 16) for v in replacement.split(',') if v.strip()))
    assert b[a - 4096:a - 4096 + len(expected)] == expected
    patches.append((a, replacement))
assert len(patches) == 2
u32 = lambda n: struct.pack('<I', n)
f32 = lambda n: struct.pack('<f', n)
flt = lambda n: struct.unpack('<f', u32(n))[0]
val = lambda n: struct.unpack('<I', f32(n))[0]
GAME = 3145728
ENTITY = 3149824
SAVE = 3153920
VTABLE = 3158016
CALLBACK = 3162112
BLAST = 3166208
STACK = 8388608
RETURN = 9437184

def run(mode, menu=False, entity_flags=3):
    u = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
    u.mem_map(4096, 2097152)
    for section in sections:
        if section['offset'] and section['seg'] in ['__TEXT', '__DATA']:
            u.mem_write(section['addr'], b[section['offset']:section['offset'] + section['size']])
    u.mem_map(GAME, 65536)
    u.mem_map(STACK, 65536)
    u.mem_map(RETURN, 4096)
    u.mem_write(1287144, u32(GAME))
    u.mem_write(GAME + 52, u32(SAVE))
    u.mem_write(GAME + 32, f32(1 / 60))
    u.mem_write(ENTITY, u32(VTABLE))
    u.mem_write(ENTITY + 8, bytes([entity_flags]))
    u.mem_write(ENTITY + 16, f32(40))
    u.mem_write(ENTITY + 60, bytes([int(menu)]))
    u.mem_write(ENTITY + 56, f32(0))
    u.mem_write(ENTITY + 64, u32(VTABLE))
    u.mem_write(VTABLE + 12, u32(CALLBACK | 1))
    u.mem_write(ENTITY + 52, u32(GAME + 3072))
    u.mem_write(GAME + 3072, u32(VTABLE))
    u.mem_write(VTABLE + 4, u32(CALLBACK | 1))
    u.mem_write(BLAST, u32(VTABLE))
    u.mem_write(VTABLE + 8, u32(CALLBACK | 1))
    guard = struct.unpack('<I', u.mem_read(236352, 4))[0]
    u.mem_write(guard, b'\x01')
    if mode == 'old':
        u.mem_write(236070, bytes.fromhex('7047'))
    if mode == 'fixed':
        for a, p in patches:
            u.mem_write(a, p)
    events = []
    last = []

    def ret(value=None):
        if value is not None:
            u.reg_write(UC_ARM_REG_R0, value)
        u.reg_write(UC_ARM_REG_PC, u.reg_read(UC_ARM_REG_LR))

    def hook(u, a, size, _):
        last.append(hex(a))
        del last[:-10]
        if a in imports:
            name = imports[a]
            if 'sf' in name:
                x = flt(u.reg_read(UC_ARM_REG_R0))
                y = flt(u.reg_read(UC_ARM_REG_R1))
                if 'addsf' in name:
                    r = val(x + y)
                elif 'subsf' in name:
                    r = val(x - y)
                elif 'mulsf' in name:
                    r = val(x * y)
                elif 'divsf' in name:
                    r = val(x / y)
                elif 'gtsf' in name:
                    r = int(x > y)
                elif 'gesf' in name:
                    r = int(x >= y)
                elif 'ltsf' in name:
                    r = int(x < y)
                elif 'lesf' in name:
                    r = int(x <= y)
                elif 'eqsf' in name:
                    r = int(x == y)
                elif 'unordsf' in name:
                    r = int(math.isnan(x) or math.isnan(y))
                else:
                    raise ValueError(name)
                ret(r)
                return
            if 'Unwind_SjLj_' in name:
                ret()
                return
        if a in [325332, 186658, 135912, 330240]:
            ret()
            return
        if a in [176540, 332200, 62274]:
            ret(GAME + 2304)
            return
        if a == 60732:
            events.append('blast spawned')
            ret(BLAST)
            return
        if a == 330318:
            ret(GAME + 2560)
            return
        if a == 168144:
            ret(123)
            return
        if a == 238028:
            events.append('menu cleared')
            ret()
            return
        if a == CALLBACK:
            events.append('callback')
            ret()
            return
        if a == RETURN:
            u.emu_stop()
    u.hook_add(UC_HOOK_CODE, hook)
    regs = [UC_ARM_REG_R4, UC_ARM_REG_R5, UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11]

    def call(addr, dt=0):
        for i, r in enumerate(regs):
            u.reg_write(r, 268435456 + i)
        u.reg_write(UC_ARM_REG_R0, ENTITY)
        u.reg_write(UC_ARM_REG_R1, val(dt))
        u.reg_write(UC_ARM_REG_SP, STACK + 61440)
        u.reg_write(UC_ARM_REG_LR, RETURN | 1)
        try:
            u.emu_start(addr | 1, RETURN, count=2500)
        except Exception:
            print(mode, menu, last)
            raise
        assert u.reg_read(UC_ARM_REG_PC) == RETURN, (mode, last)
        assert u.reg_read(UC_ARM_REG_SP) == STACK + 61440
        assert [u.reg_read(r) for r in regs] == [268435456 + i for i in range(len(regs))]
    call(188858)
    triggered = int.from_bytes(u.mem_read(ENTITY + 108, 1))
    deleted = int.from_bytes(u.mem_read(ENTITY + 8, 1)) & 16
    if not menu:
        for _ in range(10):
            call(190752, 1 / 60)
    result = (triggered, deleted, int.from_bytes(u.mem_read(ENTITY + 8, 1)), events)
    print(mode, 'menu', menu, result)
    return result
old = run('old')
assert old[0] == 1 and old[1] == 0 and ('blast spawned' in old[3])
fixed = run('fixed')
assert fixed[0] == 0 and fixed[1] == 16 and (fixed[2] == 19) and ('blast spawned' not in fixed[3])
assert run('fixed', True) == run('stock', True)
print('PASS: reproduces old blast after collision; fixed bomb is deleted, flags preserved, no blast over 10 updates, menu callback unchanged')
