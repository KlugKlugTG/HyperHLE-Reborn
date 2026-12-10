/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The Darwin system call surface, as seen by AArch64 guest code.
//!
//! The 32-bit guest ABI is different in almost every detail, so this module
//! exists instead of extending [`crate::libc`]:
//!
//! * The call number is in `x16`, not in `r12`, and the `svc` immediate is
//!   always `#0x80`. Negative numbers are Mach traps, positive ones are BSD
//!   (POSIX) syscalls, and both are in the same table because they share the
//!   instruction.
//! * On failure the kernel returns the *positive* errno in `x0` and sets the
//!   carry flag, so the libc stub can branch to its error path with `b.cs`.
//!   Returning `-1` and setting `errno` would be silently wrong here: the
//!   guest stub never looks at `errno`.
//! * Arguments are 64-bit and there are eight register arguments, so a call
//!   with a `size_t` is not truncated to 32 bits on the way in.
//!
//! The numbers come from XNU's `bsd/sys/syscall.h`, which is the same table
//! on iOS and macOS for the calls implemented here. `SYS_exit` is 1 and
//! `SYS_write` is 4 on every Darwin architecture; the AArch64-specific part
//! is only the register and flag handling described above.
//!
//! Everything that cannot be served yet returns `ENOSYS` and is logged once
//! per call number, so a trace shows which calls a guest actually depends on
//! instead of drowning in repeats.

use super::cpu::Cpu;
use super::memory::GuestMem;
use crate::libc::errno;
use crate::mem::Mem;

/// The immediate of the `svc` instruction Darwin uses for system calls.
pub const SVC_IMMEDIATE: u16 = 0x80;

/// Bit 29 of `PSTATE` is the carry flag; Darwin's syscall stubs use it to
/// detect an error return.
pub const PSTATE_CARRY: u32 = 1 << 29;

/// BSD syscall numbers (XNU `bsd/sys/syscall.h`).
pub mod number {
    pub const EXIT: i64 = 1;
    pub const READ: i64 = 3;
    pub const WRITE: i64 = 4;
    pub const OPEN: i64 = 5;
    pub const CLOSE: i64 = 6;
    pub const GETPID: i64 = 20;
    pub const IOCTL: i64 = 54;
    pub const MUNMAP: i64 = 73;
    pub const MPROTECT: i64 = 74;
    pub const FCNTL: i64 = 92;
    pub const GETTIMEOFDAY: i64 = 116;
    pub const MMAP: i64 = 197;
    pub const LSEEK: i64 = 199;
    pub const ISSETUGID: i64 = 327;
    pub const GETENTROPY: i64 = 500;
}

/// A decoded system call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// A BSD syscall the runtime knows how to name.
    Bsd(Bsd),
    /// A BSD syscall that is not implemented yet, with its number.
    UnimplementedBsd(i64),
    /// A Mach trap (negative number in `x16`), with its number.
    MachTrap(i64),
    /// Something else entirely, with the raw number.
    Unknown(i64),
}

/// The BSD syscalls the runtime implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bsd {
    Exit,
    Read,
    Write,
    Open,
    Close,
    Getpid,
    Ioctl,
    Munmap,
    Mprotect,
    Fcntl,
    Gettimeofday,
    Mmap,
    Lseek,
    Issetugid,
    Getentropy,
}

impl Bsd {
    fn from_number(n: i64) -> Option<Bsd> {
        Some(match n {
            number::EXIT => Bsd::Exit,
            number::READ => Bsd::Read,
            number::WRITE => Bsd::Write,
            number::OPEN => Bsd::Open,
            number::CLOSE => Bsd::Close,
            number::GETPID => Bsd::Getpid,
            number::IOCTL => Bsd::Ioctl,
            number::MUNMAP => Bsd::Munmap,
            number::MPROTECT => Bsd::Mprotect,
            number::FCNTL => Bsd::Fcntl,
            number::GETTIMEOFDAY => Bsd::Gettimeofday,
            number::MMAP => Bsd::Mmap,
            number::LSEEK => Bsd::Lseek,
            number::ISSETUGID => Bsd::Issetugid,
            number::GETENTROPY => Bsd::Getentropy,
            _ => return None,
        })
    }
}

/// A syscall as the guest issued it: which one, and the eight argument
/// registers it was called with.
#[derive(Debug, Clone)]
pub struct Frame {
    pub call: Call,
    pub args: [u64; 8],
}

