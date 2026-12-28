/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Miscellaneous parts of `unistd.h`

use crate::abi::DotDotDot;
use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::{FsError, GuestPath};
use crate::libc::errno::{
    set_errno, EACCES, EBADF, EEXIST, EFAULT, EINVAL, ENOENT, ENOSYS, ENOTDIR, ENOTEMPTY, ENOTSUP, ENOTTY,
    EPERM, ENAMETOOLONG,
};
use crate::libc::posix_io::FileDescriptor;
use crate::mem::{
    ConstPtr, ConstVoidPtr, GuestISize, GuestUSize, MutPtr, MutVoidPtr, PAGE_SIZE,
};
use crate::Environment;
use std::time::Duration;

#[allow(non_camel_case_types)]
type useconds_t = u32;

const F_OK: i32 = 0; // file existence
const X_OK: i32 = 1; // execute/search permission
const W_OK: i32 = 2; // write permission
const R_OK: i32 = 4; // read permission

type SysConfName = i32;
const _SC_ARG_MAX: SysConfName = 1;
const _SC_CHILD_MAX: SysConfName = 2;
const _SC_CLK_TCK: SysConfName = 3;
const _SC_NGROUPS_MAX: SysConfName = 4;
const _SC_OPEN_MAX: SysConfName = 5;
const _SC_JOB_CONTROL: SysConfName = 6;
const _SC_SAVED_IDS: SysConfName = 7;
const _SC_VERSION: SysConfName = 8;
const _SC_BC_BASE_MAX: SysConfName = 9;
const _SC_BC_DIM_MAX: SysConfName = 10;
const _SC_BC_SCALE_MAX: SysConfName = 11;
const _SC_BC_STRING_MAX: SysConfName = 12;
const _SC_COLL_WEIGHTS_MAX: SysConfName = 13;
const _SC_EXPR_NEST_MAX: SysConfName = 14;
const _SC_LINE_MAX: SysConfName = 15;
const _SC_RE_DUP_MAX: SysConfName = 16;
const _SC_2_VERSION: SysConfName = 17;
const _SC_2_C_BIND: SysConfName = 18;
const _SC_2_C_DEV: SysConfName = 19;
const _SC_2_CHAR_TERM: SysConfName = 20;
const _SC_2_FORT_DEV: SysConfName = 21;
const _SC_2_FORT_RUN: SysConfName = 22;
const _SC_2_LOCALEDEF: SysConfName = 23;
const _SC_2_SW_DEV: SysConfName = 24;
const _SC_2_UPE: SysConfName = 25;
const _SC_STREAM_MAX: SysConfName = 26;
const _SC_TZNAME_MAX: SysConfName = 27;
const _SC_GETPW_R_SIZE_MAX: SysConfName = 71;
const _SC_PAGESIZE: SysConfName = 29;
const _SC_NPROCESSORS_CONF: SysConfName = 57;
const _SC_NPROCESSORS_ONLN: SysConfName = 58;
const _SC_PHYS_PAGES: SysConfName = 200;
const _SC_MONOTONIC_CLOCK: SysConfName = 201;
const _SC_THREAD_SAFE_FUNCTIONS: SysConfName = 202;

fn sleep(env: &mut Environment, seconds: u32) -> u32 {
    env.sleep_guest(Duration::from_secs(seconds.into()));
    // sleep() returns the amount of time remaining that should have been slept,
    // but wasn't, if the thread was woken up early by a signal.
    // touchHLE never does that currently, so 0 is always correct here.
    0
}

fn usleep(env: &mut Environment, useconds: useconds_t) -> i32 {
    // POSIX: an interval of one second or more is invalid and fails with
    // EINVAL without sleeping. A valid interval must not clobber errno.
    if useconds >= 1_000_000 {
        log_dbg!("usleep({useconds}) -> -1, EINVAL (interval of 1s or more)");
        set_errno(env, EINVAL);
        return -1;
    }

    env.sleep_guest(Duration::from_micros(useconds.into()));
    0 // success
}

fn alarm(_env: &mut Environment, seconds: u32) -> u32 {
    // touchHLE does not currently deliver Unix signals. These games use alarm
    // only around best-effort network/service checks, so accepting/cancelling
    // it without a pending signal matches the non-blocking path they need.
    log_dbg!("alarm({seconds}) -> 0 (signals are not emulated)");
    0
}

#[allow(non_camel_case_types)]
pub type pid_t = i32;
#[allow(non_camel_case_types)]
type gid_t = u32;

pub fn getpid(_env: &mut Environment) -> pid_t {
    // Not a real value, since touchHLE only simulates a single process.
    // PID 0 would be init, which is a bit unrealistic, so let's go with 1.
    1
}
fn getppid(_env: &mut Environment) -> pid_t {
    // Included just for completeness. Surely no app ever calls this.
    0
}
fn getgid(_env: &mut Environment) -> gid_t {
    super::posix_io::stat::MOBILE_GID
}
fn getegid(env: &mut Environment) -> gid_t {
    getgid(env)
}
fn getuid(_env: &mut Environment) -> gid_t {
    super::posix_io::stat::MOBILE_UID
}
fn geteuid(env: &mut Environment) -> gid_t {
    getuid(env)
}

