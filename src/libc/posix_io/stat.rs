/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! POSIX `sys/stat.h`

use super::{off_t, FileDescriptor};
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::{resolve_path, FsError, GuestFile, GuestPath};
use crate::libc::errno::{set_errno, EACCES, EBADF, EEXIST, EFAULT, ENOENT, ENOTDIR};
use crate::libc::time::timespec;
use crate::mem::{ConstPtr, MutPtr, SafeRead};
use crate::Environment;

#[allow(non_camel_case_types)]
pub type dev_t = u32;
#[allow(non_camel_case_types)]
pub type mode_t = u16;
#[allow(non_camel_case_types)]
pub type nlink_t = u16;
#[allow(non_camel_case_types)]
pub type ino_t = u64;
#[allow(non_camel_case_types)]
pub type uid_t = u32;
#[allow(non_camel_case_types)]
pub type gid_t = u32;
#[allow(non_camel_case_types)]
pub type blkcnt_t = u64;
#[allow(non_camel_case_types)]
pub type blksize_t = u32;

// enum values sourced from `man 2 stat`
pub const S_IFIFO: mode_t = 0o0010000;
pub const S_IFCHR: mode_t = 0o0020000;
pub const S_IFDIR: mode_t = 0o0040000;
pub const S_IFREG: mode_t = 0o0100000;

#[allow(non_camel_case_types)]
#[derive(Default)]
#[repr(C, packed)]
pub struct stat {
    st_dev: dev_t,
    st_mode: mode_t,
    st_nlink: nlink_t,
    st_ino: ino_t,
    st_uid: uid_t,
    st_gid: gid_t,
    st_rdev: dev_t,
    st_atimespec: timespec,
    st_mtimespec: timespec,
    st_ctimespec: timespec,
    st_birthtimespec: timespec,
    st_size: off_t,
    st_blocks: blkcnt_t,
    st_blksize: blksize_t,
    st_flags: u32,
    st_gen: u32,
    st_lspare: i32,
    st_qspare: [i64; 2],
}
unsafe impl SafeRead for stat {}

fn mkdir(env: &mut Environment, path: ConstPtr<u8>, mode: mode_t) -> i32 {
    if path.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }
    let path = env.mem.cstr_at_utf8_lossy(path).into_owned();
    if path.is_empty() {
        set_errno(env, ENOENT);
        return -1;
    }

    let path = GuestPath::new(&path);
    match env.fs.create_dir(path) {
        Ok(()) => {
            let mode = mode & !env.libc_state.posix_io.umask;
            if env.fs.set_mode(path, mode).is_ok() {
                0
            } else {
                let _ = env.fs.remove(path);
                set_errno(env, EACCES);
                -1
            }
        }
        Err(error) => {
            set_errno(env, match error {
                FsError::AlreadyExist => EEXIST,
                FsError::InvalidParentDir => ENOTDIR,
                FsError::AccessDenied | FsError::ReadonlyParentDir => EACCES,
                _ => ENOENT,
            });
            -1
        }
    }
}

pub(crate) const MOBILE_UID: uid_t = 501;
pub(crate) const MOBILE_GID: gid_t = 501;

fn set_file_mode(output: &mut stat, mode: mode_t, app_owned: bool) {
    output.st_mode |= mode;
    if app_owned {
        output.st_uid = MOBILE_UID;
        output.st_gid = MOBILE_GID;
    }
    output.st_nlink = if output.st_mode & S_IFDIR != 0 { 2 } else { 1 };
}

/// `st_dev` reported for every guest file: they all live on one file system.
const GUEST_DEVICE: dev_t = 1;

