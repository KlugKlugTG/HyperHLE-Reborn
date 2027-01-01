/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `glob.h`
//!
//! Resources:
//! - Apple's [glob(3)](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/glob.3.html)
//! - [glob.c of FreeBSD](https://github.com/freebsd/freebsd-src/blob/release/8.0.0/lib/libc/gen/glob.c),
//!   which Darwin's is based on

use super::fnmatch::{matches, FNM_NOESCAPE, FNM_PERIOD};
use crate::abi::GuestFunction;
use crate::dyld::{export_c_func, FunctionExports};
use crate::fs::{Fs, GuestPath};
use crate::mem::{guest_size_of, ConstPtr, GuestUSize, MutPtr, Ptr, SafeRead};
use crate::Environment;

type GlobFlagType = i32;
const GLOB_APPEND: GlobFlagType = 0x1;
const GLOB_DOOFFS: GlobFlagType = 0x2;
const GLOB_ERR: GlobFlagType = 0x4;
const GLOB_MARK: GlobFlagType = 0x8;
const GLOB_NOCHECK: GlobFlagType = 0x10;
const GLOB_NOSORT: GlobFlagType = 0x20;
const GLOB_BRACE: GlobFlagType = 0x80;
const GLOB_MAGCHAR: GlobFlagType = 0x100;
const GLOB_NOMAGIC: GlobFlagType = 0x200;
const GLOB_QUOTE: GlobFlagType = 0x400;
const GLOB_TILDE: GlobFlagType = 0x800;
const GLOB_NOESCAPE: GlobFlagType = 0x2000;

const GLOB_NOSPACE: i32 = -1;
const GLOB_NOMATCH: i32 = -3;

/// Sanity cap on the size of the results list (reserved slots included).
/// A guest-supplied `gl_offs` (with GLOB_DOOFFS) or a garbage `gl_pathc`
/// (with GLOB_APPEND) must not make us attempt an absurd allocation, which
/// could abort the process in the allocator.
const MAX_GLOB_RESULTS: u64 = 0x10_0000;

#[repr(C, packed)]
struct glob_t {
    gl_pathc: GuestUSize,
    gl_matchc: i32,
    gl_offs: GuestUSize,
    gl_flags: i32,
    gl_pathv: MutPtr<MutPtr<u8>>,
    gl_errfunc: GuestFunction,  // TODO
    gl_closedir: GuestFunction, // TODO
    gl_readdir: GuestFunction,  // TODO
    gl_opendir: GuestFunction,  // TODO
    gl_lstat: GuestFunction,    // TODO
    gl_stat: GuestFunction,     // TODO
}
unsafe impl SafeRead for glob_t {}

fn is_magic(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

/// The patterns that `{a,b}` stands for.
fn expand_braces(pattern: &str) -> Vec<String> {
    let bytes = pattern.as_bytes();
    // "{}" is left alone, for `find`.
    let Some(start) = (0..bytes.len()).find(|&i| bytes[i] == b'{' && bytes.get(i + 1) != Some(&b'}'))
    else {
        return vec![pattern.to_owned()];
    };
    let (mut depth, mut from, mut choices) = (0, start + 1, Vec::new());
    for i in start..bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b',' if depth == 1 => {
                choices.push(&pattern[from..i]);
                from = i + 1;
            }
            b'}' if depth == 1 => {
                choices.push(&pattern[from..i]);
                let (before, after) = (&pattern[..start], &pattern[i + 1..]);
                return choices
                    .iter()
                    .flat_map(|choice| expand_braces(&format!("{before}{choice}{after}")))
                    .collect();
            }
            b'}' => depth -= 1,
            _ => (),
        }
    }
    vec![pattern.to_owned()]
}

/// The existing paths that match a pattern without braces.
fn find_paths(fs: &Fs, pattern: &str, flags: GlobFlagType) -> Vec<String> {
    let match_flags = match flags & GLOB_NOESCAPE {
        0 => FNM_PERIOD,
        _ => FNM_PERIOD | FNM_NOESCAPE,
    };
    let mut paths = vec![String::new()];
    let mut segments = pattern.split('/').enumerate().peekable();
    while let Some((i, segment)) = segments.next() {
        if i > 0 {
            paths.iter_mut().for_each(|path| path.push('/'));
        }
        if !is_magic(segment) {
            let mut chars = segment.chars();
            while let Some(c) = chars.next() {
                let c = match c {
                    '\\' if flags & GLOB_NOESCAPE == 0 => chars.next().unwrap_or(c),
                    _ => c,
                };
                paths.iter_mut().for_each(|path| path.push(c));
            }
            continue;
        }
        let is_last = segments.peek().is_none();
        let mut found = Vec::new();
        for path in &paths {
            let directory = if path.is_empty() { "." } else { path };
            let Ok(names) = fs.enumerate(GuestPath::new(directory)) else {
                continue;
            };
            for name in [".", ".."].into_iter().chain(names) {
                if !matches(segment.as_bytes(), name.as_bytes(), match_flags) {
                    continue;
                }
                let path = format!("{path}{name}");
                if is_last || fs.is_dir(GuestPath::new(&path)) {
                    found.push(path);
                }
            }
        }
        paths = found;
    }
    paths.retain(|path| {
        let guest_path = GuestPath::new(path);
        !path.is_empty()
            && fs.exists(guest_path)
            && (!path.ends_with('/') || fs.is_dir(guest_path))
    });
    if flags & GLOB_NOSORT == 0 {
        paths.sort();
    }
    if flags & GLOB_MARK != 0 {
        for path in &mut paths {
            if !path.ends_with('/') && fs.is_dir(GuestPath::new(path)) {
                path.push('/');
            }
        }
    }
    paths
}

