/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Loading arm64 Mach-O images into guest memory.
//!
//! This is the 64-bit counterpart of [`crate::mach_o`]. It is deliberately a
//! separate module rather than a parameterisation of the old one: the 32-bit
//! loader is built around `Ptr<T>`/`GuestUSize` (both 32 bits), around dyld's
//! shared-cache and `LC_LOAD_DYLIB` binding paths, and around armv7/armv6
//! specifics such as the Thumb bit. Almost none of that survives the move to
//! 64-bit pointers and AAPCS64, and a half-shared implementation would be
//! harder to read than two honest ones.
//!
//! What is shared is the parsing: [`mach_object`] handles `MH_MAGIC_64` and
//! `LC_SEGMENT_64` already, so this module is mostly about placement,
//! rebasing, and turning the result into something the run loop can use.
//!
//! # Placement
//!
//! An iOS arm64 executable is linked for `__TEXT` at `0x1_0000_0000`. That is
//! outside the 4 GiB window that [`crate::mem::Mem`] can address (see
//! [`super::memory`]), so images are *slid*: every image is allocated
//! somewhere inside the window and its segments are placed at
//! `load_address + (vmaddr - first_vmaddr)`. The difference between the
//! image's preferred and actual `__TEXT` address is the slide, and every
//! pointer in the image that pointed at the image itself has to be adjusted
//! by it. That is what `LC_DYLD_INFO`'s rebase opcodes describe, and
//! [`apply_rebase_opcodes`] does exactly that.
//!
//! Position independence means the slide is enough: arm64 Mach-O code
//! addresses its own data with `adrp`/`add` pairs, and imported symbols are
//! indirected through `__got`/`__la_symbol_ptr`. There is no "fixed address"
//! problem the way there is for armv6/armv7 code linked at `0x4000`.
//!
//! # What is not implemented yet
//!
//! * `LC_DYLD_CHAINED_FIXUPS` (iOS 12 and later). Those binaries describe
//!   rebases and binds in a different, encoded format; `mach_object` does not
//!   parse it. Apps old enough to be interesting here are almost all
//!   pre-chained, but a modern binary will load and then crash on the first
//!   pointer it dereferences. [`Loader::load`] reports which of the two
//!   formats the image uses so this is not a mystery.
//! * Symbol binding (`BIND_OPCODE_*`). There is nothing to bind to yet:
//!   the dyld emulation layer does not exist for arm64, so imports are
//!   collected and reported rather than resolved.
//! * Code signing, split segs, and `LC_SEGMENT_64` write protection. Guest
//!   memory is RWX for now, as it is for 32-bit guests.

use std::collections::HashMap;
use std::io::Cursor;

use mach_object::{
    cpu_subtype_t, cpu_type_t, LoadCommand, MachCommand, OFile, Rebase, RebaseOpCode, Symbol,
    SymbolIter,
};

use super::memory::{GuestAddr, GuestMem};
use crate::mem::{Mem, PAGE_SIZE};

/// `CPU_TYPE_ARM64`, from `<mach/machine.h>`.
pub const CPU_TYPE_ARM64: cpu_type_t = 0x0100_000c;
/// `CPU_TYPE_ARM64_32`: arm64 ABI with 32-bit pointers. Not supported.
pub const CPU_TYPE_ARM64_32: cpu_type_t = 0x0200_000c;

/// The subtype's feature bits live in the top byte.
pub const CPU_SUBTYPE_MASK: cpu_subtype_t = 0xff00_0000u32 as cpu_subtype_t;
/// `CPU_SUBTYPE_ARM64_ALL`.
pub const CPU_SUBTYPE_ARM64_ALL: cpu_subtype_t = 0;
/// `CPU_SUBTYPE_ARM64_V8`.
pub const CPU_SUBTYPE_ARM64_V8: cpu_subtype_t = 1;
/// `CPU_SUBTYPE_ARM64E`: arm64 with pointer authentication.
pub const CPU_SUBTYPE_ARM64E: cpu_subtype_t = 2;

/// `MH_EXECUTE`: the main binary of an app.
pub const MH_EXECUTE: u32 = 2;
/// `MH_DYLIB`: a dynamic library.
pub const MH_DYLIB: u32 = 6;
/// `MH_BUNDLE`: a loadable bundle.
pub const MH_BUNDLE: u32 = 8;

/// Page size iOS uses for arm64 files. Segment addresses and file offsets in a
/// 64-bit Mach-O are congruent modulo this, not modulo [`PAGE_SIZE`].
pub const IOS_PAGE_SIZE_ARM64: u64 = 0x4000;

/// Size of a pointer in an arm64 image.
const PTR_SIZE: usize = 8;

/// Where the loader starts placing images in the 4 GiB window.
///
/// The 32-bit emulator's layout is: guest heap at the bottom, app at
/// `0x4000_0000`, dyld shared cache at `0x8000_0000`, stack at `0xffff_f000`.
/// arm64 images need room for many more segments than one app, so they get
/// the range `0x1000_0000`-`0x7000_0000`, with the stack room above.
pub const FIRST_IMAGE_ADDRESS: GuestAddr = 0x1000_0000;

/// Images are not allowed to grow past this; the stack lives above it.
pub const LAST_IMAGE_ADDRESS: GuestAddr = 0x7000_0000;

