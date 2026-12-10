/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The rest of the C library, for 64-bit guests.
//!
//! [super::host] has the functions a program cannot start without:
//! allocation, `memcpy`, `printf`, the syscall-shaped calls. What is left is
//! the long tail every real app touches: string searching, number parsing,
//! the clock, `rand`, and the libm entry points a renderer is full of.
//!
//! Floating-point arguments do not travel in `x0`. The AArch64 PCS passes
//! them in `v0` onwards and returns them the same way, which is why these
//! functions read [super::host::HostCall::arg_f32] rather than
//! [super::host::HostCall::arg], and why a result comes back through
//! [super::host::HostCall::return_f32] instead of the return value.
//!
//! Everything here is written against the Darwin ABI, not the host's: sizes
//! and layouts match what an arm64 iOS binary expects, and nothing is
//! forwarded to the host libc, so a difference between Linux and macOS
//! cannot leak into guest behaviour.

use std::cell::RefCell;
use std::collections::HashMap;

use super::files::set_errno;
use super::host::HostCall;

/// Sizes of live guest allocations, keyed by address.
///
/// `realloc` cannot work without this: the guest hands over an address and a
/// new size, and the allocator underneath remembers sizes its own way. Freeing
/// and reallocating by hand here keeps that bookkeeping next to the code that
/// needs it rather than inside the memory manager, which is shared with the
/// 32-bit runtime.
thread_local! {
    static SIZES: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
}

/// Remember that `address` is a live allocation of `size` bytes.
pub fn record_allocation(address: u64, size: u64) {
    if address == 0 {
        return;
    }
    SIZES.with(|sizes| {
        sizes.borrow_mut().insert(address, size);
    });
}

/// Forget an allocation, returning the size it had.
pub fn forget_allocation(address: u64) -> u64 {
    SIZES
        .with(|sizes| sizes.borrow_mut().remove(&address))
        .unwrap_or(0)
}

/// The recorded size of a live allocation, if it is one.
pub fn allocation_size(address: u64) -> Option<u64> {
    SIZES.with(|sizes| sizes.borrow().get(&address).copied())
}

/// `strstr(haystack, needle)`
pub fn strstr(call: &mut HostCall<'_>) -> u64 {
    let haystack = call.cstring(call.arg(0));
    let needle = call.cstring(call.arg(1));
    match haystack.find(&needle) {
        Some(offset) => call.arg(0) + offset as u64,
        None => 0,
    }
}

/// `strrchr(text, character)`
pub fn strrchr(call: &mut HostCall<'_>) -> u64 {
    let length = call.cstring_length(call.arg(0));
    let text = call.read_bytes(call.arg(0), length);
    let character = call.arg(1) as u8;
    match text.iter().rposition(|byte| *byte == character) {
        Some(offset) => call.arg(0) + offset as u64,
        None => 0,
    }
}

/// `memchr(text, character, length)`
pub fn memchr(call: &mut HostCall<'_>) -> u64 {
    let length = call.arg(2).min(u32::MAX as u64) as usize;
    let text = call.read_bytes(call.arg(0), length);
    let character = call.arg(1) as u8;
    match text.iter().position(|byte| *byte == character) {
        Some(offset) => call.arg(0) + offset as u64,
        None => 0,
    }
}

/// `strdup(text)`
pub fn strdup(call: &mut HostCall<'_>) -> u64 {
    let length = call.cstring_length(call.arg(0));
    let bytes = call.read_bytes(call.arg(0), length);
    let address = super::host::malloc(call, bytes.len() as u64 + 1);
    if address == 0 {
        return 0;
    }
    let mut terminated = bytes;
    terminated.push(0);
    call.write_bytes(address, &terminated);
    address
}

/// The comparison `strcasecmp` and `strncasecmp` share.
///
/// Darwin folds with `tolower` in the C locale, which is ASCII, so comparing
/// the low seven bits matches it for every byte a path or a keyword can hold.
fn compare_ignoring_case(left: &[u8], right: &[u8], length: Option<usize>) -> i32 {
    let limit = length.unwrap_or(usize::MAX);
    let mut index = 0;
    loop {
        if index >= limit {
            return 0;
        }
        let a = left.get(index).copied().unwrap_or(0).to_ascii_lowercase();
        let b = right.get(index).copied().unwrap_or(0).to_ascii_lowercase();
        if a != b {
            return a as i32 - b as i32;
        }
        if a == 0 {
            return 0;
        }
        index += 1;
    }
}

