use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr};
use unicode_segmentation::UnicodeSegmentation;
use crate::Environment;
use super::icu_converter::{ucnv_close, ucnv_convertEx, ucnv_open, ucnv_reset};
use super::icu_regex::{captures_from, compile, IcuRegexFlags};
use fancy_regex::Regex;
use std::collections::HashMap;
use std::sync::Mutex;

struct RegexState {
    re: Regex,
}

struct TextState {
    text: String,
    /// Where `uregex_findNext` continues.
    last_match_end_utf16: usize,
    /// The last match was empty, so the next one must start further on.
    last_match_was_empty: bool,
    // Границы захваченных групп в индексах UTF-16: (start, end)
    // -1 означает, что группа не найдена (например, опциональная)
    groups: Vec<(i32, i32)>,
}

lazy_static::lazy_static! {
    static ref UREGEX_MAP: Mutex<HashMap<u32, RegexState>> = Mutex::new(HashMap::new());
    static ref UREGEX_TEXT_MAP: Mutex<HashMap<u32, TextState>> = Mutex::new(HashMap::new());
    static ref BREAKS: Mutex<HashMap<u32, BreakIterator>> = Mutex::new(HashMap::new());
    static ref TEXTS: Mutex<HashMap<MutVoidPtr, (TextInput, bool)>> = Mutex::new(HashMap::new());
    static ref NEXT_HANDLE: Mutex<u32> = Mutex::new(0x9000_0000);
}

const U_ZERO_ERROR: i32 = 0;
const U_ILLEGAL_ARGUMENT_ERROR: i32 = 1;
const U_INDEX_OUTOFBOUNDS_ERROR: i32 = 8;
const U_BUFFER_OVERFLOW_ERROR: i32 = 15;
const U_REGEX_RULE_SYNTAX: i32 = 0x10301;
const U_REGEX_INVALID_STATE: i32 = 0x10302;

// URegexpFlag
const UREGEX_CASE_INSENSITIVE: u32 = 2;
const UREGEX_COMMENTS: u32 = 4;
const UREGEX_MULTILINE: u32 = 8;
const UREGEX_LITERAL: u32 = 16;
const UREGEX_DOTALL: u32 = 32;

fn set_status(env: &mut Environment, status: MutPtr<i32>, code: i32) {
    if !status.is_null() {
        env.mem.write(status, code);
    }
}

// --- ВСПОМОГАТЕЛЬНЫЕ ФУНКЦИИ ---

// Конвертация смещений из UTF-8 в UTF-16 (требуется архитектурой iOS)
fn utf8_to_utf16_index(s: &str, utf8_index: usize) -> i32 {
    if utf8_index > s.len() {
        return -1;
    }
    s[..utf8_index]
        .chars()
        .map(|c| c.len_utf16())
        .sum::<usize>() as i32
}

fn utf16_to_utf8_index(s: &str, utf16_index: usize) -> usize {
    let mut current_utf16 = 0;
    for (byte_idx, c) in s.char_indices() {
        if current_utf16 >= utf16_index {
            return byte_idx;
        }
        current_utf16 += c.len_utf16();
    }
    s.len()
}

// --- API ФУНКЦИИ ICU ---

#[allow(non_snake_case)]
pub fn uregex_open(
    env: &mut Environment,
    pattern: ConstPtr<u16>,
    pattern_length: i32,
    flags: u32,
    parse_error: MutPtr<i32>,
    status: MutPtr<i32>,
) -> u32 {
    let mut chars = Vec::new();
    let mut i = 0;
    loop {
        if pattern_length != -1 && i >= pattern_length {
            break;
        }
        let c: u16 = env.mem.read(pattern + (i as u32));
        if pattern_length == -1 && c == 0 {
            break;
        }
        chars.push(c);
        i += 1;
    }

    let pattern_str = String::from_utf16_lossy(&chars).replace('\0', "");
    if !status.is_null() {
        env.mem.write(status, U_ZERO_ERROR);
    }

    let compiled = compile(
        &pattern_str,
        IcuRegexFlags {
            case_insensitive: flags & UREGEX_CASE_INSENSITIVE != 0,
            comments: flags & UREGEX_COMMENTS != 0,
            dot_all: flags & UREGEX_DOTALL != 0,
            multiline: flags & UREGEX_MULTILINE != 0,
            literal: flags & UREGEX_LITERAL != 0,
        },
    );
    let re = match compiled {
        Ok(re) => re,
        Err(error) => {
            log!("uregex_open: cannot compile {:?}: {}", pattern_str, error);
            if !parse_error.is_null() {
                // UParseError { int32_t line, offset; UChar preContext[16],
                // postContext[16]; }
                env.mem.bytes_at_mut(parse_error.cast(), 8 + 64).fill(0);
                env.mem.write(parse_error, 1);
            }
            set_status(env, status, U_REGEX_RULE_SYNTAX);
            return 0;
        }
    };

    let mut map = UREGEX_MAP.lock().unwrap();
    let mut next_id = NEXT_HANDLE.lock().unwrap();
    let handle = *next_id;
    *next_id += 4;

    map.insert(handle, RegexState { re });
    handle
}

