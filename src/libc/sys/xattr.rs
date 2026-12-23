/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `sys/xattr.h` — extended attributes.
//!
//! Extended attributes are name:data pairs attached to a file. iPhone OS
//! stores them in the file system, and apps reach them two ways: through
//! libSystem's `listxattr(2)` & co., and through
//! `syscall(SYS_listxattr, …)` — the dynamic linker resolves whichever
//! one the binary references, so both routes have to give the same answer.
//! Before this module existed, the `syscall()` route answered
//! `-1`/`ENOSYS` for every one of them, so an app that probes a file for
//! extended attributes (e.g. to spot HFS compression, a resource fork or a
//! quarantine flag) saw the probe fail instead of seeing "no attributes".
//!
//! touchHLE's guest file system is a view onto host files and has no
//! portable place to keep extended attributes, so they live in memory for
//! as long as the emulated process does (see [State]). The important
//! consequence is the one a freshly installed app sees on a real device
//! too: no file has an extended attribute until the app sets one, and
//! `listxattr()` answers with an empty list (0 bytes), not an error.
//!
//! References: Apple's `listxattr(2)`, `getxattr(2)`, `setxattr(2)` and
//! `removexattr(2)` man pages, and `<sys/xattr.h>` from the iPhone SDK.
//! <https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/listxattr.2.html>

use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::GuestPath;
use crate::libc::dirent::MAXPATHLEN;
use crate::libc::errno::{
    set_errno, E2BIG, EACCES, EBADF, EEXIST, EFAULT, EINVAL, ENAMETOOLONG, ENOATTR, ENOENT,
    ENOTDIR, ENOTSUP, ERANGE,
};
use crate::libc::posix_io::{resolve_existing_guest_path, FileDescriptor};
use crate::mem::{ConstPtr, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr};
use crate::Environment;
use std::collections::{BTreeMap, HashMap};

/// `XATTR_NOFOLLOW`: act on a symbolic link itself rather than its target.
/// touchHLE's guest file system has no symbolic links, so this is accepted
/// and has no effect.
const XATTR_NOFOLLOW: i32 = 0x0001;
/// `XATTR_CREATE`: `setxattr()` must fail if the attribute already exists.
const XATTR_CREATE: i32 = 0x0002;
/// `XATTR_REPLACE`: `setxattr()` must fail if the attribute does not exist.
const XATTR_REPLACE: i32 = 0x0004;
/// `XATTR_NOSECURITY`: bypass authorization checking.
const XATTR_NOSECURITY: i32 = 0x0008;
/// `XATTR_NODEFAULT`: bypass the default extended attribute file.
const XATTR_NODEFAULT: i32 = 0x0010;
/// `XATTR_SHOWCOMPRESSION`: expose HFS Compression extended attributes.
/// Only meaningful for reading, and touchHLE's file system never stores
/// anything compressed, so it is accepted and lists the same names.
const XATTR_SHOWCOMPRESSION: i32 = 0x0020;

/// Options that make sense for `listxattr()`/`getxattr()`.
const LIST_OPTIONS: i32 =
    XATTR_NOFOLLOW | XATTR_NOSECURITY | XATTR_NODEFAULT | XATTR_SHOWCOMPRESSION;
/// Options that make sense for `setxattr()`. `XATTR_SHOWCOMPRESSION` is
/// documented for `getxattr()`/`listxattr()` only.
const SET_OPTIONS: i32 =
    XATTR_NOFOLLOW | XATTR_CREATE | XATTR_REPLACE | XATTR_NOSECURITY | XATTR_NODEFAULT;
/// Options that make sense for `removexattr()`.
const REMOVE_OPTIONS: i32 = XATTR_NOFOLLOW | XATTR_NOSECURITY | XATTR_NODEFAULT;

/// `XATTR_MAXNAMELEN`: the longest attribute name, in UTF-8 bytes.
const XATTR_MAXNAMELEN: usize = 127;
/// The largest value a file system accepts (`E2BIG` beyond it). touchHLE
/// keeps values in memory, so this is also a guard against a guest asking
/// us to copy a nonsensical amount.
const XATTR_MAX_VALUE_SIZE: GuestUSize = 1 << 30;

