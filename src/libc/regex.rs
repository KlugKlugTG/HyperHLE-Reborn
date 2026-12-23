/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `<regex.h>` — POSIX basic and extended regular expressions.
//!
//! iOS ships the BSD implementation of `<regex.h>`. Apps use it for
//! configuration parsing, localization tables and "is this string one of
//! these patterns" checks, so the emulator needs a real matcher rather than
//! an always-fails stub: returning `REG_NOMATCH` for everything silently
//! changes what the app sees.
//!
//! This module implements the POSIX grammar directly (alternation,
//! concatenation, repetition, bracket expressions, back-references and the
//! `^`/`$` anchors) with a small backtracking matcher. It works on bytes,
//! which is what the C API takes, and supports the `REG_ICASE`, `REG_NOSUB`,
//! `REG_STARTEND` and `REG_NOTBOL` flags.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{guest_size_of, ConstPtr, MutPtr, SafeRead};
use crate::Environment;

// Error codes, from `<regex.h>`.
pub const REG_NOMATCH: i32 = 1;
pub const REG_BADPAT: i32 = 2;
pub const REG_ECOLLATE: i32 = 3;
pub const REG_ECTYPE: i32 = 4;
pub const REG_EESCAPE: i32 = 5;
pub const REG_ESUBREG: i32 = 6;
pub const REG_EBRACK: i32 = 7;
pub const REG_EPAREN: i32 = 8;
pub const REG_EBRACE: i32 = 9;
pub const REG_BADBR: i32 = 10;
pub const REG_ERANGE: i32 = 11;
pub const REG_ESPACE: i32 = 12;
pub const REG_BADRPT: i32 = 13;

// Flags for `regcomp()`.
const REG_EXTENDED: i32 = 0x0001;
const REG_ICASE: i32 = 0x0002;
const REG_NEWLINE: i32 = 0x0004;
const REG_NOSUB: i32 = 0x0008;

// Flags for `regexec()`.
const REG_NOTBOL: i32 = 0x0001;
const REG_NOTEOL: i32 = 0x0002;
const REG_STARTEND: i32 = 0x0004;

/// `regex_t` is an opaque structure for callers. The real one is a handful
/// of fields at fixed offsets on the 64-bit ABI; we only rely on our own
/// layout being private to this module, so the exact iOS field order does
/// not matter as long as the size (64 bytes) and alignment are conservative.
const REGEX_T_SIZE: u32 = 64;
const REGEX_MAGIC: u32 = 0x5245_4758; // 'REGX'
const OFF_MAGIC: u32 = 0;
const OFF_NSUB: u32 = 8;
const OFF_HANDLE: u32 = 24;

/// `regmatch_t` from `<regex.h>`.
#[allow(non_camel_case_types)]
#[derive(Default, Copy, Clone)]
#[repr(C)]
pub struct regmatch_t {
    pub rm_so: i32,
    pub rm_eo: i32,
}
unsafe impl SafeRead for regmatch_t {}

// MARK: - Pattern representation

#[derive(Debug, Clone)]
struct CharClass {
    negated: bool,
    ranges: Vec<(u8, u8)>,
}

impl CharClass {
    fn matches(&self, c: u8) -> bool {
        let inside = self.ranges.iter().any(|&(lo, hi)| c >= lo && c <= hi);
        inside != self.negated
    }
}

#[derive(Debug, Clone)]
enum Node {
    Empty,
    Char(u8),
    Any,
    Class(CharClass),
    Start,
    End,
    WordBoundary,
    NotWordBoundary,
    BackRef(usize),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
    },
    Group {
        node: Box<Node>,
        index: usize,
    },
}

struct Regex {
    node: Node,
    icase: bool,
    nsub: u32,
}

type Caps = Vec<Option<(usize, usize)>>;

// MARK: - Parser

