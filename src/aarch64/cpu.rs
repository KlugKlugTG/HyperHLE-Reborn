/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! AArch64 (arm64) CPU emulation.
//!
//! This is the 64-bit sibling of [`crate::cpu`]. The actual instruction
//! execution is still done by dynarmic, but through its AArch64 front-end
//! (`src/cpu/dynarmic_wrapper/a64.cpp`), which is built only when the
//! `aarch64` feature is enabled.
//!
//! # Address space
//!
//! [`crate::mem`] is a 32-bit address space: `Ptr<T>` is four bytes wide and
//! every 32-bit framework in this emulator depends on that. Rather than
//! rewrite all of it at once (549 distinct uses of `Ptr`/`ConstPtr` across
//! 527 files), arm64 guests run in a **four gibibyte window** starting at
//! zero. The CPU therefore keeps 64-bit registers, the loader places arm64
//! images inside the window, and every memory access that leaves the window
//! is reported as a memory abort.
//!
//! That is sound for position-independent arm64 code, which is what iOS
//! requires: segments are rebased as a whole, so an image can be placed
//! anywhere as long as every pointer-sized value in it is rebased or bound as
//! well. It is *not* sound for 32-bit-hostile layouts such as fixed-address
//! mappings above 4 GiB, and it will hide bugs that come from 64-bit pointer
//! arithmetic. Widening [`crate::mem`] to 64 bits is the long-term fix; the
//! window check lives in one place ([`guest_addr`]) so that the day it is
//! lifted there is a single place to change.
use crate::mem::{ConstPtr, Mem, MutPtr, Ptr};
use touchHLE_dynarmic_wrapper::a64;

/// Every guest address must be below this. See the module documentation.
pub const ADDRESS_SPACE_END: u64 = 0x1_0000_0000;

/// Mask that strips a top byte, as used by arm64e pointer authentication and
/// by the tagged pointers in Foundation (e.g. `NSNumber` small integers).
const TOP_BYTE_MASK: u64 = 0x00ff_ffff_ffff_ffff;

/// Translate a 64-bit guest address into the 32-bit address used by [`Mem`].
///
/// Returns [None] if the address cannot be represented. A failing access is
/// reported to dynarmic as a memory abort, which halts execution, so the
/// failure is loud rather than silent.
#[inline]
pub fn guest_addr(addr: u64) -> Option<u32> {
    if addr < ADDRESS_SPACE_END {
        return Some(addr as u32);
    }
    // arm64 code that uses pointer authentication or tagged pointers may hand
    // us an address with a non-zero top byte. The hardware ignores that byte
    // for ordinary loads and stores when TBI is enabled, and so do we.
    let stripped = addr & TOP_BYTE_MASK;
    (stripped < ADDRESS_SPACE_END).then_some(stripped as u32)
}

/// The last failed guest access, for the fault report. dynarmic does not tell
/// us which address aborted, so the callbacks record it as the access happens.
static LAST_FAULT_ADDRESS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LAST_FAULT_SIZE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAST_FAULT_WRITE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn record_fault(address: u64, size: usize, write: bool) {
    use std::sync::atomic::Ordering;
    // Only the first fault of a run matters: anything later is a consequence
    // of the halt that the first one caused.
    if LAST_FAULT_ADDRESS.swap(address, Ordering::Relaxed) == 0 {
        LAST_FAULT_SIZE.store(size as u32, Ordering::Relaxed);
        LAST_FAULT_WRITE.store(write, Ordering::Relaxed);
    }
}

/// The address and shape of the access that aborted, if any since the last
/// call. Clears the record.
pub fn take_fault() -> Option<(u64, usize, bool)> {
    use std::sync::atomic::Ordering;
    let address = LAST_FAULT_ADDRESS.swap(0, Ordering::Relaxed);
    if address == 0 {
        return None;
    }
    let size = LAST_FAULT_SIZE.swap(0, Ordering::Relaxed) as usize;
    let write = LAST_FAULT_WRITE.swap(false, Ordering::Relaxed);
    Some((address, size, write))
}

