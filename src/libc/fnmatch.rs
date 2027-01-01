/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `fnmatch.h` — filename pattern matching.

use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::ConstPtr;
use crate::Environment;

// fnmatch() return value on no match
const FNM_NOMATCH: i32 = 1;

// fnmatch() flags, which have other values in Linux.
/// Backslashes are ordinary characters.
pub(super) const FNM_NOESCAPE: i32 = 0x1;
/// A slash must be matched by a slash.
const FNM_PATHNAME: i32 = 0x2;
/// A period at the start must be matched by a period.
pub(super) const FNM_PERIOD: i32 = 0x4;
/// Ignore everything from a slash on, after a match.
const FNM_LEADING_DIR: i32 = 0x8;
const FNM_CASEFOLD: i32 = 0x10;

/// Supports `*`, `?`, `[...]`, `[!...]`, `[a-z]` ranges and `\\` escapes.
/// <https://github.com/freebsd/freebsd-src/blob/release/8.0.0/lib/libc/gen/fnmatch.c>
pub(super) fn matches(pattern: &[u8], string: &[u8], flags: i32) -> bool {
    let fold = |c: u8| match flags & FNM_CASEFOLD {
        0 => c,
        _ => c.to_ascii_lowercase(),
    };
    let is_slash = |c: u8| c == b'/' && flags & FNM_PATHNAME != 0;
    let is_leading_period = |i: usize| {
        flags & FNM_PERIOD != 0
            && string.get(i) == Some(&b'.')
            && (i == 0 || is_slash(string[i - 1]))
    };

    let (mut p, mut s) = (0, 0);
    // Where to continue after the last star, if what follows doesn't match.
    let mut star: Option<(usize, usize)> = None;
    loop {
        let matched = match pattern.get(p) {
            None => {
                if s == string.len() || flags & FNM_LEADING_DIR != 0 && string[s] == b'/' {
                    return true;
                }
                false
            }
            Some(b'*') => {
                while pattern.get(p) == Some(&b'*') {
                    p += 1;
                }
                if is_leading_period(s) {
                    return false;
                }
                star = Some((p, s));
                continue;
            }
            Some(b'?') => {
                p += 1;
                let matched = s < string.len() && !is_slash(string[s]) && !is_leading_period(s);
                s += 1;
                matched
            }
            Some(b'[') if set_length(&pattern[p..], flags).is_some() => {
                let length = set_length(&pattern[p..], flags).unwrap();
                let set = &pattern[p + 1..p + length - 1];
                p += length;
                let matched = s < string.len()
                    && !is_slash(string[s])
                    && !is_leading_period(s)
                    && set_contains(set, fold(string[s]), flags, fold);
                s += 1;
                matched
            }
            Some(&c) => {
                let c = match pattern.get(p + 1) {
                    Some(&escaped) if c == b'\\' && flags & FNM_NOESCAPE == 0 => {
                        p += 1;
                        escaped
                    }
                    _ => c,
                };
                p += 1;
                let matched = s < string.len() && fold(string[s]) == fold(c);
                s += 1;
                matched
            }
        };
        if !matched {
            let Some((after_star, start)) = star else {
                return false;
            };
            if start >= string.len() || is_slash(string[start]) {
                return false;
            }
            star = Some((after_star, start + 1));
            (p, s) = (after_star, start + 1);
        }
    }
}

/// The length of the `[...]` that a pattern starts with, if it has an end.
fn set_length(pattern: &[u8], flags: i32) -> Option<usize> {
    let mut i = 1;
    if matches!(pattern.get(i), Some(b'!' | b'^')) {
        i += 1;
    }
    // A bracket that comes first is a member.
    let first = i;
    loop {
        match *pattern.get(i)? {
            b']' if i > first => return Some(i + 1),
            b'\\' if flags & FNM_NOESCAPE == 0 => i += 2,
            _ => i += 1,
        }
    }
}

fn set_contains(set: &[u8], c: u8, flags: i32, fold: impl Fn(u8) -> u8) -> bool {
    let (set, negate) = match set {
        [b'!' | b'^', rest @ ..] => (rest, true),
        _ => (set, false),
    };
    let mut members = set.iter().copied().peekable();
    let mut found = false;
    let is_escape = |member| member == b'\\' && flags & FNM_NOESCAPE == 0;
    while let Some(mut from) = members.next() {
        if is_escape(from) {
            from = members.next().unwrap_or(from);
        }
        let mut to = from;
        let mut range = members.clone();
        if range.next() == Some(b'-') {
            if let Some(end) = range.next() {
                to = if is_escape(end) { range.next().unwrap_or(end) } else { end };
                members = range;
            }
        }
        found |= (fold(from)..=fold(to)).contains(&c);
    }
    found != negate
}

fn fnmatch(
    env: &mut Environment,
    pattern: ConstPtr<u8>,
    string: ConstPtr<u8>,
    flags: i32,
) -> i32 {
    let pat = env.mem.cstr_at(pattern);
    let s = env.mem.cstr_at(string);
    log_dbg!(
        "fnmatch({:?}, {:?}, {:#x})",
        std::str::from_utf8(pat),
        std::str::from_utf8(s),
        flags
    );
    if matches(pat, s, flags) {
        0
    } else {
        FNM_NOMATCH
    }
}

pub const FUNCTIONS: FunctionExports = &[export_c_func!(fnmatch(_, _, _))];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_like_on_bsd() {
        for (pattern, string, flags, expected) in [
            ("*.png", "a.png", 0, true),
            ("a*b*c", "axxbxxbc", 0, true),
            ("a*b*c", "axxbxxb", 0, false),
            ("[!a-c]x", "dx", 0, true),
            ("[a-c]x", "dx", 0, false),
            ("[]a]", "]", 0, true),
            ("[a", "[a", 0, true),
            ("\\*", "*", 0, true),
            ("\\*", "a", 0, false),
            ("\\*", "\\a", FNM_NOESCAPE, true),
            ("*", "a/b", 0, true),
            ("*", "a/b", FNM_PATHNAME, false),
            ("a?b", "a/b", FNM_PATHNAME, false),
            ("*", ".hidden", FNM_PERIOD, false),
            (".*", ".hidden", FNM_PERIOD, true),
            ("*/*", "a/.b", FNM_PERIOD, true),
            ("*/*", "a/.b", FNM_PERIOD | FNM_PATHNAME, false),
            ("a", "a/b", FNM_LEADING_DIR, true),
            ("A[B-C]", "ab", FNM_CASEFOLD, true),
        ] {
            assert_eq!(
                matches(pattern.as_bytes(), string.as_bytes(), flags),
                expected,
                "{pattern} {string} {flags}"
            );
        }
    }
}
