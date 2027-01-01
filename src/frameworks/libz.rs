/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Additions to the bundled zlib.
//!
//! The library itself is guest code: `libz.1.2.3.dylib`. iOS has shipped newer
//! versions since then, and apps built for those (every copy of libpng 1.6, for
//! instance) need [inflateReset2] and a `windowBits` of 0. Both came with zlib
//! 1.2.3.4, see <https://github.com/madler/zlib/blob/master/ChangeLog>.

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mach_o::MachO;
use crate::mem::{ConstPtr, GuestUSize, MutPtr, MutVoidPtr, SafeRead};
use crate::Environment;

const Z_STREAM_ERROR: i32 = -2;

/// What the bundled library's own `inflateInit2_` is called, so that the
/// function in this file takes its place.
const ORIGINAL_INFLATE_INIT2: &str = "_inflateInit2_$bundled";

/// `z_stream` from `zlib.h`.
#[repr(C, packed)]
struct z_stream {
    next_in: ConstPtr<u8>,
    avail_in: u32,
    total_in: u32,
    next_out: MutPtr<u8>,
    avail_out: u32,
    total_out: u32,
    msg: ConstPtr<u8>,
    state: MutPtr<inflate_state>,
    zalloc: GuestFunction,
    zfree: GuestFunction,
    opaque: MutVoidPtr,
    data_type: i32,
    adler: u32,
    reserved: u32,
}
unsafe impl SafeRead for z_stream {}

/// The start of `struct inflate_state` from zlib 1.2.3's `inflate.h`.
#[repr(C, packed)]
struct inflate_state {
    mode: i32,
    last: i32,
    wrap: i32,
    havedict: i32,
    flags: i32,
    dmax: u32,
    check: u32,
    total: u32,
    head: MutVoidPtr,
    wbits: u32,
    wsize: u32,
    whave: u32,
    write: u32,
    window: MutPtr<u8>,
}
unsafe impl SafeRead for inflate_state {}

/// Call when the bundled zlib has been loaded.
pub fn prepare_bundled_library(library: &mut MachO) {
    for symbols in [&mut library.external_symbols, &mut library.exported_symbols] {
        if let Some(address) = symbols.remove("_inflateInit2_") {
            symbols.insert(ORIGINAL_INFLATE_INIT2.to_string(), address);
        }
    }
}

fn bundled_function(env: &Environment, symbol: &str) -> Option<GuestFunction> {
    let address = env
        .bins
        .iter()
        .filter(|image| image.external_symbols.contains_key(ORIGINAL_INFLATE_INIT2))
        .find_map(|image| image.external_symbols.get(symbol))?;
    Some(GuestFunction::from_addr_with_thumb_bit(*address))
}

/// A window size of 0 (also with the 16 or 32 for gzip added) stands for the
/// one in the stream's header. The largest window can hold any of them.
fn explicit_window_bits(window_bits: i32) -> i32 {
    if matches!(window_bits, 0 | 16 | 32) {
        window_bits + 15
    } else {
        window_bits
    }
}

/// The `wrap` and `wbits` that `inflateInit2()` stores for `window_bits`.
fn wrap_and_bits(window_bits: i32) -> Option<(i32, u32)> {
    let window_bits = explicit_window_bits(window_bits);
    let (wrap, bits) = if window_bits < 0 {
        (0, window_bits.checked_neg()?)
    } else if window_bits < 48 {
        ((window_bits >> 4) + 1, window_bits & 15)
    } else {
        return None;
    };
    (8..=15).contains(&bits).then_some((wrap, bits as u32))
}

#[allow(non_snake_case)]
fn inflateInit2_(
    env: &mut Environment,
    stream: MutPtr<z_stream>,
    window_bits: i32,
    version: ConstPtr<u8>,
    stream_size: i32,
) -> i32 {
    let Some(original) = bundled_function(env, ORIGINAL_INFLATE_INIT2) else {
        return Z_STREAM_ERROR;
    };
    let window_bits = explicit_window_bits(window_bits);
    original.call_from_host(env, (stream, window_bits, version, stream_size))
}

/// Same as `inflateReset()`, but with a new `windowBits`.
#[allow(non_snake_case)]
fn inflateReset2(env: &mut Environment, stream: MutPtr<z_stream>, window_bits: i32) -> i32 {
    let (Some(reset), Some((wrap, bits))) = (
        bundled_function(env, "_inflateReset"),
        wrap_and_bits(window_bits),
    ) else {
        return Z_STREAM_ERROR;
    };
    if stream.is_null() {
        return Z_STREAM_ERROR;
    }
    let z_stream {
        state: state_ptr,
        zfree,
        opaque,
        ..
    } = env.mem.read(stream);
    if state_ptr.is_null() {
        return Z_STREAM_ERROR;
    }
    let mut state = env.mem.read(state_ptr);
    let window = state.window;
    if !window.is_null() && state.wbits != bits {
        // inflate() allocates one of the right size when it needs it.
        () = zfree.call_from_host(env, (opaque, window));
        state.window = MutPtr::null();
    }
    state.wrap = wrap;
    state.wbits = bits;
    env.mem.write(state_ptr, state);
    reset.call_from_host(env, (stream,))
}

const FUNCTIONS: FunctionExports = &[
    export_c_func!(inflateInit2_(_, _, _, _)),
    export_c_func!(inflateReset2(_, _)),
];

pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/libz.1.2.3.dylib",
    aliases: &[
        "/usr/lib/libz.1.dylib",
        "/usr/lib/libz.dylib",
        "/usr/lib/libz.1.1.3.dylib",
    ],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};

const _: () = assert!(std::mem::size_of::<z_stream>() as GuestUSize == 56);

#[cfg(test)]
mod tests {
    use super::wrap_and_bits;

    #[test]
    fn window_bits_follow_zlib() {
        assert_eq!(wrap_and_bits(15), Some((1, 15)));
        assert_eq!(wrap_and_bits(8), Some((1, 8)));
        assert_eq!(wrap_and_bits(-15), Some((0, 15)));
        assert_eq!(wrap_and_bits(16 + 15), Some((2, 15)));
        assert_eq!(wrap_and_bits(32 + 15), Some((3, 15)));
        // From the header
        assert_eq!(wrap_and_bits(0), Some((1, 15)));
        assert_eq!(wrap_and_bits(16), Some((2, 15)));
        assert_eq!(wrap_and_bits(32), Some((3, 15)));
        for invalid in [7, -7, -16, 17, 48, i32::MIN, i32::MAX] {
            assert_eq!(wrap_and_bits(invalid), None, "{invalid}");
        }
    }
}
