/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Our implementations of various things that Apple's libSystem would provide.
//!
//! On other platforms these are part of the "libc", so let's call it that.
//!
//! Useful resources:
//!
//! - Apple's [iOS Manual Pages](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/) (contains what would be `man` pages if iOS had a command line)

use crate::mem::MutPtr;

pub mod aio;
pub mod arpa;
pub mod asl;
pub mod blocks;
pub mod clocale;
pub mod codesign;
pub mod crypto;
pub mod ctype;
pub mod cxxabi;
pub mod dirent;
pub mod dispatch;
pub mod dispatch_source;
pub mod dlfcn;
pub mod dns_sd;
pub mod errno;
pub mod execinfo;
pub mod ftw;
pub mod fnmatch;
mod generic_char;
pub mod glob;
pub mod globals;
pub mod hashtable;
pub mod ifaddrs;
pub mod keymgr;
pub mod libkern;
pub(crate) mod linux_arm;
pub mod mach;
pub mod mach_o;
pub mod malloc;
pub mod math;
pub mod mmap;
pub mod net;
pub mod netdb;
pub mod notify;
pub mod posix_io;
pub mod pthread;
pub mod pwd;
pub mod regex;
pub mod resolv;
pub mod sched;
pub mod semaphore;
pub mod setjmp;
pub mod signal;
pub mod ssp;
pub mod stdio;
pub mod stdlib;
pub mod string;
pub mod sys;
pub(crate) mod system_components;
pub mod sysctl;
pub mod syslog;
pub mod time;
pub mod tlv;
pub mod unistd;
pub mod utime;
pub mod uuid;
pub mod wchar;

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    path: "/usr/lib/libSystem.B.dylib",
    aliases: &[
        "/usr/lib/libSystem.dylib",
        // Darwin's split libSystem install names. These components already
        // have guest exports in the consolidated libc table below. Aliases
        // avoid duplicating symbols or trying to load a host Mach-O image.
        "/usr/lib/system/libcompiler_rt.dylib",
        "/usr/lib/system/libcopyfile.dylib",
        "/usr/lib/system/libdispatch.dylib",
        "/usr/lib/system/libdyld.dylib",
        "/usr/lib/system/libkeymgr.dylib",
        "/usr/lib/system/libmacho.dylib",
        "/usr/lib/system/libnotify.dylib",
        "/usr/lib/system/libsystem_blocks.dylib",
        "/usr/lib/system/libsystem_c.dylib",
        "/usr/lib/system/libsystem_dnssd.dylib",
        "/usr/lib/system/libsystem_info.dylib",
        "/usr/lib/system/libsystem_kernel.dylib",
        "/usr/lib/system/libsystem_m.dylib",
        "/usr/lib/system/libsystem_notify.dylib",
        "/usr/lib/system/libunwind.dylib",
        // Many iOS apps (especially Unity/Mono-based) attempt to dlopen libc
        // under various names. On Darwin, libc is part of libSystem — these
        // aliases let dlopen succeed instead of returning NULL.
        "/usr/lib/libc.dylib",
        "libc.dylib",
        "libc.so",
        "libc.bundle",
        "./libc.dylib",
        "./libc.so",
        "./libc.bundle",
        "libc",
    ],
    class_exports: &[dispatch::CLASSES],
    constant_exports: &[
        ctype::CONSTANTS,
        dispatch::CONSTANTS,
        globals::CONSTANTS,
        netdb::CONSTANTS,
        stdio::CONSTANTS,
        mach::init::CONSTANTS,
        math::CONSTANTS,
        signal::CONSTANTS,
        ssp::CONSTANTS,
    ],
    function_exports: &[
        aio::FUNCTIONS,
        arpa::inet::FUNCTIONS,
        asl::FUNCTIONS,
        blocks::FUNCTIONS,
        clocale::FUNCTIONS,
        codesign::FUNCTIONS,
        ctype::FUNCTIONS,
        cxxabi::FUNCTIONS,
        crypto::FUNCTIONS,
        dirent::FUNCTIONS,
        dispatch::FUNCTIONS,
        dlfcn::FUNCTIONS,
        dns_sd::FUNCTIONS,
        errno::FUNCTIONS,
        execinfo::FUNCTIONS,
        ftw::FUNCTIONS,
        fnmatch::FUNCTIONS,
        glob::FUNCTIONS,
        hashtable::FUNCTIONS,
        ifaddrs::FUNCTIONS,
        keymgr::FUNCTIONS,
        libkern::os_atomic::FUNCTIONS,
        libkern::os_cache_control::FUNCTIONS,
        mach::arm::task::FUNCTIONS,
        mach::arm::thread_act::FUNCTIONS,
        mach::error::FUNCTIONS,
        mach::exception::FUNCTIONS,
        libkern::task::FUNCTIONS,
        mach::host::FUNCTIONS,
        mach::init::FUNCTIONS,
        mach::mach_port::FUNCTIONS,
        mach::message::FUNCTIONS,
        mach::semaphore::FUNCTIONS,
        mach::thread_info::FUNCTIONS,
        mach::time::FUNCTIONS,
        mach::vm_map::FUNCTIONS,
        mach_o::FUNCTIONS,
        malloc::FUNCTIONS,
        math::FUNCTIONS,
        mmap::FUNCTIONS,
        net::if_::FUNCTIONS,
        netdb::FUNCTIONS,
        notify::FUNCTIONS,
        posix_io::FUNCTIONS,
        posix_io::copyfile::FUNCTIONS,
        posix_io::stat::FUNCTIONS,
        posix_io::statvfs::FUNCTIONS,
        pthread::cond::FUNCTIONS,
        pthread::key::FUNCTIONS,
        pthread::mutex::FUNCTIONS,
        pthread::once::FUNCTIONS,
        pthread::rwlock::FUNCTIONS,
        pthread::thread::FUNCTIONS,
        pwd::FUNCTIONS,
        regex::FUNCTIONS,
        resolv::FUNCTIONS,
        sched::FUNCTIONS,
        semaphore::FUNCTIONS,
        setjmp::FUNCTIONS,
        signal::FUNCTIONS,
        ssp::FUNCTIONS,
        stdio::FUNCTIONS,
        stdio::printf::FUNCTIONS,
        stdlib::FUNCTIONS,
        stdlib::qsort::FUNCTIONS,
        string::FUNCTIONS,
        sys::mount::FUNCTIONS,
        sys::ptrace::FUNCTIONS,
        sys::resource::FUNCTIONS,
        sys::timeb::FUNCTIONS,
        sys::socket::FUNCTIONS,
        sys::utsname::FUNCTIONS,
        sys::wait::FUNCTIONS,
        sys::xattr::FUNCTIONS,
        sysctl::FUNCTIONS,
        syslog::FUNCTIONS,
        time::FUNCTIONS,
        tlv::FUNCTIONS,
        unistd::FUNCTIONS,
        utime::FUNCTIONS,
        uuid::FUNCTIONS,
        wchar::FUNCTIONS,
    ],
};