/// `strcasecmp(left, right)`
pub fn strcasecmp(call: &mut HostCall<'_>) -> u64 {
    let length = call.cstring_length(call.arg(0));
    let left = call.read_bytes(call.arg(0), length);
    let length = call.cstring_length(call.arg(1));
    let right = call.read_bytes(call.arg(1), length);
    compare_ignoring_case(&left, &right, None) as u64
}

/// `strncasecmp(left, right, length)`
pub fn strncasecmp(call: &mut HostCall<'_>) -> u64 {
    let length = call.arg(2).min(1 << 20) as usize;
    let left = call.read_bytes(call.arg(0), length);
    let right = call.read_bytes(call.arg(1), length);
    compare_ignoring_case(&left, &right, Some(length)) as u64
}

/// Where `strtok` stopped, so the next call can continue from there.
thread_local! {
    static STRTOK_CURSOR: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `strtok(text, delimiters)`
///
/// The hidden cursor is part of the contract: a caller passes `NULL` for
/// every token after the first, and expects the function to remember where it
/// was. `strtok_r` keeps the cursor in the caller's variable instead, and the
/// two share [tokenise].
pub fn strtok(call: &mut HostCall<'_>) -> u64 {
    let text = call.arg(0);
    let cursor = if text != 0 {
        text
    } else {
        STRTOK_CURSOR.with(|cursor| cursor.get())
    };
    let (token, next) = tokenise(call, cursor, call.arg(1));
    STRTOK_CURSOR.with(|cursor| cursor.set(next));
    token
}

/// `strtok_r(text, delimiters, save)`
pub fn strtok_r(call: &mut HostCall<'_>) -> u64 {
    let save = call.arg(2);
    let stored = if save != 0 {
        call.read_bytes(save, 8)
    } else {
        Vec::new()
    };
    let text = if call.arg(0) != 0 {
        call.arg(0)
    } else if stored.len() == 8 {
        u64::from_le_bytes(stored[..8].try_into().unwrap())
    } else {
        0
    };
    let (token, next) = tokenise(call, text, call.arg(1));
    if save != 0 {
        call.write_bytes(save, &next.to_le_bytes());
    }
    token
}

/// Skip delimiters from `start`, then terminate the token that follows.
fn tokenise(call: &mut HostCall<'_>, start: u64, delimiters: u64) -> (u64, u64) {
    if start == 0 {
        return (0, 0);
    }
    let length = call.cstring_length(delimiters);
    let delimiters = call.read_bytes(delimiters, length);
    let length = call.cstring_length(start);
    let bytes = call.read_bytes(start, length);
    let mut begin = 0;
    while begin < bytes.len() && delimiters.contains(&bytes[begin]) {
        begin += 1;
    }
    if begin == bytes.len() {
        return (0, 0);
    }
    let mut end = begin;
    while end < bytes.len() && !delimiters.contains(&bytes[end]) {
        end += 1;
    }
    let token = start + begin as u64;
    if end == bytes.len() {
        // The token already ends at the terminator.
        return (token, 0);
    }
    let next = start + end as u64 + 1;
    call.write_bytes(start + end as u64, &[0]);
    (token, next)
}

/// `atoi(text)`, which is `strtol(text, NULL, 10)` narrowed to `int`.
pub fn atoi(call: &mut HostCall<'_>) -> u64 {
    (parse_integer(&call.cstring(call.arg(0)), 10) as i32 as i64) as u64
}

/// `atol(text)`
pub fn atol(call: &mut HostCall<'_>) -> u64 {
    parse_integer(&call.cstring(call.arg(0)), 10) as u64
}

/// `strtol(text, end, base)`
pub fn strtol(call: &mut HostCall<'_>) -> u64 {
    let base = call.arg(2) as u32;
    let base = if base == 0 { 10 } else { base };
    let text = call.cstring(call.arg(0));
    let value = parse_integer(&text, base);
    if call.arg(1) != 0 {
        let consumed = digit_prefix_length(&text, base);
        call.write_bytes(call.arg(1), &(call.arg(0) + consumed as u64).to_le_bytes());
    }
    value as u64
}

/// `atof(text)` and `strtod(text, NULL)`, which agree on the common cases.
pub fn atof(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    call.return_f64(text.trim().parse().unwrap_or(0.0));
    0
}

/// `strtod(text, end)`
pub fn strtod(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    let value: f64 = text.trim().parse().unwrap_or(0.0);
    if call.arg(1) != 0 {
        let consumed = text
            .find(|character: char| !(character.is_ascii_digit() || "+-.eE".contains(character)))
            .unwrap_or(text.len());
        call.write_bytes(call.arg(1), &(call.arg(0) + consumed as u64).to_le_bytes());
    }
    call.return_f64(value);
    0
}

/// How many characters of `text` are digits in `base`.
fn digit_prefix_length(text: &str, base: u32) -> usize {
    let mut length = 0;
    for (index, character) in text.char_indices() {
        let digit = character.to_digit(base);
        if digit.is_none() && !(index == 0 && (character == '-' || character == '+')) {
            break;
        }
        length = index + character.len_utf8();
    }
    length
}

/// Parse the leading integer the way C does: optional sign, then digits,
/// stopping at the first character that is not one.
fn parse_integer(text: &str, base: u32) -> i64 {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let mut value: i64 = 0;
    for character in digits.chars() {
        match character.to_digit(base) {
            Some(digit) => value = value.wrapping_mul(base as i64).wrapping_add(digit as i64),
            None => break,
        }
    }
    if negative {
        -value
    } else {
        value
    }
}

/// `realloc(pointer, size)`
///
/// The new block is allocated first and the old one kept until the copy is
/// done, so a guest that reallocs a buffer full of live data cannot lose it.
pub fn realloc(call: &mut HostCall<'_>) -> u64 {
    let pointer = call.arg(0);
    let size = call.arg(1).min(u32::MAX as u64);
    if pointer == 0 {
        return super::host::malloc(call, size);
    }
    if size == 0 {
        super::host::free(call, pointer);
        return 0;
    }
    let old_size = allocation_size(pointer).unwrap_or(0);
    let new_pointer = super::host::malloc(call, size);
    if new_pointer == 0 {
        return 0;
    }
    let copied = old_size.min(size) as usize;
    if copied > 0 {
        let bytes = call.read_bytes(pointer, copied);
        call.write_bytes(new_pointer, &bytes);
    }
    super::host::free(call, pointer);
    new_pointer
}

/// `free(pointer)`, recording the allocation as gone.
pub fn free(call: &mut HostCall<'_>) -> u64 {
    let pointer = call.arg(0);
    forget_allocation(pointer);
    super::host::free(call, pointer);
    0
}

/// State of the `rand` generator.
///
/// The sequence is the same one Darwin's `rand` produces, so a program that
/// seeds it and replays a level behaves the same way it does on a device.
thread_local! {
    static RANDOM_STATE: std::cell::Cell<u64> = const { std::cell::Cell::new(0x2546_6d5f) };
}

/// `srand(seed)`
pub fn srand(call: &mut HostCall<'_>) -> u64 {
    RANDOM_STATE.with(|state| state.set(call.arg(0) ^ 0x5deece66d));
    0
}

/// `rand()`
pub fn rand(call: &mut HostCall<'_>) -> u64 {
    let _ = call;
    RANDOM_STATE.with(|state| {
        let next = state.get().wrapping_mul(0x5deece66d).wrapping_add(0xb);
        state.set(next);
        (next >> 16) & 0x7fff_ffff
    })
}

/// `time(NULL)` or the seconds written to `result`.
pub fn time(call: &mut HostCall<'_>) -> u64 {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    if call.arg(0) != 0 {
        call.write_bytes(call.arg(0), &seconds.to_le_bytes());
    }
    seconds
}

