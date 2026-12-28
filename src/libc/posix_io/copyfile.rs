/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Darwin descriptor-based data and metadata copying.
//! https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.3

use super::{FileDescriptor, PosixFileHostObject, O_ACCMODE, O_RDONLY, O_WRONLY};
use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::{GuestFile, GuestPath};
use crate::libc::errno::{set_errno, EACCES, EBADF, EINVAL, EIO, EISDIR, ENOMEM, ENOSPC, ENOTSUP};
use crate::libc::sys::xattr;
use crate::mem::MutVoidPtr;
use crate::Environment;
use std::io::{self, Read, Seek};
use std::rc::Rc;

const COPYFILE_ACL: u32 = 1;
const COPYFILE_STAT: u32 = 2;
const COPYFILE_XATTR: u32 = 4;
const COPYFILE_DATA: u32 = 8;
const COPYFILE_NOCACHE: u32 = 1 << 14;
const COPYFILE_ALL: u32 = COPYFILE_ACL | COPYFILE_STAT | COPYFILE_XATTR | COPYFILE_DATA;

// Opaque state holds the byte count for the last operation. Track its
// lifetime independently of arbitrary pointers passed by the guest.
fn copyfile_state_alloc(env: &mut Environment) -> MutVoidPtr {
    let state = env.mem.calloc(8);
    if state.is_null() {
        set_errno(env, ENOMEM);
    } else {
        env.libc_state.posix_io.copy_states.insert(state);
    }
    state
}

fn copyfile_state_free(env: &mut Environment, state: MutVoidPtr) -> i32 {
    if !state.is_null() {
        if !env.libc_state.posix_io.copy_states.remove(&state) {
            set_errno(env, EINVAL);
            return -1;
        }
        env.mem.free(state);
    }
    0
}

fn io_errno(error: io::Error) -> i32 {
    match error.kind() {
        io::ErrorKind::StorageFull => ENOSPC,
        io::ErrorKind::PermissionDenied => EACCES,
        _ => EIO,
    }
}

fn copy_data(src: &mut GuestFile, dst: &mut GuestFile) -> io::Result<u64> {
    // Limit the copy to the original EOF, including when two paths
    // are aliases. Start at the current offsets of both descriptors.
    let remaining = src.stream_len()?.saturating_sub(src.stream_position()?);
    let copied = io::copy(&mut src.take(remaining), dst)?;
    let end = dst.stream_position()?;
    dst.set_len(end)?;
    Ok(copied)
}

fn same_file(src: &PosixFileHostObject, dst: &PosixFileHostObject) -> bool {
    Rc::ptr_eq(&src.status_flags, &dst.status_flags)
        || matches!((&src.mode, &dst.mode), (Some(a), Some(b)) if Rc::ptr_eq(a, b))
        || (src.path.is_some() && src.path == dst.path)
}

fn copy_descriptors(
    env: &mut Environment,
    from: FileDescriptor,
    to: FileDescriptor,
    flags: u32,
) -> Result<u64, i32> {
    if from < 0 || to < 0 || from == to {
        return Err(EINVAL);
    }
    // Guest files have no ACLs. The cache hint has no effect on the VFS.
    // Reject unsupported operations such as AppleDouble packing.
    if flags & !(COPYFILE_ALL | COPYFILE_NOCACHE) != 0 {
        return Err(ENOTSUP);
    }
    let files = &mut env.libc_state.posix_io.files;
    let [src, dst] = files
        .get_disjoint_mut([from as usize, to as usize])
        .map_err(|_| EBADF)?;
    let (src, dst) = (src.as_mut().ok_or(EBADF)?, dst.as_mut().ok_or(EBADF)?);
    if same_file(src, dst) {
        return Err(EINVAL);
    }
    if matches!(src.file, GuestFile::Directory(_)) || matches!(dst.file, GuestFile::Directory(_)) {
        return Err(EISDIR);
    }
    if !src.file.is_seekable() || !dst.file.is_seekable() {
        return Err(ENOTSUP);
    }
    let handle = dst.mode.as_ref().ok_or(EACCES)?;
    let mut dates = None;
    let mut mode = None;
    if flags & COPYFILE_STAT != 0 {
        mode = src.mode.as_ref().map(|m| m.get()).or_else(|| {
            env.fs
                .mode_and_owner(GuestPath::new(src.path.as_deref()?))
                .map(|(m, _)| m)
        });
        if let GuestFile::File(file) = &src.file {
            let metadata = file.metadata().map_err(io_errno)?;
            let modified = metadata.modified().map_err(io_errno)?;
            dates = Some(
                std::fs::FileTimes::new()
                    .set_accessed(metadata.accessed().unwrap_or(modified))
                    .set_modified(modified),
            );
        }
    }
    let mut copied = 0;
    if flags & COPYFILE_DATA != 0 {
        if src.status_flags.get() & O_ACCMODE == O_WRONLY
            || dst.status_flags.get() & O_ACCMODE == O_RDONLY
        {
            return Err(EBADF);
        }
        copied = copy_data(&mut src.file, &mut dst.file).map_err(io_errno)?;
        dst.reached_eof = false;
    }
    if let Some(mode) = mode {
        env.fs.set_open_mode(handle, mode).map_err(|_| EACCES)?;
    }
    if let (Some(dates), GuestFile::File(file)) = (dates, &dst.file) {
        file.set_times(dates).map_err(io_errno)?;
    }
    if flags & COPYFILE_XATTR != 0 {
        xattr::copy_fd_attributes(env, from, to)?;
    }
    Ok(copied)
}

fn fcopyfile(
    env: &mut Environment,
    from: FileDescriptor,
    to: FileDescriptor,
    state: MutVoidPtr,
    flags: u32,
) -> i32 {
    if !state.is_null() && !env.libc_state.posix_io.copy_states.contains(&state) {
        set_errno(env, EINVAL);
        return -1;
    }
    match copy_descriptors(env, from, to, flags) {
        Ok(copied) => {
            if !state.is_null() {
                env.mem.write(state.cast(), copied);
            }
            0
        }
        Err(error) => {
            set_errno(env, error);
            -1
        }
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(copyfile_state_alloc()),
    export_c_func!(copyfile_state_free(_)),
    export_c_func!(fcopyfile(_, _, _, _)),
];
