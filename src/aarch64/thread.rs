/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Running arm64 guest code: the stack, the thread pointer, and the boundary
//! between the emulator and the guest.
//!
//! This module is the arm64 counterpart of the parts of
//! [crate::environment::Environment] that deal with entering and leaving guest
//! code, but it is deliberately standalone: it owns a [Mem] and a [Cpu] and
//! knows nothing about Objective-C, UIKit or the app bundle. That makes it
//! usable as soon as a Mach-O file has been loaded, which is what makes it
//! possible to bring up arm64 support without a working arm64 dyld: the
//! emulator can run a static arm64 test binary (see `src/bin/arm64-run.rs`)
//! and the whole CPU/memory/ABI/syscall path gets exercised end to end.
//!
//! Two rules make the host/guest boundary safe:
//!
//! * A call from the emulator into guest code always returns through the
//!   trampoline page (see [super::abi::Trampoline]), which contains a single
//!   `svc` instruction with the private number
//!   [super::abi::RETURN_TO_HOST_SVC]. The run loop stops there.
//! * A call from guest code into the emulator always goes through `svc #0x80`
//!   with the call number in `x16`, as on real Darwin. Those are decoded by
//!   [super::syscall].

use super::abi::{
    ArgArea, Call, GuestArg, GuestFunction, GuestRet, Trampoline, RETURN_TO_HOST_SVC,
};
use super::cpu::{Cpu, CpuError, CpuState, FP, LR, SP};
use super::host::HostBridge;
use super::load::Image;
use super::memory::GuestMem;
use super::syscall::{self, Completion, Host, StdioHost, SVC_IMMEDIATE};
use crate::mem::Mem;

/// Where the guest stack ends. iOS apps get a stack near the top of the
/// 47-bit user address space, but the emulator's window is 4 GiB (see
/// [super::memory]), so the stack goes just below the top of the window,
/// leaving room for the image and the heap below it.
pub const STACK_TOP: u64 = 0x7ff0_0000;

/// How much stack the guest gets by default. This matches the 8 MiB that
/// `LC_MAIN` requests in practice (`stacksize` is usually zero, and dyld then
/// uses the default main thread stack size).
pub const STACK_SIZE: u64 = 8 << 20;

/// Size of the thread-local storage block put at the top of the stack area.
///
/// Real Darwin puts the TLS block in a separate allocation and points
/// `TPIDRRO_EL0` at its *end* (the ABI uses negative offsets from the thread
/// pointer). 16 KiB is more than any app needs for static TLS and keeps the
/// layout simple: the block is the last thing below [STACK_TOP].
pub const TLS_SIZE: u64 = 0x4000;

/// Why guest execution stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// Guest code returned through the trampoline.
    Returned,
    /// The guest called `exit`.
    Exited(i32),
}

/// A failure that stopped guest execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineError {
    /// The guest touched memory it cannot touch, or the emulator handed the
    /// CPU an address outside the window.
    MemoryFault {
        /// The address of the failed access, or 0 if it was not recorded.
        address: u64,
        /// Where the guest was executing.
        pc: u64,
        /// The return address and stack pointer at the fault.
        lr: u64,
        sp: u64,
    },
    /// dynarmic hit an instruction it does not implement.
    UndefinedInstruction,
    /// The guest executed `brk`.
    Breakpoint,
    /// dynarmic fell back to its interpreter. This front-end has no
    /// interpreter, so it cannot continue.
    InterpreterFallback,
    /// The guest executed a `svc` that is neither a Darwin syscall nor the
    /// return trampoline.
    UnknownSvc(u32),
    /// The stack pointer was not 16-byte aligned when guest code was entered.
    MisalignedStack(u64),
    /// The emulator could not reserve guest memory it needs for itself.
    ///
    /// This is the emulator running out of address space, not the app: the
    /// stack, the trampoline page and the stub page are all allocated before
    /// guest code starts.
    AllocationFailed {
        /// How many bytes were asked for.
        size: u64,
    },
    /// A guest address that the emulator's memory window cannot represent.
    BadAddress {
        /// The address the guest wanted.
        address: u64,
        /// How many bytes the access covered, or zero when only the start of
        /// the access was known.
        size: u64,
    },
    /// A push onto the stack ran below the bottom of the stack allocation.
    StackOverflow {
        /// The address the store would have used.
        address: u64,
        /// The lowest address the stack may use.
        limit: u64,
    },
}