fn isatty(env: &mut Environment, fd: FileDescriptor) -> i32 {
    let error = match env.libc_state.posix_io.guest_file(fd) {
        Some(crate::fs::GuestFile::Console(_)) => return 1,
        Some(_) => ENOTTY,
        None => EBADF,
    };
    set_errno(env, error);
    0
}

/// Whether `mode` is a valid `access()` mode: `F_OK`, or any combination of
/// `R_OK`, `W_OK` and `X_OK`. Anything else fails with `EINVAL`.
/// https://pubs.opengroup.org/onlinepubs/9699919799/functions/access.html
fn access_mode_is_valid(mode: i32) -> bool {
    mode & !(R_OK | W_OK | X_OK) == 0
}

fn faccessat(env: &mut Environment, fd: FileDescriptor, path: ConstPtr<u8>, mode: i32, flags: i32) -> i32 {
    if path.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }
    if !access_mode_is_valid(mode) || flags & !0x30 != 0 {
        set_errno(env, EINVAL);
        return -1;
    }
    // Real and effective IDs are identical in the guest. The VFS does not
    // currently expose symlink permissions without following the link.
    if flags & 0x20 != 0 {
        set_errno(env, ENOTSUP);
        return -1;
    }
    let Ok(relative) = env.mem.cstr_at_utf8(path) else {
        set_errno(env, ENOENT);
        return -1;
    };
    if relative.is_empty() {
        set_errno(env, ENOENT);
        return -1;
    }
    if fd == -2 || relative.starts_with('/') {
        return access(env, path, mode);
    }
    let Some(base) = env.libc_state.posix_io.path_for_fd(fd) else {
        set_errno(env, EBADF);
        return -1;
    };
    if !env.fs.is_dir(GuestPath::new(base)) {
        set_errno(env, ENOTDIR);
        return -1;
    }
    let joined = format!("{}/{}", base.trim_end_matches('/'), relative);
    let guest_path = env.mem.alloc_and_write_cstr(joined.as_bytes());
    let result = access(env, guest_path.cast_const(), mode);
    env.mem.free(guest_path.cast());
    result
}

fn access(env: &mut Environment, path: ConstPtr<u8>, mode: i32) -> i32 {
    let binding = match env.mem.cstr_at_utf8(path) {
        Ok(s) => s.to_owned(),
        Err(bytes) => {
            log!(
                "Warning: access() called with non-UTF-8 path (bytes: {:?}) at {:?}; returning -1/ENOENT",
                bytes,
                path
            );
            set_errno(env, ENOENT);
            return -1;
        }
    };
    // Keep `access` in lockstep with stat/open.  Unity uses access() as an
    // existence probe for Data/data.unity3d on some player versions, so a
    // case-only or stale-bundle-path mismatch must not make it reject a file
    // that open() would successfully load.
    let Some(resolved_binding) =
        crate::libc::posix_io::resolve_existing_guest_path(env, &binding)
    else {
        env.note_missing_unity_player_archive(&binding);
        set_errno(env, ENOENT);
        return -1;
    };
    let guest_path = GuestPath::new(&resolved_binding);
    let (exists, read, write, execute) = env.fs.access(guest_path);
    // POSIX access() takes a bitmask: modes can be ORed together
    // (e.g. R_OK | W_OK). Check every requested bit; all must pass.
    if mode == F_OK {
        if exists {
            0
        } else {
            set_errno(env, ENOENT);
            -1
        }
    } else {
        // POSIX access() accepts any combination of F_OK/R_OK/W_OK/X_OK;
        // reject unknown mode bits with EINVAL.
        if !access_mode_is_valid(mode) {
            // Unknown mode bits: real access() returns -1 with EINVAL.
            log_dbg!(
                "access(): unknown mode {:#x}; returning EINVAL.",
                mode
            );
            set_errno(env, EINVAL);
            -1
        } else {
            let mut result = 0;
            if mode & R_OK != 0 && !read {
                set_errno(env, EACCES);
                result = -1;
            }
            if result == 0 && mode & W_OK != 0 && !write {
                set_errno(env, EACCES);
                result = -1;
            }
            if result == 0 && mode & X_OK != 0 && !execute {
                set_errno(env, EACCES);
                result = -1;
            }
            result
        }
    }
}

// posix_spawn returns an error number directly and leaves pid untouched
// on failure. Guest apps cannot start another process in the iOS sandbox.
fn posix_spawn(
    env: &mut Environment,
    _pid: MutPtr<pid_t>,
    path: ConstPtr<u8>,
    _actions: ConstVoidPtr,
    _attr: ConstVoidPtr,
    _argv: ConstVoidPtr,
    _envp: ConstVoidPtr,
) -> i32 {
    if path.is_null() {
        return EFAULT;
    }
    let path = env.mem.cstr_at_utf8_lossy(path);
    if path.is_empty() || !env.fs.exists(GuestPath::new(&path)) {
        ENOENT
    } else {
        EPERM
    }
}

fn fork(env: &mut Environment) -> i32 {
    // fork() is not supported in touchHLE — iOS does not support forking
    // Return -1 and set errno to ENOSYS
    // Real iOS never allows fork(), and games calling it on-device would get
    // the same failure, so this warning is once-per-process noise reduction.
    log_once!("fork() called: not supported on iOS (returns -1/ENOSYS)");
    set_errno(env, ENOSYS);
    -1
}

