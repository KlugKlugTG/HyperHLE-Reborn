/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Recursive removal in the guest VFS; never calls host paths directly.
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::fs::{FsError, GuestPath};
use crate::libc::errno::{set_errno, EACCES, EBADF, ECANCELED, EEXIST, EINVAL, ENOENT, ENOTDIR, ENOTEMPTY, ENOTSUP};
use crate::mem::{ConstPtr, ConstVoidPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::collections::HashMap;

#[derive(Default)]
struct Removal {
    fields: [u32; 8],
    cancelled: bool,
}
#[derive(Default)]
pub struct State { removals: HashMap<u32, Removal> }

fn removefile_state_alloc(env: &mut Environment) -> MutVoidPtr {
    let state = env.mem.alloc(4);
    env.libc_state.system_components.removefile.removals.insert(state.to_bits(), Removal::default());
    state
}
fn removefile_state_free(env: &mut Environment, state: MutVoidPtr) -> i32 {
    if env.libc_state.system_components.removefile.removals.remove(&state.to_bits()).is_none() {
        set_errno(env, EINVAL); return -1;
    }
    env.mem.free(state); 0
}
fn removefile_state_get(env: &mut Environment, state: MutVoidPtr, key: u32, dst: MutVoidPtr) -> i32 {
    let Some(s) = env.libc_state.system_components.removefile.removals.get(&state.to_bits()) else { set_errno(env, EINVAL); return -1; };
    if dst.is_null() || !(1..=8).contains(&key) { set_errno(env, EINVAL); return -1; }
    let value = s.fields[(key - 1) as usize];
    env.mem.write(dst.cast::<u32>(), value); 0
}
fn removefile_state_set(env: &mut Environment, state: MutVoidPtr, key: u32, value: ConstVoidPtr) -> i32 {
    let Some(s) = env.libc_state.system_components.removefile.removals.get_mut(&state.to_bits()) else { set_errno(env, EINVAL); return -1; };
    if !matches!(key, 1..=4 | 6 | 7) { set_errno(env, EINVAL); return -1; }
    // Callback/context arguments themselves are pointer values (not pointers to slots).
    s.fields[(key - 1) as usize] = value.to_bits();
    0
}
fn removefile_cancel(env: &mut Environment, state: MutVoidPtr) -> i32 {
    let Some(s) = env.libc_state.system_components.removefile.removals.get_mut(&state.to_bits()) else { set_errno(env, EINVAL); return -1; };
    s.cancelled = true; 0
}

fn callback(env: &mut Environment, state: MutVoidPtr, path: &str, key: usize) -> i32 {
    let Some(s) = env.libc_state.system_components.removefile.removals.get(&state.to_bits()) else { return 0; };
    let (function, context) = (s.fields[key - 1], s.fields[key]);
    if function == 0 { return 0; }
    let path_ptr = env.mem.alloc_and_write_cstr(path.as_bytes());
    let result: i32 = GuestFunction::from_addr_with_thumb_bit(function).call_from_host(env, (state, path_ptr.cast_const(), MutVoidPtr::from_bits(context)));
    env.mem.free(path_ptr.cast()); result
}
fn record_error(env: &mut Environment, state: MutVoidPtr, error: i32) {
    if let Some(s) = env.libc_state.system_components.removefile.removals.get_mut(&state.to_bits()) { s.fields[4] = error as u32; }
    set_errno(env, error);
}
fn fs_errno(err: FsError) -> i32 {
    match err {
        FsError::AccessDenied | FsError::ReadonlyParentDir => EACCES,
        FsError::DirectoryNotEmpty => ENOTEMPTY,
        FsError::AlreadyExist => EEXIST,
        FsError::InvalidParentDir => ENOTDIR,
        FsError::DoesNotExist | FsError::NonexistentParentDir => ENOENT,
    }
}
fn remove_path(env: &mut Environment, state: MutVoidPtr, path: &str, flags: u32, root: bool, depth: usize) -> Result<(), i32> {
    if depth > 256 { return Err(EINVAL); }
    if env.libc_state.system_components.removefile.removals.get(&state.to_bits()).is_some_and(|s| s.cancelled) { return Err(ECANCELED); }
    match callback(env, state, path, 1) {
        1 => return Ok(()),
        2 => return Err(ECANCELED),
        _ => {}
    }
    let guest = GuestPath::new(path);
    if env.fs.is_dir(guest) && flags & (1 | (1 << 11)) != 0 {
        let children: Vec<String> = env.fs.enumerate(guest).map_err(|_| EACCES)?.map(str::to_owned).collect();
        for child in children {
            let child_path = guest.join(child);
            remove_path(env, state, child_path.as_str(), flags, false, depth + 1)?;
        }
    }
    if root && flags & 2 != 0 && env.fs.is_dir(guest) { return Ok(()); }
    if let Err(err) = env.fs.remove(guest) {
        let err = fs_errno(err);
        record_error(env, state, err);
        if callback(env, state, path, 3) == 1 { return Ok(()); }
        return Err(err);
    }
    if callback(env, state, path, 6) == 2 { return Err(ECANCELED); }
    Ok(())
}
fn remove_impl(env: &mut Environment, path: &str, state: MutVoidPtr, flags: u32) -> i32 {
    // Secure-overwrite flags require guarantees the host filesystem cannot supply.
    if flags & !((1 << 0) | (1 << 1) | (1 << 8) | (1 << 11)) != 0 {
        record_error(env, state, ENOTSUP); return -1;
    }
    if path.is_empty() || crate::fs::resolve_path(GuestPath::new(path), Some(env.fs.working_directory())).is_empty() {
        record_error(env, state, EINVAL); return -1;
    }
    if !state.is_null() {
        let Some(s) = env.libc_state.system_components.removefile.removals.get_mut(&state.to_bits()) else { set_errno(env, EINVAL); return -1; };
        s.cancelled = false; s.fields[4] = 0;
    }
    match remove_path(env, state, path, flags, true, 0) {
        Ok(()) => 0,
        Err(err) => { record_error(env, state, err); -1 }
    }
}
fn removefile(env: &mut Environment, path: ConstPtr<u8>, state: MutVoidPtr, flags: u32) -> i32 {
    if path.is_null() { set_errno(env, EINVAL); return -1; }
    let Ok(path) = env.mem.cstr_at_utf8(path).map(str::to_owned) else { set_errno(env, EINVAL); return -1; };
    remove_impl(env, &path, state, flags)
}
fn removefileat(env: &mut Environment, fd: i32, path: ConstPtr<u8>, state: MutVoidPtr, flags: u32) -> i32 {
    if path.is_null() { set_errno(env, EINVAL); return -1; }
    let Ok(path) = env.mem.cstr_at_utf8(path).map(str::to_owned) else { set_errno(env, EINVAL); return -1; };
    if path.starts_with('/') || fd == -2 { return remove_impl(env, &path, state, flags); }
    let Some(base) = env.libc_state.posix_io.path_for_fd(fd).map(str::to_owned) else { set_errno(env, EBADF); return -1; };
    if !env.fs.is_dir(GuestPath::new(&base)) { set_errno(env, ENOTDIR); return -1; }
    let joined = GuestPath::new(&base).join(path);
    remove_impl(env, joined.as_str(), state, flags)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(removefile_state_alloc()),
    export_c_func!(removefile_state_free(_)),
    export_c_func!(removefile_state_get(_, _, _)),
    export_c_func!(removefile_state_set(_, _, _)),
    export_c_func!(removefile_cancel(_)),
    export_c_func!(removefile(_, _, _)),
    export_c_func!(removefileat(_, _, _, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/libremovefile.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[], function_exports: &[FUNCTIONS],
};