impl std::fmt::Display for MachineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MachineError::MemoryFault {
                address,
                pc,
                lr,
                sp,
            } => {
                write!(f, "guest memory fault")?;
                if *address != 0 {
                    write!(f, " at address {address:#x}")?;
                }
                // A zero program counter means the fault was raised while the
                // emulator was setting up or binding, where there is no guest
                // instruction to point at. Printing "pc 0x0" there would read
                // as if the guest had jumped to null.
                if *pc != 0 {
                    write!(f, " in {pc:#x}")?;
                    if *lr != 0 {
                        write!(f, " (lr {lr:#x})")?;
                    }
                    if *sp != 0 {
                        write!(f, " with sp {sp:#x}")?;
                    }
                }
                Ok(())
            }
            MachineError::UndefinedInstruction => write!(f, "undefined instruction"),
            MachineError::Breakpoint => write!(f, "breakpoint instruction"),
            MachineError::InterpreterFallback => {
                write!(
                    f,
                    "dynarmic interpreter fallback (unimplemented instruction)"
                )
            }
            MachineError::UnknownSvc(imm) => write!(f, "unexpected svc #{imm:#x}"),
            MachineError::MisalignedStack(sp) => {
                write!(f, "guest stack pointer {sp:#x} is not 16-byte aligned")
            }
            MachineError::AllocationFailed { size } => write!(
                f,
                "the emulator could not reserve {size:#x} bytes of guest memory \
                 for itself (the guest address space is full)"
            ),
            MachineError::BadAddress { address, size } => {
                write!(f, "guest access at {address:#x}")?;
                if *size != 0 {
                    write!(f, " of {size:#x} bytes")?;
                }
                write!(
                    f,
                    " is outside the {:#x}-byte window this runtime maps",
                    super::memory::WINDOW_SIZE
                )
            }
            MachineError::StackOverflow { address, limit } => write!(
                f,
                "the guest stack overflowed: a store at {address:#x} went below \
                 the bottom of the stack at {limit:#x}"
            ),
        }
    }
}

impl std::error::Error for MachineError {}

impl From<super::memory::AddrError> for MachineError {
    /// An address outside the window the guest can reach. Reported through
    /// [`MachineError::BadAddress`] so the number survives: a fault during
    /// stack setup or binding has no program counter to fall back on, and the
    /// address is the only thing that says which pointer was wrong.
    fn from(error: super::memory::AddrError) -> Self {
        MachineError::BadAddress {
            address: error.address(),
            size: error.size(),
        }
    }
}

impl From<CpuError> for MachineError {
    fn from(error: CpuError) -> Self {
        match error {
            CpuError::MemoryError => MachineError::MemoryFault {
                address: 0,
                pc: 0,
                lr: 0,
                sp: 0,
            },
            CpuError::UndefinedInstruction => MachineError::UndefinedInstruction,
            CpuError::Breakpoint => MachineError::Breakpoint,
            CpuError::InterpreterFallback => MachineError::InterpreterFallback,
            CpuError::CacheOperation => MachineError::InterpreterFallback,
        }
    }
}

/// A loaded arm64 image together with the memory and CPU that run it.
pub struct Machine {
    pub mem: Mem,
    pub cpu: Cpu,
    /// Classes, selectors and method tables the image carries, plus the host
    /// methods that stand in for the system frameworks.
    pub objc: super::objc::Runtime,
    pub image: Image,
    pub trampoline: Trampoline,
    /// Native implementations of the functions the image imports. See
    /// [super::host]: a stub is a single `svc`, so a call into one comes back
    /// here instead of running guest code.
    pub bridge: HostBridge,
    /// Address of the first byte below the guest stack.
    stack_limit: u64,
    /// Where the environment strings and the argument vector were written.
    argv_address: Option<u64>,
}

impl Machine {
    /// Prepare to run `image`: set up the stack, the TLS block and the
    /// trampoline, and tell the CPU that the image's code is new.
    pub fn new(image: Image) -> Result<Machine, MachineError> {
        let mut mem = Mem::new();
        let bridge = HostBridge::new(&mut mem)?;
        Machine::with_memory(image, mem, bridge)
    }

    /// Like [Machine::new], but with memory the caller has already loaded the
    /// image into, and the host stub table dyld already bound imports against.
    ///
    /// Both have to be the caller's: loading and running share one [Mem], and
    /// a bridge created here would have different stub indices than the ones
    /// already written into the guest's binding slots, so every imported call
    /// would land on the wrong function.
    pub fn with_memory(
        image: Image,
        mut mem: Mem,
        bridge: HostBridge,
    ) -> Result<Machine, MachineError> {
        let objc = super::objc::Runtime::from_image(&image, &mut mem);
        Machine::with_parts(image, mem, bridge, objc)
    }

