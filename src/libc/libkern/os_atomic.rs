/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `libkern/OSAtomic.h`
//!
//! Atomic operations.
//!
//! touchHLE is a single-host-thread application, so host functions cannot be
//! interrupted by other threads. All operations are therefore trivially atomic.

use crate::dyld::FunctionExports;
use crate::export_c_func;
use crate::mem::{GuestUSize, MutPtr, MutVoidPtr, SafeRead};
use crate::Environment;

// =========================================================================
// MARK: - OSAtomicAdd
// =========================================================================

/// Keep contended add operations atomic even if the scheduler switches
/// threads between LDREX and STREX. Context switches clear the reservation.
/// The guarded slow path leaves both arguments intact for the host handler.
/// https://github.com/apple-oss-distributions/libplatform/blob/main/src/os/atomic.c
pub(crate) const ADD32_BARRIER: &[u32] = &[
    0xe3510801, // cmp r1, #65536
    0x3a00000a, // blo slow
    0xe3110003, // tst r1, #3
    0x1a000008, // bne slow
    0xf57ff05b, // dmb ish
    0xe1912f9f, // retry: ldrex r2, [r1]
    0xe0822000, // add r2, r2, r0
    0xe1813f92, // strex r3, r2, [r1]
    0xe3530000, // cmp r3, #0
    0x1afffffa, // bne retry
    0xf57ff05b, // dmb ish
    0xe1a00002, // mov r0, r2
    0xe12fff1e, // bx lr
    // slow: existing SVC and return
];

#[test]
fn guest_add32_returns_wrapped_result_or_falls_through_without_writing() {
    use crate::abi::GuestFunction;
    use crate::cpu::{Cpu, CpuState};
    use crate::mem::Mem;

    for direct in [false, true] {
        let mut mem = Mem::new();
        mem.set_null_segment_size(0x4000);
        let code = mem.alloc(4 * (ADD32_BARRIER.len() as u32 + 2)).cast::<u32>();
        for (i, &insn) in ADD32_BARRIER.iter().enumerate() {
            mem.write(code + i as u32, insn);
        }
        let slow = code + ADD32_BARRIER.len() as u32;
        mem.write(slow, 0xef000001u32);
        mem.write(slow + 1, 0xef000002u32);
        let data = mem.alloc(0x20000).cast::<i32>() + 0x4000;
        let mut cpu = Cpu::new(if direct { Some(&mut mem) } else { None });
        for (addr, expected) in [
            (0, 1),
            (0xfffc, 1),
            (data.to_bits() + 1, 1),
            (data.to_bits(), 2),
        ] {
            mem.write(data, i32::MAX);
            cpu.branch(GuestFunction::from_addr_with_thumb_bit(code.to_bits()));
            cpu.regs_mut()[0] = 1;
            cpu.regs_mut()[1] = addr;
            cpu.regs_mut()[Cpu::LR] = (slow + 1).to_bits();
            assert!(matches!(
                cpu.run_or_step(&mut mem, Some(&mut 512)),
                CpuState::Svc(v) if v == expected
            ));
            assert_eq!(cpu.regs()[0], if expected == 1 { 1 } else { i32::MIN as u32 });
            assert_eq!(cpu.regs()[1], addr);
            assert_eq!(mem.read(data), if expected == 1 { i32::MAX } else { i32::MIN });
        }

        // Interrupt the retry loop immediately after LDREX. On resumption
        // STREX must fail and the retry must add to the new value.
        let mut other = crate::cpu::CpuContext::new();
        cpu.branch(GuestFunction::from_addr_with_thumb_bit(code.to_bits()));
        cpu.regs_mut()[0] = 3;
        cpu.regs_mut()[1] = data.to_bits();
        cpu.regs_mut()[Cpu::LR] = (slow + 1).to_bits();
        for _ in 0..6 {
            assert!(matches!(cpu.run_or_step(&mut mem, None), CpuState::Normal));
        }
        cpu.swap_context(&mut other);
        mem.write(data, 40);
        cpu.swap_context(&mut other);
        assert!(matches!(
            cpu.run_or_step(&mut mem, Some(&mut 512)),
            CpuState::Svc(2)
        ));
        assert_eq!(mem.read(data), 43);
        assert_eq!(cpu.regs()[0], 43);
    }
}

