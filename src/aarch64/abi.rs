/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! AAPCS64 argument and return-value marshalling.
//!
//! The 32-bit [`crate::abi`] module implements AAPCS (the ARM 32-bit calling
//! convention): the first four arguments go in r0-r3, everything else goes on
//! the stack, and every argument is one 32-bit word. AArch64's calling
//! convention is different enough that it needs its own implementation rather
//! than a parameterised version of the old one:
//!
//! * The first eight integer/pointer arguments go in `x0`-`x7`, and the first
//!   eight floating point arguments go in separate registers, `v0`-`v7`. A
//!   call with four integers and four doubles uses eight registers, not eight
//!   words of four.
//! * A composite type of 16 bytes or less is passed in as many general
//!   registers as it needs. Homogeneous floating point aggregates (HFAs: a
//!   struct of 1-4 `float`s or 1-4 `double`s) are passed in `v` registers.
//! * Anything that does not fit in the remaining registers is passed on the
//!   stack *as a whole*: the argument is not split between registers and
//!   memory.
//! * Results come back in `x0`/`x1` or `v0`-`v3`, and a result too large for
//!   those is returned through a pointer passed in **`x8`** (AAPCS uses r0).
//!
//! Sources: the [ARM AAPCS64 specification][spec] (section 6, "Parameter
//! passing"), and Apple's [Writing ARM64 Code for Apple Platforms][apple],
//! which documents the platform-specific details (`x18` is reserved, the
//! stack must be 16-byte aligned at every public interface, and the caller
//! allocates space for the callee's stack arguments).
//!
//! [spec]: https://github.com/ARM-software/abi-aa/blob/main/aapcs64/aapcs64.rst
//! [apple]: https://developer.apple.com/documentation/xcode/writing-arm64-code-for-apple-platforms
//!
//! Only what the emulator itself needs is implemented: passing arguments when
//! the *host* calls a *guest* function, and reading the result back. Guest to
//! host calls go through `svc` and are handled by [`super::syscall`], which
//! reads the argument registers directly.

use super::cpu::{Cpu, LR, SP};
use crate::mem::Mem;

/// Number of argument registers of each class.
pub const INT_ARG_REGS: usize = 8;
/// Number of floating point/SIMD argument registers.
pub const FP_ARG_REGS: usize = 8;

/// The address that a guest function returns to when the emulator called it.
///
/// The emulator writes a one-instruction trampoline page containing
/// `svc #RETURN_TO_HOST_SVC` and puts its address in `lr`, so a `ret` in guest
/// code lands on an instruction the run loop recognises. `lr` is never
/// inspected for equality with a magic value: the guest could legitimately
/// have kept a copy of it, and comparing addresses would then misfire.
pub const RETURN_TO_HOST_SVC: u32 = 3;

/// Arguments are passed on the stack 16 bytes at a time, and the stack pointer
/// must be 16-byte aligned at every call boundary (AAPCS64 section 6.4).
pub const STACK_ALIGN: u64 = 16;

/// Encode the instruction `svc #imm16`.
pub const fn svc_imm16(imm: u16) -> u32 {
    0xd400_0001 | ((imm as u32) << 5)
}

/// Instruction that returns to the address in `x30`.
pub const RET: u32 = 0xd65f_03c0;

/// The argument area of a call that is being built up.
///
/// AAPCS64 assigns registers in a first-come, first-served manner: each
/// argument takes the next free register of its class if enough are left,
/// otherwise it goes on the stack. The stack area is built in order, and is
/// padded to 16 bytes at the end.
#[derive(Debug, Default)]
pub struct ArgArea {
    pub int_regs: [u64; INT_ARG_REGS],
    pub int_used: usize,
    pub fp_regs: [u64; FP_ARG_REGS],
    pub fp_used: usize,
    pub stack: Vec<u8>,
}

impl ArgArea {
    pub fn new() -> Self {
        Self::default()
    }

    /// Put an integer-width argument in the next general register, or on the
    /// stack if the registers are exhausted.
    pub fn push_int(&mut self, value: u64) {
        if self.int_used < INT_ARG_REGS {
            self.int_regs[self.int_used] = value;
            self.int_used += 1;
        } else {
            self.push_stack_u64(value);
        }
    }

    /// Put a floating point argument in the next vector register, or on the
    /// stack if the registers are exhausted.
    pub fn push_fp(&mut self, bits: u64) {
        if self.fp_used < FP_ARG_REGS {
            self.fp_regs[self.fp_used] = bits;
            self.fp_used += 1;
        } else {
            self.push_stack_u64(bits);
        }
    }

