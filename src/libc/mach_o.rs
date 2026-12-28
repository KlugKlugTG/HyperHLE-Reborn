/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `Mach-O` related functions.

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::string::strcmp;
use crate::mem::{ConstPtr, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr, SafeRead};
use crate::Environment;
use std::collections::HashMap;

// --- ДОБАВЛЯЕМ СТРУКТУРЫ И КОНСТАНТЫ ДЛЯ host_info ---
const HOST_BASIC_INFO: i32 = 1;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct host_basic_info {
    max_cpus: i32,
    avail_cpus: i32,
    memory_size: u32,
    cpu_type: i32,
    cpu_subtype: i32,
    cpu_threadtype: i32,
    physical_cpu: i32,
    physical_cpu_max: i32,
    logical_cpu: i32,
    logical_cpu_max: i32,
    max_mem: u64,
}
unsafe impl SafeRead for host_basic_info {}

fn host_info(
    env: &mut Environment,
    _host: i32,
    flavor: i32,
    info_out: MutPtr<i32>,
    info_cnt: MutPtr<u32>,
) -> i32 {
    match flavor {
        HOST_BASIC_INFO => {
            let mut info = host_basic_info::default();

            // Эмулируем железо iPad/iPhone
            info.max_cpus = 1;
            info.avail_cpus = 1;
            info.physical_cpu = 1;
            info.logical_cpu = 1;

            // CPU_TYPE_ARM = 12, CPU_SUBTYPE_ARM_V7 = 9
            info.cpu_type = 12;
            info.cpu_subtype = 9;

            // 256MB RAM (безопасное значение для старых игр)
            let mem_bytes = 256 * 1024 * 1024;
            info.memory_size = mem_bytes as u32;
            info.max_mem = mem_bytes as u64;

            let struct_size = (std::mem::size_of::<host_basic_info>() / 4) as u32;
            let provided_cnt = env.mem.read(info_cnt);

            if provided_cnt < struct_size {
                return 4; // KERN_INVALID_ARGUMENT
            }

            env.mem.write(info_out.cast(), info);
            env.mem.write(info_cnt, struct_size);

            0 // KERN_SUCCESS
        }
        _ => {
            // Если запрашивают другой flavor, просто рапортуем об успехе без
            // паники
            0
        }
    }
}
// -----------------------------------------------------

fn get_end(env: &mut Environment) -> u32 {
    // Assume app binary is the first.
    // From https://www.manpagez.com/man/3/get_end/
    // `In a Mach-O file <...> get_end returns the first address after
    // the last segment in the executable`
    // It was confirmed on a real device with the TestApp binary.
    env.bins[0].last_segment_end
}

fn get_etext(env: &mut Environment) -> u32 {
    // Assume app binary is the first.
    let app_sections = &env.bins[0].sections;
    assert_eq!(
        app_sections
            .iter()
            .filter(|s| s.name.to_uppercase() == "__TEXT")
            .count(),
        1
    );
    let text_section = app_sections
        .iter()
        .find(|s| s.name.to_uppercase() == "__TEXT")
        .unwrap();
    text_section.next_section_addr()
}

/// Returns the named section's contents at its loaded address. Apple's
/// implementation leaves `size` untouched when the section is absent.
/// https://github.com/apple-oss-distributions/cctools/blob/cctools-973.0.1/libmacho/getsecbyname.c
fn getsectiondata(
    env: &mut Environment,
    header: ConstVoidPtr,
    segment_name: ConstPtr<u8>,
    section_name: ConstPtr<u8>,
    size: MutPtr<u32>,
) -> MutPtr<u8> {
    let segment_name = env.mem.cstr_at(segment_name);
    let section_name = env.mem.cstr_at(section_name);
    let segment_name = &segment_name[..segment_name.len().min(16)];
    let section_name = &section_name[..section_name.len().min(16)];
    let Some(section) = env
        .bins
        .iter()
        .find(|image| image.text_base == header.to_bits())
        .and_then(|image| {
            image.sections.iter().find(|section| {
                section.segment_name.as_bytes() == segment_name
                    && section.name.as_bytes() == section_name
            })
        })
    else {
        return Ptr::null();
    };
    let address = section.addr;
    let section_size = section.size;
    if !size.is_null() {
        env.mem.write(size, section_size);
    }
    Ptr::from_bits(address)
}

// --- dyld API functions ---

/// The main executable's Mach-O header, also exposed by crt_externs.h.
/// https://github.com/apple-oss-distributions/Libc/blob/Libc-997.90.3/sys/crt_externs.c
fn _NSGetMachExecuteHeader(env: &mut Environment) -> ConstVoidPtr {
    Ptr::from_bits(_dyld_get_image_header(env, 0))
}

#[derive(Clone, Copy)]
struct ImageInfo {
    name: ConstPtr<u8>,
    header: u32,
    slide: u32,
}

