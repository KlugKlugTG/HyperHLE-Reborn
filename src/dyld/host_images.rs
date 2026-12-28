/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Guest-visible Mach-O images for libraries implemented by the emulator.
//! Function pointers, segment queries and dyld enumeration must all describe
//! the same mapping. Reserve space for later dlsym calls before publishing
//! an image so neither its header nor its code ever moves.

use super::{Dyld, HostDylib, DYLIB_LIST};
use crate::mem::{ConstPtr, Mem, Ptr, PAGE_SIZE};
use std::collections::HashMap;

impl HostDylib {
    pub(crate) fn matches_path(&self, path: &str) -> bool {
        self.path == path || self.aliases.contains(&path)
    }

    pub(crate) fn for_path(path: &str) -> Option<&'static Self> {
        DYLIB_LIST
            .iter()
            .copied()
            .find(|lib| lib.matches_path(path))
    }

    /// An umbrella exports these symbols even for a first-image-only lookup.
    pub(crate) fn export_scope(&'static self) -> impl Iterator<Item = &'static Self> + Clone {
        std::iter::once(self).chain(self.reexports().iter().copied())
    }

    pub(crate) fn reexports(&self) -> &'static [&'static HostDylib] {
        if self.path == crate::libc::DYLIB.path {
            crate::libc::REEXPORTS
        } else {
            &[]
        }
    }
}

pub(crate) struct HostImage {
    pub path: &'static str,
    pub name: ConstPtr<u8>,
    pub header: u32,
    pub size: u32,
}

#[derive(Default)]
pub(crate) struct HostImages {
    pub loaded: Vec<HostImage>,
    slots: HashMap<&'static str, u32>,
}

const HEADER_SIZE: u32 = 28;
const SEGMENT_SIZE: u32 = 56;
const SECTION_SIZE: u32 = 68;
const LC_SEGMENT: u32 = 1;
const LC_ID_DYLIB: u32 = 0xd;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;

fn dylib_command_size(path: &str) -> u32 {
    (24 + path.len() as u32 + 1).next_multiple_of(4)
}

impl Dyld {
    /// https://github.com/apple-oss-distributions/cctools/blob/main/include/mach-o/loader.h
    pub(crate) fn load_host_image(
        &mut self,
        mem: &mut Mem,
        lib: &'static HostDylib,
    ) -> Result<(), String> {
        if self.host_images.loaded.iter().any(|i| i.path == lib.path) {
            return Ok(());
        }
        let reexports = lib.reexports();
        for &child in reexports {
            self.load_host_image(mem, child)?;
        }
        let functions = lib.function_exports.iter().copied().flatten();
        let mut code_size = 0;
        for &(symbol, _) in functions.clone() {
            code_size += self.trampoline_size(mem, symbol);
        }
        let segment_size = SEGMENT_SIZE + if code_size == 0 { 0 } else { SECTION_SIZE };
        let commands = segment_size
            + dylib_command_size(lib.path)
            + reexports
                .iter()
                .map(|l| dylib_command_size(l.path))
                .sum::<u32>();
        let code_offset = (HEADER_SIZE + commands).next_multiple_of(16);
        let size = (code_offset + code_size).next_multiple_of(PAGE_SIZE);
        let base = mem
            .reserve_pages(size)
            .ok_or_else(|| format!("No free address range for {}", lib.path))?;
        let code = base + code_offset;
        let mut slot = code;
        for &(symbol, _) in functions {
            self.host_images.slots.insert(symbol, slot);
            slot += self.trampoline_size(mem, symbol);
        }

        // Native ARMv7 MH_DYLIB, mapped at its preferred address (slide 0).
        let data = mem.bytes_at_mut(Ptr::from_bits(base), size);
        data.fill(0);
        fn words(data: &mut [u8], offset: usize, values: &[u32]) {
            for (chunk, value) in data[offset..].chunks_exact_mut(4).zip(values) {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
        }
        let ncmds = 2 + reexports.len() as u32;
        words(data, 0, &[0xfeedface, 12, 9, 6, ncmds, commands, 0x85]);
        words(data, 28, &[LC_SEGMENT, segment_size]);
        data[36..42].copy_from_slice(b"__TEXT");
        let executable = u32::from(code_size != 0);
        let prot = if executable == 1 { 5 } else { 1 };
        words(data, 52, &[base, size, 0, size, prot, prot, executable, 0]);
        if code_size != 0 {
            data[84..90].copy_from_slice(b"__text");
            data[100..106].copy_from_slice(b"__TEXT");
            // S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS
            words(
                data,
                116,
                &[code, code_size, code_offset, 2, 0, 0, 0x8000_0400],
            );
        }
        let mut offset = HEADER_SIZE + segment_size;
        let name = Ptr::from_bits(base + offset + 24);
        for (cmd, path) in std::iter::once((LC_ID_DYLIB, lib.path))
            .chain(reexports.iter().map(|lib| (LC_REEXPORT_DYLIB, lib.path)))
        {
            let len = dylib_command_size(path);
            words(data, offset as usize, &[cmd, len, 24]);
            let start = offset as usize + 24;
            data[start..start + path.len()].copy_from_slice(path.as_bytes());
            offset += len;
        }
        self.host_images.loaded.push(HostImage {
            path: lib.path,
            name,
            header: base,
            size,
        });
        Ok(())
    }

    pub(super) fn trampoline_size(&self, mem: &Mem, symbol: &str) -> u32 {
        (self.guest_function_prefix(mem, symbol).len() as u32 + 2) * 4
    }

    pub(crate) fn closest_host_symbol(
        &self,
        base: u32,
        address: u32,
    ) -> Option<(&'static str, u32)> {
        self.non_lazy_host_functions
            .iter()
            .map(|(&name, function)| (name, function.addr_without_thumb_bit()))
            .filter(|(_, addr)| (base..=address).contains(addr))
            .max_by_key(|&(_, addr)| addr)
    }

    pub(super) fn host_function_slot(&mut self, mem: &mut Mem, symbol: &str) -> Option<u32> {
        if let Some(&addr) = self.host_images.slots.get(symbol) {
            return Some(addr);
        }
        // An indirect lookup can use a host export without a direct load
        // command, for example dlsym(RTLD_DEFAULT, ...).
        let lib = DYLIB_LIST.iter().copied().find(|lib| {
            lib.function_exports
                .iter()
                .copied()
                .flatten()
                .any(|&(name, _)| name == symbol)
        })?;
        self.load_host_image(mem, lib).ok()?;
        self.host_images.slots.get(symbol).copied()
    }
}
