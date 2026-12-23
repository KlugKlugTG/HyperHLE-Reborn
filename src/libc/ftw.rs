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
//! occur. The descriptor limit is validated; directory lists are materialized
//! without holding guest descriptors open.

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::GuestPath;
use crate::libc::errno::{set_errno, EINVAL, ENOENT, ENOMEM};
use crate::libc::posix_io::{resolve_existing_guest_path, stat::stat, OPEN_MAX};
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr};
use crate::Environment;

// typeflag values passed to the callback (Darwin <ftw.h>)
const FTW_F: i32 = 0; // file
const FTW_D: i32 = 1; // directory
const FTW_DNR: i32 = 2; // directory that can't be read
const FTW_DP: i32 = 3; // directory, visited after its children (FTW_DEPTH)
const FTW_NS: i32 = 4; // stat failed

// nftw() flags
// FTW_PHYS and FTW_MOUNT have no effect in this virtual filesystem.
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

fn guest_cstr(env: &mut Environment, path: &str) -> Option<MutPtr<u8>> {
    let size = u32::try_from(path.len()).ok()?.checked_add(1)?;
    let ptr = env.mem.alloc(size).cast();
    if ptr.is_null() {
        return None;
    }
    let bytes = env.mem.bytes_at_mut(ptr, size);
    bytes[..path.len()].copy_from_slice(path.as_bytes());
    bytes[path.len()] = 0;
    Some(ptr)
}

struct Walker {
    callback: Callback,
    flags: u32,
}

struct Entry<'a> {
    // Preserve the caller's spelling for callbacks and use the canonical,
    // absolute path for filesystem operations.
    path: &'a str,
    real_path: &'a str,
    level: i32,
}

impl Walker {
    fn call(
        &self,
        env: &mut Environment,
        entry: &Entry<'_>,
        cpath: MutPtr<u8>,
        stat_buf: MutVoidPtr,
        typeflag: i32,
    ) -> i32 {
        let saved_cwd = if self.flags & FTW_CHDIR != 0 {
            // Darwin changes to the directory itself for preorder directory
            // callbacks, and to its parent for files and postorder callbacks.
            // https://github.com/apple-oss-distributions/Libc/blob/main/gen/nftw.c#L191-L232
            let path = GuestPath::new(entry.real_path);
            let directory = if typeflag == FTW_D {
                path
            } else {
                path.parent()
                    .filter(|parent| !parent.as_str().is_empty())
                    .unwrap_or_else(|| GuestPath::new("/"))
            };
            let saved = env.fs.working_directory().as_str().to_owned();
            if env.fs.change_working_directory(directory).is_err() {
                set_errno(env, ENOENT);
                return -1;
            }
            Some(saved)
        } else {
            None
        };

        let ret = match self.callback {
            Callback::Ftw(f) => {
                f.call_from_host(env, (cpath.cast_const(), stat_buf.cast_const(), typeflag))
            }
            Callback::Nftw(f) => {
                let ftw_struct: MutPtr<i32> = env.mem.alloc(8).cast();
                if ftw_struct.is_null() {
                    set_errno(env, ENOMEM);
                    -1
                } else {
                    // struct FTW is { int base; int level; }.
                    let path = entry.path.trim_end_matches('/');
                    let base = path.rfind('/').map_or(0, |i| i + 1) as i32;
                    env.mem.write(ftw_struct, base);
                    env.mem.write(ftw_struct + 1, entry.level);
                    let ret: i32 = f.call_from_host(
                        env,
                        (cpath.cast_const(), stat_buf.cast_const(), typeflag, ftw_struct),
                    );
                    env.mem.free(ftw_struct.cast());
                    ret
                }
            }
        };

        if let Some(saved) = saved_cwd {
            if env
                .fs
                .change_working_directory(GuestPath::new(&saved))
                .is_err()
            {
                set_errno(env, ENOENT);
                return -1;
            }
        }
        ret
    }