// Host implementations have no on-disk guest binary. Describe their
// in-memory header with a __TEXT segment and an LC_ID_DYLIB install name.
// https://github.com/apple-oss-distributions/cctools/blob/main/include/mach-o/loader.h
fn host_image(env: &mut Environment, path: &str) -> ImageInfo {
    let id_size = (24 + path.len() as u32 + 1).next_multiple_of(4);
    let commands = SEGMENT_COMMAND_SIZE + id_size;
    let len = MACH_HEADER_SIZE + commands;
    let ptr: MutPtr<u8> = env.mem.alloc(len).cast();
    let header = ptr.to_bits();
    let data = env.mem.bytes_at_mut(ptr, len);
    data.fill(0);
    let fields = [
        (0, 0xfeedface), (4, 12), (8, 9), (12, 6), // ARMv7 MH_DYLIB
        (16, 2), (20, commands), (24, 0x85),
        (28, LC_SEGMENT), (32, SEGMENT_COMMAND_SIZE),
        (52, header), (56, len), (64, len), (68, 1), (72, 1),
        (84, 0xd), (88, id_size), (92, 24),
    ];
    for (offset, value) in fields {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    data[36..42].copy_from_slice(b"__TEXT");
    data[108..108 + path.len()].copy_from_slice(path.as_bytes());
    ImageInfo { name: (ptr + 108).cast_const(), header, slide: 0 }
}

// Preserve existing guest indices, then add only the host libraries that
// occur in a loaded image's resolved dependencies. Aliases share an image.
// https://github.com/apple-oss-distributions/dyld/blob/main/doc/man/man3/dyld.3
fn images(env: &mut Environment) -> &[ImageInfo] {
    if env.libc_state.mach_o.images.is_none() {
        let mut images = Vec::new();
        let mut hosts = Vec::new();
        for bin in &env.bins {
            images.push(ImageInfo {
                name: env.mem.alloc_and_write_cstr(bin.loaded_path.as_bytes()).cast_const(),
                header: bin.text_base,
                slide: bin.slide,
            });
            for dep in &bin.dynamic_libraries {
                if let Some(lib) = crate::dyld::DYLIB_LIST.iter().find(|lib| {
                    lib.path == dep.as_str() || lib.aliases.contains(&dep.as_str())
                }) {
                    if !hosts.contains(&lib.path) && !env.bins.iter().any(|b| {
                        b.loaded_path == lib.path || lib.aliases.contains(&b.loaded_path.as_str())
                    }) {
                        hosts.push(lib.path);
                    }
                }
            }
        }
        images.extend(hosts.into_iter().map(|path| host_image(env, path)));
        env.libc_state.mach_o.images = Some(images);
    }
    env.libc_state.mach_o.images.as_deref().unwrap()
}

fn _dyld_image_count(env: &mut Environment) -> u32 {
    images(env).len() as u32
}

fn _dyld_get_image_header(env: &mut Environment, index: u32) -> u32 {
    images(env).get(index as usize).map_or(0, |i| i.header)
}

fn _dyld_get_image_name(env: &mut Environment, index: u32) -> ConstPtr<u8> {
    images(env).get(index as usize).map_or(Ptr::null(), |i| i.name)
}

fn _dyld_get_image_vmaddr_slide(env: &mut Environment, index: u32) -> u32 {
    images(env).get(index as usize).map_or(0, |i| i.slide)
}

/// `void _dyld_register_func_for_add_image(void (*func)(const struct mach_header *mh, intptr_t vmaddr_slide))`
///
/// Per Apple's [dyld(3) manpage](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/dyld.3.html):
///
/// > The `_dyld_register_func_for_add_image` function registers the
/// > specified function to be called when a new image is added (a
/// > bundle or a dynamic shared library) to the program. When this
/// > function is first called, it is called once for each image that
/// > is currently part of the program.
///
/// touchHLE finishes loading every binary and dylib before guest code
/// starts executing, and we do not support dynamic image load / unload
/// at runtime, so the documented contract collapses to: "invoke the
/// callback exactly once for every already-loaded image". Each callback
/// receives the loaded mach_header pointer and that image's actual slide.
fn _dyld_register_func_for_add_image(env: &mut Environment, func: GuestFunction) {
    if func.to_ptr().is_null() {
        log!("Warning: _dyld_register_func_for_add_image(NULL) — ignored");
        return;
    }
    // The callback can itself query dyld, so release the borrow first.
    for image in images(env).to_vec() {
        let _: () = func.call_from_host(env, (image.header, image.slide));
    }
}

/// `void _dyld_register_func_for_remove_image(void (*func)(const struct mach_header *mh, intptr_t vmaddr_slide))`
///
/// Per Apple's [dyld(3) manpage](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/dyld.3.html):
///
/// > Functions registered with `_dyld_register_func_for_remove_image()`
/// > are called after any terminators in an image are run and before
/// > the image is un-memory-mapped.
///
/// touchHLE never unloads images — `dlclose` is a no-op in our runtime
/// — so the callback would never fire. We accept the registration so
/// that calling code does not treat the call as a failure, but the
/// callback is intentionally never invoked.
fn _dyld_register_func_for_remove_image(_env: &mut Environment, func: GuestFunction) {
    log_dbg!(
        "_dyld_register_func_for_remove_image({:?}): accepted; image removal never fires in touchHLE",
        func
    );
}

// MARK: - NX architecture info (mach-o/arch.h)
//
// `NXArchInfo` is the C-level descriptor used by `NXGetArchInfoFromCpuType`,
// `NXGetArchInfoFromName`, `NXGetLocalArchInfo`, and `NXGetAllArchInfos`. The
// table here mirrors Apple's `/usr/share/file/magic`-style listing — every
// CPU type / subtype pair iOS apps are likely to query (ARM family, i386,
// x86_64, ARM64, PowerPC) has an entry, and unknown subtypes fall back to
// the architecture's `ALL` row.

/// `NXByteOrder` — value reported in `NXArchInfo::byteorder`.
const NX_UNKNOWN_BYTE_ORDER: u32 = 0;
const NX_LITTLE_ENDIAN: u32 = 1;
const NX_BIG_ENDIAN: u32 = 2;

// `cpu_type_t` constants are 32-bit signed (the high bit is set for 64-bit
// variants on real hardware, e.g. `CPU_ARCH_ABI64`). Values from
// `<mach/machine.h>`.
const CPU_ARCH_ABI64: i32 = 0x0100_0000_u32 as i32;
const CPU_TYPE_ANY: i32 = -1;
const CPU_TYPE_VAX: i32 = 1;
const CPU_TYPE_MC680X0: i32 = 6;
const CPU_TYPE_X86: i32 = 7;
const CPU_TYPE_I386: i32 = CPU_TYPE_X86;
const CPU_TYPE_X86_64: i32 = CPU_TYPE_X86 | CPU_ARCH_ABI64;
const CPU_TYPE_HPPA: i32 = 11;
const CPU_TYPE_ARM: i32 = 12;
const CPU_TYPE_ARM64: i32 = CPU_TYPE_ARM | CPU_ARCH_ABI64;
const CPU_TYPE_MC88000: i32 = 13;
const CPU_TYPE_SPARC: i32 = 14;
const CPU_TYPE_POWERPC: i32 = 18;
const CPU_TYPE_POWERPC64: i32 = CPU_TYPE_POWERPC | CPU_ARCH_ABI64;

// `cpu_subtype_t` values used by the entries below. We only define the
// constants we actually reference.
const CPU_SUBTYPE_MULTIPLE: i32 = -1;
const CPU_SUBTYPE_LITTLE_ENDIAN: i32 = 0;
const CPU_SUBTYPE_BIG_ENDIAN: i32 = 1;

const CPU_SUBTYPE_X86_ALL: i32 = 3;
const CPU_SUBTYPE_X86_64_ALL: i32 = 3;
const CPU_SUBTYPE_X86_64_H: i32 = 8;
const CPU_SUBTYPE_I386_486: i32 = 4;
const CPU_SUBTYPE_I486_SX: i32 = 4 + 128;
const CPU_SUBTYPE_PENT: i32 = 5;
const CPU_SUBTYPE_PENTPRO: i32 = 22;
const CPU_SUBTYPE_PENTII_M3: i32 = 54;
const CPU_SUBTYPE_PENTII_M5: i32 = 86;

const CPU_SUBTYPE_ARM_ALL: i32 = 0;
const CPU_SUBTYPE_ARM_V4T: i32 = 5;
const CPU_SUBTYPE_ARM_V6: i32 = 6;
const CPU_SUBTYPE_ARM_V5TEJ: i32 = 7;
const CPU_SUBTYPE_ARM_XSCALE: i32 = 8;
const CPU_SUBTYPE_ARM_V7: i32 = 9;
const CPU_SUBTYPE_ARM_V7F: i32 = 10;
const CPU_SUBTYPE_ARM_V7S: i32 = 11;
const CPU_SUBTYPE_ARM_V7K: i32 = 12;
const CPU_SUBTYPE_ARM_V6M: i32 = 14;
const CPU_SUBTYPE_ARM_V7M: i32 = 15;
const CPU_SUBTYPE_ARM_V7EM: i32 = 16;
const CPU_SUBTYPE_ARM_V8: i32 = 13;

const CPU_SUBTYPE_ARM64_ALL: i32 = 0;
const CPU_SUBTYPE_ARM64_V8: i32 = 1;
const CPU_SUBTYPE_ARM64E: i32 = 2;

const CPU_SUBTYPE_POWERPC_ALL: i32 = 0;
const CPU_SUBTYPE_POWERPC_601: i32 = 1;
const CPU_SUBTYPE_POWERPC_602: i32 = 2;
const CPU_SUBTYPE_POWERPC_603: i32 = 3;
const CPU_SUBTYPE_POWERPC_603E: i32 = 4;
const CPU_SUBTYPE_POWERPC_603EV: i32 = 5;
const CPU_SUBTYPE_POWERPC_604: i32 = 6;
const CPU_SUBTYPE_POWERPC_604E: i32 = 7;
const CPU_SUBTYPE_POWERPC_750: i32 = 9;
const CPU_SUBTYPE_POWERPC_7400: i32 = 10;
const CPU_SUBTYPE_POWERPC_7450: i32 = 11;
const CPU_SUBTYPE_POWERPC_970: i32 = 100;

/// In-process layout of `NXArchInfo`. All pointer fields are 32-bit guest
/// pointers and `byteorder` is an `int` (4 bytes), so the struct is exactly
/// 20 bytes wide on 32-bit iOS.
#[repr(C, packed)]
#[derive(Copy, Clone)]
struct NXArchInfoGuest {
    name: ConstPtr<u8>,
    cputype: i32,
    cpusubtype: i32,
    byteorder: u32,
    description: ConstPtr<u8>,
}
unsafe impl SafeRead for NXArchInfoGuest {}

/// Compile-time descriptor for an `NXArchInfo` entry, prior to allocation
/// in guest memory.
struct NXArchInfoEntry {
    name: &'static str,
    cputype: i32,
    cpusubtype: i32,
    byteorder: u32,
    description: &'static str,
}

/// Table of every architecture iOS apps are likely to query.
///
/// Order matches Apple's `/usr/share/man/man3/NXGetAllArchInfos.3` listing:
/// the "ALL" / "generic" entry for an architecture must come first so that
/// `NXGetArchInfoFromCpuType(cputype, CPU_SUBTYPE_ANY)` and lookups for an
/// unknown subtype fall back to the right canonical entry.
const NX_ARCH_INFOS: &[NXArchInfoEntry] = &[
    // "Any" / hppa / m88k entries from Apple's table.
    NXArchInfoEntry {
        name: "hppa",
        cputype: CPU_TYPE_HPPA,
        cpusubtype: 0,
        byteorder: NX_BIG_ENDIAN,
        description: "HP-PA",
    },
    NXArchInfoEntry {
        name: "sparc",
        cputype: CPU_TYPE_SPARC,
        cpusubtype: 0,
        byteorder: NX_BIG_ENDIAN,
        description: "SPARC",
    },
    NXArchInfoEntry {
        name: "m68k",
        cputype: CPU_TYPE_MC680X0,
        cpusubtype: 1,
        byteorder: NX_BIG_ENDIAN,
        description: "Motorola 68K",
    },
    NXArchInfoEntry {
        name: "m88k",
        cputype: CPU_TYPE_MC88000,
        cpusubtype: 0,
        byteorder: NX_BIG_ENDIAN,
        description: "Motorola 88K",
    },
    // i386 family.
    NXArchInfoEntry {
        name: "i386",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_X86_ALL,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel 80x86",
    },
    NXArchInfoEntry {
        name: "i486",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_I386_486,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel 80486",
    },
    NXArchInfoEntry {
        name: "i486SX",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_I486_SX,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel 80486SX",
    },
    NXArchInfoEntry {
        name: "pentium",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_PENT,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel Pentium",
    },
    NXArchInfoEntry {
        name: "pentpro",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_PENTPRO,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel Pentium Pro",
    },
    NXArchInfoEntry {
        name: "pentIIm3",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_PENTII_M3,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel Pentium II (Model 3)",
    },
    NXArchInfoEntry {
        name: "pentIIm5",
        cputype: CPU_TYPE_I386,
        cpusubtype: CPU_SUBTYPE_PENTII_M5,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel Pentium II (Model 5)",
    },
    // x86_64 family.
    NXArchInfoEntry {
        name: "x86_64",
        cputype: CPU_TYPE_X86_64,
        cpusubtype: CPU_SUBTYPE_X86_64_ALL,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel x86-64",
    },
    NXArchInfoEntry {
        name: "x86_64h",
        cputype: CPU_TYPE_X86_64,
        cpusubtype: CPU_SUBTYPE_X86_64_H,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Intel x86-64h Haswell",
    },
    // PowerPC family (kept for old binaries / tools that still query it).
    NXArchInfoEntry {
        name: "ppc",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_ALL,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC",
    },
    NXArchInfoEntry {
        name: "ppc601",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_601,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 601",
    },
    NXArchInfoEntry {
        name: "ppc602",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_602,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 602",
    },
    NXArchInfoEntry {
        name: "ppc603",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_603,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 603",
    },
    NXArchInfoEntry {
        name: "ppc603e",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_603E,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 603e",
    },
    NXArchInfoEntry {
        name: "ppc603ev",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_603EV,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 603ev",
    },
    NXArchInfoEntry {
        name: "ppc604",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_604,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 604",
    },
    NXArchInfoEntry {
        name: "ppc604e",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_604E,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 604e",
    },
    NXArchInfoEntry {
        name: "ppc750",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_750,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 750",
    },
    NXArchInfoEntry {
        name: "ppc7400",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_7400,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 7400",
    },
    NXArchInfoEntry {
        name: "ppc7450",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_7450,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 7450",
    },
    NXArchInfoEntry {
        name: "ppc970",
        cputype: CPU_TYPE_POWERPC,
        cpusubtype: CPU_SUBTYPE_POWERPC_970,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 970",
    },
    NXArchInfoEntry {
        name: "ppc64",
        cputype: CPU_TYPE_POWERPC64,
        cpusubtype: CPU_SUBTYPE_POWERPC_ALL,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 64-bit",
    },
    NXArchInfoEntry {
        name: "ppc970-64",
        cputype: CPU_TYPE_POWERPC64,
        cpusubtype: CPU_SUBTYPE_POWERPC_970,
        byteorder: NX_BIG_ENDIAN,
        description: "PowerPC 970 64-bit",
    },
    // ARM family — the one touchHLE actually emulates.
    NXArchInfoEntry {
        name: "arm",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_ALL,
        byteorder: NX_LITTLE_ENDIAN,
        description: "ARM",
    },
    NXArchInfoEntry {
        name: "armv4t",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V4T,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v4t",
    },
    NXArchInfoEntry {
        name: "armv5",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V5TEJ,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v5",
    },
    NXArchInfoEntry {
        name: "xscale",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_XSCALE,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm xscale",
    },
    NXArchInfoEntry {
        name: "armv6",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V6,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v6",
    },
    NXArchInfoEntry {
        name: "armv6m",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V6M,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v6m",
    },
    NXArchInfoEntry {
        name: "armv7",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V7,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v7",
    },
    NXArchInfoEntry {
        name: "armv7f",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V7F,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v7f",
    },
    NXArchInfoEntry {
        name: "armv7s",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V7S,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v7s",
    },
    NXArchInfoEntry {
        name: "armv7k",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V7K,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v7k",
    },
    NXArchInfoEntry {
        name: "armv7m",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V7M,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v7m",
    },
    NXArchInfoEntry {
        name: "armv7em",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V7EM,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v7em",
    },
    NXArchInfoEntry {
        name: "armv8",
        cputype: CPU_TYPE_ARM,
        cpusubtype: CPU_SUBTYPE_ARM_V8,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm v8",
    },
    NXArchInfoEntry {
        name: "arm64",
        cputype: CPU_TYPE_ARM64,
        cpusubtype: CPU_SUBTYPE_ARM64_ALL,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm64",
    },
    NXArchInfoEntry {
        name: "arm64v8",
        cputype: CPU_TYPE_ARM64,
        cpusubtype: CPU_SUBTYPE_ARM64_V8,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm64 v8",
    },
    NXArchInfoEntry {
        name: "arm64e",
        cputype: CPU_TYPE_ARM64,
        cpusubtype: CPU_SUBTYPE_ARM64E,
        byteorder: NX_LITTLE_ENDIAN,
        description: "arm64e",
    },
    // VAX / Little / Big / Multiple stand-ins from the Darwin sources.
    NXArchInfoEntry {
        name: "vax",
        cputype: CPU_TYPE_VAX,
        cpusubtype: 0,
        byteorder: NX_LITTLE_ENDIAN,
        description: "VAX",
    },
    NXArchInfoEntry {
        name: "little",
        cputype: CPU_TYPE_ANY,
        cpusubtype: CPU_SUBTYPE_LITTLE_ENDIAN,
        byteorder: NX_LITTLE_ENDIAN,
        description: "Little Endian",
    },
    NXArchInfoEntry {
        name: "big",
        cputype: CPU_TYPE_ANY,
        cpusubtype: CPU_SUBTYPE_BIG_ENDIAN,
        byteorder: NX_BIG_ENDIAN,
        description: "Big Endian",
    },
    NXArchInfoEntry {
        name: "any",
        cputype: CPU_TYPE_ANY,
        cpusubtype: CPU_SUBTYPE_MULTIPLE,
        byteorder: NX_UNKNOWN_BYTE_ORDER,
        description: "Architecture Independent",
    },
];

#[derive(Default)]
pub struct State {
    images: Option<Vec<ImageInfo>>,
    /// Cache of `(cputype, cpusubtype)` → guest pointer to an `NXArchInfoGuest`.
    ///
    /// Each entry is allocated lazily and lives for the duration of the
    /// process so callers can safely hold onto the returned `const`
    /// pointers (and string pointers reachable through them) indefinitely,
    /// matching Apple's contract that `NXGetArchInfoFromCpuType` returns a
    /// static, never-freed pointer.
    arch_infos: HashMap<(i32, i32), MutPtr<NXArchInfoGuest>>,
    /// Cache of C-string allocations for `name` / `description`. Keyed by
    /// the `&'static str` itself so a string shared between entries is only
    /// allocated in guest memory once.
    arch_strings: HashMap<&'static str, ConstPtr<u8>>,
    /// Guest pointer to the `NULL`-terminated array returned by
    /// `NXGetAllArchInfos`. Built on first use.
    arch_info_list: Option<ConstPtr<NXArchInfoGuest>>,
}

/// Allocates a guest copy of `s` and caches the pointer in [`State::arch_strings`].
fn intern_string(env: &mut Environment, s: &'static str) -> ConstPtr<u8> {
    if let Some(&cached) = env.libc_state.mach_o.arch_strings.get(s) {
        return cached;
    }
    let bytes = s.as_bytes();
    let len = bytes.len() as GuestUSize + 1;
    let ptr: MutPtr<u8> = env.mem.alloc(len).cast();
    let dst = env.mem.bytes_at_mut(ptr, len);
    dst[..bytes.len()].copy_from_slice(bytes);
    dst[bytes.len()] = 0;
    let const_ptr = ptr.cast_const();
    env.libc_state.mach_o.arch_strings.insert(s, const_ptr);
    const_ptr
}

/// Allocates a guest copy of the [`NXArchInfoEntry`] at `idx` (and caches it
/// in [`State::arch_infos`]). The returned pointer never changes for the
/// lifetime of the process.
fn intern_arch_info(
    env: &mut Environment,
    entry: &'static NXArchInfoEntry,
) -> MutPtr<NXArchInfoGuest> {
    let key = (entry.cputype, entry.cpusubtype);
    if let Some(&cached) = env.libc_state.mach_o.arch_infos.get(&key) {
        return cached;
    }
    let name = intern_string(env, entry.name);
    let description = intern_string(env, entry.description);
    let info = NXArchInfoGuest {
        name,
        cputype: entry.cputype,
        cpusubtype: entry.cpusubtype,
        byteorder: entry.byteorder,
        description,
    };
    let ptr: MutPtr<NXArchInfoGuest> = env.mem.alloc_and_write(info);
    env.libc_state.mach_o.arch_infos.insert(key, ptr);
    ptr
}

/// Picks the best [`NXArchInfoEntry`] for `(cputype, cpusubtype)`. A perfect
/// match wins; otherwise we fall back to the architecture's "ALL" entry, and
/// finally to `None` if the `cputype` itself is unknown.
fn find_arch_entry(cputype: i32, cpusubtype: i32) -> Option<&'static NXArchInfoEntry> {
    // Apple masks off the CPU_SUBTYPE_MASK feature bits (high byte) before
    // matching; mirror that so e.g. `CPU_SUBTYPE_ARM_V7 | CPU_SUBTYPE_LIB64`
    // still resolves to armv7.
    const CPU_SUBTYPE_MASK: i32 = 0x00ff_ffff;
    let masked_sub = cpusubtype & CPU_SUBTYPE_MASK;
    let mut all_for_cputype: Option<&'static NXArchInfoEntry> = None;
    for entry in NX_ARCH_INFOS {
        if entry.cputype != cputype {
            continue;
        }
        if entry.cpusubtype == masked_sub {
            return Some(entry);
        }
        // First "ALL" entry encountered for the architecture wins.
        if all_for_cputype.is_none()
            && (entry.cpusubtype == 0 // ARM_ALL / PPC_ALL / ARM64_ALL
                || entry.cpusubtype == CPU_SUBTYPE_X86_ALL)
        {
            all_for_cputype = Some(entry);
        }
    }
    all_for_cputype
}