    /// Put an argument that is larger than one register on the stack, aligned
    /// to its natural alignment (8 bytes is the maximum alignment AAPCS64
    /// gives an argument on the stack).
    pub fn push_stack_bytes(&mut self, bytes: &[u8], align: usize) {
        let align = align.clamp(1, 8);
        while self.stack.len() % align != 0 {
            self.stack.push(0);
        }
        self.stack.extend_from_slice(bytes);
    }

    fn push_stack_u64(&mut self, value: u64) {
        self.push_stack_bytes(&value.to_le_bytes(), 8);
    }

    /// Size of the argument area on the stack, rounded up to the 16-byte
    /// alignment the ABI requires.
    pub fn stack_size(&self) -> u64 {
        let len = self.stack.len() as u64;
        len.div_ceil(STACK_ALIGN) * STACK_ALIGN
    }
}

/// A value that can be passed to a guest function as an argument.
///
/// The emulator's own call sites use this; it is deliberately implemented for
/// the small set of types that make sense across the guest/host boundary
/// (integers, floating point, pointers, and tuples of those for functions
/// with several arguments).
pub trait GuestArg {
    fn place(self, args: &mut ArgArea);
}

macro_rules! impl_guest_arg_int {
    ($($ty:ty),* $(,)?) => {
        $(
            impl GuestArg for $ty {
                fn place(self, args: &mut ArgArea) {
                    // Integer arguments narrower than 64 bits are passed in
                    // the low bits of the register; the upper bits are
                    // undefined per the ABI, and the callee must not rely on
                    // them, but zero-extending keeps the emulator's own
                    // traces readable.
                    args.push_int(self as u64);
                }
            }
        )*
    };
}
impl_guest_arg_int!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

impl GuestArg for bool {
    fn place(self, args: &mut ArgArea) {
        args.push_int(self as u64);
    }
}

impl GuestArg for f32 {
    fn place(self, args: &mut ArgArea) {
        args.push_fp(self.to_bits() as u64);
    }
}

impl GuestArg for f64 {
    fn place(self, args: &mut ArgArea) {
        args.push_fp(self.to_bits());
    }
}

/// Tuples are passed as consecutive arguments, in order. This is how the
/// emulator calls a guest function that takes several arguments without
/// writing a bespoke `GuestArg` type for each signature.
impl<A: GuestArg, B: GuestArg> GuestArg for (A, B) {
    fn place(self, args: &mut ArgArea) {
        self.0.place(args);
        self.1.place(args);
    }
}
impl<A: GuestArg, B: GuestArg, C: GuestArg> GuestArg for (A, B, C) {
    fn place(self, args: &mut ArgArea) {
        self.0.place(args);
        self.1.place(args);
        self.2.place(args);
    }
}
impl<A: GuestArg, B: GuestArg, C: GuestArg, D: GuestArg> GuestArg for (A, B, C, D) {
    fn place(self, args: &mut ArgArea) {
        self.0.place(args);
        self.1.place(args);
        self.2.place(args);
        self.3.place(args);
    }
}
impl<A: GuestArg, B: GuestArg, C: GuestArg, D: GuestArg, E: GuestArg> GuestArg for (A, B, C, D, E) {
    fn place(self, args: &mut ArgArea) {
        self.0.place(args);
        self.1.place(args);
        self.2.place(args);
        self.3.place(args);
        self.4.place(args);
    }
}
impl<A: GuestArg, B: GuestArg, C: GuestArg, D: GuestArg, E: GuestArg, F: GuestArg> GuestArg
    for (A, B, C, D, E, F)
{
    fn place(self, args: &mut ArgArea) {
        self.0.place(args);
        self.1.place(args);
        self.2.place(args);
        self.3.place(args);
        self.4.place(args);
        self.5.place(args);
    }
}

/// A value that can be read back from a guest function's return registers.
pub trait GuestRet {
    fn read(cpu: &Cpu) -> Self;
}

impl GuestRet for () {
    fn read(_cpu: &Cpu) {}
}

macro_rules! impl_guest_ret_int {
    ($($ty:ty),* $(,)?) => {
        $(
            impl GuestRet for $ty {
                fn read(cpu: &Cpu) -> Self {
                    cpu.reg(0) as $ty
                }
            }
        )*
    };
}
impl_guest_ret_int!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

impl GuestRet for bool {
    fn read(cpu: &Cpu) -> Self {
        cpu.reg(0) != 0
    }
}

impl GuestRet for f32 {
    fn read(cpu: &Cpu) -> Self {
        cpu.vreg_f32(0)
    }
}

impl GuestRet for f64 {
    fn read(cpu: &Cpu) -> Self {
        cpu.vreg_f64(0)
    }
}

impl<A: GuestRet> GuestRet for (A,) {
    fn read(cpu: &Cpu) -> Self {
        (A::read(cpu),)
    }
}