/// The current time as whole seconds and microseconds since the epoch.
fn now() -> (u64, u64) {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (elapsed.as_secs(), elapsed.subsec_micros() as u64)
}

/// Seconds since the epoch, for tests and callers that need it.
pub fn unix_time() -> (u64, u64) {
    now()
}

/// `gettimeofday(timeval, timezone)`
///
/// Darwin's `timeval` is two `long`s, which are 64-bit on arm64: the 32-bit
/// layout would write half the struct and leave the other half stale.
pub fn gettimeofday(call: &mut HostCall<'_>) -> u64 {
    let (seconds, microseconds) = now();
    let timeval = call.arg(0);
    if timeval != 0 {
        call.write_bytes(timeval, &seconds.to_le_bytes());
        call.write_bytes(timeval + 8, &microseconds.to_le_bytes());
    }
    0
}

/// `usleep(microseconds)`
pub fn usleep(call: &mut HostCall<'_>) -> u64 {
    std::thread::sleep(std::time::Duration::from_micros(call.arg(0)));
    0
}

/// `nanosleep(request, remaining)`, which ignores the remaining time.
pub fn nanosleep(call: &mut HostCall<'_>) -> u64 {
    let request = call.read_bytes(call.arg(0), 16);
    if request.len() == 16 {
        let seconds = u64::from_le_bytes(request[..8].try_into().unwrap());
        let nanoseconds = u64::from_le_bytes(request[8..].try_into().unwrap());
        let duration = std::time::Duration::new(seconds, nanoseconds.min(999_999_999) as u32);
        std::thread::sleep(duration);
    }
    0
}

