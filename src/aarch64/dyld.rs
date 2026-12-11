/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The binding step of dyld, for 64-bit images.
//!
//! Loading an image copies bytes; binding makes them mean something. Three
//! descriptions of the same work exist in a Mach-O file, and each iOS
//! generation prefers a different one:
//!
//! * `LC_DYLD_INFO` rebase and bind opcode streams (iOS 3-14),
//! * `LC_DYLD_CHAINED_FIXUPS` (iOS 13+, mandatory for arm64e and the default
//!   for arm64 for years),
//! * lazy binding, which real dyld defers until the first call into a stub.
//!
//! This module implements all three, with one deliberate simplification:
//! lazy binding is done eagerly, at load time. A lazily bound slot and an
//! eagerly bound one hold the same pointer, so the guest cannot tell the
//! difference; the emulator only loses the ability to notice an unused
//! import. That removes the need for a `dyld_stub_binder` re-entry path
//! through guest code, which is the one part of dyld that is hard to fake
//! correctly without the real secondary stack.

use mach_object::{Bind, LazyBind, WeakBind};

use super::load::Image;
use super::memory::{GuestAddr, GuestMem};
use crate::mem::Mem;

/// Where a symbol name turns into an address.
///
/// The resolver gets `mem` because binding a name for the first time may need
/// to allocate a stub, and writing that stub is the resolver's job.
pub trait Resolver {
    fn resolve(&mut self, mem: &mut Mem, name: &str) -> Option<GuestAddr>;

    /// A zeroed cell to stand in for a data symbol the emulator does not model.
    ///
    /// Small C globals (`___stack_chk_guard`, a version integer, a flag) are
    /// read and written by the guest but usually do not change behaviour. Handing
    /// out a real cell keeps those accesses inside mapped memory; returning
    /// zero instead would turn the first store into a fault at address 0.
    fn placeholder(&mut self, mem: &mut Mem) -> GuestAddr {
        GuestMem::new(mem).alloc(16)
    }

    /// A stub that reports the call and returns zero.
    ///
    /// Code slots get this instead of a cell of zeroes: jumping to zero is a
    /// fault with no clue in it, while the stub names the import in the log
    /// and lets the app carry on.
    fn unsupported_stub(&mut self, mem: &mut Mem, name: &str) -> GuestAddr {
        let _ = name;
        GuestMem::new(mem).alloc(16)
    }
}

/// What binding did, for diagnostics and for compatibility reports.
#[derive(Debug, Default, Clone)]
pub struct BindReport {
    /// Pointers written from a non-lazy bind stream.
    pub bound: usize,
    /// Pointers written from the lazy bind stream.
    pub lazy_bound: usize,
    /// Pointers fixed up by the chained-fixups table.
    pub chained: usize,
    /// Imports that no host implementation answered. The guest may still run
    /// if it never calls them, so this is reported rather than fatal.
    pub unresolved: Vec<String>,
    /// Data imports given a zeroed cell instead of address 0.
    pub placeholders: Vec<String>,
    /// Code imports given a reporting stub instead of address 0.
    pub unsupported: Vec<String>,
}

impl BindReport {
    /// Replace the list with itself minus duplicates, keeping the first-seen
    /// order so reports stay stable between runs.
    fn dedupe(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.unresolved.retain(|name| seen.insert(name.clone()));
        self.placeholders.retain(|name| seen.insert(name.clone()));
    }
}

/// Why binding stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DyldError {
    /// A stream points outside the file.
    StreamOutOfRange {
        offset: u64,
        size: u64,
        file_size: usize,
    },
    /// A bind or fixup names a segment the image does not have.
    MissingSegment(usize),
    /// A chained-fixup table is malformed.
    Malformed(&'static str),
    /// A chained pointer uses a format this emulator does not implement.
    UnsupportedPointerFormat(u16),
    /// The imports table uses an encoding this emulator does not implement.
    UnsupportedImportFormat(u32),
}

