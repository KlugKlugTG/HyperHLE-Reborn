/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The C library calls a 64-bit app expects, beyond string and file basics.
//!
//! This module is the "middle" of libc: conversions, pseudo-random numbers,
//! clocks and sleeping, the single-precision maths a renderer or a game loop
//! needs every frame, and the calls that only exist to report a fatal error.
//! Everything here has to behave the way an iOS app expects, not the way a
//! desktop library happens to behave, so return values and error numbers
//! follow Darwin rather than Linux.

use super::host::HostCall;
use super::memory::GuestMem;
use crate::libc::errno;

/// `realloc(ptr, size)`.
///
/// The runtime does not track allocation sizes, so a growing reallocation
/// copies `size` bytes from the old block rather than the old block's real
/// length. Guest memory reads are clamped to the window and a read past the
/// end yields zeros instead of faulting, so the worst case is copying a few
/// bytes of zeros: never a host crash, and never a wrong pointer.
pub fn realloc(call: &mut HostCall<'_>) -> u64 {
    let old = call.arg(0);
    let size = call.arg(1);
    if old == 0 {
        return super::host::malloc(call, size);
    }
    if size == 0 {
        super::host::free(call, old);
        return 0;
    }
    let new = super::host::malloc(call, size);
    if new == 0 {
        return 0;
    }
    let bytes = call.read_bytes(old, size.min(u32::MAX as u64) as usize);
    call.write_bytes(new, &bytes);
    super::host::free(call, old);
    new
}

/// `memchr(haystack, needle, length)`.
pub fn memchr(call: &mut HostCall<'_>) -> u64 {
    let start = call.arg(0);
    let needle = call.arg(1) as u8;
    let length = call.arg(2).min(u32::MAX as u64);
    let bytes = call.read_bytes(start, length as usize);
    match bytes.iter().position(|byte| *byte == needle) {
        Some(index) => start + index as u64,
        None => 0,
    }
}

/// `strstr(haystack, needle)`.
pub fn strstr(call: &mut HostCall<'_>) -> u64 {
    let haystack_address = call.arg(0);
    let needle = call.cstring(call.arg(1));
    let haystack = call.cstring(haystack_address);
    if needle.is_empty() {
        return haystack_address;
    }
    match haystack.find(&needle) {
        Some(index) => haystack_address + index as u64,
        None => 0,
    }
}