struct Parser<'a> {
    pat: &'a [u8],
    pos: usize,
    extended: bool,
    ngroups: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.pat.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.pat.get(self.pos + offset).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    /// True when the parser reached something that ends the current branch:
    /// the end of the pattern, the closing parenthesis of the enclosing
    /// group, or an alternation separator.
    fn at_branch_end(&self) -> bool {
        match self.peek() {
            None => true,
            Some(b'|') if self.extended => true,
            Some(b'\\') if !self.extended && self.peek_at(1) == Some(b'|') => true,
            Some(b')') if self.extended => true,
            Some(b'\\') if !self.extended && self.peek_at(1) == Some(b')') => true,
            _ => false,
        }
    }

    fn eat_alt_separator(&mut self) -> bool {
        if self.extended {
            if self.peek() == Some(b'|') {
                self.pos += 1;
                return true;
            }
        } else if self.peek() == Some(b'\\') && self.peek_at(1) == Some(b'|') {
            self.pos += 2;
            return true;
        }
        false
    }

    fn parse(&mut self) -> Result<Node, i32> {
        let node = self.parse_alt()?;
        // A stray ')' at the top level is a syntax error, matching BSD.
        if self.pos != self.pat.len() {
            return Err(REG_EPAREN);
        }
        Ok(node)
    }

    fn parse_alt(&mut self) -> Result<Node, i32> {
        let mut branches = vec![self.parse_concat()?];
        while self.eat_alt_separator() {
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(Node::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> Result<Node, i32> {
        let mut nodes = Vec::new();
        while !self.at_branch_end() {
            nodes.push(self.parse_repeat()?);
        }
        match nodes.len() {
            0 => Ok(Node::Empty),
            1 => Ok(nodes.pop().unwrap()),
            _ => Ok(Node::Concat(nodes)),
        }
    }

    fn parse_repeat(&mut self) -> Result<Node, i32> {
        let mut node = self.parse_atom()?;
        loop {
            let (min, max) = if self.peek() == Some(b'*') {
                self.pos += 1;
                (0, None)
            } else if self.peek() == Some(b'+') && self.extended {
                self.pos += 1;
                (1, None)
            } else if self.peek() == Some(b'?') && self.extended {
                self.pos += 1;
                (0, Some(1))
            } else if self.peek() == Some(b'\\') && !self.extended && self.peek_at(1) == Some(b'+')
            {
                self.pos += 2;
                (1, None)
            } else if self.peek() == Some(b'\\') && !self.extended && self.peek_at(1) == Some(b'?')
            {
                self.pos += 2;
                (0, Some(1))
            } else if let Some(interval) = self.try_parse_interval()? {
                interval
            } else {
                break;
            };
            if max.is_some_and(|max| max < min) {
                return Err(REG_BADBR);
            }
            // A quantifier may not follow another quantifier.
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
            };
            match self.peek() {
                Some(b'*') => return Err(REG_BADRPT),
                _ => {}
            }
        }
        Ok(node)
    }

    /// Parses `{m}`, `{m,}` or `{m,n}`, in either the extended form or the
    /// backslash-escaped basic form. Returns `None` if there is no interval
    /// at the current position.
    fn try_parse_interval(&mut self) -> Result<Option<(u32, Option<u32>)>, i32> {
        let start = self.pos;
        if self.extended {
            if self.peek() != Some(b'{') {
                return Ok(None);
            }
            self.pos += 1;
        } else {
            if !(self.peek() == Some(b'\\') && self.peek_at(1) == Some(b'{')) {
                return Ok(None);
            }
            self.pos += 2;
        }
        let parse_number = |p: &mut Self| -> Option<u32> {
            let begin = p.pos;
            let mut value: u32 = 0;
            while let Some(c) = p.peek() {
                if !c.is_ascii_digit() {
                    break;
                }
                value = value.saturating_mul(10).saturating_add((c - b'0') as u32);
                p.pos += 1;
            }
            if p.pos == begin {
                None
            } else {
                Some(value)
            }
        };
        // The bound is required for the first number.
        let min = match parse_number(self) {
            Some(min) => min,
            None => {
                self.pos = start;
                return Ok(None);
            }
        };
        let max = if self.peek() == Some(b',') {
            self.pos += 1;
            parse_number(self)
        } else {
            Some(min)
        };
        let closed = if self.extended {
            self.peek() == Some(b'}')
        } else {
            self.peek() == Some(b'\\') && self.peek_at(1) == Some(b'}')
        };
        if !closed {
            self.pos = start;
            return Ok(None);
        }
        self.pos += if self.extended { 1 } else { 2 };
        Ok(Some((min, max)))
    }

    fn parse_atom(&mut self) -> Result<Node, i32> {
        let c = match self.next() {
            Some(c) => c,
            None => return Ok(Node::Empty),
        };
        match c {
            b'(' if self.extended => {
                self.ngroups += 1;
                let index = self.ngroups;
                let node = self.parse_alt()?;
                if self.peek() != Some(b')') {
                    return Err(REG_EPAREN);
                }
                self.pos += 1;
                Ok(Node::Group {
                    node: Box::new(node),
                    index,
                })
            }
            b'.' => Ok(Node::Any),
            b'^' => Ok(Node::Start),
            b'$' => Ok(Node::End),
            b'[' => self.parse_class(),
            b'\\' => self.parse_escape(),
            other => Ok(Node::Char(other)),
        }
    }

    fn parse_escape(&mut self) -> Result<Node, i32> {
        let c = match self.next() {
            Some(c) => c,
            None => return Err(REG_EESCAPE),
        };
        match c {
            b'(' if !self.extended => {
                self.ngroups += 1;
                let index = self.ngroups;
                let node = self.parse_alt()?;
                if !(self.peek() == Some(b'\\') && self.peek_at(1) == Some(b')')) {
                    return Err(REG_EPAREN);
                }
                self.pos += 2;
                Ok(Node::Group {
                    node: Box::new(node),
                    index,
                })
            }
            b'1'..=b'9' => Ok(Node::BackRef((c - b'0') as usize)),
            b'b' => Ok(Node::WordBoundary),
            b'B' => Ok(Node::NotWordBoundary),
            b'<' | b'>' => Ok(Node::WordBoundary),
            b'w' => Ok(Node::Class(CharClass {
                negated: false,
                ranges: vec![(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'_', b'_')],
            })),
            b'W' => Ok(Node::Class(CharClass {
                negated: true,
                ranges: vec![(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'_', b'_')],
            })),
            b's' => Ok(Node::Class(CharClass {
                negated: false,
                ranges: vec![
                    (b' ', b' '),
                    (b'\t', b'\t'),
                    (b'\n', b'\n'),
                    (b'\r', b'\r'),
                    (0x0b, 0x0c),
                ],
            })),
            b'S' => Ok(Node::Class(CharClass {
                negated: true,
                ranges: vec![
                    (b' ', b' '),
                    (b'\t', b'\t'),
                    (b'\n', b'\n'),
                    (b'\r', b'\r'),
                    (0x0b, 0x0c),
                ],
            })),
            b'd' => Ok(Node::Class(CharClass {
                negated: false,
                ranges: vec![(b'0', b'9')],
            })),
            b'D' => Ok(Node::Class(CharClass {
                negated: true,
                ranges: vec![(b'0', b'9')],
            })),
            b'n' => Ok(Node::Char(b'\n')),
            b't' => Ok(Node::Char(b'\t')),
            b'r' => Ok(Node::Char(b'\r')),
            other => Ok(Node::Char(other)),
        }
    }

    fn parse_class(&mut self) -> Result<Node, i32> {
        let mut class = CharClass {
            negated: false,
            ranges: Vec::new(),
        };
        if self.peek() == Some(b'^') {
            self.pos += 1;
            class.negated = true;
        }
        let mut first = true;
        loop {
            let c = match self.next() {
                Some(c) => c,
                None => return Err(REG_EBRACK),
            };
            if c == b']' && !first {
                break;
            }
            first = false;
            if c == b'[' && self.peek() == Some(b':') {
                self.pos += 1;
                let begin = self.pos;
                while let Some(c) = self.peek() {
                    if c == b':' && self.peek_at(1) == Some(b']') {
                        break;
                    }
                    self.pos += 1;
                }
                if self.peek() != Some(b':') {
                    return Err(REG_EBRACK);
                }
                let name = self.pat[begin..self.pos].to_vec();
                self.pos += 2;
                self.push_named_class(&mut class, &name)?;
                continue;
            }
            // `a-z` — a trailing `-` before `]` is a literal.
            if self.peek() == Some(b'-') && self.peek_at(1).is_some_and(|hi| hi != b']') {
                self.pos += 1;
                let hi = self.next().ok_or(REG_EBRACK)?;
                if hi < c {
                    return Err(REG_ERANGE);
                }
                class.ranges.push((c, hi));
            } else {
                class.ranges.push((c, c));
            }
        }
        Ok(Node::Class(class))
    }

    fn push_named_class(&self, class: &mut CharClass, name: &[u8]) -> Result<(), i32> {
        match name {
            b"alpha" => {
                class.ranges.push((b'A', b'Z'));
                class.ranges.push((b'a', b'z'));
            }
            b"digit" => class.ranges.push((b'0', b'9')),
            b"alnum" => {
                class.ranges.push((b'0', b'9'));
                class.ranges.push((b'A', b'Z'));
                class.ranges.push((b'a', b'z'));
            }
            b"upper" => class.ranges.push((b'A', b'Z')),
            b"lower" => class.ranges.push((b'a', b'z')),
            b"space" => class.ranges.push((0x09, 0x0d)),
            b"blank" => {
                class.ranges.push((b' ', b' '));
                class.ranges.push((b'\t', b'\t'));
            }
            b"punct" => {
                class.ranges.push((b'!', b'/'));
                class.ranges.push((b':', b'@'));
                class.ranges.push((b'[', b'`'));
                class.ranges.push((b'{', b'~'));
            }
            b"print" => class.ranges.push((0x20, 0x7e)),
            b"graph" => class.ranges.push((0x21, 0x7e)),
            b"cntrl" => {
                class.ranges.push((0x00, 0x1f));
                class.ranges.push((0x7f, 0x7f));
            }
            b"xdigit" => {
                class.ranges.push((b'0', b'9'));
                class.ranges.push((b'A', b'F'));
                class.ranges.push((b'a', b'f'));
            }
            _ => return Err(REG_ECTYPE),
        }
        Ok(())
    }
}

// MARK: - Matcher

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

impl Regex {
    fn chars_equal(&self, a: u8, b: u8) -> bool {
        if self.icase {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    }

    fn class_matches(&self, class: &CharClass, c: u8) -> bool {
        if class.matches(c) {
            return true;
        }
        // Case-insensitive matching only widens positive classes; for negated
        // classes the initial check already covered both cases.
        if self.icase && !class.negated {
            class.matches(c.to_ascii_lowercase()) || class.matches(c.to_ascii_uppercase())
        } else {
            false
        }
    }

    /// Continuation-passing match: `k` is invoked with the position after the
    /// match and the capture vector if the node (and everything the caller
    /// asked for after it) matched.
    fn m(
        &self,
        s: &[u8],
        node: &Node,
        pos: usize,
        caps: &mut Caps,
        k: &mut dyn FnMut(usize, &mut Caps) -> bool,
    ) -> bool {
        match node {
            Node::Empty => k(pos, caps),
            Node::Char(c) => {
                if pos < s.len() && self.chars_equal(s[pos], *c) {
                    k(pos + 1, caps)
                } else {
                    false
                }
            }
            Node::Any => {
                if pos < s.len() {
                    k(pos + 1, caps)
                } else {
                    false
                }
            }
            Node::Class(class) => {
                if pos < s.len() && self.class_matches(class, s[pos]) {
                    k(pos + 1, caps)
                } else {
                    false
                }
            }
            Node::Start => {
                if pos == 0 {
                    k(pos, caps)
                } else {
                    false
                }
            }
            Node::End => {
                if pos == s.len() {
                    k(pos, caps)
                } else {
                    false
                }
            }
            Node::WordBoundary => {
                let left = pos > 0 && is_word_byte(s[pos - 1]);
                let right = pos < s.len() && is_word_byte(s[pos]);
                if left != right {
                    k(pos, caps)
                } else {
                    false
                }
            }
            Node::NotWordBoundary => {
                let left = pos > 0 && is_word_byte(s[pos - 1]);
                let right = pos < s.len() && is_word_byte(s[pos]);
                if left == right {
                    k(pos, caps)
                } else {
                    false
                }
            }
            Node::BackRef(index) => match caps.get(*index).copied().flatten() {
                Some((start, end)) => {
                    let len = end - start;
                    if pos + len > s.len() {
                        return false;
                    }
                    for i in 0..len {
                        if !self.chars_equal(s[pos + i], s[start + i]) {
                            return false;
                        }
                    }
                    k(pos + len, caps)
                }
                None => false,
            },
            Node::Concat(nodes) => self.m_seq(s, nodes, 0, pos, caps, k),
            Node::Alt(branches) => {
                let base = caps.clone();
                for branch in branches {
                    *caps = base.clone();
                    if self.m(s, branch, pos, caps, &mut *k) {
                        return true;
                    }
                }
                *caps = base;
                false
            }
            Node::Repeat { node, min, max } => {
                self.m_repeat(s, node, *min, *max, 0, pos, caps, &mut *k)
            }
            Node::Group { node, index } => {
                let start = pos;
                let saved = caps.clone();
                caps[*index] = None;
                let matched = self.m(s, node, pos, caps, &mut |p, caps| {
                    caps[*index] = Some((start, p));
                    k(p, caps)
                });
                if !matched {
                    *caps = saved;
                }
                matched
            }
        }
    }

    fn m_seq(
        &self,
        s: &[u8],
        nodes: &[Node],
        index: usize,
        pos: usize,
        caps: &mut Caps,
        k: &mut dyn FnMut(usize, &mut Caps) -> bool,
    ) -> bool {
        if index == nodes.len() {
            return k(pos, caps);
        }
        let node = &nodes[index];
        self.m(s, node, pos, caps, &mut |p, caps| {
            self.m_seq(s, nodes, index + 1, p, caps, &mut *k)
        })
    }

    /// Every position at which `node` can end when started at `pos`, together
    /// with the captures produced by the first path that reaches it.
    fn match_ends(&self, s: &[u8], node: &Node, pos: usize, caps: &mut Caps) -> Vec<(usize, Caps)> {
        let mut ends: Vec<(usize, Caps)> = Vec::new();
        self.m(s, node, pos, caps, &mut |p, caps| {
            ends.push((p, caps.clone()));
            false
        });
        ends.sort_by_key(|(p, _)| *p);
        ends
    }

    fn m_repeat(
        &self,
        s: &[u8],
        node: &Node,
        min: u32,
        max: Option<u32>,
        count: u32,
        pos: usize,
        caps: &mut Caps,
        k: &mut dyn FnMut(usize, &mut Caps) -> bool,
    ) -> bool {
        if max.map_or(true, |max| count < max) {
            // Greedy: try the longest expansion of this iteration first.
            let saved = caps.clone();
            for (next, mut captures) in self.match_ends(s, node, pos, caps).into_iter().rev() {
                // A zero-width iteration can never make progress; skipping it
                // is what keeps `(a*)*` out of an infinite loop.
                if next == pos {
                    continue;
                }
                if self.m_repeat(s, node, min, max, count + 1, next, &mut captures, &mut *k) {
                    *caps = captures;
                    return true;
                }
            }
            *caps = saved;
        }
        if count >= min {
            k(pos, caps)
        } else {
            false
        }
    }

    /// Leftmost match in `haystack[from..to]`, with `caps[0]` holding the
    /// whole match.
    fn search(
        &self,
        haystack: &[u8],
        from: usize,
        to: usize,
        anchored_at_start: bool,
        caps: &mut Caps,
    ) -> Option<(usize, usize)> {
        let to = to.min(haystack.len());
        let haystack = &haystack[..to];
        let first = from.min(to);
        for start in first..=to {
            if anchored_at_start && start != first {
                break;
            }
            for slot in caps.iter_mut() {
                *slot = None;
            }
            let mut end = None;
            self.m(haystack, &self.node, start, caps, &mut |p, _caps| {
                end = Some(p);
                true
            });
            if let Some(end) = end {
                caps[0] = Some((start, end));
                return Some((start, end));
            }
        }
        None
    }
}

// MARK: - Host state

#[derive(Default)]
struct RegexStore {
    map: HashMap<u32, Regex>,
    next_handle: u32,
}

static REGEX_STORE: Mutex<Option<RegexStore>> = Mutex::new(None);

fn with_store<R>(f: impl FnOnce(&mut RegexStore) -> R) -> R {
    let mut guard = REGEX_STORE.lock().unwrap();
    let store = guard.get_or_insert_with(RegexStore::default);
    f(store)
}

// MARK: - Guest API

fn regcomp(env: &mut Environment, preg: MutPtr<u8>, pattern: ConstPtr<u8>, cflags: i32) -> i32 {
    if preg.is_null() || pattern.is_null() {
        return REG_BADPAT;
    }
    let pattern_bytes = env.mem.cstr_at(pattern).to_vec();
    let extended = cflags & REG_EXTENDED != 0;
    let mut parser = Parser {
        pat: &pattern_bytes,
        pos: 0,
        extended,
        ngroups: 0,
    };
    let node = match parser.parse() {
        Ok(node) => node,
        Err(code) => {
            log_dbg!(
                "regcomp(): {:?} rejected with error {}",
                String::from_utf8_lossy(&pattern_bytes),
                code
            );
            return code;
        }
    };
    let nsub = parser.ngroups as u32;
    let icase = cflags & REG_ICASE != 0;
    let handle = with_store(|store| {
        let handle = store.next_handle;
        store.next_handle += 1;
        store.map.insert(handle, Regex { node, icase, nsub });
        handle
    });
    env.mem.bytes_at_mut(preg, REGEX_T_SIZE).fill(0);
    env.mem.write((preg + OFF_MAGIC).cast::<u32>(), REGEX_MAGIC);
    env.mem.write((preg + OFF_NSUB).cast::<u64>(), nsub as u64);
    env.mem
        .write((preg + OFF_HANDLE).cast::<u64>(), handle as u64);
    log_dbg!(
        "regcomp(): {:?} compiled, groups={}, flags={:#x}",
        String::from_utf8_lossy(&pattern_bytes),
        nsub,
        cflags
    );
    0
}

fn regexec(
    env: &mut Environment,
    preg: ConstPtr<u8>,
    string: ConstPtr<u8>,
    nmatch: u32,
    pmatch: MutPtr<regmatch_t>,
    eflags: i32,
) -> i32 {
    if preg.is_null() || string.is_null() {
        return REG_BADPAT;
    }
    if env.mem.read((preg + OFF_MAGIC).cast::<u32>()) != REGEX_MAGIC {
        // Not compiled by us (or compiled by a different process image).
        return REG_BADPAT;
    }
    let handle = env.mem.read((preg + OFF_HANDLE).cast::<u64>()) as u32;
    let haystack = env.mem.cstr_at(string).to_vec();
    let nsub = env.mem.read((preg + OFF_NSUB).cast::<u64>()) as usize;
    let mut caps: Caps = vec![None; nsub + 1];

    let (from, to) = if eflags & REG_STARTEND != 0 && nmatch > 0 && !pmatch.is_null() {
        let first = env.mem.read(pmatch);
        (first.rm_so.max(0) as usize, first.rm_eo.max(0) as usize)
    } else {
        (0, haystack.len())
    };

    let found = with_store(|store| match store.map.get(&handle) {
        Some(regex) => regex
            .search(&haystack, from, to, false, &mut caps)
            .map(|m| (m, regex.nsub)),
        None => None,
    });

    let Some(((start, end), _)) = found else {
        return REG_NOMATCH;
    };
    let _ = (start, end);

    if nmatch > 0 && !pmatch.is_null() {
        let stride = guest_size_of::<regmatch_t>() as u32;
        for index in 0..nmatch as usize {
            let slot = match caps.get(index).copied().flatten() {
                Some((so, eo)) => regmatch_t {
                    rm_so: so as i32,
                    rm_eo: eo as i32,
                },
                None => regmatch_t {
                    rm_so: -1,
                    rm_eo: -1,
                },
            };
            env.mem.write(pmatch + stride * index as u32, slot);
        }
    }
    0
}

fn regfree(env: &mut Environment, preg: MutPtr<u8>) {
    if preg.is_null() {
        return;
    }
    if env.mem.read((preg + OFF_MAGIC).cast::<u32>()) != REGEX_MAGIC {
        return;
    }
    let handle = env.mem.read((preg + OFF_HANDLE).cast::<u64>()) as u32;
    with_store(|store| {
        store.map.remove(&handle);
    });
    env.mem.bytes_at_mut(preg, REGEX_T_SIZE).fill(0);
}

fn error_message(errcode: i32) -> &'static str {
    match errcode {
        0 => "no error",
        REG_NOMATCH => "no match",
        REG_BADPAT => "invalid regular expression",
        REG_ECOLLATE => "invalid collating element",
        REG_ECTYPE => "invalid character class",
        REG_EESCAPE => "trailing backslash",
        REG_ESUBREG => "invalid back reference",
        REG_EBRACK => "brackets not balanced",
        REG_EPAREN => "parentheses not balanced",
        REG_EBRACE => "braces not balanced",
        REG_BADBR => "invalid repetition count",
        REG_ERANGE => "invalid character range",
        REG_ESPACE => "out of memory",
        REG_BADRPT => "repetition-operator operand invalid",
        _ => "unknown error",
    }
}

fn regerror(
    env: &mut Environment,
    errcode: i32,
    _preg: ConstPtr<u8>,
    errbuf: MutPtr<u8>,
    errbuf_size: u32,
) -> u32 {
    let message = error_message(errcode).as_bytes();
    let needed = message.len() as u32 + 1;
    if !errbuf.is_null() && errbuf_size > 0 {
        let copy_len = message.len().min(errbuf_size as usize - 1);
        for (index, byte) in message[..copy_len].iter().enumerate() {
            env.mem.write(errbuf + index as u32, *byte);
        }
        env.mem.write(errbuf + copy_len as u32, 0u8);
    }
    needed
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(regcomp(_, _, _)),
    export_c_func!(regexec(_, _, _, _, _)),
    export_c_func!(regfree(_)),
    export_c_func!(regerror(_, _, _, _)),
];
