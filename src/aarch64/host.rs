/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Calling host code from a 64-bit guest.
//!
//! A guest import is a name, and the runtime has to turn it into an address the
//! guest can branch to. Rather than patching machine code (and unwinding that
//! when a library is unloaded), every stub is one instruction:
//!
//! ```text
//! svc #(CALL_BASE + index)
//! ```
//!
//! dynarmic stops the CPU on that `svc` and hands the immediate to
//! [super::thread::Machine], which looks the index up in [HostBridge] and calls
//! the host function with the guest's `x0`-`x7` as arguments. The result goes
//! back in `x0`. This is the same trick the 32-bit side uses for
//! `dyld_stub_binder`, generalised: there is no resolver to re-enter, no
//! writable code, and the stub table can grow while the app runs.
//!
//! The functions below are the beginning of the 64-bit libc. They exist so
//! that a simple arm64 binary can run end to end; everything else is reported
//! by name, which is what a compatibility report needs.

use super::abi;
use super::memory::{GuestAddr, GuestMem};
use super::thread::MachineError;
use crate::mem::{Mem, PAGE_SIZE};

/// SVC immediates at and above this value are host calls, not Darwin
/// syscalls. Darwin numbers are small (`exit` is 1, `write` is 4), so the top
/// half of the immediate range is free.
pub const CALL_BASE: u16 = 0x4000;

/// Base of the immediates used by stubs for imports the runtime has no
/// implementation for. They sit above [CALL_BASE] so the run loop can tell
/// "call this function" from "something is missing here".
pub const UNSUPPORTED_BASE: u16 = 0x8000;

/// One page holds this many stubs, and the immediate has room for more pages.
const STUBS_PER_PAGE: usize = PAGE_SIZE as usize / 4;

/// What a host function is.
pub type HostFn = fn(&mut HostCall<'_>) -> u64;

/// The arguments of one guest call, plus the memory they point into.
pub struct HostCall<'a> {
    pub mem: &'a mut Mem,
    /// The Objective-C metadata of the running image.
    pub objc: &'a mut super::objc::Runtime,
    /// Set by a function that resolved a message to guest code: the CPU must
    /// continue at this address with the registers as they are.
    pub jump: Option<u64>,
    /// `x0` through `x7`.
    pub args: [u64; 8],
    /// The low 64 bits of `v0` through `v7`, where the PCS passes floating
    /// point arguments. Counted separately from [Self::args], as the PCS does.
    pub v: [u64; 8],
    /// Set by a function that returns a floating point value.
    pub float_return: Option<f64>,
    /// True when [Self::float_return] is an `f32`.
    pub float_return_is_32: bool,
    /// `x8`, which holds the address a struct-returning function writes its
    /// result to.
    pub x8: u64,
    /// Text the function wants written to the host's stdout.
    pub out: Vec<u8>,
    /// Set by `exit` and `abort`.
    pub exit: Option<i32>,
}