impl std::fmt::Display for DyldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DyldError::StreamOutOfRange {
                offset,
                size,
                file_size,
            } => write!(
                f,
                "dyld stream at {offset:#x} ({size:#x} bytes) runs past the end of the {} byte file",
                file_size
            ),
            DyldError::MissingSegment(index) => {
                write!(f, "dyld refers to segment {index}, which the image lacks")
            }
            DyldError::Malformed(what) => write!(f, "malformed chained fixups: {what}"),
            DyldError::UnsupportedPointerFormat(format) => {
                write!(f, "chained pointer format {format} is not implemented")
            }
            DyldError::UnsupportedImportFormat(format) => {
                write!(f, "chained import format {format} is not implemented")
            }
        }
    }
}

impl std::error::Error for DyldError {}

/// Bind every pointer the image asks for.
pub fn bind(
    image: &Image,
    file: &[u8],
    mem: &mut Mem,
    resolver: &mut dyn Resolver,
) -> Result<BindReport, DyldError> {
    let start = image.slice_offset as usize;
    let slice = file.get(start..).unwrap_or(&[]);
    let mut report = BindReport::default();

    // Non-lazy and weak binds share the pointer-writing shape; weak binds add
    // an addend, which the symbol carries.
    if let Some((offset, size)) = image.bind_streams.bind {
        log_dbg!("bind stream: {size:#x} bytes at {offset:#x}");
        let payload = stream(slice, offset, size)?;
        for symbol in Bind::parse(payload, 8) {
            let address = slot_address(image, symbol.segment_index, symbol.symbol_offset)?;
            let value = resolve_name(image, &symbol.name, resolver, mem, &mut report, address);
            write_pointer(mem, address, value.wrapping_add(symbol.addend as u64));
            report.bound += 1;
        }
    }

    if let Some((offset, size)) = image.bind_streams.weak_bind {
        let payload = stream(slice, offset, size)?;
        for symbol in WeakBind::parse(payload, 8) {
            let address = slot_address(image, symbol.segment_index, symbol.symbol_offset)?;
            let value = resolve_name(image, &symbol.name, resolver, mem, &mut report, address);
            write_pointer(mem, address, value.wrapping_add(symbol.addend as u64));
            report.bound += 1;
        }
    }

    // Lazy binding, done eagerly. See the module comment: the guest cannot
    // observe the difference, and it avoids re-entering guest code from the
    // middle of a stub.
    if let Some((offset, size)) = image.bind_streams.lazy_bind {
        log_dbg!("lazy bind stream: {size:#x} bytes at {offset:#x}");
        let payload = stream(slice, offset, size)?;
        for symbol in LazyBind::parse(payload, 8) {
            let address = slot_address(image, symbol.segment_index, symbol.symbol_offset)?;
            let value = resolve_name(image, &symbol.name, resolver, mem, &mut report, address);
            write_pointer(mem, address, value);
            report.lazy_bound += 1;
        }
    }

    if let Some((offset, size)) = image.bind_streams.chained_fixups {
        let payload = stream(slice, offset, size)?;
        report.chained = apply_chained_fixups(image, payload, mem, resolver, &mut report)?;
    }

    log_dbg!(
        "bound {} pointers ({} lazy), {} chained, {} unresolved",
        report.bound,
        report.lazy_bound,
        report.chained,
        report.unresolved.len()
    );
    report.dedupe();
    Ok(report)
}

fn stream(file: &[u8], offset: u32, size: u32) -> Result<&[u8], DyldError> {
    let start = offset as usize;
    let end = start.checked_add(size as usize);
    match end.and_then(|end| file.get(start..end)) {
        Some(payload) => Ok(payload),
        None => Err(DyldError::StreamOutOfRange {
            offset: offset as u64,
            size: size as u64,
            file_size: file.len(),
        }),
    }
}

/// The address a bind entry refers to: an offset inside a segment.
fn slot_address(
    image: &Image,
    segment_index: usize,
    segment_offset: isize,
) -> Result<GuestAddr, DyldError> {
    let segment = image
        .segments
        .get(segment_index)
        .ok_or(DyldError::MissingSegment(segment_index))?;
    Ok(segment.address.wrapping_add(segment_offset as u64))
}