fn read_impl<T: crate::mem::SafeRead + Default>(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    error: *mut bool,
) -> T {
    // See the equivalent code in `src/cpu.rs`: a panic must not unwind into
    // dynarmic's C++ frames, so it is turned into a memory abort instead.
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mem = unsafe { &mut *mem.cast::<Mem>() };
        let addr = guest_addr(addr)?;
        Some(mem.read(Ptr::<T, false>::from_bits(addr)))
    }));
    let ok = matches!(res, Ok(Some(_)));
    unsafe { error.write(!ok) };
    match res {
        Ok(Some(value)) => value,
        _ => {
            record_fault(addr, std::mem::size_of::<T>(), false);
            T::default()
        }
    }
}

/// Read 16 bytes as two 64-bit halves.
fn read_u128_impl(mem: *mut a64::touchHLE_Mem, addr: u64, lo: *mut u64, hi: *mut u64, error: *mut bool) {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mem = unsafe { &mut *mem.cast::<Mem>() };
        let addr = guest_addr(addr)?;
        let lo = mem.read(Ptr::<u64, false>::from_bits(addr));
        let hi_addr = guest_addr(addr as u64 + 8)?;
        let hi = mem.read(Ptr::<u64, false>::from_bits(hi_addr));
        Some((lo, hi))
    }));
    let ok = matches!(res, Ok(Some(_)));
    unsafe { error.write(!ok) };
    let (lo_value, hi_value) = match res {
        Ok(Some(values)) => values,
        _ => {
            record_fault(addr, 16, false);
            (0, 0)
        }
    };
    unsafe {
        lo.write(lo_value);
        hi.write(hi_value);
    }
}

fn write_impl<T: crate::mem::SafeWrite>(mem: *mut a64::touchHLE_Mem, addr: u64, value: T) -> bool {
    // See `read_impl`: a panic must become a memory abort, not an unwind
    // through dynarmic's frames.
    let mut null_segment_size = 0;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mem = unsafe { &mut *mem.cast::<Mem>() };
        let addr = guest_addr(addr)
            .unwrap_or_else(|| panic!("guest write at {addr:#x} is outside the address space"));
        null_segment_size = mem.null_segment_size();
        mem.write(Ptr::<T, true>::from_bits(addr), value);
    }));
    if res.is_err() {
        record_fault(addr, std::mem::size_of::<T>(), true);
        return true;
    }
    // Same diagnostic as the 32-bit CPU: report the first store into the null
    // segment as an abort, so a null dereference produces a faulting PC
    // instead of silently writing through NULL.
    if addr < null_segment_size as u64 && crate::mem::null_write_probe_claim() {
        record_fault(addr, std::mem::size_of::<T>(), true);
        return true;
    }
    false
}

#[no_mangle]
extern "C" fn touchHLE_a64_read_u8(mem: *mut a64::touchHLE_Mem, addr: u64, error: *mut bool) -> u8 {
    read_impl(mem, addr, error)
}
#[no_mangle]
extern "C" fn touchHLE_a64_read_u16(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    error: *mut bool,
) -> u16 {
    read_impl(mem, addr, error)
}
#[no_mangle]
extern "C" fn touchHLE_a64_read_u32(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    error: *mut bool,
) -> u32 {
    read_impl(mem, addr, error)
}
#[no_mangle]
extern "C" fn touchHLE_a64_read_u64(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    error: *mut bool,
) -> u64 {
    read_impl(mem, addr, error)
}
#[no_mangle]
extern "C" fn touchHLE_a64_read_u128(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    lo: *mut u64,
    hi: *mut u64,
    error: *mut bool,
) {
    read_u128_impl(mem, addr, lo, hi, error)
}
#[no_mangle]
extern "C" fn touchHLE_a64_write_u8(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    value: u8,
) -> bool {
    write_impl(mem, addr, value)
}
#[no_mangle]
extern "C" fn touchHLE_a64_write_u16(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    value: u16,
) -> bool {
    write_impl(mem, addr, value)
}
#[no_mangle]
extern "C" fn touchHLE_a64_write_u32(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    value: u32,
) -> bool {
    write_impl(mem, addr, value)
}
#[no_mangle]
extern "C" fn touchHLE_a64_write_u64(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    value: u64,
) -> bool {
    write_impl(mem, addr, value)
}
#[no_mangle]
extern "C" fn touchHLE_a64_write_u128(
    mem: *mut a64::touchHLE_Mem,
    addr: u64,
    lo: u64,
    hi: u64,
) -> bool {
    if write_impl(mem, addr, lo) {
        return true;
    }
    let mut null_segment_size = 0;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mem = unsafe { &mut *mem.cast::<Mem>() };
        let addr = guest_addr(addr + 8)
            .unwrap_or_else(|| panic!("guest write at {addr:#x} is outside the address space"));
        null_segment_size = mem.null_segment_size();
        mem.write(Ptr::<u64, true>::from_bits(addr), hi);
    }));
    if res.is_err() {
        return true;
    }
    addr + 8 < null_segment_size as u64 && crate::mem::null_write_probe_claim()
}