#[allow(non_snake_case)]
pub fn uregex_close(_env: &mut Environment, regexp: u32) {
    UREGEX_MAP.lock().unwrap().remove(&regexp);
    UREGEX_TEXT_MAP.lock().unwrap().remove(&regexp);
}

#[allow(non_snake_case)]
pub fn uregex_groupCount(env: &mut Environment, regexp: u32, status: MutPtr<i32>) -> i32 {
    if !status.is_null() {
        env.mem.write(status, U_ZERO_ERROR);
    }
    let map = UREGEX_MAP.lock().unwrap();
    if let Some(state) = map.get(&regexp) {
        // Честно считаем группы, скомпилированные движком (без учета 0-й
        // группы)
        state.re.captures_len().saturating_sub(1) as i32
    } else {
        if !status.is_null() {
            env.mem.write(status, 1);
        }
        0
    }
}

#[allow(non_snake_case)]
pub fn uregex_setText(
    env: &mut Environment,
    regexp: u32,
    text: ConstPtr<u16>,
    text_length: i32,
    status: MutPtr<i32>,
) {
    if !status.is_null() {
        env.mem.write(status, U_ZERO_ERROR);
    }

    let mut chars = Vec::new();
    let mut i = 0;
    loop {
        if text_length != -1 && i >= text_length {
            break;
        }
        let c: u16 = env.mem.read(text + (i as u32));
        if text_length == -1 && c == 0 {
            break;
        }
        chars.push(c);
        i += 1;
    }

    // Keep NULs: offsets count from the start of the caller's text.
    let text_str = String::from_utf16_lossy(&chars);

    let mut text_map = UREGEX_TEXT_MAP.lock().unwrap();
    text_map.insert(
        regexp,
        TextState {
            text: text_str,
            last_match_end_utf16: 0,
            last_match_was_empty: false,
            groups: Vec::new(),
        },
    );
}

// Поиск совпадений
#[allow(non_snake_case)]
pub fn uregex_find(
    env: &mut Environment,
    regexp: u32,
    start_index: i32,
    status: MutPtr<i32>,
) -> u32 {
    if !status.is_null() {
        env.mem.write(status, U_ZERO_ERROR);
    }

    let map = UREGEX_MAP.lock().unwrap();
    let mut text_map = UREGEX_TEXT_MAP.lock().unwrap();

    if let (Some(reg_state), Some(txt_state)) = (map.get(&regexp), text_map.get_mut(&regexp)) {
        let start_utf16 = if start_index == -1 {
            txt_state.last_match_end_utf16
        } else {
            start_index as usize
        };

        txt_state.groups.clear();
        let mut start_utf8 = utf16_to_utf8_index(&txt_state.text, start_utf16);
        if start_index == -1 && txt_state.last_match_was_empty {
            // Otherwise the same empty match is found forever.
            let Some(next) = txt_state.text[start_utf8..].chars().next() else {
                return 0;
            };
            start_utf8 += next.len_utf8();
        }
        let Some(captures) = captures_from(&reg_state.re, &txt_state.text, start_utf8) else {
            return 0;
        };
        // The groups for uregex_start() and uregex_end()
        txt_state.groups = (0..reg_state.re.captures_len())
            .map(|i| {
                captures.get(i).map_or((-1, -1), |group| {
                    (
                        utf8_to_utf16_index(&txt_state.text, group.start()),
                        utf8_to_utf16_index(&txt_state.text, group.end()),
                    )
                })
            })
            .collect();
        let (start, end) = txt_state.groups[0];
        txt_state.last_match_end_utf16 = end as usize;
        txt_state.last_match_was_empty = start == end;
        1
    } else {
        if !status.is_null() {
            env.mem.write(status, 1);
        }
        0
    }
}