    /// Like [Machine::with_memory], but with an Objective-C runtime the caller
    /// has already built. Load-time binding needs the runtime to answer class
    /// symbols, and rebuilding it here would forget every class the binding
    /// step resolved, so both steps have to share one.
    pub fn with_parts(
        image: Image,
        mut mem: Mem,
        bridge: HostBridge,
        objc: super::objc::Runtime,
    ) -> Result<Machine, MachineError> {
        let cpu = Cpu::new();

        // The stack and the TLS block are one allocation so that the thread
        // pointer can be computed from the stack top without a separate
        // allocation that might land somewhere else in the address space.
        let stack_limit = STACK_TOP - STACK_SIZE;
        let reserved = {
            let mut guest_mem = GuestMem::new(&mut mem);
            // `alloc_fixed` claims an exact range and zeroes it, which is what
            // the guest expects of a fresh stack: the Darwin startup code
            // reads the argument vector from it and nothing may be stale.
            guest_mem
                .as_mem_mut()
                .alloc_fixed(stack_limit as u32, STACK_SIZE as u32)
        };
        if !reserved {
            return Err(MachineError::AllocationFailed { size: STACK_SIZE });
        }

        let trampoline = Trampoline::new(&mut mem);

        let mut machine = Machine {
            mem,
            cpu,
            objc,
            image,
            trampoline,
            bridge,
            stack_limit,
            argv_address: None,
        };
        machine.reset_stack();
        machine.invalidate_code();
        Ok(machine)
    }

    /// Put the stack pointer back to the top of the stack and point the
    /// thread pointer at the TLS block.
    ///
    /// Darwin's `%tp` is `TPIDRRO_EL0`, and thread-local variables live at
    /// negative offsets from it, so the thread pointer is the *end* of the
    /// block, not its start.
    pub fn reset_stack(&mut self) {
        self.cpu.set_sp(STACK_TOP);
        self.cpu.set_tpidr(STACK_TOP);
    }

    /// The register file is only the beginning: dynarmic caches translated
    /// basic blocks, so freshly loaded code must be invalidated or the guest
    /// would execute whatever used to be at those addresses (or nothing at
    /// all on the very first run).
    pub fn invalidate_code(&mut self) {
        if let Some((start, size)) = self.image.text_range {
            self.cpu.invalidate_cache_range(start, size);
        }
    }

    /// Write the argument vector and the environment onto the stack, the way
    /// dyld lays them out before jumping to `main`.
    ///
    /// Returns the address of the `argv` array, which is also the `argv`
    /// argument of `main`. `argc` is `argv.len()`.
    pub fn push_argv(&mut self, argv: &[&str]) -> Result<u64, MachineError> {
        let mut sp = self.cpu.sp();
        let mut pointers = Vec::with_capacity(argv.len());

        // Strings first, from the top of the stack downwards, so that the
        // pointer array can be written below them afterwards. Each string is
        // rounded up to 16 bytes to keep the array itself aligned.
        for arg in argv.iter().rev() {
            let mut bytes = arg.as_bytes().to_vec();
            bytes.push(0);
            let size = (bytes.len() as u64).div_ceil(16) * 16;
            sp -= size;
            GuestMem::new(&mut self.mem)
                .write_bytes(sp, &bytes)
                .map_err(MachineError::from)?;
            pointers.push(sp);
        }
        pointers.reverse();

        // The array is `argc` pointers, a NULL terminator for `argv`, a NULL
        // terminator for `envp`, and a NULL for Apple's fourth argument.
        let array_size = ((pointers.len() as u64) + 3) * 8;
        let array_size = array_size.div_ceil(16) * 16;
        sp -= array_size;
        if sp < self.stack_limit {
            return Err(MachineError::StackOverflow {
                address: sp,
                limit: self.stack_limit,
            });
        }
        {
            let mut guest_mem = GuestMem::new(&mut self.mem);
            for (index, pointer) in pointers.iter().enumerate() {
                guest_mem
                    .write::<u64>(sp + index as u64 * 8, *pointer)
                    .map_err(MachineError::from)?;
            }
            for index in pointers.len()..pointers.len() + 3 {
                guest_mem
                    .write::<u64>(sp + index as u64 * 8, 0)
                    .map_err(MachineError::from)?;
            }
        }
        self.cpu.set_sp(sp);
        self.argv_address = Some(sp);
        Ok(sp)
    }