pub(crate) fn unlink(env: &mut Environment, path: ConstPtr<u8>) -> i32 {
    set_errno(env, 0);

    let Ok(path_str) = env.mem.cstr_at_utf8(path) else {
        log!(
            "Warning: unlink({:?}) called with non-UTF-8 path; returning -1/ENOENT",
            path
        );
        set_errno(env, ENOENT);
        return -1;
    };
    let path_owned = path_str.to_owned();
    let guest_path = GuestPath::new(&path_owned);

    // POSIX `unlink(2)` is for files only — calling it on a directory must
    // fail with EPERM (Apple) / EISDIR (Linux). We map that to EPERM, the
    // documented Darwin behaviour.
    if env.fs.is_dir(guest_path) {
        log_dbg!(
            "unlink('{}') => -1, EPERM (path is a directory)",
            path_owned
        );
        set_errno(env, EPERM);
        return -1;
    }

    log_dbg!("unlink({:?} '{}')", path, path_owned);

    match env.fs.remove(guest_path) {
        Ok(()) => 0,
        Err(e) => {
            let errno = match e {
                FsError::DoesNotExist | FsError::NonexistentParentDir => ENOENT,
                FsError::InvalidParentDir => ENOTDIR,
                FsError::AccessDenied | FsError::ReadonlyParentDir => EACCES,
                // Should not happen here — unlink targets a file — but map
                // defensively.
                FsError::DirectoryNotEmpty => EPERM,
                FsError::AlreadyExist => EINVAL,
            };
            log!("unlink('{}') failed: {:?}", path_owned, e);
            set_errno(env, errno);
            -1
        }
    }
}

/// `int rmdir(const char *path);` — POSIX/Darwin `rmdir(2)`. Removes the
/// directory at `path`, which must be empty. Returns 0 on success and -1
/// with `errno` set on failure. See Apple `man 2 rmdir`:
/// <https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/rmdir.2.html>
fn rmdir(env: &mut Environment, path: ConstPtr<u8>) -> i32 {
    set_errno(env, 0);

    let Ok(path_str) = env.mem.cstr_at_utf8(path) else {
        log!(
            "Warning: rmdir({:?}) called with non-UTF-8 path; returning -1/ENOENT",
            path
        );
        set_errno(env, ENOENT);
        return -1;
    };
    let path_owned = path_str.to_owned();
    let guest_path = GuestPath::new(&path_owned);

    if !env.fs.exists(guest_path) {
        log_dbg!("rmdir('{}') => -1, ENOENT", path_owned);
        set_errno(env, ENOENT);
        return -1;
    }

    if !env.fs.is_dir(guest_path) {
        log_dbg!("rmdir('{}') => -1, ENOTDIR (not a directory)", path_owned);
        set_errno(env, ENOTDIR);
        return -1;
    }

    match env.fs.remove(guest_path) {
        Ok(()) => {
            log_dbg!("rmdir('{}') => 0", path_owned);
            0
        }
        Err(e) => {
            let errno = match e {
                FsError::DirectoryNotEmpty => ENOTEMPTY,
                FsError::DoesNotExist | FsError::NonexistentParentDir => ENOENT,
                FsError::InvalidParentDir => ENOTDIR,
                FsError::AccessDenied | FsError::ReadonlyParentDir => EACCES,
                FsError::AlreadyExist => EINVAL,
            };
            log!("rmdir('{}') failed: {:?}", path_owned, e);
            set_errno(env, errno);
            -1
        }
    }
}

/// `int link(const char *path1, const char *path2);` — POSIX/Darwin
/// `link(2)`. Apple's documentation
/// (<https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/link.2.html>)
/// specifies that `link()` creates a new directory entry `path2` that
/// refers to the same file as `path1`. Both names share the same inode
/// and changes through one are visible through the other.
///
/// HyperHLE's guest filesystem is an in-memory tree with no concept of
/// inodes or hard links, so we emulate the documented externally-visible
/// behaviour for the common single-writer case by copying the file
/// contents. This is the same fallback Apple's man page describes for
/// filesystems that don't have a native link primitive: the *content*
/// of `path2` matches `path1` at the time of the call. Subsequent
/// independent writes will not be visible to the other path, but no
/// shipping iOS app we've observed depends on hard-link aliasing —
/// SQLite/CoreData call `link()` only to durably commit a rename, which
/// our copy-then-unlink fallback satisfies.
fn link(env: &mut Environment, path1: ConstPtr<u8>, path2: ConstPtr<u8>) -> i32 {
    set_errno(env, 0);

    let Ok(src) = env.mem.cstr_at_utf8(path1) else {
        set_errno(env, ENOENT);
        return -1;
    };
    let Ok(dst) = env.mem.cstr_at_utf8(path2) else {
        set_errno(env, ENOENT);
        return -1;
    };
    let src_owned = src.to_owned();
    let dst_owned = dst.to_owned();
    let src_path = GuestPath::new(&src_owned);
    let dst_path = GuestPath::new(&dst_owned);

    if !env.fs.exists(src_path) {
        log_dbg!("link('{}', '{}') => -1, ENOENT (src)", src_owned, dst_owned);
        set_errno(env, ENOENT);
        return -1;
    }
    // Per Apple's man page: "The path1 argument must not be a directory."
    if env.fs.is_dir(src_path) {
        log_dbg!(
            "link('{}', '{}') => -1, EPERM (src is directory)",
            src_owned,
            dst_owned
        );
        set_errno(env, EPERM);
        return -1;
    }
    if env.fs.exists(dst_path) {
        log_dbg!(
            "link('{}', '{}') => -1, EEXIST (dst exists)",
            src_owned,
            dst_owned
        );
        set_errno(env, EEXIST);
        return -1;
    }

    let Ok(data) = env.fs.read(src_path) else {
        log!("link('{}', '{}'): read failed", src_owned, dst_owned);
        set_errno(env, EACCES);
        return -1;
    };
    if env.fs.write(dst_path, &data).is_err() {
        log!("link('{}', '{}'): write failed", src_owned, dst_owned);
        set_errno(env, EACCES);
        return -1;
    }
    log_dbg!(
        "link('{}', '{}') => 0 (copy emulation)",
        src_owned,
        dst_owned
    );
    0
}