fn resolve_name(
    image: &Image,
    name: &str,
    resolver: &mut dyn Resolver,
    mem: &mut Mem,
    report: &mut BindReport,
    slot: GuestAddr,
) -> GuestAddr {
    // An image can bind a pointer to one of its own symbols (a weak
    // definition resolved locally, or an interposable one in a dylib).
    if let Some(address) = image.symbol(name) {
        return address;
    }
    if let Some(address) = resolver.resolve(mem, name) {
        return address;
    }
    report.unresolved.push(name.to_owned());
    if is_code_slot(image, slot) {
        // A call through this slot has to reach real code, so a cell of zeroes
        // would only turn "not implemented" into "jumped to 0".
        let stub = resolver.unsupported_stub(mem, name);
        report.unsupported.push(name.to_owned());
        return stub;
    }
    let cell = resolver.placeholder(mem);
    report.placeholders.push(name.to_owned());
    cell
}

/// True if a bound pointer is expected to point at code.
///
/// Only the stub sections qualify. `__got` and `__data` hold pointers that are
/// usually read as data, and giving those a real cell is what keeps a missing
/// global from faulting.
fn is_code_slot(image: &Image, address: GuestAddr) -> bool {
    const CODE_SECTIONS: [&str; 4] = [
        "__stubs",
        "__auth_stubs",
        "__stub_helper",
        "__la_symbol_ptr",
    ];
    match image.section_at(address) {
        Some(section) => CODE_SECTIONS.contains(&section.name.as_str()),
        None => false,
    }
}

fn write_pointer(mem: &mut Mem, address: GuestAddr, value: GuestAddr) {
    let _ = GuestMem::new(mem).write(address, value);
}

/// `dyld_chained_fixups_header`.
const CHAINED_HEADER_SIZE: usize = 28;

/// Pointer formats this emulator implements, from `<mach-o/fixup-chains.h>`.
const DYLD_CHAINED_PTR_64: u16 = 2;
const DYLD_CHAINED_PTR_64_OFFSET: u16 = 6;

/// Import encodings this emulator implements.
const DYLD_CHAINED_IMPORT: u32 = 1;
const DYLD_CHAINED_IMPORT_ADDEND: u32 = 2;
const DYLD_CHAINED_IMPORT_ADDEND64: u32 = 3;

