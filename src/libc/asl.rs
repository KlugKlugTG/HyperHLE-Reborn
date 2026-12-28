/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `asl.h` — Apple System Log stubs.
//!
//! touchHLE does not forward logs to a syslog-style facility; the guest's
//! messages are silently accepted. Just enough surface is provided to keep
//! apps like Google Mobile iOS 2.0 (which calls `asl_open` at startup and
//! `asl_log` opportunistically) from crashing or tripping a dyld lookup
//! warning.

use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::collections::HashMap;

// https://github.com/apple-oss-distributions/syslog/blob/main/libsystem_asl.tproj/src/asl_object.c
#[derive(Default)]
pub struct State {
    messages: HashMap<MutVoidPtr, Vec<(MutPtr<u8>, MutPtr<u8>)>>,
}

/// Sentinel non-NULL "client" handle returned by `asl_open`.
const ASL_CLIENT_STUB: MutVoidPtr = Ptr::from_bits(1);

fn asl_open(
    _env: &mut Environment,
    _ident: ConstPtr<u8>,
    _facility: ConstPtr<u8>,
    _opts: u32,
) -> MutVoidPtr {
    ASL_CLIENT_STUB
}

fn asl_close(_env: &mut Environment, _client: MutVoidPtr) {}

fn asl_new(env: &mut Environment, kind: u32) -> MutVoidPtr {
    if kind > 1 {
        return MutVoidPtr::null();
    }
    let msg = env.mem.alloc(4);
    env.libc_state.asl.messages.insert(msg, Vec::new());
    msg
}

fn asl_free(env: &mut Environment, msg: MutVoidPtr) {
    if let Some(fields) = env.libc_state.asl.messages.remove(&msg) {
        for (key, value) in fields {
            env.mem.free(key.cast());
            if !value.is_null() {
                env.mem.free(value.cast());
            }
        }
        env.mem.free(msg);
    }
}

fn asl_set(env: &mut Environment, msg: MutVoidPtr, key: ConstPtr<u8>, value: ConstPtr<u8>) -> i32 {
    let Some(fields) = env.libc_state.asl.messages.get_mut(&msg) else {
        return -1;
    };
    if key.is_null() || env.mem.read(key) == 0 {
        return -1;
    }
    let key = env.mem.cstr_at(key).to_vec();
    let copy = if value.is_null() {
        MutPtr::null()
    } else {
        let bytes = env.mem.cstr_at(value).to_vec();
        env.mem.alloc_and_write_cstr(&bytes)
    };
    if let Some((_, old)) = fields.iter_mut().find(|(k, _)| env.mem.cstr_at(*k) == key) {
        if !old.is_null() {
            env.mem.free(old.cast());
        }
        *old = copy;
    } else {
        fields.push((env.mem.alloc_and_write_cstr(&key), copy));
    }
    0
}

fn asl_send(env: &mut Environment, _client: MutVoidPtr, msg: MutVoidPtr) -> i32 {
    // Like asl_log, accept valid messages without forwarding guest data
    // to the host's system log.
    if env.libc_state.asl.messages.contains_key(&msg) {
        0
    } else {
        -1
    }
}

fn asl_set_query(
    _env: &mut Environment,
    _msg: MutVoidPtr,
    _key: ConstPtr<u8>,
    _value: ConstPtr<u8>,
    _op: u32,
) -> i32 {
    0
}

fn asl_log(
    _env: &mut Environment,
    _client: MutVoidPtr,
    _msg: MutVoidPtr,
    _level: i32,
    _format: ConstPtr<u8>,
) -> i32 {
    // Ignore; touchHLE already logs app warnings at a higher level.
    0
}

fn asl_vlog(
    _env: &mut Environment,
    _client: MutVoidPtr,
    _msg: MutVoidPtr,
    _level: i32,
    _format: ConstPtr<u8>,
    _ap: MutVoidPtr,
) -> i32 {
    0
}

fn asl_add_log_file(_env: &mut Environment, _client: MutVoidPtr, _fd: i32) -> i32 {
    0
}

fn asl_remove_log_file(_env: &mut Environment, _client: MutVoidPtr, _fd: i32) -> i32 {
    0
}