fn glob(
    env: &mut Environment,
    pattern: ConstPtr<u8>,
    flags: GlobFlagType,
    err_func: GuestFunction,
    pglob: MutPtr<glob_t>,
) -> i32 {
    let pattern = String::from_utf8_lossy(env.mem.cstr_at(pattern)).into_owned();
    log_dbg!("glob({:?}, {:#x}, {:?}, {:?})", pattern, flags, err_func, pglob);
    // GLOB_ERR and the error function are for directories that can't be read,
    // which the emulated file system doesn't have.
    let unsupported = flags
        & !(GLOB_APPEND
            | GLOB_DOOFFS
            | GLOB_ERR
            | GLOB_MARK
            | GLOB_NOCHECK
            | GLOB_NOSORT
            | GLOB_BRACE
            | GLOB_NOMAGIC
            | GLOB_QUOTE
            | GLOB_TILDE
            | GLOB_NOESCAPE);
    if unsupported != 0 {
        log!("glob(): unsupported flags {:#x}, results may be incomplete", unsupported);
    }

    // Apps call globfree() also if there is no match, so this has to be valid
    // in any case.
    let mut result = env.mem.read(pglob);
    if flags & GLOB_APPEND == 0 {
        result.gl_pathc = 0;
        result.gl_pathv = Ptr::null();
        if flags & GLOB_DOOFFS == 0 {
            result.gl_offs = 0;
        }
    }
    result.gl_matchc = 0;
    result.gl_errfunc = err_func;
    result.gl_flags = flags & !GLOB_MAGCHAR;
    if is_magic(&pattern) {
        result.gl_flags |= GLOB_MAGCHAR;
    }
    env.mem.write(pglob, result);

    let patterns = if flags & GLOB_BRACE != 0 {
        expand_braces(&pattern)
    } else {
        vec![pattern.clone()]
    };
    let mut paths = Vec::new();
    for pattern in patterns {
        let home = pattern
            .strip_prefix('~')
            .filter(|rest| flags & GLOB_TILDE != 0 && (rest.is_empty() || rest.starts_with('/')));
        let pattern = match home {
            Some(rest) => format!("{}{rest}", env.fs.home_directory().as_str()),
            None => pattern,
        };
        paths.extend(find_paths(&env.fs, &pattern, flags));
    }
    let match_count = paths.len();
    if paths.is_empty() {
        let keep_pattern =
            flags & GLOB_NOCHECK != 0 || flags & GLOB_NOMAGIC != 0 && !is_magic(&pattern);
        if !keep_pattern {
            return GLOB_NOMATCH;
        }
        paths.push(pattern);
    }

    let mut result = env.mem.read(pglob);
    let old_count = u64::from(result.gl_offs) + u64::from(result.gl_pathc);
    let count = old_count + paths.len() as u64;
    if count > MAX_GLOB_RESULTS {
        log!("glob(): refusing huge result list ({} entries)", count);
        return GLOB_NOSPACE;
    }
    let list_size = (count as GuestUSize + 1) * guest_size_of::<MutPtr<u8>>();
    let list: MutPtr<MutPtr<u8>> = env.mem.calloc(list_size).cast();
    if !result.gl_pathv.is_null() {
        for i in 0..old_count as GuestUSize {
            let entry = env.mem.read(result.gl_pathv + i);
            env.mem.write(list + i, entry);
        }
        env.mem.free(result.gl_pathv.cast());
    }
    for (i, path) in paths.iter().enumerate() {
        let entry = env.mem.alloc_and_write_cstr(path.as_bytes());
        env.mem.write(list + (old_count as GuestUSize + i as GuestUSize), entry);
    }
    result.gl_matchc = match_count as i32;
    result.gl_pathc += paths.len() as GuestUSize;
    result.gl_pathv = list;
    env.mem.write(pglob, result);
    0
}

fn globfree(env: &mut Environment, pglob: MutPtr<glob_t>) {
    let mut result = env.mem.read(pglob);
    if result.gl_pathv.is_null() {
        return;
    }
    for i in 0..result.gl_pathc {
        let path = env.mem.read(result.gl_pathv + (result.gl_offs + i));
        env.mem.free(path.cast());
    }
    env.mem.free(result.gl_pathv.cast());
    result.gl_pathv = Ptr::null();
    env.mem.write(pglob, result);
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(glob(_, _, _, _)),
    export_c_func!(globfree(_)),
];