impl<'a> HostCall<'a> {
    /// A call with `args` in `x0`-`x7` and nothing in the vector registers,
    /// for unit tests that drive a host function directly.
    #[cfg(test)]
    pub fn for_test(mem: &'a mut Mem, args: [u64; 8]) -> HostCall<'a> {
        thread_local! {
            static RUNTIME: std::cell::Cell<*mut super::objc::Runtime> =
                const { std::cell::Cell::new(std::ptr::null_mut()) };
        }
        let objc = RUNTIME.with(|cell| {
            let mut pointer = cell.get();
            if pointer.is_null() {
                let image = super::load::Image::empty_for_tests(0x4000_0000);
                let runtime =
                    Box::into_raw(Box::new(super::objc::Runtime::from_image(&image, mem)));
                cell.set(runtime);
                pointer = runtime;
            }
            // SAFETY: one test thread, one runtime, borrowed for one call.
            unsafe { &mut *pointer }
        });
        HostCall {
            mem,
            objc,
            jump: None,
            args,
            v: [0; 8],
            float_return: None,
            float_return_is_32: false,
            x8: 0,
            out: Vec::new(),
            exit: None,
        }
    }

    pub fn arg(&self, index: usize) -> u64 {
        self.args.get(index).copied().unwrap_or(0)
    }

    pub fn arg_i32(&self, index: usize) -> i32 {
        self.arg(index) as u32 as i32
    }

    /// The `index`th floating point argument, as an `f32`.
    pub fn arg_f32(&self, index: usize) -> f32 {
        f32::from_bits(self.v.get(index).copied().unwrap_or(0) as u32)
    }

    /// The `index`th floating point argument, as an `f64`.
    pub fn arg_f64(&self, index: usize) -> f64 {
        f64::from_bits(self.v.get(index).copied().unwrap_or(0))
    }

    /// Return a `float`, which goes back in `v0`.
    pub fn return_f32(&mut self, value: f32) {
        self.float_return = Some(value as f64);
        self.float_return_is_32 = true;
    }

    /// Return a `double`, which goes back in `v0`.
    pub fn return_f64(&mut self, value: f64) {
        self.float_return = Some(value);
        self.float_return_is_32 = false;
    }

    /// Read `length` bytes from guest memory. Truncated rather than refused if
    /// the range runs off the end of the addressable window, because libc
    /// callers pass sizes from untrusted places and a read of zero bytes is a
    /// better answer than a crash.
    pub fn read_bytes(&mut self, address: u64, length: usize) -> Vec<u8> {
        if length == 0 {
            return Vec::new();
        }
        let length = length.min(u32::MAX as usize);
        match GuestMem::new(self.mem).read_bytes(address, length as u32) {
            Ok(bytes) => bytes.to_vec(),
            Err(_) => Vec::new(),
        }
    }

    /// Write to guest memory, reporting failure instead of panicking.
    pub fn write_bytes(&mut self, address: u64, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        GuestMem::new(self.mem).write_bytes(address, bytes).is_ok()
    }

    /// A NUL-terminated C string, lossily decoded. An unreadable pointer
    /// yields an empty string, which keeps a broken caller from taking down
    /// the emulator.
    pub fn cstring(&mut self, address: u64) -> String {
        GuestMem::new(self.mem)
            .cstr_at_utf8_lossy(address)
            .unwrap_or_default()
    }

    pub fn cstring_length(&mut self, address: u64) -> usize {
        GuestMem::new(self.mem)
            .cstr_at(address)
            .map(|bytes| bytes.len())
            .unwrap_or(0)
    }

    pub fn print(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }
}

/// A table of host functions, by the name the guest imports them under.
///
/// Pointers are guest addresses, so a function that returns a `void *` returns
/// the address the guest can use.
const TABLE: &[(&str, HostFn)] = &[
    ("_malloc", host_malloc),
    ("_calloc", host_calloc),
    ("_free", super::libc::free),
    ("_memcpy", host_memcpy),
    ("_memmove", host_memmove),
    ("_memset", host_memset),
    ("_strlen", host_strlen),
    ("_strcmp", host_strcmp),
    ("_strncmp", host_strncmp),
    ("_strcpy", host_strcpy),
    ("_puts", host_puts),
    ("_printf", super::format::printf),
    ("_fprintf", super::format::fprintf),
    ("_sprintf", super::format::sprintf),
    ("_snprintf", super::format::snprintf),
    ("_vsnprintf", super::format::vsnprintf),
    ("_fopen", super::files::fopen),
    ("_fclose", super::files::fclose),
    ("_fread", super::files::fread),
    ("_fwrite", super::files::fwrite),
    ("_fgets", super::files::fgets),
    ("_fgetc", super::files::fgetc),
    ("_getc", super::files::fgetc),
    ("_fputc", super::files::fputc),
    ("_fseek", super::files::fseek),
    ("_ftell", super::files::ftell),
    ("_fflush", super::files::fflush),
    ("_feof", super::files::feof),
    ("_remove", super::files::remove),
    ("_unlink", super::files::remove),
    ("_rename", super::files::rename),
    ("_mkdir", super::files::mkdir),
    ("_access", super::files::access),
    ("_stat", super::files::stat),
    ("_ferror", super::files::ferror),
    ("_getcwd", super::files::getcwd),
    ("_close", super::files::close),
    ("_fcntl", super::files::fcntl),
    ("_opendir", super::files::opendir),
    ("_readdir", super::files::readdir),
    ("_closedir", super::files::closedir),
    ("_write", host_write),
    ("_exit", host_exit),
    ("_abort", host_abort),
    ("_arc4random", host_arc4random),
    ("_arc4random_buf", host_arc4random_buf),
    ("_getpid", host_getpid),
    ("___error", host_errno_cell),
    ("_mach_absolute_time", host_mach_absolute_time),
    ("_mach_continuous_time", host_mach_absolute_time),
    ("_mach_timebase_info", host_mach_timebase_info),
    ("_getenv", host_getenv),
    ("_bzero", host_bzero),
    ("_memcmp", host_memcmp),
    ("_strncpy", host_strncpy),
    ("_strchr", host_strchr),
    ("_strcat", host_strcat),
    ("_sysctl", host_sysctl),
];

/// Turns symbol names into stub addresses, and stub indices back into
/// functions.
pub struct HostBridge {
    /// The page of `svc` instructions.
    page: GuestAddr,
    /// Slots handed out so far, in assignment order. The index into this
    /// vector plus [CALL_BASE] is the SVC immediate.
    slots: Vec<(&'static str, HostFn)>,
    /// Set when a host function called `exit` or `abort`.
    exit: Option<i32>,
    /// Set when a host function sent the CPU somewhere else, e.g. the method
    /// a message resolved to.
    redirect: Option<u64>,
    /// Names of imports that no host function implements, in the order their
    /// reporting stubs were handed out.
    unsupported: Vec<String>,
    /// The page those stubs live on, allocated when the first one is needed.
    unsupported_page: Option<GuestAddr>,
    /// A floating point value a host function returned, and whether it is an
    /// `f32`. The run loop moves it into `v0`.
    float_return: Option<(f64, bool)>,
}

impl HostBridge {
    /// Reserve the stub page. Must be called before the guest runs, and before
    /// dyld binds anything.
    pub fn new(mem: &mut Mem) -> Result<HostBridge, MachineError> {
        let page = GuestMem::new(mem).alloc(PAGE_SIZE);
        if page == 0 {
            // The stub page is the first thing the runtime asks for, so a
            // failure here means the guest heap is already unusable. Name the
            // size and print the map: "out of guest memory" with no number
            // and no map is unactionable.
            for (base, size) in mem.free_ranges().iter().take(8) {
                log_dbg!("  free range {base:#x}..{:#x}", u64::from(*base) + u64::from(*size));
            }
            return Err(MachineError::AllocationFailed {
                size: u64::from(PAGE_SIZE),
            });
        }
        Ok(HostBridge {
            page,
            slots: Vec::new(),
            exit: None,
            redirect: None,
            unsupported: Vec::new(),
            unsupported_page: None,
            float_return: None,
        })
    }