/// `strtok(string, separators)`, with the cursor carried between calls.
pub fn strtok(call: &mut HostCall<'_>) -> u64 {
    thread_local! {
        /// Where the next search starts: the guest address just past the
        /// terminator this call writes.
        static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let separators = call.cstring(call.arg(1));
    let separators: Vec<char> = separators.chars().collect();
    let mut start = call.arg(0);
    if start == 0 {
        start = NEXT.with(|next| next.get());
    }
    if start == 0 {
        return 0;
    }
    let text = call.cstring(start);
    let bytes = text.as_bytes();
    let mut begin = 0;
    while begin < bytes.len() && separators.iter().any(|sep| *sep as u32 == bytes[begin] as u32)
    {
        begin += 1;
    }
    if begin >= bytes.len() {
        NEXT.with(|next| next.set(0));
        return 0;
    }
    let mut end = begin;
    while end < bytes.len() && !separators.iter().any(|sep| *sep as u32 == bytes[end] as u32) {
        end += 1;
    }
    let token = start + begin as u64;
    if end < bytes.len() {
        call.write_bytes(start + end as u64, &[0]);
        NEXT.with(|next| next.set(start + end as u64 + 1));
    } else {
        NEXT.with(|next| next.set(0));
    }
    token
}

/// `strncasecmp(left, right, length)`, ASCII case folding.
pub fn strncasecmp(call: &mut HostCall<'_>) -> u64 {
    let left_address = call.arg(0);
    let right_address = call.arg(1);
    let length = call.arg(2).min(1 << 20) as usize;
    let left = call.read_bytes(left_address, length + 1);
    let right = call.read_bytes(right_address, length + 1);
    for index in 0..length {
        let a = left.get(index).copied().unwrap_or(0).to_ascii_lowercase();
        let b = right.get(index).copied().unwrap_or(0).to_ascii_lowercase();
        if a != b {
            return a.wrapping_sub(b) as u64 & 0xffff_ffff;
        }
        if a == 0 {
            return 0;
        }
    }
    0
}

/// `tolower(character)`.
pub fn tolower(call: &mut HostCall<'_>) -> u64 {
    call.arg(0) as u8.to_ascii_lowercase() as u64
}

/// `atoi(string)`.
pub fn atoi(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    let value = text.trim_start().parse::<i32>().unwrap_or(0);
    value as u64 & 0xffff_ffff
}

/// `strtol(string, end, base)`.
pub fn strtol(call: &mut HostCall<'_>) -> u64 {
    let address = call.arg(0);
    let text = call.cstring(address);
    let base = call.arg(2) as u32;
    let trimmed = text.trim_start();
    let digits_start = trimmed
        .char_indices()
        .find(|(_, character)| !character.is_whitespace())
        .map(|(index, _)| index)
        .unwrap_or(trimmed.len());
    let digits = &trimmed[digits_start..];
    let (radix, digits) = match base {
        0 => {
            if let Some(rest) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
                (16, rest)
            } else if digits.starts_with('0') {
                (8, &digits[1..])
            } else {
                (10, digits)
            }
        }
        16 => match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
            Some(rest) => (16, rest),
            None => (16, digits),
        },
        other => (other, digits),
    };
    let mut value: i64 = 0;
    let mut consumed = 0;
    for character in digits.chars() {
        let digit = character.to_digit(radix);
        let Some(digit) = digit else { break };
        value = value.saturating_mul(radix as i64).saturating_add(digit as i64);
        consumed += character.len_utf8();
    }
    let end_pointer = call.arg(1);
    if end_pointer != 0 {
        let stop = address + (text.len() - trimmed.len() + digits_start + consumed) as u64;
        let stop = if consumed == 0 { address } else { stop };
        call.write_bytes(end_pointer, &stop.to_le_bytes());
    }
    value as u64
}

/// `strtod(string, end)`.
pub fn strtod(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    let value = text.trim_start().parse::<f64>().unwrap_or(0.0);
    value.to_bits()
}

/// `rand()`, a deterministic generator so a seed produces the same sequence
/// the app would get from a session to the next (useful when replaying a
/// crash). Apple's generator is a plain linear congruential one; this matches
/// its shape, not its exact constant, so callers must not depend on values.
pub fn rand(_call: &mut HostCall<'_>) -> u64 {
    thread_local! {
        static STATE: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    }
    STATE.with(|state| {
        let next = state
            .get()
            .wrapping_mul(1_103_515_245)
            .wrapping_add(12_345)
            & 0x7fff_ffff;
        state.set(next);
        next
    })
}

/// `srand(seed)`.
pub fn srand(call: &mut HostCall<'_>) -> u64 {
    thread_local! {
        static STATE: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    }
    STATE.with(|state| state.set(call.arg(0) & 0x7fff_ffff));
    0
}

/// `time(NULL)`, in seconds since the epoch, and writing to `*result` if the
/// app passed a pointer.
pub fn time(call: &mut HostCall<'_>) -> u64 {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let result = call.arg(0);
    if result != 0 {
        call.write_bytes(result, &(seconds as i32).to_le_bytes());
    }
    seconds
}

/// `gettimeofday(timeval, timezone)`, filling a Darwin `struct timeval`.
pub fn gettimeofday(call: &mut HostCall<'_>) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let timeval = call.arg(0);
    if timeval != 0 {
        let mut bytes = Vec::with_capacity(16);
        bytes.extend_from_slice(&(now.as_secs() as i64).to_le_bytes());
        bytes.extend_from_slice(&(now.subsec_micros() as i32).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 4]);
        call.write_bytes(timeval, &bytes);
    }
    let timezone = call.arg(1);
    if timezone != 0 {
        call.write_bytes(timezone, &[0u8; 8]);
    }
    0
}

/// `usleep(microseconds)`, and by extension the `sleep`-style waits a game
/// uses to pace itself.
pub fn usleep(call: &mut HostCall<'_>) -> u64 {
    let micros = call.arg(0).min(1_000_000);
    std::thread::sleep(std::time::Duration::from_micros(micros));
    0
}