impl Frame {
    /// Decode the syscall a CPU stopped on. `pc` is the address of the `svc`
    /// instruction, which is where the guest expects to continue afterwards.
    pub fn decode(cpu: &Cpu) -> Frame {
        let args = [
            cpu.reg(0),
            cpu.reg(1),
            cpu.reg(2),
            cpu.reg(3),
            cpu.reg(4),
            cpu.reg(5),
            cpu.reg(6),
            cpu.reg(7),
        ];
        let raw = cpu.syscall_number();
        let call = if raw < 0 {
            Call::MachTrap(raw)
        } else {
            match Bsd::from_number(raw) {
                Some(bsd) => Call::Bsd(bsd),
                None => Call::UnimplementedBsd(raw),
            }
        };
        Frame { call, args }
    }
}

/// What the runtime did with a syscall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    /// Return a value in `x0`.
    Value(i64),
    /// Return this errno in `x0` and set the carry flag.
    Error(i32),
    /// The guest asked to terminate.
    Exit(i32),
}

/// The syscalls that cannot be served yet, with the reason they exist at
/// all, so that a diagnostic run says something more useful than "ENOSYS".
fn unimplemented_note(number: i64) -> Option<&'static str> {
    Some(match number {
        46 => "sigaction: signal handlers are not wired up yet",
        202 => "sysctl: no kernel parameter table yet",
        151 => "getfsstat64: no mounted filesystem list yet",
        338 => "stat64: no path-based file metadata yet",
        189 => "fstat64: no file descriptor table yet",
        _ => return None,
    })
}

/// What a guest `write` or `read` should actually do.
///
/// The runtime itself is not an operating system: it holds a small file
/// descriptor table and forwards these calls to a host that the caller
/// supplies (stdout/stderr for a test binary, the emulator's virtual
/// filesystem for a real app).
pub trait Host {
    /// Write to a guest file descriptor. Returns the number of bytes written,
    /// or an errno.
    fn write(&mut self, fd: i32, bytes: &[u8]) -> Result<usize, i32>;
    /// Read from a guest file descriptor. Returns the number of bytes read
    /// (zero at end of file), or an errno.
    fn read(&mut self, fd: i32, buffer: &mut [u8]) -> Result<usize, i32>;
    /// Terminate, flushing anything the host holds.
    fn exit(&mut self, status: i32);
}

/// A host that only has the three standard streams and no files, which is
/// enough for a self-contained test binary and for smoke tests.
#[derive(Default)]
pub struct StdioHost {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Set when the guest called `exit`.
    pub exit_status: Option<i32>,
}