    /// The name of the function behind an SVC immediate, and how to call it.
    pub fn entry(&self, index: usize) -> Option<(&'static str, HostFn)> {
        self.slots.get(index).copied()
    }

    /// The stub address for `name`, writing the `svc` the first time it is
    /// asked for. Returns `None` if the runtime does not implement `name`.
    ///
    /// The stub is written lazily, when a name is first bound, so an app with
    /// thousands of imports costs one page and one write per import it
    /// actually uses.
    pub fn stub_for(&mut self, mem: &mut Mem, name: &str) -> Option<GuestAddr> {
        let (known, function) = *TABLE
            .iter()
            .chain(super::objc::HOST_FUNCTIONS.iter())
            .chain(super::libc::FUNCTIONS.iter())
            .chain(super::libc::FLOAT_FUNCTIONS.iter())
            .chain(super::cxx::FUNCTIONS.iter())
            .chain(super::pthread::FUNCTIONS.iter())
            .chain(super::net::FUNCTIONS.iter())
            .chain(super::frameworks::FUNCTIONS.iter())
            .chain(super::frameworks::GRAPHICS_FUNCTIONS.iter())
            .find(|(known, _)| *known == name)?;
        if let Some(index) = self
            .slots
            .iter()
            .position(|(existing, _)| *existing == known)
        {
            return Some(self.stub_address(index));
        }
        let index = self.slots.len();
        if index >= STUBS_PER_PAGE {
            // Deliberately a hard limit: the immediate field decides how many
            // stubs can exist, and quietly reusing an index would call the
            // wrong function.
            log!(
                "64-bit host stub table is full ({STUBS_PER_PAGE} entries); {} stays unbound",
                known
            );
            return None;
        }
        self.slots.push((known, function));
        let address = self.stub_address(index);
        let instruction = abi::svc_imm16(CALL_BASE + index as u16);
        let bytes = instruction.to_le_bytes();
        if !GuestMem::new(mem).write_bytes(address, &bytes).is_ok() {
            self.slots.pop();
            return None;
        }
        Some(address)
    }

    fn stub_address(&self, index: usize) -> GuestAddr {
        self.page + (index * 4) as u64
    }
}

impl HostBridge {
    /// Call the function behind an SVC immediate with the guest's arguments,
    /// leaving the return value in `x0`. `None` means the immediate does not
    /// name a stub this bridge handed out.
    pub fn invoke(
        &mut self,
        mem: &mut Mem,
        objc: &mut super::objc::Runtime,
        index: usize,
        args: [u64; 8],
        v: [u64; 8],
        x8: u64,
    ) -> Option<u64> {
        let (_, function) = self.entry(index)?;
        let mut call = HostCall {
            mem,
            objc,
            jump: None,
            args,
            v,
            float_return: None,
            float_return_is_32: false,
            x8,
            out: Vec::new(),
            exit: None,
        };
        let value = function(&mut call);
        if !call.out.is_empty() {
            print!("{}", String::from_utf8_lossy(&call.out));
        }
        if call.exit.is_some() {
            self.exit = call.exit;
        }
        if call.jump.is_some() {
            self.redirect = call.jump;
        }
        if let Some(value) = call.float_return {
            self.float_return = Some((value, call.float_return_is_32));
        }
        Some(value)
    }

