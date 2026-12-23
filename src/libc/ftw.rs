/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `ftw.h`: `ftw()` and `nftw()` (file tree walk).
//!
//! Both run on one walker. Children are listed (and sorted) before any guest
//! callback runs, so a callback that modifies the directory can't disturb the
//! walk. The guest filesystem has no symlinks, so `FTW_SL`/`FTW_SLN` never
//! occur. `nopenfd` is ignored, as is `FTW_CHDIR` (the process working
//! directory is never changed).

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::GuestPath;
use crate::libc::errno::{set_errno, EINVAL, ENOENT};
use crate::libc::posix_io;
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr};
use crate::libc::posix_io::stat::stat;
use crate::Environment;

// typeflag values passed to the callback (Darwin <ftw.h>)
const FTW_F: i32 = 0; // file
const FTW_D: i32 = 1; // directory
const FTW_DNR: i32 = 2; // directory that can't be read
const FTW_DP: i32 = 3; // directory, visited after its children (FTW_DEPTH)
const FTW_NS: i32 = 4; // stat failed

// nftw() flags
const FTW_PHYS: u32 = 0x01;
const FTW_MOUNT: u32 = 0x02;
const FTW_DEPTH: u32 = 0x04;
const FTW_CHDIR: u32 = 0x08;

/// Big enough for Darwin's `struct stat` (96 bytes on 32-bit ARM, with margin).
const STAT_BUF_SIZE: u32 = 128;

#[derive(Copy, Clone)]
enum Callback {
    /// `int (*)(const char *, const struct stat *, int)`
    Ftw(GuestFunction),
    /// `int (*)(const char *, const struct stat *, int, struct FTW *)`
    Nftw(GuestFunction),
}

/// Calls the guest callback. `struct FTW` is `{ int base; int level; }`.
fn call_callback(
    env: &mut Environment,
    cb: Callback,
    cpath: MutPtr<u8>,
    stat_buf: MutVoidPtr,
    typeflag: i32,
    base: i32,
    level: i32,
) -> i32 {
    match cb {
        Callback::Ftw(f) => f.call_from_host(env, (cpath.cast_const(), stat_buf.cast_const(), typeflag)),
        Callback::Nftw(f) => {
            let ftw_struct: MutPtr<i32> = env.mem.alloc(8).cast();
            env.mem.write(ftw_struct, base);
            env.mem.write(ftw_struct + 1, level);
            let ret: i32 = f.call_from_host(
                env,
                (cpath.cast_const(), stat_buf.cast_const(), typeflag, ftw_struct),
            );
            env.mem.free(ftw_struct.cast());
            ret
        }
    }
}

/// Visits `path` and, for a directory, everything below it. Returns 0 to
/// carry on, or the nonzero value that should end the whole walk.
fn walk(env: &mut Environment, cb: Callback, path: &str, level: i32, flags: u32) -> i32 {
    let base = path.rfind('/').map_or(0, |i| i + 1) as i32;
    let cpath = env.mem.alloc_and_write_cstr(path.as_bytes());
    let stat_buf: MutVoidPtr = env.mem.alloc(STAT_BUF_SIZE);
    env.mem.bytes_at_mut(stat_buf.cast::<u8>(), STAT_BUF_SIZE).fill(0);

    let result = visit(env, cb, path, cpath, stat_buf, base, level, flags);

    env.mem.free(stat_buf);
    env.mem.free(cpath.cast());
    result
}

fn visit(
    env: &mut Environment,
    cb: Callback,
    path: &str,
    cpath: MutPtr<u8>,
    stat_buf: MutVoidPtr,
    base: i32,
    level: i32,
    flags: u32,
) -> i32 {
    let stat_ret = posix_io::stat(env, cpath.cast_const(), stat_buf.cast());
    if stat_ret != 0 {
        return call_callback(env, cb, cpath, stat_buf, FTW_NS, base, level);
    }

    if !env.fs.is_dir(GuestPath::new(path)) {
        return call_callback(env, cb, cpath, stat_buf, FTW_F, base, level);
    }

    // Pre-order visit.
    if flags & FTW_DEPTH == 0 {
        let r = call_callback(env, cb, cpath, stat_buf, FTW_D, base, level);
        if r != 0 {
            return r;
        }
    }

    // List first, so callbacks can't invalidate the iteration.
    let names: Option<Vec<String>> = match env.fs.enumerate(GuestPath::new(path)) {
        Ok(it) => {
            let mut v: Vec<String> = it
                .filter(|n| *n != "." && *n != "..")
                .map(String::from)
                .collect();
            v.sort();
            Some(v)
        }
        Err(_) => None,
    };

    let Some(names) = names else {
        // Can't read it. (With FTW_DEPTH the directory hasn't been reported
        // yet, so report it now.)
        return call_callback(env, cb, cpath, stat_buf, FTW_DNR, base, level);
    };

    for name in names {
        let child = if path.ends_with('/') {
            format!("{path}{name}")
        } else {
            format!("{path}/{name}")
        };
        let r = walk(env, cb, &child, level + 1, flags);
        if r != 0 {
            return r;
        }
    }

    // Post-order visit.
    if flags & FTW_DEPTH != 0 {
        return call_callback(env, cb, cpath, stat_buf, FTW_DP, base, level);
    }
    0
}

fn start(env: &mut Environment, cb: Callback, path: ConstPtr<u8>, flags: u32) -> i32 {
    if path.is_null() {
        set_errno(env, EINVAL);
        return -1;
    }
    let path_str = match env.mem.cstr_at_utf8(path) {
        Ok(s) => s.to_owned(),
        Err(_) => {
            set_errno(env, EINVAL);
            return -1;
        }
    };
    if path_str.is_empty() {
        set_errno(env, ENOENT);
        return -1;
    }
    // A missing top-level path is an error, not an FTW_NS callback.
    if !env.fs.exists(GuestPath::new(&path_str)) {
        set_errno(env, ENOENT);
        return -1;
    }
    if flags & FTW_CHDIR != 0 {
        log_dbg!("nftw: FTW_CHDIR ignored");
    }
    if flags & (FTW_PHYS | FTW_MOUNT) != 0 {
        log_dbg!("nftw: FTW_PHYS/FTW_MOUNT have no effect (no symlinks or mounts)");
    }
    log_dbg!("ftw/nftw({:?}, flags={:#x})", path_str, flags);
    walk(env, cb, &path_str, 0, flags)
}

fn ftw(
    env: &mut Environment,
    path: ConstPtr<u8>,
    func: GuestFunction,
    _ndirs: i32,
) -> i32 {
    start(env, Callback::Ftw(func), path, 0)
}

fn nftw(
    env: &mut Environment,
    path: ConstPtr<u8>,
    func: GuestFunction,
    _nopenfd: i32,
    flags: i32,
) -> i32 {
    start(env, Callback::Nftw(func), path, flags as u32)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(ftw(_, _, _)),
    export_c_func!(nftw(_, _, _, _)),
];