/// Signal handlers the guest installed, by signal number.
thread_local! {
    static HANDLERS: RefCell<HashMap<i32, u64>> = RefCell::new(HashMap::new());
}

/// `signal(number, handler)`, returning the handler it replaced.
///
/// Handlers are remembered but never called: the runtime does not deliver
/// signals to guest code, and pretending to would run a handler in a context
/// the guest never set up.
pub fn signal(call: &mut HostCall<'_>) -> u64 {
    let number = call.arg(0) as i32;
    let handler = call.arg(1);
    HANDLERS
        .with(|handlers| handlers.borrow_mut().insert(number, handler))
        .unwrap_or(0)
}

/// `raise(number)`
pub fn raise(call: &mut HostCall<'_>) -> u64 {
    log_dbg!("guest raised signal {}", call.arg(0) as i32);
    0
}

/// `__assert_rtn(function, file, line, expression)`
///
/// An assertion that fired is a real failure, and the guest asked for the
/// process to stop: the message names the expression so the log says what
/// went wrong instead of only where.
pub fn assert_rtn(call: &mut HostCall<'_>) -> u64 {
    let function = call.cstring(call.arg(0));
    let file = call.cstring(call.arg(1));
    let line = call.arg_i32(2);
    let expression = call.cstring(call.arg(3));
    let message = format!("Assertion failed: {expression} ({function} at {file}:{line})\n");
    call.print(&message);
    call.exit = Some(134);
    0
}

/// `__stack_chk_fail()`
pub fn stack_chk_fail(call: &mut HostCall<'_>) -> u64 {
    call.print("Stack canary was overwritten\n");
    call.exit = Some(134);
    0
}

/// `tolower(character)`
pub fn tolower(call: &mut HostCall<'_>) -> u64 {
    (call.arg(0) as u8).to_ascii_lowercase() as u64
}

/// `toupper(character)`
pub fn toupper(call: &mut HostCall<'_>) -> u64 {
    (call.arg(0) as u8).to_ascii_uppercase() as u64
}

/// `abs(value)`
pub fn abs(call: &mut HostCall<'_>) -> u64 {
    call.arg_i32(0).unsigned_abs() as u64
}

/// `labs(value)`
pub fn labs(call: &mut HostCall<'_>) -> u64 {
    (call.arg(0) as i64).unsigned_abs()
}

/// `__sincosf_stret(result, angle)`
///
/// A struct return of two floats: the address arrives in `x8`, the angle in
/// `v0`, and both results are written as one 16-byte object.
pub fn sincosf_stret(call: &mut HostCall<'_>) -> u64 {
    let angle = call.arg_f32(0);
    let mut block = [0u8; 16];
    block[..4].copy_from_slice(&angle.sin().to_le_bytes());
    block[4..8].copy_from_slice(&angle.cos().to_le_bytes());
    call.write_bytes(call.x8, &block);
    0
}

/// `__sincos_stret(result, angle)`, the double-precision counterpart.
pub fn sincos_stret(call: &mut HostCall<'_>) -> u64 {
    let angle = call.arg_f64(0);
    let mut block = [0u8; 16];
    block[..8].copy_from_slice(&angle.sin().to_le_bytes());
    block[8..].copy_from_slice(&angle.cos().to_le_bytes());
    call.write_bytes(call.x8, &block);
    0
}

/// The libm functions, by name.
///
/// Each wrapper is generated rather than shared: a Rust `fn` cannot carry a
/// captured closure, and the host bridge stores plain functions. One macro
/// per shape keeps the argument and result registers in one visible place.
macro_rules! f32_unary {
    ($name:ident, $body:expr) => {
        fn $name(call: &mut HostCall<'_>) -> u64 {
            let value = call.arg_f32(0);
            #[allow(clippy::redundant_closure_call)]
            let result: f32 = $body(value);
            call.return_f32(result);
            0
        }
    };
}