    /// Call a guest function with the arguments in `args` and run until it
    /// returns, leaving the result in the registers for the caller to read
    /// with [GuestRet].
    pub fn call_raw(
        &mut self,
        target: GuestFunction,
        args: &ArgArea,
        host: &mut dyn Host,
    ) -> Result<RunOutcome, MachineError> {
        if !super::abi::is_stack_aligned(self.cpu.sp()) {
            return Err(MachineError::MisalignedStack(self.cpu.sp()));
        }
        let mut call = Call::new(&self.cpu, target, self.trampoline.address);
        call.place(&mut self.cpu, &mut self.mem, args);
        let outcome = self.run(host);
        call.finish(&mut self.cpu);
        outcome
    }

    /// Call a guest function with one argument tuple, returning its result.
    pub fn call<A: GuestArg, R: GuestRet>(
        &mut self,
        target: GuestFunction,
        args: A,
        host: &mut dyn Host,
    ) -> Result<R, MachineError> {
        let mut area = ArgArea::new();
        args.place(&mut area);
        match self.call_raw(target, &area, host)? {
            RunOutcome::Returned => Ok(R::read(&self.cpu)),
            RunOutcome::Exited(status) => {
                // The guest terminated inside the call. Leave the registers
                // as they are; the caller is expected to treat this as the
                // end of the run and look at `RunOutcome` instead.
                let _ = status;
                Ok(R::read(&self.cpu))
            }
        }
    }

    /// Run the guest from wherever the program counter points until it
    /// returns through the trampoline, calls `exit`, or fails.
    /// Turn a CPU error into a report that says where the guest was, so a
    /// bare "memory fault" is never the whole story.
    fn describe_error(&mut self, error: CpuError) -> MachineError {
        match error {
            CpuError::MemoryError => {
                let (address, size, write) = super::cpu::take_fault().unwrap_or((0, 0, false));
                let pc = self.cpu.pc();
                let lr = self.cpu.reg(LR);
                let sp = self.cpu.sp();
                log_dbg!(
                    "guest memory fault: {} of {size} bytes at {address:#x}, in {}, called from {}",
                    if write { "write" } else { "read" },
                    self.symbolicate(pc),
                    self.symbolicate(lr),
                );
                log_dbg!(
                    "  pc {pc:#x}, lr {lr:#x}, sp {sp:#x}, fp {:#x}",
                    self.cpu.reg(FP)
                );
                self.log_backtrace();
                MachineError::MemoryFault {
                    address,
                    pc,
                    lr,
                    sp,
                }
            }
            other => other.into(),
        }
    }

    /// Name the function at a guest address, for crash reports.
    ///
    /// A raw address in a log is nearly useless when the guest is stripped
    /// of context: it says where something broke but not what. Symbol tables
    /// give us the function name and the offset into it, which is enough to
    /// match a fault against the disassembly or a known bug report.
    fn symbolicate(&self, address: u64) -> String {
        match self.image.symbolicate(address) {
            Some((name, offset)) => format!("{name}+{offset:#x} ({address:#x})"),
            None => format!("{address:#x}"),
        }
    }

    /// Walk the frame-pointer chain and log the return addresses, which is
    /// usually enough to name the function that faulted.
    fn log_backtrace(&mut self) {
        let mut frame = self.cpu.reg(FP);
        let mut frames = Vec::new();
        {
            let mut guest_mem = super::memory::GuestMem::new(&mut self.mem);
            for _ in 0..16 {
                let Ok(next) = guest_mem.read::<u64>(frame) else {
                    break;
                };
                let Ok(return_address) = guest_mem.read::<u64>(frame + 8) else {
                    break;
                };
                if return_address == 0 {
                    break;
                }
                frames.push(return_address);
                if next <= frame {
                    break;
                }
                frame = next;
            }
        }
        for (depth, return_address) in frames.into_iter().enumerate() {
            let name = self.symbolicate(return_address);
            log_dbg!("  frame {depth}: {name}");
        }
    }