/// A section of an image, placed in guest memory.
///
/// dyld needs these, not just the segments: `__stubs`, `__la_symbol_ptr`,
/// `__got`, `__objc_classlist` and friends are *sections*, and a pointer to
/// them is how an image says where the things that need binding live.
#[derive(Debug, Clone)]
pub struct Section {
    /// `__text`, `__stubs`, `__la_symbol_ptr`, `__objc_classlist`, ...
    pub name: String,
    /// The segment the section belongs to.
    pub segment: String,
    /// Address in the running guest (already slidden).
    pub address: GuestAddr,
    /// Size in bytes.
    pub size: u64,
    /// The raw `flags` field. Its low octet is the section type.
    pub flags: u32,
    /// `reserved1`, which for stub and pointer sections is an index into the
    /// indirect symbol table.
    pub reserved1: u32,
}

impl Section {
    /// `S_SYMBOL_STUBS`, `S_LAZY_SYMBOL_POINTERS`,
    /// `S_NON_LAZY_SYMBOL_POINTERS`, `S_REGULAR`, `S_CSTRING_LITERALS`, ...
    pub fn section_type(&self) -> u32 {
        self.flags & 0xff
    }

    pub fn contains(&self, address: GuestAddr) -> bool {
        address >= self.address && address < self.address.saturating_add(self.size)
    }
}

/// `S_NON_LAZY_SYMBOL_POINTERS`: a table of pointers bound at load time
/// (`__got`, `__nl_symbol_ptr`).
pub const S_NON_LAZY_SYMBOL_POINTERS: u32 = 0x6;
/// `S_LAZY_SYMBOL_POINTERS`: a table of pointers bound on first use
/// (`__la_symbol_ptr`).
pub const S_LAZY_SYMBOL_POINTERS: u32 = 0x7;
/// `S_SYMBOL_STUBS`: the callable stubs that jump through the pointer tables
/// (`__stubs`, `__auth_stubs`).
pub const S_SYMBOL_STUBS: u32 = 0x8;
/// `S_THREAD_LOCAL_VARIABLES`.
pub const S_THREAD_LOCAL_VARIABLES: u32 = 0x13;

/// Where an image keeps its link-edit byte streams, as (file offset, size).
///
/// The offsets are relative to the start of the *slice* this image was parsed
/// from, not of the file as a whole: fat binaries put the streams after the
/// slice header.
#[derive(Debug, Clone, Default)]
pub struct BindStreams {
    /// `LC_DYLD_INFO(_ONLY)` `bind_off`/`bind_size`.
    pub bind: Option<(u32, u32)>,
    /// `weak_bind_off`/`weak_bind_size`.
    pub weak_bind: Option<(u32, u32)>,
    /// `lazy_bind_off`/`lazy_bind_size`.
    pub lazy_bind: Option<(u32, u32)>,
    /// `export_off`/`export_size`.
    pub export_trie: Option<(u32, u32)>,
    /// `LC_DYLD_CHAINED_FIXUPS`, which replaces all of the above in newer
    /// binaries.
    pub chained_fixups: Option<(u32, u32)>,
}

impl BindStreams {
    /// `None` for an empty stream, so that `if let` reads as "has one".
    pub fn stream(off: u32, size: u32) -> Option<(u32, u32)> {
        if size == 0 {
            None
        } else {
            Some((off, size))
        }
    }
}

/// A segment of a loaded image.
#[derive(Debug, Clone)]
pub struct Segment {
    /// `__TEXT`, `__DATA`, `__LINKEDIT`, ...
    pub name: String,
    /// Address the segment has in the running guest, i.e. `vmaddr + slide`.
    pub address: GuestAddr,
    /// Its size in memory. Can exceed the file-backed size (`bss`).
    pub size: u64,
    /// Offset in the file of the segment's contents.
    pub file_offset: u32,
    /// How many bytes of the file map into the segment.
    pub file_size: u32,
    /// `initprot`, for diagnostics and for future write protection.
    pub initial_protection: i32,
    /// The sections the segment contains, with addresses in the guest.
    pub sections: Vec<Section>,
}

impl Image {
    /// The section a guest address falls in, if any. Used to tell a pointer
    /// to code (a stub slot) from a pointer to data (a global variable).
    pub fn section_at(&self, address: GuestAddr) -> Option<&Section> {
        self.segments
            .iter()
            .flat_map(|segment| segment.sections.iter())
            .find(|section| section.contains(address))
    }

    /// The image's static initialisers: `__mod_init_func` and the newer
    /// `__init_offsets`, in the order dyld would run them.
    ///
    /// C++ global constructors and Objective-C `+load` trampolines live here.
    /// They are read from guest memory rather than from the file so that the
    /// rebasing dyld already did is included.
    ///
    /// The segment name is a hint, not a requirement: newer 64-bit binaries
    /// moved `__objc_classlist` and friends from `__DATA` to `__DATA_CONST`,
    /// so a section that is not where it is expected is still found.
    pub fn initialisers(&self, mem: &mut Mem) -> Vec<GuestAddr> {
        let mut addresses = Vec::new();
        for section in self
            .segments
            .iter()
            .flat_map(|segment| segment.sections.iter())
        {
            let is_init = section.name == "__mod_init_func"
                || section.name == "__init_offsets"
                || section.name == "__init_func_ptrs";
            if !is_init {
                continue;
            }
            let count = (section.size / 8) as u64;
            for index in 0..count {
                let address = section.address + index * 8;
                let Ok(target) = GuestMem::new(mem).read::<u64>(address) else {
                    break;
                };
                if target != 0 && super::memory::is_in_window(target) {
                    addresses.push(target);
                }
            }
        }
        addresses
    }