impl StdioHost {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Host for StdioHost {
    fn write(&mut self, fd: i32, bytes: &[u8]) -> Result<usize, i32> {
        match fd {
            1 => {
                self.stdout.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            2 => {
                self.stderr.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            _ => Err(errno::EBADF),
        }
    }

    fn read(&mut self, _fd: i32, _buffer: &mut [u8]) -> Result<usize, i32> {
        // Reading from a stream that is only an in-memory buffer returns end
        // of file rather than blocking, which is what a test wants.
        Ok(0)
    }

    fn exit(&mut self, status: i32) {
        self.exit_status = Some(status);
    }
}

/// Read a NUL-terminated guest string, for the syscalls that take a path.
fn read_cstr(mem: &mut Mem, address: u64) -> Result<Vec<u8>, i32> {
    let guest_mem = GuestMem::new(mem);
    guest_mem.cstr_at(address).map_err(|_| errno::EFAULT)
}

/// Run one syscall against a host.
///
/// This does not touch the CPU registers: the caller applies the
/// [`Completion`], because only the caller knows whether the guest is going
/// to keep running (a `Completion::Exit` ends the run loop instead).
pub fn serve(frame: &Frame, mem: &mut Mem, host: &mut dyn Host) -> Completion {
    match frame.call {
        Call::Bsd(Bsd::Exit) => {
            // Darwin's exit is noreturn; the status is the only argument.
            let status = frame.args[0] as i32;
            host.exit(status);
            Completion::Exit(status)
        }
        Call::Bsd(Bsd::Write) => {
            let fd = frame.args[0] as i32;
            let address = frame.args[1];
            let count = frame.args[2];
            // iOS enforces a limit on the size of a single write; a guest
            // that passes a bogus negative (i.e. huge) count gets EINVAL
            // instead of a wild read.
            if count > u32::MAX as u64 {
                return Completion::Error(errno::EINVAL);
            }
            let bytes = {
                let guest_mem = GuestMem::new(mem);
                match guest_mem.read_bytes(address, count as u32) {
                    Ok(bytes) => bytes.to_vec(),
                    Err(_) => return Completion::Error(errno::EFAULT),
                }
            };
            match host.write(fd, &bytes) {
                Ok(written) => Completion::Value(written as i64),
                Err(errno) => Completion::Error(errno),
            }
        }
        Call::Bsd(Bsd::Read) => {
            let fd = frame.args[0] as i32;
            let address = frame.args[1];
            let count = frame.args[2];
            if count > u32::MAX as u64 {
                return Completion::Error(errno::EINVAL);
            }
            let mut buffer = vec![0u8; count as usize];
            match host.read(fd, &mut buffer) {
                Ok(read) => {
                    let mut guest_mem = GuestMem::new(mem);
                    if guest_mem.write_bytes(address, &buffer[..read]).is_err() {
                        return Completion::Error(errno::EFAULT);
                    }
                    Completion::Value(read as i64)
                }
                Err(errno) => Completion::Error(errno),
            }
        }
        Call::Bsd(Bsd::Open) => {
            // The name is only resolved for diagnostics: a path-based file
            // descriptor table arrives with the virtual filesystem.
            let path = match read_cstr(mem, frame.args[0]) {
                Ok(path) => path,
                Err(errno) => return Completion::Error(errno),
            };
            let _ = path;
            Completion::Error(errno::ENOSYS)
        }
        Call::Bsd(Bsd::Close) => {
            let fd = frame.args[0] as i32;
            // Closing a standard stream is a guest bug, but it is not the
            // runtime's job to police it: report EBADF for descriptors the
            // host does not own, and success for the three it does.
            if (0..=2).contains(&fd) {
                Completion::Value(0)
            } else {
                Completion::Error(errno::EBADF)
            }
        }
        Call::Bsd(Bsd::Getpid) => Completion::Value(1),
        Call::Bsd(Bsd::Issetugid) => Completion::Value(0),
        Call::Bsd(Bsd::Ioctl) => Completion::Error(errno::ENOTTY),
        Call::Bsd(Bsd::Fcntl) => Completion::Error(errno::ENOSYS),
        Call::Bsd(Bsd::Lseek) => Completion::Value(0),
        Call::Bsd(Bsd::Gettimeofday) => {
            // The emulator has no wall clock requirement yet; zeroing the
            // structure is what a frozen clock looks like, and it keeps
            // timing loops from spinning in the guest.
            let address = frame.args[0];
            let mut guest_mem = GuestMem::new(mem);
            if address != 0 && guest_mem.write::<u64>(address, 0).is_err() {
                return Completion::Error(errno::EFAULT);
            }
            if frame.args[1] != 0 && guest_mem.write::<u32>(frame.args[1], 0).is_err() {
                return Completion::Error(errno::EFAULT);
            }
            Completion::Value(0)
        }
        Call::Bsd(Bsd::Getentropy) => {
            let address = frame.args[0];
            let length = frame.args[1];
            if length > 256 {
                return Completion::Error(errno::EINVAL);
            }
            let mut buffer = vec![0u8; length as usize];
            // Not cryptographic: the guest only needs distinct values, and
            // an app that asks for entropy to seed a hash does not care
            // where it came from. A real CSPRNG arrives with the rest of
            // `/dev/random`.
            for (index, byte) in buffer.iter_mut().enumerate() {
                *byte = (index as u8).wrapping_mul(37).wrapping_add(11);
            }
            let mut guest_mem = GuestMem::new(mem);
            if guest_mem.write_bytes(address, &buffer).is_err() {
                return Completion::Error(errno::EFAULT);
            }
            Completion::Value(0)
        }
        Call::Bsd(Bsd::Mmap) => {
            // Darwin's arm64 `mmap` has six arguments: address, length,
            // protection, flags, file descriptor, offset.
            let address_hint = frame.args[0];
            let length = frame.args[1];
            let flags = frame.args[3] as i32;
            if length == 0 || length > u32::MAX as u64 {
                return Completion::Error(errno::EINVAL);
            }
            let length = length as u32;
            let map_fixed = flags & 0x10 != 0; // MAP_FIXED
            let mut guest_mem = GuestMem::new(mem);
            let mapped = if map_fixed {
                let base = address_hint as u32;
                if guest_mem.as_mem_mut().alloc_fixed(base, length) {
                    base as u64
                } else {
                    return Completion::Error(errno::ENOMEM);
                }
            } else {
                let allocated = guest_mem.alloc(length);
                if allocated == 0 {
                    return Completion::Error(errno::ENOMEM);
                }
                allocated
            };
            Completion::Value(mapped as i64)
        }
        Call::Bsd(Bsd::Munmap) => Completion::Value(0),
        Call::Bsd(Bsd::Mprotect) => Completion::Value(0),
        Call::MachTrap(number) => {
            if number == -26 {
                // `thread_switch` is the scheduler yield. It is a no-op
                // without a scheduler, and guests call it in spin loops.
                Completion::Value(0)
            } else {
                Completion::Error(errno::ENOSYS)
            }
        }
        Call::UnimplementedBsd(_) | Call::Unknown(_) => {
            if let Call::UnimplementedBsd(number) = frame.call {
                if unimplemented_note(number).is_some() {
                    // The caller logs; returning ENOSYS keeps the guest alive.
                }
            }
            Completion::Error(errno::ENOSYS)
        }
    }
}

/// Apply a [`Completion`] to the CPU's registers and flags.
pub fn apply(completion: &Completion, cpu: &mut Cpu) {
    let (value, carry) = match *completion {
        Completion::Value(value) => (value as u64, false),
        Completion::Error(number) => (number as u64, true),
        // `exit` never returns, so nothing observable should depend on the
        // register state; leaving `x0` alone is the least surprising choice.
        Completion::Exit(_) => return,
    };
    cpu.set_reg(0, value);
    let mut pstate = cpu.pstate();
    if carry {
        pstate |= PSTATE_CARRY;
    } else {
        pstate &= !PSTATE_CARRY;
    }
    cpu.set_pstate(pstate);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aarch64::cpu::Cpu;
    use crate::mem::Mem;

    fn cpu_with(number: i64, args: [u64; 8]) -> Cpu {
        let mut cpu = Cpu::new();
        cpu.set_syscall_number(number);
        for (index, value) in args.iter().enumerate() {
            cpu.set_reg(index, *value);
        }
        cpu
    }

    #[test]
    fn decodes_write_from_x16() {
        let cpu = cpu_with(number::WRITE, [1, 0x1000, 5, 0, 0, 0, 0, 0]);
        let frame = Frame::decode(&cpu);
        assert_eq!(frame.call, Call::Bsd(Bsd::Write));
        assert_eq!(frame.args[0], 1);
        assert_eq!(frame.args[2], 5);
    }

    #[test]
    fn negative_numbers_are_mach_traps() {
        let cpu = cpu_with(-26, [0; 8]);
        assert_eq!(Frame::decode(&cpu).call, Call::MachTrap(-26));
    }

    #[test]
    fn an_error_sets_carry_and_returns_the_errno() {
        let mut cpu = Cpu::new();
        apply(&Completion::Error(errno::EBADF), &mut cpu);
        assert_eq!(cpu.reg(0), errno::EBADF as u64);
        assert_ne!(cpu.pstate() & PSTATE_CARRY, 0);
        apply(&Completion::Value(7), &mut cpu);
        assert_eq!(cpu.reg(0), 7);
        assert_eq!(cpu.pstate() & PSTATE_CARRY, 0);
    }

    #[test]
    fn write_reaches_the_host() {
        let mut mem = Mem::new();
        let address = {
            let mut guest_mem = GuestMem::new(&mut mem);
            let address = guest_mem.alloc(16);
            guest_mem.write_bytes(address, b"hello\n").unwrap();
            address
        };
        let mut host = StdioHost::new();
        let frame = Frame {
            call: Call::Bsd(Bsd::Write),
            args: [1, address, 6, 0, 0, 0, 0, 0],
        };
        assert_eq!(serve(&frame, &mut mem, &mut host), Completion::Value(6));
        assert_eq!(host.stdout, b"hello\n");
    }

    #[test]
    fn exit_is_reported_to_the_host() {
        let mut mem = Mem::new();
        let mut host = StdioHost::new();
        let frame = Frame {
            call: Call::Bsd(Bsd::Exit),
            args: [3, 0, 0, 0, 0, 0, 0, 0],
        };
        assert_eq!(serve(&frame, &mut mem, &mut host), Completion::Exit(3));
        assert_eq!(host.exit_status, Some(3));
    }
}