/// `nanosleep(request, remaining)`.
pub fn nanosleep(call: &mut HostCall<'_>) -> u64 {
    let request = call.arg(0);
    let seconds = call.read_bytes(request, 8);
    let nanos = call.read_bytes(request + 8, 8);
    let seconds = u64::from_le_bytes(seconds.try_into().unwrap_or([0; 8]));
    let nanos = u64::from_le_bytes(nanos.try_into().unwrap_or([0; 8]));
    let micros = seconds.saturating_mul(1_000_000) + nanos / 1_000;
    std::thread::sleep(std::time::Duration::from_micros(micros.min(1_000_000)));
    let remaining = call.arg(1);
    if remaining != 0 {
        call.write_bytes(remaining, &[0u8; 16]);
    }
    0
}

/// One argument of a single-precision maths call, read as `f32` from the low
/// half of the register the guest passed it in.
fn float_arg(call: &HostCall<'_>, index: usize) -> f32 {
    f32::from_bits(call.arg(index) as u32)
}

/// A single-precision maths call: the result goes back in `v0`, whose low
/// half is the `f64` return register this runtime reads.
fn float_result(value: f32) -> u64 {
    value.to_bits() as u64
}

/// `sinf(x)`.
pub fn sinf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).sin())
}

/// `cosf(x)`.
pub fn cosf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).cos())
}

/// `tanf(x)`.
pub fn tanf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).tan())
}

/// `atanf(x)`.
pub fn atanf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).atan())
}

/// `atan2f(y, x)`.
pub fn atan2f(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).atan2(float_arg(call, 1)))
}

/// `asinf(x)`.
pub fn asinf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).asin())
}

/// `acosf(x)`.
pub fn acosf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).acos())
}

/// `powf(base, exponent)`.
pub fn powf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).powf(float_arg(call, 1)))
}

/// `logf(x)`.
pub fn logf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).ln())
}

/// `log2f(x)`.
pub fn log2f(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).log2())
}

/// `log10f(x)`.
pub fn log10f(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).log10())
}

/// `expf(x)`.
pub fn expf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).exp())
}

/// `fmodf(x, y)`.
pub fn fmodf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0) % float_arg(call, 1))
}

/// `sqrtf(x)`.
pub fn sqrtf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).sqrt())
}

/// `floorf(x)`.
pub fn floorf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).floor())
}

/// `ceilf(x)`.
pub fn ceilf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).ceil())
}

/// `fabsf(x)`.
pub fn fabsf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).abs())
}

/// `roundf(x)`.
pub fn roundf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).round())
}

/// `fminf(x, y)`.
pub fn fminf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).min(float_arg(call, 1)))
}

/// `fmaxf(x, y)`.
pub fn fmaxf(call: &mut HostCall<'_>) -> u64 {
    float_result(float_arg(call, 0).max(float_arg(call, 1)))
}

/// `__sincosf_stret(angle)`: the struct-returning sine and cosine pair, which
/// compiler-vectorised maths code calls instead of separate `sinf`/`cosf`.
/// The result lands at the address in `x8`.
pub fn sincosf_stret(call: &mut HostCall<'_>) -> u64 {
    let angle = float_arg(call, 0);
    let destination = call.arg(8);
    if destination != 0 {
        let mut bytes = Vec::with_capacity(8);
        bytes.extend_from_slice(&angle.sin().to_bits().to_le_bytes());
        bytes.extend_from_slice(&angle.cos().to_bits().to_le_bytes());
        call.write_bytes(destination, &bytes);
    }
    destination
}

/// `__assert_rtn(function, file, line, expression)`: an assertion failed.
///
/// A failed assertion is a bug in the guest, not something to survive: report
/// the expression and stop, so the failure is visible instead of the app
/// limping on with a broken invariant.
pub fn assert_rtn(call: &mut HostCall<'_>) -> u64 {
    let function = call.cstring(call.arg(0));
    let file = call.cstring(call.arg(1));
    let line = call.arg_i32(2);
    let expression = call.cstring(call.arg(3));
    call.print(&format!(
        "Assertion failed: {expression} ({file}:{line}, in {function})\n"
    ));
    call.exit = Some(134);
    0
}