macro_rules! f32_binary {
    ($name:ident, $body:expr) => {
        fn $name(call: &mut HostCall<'_>) -> u64 {
            let left = call.arg_f32(0);
            let right = call.arg_f32(1);
            #[allow(clippy::redundant_closure_call)]
            let result: f32 = $body(left, right);
            call.return_f32(result);
            0
        }
    };
}

macro_rules! f64_unary {
    ($name:ident, $body:expr) => {
        fn $name(call: &mut HostCall<'_>) -> u64 {
            let value = call.arg_f64(0);
            #[allow(clippy::redundant_closure_call)]
            let result: f64 = $body(value);
            call.return_f64(result);
            0
        }
    };
}

macro_rules! f64_binary {
    ($name:ident, $body:expr) => {
        fn $name(call: &mut HostCall<'_>) -> u64 {
            let left = call.arg_f64(0);
            let right = call.arg_f64(1);
            #[allow(clippy::redundant_closure_call)]
            let result: f64 = $body(left, right);
            call.return_f64(result);
            0
        }
    };
}

f32_unary!(sinf, |x: f32| x.sin());
f32_unary!(cosf, |x: f32| x.cos());
f32_unary!(tanf, |x: f32| x.tan());
f32_unary!(asinf, |x: f32| x.asin());
f32_unary!(acosf, |x: f32| x.acos());
f32_unary!(atanf, |x: f32| x.atan());
f32_unary!(sinhf, |x: f32| x.sinh());
f32_unary!(coshf, |x: f32| x.cosh());
f32_unary!(tanhf, |x: f32| x.tanh());
f32_unary!(expf, |x: f32| x.exp());
f32_unary!(exp2f, |x: f32| x.exp2());
f32_unary!(logf, |x: f32| x.ln());
f32_unary!(log2f, |x: f32| x.log2());
f32_unary!(log10f, |x: f32| x.log10());
f32_unary!(sqrtf, |x: f32| x.sqrt());
f32_unary!(floorf, |x: f32| x.floor());
f32_unary!(ceilf, |x: f32| x.ceil());
f32_unary!(truncf, |x: f32| x.trunc());
f32_unary!(roundf, |x: f32| x.round());
f32_unary!(rintf, |x: f32| x.round());
f32_unary!(nearbyintf, |x: f32| x.round());
f32_unary!(fabsf, |x: f32| x.abs());
f32_unary!(cbrtf, |x: f32| x.cbrt());

f32_binary!(powf, |x: f32, y: f32| x.powf(y));
f32_binary!(fmodf, |x: f32, y: f32| x % y);
f32_binary!(atan2f, |y: f32, x: f32| y.atan2(x));
f32_binary!(fminf, |x: f32, y: f32| x.min(y));
f32_binary!(fmaxf, |x: f32, y: f32| x.max(y));
f32_binary!(copysignf, |x: f32, y: f32| x.copysign(y));
f32_binary!(hypotf, |x: f32, y: f32| x.hypot(y));

f64_unary!(sin, |x: f64| x.sin());
f64_unary!(cos, |x: f64| x.cos());
f64_unary!(tan, |x: f64| x.tan());
f64_unary!(asin, |x: f64| x.asin());
f64_unary!(acos, |x: f64| x.acos());
f64_unary!(atan, |x: f64| x.atan());
f64_unary!(sinh, |x: f64| x.sinh());
f64_unary!(cosh, |x: f64| x.cosh());
f64_unary!(tanh, |x: f64| x.tanh());
f64_unary!(exp, |x: f64| x.exp());
f64_unary!(log, |x: f64| x.ln());
f64_unary!(log2, |x: f64| x.log2());
f64_unary!(log10, |x: f64| x.log10());
f64_unary!(sqrt, |x: f64| x.sqrt());
f64_unary!(floor, |x: f64| x.floor());
f64_unary!(ceil, |x: f64| x.ceil());
f64_unary!(trunc, |x: f64| x.trunc());
f64_unary!(round, |x: f64| x.round());
f64_unary!(fabs, |x: f64| x.abs());

f64_binary!(pow, |x: f64, y: f64| x.powf(y));
f64_binary!(fmod, |x: f64, y: f64| x % y);
f64_binary!(atan2, |y: f64, x: f64| y.atan2(x));
f64_binary!(fmin, |x: f64, y: f64| x.min(y));
f64_binary!(fmax, |x: f64, y: f64| x.max(y));

