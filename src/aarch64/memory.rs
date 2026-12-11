/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! 64-bit guest addresses on top of HyperHLE's 32-bit [Mem].
//!
//! An arm64 app can use 64-bit pointers, but [Mem] currently models a 32-bit
//! address space (see the module documentation of [crate::mem]). Rather than
//! duplicating [Mem] for arm64, AArch64 guests are loaded into the low 4 GiB
//! of their nominal address space: the loader rebases `__TEXT` to a window
//! that fits, and every 64-bit pointer the emulator hands to the guest stays
//! inside that window.
//!
//! This works because arm64 Mach-O code is position-independent: it addresses
//! data with `adrp`/`add` pairs and imports through `__got`/`__la_symbol_ptr`
//! slots filled in by the loader, not with absolute addresses baked in at link
//! time. (The 32-bit absolute-address formats arm64 does have, `movz`/`movk`
//! immediates, only appear in code that was linked with a fixed load address,
//! which iOS app binaries are not.)
//!
//! Everything that touches a guest pointer goes through [GuestMem], which is
//! the only place the window is enforced: an address outside it is a bug in
//! the emulator (or a guest pointer the loader failed to rebase), and is
//! reported as such instead of silently wrapping.

use crate::mem::{GuestUSize, Mem, Ptr, SafeRead, SafeWrite};

/// A guest virtual address, as seen by 64-bit guest code.
pub type GuestAddr = u64;

/// Size of the addressable window, in bytes.
pub const WINDOW_SIZE: GuestAddr = 1 << 32;

/// Why a 64-bit guest address could not be turned into a [Mem] address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrError {
    /// The address is above the 4 GiB window that [Mem] can represent.
    OutOfWindow(GuestAddr),
    /// The address plus the size of the access would cross the top of the
    /// window.
    OutOfWindowEnd(GuestAddr, u64),
}

impl std::fmt::Display for AddrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AddrError::OutOfWindow(addr) => {
                write!(f, "guest address {addr:#x} is outside the 4 GiB window")
            }
            AddrError::OutOfWindowEnd(addr, size) => write!(
                f,
                "guest access at {addr:#x} of {size} bytes runs past the 4 GiB window"
            ),
        }
    }
}

impl AddrError {
    /// The guest address the access started at.
    ///
    /// Errors here are reported as a memory fault whose address is the whole
    /// story: it says which pointer was bad. Keeping the address on the error
    /// means the report survives the trip out through `?`, instead of being
    /// flattened into a bare "guest memory fault".
    pub fn address(&self) -> GuestAddr {
        match self {
            AddrError::OutOfWindow(address) => *address,
            AddrError::OutOfWindowEnd(address, _) => *address,
        }
    }

    /// How many bytes the access covered, or zero when only its start was
    /// known.
    pub fn size(&self) -> u64 {
        match self {
            AddrError::OutOfWindow(_) => 0,
            AddrError::OutOfWindowEnd(_, size) => *size,
        }
    }
}

impl std::error::Error for AddrError {}

/// The free ranges in the guest window, largest first (diagnostics only).
///
/// Early 64-bit allocations happen before any guest code runs, so when one
/// fails the map is the only evidence of what went wrong.
pub fn free_ranges(mem: &mut Mem) -> Vec<(GuestAddr, u64)> {
    mem.free_ranges()
        .into_iter()
        .map(|(base, size)| (u64::from(base), u64::from(size)))
        .collect()
}

/// Convert a 64-bit guest address into an address [Mem] can use.
pub fn try_window(addr: GuestAddr) -> Result<GuestUSize, AddrError> {
    if addr < WINDOW_SIZE {
        Ok(addr as GuestUSize)
    } else {
        Err(AddrError::OutOfWindow(addr))
    }
}

/// Convert a 64-bit guest address range into a [Mem] address, checking that the
/// whole range fits in the window.
pub fn try_window_range(addr: GuestAddr, size: u64) -> Result<GuestUSize, AddrError> {
    let base = try_window(addr)?;
    if addr.saturating_add(size) > WINDOW_SIZE {
        return Err(AddrError::OutOfWindowEnd(addr, size));
    }
    Ok(base)
}

/// True if the address can be represented by [Mem].
pub fn is_in_window(addr: GuestAddr) -> bool {
    addr < WINDOW_SIZE
}

/// A safe view of guest memory that takes 64-bit guest addresses.
///
/// This is deliberately a thin wrapper: it enforces the window, keeps the
/// `Ptr<T>` casts in one place, and otherwise behaves exactly like [Mem],
/// including its panic-on-invalid-access behaviour, so that a bad guest
/// pointer produces the same diagnostics as it does for 32-bit guests.
pub struct GuestMem<'mem> {
    mem: &'mem mut Mem,
}

impl<'mem> GuestMem<'mem> {
    pub fn new(mem: &'mem mut Mem) -> Self {
        Self { mem }
    }

    /// The underlying 32-bit memory, for code that still needs it (allocation,
    /// stats, and so on).
    pub fn as_mem(&self) -> &Mem {
        self.mem
    }

    pub fn as_mem_mut(&mut self) -> &mut Mem {
        self.mem
    }