/// dynarmic asks this to decide whether it may cache code reads or elide
/// repeated loads. We have no guest-visible memory protection yet, and code is
/// patched at load time (before execution starts), so `false` is the safe and
/// correct answer: it only costs a small amount of re-translation.
#[no_mangle]
extern "C" fn touchHLE_a64_is_read_only_memory(
    _mem: *mut a64::touchHLE_Mem,
    _addr: u64,
) -> bool {
    false
}

/// The register number of the stack pointer as used by [`Cpu::reg`]-style
/// accessors. Not a real index into the register file; see
/// [`Cpu::sp`]/[`Cpu::set_sp`].
pub const SP: usize = 31;
/// The register number of the link register.
pub const LR: usize = 30;
/// The register number of the frame pointer.
pub const FP: usize = 29;
/// The register number of the link register is also the "return address"
/// register in AArch64; kept as an alias for readability.
pub const X0: usize = 0;
/// Register `x16` carries the Darwin system call number. Apple reserves `x16`
/// and `x17` for the platform (IP0/IP1 in the ABI), and `xnu` reads the call
/// number from `x16` on arm64.
pub const SYSCALL_NUMBER_REG: usize = 16;

/// Why CPU execution ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuState {
    /// Execution halted due to using up all remaining ticks (normal execution)
    /// or after the single instruction was executed (step execution).
    Normal,
    /// SVC instruction encountered. The payload is the SVC number.
    Svc(u32),
    /// An error was encountered.
    Error(CpuError),
}

/// A reason that can cause CPU execution to be interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuError {
    /// Memory error during execution (probably a bad pointer).
    MemoryError,
    /// Undefined instruction.
    UndefinedInstruction,
    /// Breakpoint (`brk` instruction).
    Breakpoint,
    /// dynarmic fell back to its interpreter, which this front-end does not
    /// support. Should not happen for well-formed AArch64 code.
    InterpreterFallback,
    /// A cache maintenance instruction was executed while hooking was enabled.
    CacheOperation,
}

pub struct Cpu {
    wrapper: *mut a64::touchHLE_A64Wrapper,
}

impl Drop for Cpu {
    fn drop(&mut self) {
        unsafe { a64::touchHLE_A64Wrapper_delete(self.wrapper) }
    }
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    /// Construct a new CPU instance.
    ///
    /// There is no direct memory access path yet: the 32-bit one relies on the
    /// host's flat mapping of the whole address space, which cannot be
    /// extended to 64-bit guests without also widening [`Mem`]. Every access
    /// goes through [`Mem`] and the callbacks above.
    pub fn new() -> Cpu {
        let wrapper = unsafe {
            a64::touchHLE_A64Wrapper_new(std::ptr::null_mut(), 0, /* rwx_pages: */ false)
        };
        assert!(!wrapper.is_null(), "failed to create the AArch64 CPU");
        Cpu { wrapper }
    }