    /// The first section called `name` in `segment`, or anywhere if the
    /// segment has moved. The segment name is a hint, not a requirement:
    /// newer 64-bit binaries keep `__objc_classlist` in `__DATA_CONST`.
    pub fn section(&self, segment: &str, name: &str) -> Option<&Section> {
        let in_segment = self
            .segments
            .iter()
            .find(|candidate| candidate.name == segment)
            .and_then(|candidate| candidate.sections.iter().find(|item| item.name == name));
        in_segment.or_else(|| {
            self.segments
                .iter()
                .flat_map(|candidate| candidate.sections.iter())
                .find(|item| item.name == name)
        })
    }
}

impl Segment {
    pub fn contains(&self, address: GuestAddr) -> bool {
        address >= self.address && address < self.address.saturating_add(self.size)
    }

    pub fn end(&self) -> GuestAddr {
        self.address.saturating_add(self.size)
    }
}

/// The result of loading one image.
#[derive(Debug)]
pub struct Image {
    /// For diagnostics, e.g. `MyApp` or `/usr/lib/libSystem.B.dylib`.
    pub name: String,
    /// File type from the Mach header: [`MH_EXECUTE`], [`MH_DYLIB`], ...
    pub file_type: u32,
    pub cpu_type: cpu_type_t,
    pub cpu_subtype: cpu_subtype_t,
    /// Where the image's first segment was placed.
    pub base: GuestAddr,
    /// `placed_base - preferred_base`.
    pub slide: u64,
    /// Preferred (`vmaddr`) address of the first segment.
    pub preferred_base: GuestAddr,
    pub segments: Vec<Segment>,
    /// Address of the entry point, if the image has `LC_MAIN`.
    pub entry_point: Option<GuestAddr>,
    /// Exported symbols, slid, as `name -> address`.
    pub symbols: HashMap<String, GuestAddr>,
    /// Imported symbol names, for diagnostics. Nothing resolves them yet.
    pub imports: Vec<String>,
    pub uuid: Option<[u8; 16]>,
    /// The SDK the image was built against, encoded as
    /// `(major << 16) | (minor << 8) | patch`.
    pub sdk_version: Option<u32>,
    /// Minimum OS version the image requires, same encoding.
    pub minimum_os_version: Option<u32>,
    /// True if the image describes its fixups with `LC_DYLD_CHAINED_FIXUPS`.
    pub uses_chained_fixups: bool,
    /// `Some(size, offset)` if the file says part of it is FairPlay-encrypted.
    ///
    /// We cannot decrypt, so the code is used as it appears in the file. That
    /// is right for dumps that were decrypted in place but kept the command,
    /// the common case for IPAs that circulate; a genuinely encrypted page is
    /// `zeroed`, which faults at the first instruction.
    pub encryption: Option<(u32, u32)>,
    /// Where the image keeps its dyld bind streams (file offsets).
    pub bind_streams: BindStreams,
    /// Offset of this image inside the file it was loaded from; a fat binary
    /// holds several slices and the stream offsets are slice-relative.
    pub slice_offset: u64,
    /// The `__TEXT` range, so the caller can invalidate translated code after
    /// loading.
    pub text_range: Option<(GuestAddr, u64)>,
}

impl Image {
    /// The segment containing `address`, if any.
    pub fn segment_at(&self, address: GuestAddr) -> Option<&Segment> {
        self.segments.iter().find(|seg| seg.contains(address))
    }

    /// The address of an exported symbol.
    pub fn symbol(&self, name: &str) -> Option<GuestAddr> {
        self.symbols.get(name).copied()
    }

    /// The symbol a fault address belongs to, as `(name, offset)`.
    ///
    /// A crash report is only useful if it names a function. The symbol
    /// table maps names to addresses, so the lookup is a scan for the
    /// greatest address at or below `address`. Symbol tables are small
    /// enough that a linear scan is fine, and this only runs when something
    /// has already gone wrong.
    ///
    /// Returns [`None`] for an address outside the image, and for the many
    /// addresses that fall between symbols (padding, literal pools, the
    /// parts of a function that the linker folded into a neighbour). In
    /// those cases the caller still has the raw address.
    pub fn symbolicate(&self, address: GuestAddr) -> Option<(&str, u64)> {
        if !self
            .segments
            .iter()
            .any(|segment| segment.contains(address))
        {
            return None;
        }
        let (name, base) = self
            .symbols
            .iter()
            .filter(|(_, symbol_address)| **symbol_address <= address)
            .max_by_key(|(_, symbol_address)| **symbol_address)?;
        Some((name, address - base))
    }

    /// An image with no segments, for tests that only need the machinery
    /// around an image (the stack, the CPU, the run loop).
    #[cfg(test)]
    pub fn empty_for_tests(base: GuestAddr) -> Image {
        Image {
            name: "test".to_owned(),
            file_type: MH_EXECUTE,
            cpu_type: CPU_TYPE_ARM64,
            cpu_subtype: CPU_SUBTYPE_ARM64_ALL,
            base,
            slide: 0,
            preferred_base: base,
            segments: Vec::new(),
            entry_point: None,
            symbols: HashMap::new(),
            imports: Vec::new(),
            uuid: None,
            sdk_version: None,
            minimum_os_version: None,
            uses_chained_fixups: false,
            encryption: None,
            bind_streams: BindStreams::default(),
            slice_offset: 0,
            text_range: None,
        }
    }

    /// End of the range the image occupies in guest memory.
    pub fn end(&self) -> GuestAddr {
        self.segments
            .iter()
            .map(|seg| seg.end())
            .max()
            .unwrap_or(self.base)
    }
}