fn OSAtomicAdd32(env: &mut Environment, amount: i32, value_ptr: MutPtr<i32>) -> i32 {
    OSAtomicAdd32Barrier(env, amount, value_ptr)
}

fn OSAtomicAdd32Barrier(env: &mut Environment, amount: i32, value_ptr: MutPtr<i32>) -> i32 {
    let new = env.mem.read(value_ptr).wrapping_add(amount);
    env.mem.write(value_ptr, new);
    new
}

fn OSAtomicAdd64(env: &mut Environment, amount: i64, value_ptr: MutPtr<i64>) -> i64 {
    OSAtomicAdd64Barrier(env, amount, value_ptr)
}

fn OSAtomicAdd64Barrier(env: &mut Environment, amount: i64, value_ptr: MutPtr<i64>) -> i64 {
    let new = env.mem.read(value_ptr).wrapping_add(amount);
    env.mem.write(value_ptr, new);
    new
}

// =========================================================================
// MARK: - OSAtomicIncrement / OSAtomicDecrement
// =========================================================================

fn OSAtomicIncrement32(env: &mut Environment, value_ptr: MutPtr<i32>) -> i32 {
    OSAtomicAdd32Barrier(env, 1, value_ptr)
}

fn OSAtomicIncrement32Barrier(env: &mut Environment, value_ptr: MutPtr<i32>) -> i32 {
    OSAtomicAdd32Barrier(env, 1, value_ptr)
}

fn OSAtomicDecrement32(env: &mut Environment, value_ptr: MutPtr<i32>) -> i32 {
    OSAtomicAdd32Barrier(env, -1, value_ptr)
}

fn OSAtomicDecrement32Barrier(env: &mut Environment, value_ptr: MutPtr<i32>) -> i32 {
    OSAtomicAdd32Barrier(env, -1, value_ptr)
}

fn OSAtomicIncrement64(env: &mut Environment, value_ptr: MutPtr<i64>) -> i64 {
    OSAtomicAdd64Barrier(env, 1, value_ptr)
}

fn OSAtomicIncrement64Barrier(env: &mut Environment, value_ptr: MutPtr<i64>) -> i64 {
    OSAtomicAdd64Barrier(env, 1, value_ptr)
}

fn OSAtomicDecrement64(env: &mut Environment, value_ptr: MutPtr<i64>) -> i64 {
    OSAtomicAdd64Barrier(env, -1, value_ptr)
}

fn OSAtomicDecrement64Barrier(env: &mut Environment, value_ptr: MutPtr<i64>) -> i64 {
    OSAtomicAdd64Barrier(env, -1, value_ptr)
}

// =========================================================================
// MARK: - OSAtomicCompareAndSwap32
// =========================================================================

fn OSAtomicCompareAndSwap32(
    env: &mut Environment,
    old_value: i32,
    new_value: i32,
    value_ptr: MutPtr<i32>,
) -> bool {
    OSAtomicCompareAndSwap32Barrier(env, old_value, new_value, value_ptr)
}

fn OSAtomicCompareAndSwap32Barrier(
    env: &mut Environment,
    old_value: i32,
    new_value: i32,
    value_ptr: MutPtr<i32>,
) -> bool {
    if env.mem.read(value_ptr) == old_value {
        env.mem.write(value_ptr, new_value);
        true
    } else {
        false
    }
}

fn OSAtomicCompareAndSwapInt(
    env: &mut Environment,
    old_value: i32,
    new_value: i32,
    value_ptr: MutPtr<i32>,
) -> bool {
    OSAtomicCompareAndSwap32Barrier(env, old_value, new_value, value_ptr)
}