/// File serial number (`st_ino`) for a guest path, relative to the current
/// directory. On iOS every file has its own stable inode, and `(st_dev,
/// st_ino)` identifies a file. IL2CPP's FileStream keeps its open files keyed
/// on that pair to enforce FileShare, so reporting 0 for every file turned the
/// second concurrent open of any file into a "Sharing violation" IOException
/// (The SpongeBob Movie Game: Sponge on the Run, opening its log file).
/// touchHLE has no real inodes, so derive one from the absolute path.
fn inode_for_path(env: &Environment, path: &str) -> ino_t {
    let components = resolve_path(GuestPath::new(path), Some(env.fs.working_directory()));
    // 64-bit FNV-1a
    let mut hash: u64 = 0xcbf29ce484222325;
    for component in components {
        for &byte in b"/".iter().chain(component.as_bytes()) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash.max(1)
}

/// Darwin encodes the driver major in the high byte of the device number.
fn random_device_stat(minor: dev_t) -> stat {
    stat {
        st_mode: S_IFCHR | 0o666,
        st_nlink: 1,
        st_rdev: (1 << 24) | minor,
        st_blksize: 4096,
        ..stat::default()
    }
}

fn set_times(st: &mut stat, accessed: i128, modified: i128) {
    let timestamp = |ns: i128| timespec {
        tv_sec: ns.div_euclid(1_000_000_000) as i32,
        tv_nsec: ns.rem_euclid(1_000_000_000) as i32,
    };
    st.st_atimespec = timestamp(accessed);
    st.st_mtimespec = timestamp(modified);
    st.st_ctimespec = st.st_mtimespec;
}

/// Helper for [stat()] and [fstat()] that fills the data in the stat struct
fn fstat_inner(env: &mut Environment, fd: FileDescriptor, buf: MutPtr<stat>) -> i32 {
    let Some(file) = env.libc_state.posix_io.file_for_fd(fd) else {
        set_errno(env, EBADF);
        return -1;
    };

    // FIXME: This implementation is highly incomplete. fstat() returns a huge
    // struct with many kinds of data in it. This code is assuming the caller
    // only wants a small part of it.
    let mut stat = stat::default();

    let open_mode = file.mode.as_ref().map(|mode| mode.get());
    let inode_path = match file.file {
        GuestFile::File(_)
        | GuestFile::IpaBundleFile(_)
        | GuestFile::ResourceFile(_)
        | GuestFile::Directory(_)
        | GuestFile::Random(_) => file.path.clone(),
        _ => None,
    };

    match file.file {
        GuestFile::File(_) | GuestFile::IpaBundleFile(_) | GuestFile::ResourceFile(_) => {
            stat.st_mode |= S_IFREG;
            if let GuestFile::File(handle) = &file.file {
                if let Ok(metadata) = handle.metadata() {
                    if let Ok(modified) = metadata.modified() {
                        let accessed = metadata.accessed().unwrap_or(modified);
                        set_times(
                            &mut stat,
                            crate::fs::unix_nanos(accessed),
                            crate::fs::unix_nanos(modified),
                        );
                    }
                }
            }

            // Obtain file size
            stat.st_size = match file.file.stream_len() {
                Ok(len) => len.try_into().unwrap_or(off_t::MAX),
                Err(err) => {
                    log!(
                        "Warning: fstat({:?}): could not determine file size ({:?}); reporting 0.",
                        fd,
                        err
                    );
                    0
                }
            };
        }
        GuestFile::Directory(_) => {
            stat.st_mode |= S_IFDIR;
            // TODO: st_size
        }
        GuestFile::Console(_) => {
            stat.st_mode = S_IFCHR | 0o600;
            stat.st_uid = MOBILE_UID;
            stat.st_gid = MOBILE_GID;
            stat.st_nlink = 1;
        }
        GuestFile::PipeRead(_) | GuestFile::PipeWrite(_) => {
            stat.st_mode = S_IFIFO | 0o600;
            stat.st_uid = MOBILE_UID;
            stat.st_gid = MOBILE_GID;
            stat.st_nlink = 1;
        }
        GuestFile::Random(device) => {
            stat = random_device_stat(device.minor);
        }
        _ => {
            // Socket / pipe / other non-file kinds: fstat() on a socket on
            // real iOS would return a struct with st_mode = S_IFSOCK; we
            // don't model that here yet, but the safest thing is to leave
            // st_mode = 0 and st_size = 0 rather than crashing the host.
            log!(
                "Warning: fstat({:?}): unsupported GuestFile variant; returning zeroed stat.",
                fd
            );
        }
    }

    if let Some(path) = inode_path {
        if let Some(mode) = open_mode {
            set_file_mode(&mut stat, mode, true);
        } else if let Some((mode, owned)) = env.fs.mode_and_owner(GuestPath::new(&path)) {
            set_file_mode(&mut stat, mode, owned);
        }
        stat.st_dev = GUEST_DEVICE;
        stat.st_ino = inode_for_path(env, &path);
    }

    env.mem.write(buf, stat);
    0 // success
}

fn fstat(env: &mut Environment, fd: FileDescriptor, buf: MutPtr<stat>) -> i32 {
    set_errno(env, 0);
    let result = fstat_inner(env, fd, buf);
    log_dbg!("fstat({:?}, {:?}) -> {}", fd, buf, result);
    result
}

pub(crate) fn stat(env: &mut Environment, path: ConstPtr<u8>, buf: MutPtr<stat>) -> i32 {
    set_errno(env, 0);
    if path.is_null() {
        set_errno(env, ENOENT);
        return -1;
    }

    // Делаем путь владеемой строкой (String), чтобы «отвязать» нас от
    // заимствования env.mem до вызова env.mem.write() в конце.
    let path_str = match env.mem.cstr_at_utf8(path) {
        Ok(s) => s.to_string(),
        Err(_) => {
            set_errno(env, ENOENT);
            return -1;
        }
    };

    // Unity normally probes its player archive with `stat` before it calls
    // `open`.  Use the same case-insensitive and bundle-relative resolution as
    // open(), including stale absolute .app paths, so a successful probe cannot
    // disagree with the later file open.
    let Some(resolved_path) = super::resolve_existing_guest_path(env, &path_str) else {
        env.note_missing_unity_player_archive(&path_str);
        set_errno(env, ENOENT);
        return -1;
    };
    let st = stat_resolved(env, &path_str, &resolved_path);
    env.mem.write(buf, st);
    log_dbg!("stat({:?} {:?}, {:?}) -> 0", path, resolved_path, buf);
    0
}

fn stat_resolved(env: &mut Environment, path_str: &str, resolved_path: &str) -> stat {
    let guest_path = GuestPath::new(resolved_path);
    let mut st = stat::default();

    if let Some(minor) = env.fs.random_device_minor(guest_path) {
        st = random_device_stat(minor);
    } else {
        st.st_mode = if env.fs.is_dir(guest_path) { S_IFDIR } else { S_IFREG };
        if let Some((mode, owned)) = env.fs.mode_and_owner(guest_path) {
            set_file_mode(&mut st, mode, owned);
        }

        match env.fs.size(guest_path) {
            Ok(size) => {
                // A zero-byte data.unity3d is just as unusable as a missing one.
                // This happens when a corrupt IPA entry could be listed but not
                // decompressed. Record it before Unity reaches fatal exit().
                if size == 0 {
                    env.note_missing_unity_player_archive(path_str);
                }
                st.st_size = size as off_t;
                st.st_blksize = 4096;
                st.st_blocks = size.div_ceil(512) as blkcnt_t;
            }
            Err(()) => {
                // Preserve the historical best-effort stat result while ensuring
                // an unreadable mandatory Unity archive cannot be frame-recovered.
                env.note_missing_unity_player_archive(path_str);
            }
        }

        if let Ok((accessed, modified)) = env.fs.file_times(guest_path) {
            set_times(&mut st, accessed, modified);
        }
    }
    st.st_dev = GUEST_DEVICE;
    st.st_ino = inode_for_path(env, resolved_path);
    st
}

// https://github.com/apple-oss-distributions/Libc/blob/main/include/ftw.h
#[repr(C)]
struct Ftw {
    base: i32,
    level: i32,
}
unsafe impl SafeRead for Ftw {}

// https://github.com/apple-oss-distributions/Libc/blob/main/gen/nftw.c
fn nftw(
    env: &mut Environment,
    root: ConstPtr<u8>,
    visit: GuestFunction,
    nfds: i32,
    flags: i32,
) -> i32 {
    use crate::libc::errno::{EINVAL, ENAMETOOLONG};
    const FTW_F: i32 = 0;
    const FTW_D: i32 = 1;
    const FTW_DNR: i32 = 2;
    const FTW_DP: i32 = 3;
    const FTW_NS: i32 = 4;
    // The guest filesystem has one device and no symlinks, so FTW_MOUNT
    // and FTW_PHYS require no special traversal.
    const FTW_DEPTH: i32 = 4;
    const FTW_CHDIR: i32 = 8;

    if !(1..=super::OPEN_MAX).contains(&nfds) || visit.to_ptr().is_null() {
        set_errno(env, EINVAL);
        return -1;
    }
    if root.is_null() {
        set_errno(env, EFAULT);
        return -1;
    }
    let path = env.mem.cstr_at_utf8(root).unwrap_or_default();
    if path.is_empty() {
        set_errno(env, ENOENT);
        return -1;
    }
    if path.len() >= crate::libc::dirent::MAXPATHLEN {
        set_errno(env, ENAMETOOLONG);
        return -1;
    }
    let Some(resolved) = super::resolve_existing_guest_path(env, path) else {
        set_errno(env, ENOENT);
        return -1;
    };
    if !env.fs.is_dir(GuestPath::new(&resolved)) {
        set_errno(env, ENOTDIR);
        return -1;
    }

    // Keep the caller's path spelling separate from the absolute VFS path.
    // Snapshot just one directory at a time, holding no open descriptors or
    // borrows across a guest callback (which may remove the current entry).
    let cwd = env.fs.working_directory().to_owned();
    let path = path.trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    let mut pending = vec![(path.to_owned(), resolved, 0, false)];
    while let Some((path, resolved, level, post)) = pending.pop() {
        let node = GuestPath::new(&resolved);
        let (exists, readable, _, _) = env.fs.access(node);
        let kind = if !exists {
            FTW_NS
        } else if !env.fs.is_dir(node) {
            FTW_F
        } else if post {
            FTW_DP
        } else if !readable {
            FTW_DNR
        } else if let Ok(entries) = env.fs.enumerate(node) {
            let postorder = flags & FTW_DEPTH != 0;
            if postorder {
                pending.push((path.clone(), resolved.clone(), level, true));
            }
            let first = pending.len();
            for name in entries {
                if matches!(name, "." | "..") {
                    continue;
                }
                let child = format!("{}/{}", path.trim_end_matches('/'), name);
                let actual = format!("{}/{}", resolved.trim_end_matches('/'), name);
                pending.push((child, actual, level + 1, false));
            }
            pending[first..].reverse();
            if postorder {
                continue;
            }
            FTW_D
        } else {
            FTW_DNR
        };

        let st = if exists {
            stat_resolved(env, &path, &resolved)
        } else {
            set_errno(env, ENOENT);
            stat::default()
        };
        if flags & FTW_CHDIR != 0 {
            let dir = if kind == FTW_D {
                node
            } else {
                node.parent()
                    .filter(|p| !p.as_str().is_empty())
                    .unwrap_or(GuestPath::new("/"))
            };
            if !env.fs.access(dir).3 || env.fs.change_working_directory(dir).is_err() {
                set_errno(env, EACCES);
                return -1;
            }
        }
        let base = path.trim_end_matches('/').rfind('/').map_or(0, |i| i + 1) as i32;
        let info = env.mem.alloc_and_write(Ftw { base, level });
        let stat_ptr = env.mem.alloc_and_write(st);
        let name = env.mem.alloc_and_write_cstr(path.as_bytes());
        let result: i32 =
            visit.call_from_host(env, (name.cast_const(), stat_ptr.cast_const(), kind, info));
        env.mem.free(name.cast());
        env.mem.free(stat_ptr.cast());
        env.mem.free(info.cast());
        if flags & FTW_CHDIR != 0 && env.fs.change_working_directory(&cwd).is_err() {
            set_errno(env, ENOENT);
            return -1;
        }
        if result != 0 {
            return result;
        }
    }
    0
}

fn lstat(env: &mut Environment, path: ConstPtr<u8>, buf: MutPtr<stat>) -> i32 {
    set_errno(env, 0);
    // В touchHLE GuestFS пока не поддерживает реальные симлинки,
    // поэтому lstat работает так же, как stat.
    let result = stat(env, path, buf);
    log_dbg!("lstat({:?}, {:?}) -> {}", path, buf, result);
    result
}

// Only app-owned files have a mutable mode handle. IDs are virtual:
// never transfer ownership of a host file to a guest-supplied ID.
fn fchown(env: &mut Environment, fd: FileDescriptor, owner: uid_t, group: gid_t) -> i32 {
    let Some(file) = env.libc_state.posix_io.file_for_fd(fd) else {
        set_errno(env, EBADF);
        return -1;
    };
    if (owner == uid_t::MAX && group == gid_t::MAX)
        || (file.mode.is_some()
            && matches!(owner, MOBILE_UID | uid_t::MAX)
            && matches!(group, MOBILE_GID | gid_t::MAX))
    {
        return 0;
    }
    set_errno(env, crate::libc::errno::EPERM);
    -1
}

fn file_time(value: crate::libc::time::timeval) -> Option<std::time::SystemTime> {
    use std::time::{Duration, UNIX_EPOCH};
    let micros = value.tv_usec;
    if !(0..1_000_000).contains(&micros) {
        return None;
    }
    let total = i64::from(value.tv_sec) * 1_000_000 + i64::from(micros);
    let delta = Duration::from_micros(total.unsigned_abs());
    if total < 0 {
        UNIX_EPOCH.checked_sub(delta)
    } else {
        UNIX_EPOCH.checked_add(delta)
    }
}

fn futimes(
    env: &mut Environment,
    fd: FileDescriptor,
    times: ConstPtr<crate::libc::time::timeval>,
) -> i32 {
    use crate::libc::errno::{EINVAL, EIO, EPERM};
    let Some(file) = env.libc_state.posix_io.file_for_fd(fd) else {
        set_errno(env, EBADF);
        return -1;
    };
    let GuestFile::File(handle) = &file.file else {
        set_errno(env, EPERM);
        return -1;
    };
    if file.mode.is_none() {
        set_errno(env, EPERM);
        return -1;
    }
    let (accessed, modified) = if times.is_null() {
        let now = env.guest_clock.system_time();
        (now, now)
    } else {
        let Some(accessed) = file_time(env.mem.read(times)) else {
            set_errno(env, EINVAL);
            return -1;
        };
        let Some(modified) = file_time(env.mem.read(times + 1)) else {
            set_errno(env, EINVAL);
            return -1;
        };
        (accessed, modified)
    };
    let dates = std::fs::FileTimes::new().set_accessed(accessed).set_modified(modified);
    if let Err(error) = handle.set_times(dates) {
        let denied = error.kind() == std::io::ErrorKind::PermissionDenied;
        set_errno(env, if denied { EPERM } else { EIO });
        return -1;
    }
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(fchown(_, _, _)),
    export_c_func!(futimes(_, _)),
    export_c_func!(mkdir(_, _)),
    export_c_func!(fstat(_, _)),
    export_c_func!(stat(_, _)),
    export_c_func!(lstat(_, _)),
    export_c_func!(nftw(_, _, _, _)),
];