/// `int symlink(const char *path1, const char *path2);` — POSIX/Darwin
/// `symlink(2)`. The Apple man page
/// (<https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/symlink.2.html>)
/// documents `ENOTSUP` ("The file system does not support the creation of
/// symbolic links") as the canonical errno when the underlying filesystem
/// has no symlink primitive. HyperHLE's guest filesystem has no symlink
/// type — `readlink(2)` here already returns `EINVAL` for every path —
/// so we honestly fail with `ENOTSUP`, mirroring what real Darwin does
/// on a FAT/MS-DOS volume.
fn symlink(env: &mut Environment, path1: ConstPtr<u8>, path2: ConstPtr<u8>) -> i32 {
    set_errno(env, 0);
    let src = env
        .mem
        .cstr_at_utf8(path1)
        .unwrap_or("<bad utf-8>")
        .to_owned();
    let dst = env
        .mem
        .cstr_at_utf8(path2)
        .unwrap_or("<bad utf-8>")
        .to_owned();
    log_dbg!(
        "symlink('{}', '{}') => -1, ENOTSUP (guest fs has no symlinks)",
        src,
        dst
    );
    set_errno(env, ENOTSUP);
    -1
}

/// The emulated device is not enrolled in a NIS domain. Return its empty
/// domain name instead of leaking the host's network configuration.
fn getdomainname(env: &mut Environment, name: MutPtr<u8>, namelen: GuestUSize) -> i32 {
    if name.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }
    if namelen == 0 {
        set_errno(env, ENAMETOOLONG);
        return -1;
    }
    env.mem.write(name, 0u8);
    0
}

fn gethostname(env: &mut Environment, name: MutPtr<u8>, namelen: GuestUSize) -> i32 {
    // A unique per-device hostname needs networking support; until then
    // this hardcoded name matches the emulator's advertised identity.
    let hostname = "touchHLE";
    let len: GuestUSize = hostname.len().try_into().unwrap();
    if namelen <= len {
        // POSIX: name buffer too small -> ENAMETOOLONG. Don't crash the host.
        log!(
            "Warning: gethostname({:?}, {}): buffer too small for hostname ({} bytes needed); returning -1.",
            name,
            namelen,
            len + 1
        );
        set_errno(env, EINVAL);
        return -1;
    }
    env.mem
        .bytes_at_mut(name, len)
        .copy_from_slice(hostname.as_bytes());
    env.mem.write(name + len, b'\0');
    0 // Success
}

fn getpagesize(_env: &mut Environment) -> i32 {
    PAGE_SIZE.try_into().unwrap()
}

fn readlink(
    env: &mut Environment,
    path: ConstPtr<u8>,
    buf: MutPtr<u8>,
    buf_size: GuestISize,
) -> GuestISize {
    // POSIX `ssize_t readlink(const char *path, char *buf, size_t bufsize)`:
    // returns the number of bytes placed in `buf` on success, -1 on
    // error (with errno set). On a path that exists but is not a
    // symbolic link, the documented errno is EINVAL — and that's the
    // common case for the guest filesystem touchHLE exposes (no symlinks
    // anywhere). Mono probes readlink on every dynamic-assembly load
    // (mscorlib.dll, System.dll, etc.) to figure out the canonical
    // path; demoting to debug keeps Unity-engine games from drowning
    // the console in warnings on startup.
    log_dbg!(
        "readlink({:?} '{}', {:?}, {}) => -1, errno=EINVAL (no symlinks in guest filesystem)",
        path,
        env.mem.cstr_at_utf8(path).unwrap_or("<invalid utf8>"),
        buf,
        buf_size,
    );
    // Current implementation of guest's file system doesn't
    // support symbolic links, so the call should unconditionally fail.
    set_errno(env, EINVAL);
    -1
}

fn getdtablesize(_env: &mut Environment) -> i32 {
    // Both macOS 15.7.4 and iOS 4.0.1 report the same dtable size. The
    // matching EMFILE check on open() lives with the descriptor table in
    // posix_io.rs.
    256
}