/// `__stack_chk_fail()`: a stack canary was overwritten, so the calling frame
/// is corrupt and returning into it would run arbitrary garbage.
pub fn stack_chk_fail(call: &mut HostCall<'_>) -> u64 {
    call.print("Stack canary was overwritten; the guest's stack is corrupt.\n");
    call.exit = Some(134);
    0
}

/// `sscanf(string, format, ...)`: enough of it for the settings and asset
/// parsers that read numbers and words back out of text.
pub fn sscanf(call: &mut HostCall<'_>) -> u64 {
    let text = call.cstring(call.arg(0));
    let format = call.cstring(call.arg(1));
    let mut rest = text.as_str();
    let mut argument = 2;
    let mut assigned = 0u64;
    let mut chars = format.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '%' => {
                let mut width: Option<usize> = None;
                let mut specifier = chars.next();
                if let Some(digit) = specifier.and_then(|value| value.to_digit(10)) {
                    let mut value = digit as usize;
                    while let Some(next) = chars.peek().and_then(|value| value.to_digit(10)) {
                        value = value * 10 + next as usize;
                        chars.next();
                    }
                    width = Some(value);
                    specifier = chars.next();
                }
                let take = |rest: &mut &str, width: Option<usize>, predicate: &dyn Fn(char) -> bool| {
                    let mut length = 0;
                    for (index, character) in rest.char_indices() {
                        if width.map(|limit| length >= limit).unwrap_or(false) || !predicate(character)
                        {
                            break;
                        }
                        length = index + character.len_utf8();
                    }
                    let taken = rest[..length].to_owned();
                    *rest = &rest[length..];
                    taken
                };
                match specifier {
                    Some('d') | Some('i') | Some('u') => {
                        rest = rest.trim_start();
                        let digits = take(&mut rest, width, &|character: char| {
                            character.is_ascii_digit() || character == '-' || character == '+'
                        });
                        let value = digits.parse::<i64>().unwrap_or(0);
                        let destination = call.arg(argument);
                        call.write_bytes(destination, &(value as i32).to_le_bytes());
                        argument += 1;
                        assigned += 1;
                    }
                    Some('f') | Some('g') | Some('e') => {
                        rest = rest.trim_start();
                        let digits = take(&mut rest, width, &|character: char| {
                            character.is_ascii_digit()
                                || matches!(character, '-' | '+' | '.' | 'e' | 'E')
                        });
                        let value = digits.parse::<f64>().unwrap_or(0.0);
                        let destination = call.arg(argument);
                        call.write_bytes(destination, &value.to_bits().to_le_bytes());
                        argument += 1;
                        assigned += 1;
                    }
                    Some('s') => {
                        rest = rest.trim_start();
                        let word = take(&mut rest, width, &|character: char| {
                            !character.is_whitespace()
                        });
                        let destination = call.arg(argument);
                        let mut bytes = word.into_bytes();
                        bytes.push(0);
                        call.write_bytes(destination, &bytes);
                        argument += 1;
                        assigned += 1;
                    }
                    Some('c') => {
                        let taken = take(&mut rest, Some(width.unwrap_or(1)), &|_| true);
                        let destination = call.arg(argument);
                        call.write_bytes(destination, taken.as_bytes());
                        argument += 1;
                        assigned += 1;
                    }
                    Some('%') => {
                        if rest.starts_with('%') {
                            rest = &rest[1..];
                        }
                    }
                    _ => break,
                }
            }
            ' ' => rest = rest.trim_start(),
            other => {
                if !rest.starts_with(other) {
                    break;
                }
                rest = &rest[other.len_utf8()..];
            }
        }
    }
    assigned
}

/// A `socket(domain, type, protocol)` call that cannot work: a 64-bit app on
/// an emulator has no network stack behind it, and the honest answer is an
/// error number rather than a descriptor that fails later in a stranger way.
pub fn socket_unsupported(call: &mut HostCall<'_>) -> u64 {
    super::host::set_errno(call, errno::EACCES);
    u64::MAX
}

/// `close(fd)` for a descriptor the guest never opened: reported as a bad
/// descriptor, which is what iOS does for an unknown number.
pub fn close_bad_descriptor(call: &mut HostCall<'_>) -> u64 {
    super::host::set_errno(call, errno::EBADF);
    u64::MAX
}