    fn walk(&self, env: &mut Environment, entry: Entry<'_>) -> i32 {
        let Some(cpath) = guest_cstr(env, entry.path) else {
            set_errno(env, ENOMEM);
            return -1;
        };
        let stat_buf = env.mem.calloc(STAT_BUF_SIZE);
        if stat_buf.is_null() {
            env.mem.free(cpath.cast());
            set_errno(env, ENOMEM);
            return -1;
        }
        let result = self.visit(env, &entry, cpath, stat_buf);
        env.mem.free(stat_buf);
        env.mem.free(cpath.cast());
        result
    }

    fn visit(
        &self,
        env: &mut Environment,
        entry: &Entry<'_>,
        cpath: MutPtr<u8>,
        stat_buf: MutVoidPtr,
    ) -> i32 {
        let Some(real_cpath) = guest_cstr(env, entry.real_path) else {
            set_errno(env, ENOMEM);
            return -1;
        };
        let stat_result = stat(env, real_cpath.cast_const(), stat_buf.cast());
        env.mem.free(real_cpath.cast());
        if stat_result != 0 {
            return self.call(env, entry, cpath, stat_buf, FTW_NS);
        }

        let real_path = GuestPath::new(entry.real_path);
        if !env.fs.is_dir(real_path) {
            return self.call(env, entry, cpath, stat_buf, FTW_F);
        }

        // The internal iterator does not enforce guest read permissions.
        if !env.fs.access(real_path).1 {
            return self.call(env, entry, cpath, stat_buf, FTW_DNR);
        }

        // List first so callbacks cannot invalidate the active iteration.
        let names = env.fs.enumerate(real_path).map(|it| {
            let mut names: Vec<String> = it
                .filter(|name| *name != "." && *name != "..")
                .map(String::from)
                .collect();
            names.sort();
            names
        });
        let Ok(names) = names else {
            return self.call(env, entry, cpath, stat_buf, FTW_DNR);
        };

        if self.flags & FTW_DEPTH == 0 {
            let result = self.call(env, entry, cpath, stat_buf, FTW_D);
            if result != 0 {
                return result;
            }
        }

        for name in names {
            let path = if entry.path.ends_with('/') {
                format!("{}{name}", entry.path)
            } else {
                format!("{}/{name}", entry.path)
            };
            let real_path = format!("{}/{name}", entry.real_path.trim_end_matches('/'));
            let result = self.walk(
                env,
                Entry {
                    path: &path,
                    real_path: &real_path,
                    level: entry.level + 1,
                },
            );
            if result != 0 {
                return result;
            }
        }

        if self.flags & FTW_DEPTH != 0 {
            return self.call(env, entry, cpath, stat_buf, FTW_DP);
        }
        0
    }
}

fn start(
    env: &mut Environment,
    callback: Callback,
    path: ConstPtr<u8>,
    limit: i32,
    flags: u32,
) -> i32 {
    // Darwin validates the limit even though the walk does not use it.
    // https://github.com/apple-oss-distributions/Libc/blob/main/gen/nftw.c#L58-L63
    if !(1..=OPEN_MAX).contains(&limit) || path.is_null() {
        set_errno(env, EINVAL);
        return -1;
    }
    let path = match env.mem.cstr_at_utf8(path) {
        Ok(path) => path.to_owned(),
        Err(_) => {
            set_errno(env, EINVAL);
            return -1;
        }
    };
    if path.is_empty() {
        set_errno(env, ENOENT);
        return -1;
    }
    // A missing top-level path is an error, not an FTW_NS callback.
    let Some(real_path) = resolve_existing_guest_path(env, &path) else {
        set_errno(env, ENOENT);
        return -1;
    };
    Walker { callback, flags }.walk(
        env,
        Entry {
            path: &path,
            real_path: &real_path,
            level: 0,
        },
    )
}

fn ftw(env: &mut Environment, path: ConstPtr<u8>, func: GuestFunction, ndirs: i32) -> i32 {
    start(env, Callback::Ftw(func), path, ndirs, 0)
}

fn nftw(
    env: &mut Environment,
    path: ConstPtr<u8>,
    func: GuestFunction,
    nopenfd: i32,
    flags: i32,
) -> i32 {
    start(env, Callback::Nftw(func), path, nopenfd, flags as u32)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(ftw(_, _, _)),
    export_c_func!(nftw(_, _, _, _)),
];