/// `const NXArchInfo *NXGetArchInfoFromCpuType(cpu_type_t cputype, cpu_subtype_t cpusubtype);`
///
/// Returns a stable pointer to an `NXArchInfo` describing the given CPU.
/// `cpusubtype == CPU_SUBTYPE_MULTIPLE (-1)` requests the architecture's
/// "ALL" entry; unknown subtypes also fall back to that entry, which mirrors
/// Apple's behaviour. Unknown `cputype` returns `NULL`.
fn NXGetArchInfoFromCpuType(
    env: &mut Environment,
    cputype: i32,
    cpusubtype: i32,
) -> ConstPtr<NXArchInfoGuest> {
    let Some(entry) = find_arch_entry(cputype, cpusubtype) else {
        log!(
            "NXGetArchInfoFromCpuType: no entry for cputype={:#x} cpusubtype={:#x}, returning NULL",
            cputype,
            cpusubtype
        );
        return Ptr::null();
    };
    intern_arch_info(env, entry).cast_const()
}

/// `const NXArchInfo *NXGetArchInfoFromName(const char *name);`
fn NXGetArchInfoFromName(env: &mut Environment, name: ConstPtr<u8>) -> ConstPtr<NXArchInfoGuest> {
    if name.is_null() {
        return Ptr::null();
    }
    let mut best: Option<&'static NXArchInfoEntry> = None;
    for entry in NX_ARCH_INFOS {
        let candidate = intern_string(env, entry.name);
        // Compare in guest memory so that subtle encoding differences (NULs,
        // etc.) match `strcmp` semantics rather than Rust string equality.
        if strcmp(env, name, candidate) == 0 {
            best = Some(entry);
            break;
        }
    }
    match best {
        Some(entry) => intern_arch_info(env, entry).cast_const(),
        None => Ptr::null(),
    }
}

