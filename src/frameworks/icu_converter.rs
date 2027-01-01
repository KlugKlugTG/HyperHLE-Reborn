/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! ICU's character set converters, as far as `libxml2.2.dylib` needs them for
//! documents that are neither Unicode, Latin-1 nor ASCII.
//!
//! Resources:
//! - ICU's [`ucnv.h`](https://github.com/unicode-org/icu/blob/main/icu4c/source/common/unicode/ucnv.h)
//! - libxml2's [use of it](https://github.com/GNOME/libxml2/blob/v2.9.14/encoding.c)
//!   (`xmlUconvWrapper`)

use crate::mem::{ConstPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use encoding_rs::{DecoderResult, EncoderResult, Encoding};
use std::collections::HashMap;
use std::sync::Mutex;

const U_FILE_ACCESS_ERROR: i32 = 4;
const U_INVALID_CHAR_FOUND: i32 = 10;
const U_TRUNCATED_CHAR_FOUND: i32 = 11;
const U_ILLEGAL_CHAR_FOUND: i32 = 12;
const U_BUFFER_OVERFLOW_ERROR: i32 = 15;

static CONVERTERS: Mutex<Option<HashMap<MutVoidPtr, &'static Encoding>>> = Mutex::new(None);

fn failed(env: &Environment, status: MutPtr<i32>) -> bool {
    status.is_null() || env.mem.read(status) > 0
}

pub(super) fn ucnv_open(
    env: &mut Environment,
    name: ConstPtr<u8>,
    status: MutPtr<i32>,
) -> MutVoidPtr {
    if failed(env, status) {
        return Ptr::null();
    }
    // No name is the platform's default, which is UTF-8.
    let label = if name.is_null() {
        b"UTF-8".to_vec()
    } else {
        env.mem.cstr_at(name).to_vec()
    };
    let Some(encoding) = Encoding::for_label(&label) else {
        log!(
            "ucnv_open: unknown character set {:?}",
            String::from_utf8_lossy(&label)
        );
        env.mem.write(status, U_FILE_ACCESS_ERROR);
        return Ptr::null();
    };
    let converter: MutVoidPtr = env.mem.alloc(4);
    CONVERTERS
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(converter, encoding);
    converter
}

pub(super) fn ucnv_close(env: &mut Environment, converter: MutVoidPtr) {
    let mut converters = CONVERTERS.lock().unwrap();
    if converters
        .get_or_insert_default()
        .remove(&converter)
        .is_some()
    {
        env.mem.free(converter);
    }
}

/// Conversions here keep no state between calls.
pub(super) fn ucnv_reset(_env: &mut Environment, _converter: MutVoidPtr) {}

/// The pivot buffer isn't needed, as `source` only advances over what has
/// arrived in `target`.
#[allow(clippy::too_many_arguments)]
pub(super) fn ucnv_convertEx(
    env: &mut Environment,
    target_converter: MutVoidPtr,
    source_converter: MutVoidPtr,
    target: MutPtr<MutPtr<u8>>,
    target_limit: ConstPtr<u8>,
    source: MutPtr<ConstPtr<u8>>,
    source_limit: ConstPtr<u8>,
    _pivot_start: MutVoidPtr,
    _pivot_source: MutVoidPtr,
    _pivot_target: MutVoidPtr,
    _pivot_limit: MutVoidPtr,
    _reset: i8,
    flush: i8,
    status: MutPtr<i32>,
) {
    if failed(env, status) {
        return;
    }
    let find = |converter| {
        let converters = CONVERTERS.lock().unwrap();
        converters.as_ref()?.get(&converter).copied()
    };
    let (Some(from), Some(to)) = (find(source_converter), find(target_converter)) else {
        env.mem.write(status, 1); // U_ILLEGAL_ARGUMENT_ERROR
        return;
    };
    let input_ptr = env.mem.read(source);
    let output_ptr = env.mem.read(target);
    let available = |from: u32, to: u32| -> GuestUSize { to.saturating_sub(from) };
    let input_size = available(input_ptr.to_bits(), source_limit.to_bits());
    let output_size = available(output_ptr.to_bits(), target_limit.to_bits());
    let (used, output, code) = convert(
        from,
        to,
        env.mem.bytes_at(input_ptr, input_size),
        output_size as usize,
        flush != 0,
    );
    env.mem
        .bytes_at_mut(output_ptr, output.len() as GuestUSize)
        .copy_from_slice(&output);
    env.mem.write(source, input_ptr + used as GuestUSize);
    env.mem.write(target, output_ptr + output.len() as GuestUSize);
    if code != 0 {
        env.mem.write(status, code);
    }
}

/// Returns the number of bytes used from `input`, the converted ones (at most
/// `capacity`) and the `UErrorCode`.
fn convert(
    from: &'static Encoding,
    to: &'static Encoding,
    input: &[u8],
    capacity: usize,
    flush: bool,
) -> (usize, Vec<u8>, i32) {
    let mut used = 0;
    let mut output = Vec::new();
    while used < input.len() {
        // One character at a time, so that both positions are always known.
        // All of these character sets need at most four bytes for one.
        let mut character = None;
        for length in 1..=(input.len() - used).min(4) {
            let mut decoder = from.new_decoder_without_bom_handling();
            let mut text = String::with_capacity(16);
            let bytes = &input[used..used + length];
            let (result, _) = decoder.decode_to_string_without_replacement(bytes, &mut text, true);
            if result == DecoderResult::InputEmpty && !text.is_empty() {
                character = Some((length, text));
                break;
            }
        }
        let Some((length, text)) = character else {
            // The rest can be the start of a character that goes on in the
            // next part of the document.
            let code = match (input.len() - used < 4, flush) {
                (true, false) => 0,
                (true, true) => U_TRUNCATED_CHAR_FOUND,
                (false, _) => U_ILLEGAL_CHAR_FOUND,
            };
            return (used, output, code);
        };
        let mut bytes = [0; 16];
        let (result, _, written) = to
            .new_encoder()
            .encode_from_utf8_without_replacement(&text, &mut bytes, true);
        if !matches!(result, EncoderResult::InputEmpty) {
            return (used, output, U_INVALID_CHAR_FOUND);
        }
        if output.len() + written > capacity {
            return (used, output, U_BUFFER_OVERFLOW_ERROR);
        }
        output.extend_from_slice(&bytes[..written]);
        used += length;
    }
    (used, output, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{SHIFT_JIS, UTF_8, WINDOWS_1251};

    #[test]
    fn converts_whole_characters_in_both_directions() {
        let russian = [0xcf, 0xf0, 0xe8, b'!'];
        let (used, text, code) = convert(WINDOWS_1251, UTF_8, &russian, 100, true);
        assert_eq!((used, text.as_slice(), code), (4, "При!".as_bytes(), 0));
        let (used, bytes, code) = convert(UTF_8, WINDOWS_1251, "При!".as_bytes(), 100, true);
        assert_eq!((used, bytes.as_slice(), code), (7, russian.as_slice(), 0));
    }

    #[test]
    fn stops_at_the_end_of_either_buffer() {
        // "日本" in Shift JIS, with only room for the first character.
        let japanese = [0x93, 0xfa, 0x96, 0x7b];
        let (used, text, code) = convert(SHIFT_JIS, UTF_8, &japanese, 5, true);
        assert_eq!(
            (used, text.as_slice(), code),
            (2, "日".as_bytes(), U_BUFFER_OVERFLOW_ERROR)
        );
        // Half of the second character: wait for the rest, if there is one.
        assert_eq!(convert(SHIFT_JIS, UTF_8, &japanese[..3], 9, false).0, 2);
        assert_eq!(convert(SHIFT_JIS, UTF_8, &japanese[..3], 9, false).2, 0);
        assert_eq!(
            convert(SHIFT_JIS, UTF_8, &japanese[..3], 9, true).2,
            U_TRUNCATED_CHAR_FOUND
        );
        assert_eq!(
            convert(UTF_8, WINDOWS_1251, "a日".as_bytes(), 9, true),
            (1, b"a".to_vec(), U_INVALID_CHAR_FOUND)
        );
    }
}
