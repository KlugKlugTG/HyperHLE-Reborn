/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Low-level bindings for the AArch64 (arm64) front-end of dynarmic.
//!
//! This mirrors `a64.cpp`. The Rust declarations here are the single source
//! of truth for names and signatures: if you change one side, change the
//! other, and prefer adding a new function to renaming an existing one.
//!
//! Only available when the `aarch64` feature is enabled. The safe,
//! higher-level wrapper lives in [`crate::aarch64::cpu`].
#![allow(non_snake_case)]

#[allow(non_camel_case_types)]
pub type touchHLE_Mem = std::ffi::c_void;
#[allow(non_camel_case_types)]
pub type touchHLE_A64Wrapper = std::ffi::c_void;

/// A 128-bit Advanced SIMD register, as two 64-bit halves. Field order
/// matches `std::array<std::uint64_t, 2>` on the C++ side.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Vector {
    pub lo: u64,
    pub hi: u64,
}

impl std::fmt::Debug for Vector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Vector({:#018x}{:016x})", self.hi, self.lo)
    }
}

impl Vector {
    pub const ZERO: Vector = Vector { lo: 0, hi: 0 };

    pub fn from_u64(value: u64) -> Vector {
        Vector { lo: value, hi: 0 }
    }

    /// The vector as a 16-byte little-endian array, which is how it appears
    /// in guest memory.
    pub fn to_bytes(self) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        bytes[0..8].copy_from_slice(&self.lo.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.hi.to_le_bytes());
        bytes
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Vector {
        let mut lo = [0u8; 8];
        let mut hi = [0u8; 8];
        lo.copy_from_slice(&bytes[0..8]);
        hi.copy_from_slice(&bytes[8..16]);
        Vector {
            lo: u64::from_le_bytes(lo),
            hi: u64::from_le_bytes(hi),
        }
    }
}

/// The full guest CPU state. Matches `touchHLE_A64Context` in `a64.cpp`.
///
/// `x[31]` does not exist: in every AArch64 instruction, register number 31
/// means either the stack pointer or the zero register depending on the
/// instruction, so SP has a field of its own.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct touchHLE_A64Context {
    pub x: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    pub pstate: u32,
    pub fpsr: u32,
    pub fpcr: u32,
    pub padding: u32,
    pub v: [Vector; 32],
}

impl Default for touchHLE_A64Context {
    fn default() -> Self {
        Self::new()
    }
}

impl touchHLE_A64Context {
    pub fn new() -> Self {
        touchHLE_A64Context {
            x: [0; 31],
            sp: 0,
            pc: 0,
            pstate: 0,
            fpsr: 0,
            fpcr: 0,
            padding: 0,
            v: [Vector::ZERO; 32],
        }
    }

    /// The stack pointer and program counter, for call sites that care about
    /// both (e.g. logging a context switch).
    pub fn sp_pc(&self) -> (u64, u64) {
        (self.sp, self.pc)
    }
}

/// Status codes returned by `touchHLE_A64Wrapper_run_or_step`.
///
/// SVC numbers cannot be returned directly, because SVC #0 is a meaningful
/// Darwin supervisor call and `0` already means "ran out of ticks", so SVC
/// numbers are offset by one. Always go through [`svc_number`] rather than
/// comparing against a number by hand.
pub mod status {
    pub const NORMAL: i32 = 0;
    pub const MEMORY_ABORT: i32 = -1;
    pub const UNDEFINED_INSTRUCTION: i32 = -2;
    pub const BREAKPOINT: i32 = -3;
    pub const INTERPRETER_FALLBACK: i32 = -4;
    pub const CACHE_OPERATION: i32 = -5;

    /// The offset applied to SVC numbers, see the module documentation.
    const SVC_OFFSET: i32 = 1;

    /// If `status` reports an SVC, the SVC number.
    pub fn svc_number(status: i32) -> Option<u32> {
        (status >= SVC_OFFSET).then_some((status - SVC_OFFSET) as u32)
    }
}