/// Extended attributes the guest has set, keyed by resolved guest path.
///
/// A real iPhone OS keeps these in the file system, so they survive
/// relaunching the app. There is no portable equivalent on the host (the
/// guest file system is a directory of ordinary files), so they last for
/// one run of the emulated app. Apps that use extended attributes at all
/// use them as a per-file side table within a run, and everything they did
/// not write themselves correctly reads back as "no such attribute".
#[derive(Default)]
pub struct State {
    /// Attribute name → value, per resolved guest path. A `BTreeMap` keeps
    /// `listxattr()`'s "arbitrary order" deterministic between runs.
    files: HashMap<String, BTreeMap<String, Vec<u8>>>,
}

impl State {
    /// The attribute names attached to `path`, in `namebuf` form.
    fn name_list(&self, path: &str) -> Vec<u8> {
        serialize_names(self.files.get(path))
    }

    /// The value of the attribute `name` of `path`, if it has one.
    fn value(&self, path: &str, name: &str) -> Option<Vec<u8>> {
        self.files
            .get(path)
            .and_then(|attributes| attributes.get(name))
            .cloned()
    }

    /// Attach `name` to `path`, honouring `XATTR_CREATE`/`XATTR_REPLACE`.
    fn set(&mut self, path: &str, name: String, data: Vec<u8>, options: i32) -> Result<(), i32> {
        let attributes = self.files.entry(path.to_owned()).or_default();
        let exists = attributes.contains_key(&name);
        if options & XATTR_CREATE != 0 && exists {
            Err(EEXIST)
        } else if options & XATTR_REPLACE != 0 && !exists {
            Err(ENOATTR)
        } else {
            attributes.insert(name, data);
            Ok(())
        }
    }

    /// Detach `name` from `path`. `ENOATTR` if the file does not have it.
    fn remove(&mut self, path: &str, name: &str) -> Result<(), i32> {
        let removed = self
            .files
            .get_mut(path)
            .is_some_and(|attributes| attributes.remove(name).is_some());
        if !removed {
            return Err(ENOATTR);
        }
        // Don't keep an empty entry for a file that no longer has any.
        if self
            .files
            .get(path)
            .is_some_and(|attributes| attributes.is_empty())
        {
            self.files.remove(path);
        }
        Ok(())
    }
}

/// The `namebuf` contents for a file with `attributes`: every name as a
/// NULL-terminated string, with no padding in between ("The extended
/// attribute names are simple NULL-terminated UTF-8 strings and are
/// returned in arbitrary order. No extra padding is provided between names
/// in the buffer.").
fn serialize_names(attributes: Option<&BTreeMap<String, Vec<u8>>>) -> Vec<u8> {
    let mut list = Vec::new();
    if let Some(attributes) = attributes {
        for name in attributes.keys() {
            list.extend_from_slice(name.as_bytes());
            list.push(0);
        }
    }
    list
}

/// Whether `options` only sets bits that `allowed` defines. Every man page
/// documents `EINVAL` for options that "do not make sense" or "have an
/// unsupported bit set".
fn options_are_valid(options: i32, allowed: i32) -> bool {
    (options & !allowed) == 0
}

/// Whether `options` asks `setxattr()` for both `XATTR_CREATE` and
/// `XATTR_REPLACE`, which cannot both be satisfied ("options must make
/// sense").
fn set_options_conflict(options: i32) -> bool {
    let both = XATTR_CREATE | XATTR_REPLACE;
    (options & both) == both
}

/// Report a failed call: set `errno` and return `-1`.
fn fail(env: &mut Environment, errno: i32, call: &str) -> i32 {
    set_errno(env, errno);
    log_dbg!("{}: -1 (errno {})", call, errno);
    -1
}

/// Resolve a guest path for an extended-attribute call.
fn resolve_path(env: &Environment, path: ConstPtr<u8>) -> Result<String, i32> {
    if path.is_null() {
        return Err(EFAULT);
    }
    let Ok(path_str) = env.mem.cstr_at_utf8(path) else {
        // A path is just bytes to the kernel; one that is not valid UTF-8
        // cannot name anything in touchHLE's file system either.
        return Err(ENOENT);
    };
    if path_str.is_empty() {
        return Err(ENOENT);
    }
    if path_str.len() >= MAXPATHLEN {
        return Err(ENAMETOOLONG);
    }
    let Some(resolved) = resolve_existing_guest_path(env, path_str) else {
        return Err(nonexistent_path_errno(env, path_str));
    };
    if path_str.ends_with('/') && !env.fs.is_dir(GuestPath::new(&resolved)) {
        // A trailing slash requires a directory.
        return Err(ENOTDIR);
    }
    Ok(resolved)
}