    pub fn run(&mut self, host: &mut dyn Host) -> Result<RunOutcome, MachineError> {
        loop {
            match self.cpu.run_or_step(&mut self.mem, None) {
                CpuState::Normal => {
                    // With no tick limit, dynarmic only returns normally when
                    // it executed zero instructions; loop instead of spinning
                    // on a dead CPU.
                    continue;
                }
                CpuState::Svc(imm) => {
                    if imm == RETURN_TO_HOST_SVC {
                        return Ok(RunOutcome::Returned);
                    }
                    if let Some(index) = imm.checked_sub(super::host::CALL_BASE as u32) {
                        let mut args = [0u64; 8];
                        for (register, value) in args.iter_mut().enumerate() {
                            *value = self.cpu.reg(register);
                        }
                        let mut v = [0u64; 8];
                        for (register, value) in v.iter_mut().enumerate() {
                            *value = self.cpu.vreg(register).lo;
                        }
                        let Some(value) = self.bridge.invoke(
                            &mut self.mem,
                            &mut self.objc,
                            index as usize,
                            args,
                            v,
                            self.cpu.reg(8),
                        ) else {
                            return Err(MachineError::UnknownSvc(imm));
                        };
                        if let Some(status) = self.bridge.take_exit() {
                            host.exit(status);
                            return Ok(RunOutcome::Exited(status));
                        }
                        // Floating point results do not travel in `x0`, so a
                        // stub that returns one says so and the run loop puts
                        // it where the caller looks for it.
                        if let Some((result, is_32)) = self.bridge.take_float_return() {
                            if is_32 {
                                self.cpu.set_vreg_f32(0, result as f32);
                            } else {
                                self.cpu.set_vreg_f64(0, result);
                            }
                        }
                        // A message send resolves to a method and asks the
                        // CPU to continue there instead of returning: the
                        // arguments are already where the method expects
                        // them, so this is a tail call.
                        if let Some(target) = self.bridge.take_redirect() {
                            self.cpu.set_pc(target);
                            continue;
                        }
                        // The stub is a single `svc` and the guest reached
                        // it with `bl`, so `lr` holds where it wants to
                        // continue. Without this the CPU would walk into the
                        // zeroed tail of the stub page.
                        self.cpu.set_reg(0, value);
                        let return_address = self.cpu.reg(LR);
                        self.cpu.set_pc(return_address);
                        continue;
                    }
                    if imm >= super::host::UNSUPPORTED_BASE as u32 {
                        if let Some(name) = self.bridge.unsupported_name(imm as u16) {
                            log_dbg!(
                                "64-bit app called {name}, which the runtime does not implement; returning 0"
                            );
                        }
                        self.cpu.set_reg(0, 0);
                        self.cpu.set_pc(self.cpu.reg(LR));
                        continue;
                    }
                    if imm != SVC_IMMEDIATE as u32 {
                        return Err(MachineError::UnknownSvc(imm));
                    }
                    let frame = syscall::Frame::decode(&self.cpu);
                    match syscall::serve(&frame, &mut self.mem, host) {
                        Completion::Value(value) => {
                            self.cpu.set_reg(0, value as u64);
                        }
                        Completion::Error(errno) => {
                            // Darwin returns the error in `x0` and signals it
                            // with the carry flag, not with -1 like Linux.
                            self.cpu.set_reg(0, errno as u64);
                            let pstate = self.cpu.pstate();
                            self.cpu.set_pstate(pstate | 0x2000_0000);
                        }
                        Completion::Exit(status) => {
                            host.exit(status);
                            return Ok(RunOutcome::Exited(status));
                        }
                    }
                }
                CpuState::Error(error) => return Err(self.describe_error(error)),
            }
        }
    }

    /// Start the main executable: lay out `argv` and call its entry point
    /// with `(argc, argv, envp, apple)`, which is what dyld does.
    pub fn run_main(&mut self, argv: &[&str]) -> Result<RunOutcome, MachineError> {
        let entry = match self.image.entry_point {
            Some(entry) => entry,
            None => return Err(MachineError::UndefinedInstruction),
        };
        let argv_address = self.push_argv(argv)?;
        let mut args = ArgArea::new();
        (argv.len() as u64).place(&mut args);
        argv_address.place(&mut args);
        0u64.place(&mut args);
        0u64.place(&mut args);
        let mut host = StdioHost::default();
        let outcome = self.call_raw(GuestFunction::from_addr(entry), &args, &mut host);
        // A standalone run has nowhere else to send the guest's output, so it
        // goes straight to the emulator's own stdout and stderr.
        if !host.stdout.is_empty() {
            print!("{}", String::from_utf8_lossy(&host.stdout));
        }
        if !host.stderr.is_empty() {
            eprint!("{}", String::from_utf8_lossy(&host.stderr));
        }
        match (outcome, host.exit_status) {
            (Ok(RunOutcome::Returned), Some(status)) => Ok(RunOutcome::Exited(status)),
            (outcome, _) => outcome,
        }
    }