fn OSAtomicCompareAndSwapIntBarrier(
    env: &mut Environment,
    old_value: i32,
    new_value: i32,
    value_ptr: MutPtr<i32>,
) -> bool {
    OSAtomicCompareAndSwap32Barrier(env, old_value, new_value, value_ptr)
}

fn OSAtomicCompareAndSwapLong(
    env: &mut Environment,
    old_value: i32,
    new_value: i32,
    value_ptr: MutPtr<i32>,
) -> bool {
    // On 32-bit platforms `long` == `int`.
    OSAtomicCompareAndSwap32Barrier(env, old_value, new_value, value_ptr)
}

fn OSAtomicCompareAndSwapLongBarrier(
    env: &mut Environment,
    old_value: i32,
    new_value: i32,
    value_ptr: MutPtr<i32>,
) -> bool {
    OSAtomicCompareAndSwap32Barrier(env, old_value, new_value, value_ptr)
}

// =========================================================================
// MARK: - OSAtomicCompareAndSwap64
// =========================================================================

fn OSAtomicCompareAndSwap64(
    env: &mut Environment,
    old_value: i64,
    new_value: i64,
    value_ptr: MutPtr<i64>,
) -> bool {
    OSAtomicCompareAndSwap64Barrier(env, old_value, new_value, value_ptr)
}

fn OSAtomicCompareAndSwap64Barrier(
    env: &mut Environment,
    old_value: i64,
    new_value: i64,
    value_ptr: MutPtr<i64>,
) -> bool {
    if env.mem.read(value_ptr) == old_value {
        env.mem.write(value_ptr, new_value);
        true
    } else {
        false
    }
}

// =========================================================================
// MARK: - OSAtomicCompareAndSwapPtr
// =========================================================================

fn OSAtomicCompareAndSwapPtr(
    env: &mut Environment,
    old_value: MutVoidPtr,
    new_value: MutVoidPtr,
    value_ptr: MutPtr<MutVoidPtr>,
) -> bool {
    OSAtomicCompareAndSwapPtrBarrier(env, old_value, new_value, value_ptr)
}

fn OSAtomicCompareAndSwapPtrBarrier(
    env: &mut Environment,
    old_value: MutVoidPtr,
    new_value: MutVoidPtr,
    value_ptr: MutPtr<MutVoidPtr>,
) -> bool {
    if env.mem.read(value_ptr) == old_value {
        env.mem.write(value_ptr, new_value);
        true
    } else {
        false
    }
}

// =========================================================================
// MARK: - OSAtomicOr / OSAtomicAnd / OSAtomicXor
// =========================================================================

fn OSAtomicOr32(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    OSAtomicOr32Barrier(env, mask, value_ptr)
}

fn OSAtomicOr32Barrier(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    let new = env.mem.read(value_ptr) | mask;
    env.mem.write(value_ptr, new);
    new
}

fn OSAtomicOr32Orig(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    let old = env.mem.read(value_ptr);
    env.mem.write(value_ptr, old | mask);
    old
}

fn OSAtomicOr32OrigBarrier(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    OSAtomicOr32Orig(env, mask, value_ptr)
}

fn OSAtomicAnd32(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    OSAtomicAnd32Barrier(env, mask, value_ptr)
}

fn OSAtomicAnd32Barrier(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    let new = env.mem.read(value_ptr) & mask;
    env.mem.write(value_ptr, new);
    new
}

fn OSAtomicAnd32Orig(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    let old = env.mem.read(value_ptr);
    env.mem.write(value_ptr, old & mask);
    old
}

fn OSAtomicAnd32OrigBarrier(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    OSAtomicAnd32Orig(env, mask, value_ptr)
}

fn OSAtomicXor32(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    OSAtomicXor32Barrier(env, mask, value_ptr)
}