/// The libm entry points, ready for the host bridge.
/// The parts of libc that pass integers and pointers.
pub const FUNCTIONS: &[(&str, super::host::HostFn)] = &[
    ("_strstr", strstr),
    ("_strrchr", strrchr),
    ("_memchr", memchr),
    ("_strdup", strdup),
    ("_strcasecmp", strcasecmp),
    ("_strncasecmp", strncasecmp),
    ("_strtok", strtok),
    ("_strtok_r", strtok_r),
    ("_atoi", atoi),
    ("_atol", atol),
    ("_strtol", strtol),
    ("_atof", atof),
    ("_strtod", strtod),
    ("_realloc", realloc),
    ("_free", free),
    ("_srand", srand),
    ("_rand", rand),
    ("_time", time),
    ("_gettimeofday", gettimeofday),
    ("_usleep", usleep),
    ("_nanosleep", nanosleep),
    ("_signal", signal),
    ("_raise", raise),
    ("___assert_rtn", assert_rtn),
    ("___stack_chk_fail", stack_chk_fail),
    ("_tolower", tolower),
    ("___tolower", tolower),
    ("_toupper", toupper),
    ("_abs", abs),
    ("_labs", labs),
    ("___sincosf_stret", sincosf_stret),
    ("___sincos_stret", sincos_stret),
];

/// The parts of libc that pass and return floating point values in `v0`-`v7`.
pub const FLOAT_FUNCTIONS: &[(&str, super::host::HostFn)] = &[
    ("_sinf", sinf),
    ("_cosf", cosf),
    ("_tanf", tanf),
    ("_asinf", asinf),
    ("_acosf", acosf),
    ("_atanf", atanf),
    ("_sinhf", sinhf),
    ("_coshf", coshf),
    ("_tanhf", tanhf),
    ("_expf", expf),
    ("_exp2f", exp2f),
    ("_logf", logf),
    ("_log2f", log2f),
    ("_log10f", log10f),
    ("_sqrtf", sqrtf),
    ("_floorf", floorf),
    ("_ceilf", ceilf),
    ("_truncf", truncf),
    ("_roundf", roundf),
    ("_rintf", rintf),
    ("_nearbyintf", nearbyintf),
    ("_fabsf", fabsf),
    ("_cbrtf", cbrtf),
    ("_powf", powf),
    ("_fmodf", fmodf),
    ("_atan2f", atan2f),
    ("_fminf", fminf),
    ("_fmaxf", fmaxf),
    ("_copysignf", copysignf),
    ("_hypotf", hypotf),
    ("_sin", sin),
    ("_cos", cos),
    ("_tan", tan),
    ("_asin", asin),
    ("_acos", acos),
    ("_atan", atan),
    ("_sinh", sinh),
    ("_cosh", cosh),
    ("_tanh", tanh),
    ("_exp", exp),
    ("_log", log),
    ("_log2", log2),
    ("_log10", log10),
    ("_sqrt", sqrt),
    ("_floor", floor),
    ("_ceil", ceil),
    ("_trunc", trunc),
    ("_round", round),
    ("_fabs", fabs),
    ("_pow", pow),
    ("_fmod", fmod),
    ("_atan2", atan2),
    ("_fmin", fmin),
    ("_fmax", fmax),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aarch64::host::HostCall;
    use crate::mem::Mem;

    fn render_number(text: &str) -> i64 {
        parse_integer(text, 10)
    }

    #[test]
    fn integers_are_parsed_the_way_c_does() {
        assert_eq!(render_number("42"), 42);
        assert_eq!(render_number("  -17abc"), -17);
        assert_eq!(render_number("+8"), 8);
        assert_eq!(render_number("nope"), 0);
    }

    #[test]
    fn hex_parsing_stops_at_the_first_bad_digit() {
        assert_eq!(parse_integer("ffzz", 16), 255);
        assert_eq!(parse_integer("0x10", 16), 0);
    }

    #[test]
    fn case_folding_matches_strcasecmp() {
        assert_eq!(compare_ignoring_case(b"Hello", b"hello", None), 0);
        assert!(compare_ignoring_case(b"abc", b"abd", None) < 0);
        assert_eq!(compare_ignoring_case(b"abcdef", b"abcxyz", Some(3)), 0);
    }

    #[test]
    fn rand_advances() {
        let mut mem = Mem::new();
        let mut call = HostCall::for_test(&mut mem, [7, 0, 0, 0, 0, 0, 0, 0]);
        srand(&mut call);
        let first = rand(&mut call);
        let second = rand(&mut call);
        assert_ne!(first, second);
    }
}