/// `ENOENT`, or `ENOTDIR` when a prefix of the missing path exists but is
/// not a directory — the two errors a real file system tells apart.
fn nonexistent_path_errno(env: &Environment, path: &str) -> i32 {
    let trimmed = path.trim_end_matches('/');
    let Some((parent, _last_component)) = trimmed.rsplit_once('/') else {
        return ENOENT;
    };
    let parent = if parent.is_empty() { "/" } else { parent };
    match resolve_existing_guest_path(env, parent) {
        Some(resolved_parent) if !env.fs.is_dir(GuestPath::new(&resolved_parent)) => ENOTDIR,
        _ => ENOENT,
    }
}

/// Copy only the guest attributes. Host extended attributes are private
/// to the host file system.
pub(crate) fn copy_fd_attributes(
    env: &mut Environment,
    src: FileDescriptor,
    dst: FileDescriptor,
) -> Result<(), i32> {
    let source = resolve_fd(env, src)?;
    let destination = resolve_fd(env, dst)?;
    let files = &mut env.libc_state.xattr.files;
    if let Some(attrs) = files.get(&source).cloned() {
        files.insert(destination, attrs);
    } else {
        files.remove(&destination);
    }
    Ok(())
}

/// Resolve an open file descriptor for an extended-attribute call.
fn resolve_fd(env: &Environment, fd: FileDescriptor) -> Result<String, i32> {
    // Standard descriptor numbers can be reused after close or dup2.
    // Inspect the current file, not the descriptor's original purpose.
    let Some(path) = env.libc_state.posix_io.path_for_fd(fd) else {
        // Consoles, sockets and pipes have no backing path.
        return Err(if env.libc_state.posix_io.is_fd_open(fd) {
            ENOTSUP
        } else {
            EBADF
        });
    };
    // Prefer the spelling the VFS uses, so an attribute set through the path
    // is found through the descriptor and vice versa.
    Ok(resolve_existing_guest_path(env, path).unwrap_or_else(|| path.to_owned()))
}

/// Read an attribute name. `EINVAL` for a name that is not valid UTF-8
/// ("name must be valid UTF-8"), `ENAMETOOLONG` for one longer than
/// `XATTR_MAXNAMELEN`, and `ENOATTR` for an empty name, which can never
/// exist.
fn read_name(env: &Environment, name: ConstPtr<u8>) -> Result<String, i32> {
    if name.is_null() {
        return Err(EFAULT);
    }
    let Ok(name) = env.mem.cstr_at_utf8(name) else {
        return Err(EINVAL);
    };
    if name.len() > XATTR_MAXNAMELEN {
        return Err(ENAMETOOLONG);
    }
    if name.is_empty() {
        return Err(ENOATTR);
    }
    Ok(name.to_owned())
}

/// Whether the guest may modify the file at `path`. The app bundle and
/// everything else mounted read-only is not writable, as on a device.
fn is_writable(env: &Environment, path: &str) -> bool {
    let (_exists, _read, write, _execute) = env.fs.access(GuestPath::new(path));
    write
}

/// Whether `[ptr, ptr + len)` is guest memory a buffer can live in, so that
/// a bad pointer is reported as `EFAULT` — as every xattr man page
/// documents — instead of taking the emulator down the way an out-of-bounds
/// memory access would.
fn buffer_is_valid(env: &Environment, ptr: ConstVoidPtr, len: GuestUSize) -> bool {
    ptr.to_bits() >= env.mem.null_segment_size() && env.mem.get_bytes_fallible(ptr, len).is_some()
}

/// Copy a name list into the guest's buffer and return its size.
///
/// "If namebuf is set to NULL, the function returns the size of the list of
/// extended attribute names." A zero `size` is the same query.
fn finish_list(
    env: &mut Environment,
    namebuf: MutPtr<u8>,
    size: GuestUSize,
    list: Vec<u8>,
) -> i32 {
    if namebuf.is_null() || size == 0 {
        return list.len() as i32;
    }
    if list.len() > size as usize {
        return fail(env, ERANGE, "listxattr");
    }
    if !list.is_empty() {
        let len = list.len() as GuestUSize;
        if !buffer_is_valid(env, namebuf.cast_const().cast_void(), len) {
            return fail(env, EFAULT, "listxattr");
        }
        env.mem.bytes_at_mut(namebuf, len).copy_from_slice(&list);
    }
    list.len() as i32
}