/// `const NXArchInfo *NXGetLocalArchInfo(void);`
///
/// touchHLE emulates an ARMv7 CPU, so we return the `armv7` entry.
fn NXGetLocalArchInfo(env: &mut Environment) -> ConstPtr<NXArchInfoGuest> {
    NXGetArchInfoFromCpuType(env, CPU_TYPE_ARM, CPU_SUBTYPE_ARM_V7)
}

/// `const NXArchInfo *NXGetAllArchInfos(void);`
///
/// Returns a pointer to a contiguous, NULL-terminated array of all known
/// architectures. The array is built on first use and never freed (matching
/// Apple's contract).
fn NXGetAllArchInfos(env: &mut Environment) -> ConstPtr<NXArchInfoGuest> {
    if let Some(cached) = env.libc_state.mach_o.arch_info_list {
        return cached;
    }
    // Allocate room for every entry plus a final all-zero terminator.
    let count = NX_ARCH_INFOS.len() as GuestUSize;
    let stride = std::mem::size_of::<NXArchInfoGuest>() as GuestUSize;
    let total = stride.checked_mul(count + 1).unwrap();
    let base: MutPtr<NXArchInfoGuest> = env.mem.alloc(total).cast();
    for (i, entry) in NX_ARCH_INFOS.iter().enumerate() {
        let name = intern_string(env, entry.name);
        let description = intern_string(env, entry.description);
        let info = NXArchInfoGuest {
            name,
            cputype: entry.cputype,
            cpusubtype: entry.cpusubtype,
            byteorder: entry.byteorder,
            description,
        };
        env.mem.write(base + (i as GuestUSize), info);
    }
    // NULL terminator: all-zero entry signals end of list, matching what
    // `cctools` ships in `/usr/lib/libmacho.dylib`.
    let terminator = NXArchInfoGuest {
        name: Ptr::null(),
        cputype: 0,
        cpusubtype: 0,
        byteorder: NX_UNKNOWN_BYTE_ORDER,
        description: Ptr::null(),
    };
    env.mem.write(base + count, terminator);
    let const_ptr = base.cast_const();
    env.libc_state.mach_o.arch_info_list = Some(const_ptr);
    const_ptr
}

