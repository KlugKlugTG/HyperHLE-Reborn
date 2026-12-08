/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `<utime.h>` — setting file access and modification times.

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::errno::{set_errno, EFAULT, ENOENT};
use crate::mem::{ConstPtr, SafeRead};
use crate::Environment;

/// `struct utimbuf` from `<utime.h>`. On the 32-bit iOS ABI both fields are
/// 32-bit `time_t` values, so the struct is 8 bytes with 4-byte alignment.
#[allow(non_camel_case_types)]
#[derive(Default, Copy, Clone)]
#[repr(C)]
pub struct utimbuf {
    pub actime: i32,
    pub modtime: i32,
}
unsafe impl SafeRead for utimbuf {}

/// `int utime(const char *path, const struct utimbuf *times)` — sets the
/// access and modification time of `path`.
///
/// HyperHLE's guest file system is a mostly read-only view of the app bundle
/// plus a writable sandbox, and it does not persist per-file timestamps, so
/// there is nothing to store. The call still validates its arguments the way
/// iOS does: a `NULL` path is `EFAULT`, and a path that does not resolve
/// inside the bundle or sandbox is `ENOENT`. Callers that check the result
/// therefore see the same answers they would on a device.
fn utime(env: &mut Environment, path: ConstPtr<u8>, _times: ConstPtr<utimbuf>) -> i32 {
    set_errno(env, 0);
    if path.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }
    let Ok(path_str) = env.mem.cstr_at_utf8(path).map(str::to_owned) else {
        set_errno(env, ENOENT);
        return -1;
    };
    if crate::libc::posix_io::resolve_existing_guest_path(env, &path_str).is_none() {
        set_errno(env, ENOENT);
        return -1;
    }
    0
}

pub const FUNCTIONS: FunctionExports = &[export_c_func!(utime(_, _))];
