/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `sys/mount.h`, file system statistics

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::dirent::MAXPATHLEN;
use crate::libc::errno::{set_errno, EBADF, ENOENT};
use crate::libc::posix_io::stat::uid_t;
use crate::libc::posix_io::{FileDescriptor, STDERR_FILENO, STDIN_FILENO, STDOUT_FILENO};
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr, SafeRead};
use crate::Environment;

const MFSTYPENAMELEN: usize = 16;

#[allow(non_camel_case_types)]
#[derive(Default, Debug, Copy, Clone)]
#[repr(C, packed)]
pub struct fsid_t {
    pub val: [i32; 2],
}

#[allow(non_camel_case_types)]
#[derive(Debug)]
#[repr(C, packed)]
pub struct statfs {
    pub f_bsize: u32,
    pub f_iosize: i32,
    pub f_blocks: u64,
    pub f_bfree: u64,
    pub f_bavail: u64,
    pub f_files: u64,
    pub f_ffree: u64,
    pub f_fsid: fsid_t,
    pub f_owner: uid_t,
    pub f_type: u32,
    pub f_flags: u32,
    pub f_fssubtype: u32,
    pub f_fstypename: [u8; MFSTYPENAMELEN],
    pub f_mntonname: [u8; MAXPATHLEN],
    pub f_mntfromname: [u8; MAXPATHLEN],
    pub f_reserved: [u32; 8],
}
unsafe impl SafeRead for statfs {}

const BLOCK_SIZE: u32 = 4096;
/// Capacity of the fake filesystem, about that of a 16 GB device.
///
/// Many 32-bit apps read these sizes with `-intValue` or multiply the
/// `statfs` fields as 32-bit integers, and then compare the result with the
/// space they need. A multiple of 4 GiB truncates to 0 bytes and other values
/// can turn negative, so that apps report a full device. Both sizes are
/// chosen so that their low 32 bits are a large positive `i32` too. Every bit
/// of a whole block count is set below that, because some apps also mask the
/// value: Inotia 2 uses `0x8fffffff`.
pub const FILESYSTEM_SIZE: u64 = 0x3_7fff_f000;
/// Free space on the fake filesystem. See [FILESYSTEM_SIZE].
pub const FILESYSTEM_FREE_SIZE: u64 = 0x2_6fff_f000;
pub const FILESYSTEM_NODES: u64 = FILESYSTEM_SIZE / BLOCK_SIZE as u64;
pub const FILESYSTEM_FREE_NODES: u64 = FILESYSTEM_FREE_SIZE / BLOCK_SIZE as u64;

/// A plausible `statfs` for the (single, fake) filesystem we present to apps.
/// Values other than the sizes are taken from a test run of iOS 4.3 Simulator.
fn fake_statfs() -> statfs {
    let mut statfs = statfs {
        f_bsize: BLOCK_SIZE,
        f_iosize: 1048576,
        f_blocks: FILESYSTEM_SIZE / u64::from(BLOCK_SIZE),
        f_bfree: FILESYSTEM_FREE_SIZE / u64::from(BLOCK_SIZE),
        f_bavail: FILESYSTEM_FREE_SIZE / u64::from(BLOCK_SIZE),
        f_files: FILESYSTEM_NODES,
        f_ffree: FILESYSTEM_FREE_NODES,
        f_fsid: fsid_t {
            val: [234881026, 17],
        },
        f_owner: 0,
        f_type: 17,
        f_flags: 75550720,
        f_fssubtype: 1,
        f_fstypename: [b'\0'; MFSTYPENAMELEN],
        f_mntonname: [b'\0'; MAXPATHLEN],
        f_mntfromname: [b'\0'; MAXPATHLEN],
        f_reserved: [0u32; 8],
    };
    statfs.f_fstypename[..3].copy_from_slice(b"hfs");
    statfs.f_mntonname[..1].copy_from_slice(b"/");
    statfs.f_mntfromname[..12].copy_from_slice(b"/dev/disk0s2");
    statfs
}

pub fn statfs_inner(env: &mut Environment, path: ConstPtr<u8>) -> (i32, statfs) {
    let Ok(path_str) = env.mem.cstr_at_utf8(path) else {
        set_errno(env, ENOENT);
        return (-1, fake_statfs());
    };

    if path_str.is_empty() {
        set_errno(env, ENOENT);
        return (-1, fake_statfs());
    }

    // Apple documents `statfs(2)` as returning information about the mounted
    // filesystem containing the supplied path. touchHLE exposes a single
    // filesystem, so any valid guest path should report the same mount.
    // Returning the fake filesystem for every valid path is therefore the
    // closest match and avoids crashing on apps that probe arbitrary paths.
    (0, fake_statfs())
}