fn OSAtomicXor32Barrier(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    let new = env.mem.read(value_ptr) ^ mask;
    env.mem.write(value_ptr, new);
    new
}

fn OSAtomicXor32Orig(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    let old = env.mem.read(value_ptr);
    env.mem.write(value_ptr, old ^ mask);
    old
}

fn OSAtomicXor32OrigBarrier(env: &mut Environment, mask: u32, value_ptr: MutPtr<u32>) -> u32 {
    OSAtomicXor32Orig(env, mask, value_ptr)
}

// =========================================================================
// MARK: - OSAtomicTestAndSet / OSAtomicTestAndClear
// =========================================================================

// n is a bit number; bit 0 of the *byte at* (addr + n/8), specifically the
// bit (7 - n%8) within that byte (big-endian bit numbering per Darwin docs).

fn OSAtomicTestAndSet(env: &mut Environment, n: u32, addr: MutPtr<u8>) -> bool {
    OSAtomicTestAndSetBarrier(env, n, addr)
}

fn OSAtomicTestAndSetBarrier(env: &mut Environment, n: u32, addr: MutPtr<u8>) -> bool {
    let byte_ptr = addr + (n / 8);
    let bit = 7 - (n % 8);
    let old: u8 = env.mem.read(byte_ptr);
    env.mem.write(byte_ptr, old | (1 << bit));
    (old >> bit) & 1 != 0
}

fn OSAtomicTestAndClear(env: &mut Environment, n: u32, addr: MutPtr<u8>) -> bool {
    OSAtomicTestAndClearBarrier(env, n, addr)
}

fn OSAtomicTestAndClearBarrier(env: &mut Environment, n: u32, addr: MutPtr<u8>) -> bool {
    let byte_ptr = addr + (n / 8);
    let bit = 7 - (n % 8);
    let old: u8 = env.mem.read(byte_ptr);
    env.mem.write(byte_ptr, old & !(1 << bit));
    (old >> bit) & 1 != 0
}

// =========================================================================
// MARK: - OSAtomicEnqueue, OSAtomicDequeue
// =========================================================================

/// "Atomically maintains a LIFO linked list". The app must initialize it with
/// zeroes. The second member is a counter for the original implementation.
/// <https://github.com/phracker/MacOSX-SDKs/blob/master/MacOSX10.6.sdk/usr/include/libkern/OSAtomic.h>
#[repr(C, packed)]
struct OSQueueHead {
    first: MutVoidPtr,
    _count: i32,
}
unsafe impl SafeRead for OSQueueHead {}

/// `offset` is where the link to the next element is within an element.
fn OSAtomicEnqueue(
    env: &mut Environment,
    list: MutPtr<OSQueueHead>,
    new: MutVoidPtr,
    offset: GuestUSize,
) {
    let first: MutPtr<MutVoidPtr> = list.cast();
    let next: MutPtr<MutVoidPtr> = (new.cast::<u8>() + offset).cast();
    let old_first = env.mem.read(first);
    env.mem.write(next, old_first);
    env.mem.write(first, new);
}

fn OSAtomicDequeue(
    env: &mut Environment,
    list: MutPtr<OSQueueHead>,
    offset: GuestUSize,
) -> MutVoidPtr {
    let first: MutPtr<MutVoidPtr> = list.cast();
    let element = env.mem.read(first);
    if !element.is_null() {
        let next: MutPtr<MutVoidPtr> = (element.cast::<u8>() + offset).cast();
        let next = env.mem.read(next);
        env.mem.write(first, next);
    }
    element
}

// =========================================================================
// MARK: - OSMemoryBarrier
// =========================================================================

fn OSMemoryBarrier(_env: &mut Environment) {
    // No-op — single host thread; memory ordering is trivially satisfied.
}

// =========================================================================
// MARK: - OSSpinLock
// =========================================================================

// OS_SPINLOCK_INIT = 0 (unlocked); any non-zero value = locked.