/// The bounds of a capture group of the last match, (-1, -1) for a group that
/// took no part in it.
fn group_bounds(
    env: &mut Environment,
    regexp: u32,
    group_num: i32,
    status: MutPtr<i32>,
) -> (i32, i32) {
    let result = match UREGEX_TEXT_MAP.lock().unwrap().get(&regexp) {
        None => Err(U_REGEX_INVALID_STATE),
        Some(state) if state.groups.is_empty() => Err(U_REGEX_INVALID_STATE),
        Some(state) => usize::try_from(group_num)
            .ok()
            .and_then(|group| state.groups.get(group).copied())
            .ok_or(U_INDEX_OUTOFBOUNDS_ERROR),
    };
    set_status(env, status, result.err().unwrap_or(U_ZERO_ERROR));
    result.unwrap_or((-1, -1))
}

#[allow(non_snake_case)]
pub fn uregex_start(
    env: &mut Environment,
    regexp: u32,
    group_num: i32,
    status: MutPtr<i32>,
) -> i32 {
    group_bounds(env, regexp, group_num, status).0
}

#[allow(non_snake_case)]
pub fn uregex_end(env: &mut Environment, regexp: u32, group_num: i32, status: MutPtr<i32>) -> i32 {
    group_bounds(env, regexp, group_num, status).1
}

/// `int32_t u_strlen(const UChar *s)`
/// <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/ustring_8h.html>
pub fn u_strlen(env: &mut Environment, string: ConstPtr<u16>) -> i32 {
    let mut length = 0;
    while env.mem.read(string + length) != 0 {
        length += 1;
    }
    length as i32
}

/// `const char *u_errorName(UErrorCode code)`
/// <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/utypes_8h.html>
#[allow(non_snake_case)]
pub fn u_errorName(env: &mut Environment, code: i32) -> ConstPtr<u8> {
    let name: &'static [u8] = match code {
        U_ZERO_ERROR => b"U_ZERO_ERROR",
        U_ILLEGAL_ARGUMENT_ERROR => b"U_ILLEGAL_ARGUMENT_ERROR",
        2 => b"U_MISSING_RESOURCE_ERROR",
        3 => b"U_INVALID_FORMAT_ERROR",
        4 => b"U_FILE_ACCESS_ERROR",
        5 => b"U_INTERNAL_PROGRAM_ERROR",
        6 => b"U_MESSAGE_PARSE_ERROR",
        7 => b"U_MEMORY_ALLOCATION_ERROR",
        U_INDEX_OUTOFBOUNDS_ERROR => b"U_INDEX_OUTOFBOUNDS_ERROR",
        9 => b"U_PARSE_ERROR",
        10 => b"U_INVALID_CHAR_FOUND",
        11 => b"U_TRUNCATED_CHAR_FOUND",
        12 => b"U_ILLEGAL_CHAR_FOUND",
        U_BUFFER_OVERFLOW_ERROR => b"U_BUFFER_OVERFLOW_ERROR",
        16 => b"U_UNSUPPORTED_ERROR",
        0x10300 => b"U_REGEX_INTERNAL_ERROR",
        U_REGEX_RULE_SYNTAX => b"U_REGEX_RULE_SYNTAX",
        U_REGEX_INVALID_STATE => b"U_REGEX_INVALID_STATE",
        _ => b"[BOGUS UErrorCode]",
    };
    // The names are static strings, but they are only asked for when
    // something went wrong, so they are not worth a cache.
    env.mem.alloc_and_write_cstr(name).cast_const()
}

/// `int32_t uregex_reset(URegularExpression *regexp, int32_t index,
///     UErrorCode *status)`
///
/// Rewinds the matcher so the next `uregex_findNext` starts at `index`
/// (UTF-16 code units), and returns that index. Clears the groups of the
/// previous match.
/// <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/uregex_8h.html>
#[allow(non_snake_case)]
pub fn uregex_reset(
    env: &mut Environment,
    regexp: u32,
    index: i32,
    status: MutPtr<i32>,
) -> i32 {
    if !status.is_null() {
        env.mem.write(status, U_ZERO_ERROR);
    }
    let mut text_map = UREGEX_TEXT_MAP.lock().unwrap();
    let Some(txt_state) = text_map.get_mut(&regexp) else {
        if !status.is_null() {
            env.mem.write(status, 1); // U_ILLEGAL_ARGUMENT_ERROR
        }
        return -1;
    };
    let text_len = txt_state.text.encode_utf16().count() as i32;
    if index < 0 || index > text_len {
        if !status.is_null() {
            env.mem.write(status, 8); // U_INDEX_OUTOFBOUNDS_ERROR
        }
        return -1;
    }
    txt_state.last_match_end_utf16 = index as usize;
    txt_state.last_match_was_empty = false;
    txt_state.groups.clear();
    index
}