    /// Read a general purpose register (0-30). Register 31 reads as zero,
    /// because it is the zero register in every AArch64 instruction that
    /// names it as a source.
    pub fn reg(&self, index: usize) -> u64 {
        if index == SP {
            return self.sp();
        }
        unsafe { a64::touchHLE_A64Wrapper_reg(self.wrapper, index) }
    }
    /// Write a general purpose register (0-30). Writing register 31 sets the
    /// stack pointer, matching the way AArch64 encodes `mov sp, xN`.
    pub fn set_reg(&mut self, index: usize, value: u64) {
        if index == SP {
            self.set_sp(value);
            return;
        }
        unsafe { a64::touchHLE_A64Wrapper_set_reg(self.wrapper, index, value) }
    }
    pub fn sp(&self) -> u64 {
        unsafe { a64::touchHLE_A64Wrapper_sp(self.wrapper) }
    }
    pub fn set_sp(&mut self, value: u64) {
        unsafe { a64::touchHLE_A64Wrapper_set_sp(self.wrapper, value) }
    }
    pub fn pc(&self) -> u64 {
        unsafe { a64::touchHLE_A64Wrapper_pc(self.wrapper) }
    }
    pub fn set_pc(&mut self, value: u64) {
        unsafe { a64::touchHLE_A64Wrapper_set_pc(self.wrapper, value) }
    }
    /// Processor state: NZCV in the low bits.
    pub fn pstate(&self) -> u32 {
        unsafe { a64::touchHLE_A64Wrapper_pstate(self.wrapper) }
    }
    pub fn set_pstate(&mut self, value: u32) {
        unsafe { a64::touchHLE_A64Wrapper_set_pstate(self.wrapper, value) }
    }
    /// The "negative", "zero", "carry" and "overflow" condition flags, as
    /// stored in the top four bits of the guest's NZCV register.
    pub fn nzcv(&self) -> u32 {
        self.pstate() >> 28
    }
    pub fn set_nzcv(&mut self, nzcv: u32) {
        let pstate = self.pstate() & 0x0fff_ffff;
        self.set_pstate(pstate | ((nzcv & 0xf) << 28));
    }
    pub fn fpsr(&self) -> u32 {
        unsafe { a64::touchHLE_A64Wrapper_fpsr(self.wrapper) }
    }
    pub fn set_fpsr(&mut self, value: u32) {
        unsafe { a64::touchHLE_A64Wrapper_set_fpsr(self.wrapper, value) }
    }
    pub fn fpcr(&self) -> u32 {
        unsafe { a64::touchHLE_A64Wrapper_fpcr(self.wrapper) }
    }
    pub fn set_fpcr(&mut self, value: u32) {
        unsafe { a64::touchHLE_A64Wrapper_set_fpcr(self.wrapper, value) }
    }
    /// Read a 128-bit vector register as two 64-bit halves.
    pub fn vreg(&self, index: usize) -> a64::Vector {
        let mut lo = 0;
        let mut hi = 0;
        unsafe { a64::touchHLE_A64Wrapper_vreg(self.wrapper, index, &mut lo, &mut hi) };
        a64::Vector { lo, hi }
    }
    pub fn set_vreg(&mut self, index: usize, value: a64::Vector) {
        unsafe { a64::touchHLE_A64Wrapper_set_vreg(self.wrapper, index, value.lo, value.hi) }
    }
    /// Read a vector register as a `f32`.
    pub fn vreg_f32(&self, index: usize) -> f32 {
        f32::from_bits(self.vreg(index).lo as u32)
    }
    /// Read a vector register as a `f64`.
    pub fn vreg_f64(&self, index: usize) -> f64 {
        f64::from_bits(self.vreg(index).lo)
    }
    /// Write the low 64 bits of a vector register from a `f64`.
    pub fn set_vreg_f64(&mut self, index: usize, value: f64) {
        let mut vector = self.vreg(index);
        vector.lo = value.to_bits();
        self.set_vreg(index, vector);
    }
    /// Write the low 32 bits of a vector register from a `f32`.
    pub fn set_vreg_f32(&mut self, index: usize, value: f32) {
        let mut vector = self.vreg(index);
        vector.lo = (vector.lo & 0xffff_ffff_0000_0000) | value.to_bits() as u64;
        self.set_vreg(index, vector);
    }

    /// Set the value guest code reads when it reads `TPIDR_EL0`. This is
    /// per-thread state that is not part of [`a64::touchHLE_A64Context`], so
    /// it must be set again on every thread switch.
    pub fn set_tpidr(&mut self, value: u64) {
        unsafe { a64::touchHLE_A64Wrapper_set_tpidr(self.wrapper, value) }
    }
    pub fn tpidr(&self) -> u64 {
        unsafe { a64::touchHLE_A64Wrapper_tpidr(self.wrapper) }
    }

    /// The virtual counter (`CNTVCT_EL0`/`CNTPCT_EL0`), in units of 1/24MHz.
    pub fn cntpct(&self) -> u64 {
        unsafe { a64::touchHLE_A64Wrapper_cntpct(self.wrapper) }
    }