fn OSSpinLockLock(env: &mut Environment, lock: MutPtr<i32>) {
    // Single-threaded guest: just set to locked.
    // If already locked this would spin forever in a real implementation;
    // log a warning instead of hanging.
    if env.mem.read(lock) != 0 {
        log!(
            "Warning: OSSpinLockLock called on already-locked spinlock {:?}",
            lock
        );
    }
    env.mem.write(lock, 1);
}

fn OSSpinLockUnlock(env: &mut Environment, lock: MutPtr<i32>) {
    env.mem.write(lock, 0);
}

fn OSSpinLockTry(env: &mut Environment, lock: MutPtr<i32>) -> bool {
    if env.mem.read(lock) == 0 {
        env.mem.write(lock, 1);
        true
    } else {
        false
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(OSAtomicEnqueue(_, _, _)),
    export_c_func!(OSAtomicDequeue(_, _)),
    // Add32
    export_c_func!(OSAtomicAdd32(_, _)),
    export_c_func!(OSAtomicAdd32Barrier(_, _)),
    // Add64
    export_c_func!(OSAtomicAdd64(_, _)),
    export_c_func!(OSAtomicAdd64Barrier(_, _)),
    // Increment32
    export_c_func!(OSAtomicIncrement32(_)),
    export_c_func!(OSAtomicIncrement32Barrier(_)),
    // Decrement32
    export_c_func!(OSAtomicDecrement32(_)),
    export_c_func!(OSAtomicDecrement32Barrier(_)),
    // Increment64
    export_c_func!(OSAtomicIncrement64(_)),
    export_c_func!(OSAtomicIncrement64Barrier(_)),
    // Decrement64
    export_c_func!(OSAtomicDecrement64(_)),
    export_c_func!(OSAtomicDecrement64Barrier(_)),
    // CompareAndSwap32
    export_c_func!(OSAtomicCompareAndSwap32(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwap32Barrier(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwapInt(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwapIntBarrier(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwapLong(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwapLongBarrier(_, _, _)),
    // CompareAndSwap64
    export_c_func!(OSAtomicCompareAndSwap64(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwap64Barrier(_, _, _)),
    // CompareAndSwapPtr
    export_c_func!(OSAtomicCompareAndSwapPtr(_, _, _)),
    export_c_func!(OSAtomicCompareAndSwapPtrBarrier(_, _, _)),
    // Or32
    export_c_func!(OSAtomicOr32(_, _)),
    export_c_func!(OSAtomicOr32Barrier(_, _)),
    export_c_func!(OSAtomicOr32Orig(_, _)),
    export_c_func!(OSAtomicOr32OrigBarrier(_, _)),
    // And32
    export_c_func!(OSAtomicAnd32(_, _)),
    export_c_func!(OSAtomicAnd32Barrier(_, _)),
    export_c_func!(OSAtomicAnd32Orig(_, _)),
    export_c_func!(OSAtomicAnd32OrigBarrier(_, _)),
    // Xor32
    export_c_func!(OSAtomicXor32(_, _)),
    export_c_func!(OSAtomicXor32Barrier(_, _)),
    export_c_func!(OSAtomicXor32Orig(_, _)),
    export_c_func!(OSAtomicXor32OrigBarrier(_, _)),
    // TestAndSet / TestAndClear
    export_c_func!(OSAtomicTestAndSet(_, _)),
    export_c_func!(OSAtomicTestAndSetBarrier(_, _)),
    export_c_func!(OSAtomicTestAndClear(_, _)),
    export_c_func!(OSAtomicTestAndClearBarrier(_, _)),
    // Memory barrier
    export_c_func!(OSMemoryBarrier()),
    // SpinLock
    export_c_func!(OSSpinLockLock(_)),
    export_c_func!(OSSpinLockUnlock(_)),
    export_c_func!(OSSpinLockTry(_)),
];