/// `UBool uregex_findNext(URegularExpression *regexp, UErrorCode *status)`
///
/// Finds the next match after the end of the previous one.
/// <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/uregex_8h.html>
#[allow(non_snake_case)]
pub fn uregex_findNext(env: &mut Environment, regexp: u32, status: MutPtr<i32>) -> u32 {
    uregex_find(env, regexp, -1, status)
}

/// `int32_t uregex_appendTail(URegularExpression *regexp, UChar **destBuf,
///     int32_t *destCapacity, UErrorCode *status)`
///
/// Appends the input text that follows the last match to `*destBuf` and
/// returns the number of UTF-16 code units appended (excluding the NUL).
/// As in ICU, a NULL `*destBuf` asks us to allocate a big-enough buffer, and
/// a caller-supplied buffer that is too small gets a truncated copy plus
/// `U_BUFFER_OVERFLOW_ERROR`.
/// <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/uregex_8h.html>
#[allow(non_snake_case)]
pub fn uregex_appendTail(
    env: &mut Environment,
    regexp: u32,
    dest_buf: MutPtr<MutPtr<u16>>,
    dest_capacity: MutPtr<i32>,
    status: MutPtr<i32>,
) -> i32 {
    if !status.is_null() {
        env.mem.write(status, U_ZERO_ERROR);
    }
    let Some((tail, required)) = ({
        let text_map = UREGEX_TEXT_MAP.lock().unwrap();
        text_map.get(&regexp).map(|txt_state| {
            let start_utf8 = utf16_to_utf8_index(&txt_state.text, txt_state.last_match_end_utf16);
            let tail: Vec<u16> = txt_state.text[start_utf8..].encode_utf16().collect();
            let required = tail.len() as i32;
            (tail, required)
        })
    }) else {
        if !status.is_null() {
            env.mem.write(status, 1); // U_ILLEGAL_ARGUMENT_ERROR
        }
        return 0;
    };
    if dest_buf.is_null() {
        if !status.is_null() {
            env.mem.write(status, 1); // U_ILLEGAL_ARGUMENT_ERROR
        }
        return required;
    }

    let existing = env.mem.read(dest_buf);
    let capacity = if dest_capacity.is_null() {
        0
    } else {
        env.mem.read(dest_capacity)
    };
    let buffer_capacity = if existing.is_null() {
        required + 1
    } else {
        capacity
    };
    // Keep one slot for the NUL terminator when the caller's buffer is too
    // small.
    let writable = if buffer_capacity >= required + 1 {
        required
    } else {
        (buffer_capacity - 1).max(0)
    };
    let buffer = if existing.is_null() {
        let buffer: MutPtr<u16> = env.mem.alloc((buffer_capacity as u32) * 2).cast();
        if !dest_capacity.is_null() {
            env.mem.write(dest_capacity, buffer_capacity);
        }
        buffer
    } else {
        existing
    };
    env.mem.write(dest_buf, buffer);

    // A zero-capacity caller buffer gets nothing written, not even the NUL.
    if buffer_capacity > 0 {
        let units = env.mem.bytes_at_mut(buffer.cast(), (writable as u32 + 1) * 2);
        for (i, unit) in tail.iter().take(writable as usize).enumerate() {
            units[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        let nul_at = (writable as usize) * 2;
        units[nul_at..nul_at + 2].copy_from_slice(&0u16.to_le_bytes());
    }

    if writable < required && !status.is_null() {
        env.mem.write(status, 15); // U_BUFFER_OVERFLOW_ERROR
    }
    required
}

struct BreakIterator {
    kind: i32,
    boundaries: Vec<i32>,
}

#[derive(Clone)]
enum TextInput {
    Utf8(String),
    Utf16(String),
}

fn new_break_points(kind: i32, text: &TextInput) -> Vec<i32> {
    let (text, utf8) = match text {
        TextInput::Utf8(text) => (text, true),
        TextInput::Utf16(text) => (text, false),
    };
    let boundaries: Vec<usize> = match kind {
        0 => text.grapheme_indices(true).map(|(i, _)| i).collect(),
        1 => text.split_word_bound_indices().map(|(i, _)| i).collect(),
        2 => unicode_linebreak::linebreaks(text).map(|(i, _)| i).collect(),
        3 => text.split_sentence_bound_indices().map(|(i, _)| i).collect(),
        _ => Vec::new(),
    };
    let mut offsets = vec![0];
    let mut last = 0;
    let mut offset = 0;
    for index in boundaries.into_iter().chain(std::iter::once(text.len())) {
        offset += if utf8 {
            (index - last) as i32
        } else {
            text[last..index].encode_utf16().count() as i32
        };
        if Some(&offset) != offsets.last() { offsets.push(offset); }
        last = index;
    }
    offsets
}

fn read_icu_utf16(env: &Environment, text: ConstPtr<u16>, length: i32) -> Vec<u16> {
    if text.is_null() { return Vec::new(); }
    if length >= 0 {
        (0..length as u32).map(|i| env.mem.read(text + i)).collect()
    } else {
        (0..).map(|i| env.mem.read(text + i)).take_while(|&c| c != 0).collect()
    }
}

fn icu_failed(env: &Environment, status: MutPtr<i32>) -> bool {
    status.is_null() || env.mem.read(status) > 0
}

fn write_icu_utf16(env: &mut Environment, out: MutPtr<u16>, cap: i32, data: &[u16], status: MutPtr<i32>) -> i32 {
    if cap < 0 || (cap > 0 && out.is_null()) {
        env.mem.write(status, 1i32); // U_ILLEGAL_ARGUMENT_ERROR
        return 0;
    }
    let len = data.len() as i32;
    for (i, &unit) in data.iter().take(cap as usize).enumerate() {
        env.mem.write(out + i as u32, unit);
    }
    if cap > len {
        env.mem.write(out + len as u32, 0u16);
    } else if cap < len {
        env.mem.write(status, 15i32); // U_BUFFER_OVERFLOW_ERROR
    } else if len != 0 {
        env.mem.write(status, -124i32); // U_STRING_NOT_TERMINATED_WARNING
    }
    len
}

fn ubrk_open(env: &mut Environment, kind: i32, _locale: ConstPtr<u8>, text: ConstPtr<u16>, len: i32, status: MutPtr<i32>) -> u32 {
    if icu_failed(env, status) { return 0; }
    if !(0..=3).contains(&kind) || len < -1 {
        env.mem.write(status, 1i32);
        return 0;
    }
    let input = TextInput::Utf16(String::from_utf16_lossy(&read_icu_utf16(env, text, len)));
    let mut next = NEXT_HANDLE.lock().unwrap();
    let handle = *next;
    *next += 1;
    BREAKS.lock().unwrap().insert(handle, BreakIterator { kind, boundaries: new_break_points(kind, &input) });
    handle
}

fn ubrk_close(_env: &mut Environment, iterator: u32) {
    BREAKS.lock().unwrap().remove(&iterator);
}

fn ubrk_following(_env: &mut Environment, iterator: u32, offset: i32) -> i32 {
    let map = BREAKS.lock().unwrap();
    let Some(iter) = map.get(&iterator) else { return -1; };
    let index = iter.boundaries.partition_point(|&boundary| boundary <= offset);
    iter.boundaries.get(index).copied().unwrap_or(-1)
}

fn ubrk_preceding(_env: &mut Environment, iterator: u32, offset: i32) -> i32 {
    let map = BREAKS.lock().unwrap();
    let Some(iter) = map.get(&iterator) else { return -1; };
    let index = iter.boundaries.partition_point(|&boundary| boundary < offset);
    index.checked_sub(1).and_then(|i| iter.boundaries.get(i)).copied().unwrap_or(-1)
}

fn ubrk_setText(env: &mut Environment, iterator: u32, text: ConstPtr<u16>, len: i32, status: MutPtr<i32>) {
    if icu_failed(env, status) { return; }
    let input = TextInput::Utf16(String::from_utf16_lossy(&read_icu_utf16(env, text, len)));
    if let Some(iter) = BREAKS.lock().unwrap().get_mut(&iterator) {
        iter.boundaries = new_break_points(iter.kind, &input);
    } else {
        env.mem.write(status, 1i32);
    }
}

fn utext_openUTF8(env: &mut Environment, handle: MutVoidPtr, text: ConstPtr<u8>, len: i64, status: MutPtr<i32>) -> MutVoidPtr {
    if icu_failed(env, status) { return MutVoidPtr::null(); }
    if text.is_null() || !(-1..=i64::from(u32::MAX)).contains(&len) {
        env.mem.write(status, 1i32);
        return MutVoidPtr::null();
    }
    let bytes = if len < 0 { env.mem.cstr_at(text) } else { env.mem.bytes_at(text, len as u32) };
    let input = TextInput::Utf8(String::from_utf8_lossy(bytes).into_owned());
    let (handle, owned) = if handle.is_null() { (env.mem.alloc(4), true) } else { (handle, false) };
    let mut texts = TEXTS.lock().unwrap();
    // Reopening an ICU-allocated object keeps its original ownership.
    let owned = texts.get(&handle).is_some_and(|(_, was_owned)| *was_owned) || owned;
    texts.insert(handle, (input, owned));
    handle
}

fn utext_openUChars(env: &mut Environment, handle: MutVoidPtr, text: ConstPtr<u16>, len: i64, status: MutPtr<i32>) -> MutVoidPtr {
    if icu_failed(env, status) { return MutVoidPtr::null(); }
    if text.is_null() || !(-1..=i64::from(i32::MAX)).contains(&len) {
        env.mem.write(status, 1i32);
        return MutVoidPtr::null();
    }
    let input = TextInput::Utf16(String::from_utf16_lossy(&read_icu_utf16(env, text, len as i32)));
    let (handle, owned) = if handle.is_null() { (env.mem.alloc(4), true) } else { (handle, false) };
    let mut texts = TEXTS.lock().unwrap();
    let owned = texts.get(&handle).is_some_and(|(_, was_owned)| *was_owned) || owned;
    texts.insert(handle, (input, owned));
    handle
}

fn utext_close(env: &mut Environment, handle: MutVoidPtr) -> MutVoidPtr {
    if let Some((_, true)) = TEXTS.lock().unwrap().remove(&handle) {
        env.mem.free(handle);
        MutVoidPtr::null()
    } else {
        handle
    }
}

fn ubrk_setUText(env: &mut Environment, iterator: u32, text: MutVoidPtr, status: MutPtr<i32>) {
    if icu_failed(env, status) { return; }
    let input = TEXTS.lock().unwrap().get(&text).map(|(text, _)| text.clone());
    let mut breaks = BREAKS.lock().unwrap();
    match (breaks.get_mut(&iterator), input) {
        (Some(iter), Some(input)) => iter.boundaries = new_break_points(iter.kind, &input),
        _ => env.mem.write(status, 1i32),
    }
}

fn unorm2_getNFCInstance(env: &mut Environment, status: MutPtr<i32>) -> u32 {
    if icu_failed(env, status) { 0 } else { 1 }
}

fn unorm2_normalize(env: &mut Environment, normalizer: u32, text: ConstPtr<u16>, len: i32,
    out: MutPtr<u16>, cap: i32, status: MutPtr<i32>) -> i32 {
    if icu_failed(env, status) { return 0; }
    if normalizer != 1 {
        env.mem.write(status, 1i32);
        return 0;
    }
    let units = read_icu_utf16(env, text, len);
    let nfc = icu_normalizer::ComposingNormalizerBorrowed::new_nfc();
    write_icu_utf16(env, out, cap, &nfc.normalize_utf16(&units), status)
}

fn unorm2_hasBoundaryBefore(_env: &mut Environment, normalizer: u32, character: i32) -> u8 {
    let Some(character) = char::from_u32(character as u32) else { return 0; };
    let class = icu_normalizer::properties::CanonicalCombiningClassMapBorrowed::new().get_u8(character);
    let is_hangul_backward = matches!(character as u32, 0x1161..=0x1175 | 0x11a8..=0x11c2);
    u8::from(normalizer == 1 && class == 0 && !is_hangul_backward)
}

fn unorm2_spanQuickCheckYes(env: &mut Environment, normalizer: u32, text: ConstPtr<u16>, len: i32, status: MutPtr<i32>) -> i32 {
    if icu_failed(env, status) { return 0; }
    if normalizer != 1 {
        env.mem.write(status, 1i32);
        return 0;
    }
    let units = read_icu_utf16(env, text, len);
    let nfc = icu_normalizer::ComposingNormalizerBorrowed::new_nfc();
    if nfc.is_normalized_utf16(&units) { return units.len() as i32; }
    let mut boundary = 0;
    for (index, &unit) in units.iter().enumerate() {
        if unorm2_hasBoundaryBefore(env, normalizer, i32::from(unit)) != 0 {
            if !nfc.is_normalized_utf16(&units[..index]) { break; }
            boundary = index;
        }
    }
    boundary as i32
}

fn u_strToUpper(env: &mut Environment, out: MutPtr<u16>, cap: i32, text: ConstPtr<u16>,
    len: i32, locale: ConstPtr<u8>, status: MutPtr<i32>) -> i32 {
    if icu_failed(env, status) { return 0; }
    let mut text = String::from_utf16_lossy(&read_icu_utf16(env, text, len));
    if is_turkic(env, locale) { text = text.replace('i', "İ"); }
    write_icu_utf16(env, out, cap, &text.to_uppercase().encode_utf16().collect::<Vec<_>>(), status)
}

fn u_strToLower(env: &mut Environment, out: MutPtr<u16>, cap: i32, text: ConstPtr<u16>,
    len: i32, locale: ConstPtr<u8>, status: MutPtr<i32>) -> i32 {
    if icu_failed(env, status) { return 0; }
    let mut text = String::from_utf16_lossy(&read_icu_utf16(env, text, len));
    if is_turkic(env, locale) { text = text.replace("I\u{307}", "i").replace('I', "ı").replace('İ', "i"); }
    write_icu_utf16(env, out, cap, &text.to_lowercase().encode_utf16().collect::<Vec<_>>(), status)
}

fn is_turkic(env: &Environment, locale: ConstPtr<u8>) -> bool {
    !locale.is_null() && env.mem.cstr_at_utf8(locale).is_ok_and(|name| {
        matches!(name.split(['-', '_', '@']).next(), Some("tr" | "az"))
    })
}

fn u_strToTitle(env: &mut Environment, out: MutPtr<u16>, cap: i32, text: ConstPtr<u16>,
    len: i32, _iterator: u32, locale: ConstPtr<u8>, status: MutPtr<i32>) -> i32 {
    if icu_failed(env, status) { return 0; }
    let input = String::from_utf16_lossy(&read_icu_utf16(env, text, len));
    let turkic = is_turkic(env, locale);
    let mut output = String::new();
    for word in input.split_word_bounds() {
        let mut tail = word.char_indices();
        if let Some((index, first)) = tail.find(|&(_, c)| c.is_alphabetic()) {
            output.push_str(&word[..index]);
            if turkic && first == 'i' { output.push('İ'); } else { output.extend(first.to_uppercase()); }
            let remainder = &word[index + first.len_utf8()..];
            if turkic {
                output.push_str(&remainder.replace('I', "ı").replace('İ', "i").to_lowercase());
            } else {
                output.push_str(&remainder.to_lowercase());
            }
        } else {
            output.push_str(word);
        }
    }
    write_icu_utf16(env, out, cap, &output.encode_utf16().collect::<Vec<_>>(), status)
}

// Keep host ICU pointers out of the guest ABI. The embedded Unicode data
// is platform-independent (including Android) and loaded by property/block.
#[path = "libicucore_data.rs"]
mod unicode_data;

fn u_getNumericValue(_env: &mut Environment, c: i32) -> f64 {
    unicode_data::numeric(c as u32)
}
fn u_charAge(env: &mut Environment, c: i32, version: MutPtr<u8>) {
    if version.is_null() { return; }
    for (i, v) in unicode_data::age(c as u32).into_iter().enumerate() {
        env.mem.write(version + i as u32, v);
    }
}
fn u_getIntPropertyValue(_env: &mut Environment, c: i32, property: i32) -> i32 {
    unicode_data::property(c as u32, property)
}
fn u_hasBinaryProperty(_env: &mut Environment, c: i32, property: i32) -> u8 {
    u8::from((0..0x1000).contains(&property) && unicode_data::property(c as u32, property) != 0)
}
fn u_charName(env: &mut Environment, c: i32, choice: i32, out: MutPtr<u8>, capacity: i32, status: MutPtr<i32>) -> i32 {
    if icu_failed(env, status) { return 0; }
    if !(0..=0x10ffff).contains(&c) || !(0..=3).contains(&choice) || capacity < 0 || (capacity > 0 && out.is_null()) {
        env.mem.write(status, 1i32);
        return 0;
    }
    let name = match choice {
        0 | 2 => unicode_data::name(c as u32),
        // Unicode 1.0 names and name aliases are not included in this data.
        _ => None,
    };
    let name = name.unwrap_or_default();
    let len = name.len() as i32;
    for (i, byte) in name.bytes().take(capacity as usize).enumerate() {
        env.mem.write(out + i as u32, byte);
    }
    if capacity > len {
        env.mem.write(out + len as u32, 0u8);
    } else if capacity < len {
        env.mem.write(status, 15i32);
    } else if len != 0 {
        env.mem.write(status, -124i32);
    }
    len
}

// The caller has already consumed the lead byte. Stop before the first
// invalid continuation so a subsequent U8_NEXT can process it.
// https://github.com/unicode-org/icu/blob/main/icu4c/source/common/utf_impl.cpp
fn decode_utf8_tail(lead: i32, strict: i8, mut next: impl FnMut() -> Option<u8>) -> (i32, i32) {
    let error = |count: i32| {
        let value = match strict {
            -3 => 0xfffd,
            ..=-1 => -1,
            _ => [0x15, 0x9f, 0xffff, 0x10ffff][count as usize],
        };
        (value, count)
    };
    let (mut cp, count) = match lead {
        0xc2..=0xdf => (lead & 31, 1),
        0xe0..=0xef => (lead & 15, 2),
        0xf0..=0xf4 => (lead & 7, 3),
        _ => return error(0),
    };
    for i in 0..count {
        let Some(byte @ 0x80..=0xbf) = next() else {
            return error(i);
        };
        if i == 0 && match lead {
            0xe0 => byte < 0xa0,
            0xed => strict != -2 && byte >= 0xa0,
            0xf0 => byte < 0x90,
            0xf4 => byte >= 0x90,
            _ => false,
        } {
            return error(0);
        }
        cp = (cp << 6) | i32::from(byte & 63);
    }
    if strict > 0 && ((0xfdd0..=0xfdef).contains(&cp) || cp & 0xffff >= 0xfffe) {
        return error(count);
    }
    (cp, count)
}

fn utf8_nextCharSafeBody(
    env: &mut Environment,
    bytes: ConstPtr<u8>,
    index: MutPtr<i32>,
    length: i32,
    lead: i32,
    strict: i8,
) -> i32 {
    let start = env.mem.read(index);
    let mut pos = start;
    let (cp, used) = decode_utf8_tail(lead, strict, || {
        if pos < 0 || pos == i32::MAX || (length >= 0 && pos >= length) {
            return None;
        }
        let byte = env.mem.read(bytes + pos as u32);
        pos += 1;
        Some(byte)
    });
    env.mem.write(index, start + used);
    cp
}

#[test]
fn utf8_tail_respects_boundaries_and_error_modes() {
    let decode = |lead, strict, bytes: &[u8]| {
        let mut iter = bytes.iter().copied();
        decode_utf8_tail(lead, strict, || iter.next())
    };
    assert_eq!(decode(0xf0, -1, &[0x9f, 0x98, 0x80]), (0x1f600, 3));
    assert_eq!(decode(0xf0, -1, &[0x9f, 0x98]), (-1, 2));
    assert_eq!(decode(0xe0, -3, &[0x80, 0x80]), (0xfffd, 0));
    assert_eq!(decode(0xed, -2, &[0xa0, 0x80]), (0xd800, 2));
    assert_eq!(decode(0xed, -1, &[0xa0, 0x80]), (-1, 0));
    assert_eq!(decode(0xe2, -3, &[0x82, b'x']), (0xfffd, 1));
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(utf8_nextCharSafeBody(_, _, _, _, _)),
    export_c_func!(u_getNumericValue(_)),
    export_c_func!(u_charAge(_, _)),
    export_c_func!(u_getIntPropertyValue(_, _)),
    export_c_func!(u_hasBinaryProperty(_, _)),
    export_c_func!(u_charName(_, _, _, _, _)),
    export_c_func!(ubrk_open(_, _, _, _, _)),
    export_c_func!(ubrk_close(_)),
    export_c_func!(ubrk_following(_, _)),
    export_c_func!(ubrk_preceding(_, _)),
    export_c_func!(ubrk_setText(_, _, _, _)),
    export_c_func!(ubrk_setUText(_, _, _)),
    export_c_func!(utext_openUTF8(_, _, _, _)),
    export_c_func!(utext_openUChars(_, _, _, _)),
    export_c_func!(utext_close(_)),
    export_c_func!(unorm2_getNFCInstance(_)),
    export_c_func!(unorm2_normalize(_, _, _, _, _, _)),
    export_c_func!(unorm2_hasBoundaryBefore(_, _)),
    export_c_func!(unorm2_spanQuickCheckYes(_, _, _, _)),
    export_c_func!(u_strToLower(_, _, _, _, _, _)),
    export_c_func!(u_strToUpper(_, _, _, _, _, _)),
    export_c_func!(u_strToTitle(_, _, _, _, _, _, _)),

    export_c_func!(u_strlen(_)),
    export_c_func!(u_errorName(_)),
    export_c_func!(ucnv_open(_, _)),
    export_c_func!(ucnv_close(_)),
    export_c_func!(ucnv_reset(_)),
    export_c_func!(ucnv_convertEx(_, _, _, _, _, _, _, _, _, _, _, _, _)),
    export_c_func!(uregex_open(_, _, _, _, _)),
    export_c_func!(uregex_close(_)),
    export_c_func!(uregex_groupCount(_, _)),
    export_c_func!(uregex_setText(_, _, _, _)),
    export_c_func!(uregex_find(_, _, _)),
    export_c_func!(uregex_findNext(_, _)),
    export_c_func!(uregex_reset(_, _, _)),
    export_c_func!(uregex_appendTail(_, _, _, _)),
    export_c_func!(uregex_start(_, _, _)),
    export_c_func!(uregex_end(_, _, _)),
];

pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/libicucore.A.dylib",
    aliases: &["/usr/lib/libicucore.dylib"],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};