fn asl_set_filter(_env: &mut Environment, _client: MutVoidPtr, _mask: i32) -> i32 {
    0
}

/// Legacy convenience wrapper (iOS 7+, deprecated in 10.0): games such as
/// Asphalt 9 log through this instead of the `asl_*` handle-based API.
/// It is `printf`-variadic in C, so only the fixed prefix is registered;
/// the message is forwarded to the host log rather than silently dropped.
fn asl_log_message(
    _env: &mut Environment,
    level: i32,
    format: ConstPtr<u8>,
) -> i32 {
    if let Ok(message) = _env.mem.cstr_at_utf8(format) {
        log_dbg!(
            "asl_log_message(level={}): {}",
            level,
            message
        );
    }
    0
}

fn asl_get(env: &mut Environment, msg: MutVoidPtr, key: ConstPtr<u8>) -> ConstPtr<u8> {
    if key.is_null() {
        return ConstPtr::null();
    }
    env.libc_state.asl.messages.get(&msg)
        .and_then(|fields| fields.iter().find(|(k, _)| env.mem.cstr_at(*k) == env.mem.cstr_at(key)))
        .map_or(ConstPtr::null(), |(_, value)| value.cast_const())
}

fn asl_key(env: &mut Environment, msg: MutVoidPtr, index: u32) -> ConstPtr<u8> {
    env.libc_state.asl.messages.get(&msg)
        .and_then(|fields| fields.get(index as usize))
        .map_or(ConstPtr::null(), |(key, _)| key.cast_const())
}

/// `aslresponse asl_search(aslclient client, const char *query)` — returns
/// NULL when no matching messages exist, which is always the case here.
fn asl_search(_env: &mut Environment, _client: MutVoidPtr, _query: ConstPtr<u8>) -> MutVoidPtr {
    MutVoidPtr::null()
}

/// `aslmsg aslresponse_next(aslresponse response)` — empty response.
fn aslresponse_next(_env: &mut Environment, _response: MutVoidPtr) -> MutVoidPtr {
    MutVoidPtr::null()
}

/// `void aslresponse_free(aslresponse response)`.
fn aslresponse_free(_env: &mut Environment, _response: MutVoidPtr) {}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(asl_open(_, _, _)),
    export_c_func!(asl_close(_)),
    export_c_func!(asl_send(_, _)),
    export_c_func!(asl_new(_)),
    export_c_func!(asl_free(_)),
    export_c_func!(asl_set(_, _, _)),
    export_c_func!(asl_set_query(_, _, _, _)),
    // asl_log / asl_vlog are variadic in C; touchHLE ignores the payload,
    // so we only register the fixed arguments.
    export_c_func!(asl_log(_, _, _, _)),
    export_c_func!(asl_vlog(_, _, _, _, _)),
    export_c_func!(asl_add_log_file(_, _)),
    export_c_func!(asl_remove_log_file(_, _)),
    export_c_func!(asl_set_filter(_, _)),
    export_c_func!(asl_log_message(_, _)),
    export_c_func!(asl_get(_, _)),
    export_c_func!(asl_key(_, _)),
    export_c_func!(asl_search(_, _)),
    export_c_func!(aslresponse_next(_)),
    export_c_func!(aslresponse_free(_)),
];

#[test]
fn asl_messages_own_independent_values() {
    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let options = crate::options::Options {
        headless: true,
        popup_errors: false,
        ..Default::default()
    };
    let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
    let mut env = Environment::new_without_app(options, icon).unwrap();
    let a = asl_new(&mut env, 0);
    let b = asl_new(&mut env, 0);
    let key = env.mem.alloc_and_write_cstr(b"Message").cast_const();
    let value = env.mem.alloc_and_write_cstr(b"hello");
    assert_eq!(asl_set(&mut env, a, key, value.cast_const()), 0);
    env.mem.free(value.cast());
    let stored = asl_get(&mut env, a, key);
    assert_eq!(env.mem.cstr_at(stored), b"hello");
    assert!(asl_get(&mut env, b, key).is_null());
    assert_eq!(asl_send(&mut env, MutVoidPtr::null(), a), 0);
    asl_free(&mut env, a);
    asl_free(&mut env, b);
    env.mem.free(key.cast_mut().cast());
}