// =========================================================================
// MARK: - getsectbynamefromheader / getsectdatafromheader
// =========================================================================

const LC_SEGMENT: u32 = 0x1;
const MACH_HEADER_SIZE: u32 = 28;
const SEGMENT_COMMAND_SIZE: u32 = 56;
const SECTION_SIZE: u32 = 68;

fn fixed_name_matches(env: &Environment, ptr: MutPtr<u8>, wanted: &[u8]) -> bool {
    if wanted.len() > 16 {
        return false;
    }
    let bytes = env.mem.bytes_at(ptr.cast_const(), 16);
    &bytes[..wanted.len()] == wanted && bytes[wanted.len()..].iter().all(|&b| b == 0)
}

fn read_u32(env: &Environment, addr: u32) -> u32 {
    let ptr: ConstPtr<u32> = Ptr::from_bits(addr);
    env.mem.read(ptr)
}

/// https://github.com/apple-oss-distributions/cctools/blob/main/libmacho/getsecbyname.c
fn getsegmentdata(
    env: &mut Environment,
    header: ConstVoidPtr,
    name: ConstPtr<u8>,
    size_out: MutPtr<u32>,
) -> MutPtr<u8> {
    if name.is_null() {
        return Ptr::null();
    }
    let Some(image) = env.bins.iter().find(|image| image.text_base == header.to_bits()) else {
        return Ptr::null();
    };
    let slide = image.slide;
    let name = env.mem.cstr_at(name);
    let wanted = &name[..name.len().min(16)];
    let addr = header.to_bits();
    let mut cursor = addr + MACH_HEADER_SIZE;
    let end = cursor.saturating_add(read_u32(env, addr + 20));
    for _ in 0..read_u32(env, addr + 16) {
        if end.saturating_sub(cursor) < 8 {
            break;
        }
        let cmd = read_u32(env, cursor);
        let cmdsize = read_u32(env, cursor + 4);
        if cmdsize < 8 || cmdsize > end - cursor {
            break;
        }
        if cmd == LC_SEGMENT && cmdsize >= SEGMENT_COMMAND_SIZE {
            let segment_name = Ptr::from_bits(cursor + 8);
            if fixed_name_matches(env, segment_name, wanted) {
                let address = read_u32(env, cursor + 24).wrapping_add(slide);
                let size = read_u32(env, cursor + 28);
                if !size_out.is_null() {
                    env.mem.write(size_out, size);
                }
                return Ptr::from_bits(address);
            }
        }
        cursor += cmdsize;
    }
    Ptr::null()
}