fn statfs(env: &mut Environment, path: ConstPtr<u8>, buf: MutPtr<statfs>) -> i32 {
    let (ret, statfs) = statfs_inner(env, path);
    if ret == 0 {
        env.mem.write(buf, statfs);
    }
    ret
}

fn fstatfs(env: &mut Environment, fd: FileDescriptor, buf: MutPtr<statfs>) -> i32 {
    // TODO: handle errno properly
    set_errno(env, 0);

    let valid = matches!(fd, STDIN_FILENO | STDOUT_FILENO | STDERR_FILENO)
        || env.libc_state.posix_io.is_fd_open(fd);
    let result = if !valid {
        set_errno(env, EBADF);
        -1
    } else {
        env.mem.write(buf, fake_statfs());
        0
    };

    log_dbg!("fstatfs({fd}, {buf:?}) -> {result}");
    result
}

/// `getfsstat(2)`: fill `buf` with one `statfs` per mounted filesystem.
///
/// touchHLE presents exactly one (fake) filesystem, so there is always one
/// entry. As on real systems, a null `buf` just returns the count, and a
/// buffer too small for an entry gets nothing written (returns 0). `flags`
/// (`MNT_WAIT`/`MNT_NOWAIT`/`MNT_DWAIT`) only affect whether cached data is
/// refreshed, which is meaningless for a fake filesystem, so it is ignored.
fn getfsstat(env: &mut Environment, buf: MutPtr<statfs>, bufsize: i32, _flags: i32) -> i32 {
    const MOUNTED_FS_COUNT: i32 = 1;
    let entry_size = std::mem::size_of::<statfs>() as i32;

    let result = if buf.is_null() {
        MOUNTED_FS_COUNT
    } else if bufsize >= entry_size {
        env.mem.write(buf, fake_statfs());
        MOUNTED_FS_COUNT
    } else {
        0
    };

    log_dbg!("getfsstat({buf:?}, {bufsize}, _) -> {result}");
    result
}

/// `int fsctl(int fd, unsigned long request, void *data, unsigned int options)`
/// — the file-system control entry point from `<sys/mount.h>`.
///
/// The documented requests (`F_LOG2PHYS`, `F_LOG2PHYS_EXT`,
/// `F_TRIM_ACTIVE_FILE`, `F_RDADVISE`, `F_FULLFSYNC`, …) all expose host
/// filesystem internals that HyperHLE's virtual filesystem does not have.
/// Since none of them can change what the guest observes, a valid descriptor
/// makes the call a successful no-op; an invalid one still reports `EBADF`,
/// matching iOS.
fn fsctl(
    env: &mut Environment,
    fd: FileDescriptor,
    request: u32,
    _data: MutVoidPtr,
    _options: u32,
) -> i32 {
    set_errno(env, 0);
    let is_std_stream = matches!(fd, STDIN_FILENO | STDOUT_FILENO | STDERR_FILENO);
    if !is_std_stream && !env.libc_state.posix_io.is_fd_open(fd) {
        set_errno(env, EBADF);
        return -1;
    }
    log_dbg!("fsctl({}, {:#x}) — no-op", fd, request);
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(statfs(_, _)),
    export_c_func!(fstatfs(_, _)),
    export_c_func!(getfsstat(_, _, _)),
    export_c_func!(fsctl(_, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_survives_32_bit_arithmetic() {
        let stats = fake_statfs();
        let (block, available, total) = (stats.f_bsize, stats.f_bavail, stats.f_blocks);
        assert_eq!(available * u64::from(block), FILESYSTEM_FREE_SIZE);
        assert_eq!(total * u64::from(block), FILESYSTEM_SIZE);
        for size in [FILESYSTEM_FREE_SIZE, FILESYSTEM_SIZE] {
            assert!(size as i32 > 1024 * 1024 * 1024);
            // Inotia 2 clears these bits before it compares the size.
            assert!(size as u32 & 0x8fff_ffff > 100 * 1024 * 1024);
        }
        assert!((available as i32).wrapping_mul(block as i32) > 1024 * 1024 * 1024);
    }
}