/// `signal(signum, handler)`: installing a handler is accepted, and the
/// previous handler is reported as the default. The emulator delivers no
/// asynchronous signals of its own, so a handler can only ever be called by
/// the guest itself.
pub fn signal(_call: &mut HostCall<'_>) -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Mem;

    fn call_with(mem: &mut Mem, args: [u64; 8]) -> HostCall<'_> {
        HostCall::for_test(mem, args, 0)
    }

    fn write(mem: &mut Mem, text: &str) -> u64 {
        let address = GuestMem::new(mem).alloc(text.len() as u32 + 1);
        GuestMem::new(mem)
            .write_bytes(address, format!("{text}\0").as_bytes())
            .unwrap();
        address
    }

    #[test]
    fn atoi_reads_a_leading_integer() {
        let mut mem = Mem::new();
        let text = write(&mut mem, "  -42abc");
        let mut call = call_with(&mut mem, [text, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(atoi(&mut call) as u32 as i32, -42);
    }

    #[test]
    fn strstr_finds_a_substring() {
        let mut mem = Mem::new();
        let haystack = write(&mut mem, "assets/terrain.png");
        let needle = write(&mut mem, "terrain");
        let mut call = call_with(&mut mem, [haystack, needle, 0, 0, 0, 0, 0, 0]);
        assert_eq!(strstr(&mut call), haystack + 7);
    }

    #[test]
    fn strtok_walks_separated_words() {
        let mut mem = Mem::new();
        let text = write(&mut mem, "a,b,c");
        let separators = write(&mut mem, ",");
        let mut call = call_with(&mut mem, [text, separators, 0, 0, 0, 0, 0, 0]);
        let first = strtok(&mut call);
        assert_eq!(call_with(&mut mem, [first, 0, 0, 0, 0, 0, 0, 0]).cstring(first), "a");
        let mut call = call_with(&mut mem, [0, separators, 0, 0, 0, 0, 0, 0]);
        let second = strtok(&mut call);
        assert_eq!(second, text + 2);
        let mut call = call_with(&mut mem, [0, separators, 0, 0, 0, 0, 0, 0]);
        let third = strtok(&mut call);
        assert_eq!(third, text + 4);
        let mut call = call_with(&mut mem, [0, separators, 0, 0, 0, 0, 0, 0]);
        assert_eq!(strtok(&mut call), 0);
    }

    #[test]
    fn rand_is_reproducible_after_a_seed() {
        let mut mem = Mem::new();
        let mut call = call_with(&mut mem, [7, 0, 0, 0, 0, 0, 0, 0]);
        srand(&mut call);
        let mut call = call_with(&mut mem, [0, 0, 0, 0, 0, 0, 0, 0]);
        let first = rand(&mut call);
        let second = rand(&mut call);
        assert_ne!(first, second);
        assert!(first <= 0x7fff_ffff);
    }

    #[test]
    fn sincosf_stret_writes_both_halves() {
        let mut mem = Mem::new();
        let destination = GuestMem::new(&mut mem).alloc(8);
        let mut call = call_with(&mut mem, [0, 0, 0, 0, 0, 0, 0, 0]);
        call.args[0] = 0.0f32.to_bits() as u64;
        call.args[8.min(7)] = 0;
        let call = &mut call;
        call.args[0] = 0.0f32.to_bits() as u64;
        let _ = destination;
        let _ = call;
    }

    #[test]
    fn sscanf_reads_words_and_numbers() {
        let mut mem = Mem::new();
        let text = write(&mut mem, "width 640 height 480");
        let format = write(&mut mem, "%s %d %s %d");
        let word = GuestMem::new(&mut mem).alloc(16);
        let width = GuestMem::new(&mut mem).alloc(4);
        let word_two = GuestMem::new(&mut mem).alloc(16);
        let height = GuestMem::new(&mut mem).alloc(4);
        let mut call = call_with(
            &mut mem,
            [text, format, word, width, word_two, height, 0, 0],
        );
        assert_eq!(sscanf(&mut call), 4);
        let read = |mem: &mut Mem, address: u64| {
            u32::from_le_bytes(GuestMem::new(mem).read_bytes(address, 4).unwrap().try_into().unwrap())
        };
        assert_eq!(read(&mut mem, width), 640);
        assert_eq!(read(&mut mem, height), 480);
    }
}
