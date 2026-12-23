/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Guest-local libcache, with application-provided ownership/equality callbacks.
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::libc::errno::{EAGAIN, EINVAL, ENOENT, ENOMEM};
use crate::mem::{ConstPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::collections::HashMap;

type Obj = MutVoidPtr;
#[derive(Clone, Copy)]
struct Entry { token: u64, key: Obj, value: Obj, refs: u32, removed: bool }
struct Cache { callbacks: [u32; 10], entries: Vec<Entry>, next: u64 }
#[derive(Default)]
pub struct State { caches: HashMap<u32, Cache> }
fn state(env: &mut Environment) -> &mut State { &mut env.libc_state.system_components.cache }
fn attrs(env: &Environment, cache: Obj) -> Option<[u32; 10]> {
    env.libc_state.system_components.cache.caches.get(&cache.to_bits()).map(|c| c.callbacks)
}
fn call_void(env: &mut Environment, cb: u32, val: Obj, user: u32) {
    if cb != 0 {
        let (): () = GuestFunction::from_addr_with_thumb_bit(cb).call_from_host(env, (val, Obj::from_bits(user)));
    }
}
fn call_equal(env: &mut Environment, cb: u32, a: Obj, b: Obj, user: u32) -> bool {
    if cb == 0 { return a == b; }
    GuestFunction::from_addr_with_thumb_bit(cb).call_from_host(env, (a, b, Obj::from_bits(user)))
}
fn find(env: &mut Environment, cache: Obj, key: Obj, callbacks: [u32; 10]) -> Option<Entry> {
    let entries = state(env).caches.get(&cache.to_bits())?.entries.clone();
    for entry in entries {
        if !entry.removed && call_equal(env, callbacks[2], entry.key, key, callbacks[8]) {
            if let Some(current) = state(env).caches.get(&cache.to_bits()).and_then(|c| c.entries.iter().find(|e| e.token == entry.token && !e.removed)) {
                return Some(*current);
            }
        }
    }
    None
}
fn cache_create(env: &mut Environment, name: ConstPtr<u8>, attrs: ConstPtr<u32>, out: MutPtr<Obj>) -> i32 {
    if name.is_null() || attrs.is_null() || out.is_null() { return EINVAL; }
    let version = env.mem.read(attrs);
    if !matches!(version, 1 | 2) { return EINVAL; }
    let mut callbacks = [0; 10];
    for index in 0..if version == 2 { 10 } else { 9 } {
        callbacks[index] = env.mem.read(attrs + index as u32);
    }
    let cache = env.mem.alloc(4);
    state(env).caches.insert(cache.to_bits(), Cache { callbacks, entries: Vec::new(), next: 0 });
    env.mem.write(out, cache); 0
}
fn cleanup(env: &mut Environment, cache: Obj, token: u64, callbacks: [u32; 10]) {
    let removed = {
        let Some(c) = state(env).caches.get_mut(&cache.to_bits()) else { return; };
        let Some(i) = c.entries.iter().position(|e| e.token == token && e.removed && e.refs == 0) else { return; };
        let entry = c.entries.remove(i);
        let last = !c.entries.iter().any(|e| e.value == entry.value);
        (entry.value, last)
    };
    if removed.1 { call_void(env, callbacks[5], removed.0, callbacks[8]); }
}
fn mark_removed(env: &mut Environment, cache: Obj, token: u64, callbacks: [u32; 10]) {
    let key = {
        let Some(c) = state(env).caches.get_mut(&cache.to_bits()) else { return; };
        let Some(e) = c.entries.iter_mut().find(|e| e.token == token && !e.removed) else { return; };
        e.removed = true; e.key
    };
    call_void(env, callbacks[4], key, callbacks[8]);
    cleanup(env, cache, token, callbacks);
}
fn cache_set_and_retain(env: &mut Environment, cache: Obj, key: Obj, val: Obj, _cost: GuestUSize) -> i32 {
    let Some(cb) = attrs(env, cache) else { return EINVAL; };
    if key.is_null() || val.is_null() { return EINVAL; }
    if let Some(old) = find(env, cache, key, cb) {
        if old.value == val {
            if let Some(e) = state(env).caches.get_mut(&cache.to_bits()).and_then(|c| c.entries.iter_mut().find(|e| e.token == old.token)) {
                e.refs = e.refs.saturating_add(1); return 0;
            }
        }
        mark_removed(env, cache, old.token, cb);
    }
    let retained_key = if cb[3] != 0 {
        let out = env.mem.alloc_and_write(Obj::null());
        let (): () = GuestFunction::from_addr_with_thumb_bit(cb[3]).call_from_host(env, (key, out, Obj::from_bits(cb[8])));
        let retained = env.mem.read(out); env.mem.free(out.cast()); retained
    } else { key };
    if retained_key.is_null() { return ENOMEM; }
    let Some(c) = state(env).caches.get_mut(&cache.to_bits()) else { return EINVAL; };
    let is_new = !c.entries.iter().any(|e| e.value == val);
    let token = c.next; c.next = c.next.wrapping_add(1);
    c.entries.push(Entry { token, key: retained_key, value: val, refs: 1, removed: false });
    if is_new { call_void(env, cb[9], val, cb[8]); }
    0
}
fn cache_get_and_retain(env: &mut Environment, cache: Obj, key: Obj, out: MutPtr<Obj>) -> i32 {
    let Some(cb) = attrs(env, cache) else { return EINVAL; };
    if out.is_null() || key.is_null() { return EINVAL; }
    env.mem.write(out, Ptr::null());
    let Some(entry) = find(env, cache, key, cb) else { return ENOENT; };
    // A non-purgeable callback can report that the cached data was purged.
    if entry.refs == 0 && cb[6] != 0 {
        let ok: bool = GuestFunction::from_addr_with_thumb_bit(cb[6]).call_from_host(env, (entry.value, Obj::from_bits(cb[8])));
        if !ok { mark_removed(env, cache, entry.token, cb); return ENOENT; }
    }
    let Some(e) = state(env).caches.get_mut(&cache.to_bits()).and_then(|c| c.entries.iter_mut().find(|e| e.token == entry.token && !e.removed)) else { return ENOENT; };
    e.refs = e.refs.saturating_add(1);
    env.mem.write(out, entry.value); 0
}
fn cache_release_value(env: &mut Environment, cache: Obj, value: Obj) -> i32 {
    let Some(cb) = attrs(env, cache) else { return EINVAL; };
    let (token, no_refs, removed) = {
        let Some(c) = state(env).caches.get_mut(&cache.to_bits()) else { return EINVAL; };
        let Some(e) = c.entries.iter_mut().find(|e| e.value == value && e.refs > 0) else { return ENOENT; };
        e.refs -= 1;
        let (token, removed) = (e.token, e.removed);
        (token, !c.entries.iter().any(|e| e.value == value && e.refs > 0), removed)
    };
    if no_refs && !removed { call_void(env, cb[7], value, cb[8]); }
    if removed { cleanup(env, cache, token, cb); }
    0
}
fn cache_remove(env: &mut Environment, cache: Obj, key: Obj) -> i32 {
    let Some(cb) = attrs(env, cache) else { return EINVAL; };
    let Some(entry) = find(env, cache, key, cb) else { return ENOENT; };
    mark_removed(env, cache, entry.token, cb); 0
}
fn cache_remove_all(env: &mut Environment, cache: Obj) -> i32 {
    let Some(cb) = attrs(env, cache) else { return EINVAL; };
    let tokens: Vec<u64> = state(env).caches[&cache.to_bits()].entries.iter().filter(|e| !e.removed).map(|e| e.token).collect();
    for token in tokens { mark_removed(env, cache, token, cb); } 0
}
fn cache_destroy(env: &mut Environment, cache: Obj) -> i32 {
    if cache_remove_all(env, cache) != 0 { return EINVAL; }
    if state(env).caches.get(&cache.to_bits()).is_some_and(|c| !c.entries.is_empty()) { return EAGAIN; }
    if state(env).caches.remove(&cache.to_bits()).is_some() { env.mem.free(cache); }
    0
}
fn hash_bytes(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5u32, |hash, byte| (hash ^ *byte as u32).wrapping_mul(0x01000193))
}
fn cache_hash_byte_string(env: &mut Environment, data: ConstPtr<u8>, size: GuestUSize) -> u32 {
    if data.is_null() { return 0; } hash_bytes(env.mem.bytes_at(data, size))
}
fn cache_key_hash_cb_cstring(env: &mut Environment, key: Obj, _user: Obj) -> u32 {
    if key.is_null() { return 0; } hash_bytes(env.mem.cstr_at(key.cast::<u8>()))
}
fn cache_key_hash_cb_integer(_env: &mut Environment, key: Obj, _user: Obj) -> u32 { key.to_bits() }
fn cache_key_is_equal_cb_cstring(env: &mut Environment, a: Obj, b: Obj, _user: Obj) -> bool {
    if a.is_null() || b.is_null() { return a == b; }
    env.mem.cstr_at(a.cast::<u8>()) == env.mem.cstr_at(b.cast::<u8>())
}
fn cache_key_is_equal_cb_integer(_env: &mut Environment, a: Obj, b: Obj, _user: Obj) -> bool { a == b }
fn cache_release_cb_free(env: &mut Environment, value: Obj, _user: Obj) {
    if !value.is_null() && env.mem.is_known_allocation(value.to_bits()) { env.mem.free(value); }
}
fn cache_value_make_purgeable_cb(_env: &mut Environment, _value: Obj, _user: Obj) {
    // Guest heap has no purgeable pages; cached contents remain resident.
}
fn cache_value_make_nonpurgeable_cb(_env: &mut Environment, _value: Obj, _user: Obj) -> bool { true }

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(cache_create(_, _, _)),
    export_c_func!(cache_set_and_retain(_, _, _, _)),
    export_c_func!(cache_get_and_retain(_, _, _)),
    export_c_func!(cache_release_value(_, _)),
    export_c_func!(cache_remove(_, _)),
    export_c_func!(cache_remove_all(_)),
    export_c_func!(cache_destroy(_)),
    export_c_func!(cache_hash_byte_string(_, _)),
    export_c_func!(cache_key_hash_cb_cstring(_, _)),
    export_c_func!(cache_key_hash_cb_integer(_, _)),
    export_c_func!(cache_key_is_equal_cb_cstring(_, _, _)),
    export_c_func!(cache_key_is_equal_cb_integer(_, _, _)),
    export_c_func!(cache_release_cb_free(_, _)),
    export_c_func!(cache_value_make_purgeable_cb(_, _)),
    export_c_func!(cache_value_make_nonpurgeable_cb(_, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/libcache.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[], function_exports: &[FUNCTIONS],
};