/// Scan the requested Mach-O layout, including 64-bit images inspected by
/// 32-bit callers. Keep file addresses wide until the guest ABI boundary.
/// https://github.com/apple-oss-distributions/cctools/blob/main/libmacho/getsecbyname.c
fn find_section(
    env: &Environment,
    header: ConstVoidPtr,
    segname: &[u8],
    sectname: &[u8],
    wide: bool,
) -> Option<(MutPtr<u8>, u64, u64)> {
    let (header_size, segment_cmd, segment_size, section_size) = if wide {
        (32, 0x19, 72, 80)
    } else {
        (MACH_HEADER_SIZE, LC_SEGMENT, SEGMENT_COMMAND_SIZE, SECTION_SIZE)
    };
    let base = header.to_bits();
    let mut cursor = base.checked_add(header_size)?;
    let end = cursor.checked_add(read_u32(env, base + 20))?;
    let field = |addr| {
        let low = u64::from(read_u32(env, addr));
        if wide {
            low | (u64::from(read_u32(env, addr + 4)) << 32)
        } else {
            low
        }
    };
    for _ in 0..read_u32(env, base + 16) {
        if end - cursor < 8 {
            return None;
        }
        let cmdsize = read_u32(env, cursor + 4);
        if cmdsize < 8 || cmdsize > end - cursor {
            return None;
        }
        if read_u32(env, cursor) == segment_cmd {
            if cmdsize < segment_size {
                return None;
            }
            let count = read_u32(env, cursor + segment_size - 8);
            if count > (cmdsize - segment_size) / section_size {
                return None;
            }
            let mut section = cursor + segment_size;
            for _ in 0..count {
                let name: MutPtr<u8> = Ptr::from_bits(section);
                if fixed_name_matches(env, name, sectname)
                    && fixed_name_matches(env, name + 16, segname)
                {
                    let size_offset = if wide { 40 } else { 36 };
                    return Some((name, field(section + 32), field(section + size_offset)));
                }
                section += section_size;
            }
        }
        cursor += cmdsize;
    }
    None
}