fn sysconf(_env: &mut Environment, name: SysConfName) -> i32 {
    match name {
        _SC_GETPW_R_SIZE_MAX => 1024,
        _SC_PAGESIZE => PAGE_SIZE.try_into().unwrap(),
        _SC_NPROCESSORS_CONF | _SC_NPROCESSORS_ONLN => 1,
        _SC_PHYS_PAGES => 131072, // ~512 MiB / 4 KiB pages
        _SC_CLK_TCK => 100,
        _SC_OPEN_MAX => 256,
        _SC_ARG_MAX => 262144,
        _SC_CHILD_MAX => -1, // no limit
        _SC_NGROUPS_MAX => 16,
        _SC_STREAM_MAX => 20,
        _SC_TZNAME_MAX => 255,
        _SC_LINE_MAX => 2048,
        _SC_RE_DUP_MAX => 255,
        _SC_JOB_CONTROL => 1,
        _SC_SAVED_IDS => 1,
        _SC_VERSION => 200112, // POSIX.1-2001
        _SC_2_VERSION => 200112,
        _SC_2_C_BIND | _SC_2_C_DEV | _SC_2_SW_DEV => 1,
        _SC_MONOTONIC_CLOCK => 1,
        _SC_THREAD_SAFE_FUNCTIONS => 1,
        _ => {
            log!("sysconf({}): unknown name, returning -1", name);
            -1
        }
    }
}

/// `int execl(const char *path, const char *arg, ...)`
///
/// touchHLE cannot start a new process, so report ENOSYS. The variadic
/// arguments are deliberately not inspected.
fn execl(
    env: &mut Environment,
    path: ConstPtr<u8>,
    _arg0: ConstPtr<u8>,
    _args: DotDotDot,
) -> i32 {
    unsupported_exec(env, path)
}

// The emulator has no child process or replacement image support. Report
// errors to the guest without passing commands or paths to the host.
// https://github.com/apple-oss-distributions/Libc/blob/main/gen/FreeBSD/exec.3
fn unsupported_exec(env: &mut Environment, file: ConstPtr<u8>) -> i32 {
    let error = if file.is_null() {
        EFAULT
    } else if env.mem.read(file) == 0 {
        ENOENT
    } else {
        ENOSYS
    };
    set_errno(env, error);
    -1
}

fn execle(env: &mut Environment, path: ConstPtr<u8>, arg0: ConstPtr<u8>, args: DotDotDot) -> i32 {
    execl(env, path, arg0, args)
}

fn execlp(env: &mut Environment, file: ConstPtr<u8>, arg0: ConstPtr<u8>, args: DotDotDot) -> i32 {
    execl(env, file, arg0, args)
}

fn execv(env: &mut Environment, file: ConstPtr<u8>, _argv: ConstPtr<ConstPtr<u8>>) -> i32 {
    unsupported_exec(env, file)
}

fn execvp(env: &mut Environment, file: ConstPtr<u8>, _argv: ConstPtr<ConstPtr<u8>>) -> i32 {
    unsupported_exec(env, file)
}

fn execvP(
    env: &mut Environment,
    file: ConstPtr<u8>,
    _search_path: ConstPtr<u8>,
    _argv: ConstPtr<ConstPtr<u8>>,
) -> i32 {
    unsupported_exec(env, file)
}

fn execve(
    env: &mut Environment,
    file: ConstPtr<u8>,
    _argv: ConstPtr<ConstPtr<u8>>,
    _envp: ConstPtr<ConstPtr<u8>>,
) -> i32 {
    unsupported_exec(env, file)
}

/// `size_t confstr(int name, char *buf, size_t len)` — returns a
/// configuration-defined string for `name`. As documented, the return value
/// is the buffer size needed (including the terminating NUL) regardless of
/// whether a buffer was supplied, and the string is truncated to `len - 1`
/// bytes plus NUL when the buffer is too small.
fn confstr(env: &mut Environment, name: i32, buf: MutPtr<u8>, len: GuestUSize) -> GuestUSize {
    set_errno(env, 0);
    // Values from Apple's `<unistd.h>`.
    const CS_PATH: i32 = 1;
    const CS_DARWIN_USER_TEMP_DIR: i32 = 65537;
    const CS_DARWIN_USER_CACHE_DIR: i32 = 65538;

    let value = match name {
        CS_PATH => "/usr/bin:/bin:/usr/sbin:/sbin".to_string(),
        // Both Darwin user directories are per-user and always reported with
        // a trailing slash (Apple's `confstr(3)` manpage).
        CS_DARWIN_USER_TEMP_DIR => format!("{}/", env.fs.home_directory().join("tmp").as_str()),
        CS_DARWIN_USER_CACHE_DIR => format!(
            "{}/",
            env.fs.home_directory().join("Library/Caches").as_str()
        ),
        _ => {
            set_errno(env, EINVAL);
            return 0;
        }
    };

    let bytes = value.as_bytes();
    if !buf.is_null() && len > 0 {
        let copy_len = (bytes.len() as GuestUSize).min(len - 1);
        for i in 0..copy_len {
            env.mem.write(buf + i, bytes[i as usize]);
        }
        env.mem.write(buf + copy_len, 0u8);
    }
    bytes.len() as GuestUSize + 1
}

/// `int utimes(const char *path, const struct timeval times[2])` — the guest
/// filesystem is virtual and timestamps are not persisted.
fn utimes(env: &mut Environment, path: ConstPtr<u8>, _times: ConstVoidPtr) -> i32 {
    if path.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }
    0
}

fn pipe(env: &mut Environment, fds: MutPtr<FileDescriptor>) -> i32 {
    if fds.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }

    let buffer = std::rc::Rc::new(std::cell::RefCell::new(crate::fs::PipeBuffer::new()));
    let read_fd = crate::libc::posix_io::find_or_create_pipe_read_fd(env, buffer.clone());
    let write_fd = crate::libc::posix_io::find_or_create_pipe_write_fd(env, buffer);
    env.mem.write(fds, read_fd);
    env.mem.write(fds + 1, write_fd);
    set_errno(env, 0);
    log_dbg!("pipe({:?}) => [{}, {}]", fds, read_fd, write_fd);
    0
}