    /// Start address of the instruction that raised the most recent
    /// [`CpuError`]. Only meaningful immediately after [`Self::run_or_step`]
    /// returned an error.
    pub fn last_exception_pc(&self) -> u64 {
        unsafe { a64::touchHLE_A64Wrapper_last_exception_pc(self.wrapper) }
    }

    /// Swap the current state of the CPU with the state stored in the context
    /// object.
    pub fn swap_context(&mut self, context: &mut a64::touchHLE_A64Context) {
        unsafe { a64::touchHLE_A64Wrapper_swap_context(self.wrapper, context) }
    }

    /// Clear dynarmic's instruction cache for a range of addresses. Needed
    /// whenever guest code is written or patched after it has been executed.
    /// The Darwin system call number, which arm64 passes in `x16` rather than
    /// in a register dynarmic names. See [`super::syscall`].
    pub fn syscall_number(&self) -> i64 {
        self.reg(SYSCALL_NUMBER_REG) as i64
    }

    /// Set the Darwin system call number; used by tests and by the run loop
    /// when it has to resume a syscall it did not complete.
    pub fn set_syscall_number(&mut self, number: i64) {
        self.set_reg(SYSCALL_NUMBER_REG, number as u64)
    }

    pub fn invalidate_cache_range(&mut self, base: u64, size: u64) {
        unsafe { a64::touchHLE_A64Wrapper_invalidate_cache_range(self.wrapper, base, size) }
    }

    /// Start CPU execution.
    ///
    /// If `ticks` is [Some], it is used as an abstract time limit (in units of
    /// 1/24MHz) and is reduced, in place, by the amount actually spent, so the
    /// caller can keep a consistent notion of remaining time. If `ticks` is
    /// [None], the CPU executes exactly one instruction ("stepping").
    #[must_use]
    pub fn run_or_step(&mut self, mem: &mut Mem, ticks: Option<&mut u64>) -> CpuState {
        let mem_ptr = (mem as *mut Mem).cast::<a64::touchHLE_Mem>();
        let status = match ticks {
            Some(ticks) => {
                let mut value = *ticks;
                let status = unsafe {
                    a64::touchHLE_A64Wrapper_run_or_step(self.wrapper, mem_ptr, &mut value)
                };
                *ticks = value;
                status
            }
            None => unsafe {
                a64::touchHLE_A64Wrapper_run_or_step(self.wrapper, mem_ptr, std::ptr::null_mut())
            },
        };
        if let Some(svc) = a64::status::svc_number(status) {
            return CpuState::Svc(svc);
        }
        match status {
            a64::status::NORMAL => CpuState::Normal,
            a64::status::MEMORY_ABORT => CpuState::Error(CpuError::MemoryError),
            a64::status::UNDEFINED_INSTRUCTION => CpuState::Error(CpuError::UndefinedInstruction),
            a64::status::BREAKPOINT => CpuState::Error(CpuError::Breakpoint),
            a64::status::INTERPRETER_FALLBACK => CpuState::Error(CpuError::InterpreterFallback),
            a64::status::CACHE_OPERATION => CpuState::Error(CpuError::CacheOperation),
            other => panic!("unexpected status from the AArch64 CPU: {other}"),
        }
    }