    pub fn read<T: SafeRead + Copy>(&self, addr: GuestAddr) -> Result<T, AddrError> {
        let addr = try_window(addr)?;
        Ok(self.mem.read(Ptr::<T, false>::from_bits(addr)))
    }

    pub fn write<T: SafeWrite>(&mut self, addr: GuestAddr, value: T) -> Result<(), AddrError> {
        let addr = try_window(addr)?;
        self.mem.write(Ptr::<T, true>::from_bits(addr), value);
        Ok(())
    }

    pub fn read_bytes(&self, addr: GuestAddr, count: GuestUSize) -> Result<&[u8], AddrError> {
        let addr = try_window_range(addr, count as u64)?;
        Ok(self.mem.bytes_at(Ptr::<u8, false>::from_bits(addr), count))
    }

    pub fn write_bytes(&mut self, addr: GuestAddr, bytes: &[u8]) -> Result<(), AddrError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let addr = try_window_range(addr, bytes.len() as u64)?;
        // Copy as one slice rather than byte by byte: loading an image writes
        // tens of megabytes, and a per-byte loop with a bounds check each time
        // is measurable in startup time on a big app.
        self.mem
            .bytes_at_mut(Ptr::<u8, true>::from_bits(addr), bytes.len() as GuestUSize)
            .copy_from_slice(bytes);
        Ok(())
    }

    /// Fill `count` bytes with `value`, as [Self::write_bytes] would.
    pub fn fill(&mut self, addr: GuestAddr, value: u8, count: GuestUSize) -> Result<(), AddrError> {
        if count == 0 {
            return Ok(());
        }
        let addr = try_window_range(addr, count as u64)?;
        self.mem
            .bytes_at_mut(Ptr::<u8, true>::from_bits(addr), count)
            .fill(value);
        Ok(())
    }

    /// Move a byte range within guest memory, like `memmove(3)`.
    pub fn copy(
        &mut self,
        dest: GuestAddr,
        src: GuestAddr,
        count: GuestUSize,
    ) -> Result<(), AddrError> {
        if count == 0 {
            return Ok(());
        }
        let dest = try_window_range(dest, count as u64)?;
        let src = try_window_range(src, count as u64)?;
        self.mem
            .memmove(Ptr::from_bits(dest), Ptr::from_bits(src), count);
        Ok(())
    }

    /// Read a NUL-terminated string, like [Mem::cstr_at] but taking a 64-bit
    /// address. Returns an owned copy so the borrow of `self` ends with it.
    pub fn cstr_at(&self, addr: GuestAddr) -> Result<Vec<u8>, AddrError> {
        let addr = try_window(addr)?;
        Ok(self.mem.cstr_at(Ptr::<u8, false>::from_bits(addr)).to_vec())
    }

    pub fn cstr_at_utf8_lossy(&self, addr: GuestAddr) -> Result<String, AddrError> {
        let addr = try_window(addr)?;
        Ok(self
            .mem
            .cstr_at_utf8_lossy(Ptr::<u8, false>::from_bits(addr))
            .into_owned())
    }

    pub fn memmove(
        &mut self,
        dest: GuestAddr,
        src: GuestAddr,
        size: GuestUSize,
    ) -> Result<(), AddrError> {
        let dest = try_window_range(dest, size as u64)?;
        let src = try_window_range(src, size as u64)?;
        self.mem
            .memmove(Ptr::from_bits(dest), Ptr::from_bits(src), size);
        Ok(())
    }

    /// Allocate guest memory. The returned address always fits in the window,
    /// because [Mem] is a 32-bit allocator.
    pub fn alloc(&mut self, size: GuestUSize) -> GuestAddr {
        self.mem.alloc(size).to_bits() as GuestAddr
    }

    pub fn free(&mut self, addr: GuestAddr) -> Result<(), AddrError> {
        let addr = try_window(addr)?;
        self.mem.free(Ptr::from_bits(addr));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_rejects_high_addresses() {
        assert_eq!(try_window(0), Ok(0));
        assert_eq!(try_window(0xffff_ffff), Ok(0xffff_ffff));
        assert_eq!(
            try_window(0x1_0000_0000),
            Err(AddrError::OutOfWindow(0x1_0000_0000))
        );
    }

    #[test]
    fn window_rejects_ranges_that_run_past_the_end() {
        assert_eq!(try_window_range(0xffff_fff8, 8), Ok(0xffff_fff8));
        assert_eq!(
            try_window_range(0xffff_fff8, 9),
            Err(AddrError::OutOfWindowEnd(0xffff_fff8, 9))
        );
    }

    #[test]
    fn guest_mem_reads_and_writes_through_64_bit_addresses() {
        let mut mem = Mem::new();
        let addr = {
            let mut guest_mem = GuestMem::new(&mut mem);
            let addr = guest_mem.alloc(16);
            guest_mem.write::<u64>(addr, 0xaabb_ccdd_1122_3344).unwrap();
            guest_mem.write_bytes(addr + 8, b"hi\0").unwrap();
            addr
        };
        let guest_mem = GuestMem::new(&mut mem);
        assert_eq!(guest_mem.read::<u64>(addr).unwrap(), 0xaabb_ccdd_1122_3344);
        assert_eq!(guest_mem.cstr_at(addr + 8).unwrap(), b"hi");
    }
}