    /// Where a message send sent the CPU, taken at most once.
    pub fn take_redirect(&mut self) -> Option<u64> {
        self.redirect.take()
    }

    /// A floating point return value, and whether it is an `f32`, taken at
    /// most once.
    pub fn take_float_return(&mut self) -> Option<(f64, bool)> {
        self.float_return.take()
    }

    /// The exit status a host function asked for, taken at most once.
    pub fn take_exit(&mut self) -> Option<i32> {
        self.exit.take()
    }

    /// A stub for an import the runtime has no implementation for.
    ///
    /// The stub raises an SVC above [UNSUPPORTED_BASE]; the run loop turns
    /// that into a log line naming the import and a zero return value. An app
    /// that calls a function we lack therefore keeps running and says which
    /// function it was, instead of jumping to zero and faulting.
    pub fn reporting_stub(&mut self, mem: &mut Mem, name: &str) -> GuestAddr {
        let index = self.unsupported.len();
        if index >= (u16::MAX - UNSUPPORTED_BASE) as usize {
            log!(
                "64-bit unsupported-import table is full; {} stays unbound",
                name
            );
            return 0;
        }
        let page = match self.unsupported_page {
            Some(page) => page,
            None => {
                let page = GuestMem::new(mem).alloc(PAGE_SIZE);
                if page == 0 {
                    return 0;
                }
                self.unsupported_page = Some(page);
                page
            }
        };
        self.unsupported.push(name.to_owned());
        let address = page + (index * 4) as u64;
        let instruction = super::abi::svc_imm16(UNSUPPORTED_BASE + index as u16);
        let mut guest_mem = GuestMem::new(mem);
        if guest_mem.write::<u32>(address, instruction).is_err() {
            return 0;
        }
        address
    }

    /// The import behind an unsupported-import immediate.
    pub fn unsupported_name(&self, immediate: u16) -> Option<&str> {
        let index = immediate.checked_sub(UNSUPPORTED_BASE)? as usize;
        self.unsupported.get(index).map(|name| name.as_str())
    }
}

impl super::dyld::Resolver for HostBridge {
    fn resolve(&mut self, mem: &mut Mem, name: &str) -> Option<GuestAddr> {
        self.stub_for(mem, name)
    }

    fn unsupported_stub(&mut self, mem: &mut Mem, name: &str) -> GuestAddr {
        HostBridge::reporting_stub(self, mem, name)
    }
}

/// Resolves imports against the host stubs *and* the Objective-C runtime.
///
/// Class symbols are not functions: `_OBJC_CLASS_$_NSObject` is the address
/// the guest stores in `isa` fields and passes to `objc_msgSend`. A stub in
/// that slot would be a function pointer where a class object belongs, which
/// is precisely how a lazy language front end ends up jumping into nothing.
pub struct Binding<'a> {
    /// The function stubs the image's imports are bound to.
    pub bridge: &'a mut HostBridge,
    /// The runtime whose classes those symbols name.
    pub objc: &'a mut super::objc::Runtime,
}

impl super::dyld::Resolver for Binding<'_> {
    fn resolve(&mut self, mem: &mut Mem, name: &str) -> Option<GuestAddr> {
        if let Some(class_name) = name.strip_prefix("_OBJC_CLASS_$_") {
            return Some(self.class_binding(mem, class_name));
        }
        if name == "___CFConstantStringClassReference" {
            return Some(self.objc.constant_string_class(mem));
        }
        if let Some(class_name) = name.strip_prefix("_OBJC_METACLASS_$_") {
            let class = self.class_binding(mem, class_name);
            return Some(self.objc.metaclass_of(class));
        }
        self.bridge.stub_for(mem, name)
    }

    fn unsupported_stub(&mut self, mem: &mut Mem, name: &str) -> GuestAddr {
        HostBridge::reporting_stub(self.bridge, mem, name)
    }

    fn placeholder(&mut self, mem: &mut Mem) -> GuestAddr {
        HostBridge::placeholder(self.bridge, mem)
    }
}