    /// Run the image's static initialisers, the way dyld does before `main`.
    ///
    /// A C++ app puts its global constructors here. Skipping them leaves every
    /// global object zeroed and every vtable null, which looks like a random
    /// crash far away from the real cause, so they run first and a failure in
    /// one is logged rather than aborting the rest: an app that ran some of
    /// its initialisers is much easier to debug than one that never started.
    pub fn run_static_initialisers(&mut self) -> Result<usize, MachineError> {
        let initialisers = self.image.initialisers(&mut self.mem);
        if initialisers.is_empty() {
            return Ok(0);
        }
        let mut host = StdioHost::default();
        let mut ran = 0;
        for address in initialisers {
            let args = ArgArea::new();
            match self.call_raw(GuestFunction::from_addr(address), &args, &mut host) {
                Ok(_) => ran += 1,
                Err(error) => {
                    log!(
                        "Warning: static initialiser at {address:#x} did not finish: \
                         {error}. Carrying on with the rest."
                    );
                }
            }
            if host.exit_status.is_some() {
                break;
            }
        }
        if !host.stdout.is_empty() {
            print!("{}", String::from_utf8_lossy(&host.stdout));
        }
        if !host.stderr.is_empty() {
            eprint!("{}", String::from_utf8_lossy(&host.stderr));
        }
        Ok(ran)
    }

    /// The address the argument vector was written to, if it has been laid
    /// out. Useful for diagnostics.
    pub fn argv_address(&self) -> Option<u64> {
        self.argv_address
    }

    /// Where the guest's stack starts and ends, for diagnostics and for
    /// writing a stack trace when the guest crashes.
    pub fn stack_range(&self) -> (u64, u64) {
        (self.stack_limit, STACK_TOP)
    }

    /// Read the registers that make a stack trace readable.
    pub fn trace_registers(&self) -> (u64, u64, u64) {
        (self.cpu.pc(), self.cpu.reg(SP), self.cpu.reg(LR))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `Mem` with a stack is enough to check the layout rules: the tests
    /// here do not need a loadable image.
    fn machine_with_stack() -> Machine {
        // `Machine::new` needs an image; the argument vector tests only use
        // the memory and the CPU, so they build one from a bare image.
        let image = Image::empty_for_tests(0x4000_0000);
        Machine::new(image).unwrap()
    }

    #[test]
    fn the_stack_is_aligned_and_below_the_window_top() {
        let machine = machine_with_stack();
        assert_eq!(machine.cpu.sp() % 16, 0);
        assert!(machine.cpu.sp() <= STACK_TOP);
        let (limit, top) = machine.stack_range();
        assert_eq!(top - limit, STACK_SIZE);
        assert!(limit < top);
    }

    #[test]
    fn the_thread_pointer_is_the_top_of_the_stack() {
        let machine = machine_with_stack();
        assert_eq!(machine.cpu.tpidr(), STACK_TOP);
    }

    #[test]
    fn the_argument_vector_is_written_in_order_and_terminated() {
        let mut machine = machine_with_stack();
        let argv = ["/var/test", "-v"];
        let address = machine.push_argv(&argv).unwrap();
        assert_eq!(machine.cpu.sp(), address);
        assert_eq!(address % 16, 0);

        let mut guest_mem = GuestMem::new(&mut machine.mem);
        let first = guest_mem.read::<u64>(address).unwrap();
        let second = guest_mem.read::<u64>(address + 8).unwrap();
        let end_of_argv = guest_mem.read::<u64>(address + 16).unwrap();
        let end_of_envp = guest_mem.read::<u64>(address + 24).unwrap();
        assert_eq!(end_of_argv, 0);
        assert_eq!(end_of_envp, 0);
        assert_eq!(
            guest_mem.cstr_at(first).unwrap(),
            b"/var/test".to_vec().as_slice()
        );
        assert_eq!(
            guest_mem.cstr_at(second).unwrap(),
            b"-v".to_vec().as_slice()
        );
        assert!(first > address);
    }

    #[test]
    fn the_trampoline_is_a_single_svc() {
        let mut machine = machine_with_stack();
        let guest_mem = GuestMem::new(&mut machine.mem);
        let instruction = guest_mem.read::<u32>(machine.trampoline.address).unwrap();
        assert_eq!(
            instruction,
            super::super::abi::svc_imm16(RETURN_TO_HOST_SVC as u16)
        );
        assert!(machine.trampoline.contains(machine.trampoline.address));
    }
}