/// Why an image could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    /// The file is not a Mach-O file, or is truncated.
    Malformed(String),
    /// A valid Mach-O file, but not arm64 code this emulator can run.
    UnsupportedArchitecture {
        cpu_type: cpu_type_t,
        cpu_subtype: cpu_subtype_t,
    },
    /// An arm64 file of a kind that only makes sense inside a linked image,
    /// such as a relocatable object file.
    UnsupportedFileType(u32),
    /// Two images wanted the same address range.
    OutOfAddressSpace { needed: u64, available: u64 },
    /// The image needs more than a 32-bit address space, or would have to be
    /// placed outside the window.
    WindowOverflow { address: GuestAddr },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Malformed(what) => write!(f, "malformed Mach-O file: {what}"),
            LoadError::UnsupportedArchitecture { cpu_type, cpu_subtype } => write!(
                f,
                "unsupported architecture (cputype {cpu_type:#x}, cpusubtype {cpu_subtype:#x})"
            ),
            LoadError::UnsupportedFileType(file_type) => {
                write!(f, "unsupported Mach-O file type {file_type}")
            }
            LoadError::OutOfAddressSpace { needed, available } => write!(
                f,
                "not enough guest address space for the image: {needed:#x} bytes needed, {available:#x} available"
            ),
            LoadError::WindowOverflow { address } => write!(
                f,
                "image would be placed at {address:#x}, outside the 4 GiB guest window"
            ),
        }
    }
}

impl std::error::Error for LoadError {}

/// What the loader learned from a Mach-O file before placing it.
struct ParsedImage {
    file_type: u32,
    cpu_type: cpu_type_t,
    cpu_subtype: cpu_subtype_t,
    segments: Vec<SegmentHeader>,
    entry_offset: Option<u64>,
    symbol_table: Option<SymbolTable>,
    rebase: Option<(u32, u32)>,
    uuid: Option<[u8; 16]>,
    sdk_version: Option<u32>,
    minimum_os_version: Option<u32>,
    uses_chained_fixups: bool,
    encryption: Option<(u32, u32)>,
    binds: BindStreams,
}

#[derive(Debug, Clone)]
struct SegmentHeader {
    name: String,
    sections: Vec<SectionInfo>,
    vmaddr: u64,
    vmsize: u64,
    file_offset: u32,
    file_size: u32,
    initial_protection: i32,
}

/// A section as it appears in the file, before sliding.
#[derive(Debug, Clone)]
struct SectionInfo {
    name: String,
    segment: String,
    address: u64,
    size: u64,
    flags: u32,
    reserved1: u32,
}

#[derive(Debug, Clone, Copy)]
struct SymbolTable {
    symoff: u32,
    nsyms: u32,
    stroff: u32,
    strsize: u32,
}

/// Places images in guest memory. One loader per guest, so that a main binary
/// and the libraries it loads do not overlap.
#[derive(Debug)]
pub struct Loader {
    /// First address that is still free.
    next_address: GuestAddr,
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

impl Loader {
    pub fn new() -> Self {
        Self {
            next_address: FIRST_IMAGE_ADDRESS,
        }
    }

    /// Load a Mach-O file (thin or fat) into guest memory.
    ///
    /// `name` is only used for diagnostics. The bytes are interpreted as
    /// little-endian, which is the only byte order arm64 uses in practice.
    pub fn load(&mut self, bytes: &[u8], mem: &mut Mem, name: &str) -> Result<Image, LoadError> {
        let (parsed, offset) = parse_image(bytes)?;
        let bytes = &bytes[offset as usize..];

        // Everything is placed relative to the first segment's preferred
        // address, because that is what dyld means by "slide".
        let preferred_base = parsed
            .segments
            .iter()
            .map(|seg| seg.vmaddr)
            .min()
            .ok_or_else(|| LoadError::Malformed("no loadable segments".to_owned()))?;
        let preferred_end = parsed
            .segments
            .iter()
            .map(|seg| seg.vmaddr + seg.vmsize)
            .max()
            .unwrap_or(preferred_base);
        let span = preferred_end.saturating_sub(preferred_base);
        let span = align_up(span, PAGE_SIZE as u64);
        if span == 0 {
            return Err(LoadError::Malformed("image occupies no memory".to_owned()));
        }

        let base = align_up(self.next_address, IOS_PAGE_SIZE_ARM64);
        let available = LAST_IMAGE_ADDRESS.saturating_sub(base);
        if span > available {
            return Err(LoadError::OutOfAddressSpace {
                needed: span,
                available,
            });
        }
        if base + span > super::memory::WINDOW_SIZE {
            return Err(LoadError::WindowOverflow {
                address: base + span,
            });
        }

        // Claim the exact range, so that `Image::base` means what it says and
        // the layout does not depend on where the heap allocator happened to
        // be. `alloc_fixed` also zeroes the range: an image's `bss` is larger
        // than its file contents and the guest relies on it being zero. The
        // 32-bit loader learned that the hard way, from a reused page that
        // still held another app's data.
        let claimed = {
            let mut guest_mem = GuestMem::new(mem);
            guest_mem
                .as_mem_mut()
                .alloc_fixed(base as crate::mem::GuestUSize, span as u32)
        };
        if !claimed {
            for (free_base, free_size) in super::memory::free_ranges(mem).iter().take(8) {
                log_dbg!(
                    "  free range {free_base:#x}..{:#x}",
                    u64::from(*free_base) + u64::from(*free_size)
                );
            }
            return Err(LoadError::OutOfAddressSpace {
                needed: span,
                available: available.saturating_sub(span),
            });
        }
        let slide = base.wrapping_sub(preferred_base);
        self.next_address = base + span;

        let mut segments = Vec::with_capacity(parsed.segments.len());
        for header in &parsed.segments {
            let address = header.vmaddr.wrapping_add(slide);
            let file_size = header.file_size as u64;
            if file_size > header.vmsize {
                return Err(LoadError::Malformed(format!(
                    "segment {} has filesize {file_size:#x} larger than vmsize {:#x}",
                    header.name, header.vmsize
                )));
            }
            if file_size > 0 {
                let start = header.file_offset as usize;
                let end = start
                    .checked_add(header.file_size as usize)
                    .ok_or_else(|| LoadError::Malformed("segment offset overflow".to_owned()))?;
                let contents = bytes.get(start..end).ok_or_else(|| {
                    LoadError::Malformed(format!(
                        "segment {} extends past the end of the file",
                        header.name
                    ))
                })?;
                let mut guest_mem = GuestMem::new(mem);
                guest_mem
                    .write_bytes(address, contents)
                    .map_err(|_| LoadError::WindowOverflow { address })?;
            }
            let sections = header
                .sections
                .iter()
                .map(|section| Section {
                    name: section.name.clone(),
                    segment: section.segment.clone(),
                    address: section.address.wrapping_add(slide),
                    size: section.size,
                    flags: section.flags,
                    reserved1: section.reserved1,
                })
                .collect();
            segments.push(Segment {
                name: header.name.clone(),
                address,
                size: header.vmsize,
                file_offset: header.file_offset,
                file_size: header.file_size,
                initial_protection: header.initial_protection,
                sections,
            });
        }

        if let Some((rebase_off, rebase_size)) = parsed.rebase {
            let opcodes = rebase_payload(bytes, rebase_off, rebase_size)?;
            apply_rebase_opcodes(mem, &parsed.segments, preferred_base, slide, opcodes)?;
        }

        let (symbols, imports) = match parsed.symbol_table {
            Some(table) => collect_symbols(bytes, table, slide)?,
            None => (HashMap::new(), Vec::new()),
        };

        let entry_point = parsed
            .entry_offset
            .map(|entry_offset| base.wrapping_add(entry_offset));

        let text_range = segments
            .iter()
            .find(|seg| seg.name == "__TEXT")
            .map(|seg| (seg.address, seg.size));

        Ok(Image {
            name: name.to_owned(),
            file_type: parsed.file_type,
            cpu_type: parsed.cpu_type,
            cpu_subtype: parsed.cpu_subtype,
            base,
            slide,
            preferred_base,
            segments,
            entry_point,
            symbols,
            imports,
            uuid: parsed.uuid,
            sdk_version: parsed.sdk_version,
            minimum_os_version: parsed.minimum_os_version,
            uses_chained_fixups: parsed.uses_chained_fixups,
            encryption: parsed.encryption,
            bind_streams: parsed.binds,
            slice_offset: offset,
            text_range,
        })
    }