/// Container for state of various child modules
#[derive(Default)]
pub struct State {
    system_components: system_components::State,
    aio: aio::State,
    cxxabi: cxxabi::State,
    dirent: dirent::State,
    dispatch: dispatch::State,
    dlfcn: dlfcn::State,
    keymgr: keymgr::State,
    linux_arm: linux_arm::State,
    malloc: malloc::State,
    math: math::State,
    netdb: netdb::State,
    pub posix_io: posix_io::State,
    pub pthread: pthread::State,
    pub semaphore: semaphore::State,
    pub socket: sys::socket::State,
    resource: sys::resource::State,
    /// Extended attributes the guest has set (see [sys::xattr]).
    pub xattr: sys::xattr::State,
    stdlib: stdlib::State,
    string: string::State,
    pub(crate) signal: signal::State,
    stdio: stdio::State,
    time: time::State,
    errno: errno::State,
    clocale: clocale::State,
    ctype: ctype::State,
    mach_o: mach_o::State,
    mach_vm: mach::vm_map::State,
    mach_ports: mach::mach_port::State,
    mach_error: mach::error::State,
    mmap: mmap::State,
    hashtable: hashtable::State,
    /// Guest copy of the program name returned by `getprogname()`.
    getprogname_buf: Option<MutPtr<u8>>,
}

impl State {
    /// Whether a guest thread waiting on KeyMgr can retry its acquisition.
    pub(crate) fn keymgr_processwide_ptr_is_unlocked(&self, key: i32) -> bool {
        self.keymgr.processwide_ptr_is_unlocked(key)
    }
}