/// `const struct section *getsectbynamefromheader(const struct mach_header *,
///     const char *segname, const char *sectname)`
fn getsectbynamefromheader(
    env: &mut Environment,
    header: ConstVoidPtr,
    segname: ConstPtr<u8>,
    sectname: ConstPtr<u8>,
) -> MutVoidPtr {
    if header.is_null() || segname.is_null() || sectname.is_null() {
        return MutVoidPtr::null();
    }
    let seg = env.mem.cstr_at(segname).to_vec();
    let sect = env.mem.cstr_at(sectname).to_vec();
    match find_section(env, header, &seg, &sect, false) {
        Some((ptr, _, _)) => ptr.cast(),
        None => MutVoidPtr::null(),
    }
}

/// `char *getsectdatafromheader(const struct mach_header *, const char *segname,
///     const char *sectname, uint32_t *size)`
fn getsectdatafromheader(
    env: &mut Environment,
    header: ConstVoidPtr,
    segname: ConstPtr<u8>,
    sectname: ConstPtr<u8>,
    size_out: MutPtr<u32>,
) -> MutVoidPtr {
    let (data, size) = section_data(env, header, segname, sectname, false);
    if !size_out.is_null() {
        env.mem.write(size_out, size as u32);
    }
    data
}

fn getsectdatafromheader_64(
    env: &mut Environment,
    header: ConstVoidPtr,
    segname: ConstPtr<u8>,
    sectname: ConstPtr<u8>,
    size_out: MutPtr<u64>,
) -> MutVoidPtr {
    let (data, size) = section_data(env, header, segname, sectname, true);
    if !size_out.is_null() {
        env.mem.write(size_out, size);
    }
    data
}