// The memory callbacks below are exported from the main crate, where they have
// access to the guest `Mem`. This package only calls them.
extern "C" {
    pub fn touchHLE_a64_read_u8(mem: *mut touchHLE_Mem, addr: u64, error: *mut bool) -> u8;
    pub fn touchHLE_a64_read_u16(mem: *mut touchHLE_Mem, addr: u64, error: *mut bool) -> u16;
    pub fn touchHLE_a64_read_u32(mem: *mut touchHLE_Mem, addr: u64, error: *mut bool) -> u32;
    pub fn touchHLE_a64_read_u64(mem: *mut touchHLE_Mem, addr: u64, error: *mut bool) -> u64;
    pub fn touchHLE_a64_read_u128(
        mem: *mut touchHLE_Mem,
        addr: u64,
        lo: *mut u64,
        hi: *mut u64,
        error: *mut bool,
    );
    pub fn touchHLE_a64_write_u8(mem: *mut touchHLE_Mem, addr: u64, value: u8) -> bool;
    pub fn touchHLE_a64_write_u16(mem: *mut touchHLE_Mem, addr: u64, value: u16) -> bool;
    pub fn touchHLE_a64_write_u32(mem: *mut touchHLE_Mem, addr: u64, value: u32) -> bool;
    pub fn touchHLE_a64_write_u64(mem: *mut touchHLE_Mem, addr: u64, value: u64) -> bool;
    pub fn touchHLE_a64_write_u128(mem: *mut touchHLE_Mem, addr: u64, lo: u64, hi: u64) -> bool;
    pub fn touchHLE_a64_is_read_only_memory(mem: *mut touchHLE_Mem, addr: u64) -> bool;
}

extern "C" {
    /// `fastmem_ptr` is the base of a flat host mapping of guest memory, or
    /// null. `null_page_count` is the number of leading pages that bookkeeping
    /// wants to treat specially (see `Mem::null_segment_size`). `rwx_pages`
    /// requests that all guest pages be executable.
    pub fn touchHLE_A64Wrapper_new(
        fastmem_ptr: *mut u8,
        null_page_count: usize,
        rwx_pages: bool,
    ) -> *mut touchHLE_A64Wrapper;
    pub fn touchHLE_A64Wrapper_delete(cpu: *mut touchHLE_A64Wrapper);

    pub fn touchHLE_A64Wrapper_reg(cpu: *const touchHLE_A64Wrapper, index: usize) -> u64;
    pub fn touchHLE_A64Wrapper_set_reg(cpu: *mut touchHLE_A64Wrapper, index: usize, value: u64);

    pub fn touchHLE_A64Wrapper_sp(cpu: *const touchHLE_A64Wrapper) -> u64;
    pub fn touchHLE_A64Wrapper_set_sp(cpu: *mut touchHLE_A64Wrapper, value: u64);
    pub fn touchHLE_A64Wrapper_pc(cpu: *const touchHLE_A64Wrapper) -> u64;
    pub fn touchHLE_A64Wrapper_set_pc(cpu: *mut touchHLE_A64Wrapper, value: u64);

    pub fn touchHLE_A64Wrapper_pstate(cpu: *const touchHLE_A64Wrapper) -> u32;
    pub fn touchHLE_A64Wrapper_set_pstate(cpu: *mut touchHLE_A64Wrapper, value: u32);
    pub fn touchHLE_A64Wrapper_fpsr(cpu: *const touchHLE_A64Wrapper) -> u32;
    pub fn touchHLE_A64Wrapper_set_fpsr(cpu: *mut touchHLE_A64Wrapper, value: u32);
    pub fn touchHLE_A64Wrapper_fpcr(cpu: *const touchHLE_A64Wrapper) -> u32;
    pub fn touchHLE_A64Wrapper_set_fpcr(cpu: *mut touchHLE_A64Wrapper, value: u32);

    pub fn touchHLE_A64Wrapper_vreg(
        cpu: *const touchHLE_A64Wrapper,
        index: usize,
        lo: *mut u64,
        hi: *mut u64,
    );
    pub fn touchHLE_A64Wrapper_set_vreg(
        cpu: *mut touchHLE_A64Wrapper,
        index: usize,
        lo: u64,
        hi: u64,
    );

    pub fn touchHLE_A64Wrapper_set_tpidr(cpu: *mut touchHLE_A64Wrapper, tpidr: u64);
    pub fn touchHLE_A64Wrapper_tpidr(cpu: *const touchHLE_A64Wrapper) -> u64;

    pub fn touchHLE_A64Wrapper_swap_context(
        cpu: *mut touchHLE_A64Wrapper,
        context: *mut touchHLE_A64Context,
    );

    pub fn touchHLE_A64Wrapper_invalidate_cache_range(
        cpu: *mut touchHLE_A64Wrapper,
        start: u64,
        size: u64,
    );

    /// Runs until the tick budget is spent, or a halting condition is hit.
    /// If `ticks` is null, executes a single instruction instead. When `ticks`
    /// is not null it is updated in place with the number of ticks left.
    pub fn touchHLE_A64Wrapper_run_or_step(
        cpu: *mut touchHLE_A64Wrapper,
        mem: *mut touchHLE_Mem,
        ticks: *mut u64,
    ) -> i32;

    pub fn touchHLE_A64Wrapper_last_exception_pc(cpu: *const touchHLE_A64Wrapper) -> u64;
    pub fn touchHLE_A64Wrapper_cntpct(cpu: *const touchHLE_A64Wrapper) -> u64;
}