/// Shared body of `getxattr()` and `fgetxattr()`.
fn getxattr_inner(
    env: &mut Environment,
    path: String,
    name: ConstPtr<u8>,
    value: MutVoidPtr,
    size: GuestUSize,
    call: &str,
) -> i32 {
    let name = match read_name(env, name) {
        Ok(name) => name,
        Err(errno) => return fail(env, errno, call),
    };
    let data = env.libc_state.xattr.value(&path, &name);
    let Some(data) = data else {
        return fail(env, ENOATTR, call);
    };
    // "When value is set to NULL, getxattr() returns current size of the
    // named attribute."
    if value.is_null() || size == 0 {
        return data.len() as i32;
    }
    if data.len() > size as usize {
        return fail(env, ERANGE, call);
    }
    if !data.is_empty() {
        let len = data.len() as GuestUSize;
        if !buffer_is_valid(env, value.cast_const(), len) {
            return fail(env, EFAULT, call);
        }
        env.mem.bytes_at_mut(value.cast(), len).copy_from_slice(&data);
    }
    data.len() as i32
}

/// Shared body of `setxattr()` and `fsetxattr()`.
fn setxattr_inner(
    env: &mut Environment,
    path: String,
    name: ConstPtr<u8>,
    value: ConstVoidPtr,
    size: GuestUSize,
    options: i32,
    call: &str,
) -> i32 {
    let name = match read_name(env, name) {
        Ok(name) => name,
        Err(errno) => return fail(env, errno, call),
    };
    if value.is_null() && size != 0 {
        return fail(env, EFAULT, call);
    }
    if !is_writable(env, &path) {
        return fail(env, EACCES, call);
    }
    if size != 0 && !buffer_is_valid(env, value, size) {
        return fail(env, EFAULT, call);
    }
    let data: Vec<u8> = if size == 0 {
        Vec::new()
    } else {
        env.mem.bytes_at(value.cast(), size).to_vec()
    };
    match env.libc_state.xattr.set(&path, name, data, options) {
        Ok(()) => 0,
        Err(errno) => fail(env, errno, call),
    }
}

/// Shared body of `removexattr()` and `fremovexattr()`.
fn removexattr_inner(
    env: &mut Environment,
    path: String,
    name: ConstPtr<u8>,
    call: &str,
) -> i32 {
    let name = match read_name(env, name) {
        Ok(name) => name,
        Err(errno) => return fail(env, errno, call),
    };
    if !is_writable(env, &path) {
        return fail(env, EACCES, call);
    }
    match env.libc_state.xattr.remove(&path, &name) {
        Ok(()) => 0,
        Err(errno) => fail(env, errno, call),
    }
}

/// `ssize_t listxattr(const char *path, char *namebuf, size_t size,
/// int options);`
///
/// Per Apple's `listxattr(2)` man page:
///
/// > listxattr() retrieves a list of names of extended attributes
/// > associated with the given path in the file system. … On success, the
/// > size of the extended attribute name list is returned. If no accessible
/// > extended attributes are associated with the given path or fd, the
/// > function returns zero.
pub(crate) fn listxattr(
    env: &mut Environment,
    path: ConstPtr<u8>,
    namebuf: MutPtr<u8>,
    size: GuestUSize,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, LIST_OPTIONS) {
        return fail(env, EINVAL, "listxattr");
    }
    let path = match resolve_path(env, path) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "listxattr"),
    };
    let list = env.libc_state.xattr.name_list(&path);
    let result = finish_list(env, namebuf, size, list);
    log_dbg!("listxattr('{}', size={}) -> {}", path, size, result);
    result
}