    /// Read guest memory using the same address translation as the CPU.
    pub fn read<T: crate::mem::SafeRead>(&self, mem: &Mem, addr: u64) -> Option<T> {
        let addr = guest_addr(addr)?;
        Some(mem.read(ConstPtr::<T>::from_bits(addr)))
    }
    /// Write guest memory using the same address translation as the CPU.
    /// Returns false if the address is outside the address space.
    pub fn write<T: crate::mem::SafeWrite>(&mut self, mem: &mut Mem, addr: u64, value: T) -> bool {
        match guest_addr(addr) {
            Some(addr) => {
                mem.write(MutPtr::<T>::from_bits(addr), value);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode a sequence of instruction words as guest memory bytes.
    fn code(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn movz_x0(imm: u16) -> u32 {
        0xd280_0000 | ((imm as u32) << 5)
    }
    fn add_x0_x0_imm(imm: u16) -> u32 {
        0x9100_0000 | ((imm as u32) << 10)
    }
    const RET: u32 = 0xd65f_03c0;

    /// Load `bytes` at `addr` into guest memory.
    fn place(mem: &mut Mem, addr: u32, bytes: &[u8]) {
        for (i, byte) in bytes.iter().enumerate() {
            mem.write(MutPtr::<u8>::from_bits(addr + i as u32), *byte);
        }
    }

    #[test]
    fn guest_addr_rejects_high_addresses() {
        assert_eq!(guest_addr(0x1234), Some(0x1234));
        assert_eq!(guest_addr(0x1_0000_0000), None);
        // A tagged pointer with a non-zero top byte is stripped, like TBI.
        assert_eq!(guest_addr(0x0000_00ff_0000_1234), Some(0x1234));
    }

    #[test]
    fn runs_a_tiny_function() {
        let mut mem = Mem::new();
        let base = 0x4000;
        place(&mut mem, base, &code(&[movz_x0(7), add_x0_x0_imm(35), RET]));

        let mut cpu = Cpu::new();
        cpu.set_pc(base as u64);
        // A return address that is not executable: if `ret` is reached, the
        // next fetch will abort, which is what we use to detect it below.
        cpu.set_reg(LR, 0xffff_0000);
        let state = cpu.run_or_step(&mut mem, Some(&mut 1000));
        assert_eq!(state, CpuState::Normal);
        assert_eq!(cpu.reg(X0), 42);
        assert_eq!(cpu.pc(), 0xffff_0000);
    }

    #[test]
    fn single_step_executes_one_instruction() {
        let mut mem = Mem::new();
        let base = 0x8000;
        place(&mut mem, base, &code(&[movz_x0(1), add_x0_x0_imm(1), RET]));

        let mut cpu = Cpu::new();
        cpu.set_pc(base as u64);
        assert_eq!(cpu.run_or_step(&mut mem, None), CpuState::Normal);
        assert_eq!(cpu.reg(X0), 1);
        assert_eq!(cpu.pc(), base as u64 + 4);
        assert_eq!(cpu.run_or_step(&mut mem, None), CpuState::Normal);
        assert_eq!(cpu.reg(X0), 2);
    }

    #[test]
    fn svc_number_is_reported() {
        let mut mem = Mem::new();
        let base = 0x9000;
        // `svc #0x80` is the Darwin Unix syscall instruction.
        let svc = 0xd400_0001 | (0x80 << 5);
        place(&mut mem, base, &code(&[movz_x0(3), svc, RET]));

        let mut cpu = Cpu::new();
        cpu.set_pc(base as u64);
        assert_eq!(cpu.run_or_step(&mut mem, Some(&mut 1000)), CpuState::Svc(0x80));
        assert_eq!(cpu.reg(X0), 3);
    }

    #[test]
    fn svc_zero_is_distinguishable_from_normal() {
        let mut mem = Mem::new();
        let base = 0xa000;
        let svc = 0xd400_0001;
        place(&mut mem, base, &code(&[svc]));

        let mut cpu = Cpu::new();
        cpu.set_pc(base as u64);
        assert_eq!(cpu.run_or_step(&mut mem, Some(&mut 1000)), CpuState::Svc(0));
    }

    #[test]
    fn bad_pointer_is_a_memory_error() {
        let mut mem = Mem::new();
        let base = 0xb000;
        // `ldr x0, [x1]` with x1 pointing outside the window.
        let ldr = 0xf940_0020;
        place(&mut mem, base, &code(&[ldr]));

        let mut cpu = Cpu::new();
        cpu.set_pc(base as u64);
        cpu.set_reg(1, 0x1_0000_0000);
        assert_eq!(
            cpu.run_or_step(&mut mem, Some(&mut 1000)),
            CpuState::Error(CpuError::MemoryError)
        );
    }

    #[test]
    fn stack_pointer_is_separate_from_register_31() {
        let mut cpu = Cpu::new();
        cpu.set_sp(0x7fff_0000);
        assert_eq!(cpu.sp(), 0x7fff_0000);
        assert_eq!(cpu.reg(SP), 0x7fff_0000);
        cpu.set_reg(0, 1234);
        assert_eq!(cpu.reg(0), 1234);
    }
}