impl Binding<'_> {
    /// The class structure for `name`, defining a host class for it if the
    /// image does not define one. System classes the app uses (`NSObject`,
    /// `NSString`, ...) arrive this way: the guest needs a real class object
    /// to message, and the methods it sends come back through the stub table.
    fn class_binding(&mut self, mem: &mut Mem, name: &str) -> GuestAddr {
        if let Some(address) = self.objc.class_named(name) {
            return address;
        }
        // String literals are class references too: `@"text"` is a
        // `__CFConstantString` whose `isa` names this class, and a plain host
        // class without the string methods would answer nothing.
        if name == "NSConstantString" || name == "__NSCFConstantString" {
            return self.objc.constant_string_class(mem);
        }
        let superclass = self.objc.class_named("NSObject").unwrap_or(0);
        self.objc.define_host_class(mem, name, superclass)
    }
}

/// Where `errno` lives.
///
/// Every call to `__error` must return the same cell: callers do `*__error()
/// = 0` before a call and read it back afterwards, and a fresh cell each time
/// would silently lose the error.
fn errno_cell(mem: &mut Mem) -> u64 {
    thread_local! {
        static CELL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    CELL.with(|cell| {
        let mut address = cell.get();
        if address == 0 {
            address = GuestMem::new(mem).alloc(16);
            cell.set(address);
        }
        address
    })
}

fn host_errno_cell(call: &mut HostCall<'_>) -> u64 {
    errno_cell(call.mem)
}

/// Record an error for the guest to read back through `__error`.
pub fn set_errno(call: &mut HostCall<'_>, value: i32) {
    let address = errno_cell(call.mem);
    let _ = GuestMem::new(call.mem).write(address, value);
}

/// Nanoseconds since the first call, which is what `mach_absolute_time`
/// measures (the epoch is meaningless to callers, only differences are).
fn host_mach_absolute_time(_call: &mut HostCall<'_>) -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_nanos() as u64
}

/// Reports a 1:1 timebase, so that converting `mach_absolute_time` units to
/// nanoseconds is the identity, as it already is on Apple silicon.
fn host_mach_timebase_info(call: &mut HostCall<'_>) -> u64 {
    let info = call.arg(0);
    if info != 0 {
        call.write_bytes(info, &1u32.to_le_bytes());
        call.write_bytes(info + 4, &1u32.to_le_bytes());
    }
    0
}

/// The environment the guest sees. A real app mostly wants a writable
/// `HOME`/`TMPDIR` and to be told nothing is set otherwise.
fn host_getenv(call: &mut HostCall<'_>) -> u64 {
    const VARIABLES: &[(&str, &str)] = &[
        ("HOME", "/tmp"),
        ("TMPDIR", "/tmp"),
        ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
    ];
    let name = call.cstring(call.arg(0));
    let Some((_, value)) = VARIABLES.iter().find(|(key, _)| *key == name) else {
        return 0;
    };
    let bytes = value.as_bytes();
    let address = GuestMem::new(call.mem).alloc(bytes.len() as u32 + 1);
    let _ = GuestMem::new(call.mem).write_bytes(address, bytes);
    address
}

fn host_bzero(call: &mut HostCall<'_>) -> u64 {
    let address = call.arg(0);
    let length = call.arg(1).min(u32::MAX as u64) as u32;
    let _ = GuestMem::new(call.mem).fill(address, 0, length);
    0
}

/// `ctlname` numbers the emulator answers, from `<sys/sysctl.h>`.
mod sysctl_name {
    pub const CTL_KERN: i32 = 1;
    pub const CTL_HW: i32 = 6;
    pub const KERN_OSTYPE: i32 = 1;
    pub const KERN_OSRELEASE: i32 = 2;
    pub const KERN_OSREV: i32 = 3;
    pub const KERN_VERSION: i32 = 4;
    pub const HW_MACHINE: i32 = 1;
    pub const HW_MODEL: i32 = 2;
    pub const HW_NCPU: i32 = 3;
    pub const HW_PAGESIZE: i32 = 7;
    pub const HW_CPU_FREQ: i32 = 15;
    pub const HW_MEMSIZE: i32 = 24;
    pub const HW_AVAILCPU: i32 = 25;
}

/// `int sysctl(int *name, u_int namelen, void *oldp, size_t *oldlenp,
/// void *newp, size_t newlen)`
///
/// Only the read-only identifiers every app asks about are answered. A query
/// for anything else fails with `ENOENT`, which is what Darwin does for an
/// unknown MIB, and is far more useful to the guest than a zeroed buffer.
fn host_sysctl(call: &mut HostCall<'_>) -> u64 {
    use sysctl_name::*;
    const ENOENT: u64 = 2;
    const ENOMEM: u64 = 12;

    let name_pointer = call.arg(0);
    let name_length = call.arg(1).min(8) as usize;
    let old_pointer = call.arg(2);
    let old_length_pointer = call.arg(3);

    if old_length_pointer == 0 {
        return u64::MAX;
    }
    let Ok(old_length) = GuestMem::new(call.mem).read::<u64>(old_length_pointer) else {
        return u64::MAX;
    };
    if name_length == 0 {
        return ENOENT;
    }
    let mut mib = Vec::with_capacity(name_length);
    for index in 0..name_length {
        let bytes = call.read_bytes(name_pointer + index as u64 * 4, 4);
        let Ok(word) = <[u8; 4]>::try_from(bytes.as_slice()) else {
            return u64::MAX;
        };
        mib.push(i32::from_le_bytes(word));
    }

    let two_gib: u64 = 2 * 1024 * 1024 * 1024;
    let answer: Option<Vec<u8>> = match (mib[0], mib.get(1).copied().unwrap_or(0)) {
        (CTL_KERN, KERN_OSTYPE) => Some(b"Darwin\0".to_vec()),
        (CTL_KERN, KERN_OSRELEASE) => Some(b"19.6.0\0".to_vec()),
        (CTL_KERN, KERN_OSREV) => Some(4903u32.to_le_bytes().to_vec()),
        (CTL_KERN, KERN_VERSION) => {
            Some(b"Darwin Kernel Version 19.6.0: root:xnu-6153.141.1~2/RELEASE_ARM64\0".to_vec())
        }
        (CTL_HW, HW_MACHINE) => Some(b"iPhone9,1\0".to_vec()),
        (CTL_HW, HW_MODEL) => Some(b"iPhone9,1\0".to_vec()),
        (CTL_HW, HW_NCPU) | (CTL_HW, HW_AVAILCPU) => Some(2u32.to_le_bytes().to_vec()),
        (CTL_HW, HW_PAGESIZE) => Some(4096u32.to_le_bytes().to_vec()),
        (CTL_HW, HW_CPU_FREQ) => Some(1_800_000_000u64.to_le_bytes().to_vec()),
        (CTL_HW, HW_MEMSIZE) => Some(two_gib.to_le_bytes().to_vec()),
        _ => None,
    };

    let Some(answer) = answer else {
        return ENOENT;
    };
    let needed = answer.len() as u64;
    if old_pointer == 0 {
        let _ = GuestMem::new(call.mem).write::<u64>(old_length_pointer, needed);
        return 0;
    }
    if old_length < needed {
        // Darwin reports the size it wanted and leaves the buffer alone.
        let _ = GuestMem::new(call.mem).write::<u64>(old_length_pointer, needed);
        return ENOMEM;
    }
    if !call.write_bytes(old_pointer, &answer) {
        return u64::MAX;
    }
    let _ = GuestMem::new(call.mem).write::<u64>(old_length_pointer, needed);
    0
}

fn host_memcmp(call: &mut HostCall<'_>) -> u64 {
    let left = call.arg(0);
    let right = call.arg(1);
    let length = call.arg(2).min(1 << 24) as usize;
    let a = call.read_bytes(left, length);
    let b = call.read_bytes(right, length);
    for (x, y) in a.iter().zip(b.iter()) {
        if x != y {
            return (*x as i64 - *y as i64) as u64;
        }
    }
    (a.len() as i64 - b.len() as i64) as u64
}

fn host_strncpy(call: &mut HostCall<'_>) -> u64 {
    let dest = call.arg(0);
    let src = call.arg(1);
    let limit = call.arg(2).min(u32::MAX as u64) as usize;
    let mut bytes = call.cstring(src).into_bytes();
    if bytes.len() >= limit {
        bytes.truncate(limit);
    } else {
        bytes.resize(limit, 0);
    }
    call.write_bytes(dest, &bytes);
    dest
}

fn host_strchr(call: &mut HostCall<'_>) -> u64 {
    let string = call.arg(0);
    let needle = call.arg(1) as u8;
    let length = call.cstring_length(string) + 1;
    let bytes = call.read_bytes(string, length);
    match bytes.iter().position(|byte| *byte == needle) {
        Some(index) => string + index as u64,
        None => 0,
    }
}

fn host_strcat(call: &mut HostCall<'_>) -> u64 {
    let dest = call.arg(0);
    let src = call.arg(1);
    let offset = call.cstring_length(dest) as u64;
    let bytes = call.cstring(src).into_bytes();
    call.write_bytes(dest + offset, &bytes);
    dest
}

/// `malloc(size)` for callers inside the runtime that already know the size.
pub fn malloc(call: &mut HostCall<'_>, size: u64) -> u64 {
    let size = size.min(u32::MAX as u64).max(1);
    let address = GuestMem::new(call.mem).alloc(size as u32);
    if address != 0 {
        super::libc::record_allocation(address, size);
    }
    address
}

/// `free(pointer)` for callers inside the runtime.
pub fn free(call: &mut HostCall<'_>, address: u64) {
    if address != 0 {
        super::libc::forget_allocation(address);
        let _ = GuestMem::new(call.mem).free(address);
    }
}

fn host_malloc(call: &mut HostCall<'_>) -> u64 {
    malloc(call, call.arg(0))
}

fn host_calloc(call: &mut HostCall<'_>) -> u64 {
    let count = call.arg(0).min(u32::MAX as u64 / 2) as u32;
    let size = call.arg(1).min(u32::MAX as u64 / 2) as u32;
    let total = count.saturating_mul(size);
    let address = GuestMem::new(call.mem).alloc(total.max(1));
    if address != 0 {
        let _ = GuestMem::new(call.mem).fill(address, 0, total);
        super::libc::record_allocation(address, total.max(1) as u64);
    }
    address
}

fn host_free(call: &mut HostCall<'_>) -> u64 {
    free(call, call.arg(0));
    0
}

fn host_memcpy(call: &mut HostCall<'_>) -> u64 {
    let dest = call.arg(0);
    let src = call.arg(1);
    let count = call.arg(2).min(u32::MAX as u64) as u32;
    let _ = GuestMem::new(call.mem).copy(dest, src, count);
    dest
}

fn host_memmove(call: &mut HostCall<'_>) -> u64 {
    let dest = call.arg(0);
    let src = call.arg(1);
    let count = call.arg(2).min(u32::MAX as u64) as u32;
    let _ = GuestMem::new(call.mem).memmove(dest, src, count);
    dest
}

fn host_memset(call: &mut HostCall<'_>) -> u64 {
    let dest = call.arg(0);
    let value = call.arg(1) as u8;
    let count = call.arg(2).min(u32::MAX as u64) as u32;
    let _ = GuestMem::new(call.mem).fill(dest, value, count);
    dest
}

fn host_strlen(call: &mut HostCall<'_>) -> u64 {
    call.cstring_length(call.arg(0)) as u64
}

fn host_strcmp(call: &mut HostCall<'_>) -> u64 {
    let lhs = call.cstring(call.arg(0));
    let rhs = call.cstring(call.arg(1));
    compare(lhs.as_bytes(), rhs.as_bytes()) as i64 as u64
}

fn host_strncmp(call: &mut HostCall<'_>) -> u64 {
    let lhs = call.cstring(call.arg(0));
    let rhs = call.cstring(call.arg(1));
    let count = call.arg(2) as usize;
    let lhs: Vec<u8> = lhs.bytes().take(count).collect();
    let rhs: Vec<u8> = rhs.bytes().take(count).collect();
    compare(&lhs, &rhs) as i64 as u64
}

fn compare(lhs: &[u8], rhs: &[u8]) -> i32 {
    match lhs.cmp(rhs) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn host_strcpy(call: &mut HostCall<'_>) -> u64 {
    let dest = call.arg(0);
    let src = call.arg(1);
    let bytes = call.read_bytes(src, u32::MAX as usize);
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let mut copy = bytes[..end].to_vec();
    copy.push(0);
    call.write_bytes(dest, &copy);
    dest
}

fn host_puts(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    call.print(&text);
    call.print("\n");
    1
}

fn host_write(call: &mut HostCall<'_>) -> u64 {
    let _fd = call.arg_i32(0);
    let address = call.arg(1);
    let count = call.arg(2).min(u32::MAX as u64) as usize;
    let bytes = call.read_bytes(address, count);
    call.out.extend_from_slice(&bytes);
    bytes.len() as u64
}

fn host_exit(call: &mut HostCall<'_>) -> u64 {
    call.exit = Some(call.arg_i32(0));
    0
}

fn host_abort(call: &mut HostCall<'_>) -> u64 {
    abort_now(call)
}

/// `abort()`, for callers inside the runtime.
pub fn abort_now(call: &mut HostCall<'_>) -> u64 {
    call.exit = Some(134);
    0
}

fn host_arc4random(call: &mut HostCall<'_>) -> u64 {
    let mut state = 0x2545_f491_4f6c_dd1du64 ^ call.arg(0) ^ 0x9e37_79b9_7f4a_7c15u64;
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    state & 0xffff_ffff
}

fn host_arc4random_buf(call: &mut HostCall<'_>) -> u64 {
    let address = call.arg(0);
    let count = call.arg(1).min(4096) as usize;
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut bytes = Vec::with_capacity(count);
    for _ in 0..count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.push(state as u8);
    }
    call.write_bytes(address, &bytes);
    0
}

fn host_getpid(_call: &mut HostCall<'_>) -> u64 {
    1
}

/// A function that did its job and has nothing to report.
///
/// The emulator runs one guest thread, so a mutex or a condition variable that
/// is never contended behaves exactly like one that is: taking it always
/// succeeds and releasing it is a no-op. Returning success rather than an
/// error matters, because the common libc code checks these return values.
fn host_no_error(_call: &mut HostCall<'_>) -> u64 {
    0
}

fn host_zero(_call: &mut HostCall<'_>) -> u64 {
    0
}

fn host_one(_call: &mut HostCall<'_>) -> u64 {
    1
}

/// `usleep(useconds_t)`, capped so a wild argument cannot stall a run.
fn host_usleep(call: &mut HostCall<'_>) -> u64 {
    let microseconds = call.arg(0).min(1_000_000);
    std::thread::sleep(std::time::Duration::from_micros(microseconds));
    0
}

/// `sleep(unsigned int)`, capped for the same reason as [host_usleep].
fn host_sleep(call: &mut HostCall<'_>) -> u64 {
    let seconds = call.arg(0).min(1);
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The call needs a `Runtime`, but none of the functions under test
        /// reads it, so one instance is enough for the whole module.
        static RUNTIME: std::cell::RefCell<super::super::objc::Runtime> =
            std::cell::RefCell::new(super::super::objc::Runtime::default());
    }

    fn call_with<'a>(mem: &'a mut Mem, args: [u64; 8]) -> HostCall<'a> {
        let objc = RUNTIME.with(|runtime| {
            // SAFETY: the reference is used for the duration of one call and
            // the cell is not borrowed elsewhere inside the tests.
            unsafe { &mut *(runtime.as_ptr()) }
        });
        HostCall {
            mem,
            objc,
            jump: None,
            args,
            v: [0; 8],
            float_return: None,
            float_return_is_32: false,
            out: Vec::new(),
            exit: None,
            x8: 0,
        }
    }

    #[test]
    fn a_stub_is_one_svc_instruction() {
        let mut mem = Mem::new();
        let mut bridge = HostBridge::new(&mut mem).unwrap();
        let address = bridge.stub_for(&mut mem, "_memcpy").unwrap();
        assert_eq!(
            GuestMem::new(&mut mem).read::<u32>(address).unwrap(),
            abi::svc_imm16(CALL_BASE)
        );
        assert_eq!(bridge.entry(0).unwrap().0, "_memcpy");
        assert_eq!(bridge.stub_for(&mut mem, "_not_implemented"), None);
    }

    #[test]
    fn stubs_are_handed_out_once() {
        let mut mem = Mem::new();
        let mut bridge = HostBridge::new(&mut mem).unwrap();
        let first = bridge.stub_for(&mut mem, "_free").unwrap();
        let again = bridge.stub_for(&mut mem, "_free").unwrap();
        assert_eq!(first, again);
        assert_eq!(bridge.entry(0).unwrap().0, "_free");
        assert!(bridge.entry(1).is_none());
    }

    #[test]
    fn memset_and_strlen_work_on_guest_memory() {
        let mut mem = Mem::new();
        let buffer = GuestMem::new(&mut mem).alloc(32);
        let mut call = call_with(&mut mem, [buffer, b'a' as u64, 4, 0, 0, 0, 0, 0]);
        assert_eq!(host_memset(&mut call), buffer);
        let mut call = call_with(&mut mem, [buffer, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(host_strlen(&mut call), 4);
    }

    #[test]
    fn printf_formats_integers_and_strings() {
        let mut mem = Mem::new();
        let format = GuestMem::new(&mut mem).alloc(32);
        GuestMem::new(&mut mem)
            .write_bytes(format, b"%s=%d\0")
            .unwrap();
        let text = GuestMem::new(&mut mem).alloc(16);
        GuestMem::new(&mut mem)
            .write_bytes(text, b"answer\0")
            .unwrap();
        let mut call = call_with(&mut mem, [format, text, 42, 0, 0, 0, 0, 0]);
        crate::aarch64::format::printf(&mut call);
        assert_eq!(call.out, b"answer=42");
    }

    #[test]
    fn exit_sets_the_status() {
        let mut mem = Mem::new();
        let mut call = call_with(&mut mem, [3, 0, 0, 0, 0, 0, 0, 0]);
        host_exit(&mut call);
        assert_eq!(call.exit, Some(3));
    }
}