/// `ssize_t flistxattr(int fd, char *namebuf, size_t size, int options);`
///
/// "flistxattr() is identical to listxattr(), except that it returns the
/// list of extended attribute names associated with the open file
/// referenced by file descriptor fd."
pub(crate) fn flistxattr(
    env: &mut Environment,
    fd: FileDescriptor,
    namebuf: MutPtr<u8>,
    size: GuestUSize,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, LIST_OPTIONS) {
        return fail(env, EINVAL, "flistxattr");
    }
    let path = match resolve_fd(env, fd) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "flistxattr"),
    };
    let list = env.libc_state.xattr.name_list(&path);
    let result = finish_list(env, namebuf, size, list);
    log_dbg!("flistxattr({}, size={}) -> {}", fd, size, result);
    result
}

/// `ssize_t getxattr(const char *path, const char *name, void *value,
/// size_t size, u_int32_t position, int options);`
///
/// `position` is only used by the resource fork attribute; "For all other
/// extended attributes, this parameter is reserved and should be zero."
pub(crate) fn getxattr(
    env: &mut Environment,
    path: ConstPtr<u8>,
    name: ConstPtr<u8>,
    value: MutVoidPtr,
    size: GuestUSize,
    position: u32,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, LIST_OPTIONS) || position != 0 {
        return fail(env, EINVAL, "getxattr");
    }
    let path = match resolve_path(env, path) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "getxattr"),
    };
    getxattr_inner(env, path, name, value, size, "getxattr")
}

/// `ssize_t fgetxattr(int fd, const char *name, void *value, size_t size,
/// u_int32_t position, int options);`
pub(crate) fn fgetxattr(
    env: &mut Environment,
    fd: FileDescriptor,
    name: ConstPtr<u8>,
    value: MutVoidPtr,
    size: GuestUSize,
    position: u32,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, LIST_OPTIONS) || position != 0 {
        return fail(env, EINVAL, "fgetxattr");
    }
    let path = match resolve_fd(env, fd) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "fgetxattr"),
    };
    getxattr_inner(env, path, name, value, size, "fgetxattr")
}

/// `int setxattr(const char *path, const char *name, const void *value,
/// size_t size, u_int32_t position, int options);`
pub(crate) fn setxattr(
    env: &mut Environment,
    path: ConstPtr<u8>,
    name: ConstPtr<u8>,
    value: ConstVoidPtr,
    size: GuestUSize,
    position: u32,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, SET_OPTIONS)
        || set_options_conflict(options)
        || position != 0
    {
        return fail(env, EINVAL, "setxattr");
    }
    if size > XATTR_MAX_VALUE_SIZE {
        return fail(env, E2BIG, "setxattr");
    }
    let path = match resolve_path(env, path) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "setxattr"),
    };
    setxattr_inner(env, path, name, value, size, options, "setxattr")
}

/// `int fsetxattr(int fd, const char *name, const void *value, size_t size,
/// u_int32_t position, int options);`
pub(crate) fn fsetxattr(
    env: &mut Environment,
    fd: FileDescriptor,
    name: ConstPtr<u8>,
    value: ConstVoidPtr,
    size: GuestUSize,
    position: u32,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, SET_OPTIONS)
        || set_options_conflict(options)
        || position != 0
    {
        return fail(env, EINVAL, "fsetxattr");
    }
    if size > XATTR_MAX_VALUE_SIZE {
        return fail(env, E2BIG, "fsetxattr");
    }
    let path = match resolve_fd(env, fd) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "fsetxattr"),
    };
    setxattr_inner(env, path, name, value, size, options, "fsetxattr")
}

/// `int removexattr(const char *path, const char *name, int options);`
pub(crate) fn removexattr(
    env: &mut Environment,
    path: ConstPtr<u8>,
    name: ConstPtr<u8>,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, REMOVE_OPTIONS) {
        return fail(env, EINVAL, "removexattr");
    }
    let path = match resolve_path(env, path) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "removexattr"),
    };
    removexattr_inner(env, path, name, "removexattr")
}