fn section_data(
    env: &Environment,
    header: ConstVoidPtr,
    segname: ConstPtr<u8>,
    sectname: ConstPtr<u8>,
    wide: bool,
) -> (MutVoidPtr, u64) {
    if header.is_null() || segname.is_null() || sectname.is_null() {
        return (MutVoidPtr::null(), 0);
    }
    let seg = env.mem.cstr_at(segname);
    let sect = env.mem.cstr_at(sectname);
    match find_section(env, header, seg, sect, wide) {
        Some((_, addr, size)) => (MutVoidPtr::from_bits(addr as u32), size),
        None => (MutVoidPtr::null(), 0),
    }
}

/// `int NSVersionOfLinkTimeLibrary(const char *libraryName)` — version of
/// the SDK library the app was linked against. HyperHLE resolves frameworks
/// dynamically and does not record per-library link versions; 0 means
/// "unknown", which makes callers fall back to their baseline behaviour.
/// <https://developer.apple.com/documentation/system/1418187-nsversionoflinktimelibrary>
fn NSVersionOfLinkTimeLibrary(_env: &mut Environment, _library_name: ConstPtr<u8>) -> i32 {
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(get_end()),
    export_c_func!(get_etext()),
    export_c_func!(getsectiondata(_, _, _, _)),
    export_c_func!(getsegmentdata(_, _, _)),
    export_c_func!(host_info(_, _, _, _)),
    export_c_func!(_NSGetMachExecuteHeader()),
    export_c_func!(getsectbynamefromheader(_, _, _)),
    export_c_func!(getsectdatafromheader_64(_, _, _, _)),
    export_c_func!(getsectdatafromheader(_, _, _, _)),
    export_c_func!(_dyld_image_count()),
    export_c_func!(_dyld_get_image_header(_)),
    export_c_func!(_dyld_get_image_name(_)),
    export_c_func!(_dyld_get_image_vmaddr_slide(_)),
    export_c_func!(NSVersionOfLinkTimeLibrary(_)),
    export_c_func!(_dyld_register_func_for_add_image(_)),
    export_c_func!(_dyld_register_func_for_remove_image(_)),
    export_c_func!(NXGetArchInfoFromCpuType(_, _)),
    export_c_func!(NXGetArchInfoFromName(_)),
    export_c_func!(NXGetLocalArchInfo()),
    export_c_func!(NXGetAllArchInfos()),
];

#[cfg(test)]
mod image_tests {
    use super::*;

    #[test]
    fn host_image_has_a_readable_install_name_and_bounded_commands() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let mut env = Environment::new_without_app(options, icon).unwrap();
        let path = "/usr/lib/libSystem.B.dylib";
        let image = host_image(&mut env, path);
        assert_eq!(env.mem.cstr_at(image.name), path.as_bytes());
        assert_eq!(read_u32(&env, image.header), 0xfeedface);
        let end = image.header + MACH_HEADER_SIZE + read_u32(&env, image.header + 20);
        let id = image.header + MACH_HEADER_SIZE + SEGMENT_COMMAND_SIZE;
        assert_eq!(read_u32(&env, id), 0xd);
        assert_eq!(id + read_u32(&env, id + 4), end);
        assert_eq!(id + read_u32(&env, id + 8), image.name.to_bits());
        let count = _dyld_image_count(&mut env);
        assert!(_dyld_get_image_name(&mut env, count).is_null());
        assert_eq!(_dyld_get_image_header(&mut env, count), 0);
    }
}