/// One entry of a chained imports table.
struct Import {
    name: String,
    addend: u64,
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let slice = bytes.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn cstring_at(bytes: &[u8], offset: usize) -> Option<&str> {
    let tail = bytes.get(offset..)?;
    let end = tail
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(tail.len());
    std::str::from_utf8(&tail[..end]).ok()
}

fn parse_imports(
    fixups: &[u8],
    count: u32,
    format: u32,
    symbols_offset: usize,
) -> Option<Vec<Import>> {
    let entry_size = match format {
        DYLD_CHAINED_IMPORT => 4,
        DYLD_CHAINED_IMPORT_ADDEND => 8,
        DYLD_CHAINED_IMPORT_ADDEND64 => 16,
        _ => return None,
    };
    let mut imports = Vec::with_capacity(count as usize);
    for index in 0..count as usize {
        let offset = index.checked_mul(entry_size)?;
        let (name_offset, addend) = match format {
            DYLD_CHAINED_IMPORT => (read_u32(fixups, offset)? >> 9, 0),
            DYLD_CHAINED_IMPORT_ADDEND => (
                read_u32(fixups, offset)? >> 9,
                read_u32(fixups, offset + 4)? as i32 as i64 as u64,
            ),
            _ => (
                read_u64(fixups, offset + 4)? as u32,
                read_u64(fixups, offset + 8)?,
            ),
        };
        let name =
            cstring_at(fixups, symbols_offset.checked_add(name_offset as usize)?)?.to_owned();
        imports.push(Import { name, addend });
    }
    Some(imports)
}

/// Walk `LC_DYLD_CHAINED_FIXUPS` and fix up every pointer it describes.
fn apply_chained_fixups(
    image: &Image,
    fixups: &[u8],
    mem: &mut Mem,
    resolver: &mut dyn Resolver,
    report: &mut BindReport,
) -> Result<usize, DyldError> {
    if fixups.len() < CHAINED_HEADER_SIZE {
        return Err(DyldError::Malformed("header is truncated"));
    }
    let starts_offset = read_u32(fixups, 4).ok_or(DyldError::Malformed("starts offset"))? as usize;
    let imports_offset =
        read_u32(fixups, 8).ok_or(DyldError::Malformed("imports offset"))? as usize;
    let symbols_offset =
        read_u32(fixups, 12).ok_or(DyldError::Malformed("symbols offset"))? as usize;
    let imports_count = read_u32(fixups, 16).ok_or(DyldError::Malformed("imports count"))?;
    let imports_format = read_u32(fixups, 20).ok_or(DyldError::Malformed("imports format"))?;

    let imports = if imports_count == 0 {
        Vec::new()
    } else {
        let table = fixups
            .get(imports_offset..)
            .ok_or(DyldError::Malformed("imports table runs past the stream"))?;
        parse_imports(table, imports_count, imports_format, symbols_offset)
            .ok_or(DyldError::UnsupportedImportFormat(imports_format))?
    };

    let starts = fixups
        .get(starts_offset..)
        .ok_or(DyldError::Malformed("starts table runs past the stream"))?;
    let segment_count = read_u32(starts, 0).ok_or(DyldError::Malformed("segment count"))? as usize;

    let mut fixed = 0;
    for segment_index in 0..segment_count {
        let info_offset = read_u32(starts, 4 + segment_index * 4)
            .ok_or(DyldError::Malformed("segment info offset"))? as usize;
        if info_offset == 0 {
            // This segment has no fixups.
            continue;
        }
        let info = starts
            .get(info_offset..)
            .ok_or(DyldError::Malformed("segment info runs past the stream"))?;
        let page_size = read_u16(info, 4).ok_or(DyldError::Malformed("page size"))? as u64;
        let pointer_format = read_u16(info, 6).ok_or(DyldError::Malformed("pointer format"))?;
        let segment_offset = read_u64(info, 8).ok_or(DyldError::Malformed("segment offset"))?;
        let page_count = read_u16(info, 20).ok_or(DyldError::Malformed("page count"))? as usize;

        if pointer_format != DYLD_CHAINED_PTR_64 && pointer_format != DYLD_CHAINED_PTR_64_OFFSET {
            return Err(DyldError::UnsupportedPointerFormat(pointer_format));
        }
        if page_size == 0 {
            return Err(DyldError::Malformed("page size is zero"));
        }

        for page in 0..page_count {
            let start =
                read_u16(info, 22 + page * 2).ok_or(DyldError::Malformed("page start offset"))?;
            // 0xFFFF: no fixups on this page. 0x8000: the chain continues
            // into an overflow list, which arm64 images do not use.
            if start == 0xFFFF || start == 0x8000 {
                continue;
            }
            let mut address = image
                .base
                .wrapping_add(segment_offset)
                .wrapping_add(page as u64 * page_size)
                .wrapping_add(start as u64 * 4);
            loop {
                let raw = GuestMem::new(mem).read::<u64>(address).map_err(|_| {
                    DyldError::Malformed("a chained pointer lies outside the addressable window")
                })?;
                let target = raw & 0xf_ffff_ffff;
                let next = (raw >> 51) & 0xfff;
                let bind = (raw >> 63) & 1 == 1;

                let value = if bind {
                    let ordinal = (target & 0xffff) as usize;
                    let import = imports
                        .get(ordinal)
                        .ok_or(DyldError::Malformed("bind refers to a missing import"))?;
                    resolve_name(image, &import.name, resolver, mem, report, address)
                        .wrapping_add(import.addend)
                } else if pointer_format == DYLD_CHAINED_PTR_64_OFFSET {
                    // The target is an offset from the image's preferred base,
                    // so adding the slid base gives the address in memory.
                    image.base.wrapping_add(target)
                } else {
                    // The target is a virtual address in the unslid image.
                    target.wrapping_add(image.slide)
                };

                write_pointer(mem, address, value);
                fixed += 1;

                if next == 0 {
                    break;
                }
                address = address.wrapping_add(next * 4);
            }
        }
    }
    Ok(fixed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aarch64::load::Segment;

    struct FixedResolver(Option<GuestAddr>);

    impl Resolver for FixedResolver {
        fn resolve(&mut self, _mem: &mut Mem, _name: &str) -> Option<GuestAddr> {
            self.0
        }
    }

    fn image_with_bind_stream(stream: (u32, u32)) -> Image {
        let mut image = Image::empty_for_tests(0x4000_0000);
        image.segments.push(Segment {
            name: "__DATA".to_owned(),
            address: 0x4000_0000,
            size: 0x4000,
            file_offset: 0,
            file_size: 0,
            initial_protection: 3,
            sections: Vec::new(),
        });
        image.bind_streams.bind = Some(stream);
        image
    }

    #[test]
    fn a_bind_opcode_stream_writes_a_pointer() {
        // BIND_OPCODE_SET_SYMBOL_TRAILING_FLAGS_IMM, "_puts\0",
        // BIND_OPCODE_SET_SEGMENT_AND_OFFSET_ULEB + 0x10, DO_BIND, DONE.
        let mut payload = vec![0x40];
        payload.extend_from_slice(b"_puts\0");
        payload.extend_from_slice(&[0x70, 0x10, 0x90, 0x00]);

        let mut file = vec![0u8; 8];
        file.extend_from_slice(&payload);
        let image = image_with_bind_stream((8, payload.len() as u32));

        let mut mem = Mem::new();
        let mut resolver = FixedResolver(Some(0xdead_0000));
        let report = bind(&image, &file, &mut mem, &mut resolver).unwrap();

        assert_eq!(report.bound, 1);
        assert!(report.unresolved.is_empty());
        assert_eq!(
            GuestMem::new(&mut mem).read::<u64>(0x4000_0010).unwrap(),
            0xdead_0000
        );
    }

    #[test]
    fn an_unknown_import_is_reported_and_zeroed() {
        let mut payload = vec![0x40];
        payload.extend_from_slice(b"_nothing\0");
        payload.extend_from_slice(&[0x70, 0x10, 0x90, 0x00]);

        let mut file = vec![0u8; 8];
        file.extend_from_slice(&payload);
        let image = image_with_bind_stream((8, payload.len() as u32));

        let mut mem = Mem::new();
        let mut resolver = FixedResolver(None);
        let report = bind(&image, &file, &mut mem, &mut resolver).unwrap();

        assert_eq!(report.unresolved, vec!["_nothing".to_owned()]);
        assert_eq!(GuestMem::new(&mut mem).read::<u64>(0x4000_0010).unwrap(), 0);
    }

    #[test]
    fn a_stream_past_the_end_of_the_file_is_an_error() {
        let image = image_with_bind_stream((0x100, 0x100));
        let mut mem = Mem::new();
        let mut resolver = FixedResolver(None);
        let error = bind(&image, &[0u8; 16], &mut mem, &mut resolver).unwrap_err();
        assert!(matches!(error, DyldError::StreamOutOfRange { .. }));
    }

    #[test]
    fn a_bind_to_a_missing_segment_is_an_error() {
        let mut payload = vec![0x40];
        payload.extend_from_slice(b"_puts\0");
        // Segment 3 does not exist.
        payload.extend_from_slice(&[0x73, 0x10, 0x90, 0x00]);

        let mut file = vec![0u8; 8];
        file.extend_from_slice(&payload);
        let image = image_with_bind_stream((8, payload.len() as u32));

        let mut mem = Mem::new();
        let mut resolver = FixedResolver(Some(1));
        let error = bind(&image, &file, &mut mem, &mut resolver).unwrap_err();
        assert_eq!(error, DyldError::MissingSegment(3));
    }
}