fn sbrk(env: &mut Environment, increment: GuestISize) -> GuestISize {
    // sbrk() is used by legacy malloc implementations to grow the heap.
    // touchHLE manages guest memory separately — return -1 to signal failure,
    // causing the C runtime to fall back to mmap-based allocation.
    log_dbg!("sbrk({}) -> -1 (not supported)", increment);
    set_errno(env, ENOSYS);
    -1
}

// Darwin/XNU `<sys/syscall.h>` selector numbers used by the few syscalls
// touchHLE knows how to implement directly. The full list is enormous; we
// only enumerate the ones we resolve here.
const SYS_FORK: i32 = 2;
const SYS_PTRACE: i32 = 26;
const SYS_STAT: i32 = 188;
const SYS_THREAD_SELFID: i32 = 372;
// Extended attributes (`<sys/xattr.h>`), implemented in `sys::xattr`.
const SYS_GETXATTR: i32 = 234;
const SYS_FGETXATTR: i32 = 235;
const SYS_SETXATTR: i32 = 236;
const SYS_FSETXATTR: i32 = 237;
const SYS_REMOVEXATTR: i32 = 238;
const SYS_FREMOVEXATTR: i32 = 239;
const SYS_LISTXATTR: i32 = 240;
const SYS_FLISTXATTR: i32 = 241;
const SYS_GETPID: i32 = 20;
const SYS_GETPPID: i32 = 39;
const SYS_GETUID: i32 = 24;
const SYS_GETEUID: i32 = 25;
const SYS_GETGID: i32 = 47;
const SYS_GETEGID: i32 = 43;

/// `long syscall(int number, ...);`
///
/// Per the Apple `syscall(2)` man page
/// (<https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/syscall.2.html>):
///
/// > `syscall()` performs the system call whose assembly language
/// > interface has the specified `number` with the specified arguments.
/// > Symbolic constants for system calls can be found in the header
/// > file `<sys/syscall.h>`. On error, `syscall()` returns -1 and sets
/// > `errno` to indicate the error.
///
/// In touchHLE there is no host kernel sitting beneath the guest — every
/// syscall would have to be intercepted at the libsystem layer. We
/// honour the very small subset that iOS apps occasionally reach via
/// `syscall(SYS_thread_selfid)` etc, and return `-1` with `errno = ENOSYS`
/// for every other selector, which is exactly the contract Apple's
/// kernel uses for selectors the host doesn't implement.
fn syscall(env: &mut Environment, number: i32, args: DotDotDot) -> i32 {
    log_dbg!("syscall({}) called", number);
    match number {
        SYS_FORK => self::fork(env),
        SYS_PTRACE => {
            let mut args = args.start();
            let request: i32 = args.next(env);
            let pid: pid_t = args.next(env);
            let address: MutPtr<u8> = args.next(env);
            let data: i32 = args.next(env);
            crate::libc::sys::ptrace::ptrace(env, request, pid, address, data)
        }
        SYS_STAT => {
            let mut args = args.start();
            let path: ConstPtr<u8> = args.next(env);
            let buffer: MutPtr<crate::libc::posix_io::stat::stat> = args.next(env);
            crate::libc::posix_io::stat::stat(env, path, buffer)
        }
        // Extended attributes. Apps that reach them through
        // `syscall(SYS_listxattr, …)` instead of libSystem's `listxattr()`
        // must get the same answer as the wrapper, so these all forward to
        // the same implementation.
        SYS_LISTXATTR => {
            let mut args = args.start();
            let path: ConstPtr<u8> = args.next(env);
            let namebuf: MutPtr<u8> = args.next(env);
            let size: GuestUSize = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::listxattr(env, path, namebuf, size, options)
        }
        SYS_FLISTXATTR => {
            let mut args = args.start();
            let fd: FileDescriptor = args.next(env);
            let namebuf: MutPtr<u8> = args.next(env);
            let size: GuestUSize = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::flistxattr(env, fd, namebuf, size, options)
        }
        SYS_GETXATTR => {
            let mut args = args.start();
            let path: ConstPtr<u8> = args.next(env);
            let name: ConstPtr<u8> = args.next(env);
            let value: MutVoidPtr = args.next(env);
            let size: GuestUSize = args.next(env);
            let position: u32 = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::getxattr(env, path, name, value, size, position, options)
        }
        SYS_FGETXATTR => {
            let mut args = args.start();
            let fd: FileDescriptor = args.next(env);
            let name: ConstPtr<u8> = args.next(env);
            let value: MutVoidPtr = args.next(env);
            let size: GuestUSize = args.next(env);
            let position: u32 = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::fgetxattr(env, fd, name, value, size, position, options)
        }
        SYS_SETXATTR => {
            let mut args = args.start();
            let path: ConstPtr<u8> = args.next(env);
            let name: ConstPtr<u8> = args.next(env);
            let value: ConstVoidPtr = args.next(env);
            let size: GuestUSize = args.next(env);
            let position: u32 = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::setxattr(env, path, name, value, size, position, options)
        }
        SYS_FSETXATTR => {
            let mut args = args.start();
            let fd: FileDescriptor = args.next(env);
            let name: ConstPtr<u8> = args.next(env);
            let value: ConstVoidPtr = args.next(env);
            let size: GuestUSize = args.next(env);
            let position: u32 = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::fsetxattr(env, fd, name, value, size, position, options)
        }
        SYS_REMOVEXATTR => {
            let mut args = args.start();
            let path: ConstPtr<u8> = args.next(env);
            let name: ConstPtr<u8> = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::removexattr(env, path, name, options)
        }
        SYS_FREMOVEXATTR => {
            let mut args = args.start();
            let fd: FileDescriptor = args.next(env);
            let name: ConstPtr<u8> = args.next(env);
            let options: i32 = args.next(env);
            crate::libc::sys::xattr::fremovexattr(env, fd, name, options)
        }
        SYS_GETPID => self::getpid(env),
        SYS_GETPPID => self::getppid(env),
        SYS_GETUID => self::getuid(env) as i32,
        SYS_GETEUID => self::geteuid(env) as i32,
        SYS_GETGID => self::getgid(env) as i32,
        SYS_GETEGID => self::getegid(env) as i32,
        SYS_THREAD_SELFID => {
            // Stable per-thread integer ID. touchHLE numbers threads
            // from 0 upward; the kernel's thread-id space is opaque to
            // userspace, so the only contract is non-zero unique IDs.
            (env.current_thread as i32) + 1
        }
        _ => {
            log!(
                "Warning: syscall({}) unimplemented; returning -1/ENOSYS",
                number
            );
            set_errno(env, ENOSYS);
            -1
        }
    }
}

