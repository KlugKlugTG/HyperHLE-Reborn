#!/usr/bin/env python3
"""Execute Shadow Fight 2 1.0.0 HP subtraction in Unicorn.

Requires the Python unicorn package and the user-provided ARMv7 executable.
Runs original float arithmetic/clamping, hit timer and register preservation.
Only the UI virtual call and the emulator's SVC dispatch are substituted.
"""
import argparse, struct, pathlib
from unicorn import Uc, UC_ARCH_ARM, UC_MODE_ARM, UC_HOOK_CODE
from unicorn.arm_const import *
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('executable', type=pathlib.Path)
b = parser.parse_args().executable.read_bytes()
assert b[2497308 - 4096:2497312 - 4096] == bytes.fromhex('5c1704eb')
assert b[3569812 - 4096:3569820 - 4096] == bytes.fromhex('021121e28020b0e1')
assert b[2800392 - 4096:2800400 - 4096] == bytes.fromhex('e02094e51c10d2e5')
SITE = 2497308
SUB = 3569812
RETURN = 268500992
CTX = 268435456
DATA = CTX + 4096
GUI = CTX + 8192
VT = CTX + 12288
CALL = CTX + 16384
pack = lambda f: struct.pack('<f', f)

def run(player, hp, damage, patched):
    u = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    u.mem_map(4096, 4198400)
    u.mem_write(4096, b[:4198400])
    u.mem_map(CTX, 131072)
    u.mem_map(536870912, 65536)
    for a, v in [(CTX + 292, DATA), (CTX + 304, GUI), (GUI, VT), (VT + 524, CALL)]:
        u.mem_write(a, struct.pack('<I', v))
    u.mem_write(DATA + 112, pack(hp))
    u.mem_write(DATA + 28, bytes([player]))
    if patched:
        u.mem_write(SITE, struct.pack('<I', 4009754793))
    events = []

    def hook(u, a, size, _):
        if a == SITE and patched:
            data = u.reg_read(UC_ARM_REG_R5)
            human = u.mem_read(data + 28, 1)[0]
            u.reg_write(UC_ARM_REG_LR, SITE + 4)
            u.reg_write(UC_ARM_REG_PC, SITE + 4 if human else SUB)
        elif a == CALL:
            events.append((u.reg_read(UC_ARM_REG_R1), u.reg_read(UC_ARM_REG_R2), u.reg_read(UC_ARM_REG_R3)))
            u.reg_write(UC_ARM_REG_PC, u.reg_read(UC_ARM_REG_LR))
        elif a == RETURN:
            u.emu_stop()
    u.hook_add(UC_HOOK_CODE, hook)
    regs = [UC_ARM_REG_R4, UC_ARM_REG_R5, UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11]
    for i, r in enumerate(regs):
        u.reg_write(r, 805306368 + i)
    u.reg_write(UC_ARM_REG_R0, CTX)
    u.reg_write(UC_ARM_REG_R1, int.from_bytes(pack(damage), 'little'))
    u.reg_write(UC_ARM_REG_SP, 536932352)
    u.reg_write(UC_ARM_REG_LR, RETURN)
    u.emu_start(2497284, RETURN, count=2500)
    assert u.reg_read(UC_ARM_REG_PC) == RETURN
    assert u.reg_read(UC_ARM_REG_SP) == 536932352
    assert [u.reg_read(r) for r in regs] == [805306368 + i for i in range(len(regs))]
    result = struct.unpack('<f', u.mem_read(DATA + 112, 4))[0]
    assert struct.unpack('<I', u.mem_read(CTX + 352, 4))[0] == 60
    assert len(events) == 1 and events[0][0] == int.from_bytes(pack(result), 'little')
    return result
for hp, damage in [(100, 20), (100, 200), (1, 1), (50, 0), (50, -10)]:
    original = run(0, hp, damage, False)
    enemy = run(0, hp, damage, True)
    player = run(1, hp, damage, True)
    print(hp, damage, 'stock', original, 'enemy', enemy, 'player', player)
    assert original == enemy == max(0, hp - damage) and player == hp
print('PASS: player HP preserved, enemy arithmetic/clamp unchanged, hit timer/UI callback and callee-saved registers preserved')