impl<A: GuestRet, B: GuestRet> GuestRet for (A, B) {
    fn read(cpu: &Cpu) -> Self {
        (A::read(cpu), B::read(cpu))
    }
}

/// A guest function pointer.
///
/// Unlike the 32-bit [`crate::abi::GuestFunction`] this has no Thumb bit: on
/// AArch64 all code is 4-byte aligned and every branch sets the low two bits
/// of `pc` to zero, so the value is simply an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuestFunction(pub u64);

impl GuestFunction {
    pub fn from_addr(addr: u64) -> Self {
        Self(addr)
    }
    pub fn addr(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for GuestFunction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

/// Everything needed to place a call from the emulator into guest code.
///
/// Usage: build one with [`Call::new`], place arguments on it, then
/// [`Call::invoke`]. The saved host register state is restored by
/// [`Call::finish`] once the run loop reports that the guest returned.
#[derive(Debug)]
pub struct Call {
    pub target: GuestFunction,
    /// `lr` to restore afterwards.
    saved_lr: u64,
    /// Bytes this call pushed onto the guest stack, so they can be popped.
    pushed: u64,
    /// Address of the return trampoline, for diagnostics.
    pub return_address: u64,
}

impl Call {
    /// Prepare a call to `target` returning to `return_address`.
    pub fn new(cpu: &Cpu, target: GuestFunction, return_address: u64) -> Self {
        Self {
            target,
            saved_lr: cpu.reg(LR),
            pushed: 0,
            return_address,
        }
    }

    /// Write the arguments and the return address into the CPU and the stack.
    ///
    /// This must be called after the argument area is complete, because only
    /// then is the size of the stack area known.
    pub fn place(&mut self, cpu: &mut Cpu, mem: &mut Mem, args: &ArgArea) {
        let size = args.stack_size();
        if size > 0 {
            let sp = cpu.sp();
            let new_sp = sp - size;
            // The stack must be 16-byte aligned when control reaches guest
            // code. `Mem` is a flat address space, so this is a plain copy.
            crate::aarch64::memory::GuestMem::new(mem)
                .write_bytes(new_sp, &args.stack)
                .expect("stack write for a guest call failed");
            cpu.set_sp(new_sp);
            self.pushed = size;
        }
        for (index, value) in args.int_regs[..args.int_used].iter().enumerate() {
            cpu.set_reg(index, *value);
        }
        for (index, bits) in args.fp_regs[..args.fp_used].iter().enumerate() {
            let mut vector = cpu.vreg(index);
            vector.lo = *bits;
            cpu.set_vreg(index, vector);
        }
        cpu.set_pc(self.target.addr());
        cpu.set_reg(LR, self.return_address);
    }

    /// Undo the stack adjustment and restore `lr` after the call returned.
    pub fn finish(self, cpu: &mut Cpu) {
        if self.pushed > 0 {
            cpu.set_sp(cpu.sp() + self.pushed);
        }
        cpu.set_reg(LR, self.saved_lr);
    }
}

/// The `va_list` layout used by AArch64 Darwin code.
///
/// Unlike the 32-bit `va_list` (a bare pointer), the 64-bit one is a 24-byte
/// structure that tracks both the general-purpose and the vector register
/// save areas, because a variadic function has to spill both. Functions that
/// implement `printf`-family APIs need this; it is defined here, next to the
/// calling convention it belongs to, rather than in the 32-bit
/// [`crate::libc`].
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VaList {
    pub stack: u64,
    pub gr_top: u64,
    pub vr_top: u64,
    pub gr_offs: i32,
    pub vr_offs: i32,
}

impl VaList {
    /// Offset from `gr_top` of the next general purpose argument, if any.
    pub fn next_gpr(&mut self) -> Option<u64> {
        if self.gr_offs + 8 > 0 {
            return None;
        }
        let offset = self.gr_offs;
        self.gr_offs += 8;
        Some(self.gr_top.wrapping_add(offset as u64))
    }

    /// Offset from `vr_top` of the next vector argument, if any.
    pub fn next_vr(&mut self) -> Option<u64> {
        if self.vr_offs + 16 > 0 {
            return None;
        }
        let offset = self.vr_offs;
        self.vr_offs += 16;
        Some(self.vr_top.wrapping_add(offset as u64))
    }
}

/// Where the emulator's return trampoline lives for a given guest.
///
/// The trampoline is one instruction (`svc #`[`RETURN_TO_HOST_SVC`]) in its own
/// page, so that a guest `ret` can never fall through into other code and so
/// that a stray branch into it is caught by the run loop.
pub struct Trampoline {
    pub address: u64,
    /// The page the trampoline was allocated in, so it can be kept alive.
    pub page: u64,
    pub page_size: u64,
}

impl Trampoline {
    /// Allocate a trampoline page and write the return instruction into it.
    pub fn new(mem: &mut Mem) -> Trampoline {
        let page = {
            let mut guest_mem = crate::aarch64::memory::GuestMem::new(mem);
            guest_mem.alloc(crate::mem::PAGE_SIZE)
        };
        let mut guest_mem = crate::aarch64::memory::GuestMem::new(mem);
        guest_mem
            .write::<u32>(page, svc_imm16(RETURN_TO_HOST_SVC as u16))
            .expect("could not write the return trampoline");
        Trampoline {
            address: page,
            page,
            page_size: crate::mem::PAGE_SIZE as u64,
        }
    }

    /// True if `pc` is inside the trampoline page.
    pub fn contains(&self, pc: u64) -> bool {
        pc >= self.page && pc < self.page + self.page_size
    }
}

/// Convenience: the guest stack pointer's alignment invariant.
#[inline]
pub fn is_stack_aligned(sp: u64) -> bool {
    sp % STACK_ALIGN == 0
}

/// The `sp` register is not part of the x0-x30 file, so this assertion
/// documents the invariant that makes [`Call::place`] safe.
#[inline]
pub fn assert_stack_aligned(cpu: &Cpu) {
    debug_assert!(
        is_stack_aligned(cpu.sp()),
        "guest stack pointer {:#x} is not 16-byte aligned",
        cpu.sp()
    );
    let _ = SP;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_fill_x0_to_x7_then_the_stack() {
        let mut args = ArgArea::new();
        for value in 1u64..=10 {
            value.place(&mut args);
        }
        assert_eq!(args.int_used, INT_ARG_REGS);
        assert_eq!(args.int_regs[0], 1);
        assert_eq!(args.int_regs[7], 8);
        assert_eq!(args.stack.len(), 16);
        assert_eq!(&args.stack[..8], &9u64.to_le_bytes());
        assert_eq!(&args.stack[8..], &10u64.to_le_bytes());
    }

    #[test]
    fn integers_and_floats_use_separate_register_files() {
        let mut args = ArgArea::new();
        for value in 0u64..8 {
            value.place(&mut args);
        }
        for value in 0..8 {
            (value as f64).place(&mut args);
        }
        // Eight integers fill x0-x7; eight doubles still fit in v0-v7.
        assert_eq!(args.int_used, 8);
        assert_eq!(args.fp_used, 8);
        assert!(args.stack.is_empty());
        assert_eq!(args.fp_regs[3], 3.0f64.to_bits());
    }

    #[test]
    fn overflow_of_one_register_class_goes_to_the_stack_as_a_whole() {
        let mut args = ArgArea::new();
        for value in 0u64..9 {
            value.place(&mut args);
        }
        // The ninth integer is on the stack and does not consume a register.
        assert_eq!(args.int_used, 8);
        assert_eq!(args.stack.len(), 8);
        assert_eq!(args.stack_size(), 16);
    }

    #[test]
    fn stack_area_is_padded_to_16_bytes() {
        let mut args = ArgArea::new();
        for value in 0u64..9 {
            value.place(&mut args);
        }
        assert_eq!(args.stack_size() % STACK_ALIGN, 0);
    }

    #[test]
    fn floats_are_passed_in_vector_registers() {
        let mut args = ArgArea::new();
        1.5f32.place(&mut args);
        2.5f64.place(&mut args);
        assert_eq!(args.fp_used, 2);
        assert_eq!(args.fp_regs[0] as u32, 1.5f32.to_bits());
        assert_eq!(args.fp_regs[1], 2.5f64.to_bits());
    }

    #[test]
    fn svc_encoding_matches_the_architecture() {
        // `svc #0x80` is what Darwin's libc uses for Unix syscalls.
        assert_eq!(svc_imm16(0x80), 0xd400_1001);
        assert_eq!(svc_imm16(0), 0xd400_0001);
        assert_eq!(RET, 0xd65f_03c0);
    }

    #[test]
    fn va_list_walks_registers_then_gives_up() {
        let mut va = VaList {
            gr_top: 0x1000,
            vr_top: 0x2000,
            gr_offs: -8 * 4,
            vr_offs: -16 * 8,
            stack: 0x3000,
        };
        assert_eq!(va.next_gpr(), Some(0x1000 - 32));
        assert_eq!(va.next_gpr(), Some(0x1000 - 24));
        assert_eq!(va.next_gpr(), Some(0x1000 - 16));
        assert_eq!(va.next_gpr(), Some(0x1000 - 8));
        assert_eq!(va.next_gpr(), None);
        assert_eq!(va.next_vr(), Some(0x2000 - 128));
    }
}