    /// The next address that would be used, for diagnostics.
    pub fn next_address(&self) -> GuestAddr {
        self.next_address
    }
}

/// Parse a Mach-O file, returning the image description and the offset of the
/// arm64 slice within `bytes` (non-zero for fat files).
fn parse_image(bytes: &[u8]) -> Result<(ParsedImage, u64), LoadError> {
    let mut cursor = Cursor::new(bytes);
    let ofile =
        OFile::parse(&mut cursor).map_err(|err| LoadError::Malformed(format!("{err:?}")))?;

    match ofile {
        OFile::MachFile { header, commands } => {
            if header.cputype != CPU_TYPE_ARM64 {
                return Err(unsupported_architecture(header.cputype, header.cpusubtype));
            }
            let parsed = parse_thin(
                header.cputype,
                header.cpusubtype,
                header.filetype,
                &commands,
            )?;
            Ok((parsed, 0))
        }
        OFile::FatFile { files, .. } => {
            // Prefer a plain arm64 slice over arm64e: pointer authentication
            // is not implemented, and arm64e binaries that also ship an
            // arm64 slice are meant to run on older devices.
            let mut chosen: Option<(u64, ParsedImage)> = None;
            for (arch, file) in files {
                if arch.cputype != CPU_TYPE_ARM64 {
                    continue;
                }
                let subtype = arch.cpusubtype & !CPU_SUBTYPE_MASK;
                let is_arm64e = subtype == CPU_SUBTYPE_ARM64E;
                let parsed = match file {
                    OFile::MachFile {
                        header,
                        ref commands,
                    } => parse_thin(header.cputype, header.cpusubtype, header.filetype, commands)?,
                    _ => continue,
                };
                let better = match &chosen {
                    None => true,
                    Some((_, existing)) => {
                        let existing_is_arm64e =
                            existing.cpu_subtype & !CPU_SUBTYPE_MASK == CPU_SUBTYPE_ARM64E;
                        existing_is_arm64e && !is_arm64e
                    }
                };
                if better {
                    chosen = Some((arch.offset, parsed));
                }
            }
            match chosen {
                Some((offset, parsed)) => Ok((parsed, offset)),
                None => Err(LoadError::UnsupportedArchitecture {
                    cpu_type: 0,
                    cpu_subtype: 0,
                }),
            }
        }
        _ => Err(LoadError::Malformed(
            "not a Mach-O file (archive or symbol definition?)".to_owned(),
        )),
    }
}

fn unsupported_architecture(cpu_type: cpu_type_t, cpu_subtype: cpu_subtype_t) -> LoadError {
    LoadError::UnsupportedArchitecture {
        cpu_type,
        cpu_subtype,
    }
}

fn parse_thin(
    cpu_type: cpu_type_t,
    cpu_subtype: cpu_subtype_t,
    file_type: u32,
    commands: &[MachCommand],
) -> Result<ParsedImage, LoadError> {
    match file_type {
        MH_EXECUTE | MH_DYLIB | MH_BUNDLE => {}
        other => return Err(LoadError::UnsupportedFileType(other)),
    }

    let mut segments = Vec::new();
    let mut entry_offset = None;
    let mut symbol_table = None;
    let mut rebase = None;
    let mut uuid = None;
    let mut sdk_version = None;
    let mut minimum_os_version = None;
    let mut uses_chained_fixups = false;
    let mut encryption = None;
    let mut binds = BindStreams::default();

    for MachCommand(command, _size) in commands {
        match command {
            LoadCommand::Segment64 {
                segname,
                vmaddr,
                vmsize,
                fileoff,
                filesize,
                maxprot: _,
                initprot,
                sections,
                flags: _,
            } => {
                // `__PAGEZERO` is a guard region, not memory the image owns:
                // it exists so that a null dereference faults, which the
                // emulator does with a null segment of its own.
                if segname == "__PAGEZERO" || *vmsize == 0 {
                    continue;
                }
                // dyld only needs a handful of sections, but keeping them
                // all costs a few hundred bytes and makes the loader useful
                // for anything that walks a segment's sections.
                let sections = sections
                    .iter()
                    .map(|section| SectionInfo {
                        name: section.sectname.clone(),
                        segment: section.segname.clone(),
                        address: section.addr as u64,
                        size: section.size as u64,
                        flags: u32::from(section.flags),
                        reserved1: section.reserved1,
                    })
                    .collect();
                segments.push(SegmentHeader {
                    name: segname.clone(),
                    sections,
                    vmaddr: *vmaddr as u64,
                    vmsize: *vmsize as u64,
                    file_offset: *fileoff as u32,
                    file_size: *filesize as u32,
                    initial_protection: *initprot,
                });
            }
            LoadCommand::EntryPoint { entryoff, .. } => {
                entry_offset = Some(*entryoff);
            }
            LoadCommand::SymTab {
                symoff,
                nsyms,
                stroff,
                strsize,
            } => {
                symbol_table = Some(SymbolTable {
                    symoff: *symoff,
                    nsyms: *nsyms,
                    stroff: *stroff,
                    strsize: *strsize,
                });
            }
            LoadCommand::DyldInfo {
                rebase_off,
                rebase_size,
                bind_off,
                bind_size,
                weak_bind_off,
                weak_bind_size,
                lazy_bind_off,
                lazy_bind_size,
                export_off,
                export_size,
            } => {
                if *rebase_size > 0 {
                    rebase = Some((*rebase_off, *rebase_size));
                }
                binds.bind = BindStreams::stream(*bind_off, *bind_size);
                binds.weak_bind = BindStreams::stream(*weak_bind_off, *weak_bind_size);
                binds.lazy_bind = BindStreams::stream(*lazy_bind_off, *lazy_bind_size);
                binds.export_trie = BindStreams::stream(*export_off, *export_size);
            }
            LoadCommand::Uuid(value) => {
                uuid = Some(*value.as_bytes());
            }
            LoadCommand::VersionMin { sdk, version, .. } => {
                sdk_version = Some(version_tag(*sdk));
                minimum_os_version = Some(version_tag(*version));
            }
            LoadCommand::BuildVersion(build) => {
                sdk_version = Some(version_tag(build.sdk));
                minimum_os_version = Some(version_tag(build.minos));
            }
            LoadCommand::EncryptionInfo { offset, size, id }
            | LoadCommand::EncryptionInfo64 { offset, size, id } => {
                // FairPlay-encrypted code cannot be decrypted here, so there
                // is nothing better to do with the range than use it as it is.
                // Refusing outright would reject the many dumps that were
                // decrypted in place but still carry this command, so only a
                // hint is recorded and reported.
                if *size > 0 && *id != 0 {
                    encryption = Some((*offset, *size));
                }
            }
            LoadCommand::DyldChainedFixups(link_edit) => {
                uses_chained_fixups = true;
                binds.chained_fixups = BindStreams::stream(link_edit.off, link_edit.size);
            }
            LoadCommand::Command { cmd, .. } if is_chained_fixups(*cmd) => {
                uses_chained_fixups = true;
            }
            _ => {}
        }
    }

    Ok(ParsedImage {
        file_type,
        cpu_type,
        cpu_subtype,
        segments,
        entry_offset,
        symbol_table,
        rebase,
        uuid,
        sdk_version,
        minimum_os_version,
        uses_chained_fixups,
        encryption,
        binds,
    })
}

/// `LC_DYLD_CHAINED_FIXUPS`, from `<mach-o/loader.h>`.
const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;

fn is_chained_fixups(cmd: u32) -> bool {
    cmd == LC_DYLD_CHAINED_FIXUPS
}

fn rebase_payload(bytes: &[u8], rebase_off: u32, rebase_size: u32) -> Result<&[u8], LoadError> {
    let start = rebase_off as usize;
    let end = start
        .checked_add(rebase_size as usize)
        .ok_or_else(|| LoadError::Malformed("rebase info offset overflow".to_owned()))?;
    bytes
        .get(start..end)
        .ok_or_else(|| LoadError::Malformed("rebase info runs past the file".to_owned()))
}

/// Add `slide` to every pointer the rebase opcode stream describes.
///
/// The stream is a run-length-encoded list of addresses, relative to the
/// start of the segment named by `SetSegmentOffset`. Because the slide is a
/// constant, the whole thing is one pass: read a pointer, add the slide,
/// write it back.
fn apply_rebase_opcodes(
    mem: &mut Mem,
    segments: &[SegmentHeader],
    preferred_base: GuestAddr,
    slide: u64,
    payload: &[u8],
) -> Result<(), LoadError> {
    let mut cursor: u64 = 0;
    let mut rebased = 0usize;

    let mut rebase_at = |mem: &mut Mem, offset: u64| -> Result<(), LoadError> {
        let address = preferred_base.wrapping_add(offset).wrapping_add(slide);
        let mut guest_mem = GuestMem::new(mem);
        let value = guest_mem
            .read::<u64>(address)
            .map_err(|_| LoadError::WindowOverflow { address })?;
        let value = value.wrapping_add(slide);
        guest_mem
            .write::<u64>(address, value)
            .map_err(|_| LoadError::WindowOverflow { address })?;
        Ok(())
    };

    for opcode in Rebase::parse(payload, PTR_SIZE).opcodes() {
        match opcode {
            RebaseOpCode::Done => break,
            RebaseOpCode::SetSymbolType(_) => {}
            RebaseOpCode::SetSegmentOffset {
                segment_index,
                segment_offset,
            } => {
                let segment = segments.get(segment_index as usize).ok_or_else(|| {
                    LoadError::Malformed(format!(
                        "rebase refers to segment {segment_index}, which does not exist"
                    ))
                })?;
                cursor = segment
                    .vmaddr
                    .wrapping_sub(preferred_base)
                    .wrapping_add(segment_offset as u64);
            }
            RebaseOpCode::AddAddress { offset } => {
                cursor = cursor.wrapping_add_signed(offset as i64);
            }
            RebaseOpCode::Rebase { times } => {
                for _ in 0..times {
                    rebase_at(mem, cursor)?;
                    rebased += 1;
                    cursor = cursor.wrapping_add(PTR_SIZE as u64);
                }
            }
            RebaseOpCode::RebaseAndAddAddress { offset } => {
                rebase_at(mem, cursor)?;
                rebased += 1;
                cursor = cursor.wrapping_add_signed(offset as i64);
            }
            RebaseOpCode::RebaseAndSkipping { times, skip } => {
                for _ in 0..times {
                    rebase_at(mem, cursor)?;
                    rebased += 1;
                    cursor = cursor.wrapping_add(skip as u64);
                }
            }
        }
    }

    log_dbg!("Rebased {rebased} pointers in a slid arm64 image (slide {slide:+#x})");
    Ok(())
}

/// Read the symbol table, returning `(exports, imports)`.
fn collect_symbols(
    bytes: &[u8],
    table: SymbolTable,
    slide: u64,
) -> Result<(HashMap<String, GuestAddr>, Vec<String>), LoadError> {
    let mut cursor = Cursor::new(bytes);
    let mut exports = HashMap::new();
    let mut imports = Vec::new();

    let iter = SymbolIter::new(
        &mut cursor,
        Vec::new(),
        table.nsyms,
        table.stroff,
        table.strsize,
        false,
        true,
    );
    for symbol in iter {
        match symbol {
            Symbol::Defined {
                name: Some(name),
                entry,
                ..
            } => {
                let address = (entry as u64).wrapping_add(slide);
                exports.insert(name.to_owned(), address);
            }
            Symbol::Undefined {
                name: Some(name), ..
            } => imports.push(name.to_owned()),
            _ => {}
        }
    }
    Ok((exports, imports))
}

/// Pack a [VersionTag] into the `xxxx.yy.zz` form the rest of the emulator
/// uses for SDK and minimum OS versions.
fn version_tag(tag: mach_object::VersionTag) -> u32 {
    (tag.major() << 16) | (tag.minor() << 8) | tag.release()
}

fn align_up(value: u64, alignment: u64) -> u64 {
    debug_assert!(alignment.is_power_of_two());
    value.div_ceil(alignment) * alignment
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal 64-bit Mach-O executable with one segment and `LC_MAIN`.
    ///
    /// This is the smallest file that exercises the loader's real codepath:
    /// `mach_object` parses it, the loader places it, and the tests below
    /// check what ended up in guest memory.
    struct MachOBuilder {
        segment: (String, u64, u64, u32, u32),
        entry: u64,
        body: Vec<u8>,
    }

    impl MachOBuilder {
        fn new() -> Self {
            Self {
                segment: ("__TEXT".to_owned(), 0x1_0000_0000, 0x4000, 0, 0),
                entry: 0x100,
                body: Vec::new(),
            }
        }

        fn segment(mut self, name: &str, vmaddr: u64, vmsize: u64, prot: i32) -> Self {
            self.segment = (name.to_owned(), vmaddr, vmsize, self.segment.3, prot as u32);
            self
        }

        fn body(mut self, body: &[u8]) -> Self {
            self.body = body.to_vec();
            let len = self.body.len() as u32;
            self.segment.4 = len;
            self.entry = self.segment.2 + 0x20;
            self
        }

        fn build(self) -> Vec<u8> {
            let (segname, vmaddr, vmsize, _fileoff, filesize) = self.segment;
            let header_size = 32usize;
            let segment_command_size = 72 + 80;
            let main_command_size = 24;
            let commands_size = (segment_command_size + main_command_size) as u32;
            let text_offset = header_size + commands_size as usize;
            let mut out = Vec::new();

            let mut name = [0u8; 16];
            for (dst, src) in name.iter_mut().zip(segname.bytes()) {
                *dst = src;
            }

            // mach_header_64
            out.extend_from_slice(&0xfeed_facfu32.to_le_bytes()); // MH_MAGIC_64
            out.extend_from_slice(&(CPU_TYPE_ARM64 as u32).to_le_bytes());
            out.extend_from_slice(&(CPU_SUBTYPE_ARM64_ALL as u32).to_le_bytes());
            out.extend_from_slice(&MH_EXECUTE.to_le_bytes());
            out.extend_from_slice(&2u32.to_le_bytes()); // ncmds
            out.extend_from_slice(&commands_size.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // flags
            out.extend_from_slice(&0u32.to_le_bytes()); // reserved

            // LC_SEGMENT_64 + one section
            out.extend_from_slice(&0x19u32.to_le_bytes()); // LC_SEGMENT_64
            out.extend_from_slice(&(segment_command_size as u32).to_le_bytes());
            out.extend_from_slice(&name);
            out.extend_from_slice(&vmaddr.to_le_bytes());
            out.extend_from_slice(&vmsize.to_le_bytes());
            out.extend_from_slice(&(text_offset as u64).to_le_bytes());
            out.extend_from_slice(&(filesize as u64).to_le_bytes());
            out.extend_from_slice(&7i32.to_le_bytes()); // maxprot
            out.extend_from_slice(&5i32.to_le_bytes()); // initprot
            out.extend_from_slice(&1u32.to_le_bytes()); // nsects
            out.extend_from_slice(&0u32.to_le_bytes()); // flags

            // section_64, all zeroes except the name and the address.
            let mut sectname = [0u8; 16];
            for (dst, src) in sectname.iter_mut().zip(b"__text".iter()) {
                *dst = *src;
            }
            out.extend_from_slice(&sectname);
            out.extend_from_slice(&name);
            out.extend_from_slice(&vmaddr.to_le_bytes());
            out.extend_from_slice(&(filesize as u64).to_le_bytes());
            out.extend_from_slice(&(text_offset as u32).to_le_bytes());
            out.extend_from_slice(&4u32.to_le_bytes()); // align
            out.extend_from_slice(&0u32.to_le_bytes()); // reloff
            out.extend_from_slice(&0u32.to_le_bytes()); // nreloc
            out.extend_from_slice(&0x8000_0400u32.to_le_bytes()); // S_ATTR_PURE_INSTRUCTIONS
            out.extend_from_slice(&[0u8; 12]); // reserved1-3

            // LC_MAIN
            out.extend_from_slice(&0x8000_0028u32.to_le_bytes());
            out.extend_from_slice(&(main_command_size as u32).to_le_bytes());
            out.extend_from_slice(&(self.entry - vmaddr).to_le_bytes());
            out.extend_from_slice(&0u64.to_le_bytes()); // stacksize

            assert_eq!(out.len(), text_offset);
            out.extend_from_slice(&self.body);
            out
        }
    }

    #[test]
    fn loads_a_segment_and_the_entry_point() {
        let bytes = MachOBuilder::new().body(&[0x1f, 0x20, 0x03, 0xd5]).build();
        let mut mem = Mem::new();
        let mut loader = Loader::new();
        let image = loader.load(&bytes, &mut mem, "Test").unwrap();

        assert_eq!(image.base, FIRST_IMAGE_ADDRESS);
        assert_eq!(
            image.slide,
            (FIRST_IMAGE_ADDRESS as i64 - 0x1_0000_0000i64) as u64
        );
        assert_eq!(image.segments.len(), 1);
        assert_eq!(image.segments[0].name, "__TEXT");
        assert_eq!(image.entry_point, Some(image.base + 0x20));

        let guest_mem = GuestMem::new(&mut mem);
        let text = guest_mem.read_bytes(image.base, 4).unwrap();
        assert_eq!(text, &[0x1f, 0x20, 0x03, 0xd5]);
    }

    #[test]
    fn consecutive_images_do_not_overlap() {
        let bytes = MachOBuilder::new().body(&[0u8; 4]).build();
        let mut mem = Mem::new();
        let mut loader = Loader::new();
        let first = loader.load(&bytes, &mut mem, "First").unwrap();
        let second = loader.load(&bytes, &mut mem, "Second").unwrap();
        assert!(second.base >= first.base + first.segments[0].size);
    }

    #[test]
    fn bss_is_zeroed() {
        let bytes = MachOBuilder::new().body(&[0xff; 8]).build();
        let mut mem = Mem::new();
        let mut loader = Loader::new();
        let image = loader.load(&bytes, &mut mem, "Test").unwrap();
        let guest_mem = GuestMem::new(&mut mem);
        // Beyond the file-backed part of the segment but inside it.
        let tail = guest_mem.read_bytes(image.base + 0x2000, 16).unwrap();
        assert_eq!(tail, &[0u8; 16]);
    }

    #[test]
    fn rejects_a_missing_arm64_slice() {
        let mut bytes = MachOBuilder::new().body(&[0u8; 4]).build();
        // Corrupt the CPU type.
        bytes[4..8].copy_from_slice(&12u32.to_le_bytes()); // CPU_TYPE_ARM
        let mut mem = Mem::new();
        let mut loader = Loader::new();
        assert!(matches!(
            loader.load(&bytes, &mut mem, "Test"),
            Err(LoadError::UnsupportedArchitecture { .. })
        ));
    }

    #[test]
    fn rejects_garbage() {
        let mut mem = Mem::new();
        let mut loader = Loader::new();
        assert!(matches!(
            loader.load(b"not a mach-o file", &mut mem, "Test"),
            Err(LoadError::Malformed(_))
        ));
    }

    #[test]
    fn align_up_rounds_to_the_next_multiple() {
        assert_eq!(align_up(0, 0x4000), 0);
        assert_eq!(align_up(1, 0x4000), 0x4000);
        assert_eq!(align_up(0x4000, 0x4000), 0x4000);
        assert_eq!(align_up(0x4001, 0x4000), 0x8000);
    }
}