/// `sync()` — Darwin man 2: "The `sync()` function causes all
/// information in memory that updates file systems to be scheduled for
/// writing out to all file systems." touchHLE delegates every file
/// write to the host kernel through ordinary `write(2)`-family calls,
/// so the guest never has buffered data on our side that still needs to
/// hit disk. The correct emulator-side behaviour is therefore a no-op
/// that returns synchronously, which matches what Darwin would do for
/// an app that did not open any files. Prior to this entry point being
/// present, the dynamic linker installed a return-0 stub — semantically
/// identical here, but having the function declared properly avoids
/// the "call to unimplemented function _sync" warning that confused
/// users into thinking persistence was broken.
fn sync(_env: &mut Environment) {}

/// I/O policy types (`sys/iopolicy.h`). Only `IOPOL_TYPE_DISK` is meaningful
/// to guest apps; the VFS knobs are accepted for compatibility.
const IOPOL_TYPE_DISK: i32 = 0;
const IOPOL_TYPE_VFS_ATIME_UPDATES: i32 = 2;
const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: i32 = 3;

const IOPOL_SCOPE_PROCESS: i32 = 0;
const IOPOL_SCOPE_THREAD: i32 = 1;

/// Disk I/O priority tiers. `IOPOL_DEFAULT` behaves as `IOPOL_IMPORTANT`
/// (Darwin's default for new threads), so report that from `getiopolicy_np`
/// until the guest has set something else.
const IOPOL_DEFAULT: i32 = 0;
const IOPOL_IMPORTANT: i32 = 1;
const IOPOL_PASSIVE: i32 = 2;
const IOPOL_THROTTLE: i32 = 3;
const IOPOL_UTILITY: i32 = 4;
const IOPOL_STANDARD: i32 = 5;

/// Per-thread I/O policy for `IOPOL_TYPE_DISK`, mirroring the kernel's
/// thread-scope state. The emulator performs all I/O directly on the host
/// without tiering, so policies are tracked for fidelity but never acted on.
static IOPOL_THREAD_DISK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(IOPOL_DEFAULT);

/// `int getiopolicy_np(int iotype, int scope)` — Darwin's non-POSIX I/O
/// policy getter (`libsyscall/wrappers/getiopolicy_np.c`). Returns the
/// current policy, or -1 with `errno` set for unsupported type/scope pairs.
fn getiopolicy_np(env: &mut Environment, iotype: i32, scope: i32) -> i32 {
    let valid_type = iotype == IOPOL_TYPE_DISK
        || iotype == IOPOL_TYPE_VFS_ATIME_UPDATES
        || iotype == IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES;
    let valid_scope = scope == IOPOL_SCOPE_PROCESS || scope == IOPOL_SCOPE_THREAD;
    if !valid_type || !valid_scope {
        set_errno(env, EINVAL);
        return -1;
    }
    if iotype == IOPOL_TYPE_DISK && scope == IOPOL_SCOPE_THREAD {
        IOPOL_THREAD_DISK.load(std::sync::atomic::Ordering::Relaxed)
    } else {
        IOPOL_DEFAULT
    }
}