/// `int fremovexattr(int fd, const char *name, int options);`
pub(crate) fn fremovexattr(
    env: &mut Environment,
    fd: FileDescriptor,
    name: ConstPtr<u8>,
    options: i32,
) -> i32 {
    set_errno(env, 0);
    if !options_are_valid(options, REMOVE_OPTIONS) {
        return fail(env, EINVAL, "fremovexattr");
    }
    let path = match resolve_fd(env, fd) {
        Ok(path) => path,
        Err(errno) => return fail(env, errno, "fremovexattr"),
    };
    removexattr_inner(env, path, name, "fremovexattr")
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(listxattr(_, _, _, _)),
    export_c_func!(flistxattr(_, _, _, _)),
    export_c_func!(getxattr(_, _, _, _, _, _)),
    export_c_func!(fgetxattr(_, _, _, _, _, _)),
    export_c_func!(setxattr(_, _, _, _, _, _)),
    export_c_func!(fsetxattr(_, _, _, _, _, _)),
    export_c_func!(removexattr(_, _, _)),
    export_c_func!(fremovexattr(_, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libc::errno::get_errno;

    #[test]
    fn name_list_is_nul_terminated_names_without_padding() {
        let mut attributes = BTreeMap::new();
        attributes.insert("com.apple.FinderInfo".to_string(), vec![1, 2, 3]);
        attributes.insert("a".to_string(), Vec::new());
        assert_eq!(
            serialize_names(Some(&attributes)),
            b"a\0com.apple.FinderInfo\0".as_slice()
        );
    }

    #[test]
    fn a_file_without_attributes_has_an_empty_name_list() {
        // This is what an app sees for every file it did not tag itself,
        // and it must be a 0-byte list rather than an error.
        assert!(serialize_names(None).is_empty());
    }

    #[test]
    fn only_defined_option_bits_are_accepted() {
        assert!(options_are_valid(0, LIST_OPTIONS));
        assert!(options_are_valid(
            XATTR_NOFOLLOW | XATTR_SHOWCOMPRESSION,
            LIST_OPTIONS
        ));
        // XATTR_CREATE/XATTR_REPLACE only make sense for setxattr().
        assert!(!options_are_valid(XATTR_CREATE, LIST_OPTIONS));
        assert!(!options_are_valid(XATTR_REPLACE, LIST_OPTIONS));
        assert!(options_are_valid(XATTR_CREATE, SET_OPTIONS));
        assert!(options_are_valid(XATTR_REPLACE, SET_OPTIONS));
        // An unsupported bit is EINVAL on a device.
        assert!(!options_are_valid(0x8000, LIST_OPTIONS));
        assert!(!options_are_valid(-1, SET_OPTIONS));
    }

    #[test]
    fn setxattr_cannot_be_asked_to_create_and_replace_at_once() {
        assert!(set_options_conflict(XATTR_CREATE | XATTR_REPLACE));
        assert!(set_options_conflict(
            XATTR_CREATE | XATTR_REPLACE | XATTR_NOFOLLOW
        ));
        assert!(!set_options_conflict(0));
        assert!(!set_options_conflict(XATTR_CREATE));
        assert!(!set_options_conflict(XATTR_REPLACE));
    }

    #[test]
    fn attributes_round_trip_through_the_guest() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let mut env = Environment::new_without_app(options, icon).unwrap();

        // `/dev/random` is the one writable file in the fake file system.
        let path = env.mem.alloc_and_write_cstr(b"/dev/random").cast_const();
        let dev = env.mem.alloc_and_write_cstr(b"/dev").cast_const();
        let missing = env.mem.alloc_and_write_cstr(b"/no/such/file").cast_const();
        let under_file = env.mem.alloc_and_write_cstr(b"/dev/random/x").cast_const();
        let name = env
            .mem
            .alloc_and_write_cstr(b"com.apple.FinderInfo")
            .cast_const();
        let other = env.mem.alloc_and_write_cstr(b"missing").cast_const();
        let buf = env.mem.alloc(64).cast::<u8>();
        let value = env.mem.alloc(8);
        env.mem
            .bytes_at_mut(value.cast(), 4)
            .copy_from_slice(&[1, 2, 3, 4]);

        // A file nothing has tagged has no attributes, which is a 0-byte
        // list and not an error — this is what syscall(240) used to get
        // wrong by answering -1/ENOSYS.
        assert_eq!(listxattr(&mut env, path, MutPtr::null(), 0, 0), 0);
        assert_eq!(listxattr(&mut env, path, buf, 64, 0), 0);
        assert_eq!(get_errno(&mut env), 0);

        // Path resolution errors.
        assert_eq!(listxattr(&mut env, missing, buf, 64, 0), -1);
        assert_eq!(get_errno(&mut env), ENOENT);
        assert_eq!(listxattr(&mut env, under_file, buf, 64, 0), -1);
        assert_eq!(get_errno(&mut env), ENOTDIR);
        assert_eq!(listxattr(&mut env, ConstPtr::null(), buf, 64, 0), -1);
        assert_eq!(get_errno(&mut env), EFAULT);
        assert_eq!(listxattr(&mut env, path, buf, 64, XATTR_CREATE), -1);
        assert_eq!(get_errno(&mut env), EINVAL);

        use crate::libc::posix_io::{close, open_direct, O_RDONLY, STDOUT_FILENO};

        // Descriptor variants: a character device has no attributes, and a
        // descriptor that was never opened is EBADF.
        assert_eq!(flistxattr(&mut env, STDOUT_FILENO, buf, 64, 0), -1);
        assert_eq!(get_errno(&mut env), ENOTSUP);
        assert_eq!(flistxattr(&mut env, 42, buf, 64, 0), -1);
        assert_eq!(get_errno(&mut env), EBADF);

        assert_eq!(close(&mut env, STDOUT_FILENO), 0);
        assert_eq!(flistxattr(&mut env, STDOUT_FILENO, buf, 64, 0), -1);
        assert_eq!(get_errno(&mut env), EBADF);
        let reopened = open_direct(&mut env, path, O_RDONLY);
        assert_eq!(reopened, STDOUT_FILENO);
        assert_eq!(flistxattr(&mut env, reopened, buf, 64, 0), 0);
        assert_eq!(close(&mut env, reopened), 0);

        // Nothing can be attached to a read-only part of the file system.
        assert_eq!(setxattr(&mut env, dev, name, value.cast_const(), 4, 0, 0), -1);
        assert_eq!(get_errno(&mut env), EACCES);

        // Attach one attribute and read it back every documented way.
        assert_eq!(setxattr(&mut env, path, name, value.cast_const(), 4, 0, 0), 0);
        assert_eq!(listxattr(&mut env, path, MutPtr::null(), 0, 0), 21);
        assert_eq!(listxattr(&mut env, path, buf, 20, 0), -1);
        assert_eq!(get_errno(&mut env), ERANGE);
        assert_eq!(listxattr(&mut env, path, buf, 21, 0), 21);
        assert_eq!(
            env.mem.bytes_at(buf, 21),
            b"com.apple.FinderInfo\0".as_slice()
        );
        assert_eq!(
            getxattr(&mut env, path, name, MutVoidPtr::null(), 0, 0, 0),
            4
        );
        assert_eq!(getxattr(&mut env, path, name, value, 3, 0, 0), -1);
        assert_eq!(get_errno(&mut env), ERANGE);
        assert_eq!(getxattr(&mut env, path, name, value, 4, 0, 0), 4);
        assert_eq!(env.mem.bytes_at(value.cast(), 4), [1, 2, 3, 4].as_slice());
        assert_eq!(getxattr(&mut env, path, other, value, 4, 0, 0), -1);
        assert_eq!(get_errno(&mut env), ENOATTR);

        // XATTR_CREATE and XATTR_REPLACE constrain what setxattr() may do.
        assert_eq!(
            setxattr(&mut env, path, name, value.cast_const(), 4, 0, XATTR_CREATE),
            -1
        );
        assert_eq!(get_errno(&mut env), EEXIST);
        assert_eq!(
            setxattr(&mut env, path, other, value.cast_const(), 4, 0, XATTR_REPLACE),
            -1
        );
        assert_eq!(get_errno(&mut env), ENOATTR);
        assert_eq!(
            setxattr(&mut env, path, other, value.cast_const(), 2, 0, XATTR_CREATE),
            0
        );
        assert_eq!(listxattr(&mut env, path, buf, 64, 0), 29);
        assert_eq!(
            env.mem.bytes_at(buf, 29),
            b"com.apple.FinderInfo\0missing\0".as_slice()
        );

        // Removing an attribute makes it disappear from the list; removing
        // it twice is ENOATTR.
        assert_eq!(removexattr(&mut env, path, name, 0), 0);
        assert_eq!(removexattr(&mut env, path, name, 0), -1);
        assert_eq!(get_errno(&mut env), ENOATTR);
        assert_eq!(listxattr(&mut env, path, buf, 64, 0), 8);
        assert_eq!(removexattr(&mut env, path, other, 0), 0);
        assert_eq!(listxattr(&mut env, path, buf, 64, 0), 0);
    }
}