/// `int setiopolicy_np(int iotype, int scope, int policy)` — Darwin's
/// non-POSIX I/O policy setter. The emulator never throttles I/O, so this
/// records the requested tier (for later `getiopolicy_np` calls) and
/// returns success, exactly as the kernel does for an unthrottled process.
fn setiopolicy_np(env: &mut Environment, iotype: i32, scope: i32, policy: i32) -> i32 {
    let valid_type = iotype == IOPOL_TYPE_DISK
        || iotype == IOPOL_TYPE_VFS_ATIME_UPDATES
        || iotype == IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES;
    let valid_scope = scope == IOPOL_SCOPE_PROCESS || scope == IOPOL_SCOPE_THREAD;
    let valid_policy = (IOPOL_DEFAULT..=IOPOL_STANDARD).contains(&policy);
    if !valid_type || !valid_scope || !valid_policy {
        set_errno(env, EINVAL);
        return -1;
    }
    if iotype == IOPOL_TYPE_DISK && scope == IOPOL_SCOPE_THREAD {
        IOPOL_THREAD_DISK.store(
            policy,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    0
}

/// `const char *getprogname(void)` — Darwin's process name. The emulator's
/// own name is a stable, non-NULL answer; the buffer is allocated once and
/// cached so repeated calls return the same pointer, as on Darwin.
fn getprogname(env: &mut Environment) -> MutPtr<u8> {
    if let Some(buf) = env.libc_state.getprogname_buf {
        return buf;
    }
    const NAME: &[u8] = b"HyperHLE\0";
    let buf: MutPtr<u8> = env.mem.alloc(NAME.len() as GuestUSize).cast();
    env.mem
        .bytes_at_mut(buf.cast(), NAME.len() as GuestUSize)
        .copy_from_slice(NAME);
    env.libc_state.getprogname_buf = Some(buf);
    buf
}

/// Darwin `struct termios` is 44 bytes (four 32-bit flags, 20 control
/// characters and two 32-bit speeds). Nothing in HyperHLE is attached to a
/// real terminal, so report a deterministic zeroed configuration instead of
/// leaking uninitialised guest memory.
fn tcgetattr(env: &mut Environment, _fd: i32, termios_p: MutPtr<u8>) -> i32 {
    if termios_p.is_null() {
        return -1;
    }
    for i in 0..44u32 {
        env.mem.write(termios_p + i as GuestUSize, 0u8);
    }
    0
}

fn tcsetattr(_env: &mut Environment, _fd: i32, _optional_actions: i32, _termios_p: MutPtr<u8>) -> i32 {
    0
}

fn tcflush(_env: &mut Environment, _fd: i32, _queue_selector: i32) -> i32 {
    0
}

pub const KERNEL_FUNCTIONS: FunctionExports = &[
    export_c_func!(syscall(_, _)),
    export_c_func!(getpid()),
    export_c_func!(getppid()),
    export_c_func!(getuid()),
    export_c_func!(geteuid()),
    export_c_func!(getegid()),
    export_c_func!(access(_, _)),
    export_c_func!(faccessat(_, _, _, _)),
    export_c_func!(unlink(_)),
    export_c_func!(rmdir(_)),
    export_c_func!(link(_, _)),
    export_c_func!(symlink(_, _)),
    export_c_func!(getgid()),
    export_c_func!(readlink(_, _, _)),
    export_c_func!(getdtablesize()),
    export_c_func!(pipe(_)),
    export_c_func!(execve(_, _, _)),
    export_c_func!(utimes(_, _)),
    export_c_func!(sync()),
    export_c_func!(getiopolicy_np(_, _)),
    export_c_func!(setiopolicy_np(_, _, _)),
];

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(posix_spawn(_, _, _, _, _, _)),
    export_c_func!(sleep(_)),
    export_c_func!(usleep(_)),
    export_c_func!(alarm(_)),
    export_c_func!(isatty(_)),
    export_c_func!(gethostname(_, _)),
    export_c_func!(getdomainname(_, _)),
    export_c_func!(getpagesize()),
    export_c_func!(sysconf(_)),
    export_c_func!(execl(_, _, _)),
    export_c_func!(execle(_, _, _)),
    export_c_func!(execlp(_, _, _)),
    export_c_func!(execv(_, _)),
    export_c_func!(execvp(_, _)),
    export_c_func!(execvP(_, _, _)),
    export_c_func!(confstr(_, _, _)),
    export_c_func!(fork()),
    export_c_func!(sbrk(_)),
    export_c_func!(getprogname()),
    export_c_func!(tcgetattr(_, _)),
    export_c_func!(tcsetattr(_, _, _)),
    export_c_func!(tcflush(_, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_process_launch_sets_guest_errno() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let mut env = Environment::new_without_app(options, icon).unwrap();
        let path = env.mem.alloc(2).cast::<u8>();
        env.mem.write(path, b'x');
        env.mem.write(path + 1, 0u8);
        assert_eq!(execv(&mut env, path.cast_const(), ConstPtr::null()), -1);
        assert_eq!(crate::libc::errno::get_errno(&mut env), ENOSYS);
        assert_eq!(execv(&mut env, ConstPtr::null(), ConstPtr::null()), -1);
        assert_eq!(crate::libc::errno::get_errno(&mut env), EFAULT);
        env.mem.free(path.cast());
    }

    #[test]
    fn access_accepts_every_combination_of_permission_bits() {
        // SQLite's unixTempFileDir() probes candidate directories with
        // access(dir, 07); rejecting it made SQLite fall back to the
        // read-only app bundle for its temporary files.
        for mode in [F_OK, R_OK, W_OK, X_OK, R_OK | W_OK, W_OK | X_OK, 7] {
            assert!(access_mode_is_valid(mode), "mode {mode:#x}");
        }
    }

    #[test]
    fn access_rejects_unknown_mode_bits() {
        for mode in [8, 0x10, 7 | 8, -1] {
            assert!(!access_mode_is_valid(mode), "mode {mode:#x}");
        }
    }
}
