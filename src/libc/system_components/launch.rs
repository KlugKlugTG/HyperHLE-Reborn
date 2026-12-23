/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Legacy launchd message objects. The guest has no launchd daemon; service
//! requests return a real error object rather than fake success.
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::libc::errno::{set_errno, ENOENT, ENOTSUP, EINVAL};
use crate::mem::{ConstPtr, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::collections::{BTreeMap, HashMap};

type Obj = MutVoidPtr;
#[derive(Clone)]
enum Data {
    Dict(BTreeMap<Vec<u8>, Obj>), Array(Vec<Obj>), Fd(i32), Integer(i64),
    Real(f64), Bool(bool), String(MutPtr<u8>), Opaque(MutVoidPtr, GuestUSize),
    Errno(i32), Machport(u32),
}
impl Data {
    fn kind(&self) -> u32 {
        match self { Self::Dict(_) => 1, Self::Array(_) => 2, Self::Fd(_) => 3,
            Self::Integer(_) => 4, Self::Real(_) => 5, Self::Bool(_) => 6,
            Self::String(_) => 7, Self::Opaque(..) => 8, Self::Errno(_) => 9, Self::Machport(_) => 10 }
    }
}
#[derive(Default)]
pub struct State { objects: HashMap<u32, Data> }
fn state(env: &mut Environment) -> &mut State { &mut env.libc_state.system_components.launch }
fn data(env: &Environment, obj: Obj) -> Option<&Data> {
    env.libc_state.system_components.launch.objects.get(&obj.to_bits())
}
fn make(env: &mut Environment, val: Data) -> Obj {
    let obj = env.mem.alloc(4);
    env.mem.write(obj.cast::<u32>(), val.kind());
    state(env).objects.insert(obj.to_bits(), val);
    obj
}
fn launch_data_alloc(env: &mut Environment, kind: u32) -> Obj {
    let val = match kind {
        1 => Data::Dict(BTreeMap::new()), 2 => Data::Array(Vec::new()), 3 => Data::Fd(-1),
        4 => Data::Integer(0), 5 => Data::Real(0.0), 6 => Data::Bool(false),
        7 => Data::String(env.mem.alloc_and_write_cstr(b"")), 8 => Data::Opaque(Ptr::null(), 0),
        9 => Data::Errno(0), 10 => Data::Machport(0), _ => return Ptr::null(),
    };
    make(env, val)
}
fn launch_data_get_type(env: &mut Environment, obj: Obj) -> u32 { data(env, obj).map_or(0, Data::kind) }
fn destroy_data(env: &mut Environment, val: Data) {
    match val {
        Data::Dict(items) => for item in items.into_values() { launch_data_free(env, item); },
        Data::Array(items) => for item in items { launch_data_free(env, item); },
        Data::String(ptr) => if !ptr.is_null() { env.mem.free(ptr.cast()); },
        Data::Opaque(ptr, _) => if !ptr.is_null() { env.mem.free(ptr); },
        _ => {}
    }
}
fn launch_data_free(env: &mut Environment, obj: Obj) {
    if let Some(val) = state(env).objects.remove(&obj.to_bits()) {
        destroy_data(env, val); env.mem.free(obj);
    }
}
fn replace_data(env: &mut Environment, obj: Obj, val: Data) -> bool {
    if launch_data_get_type(env, obj) != val.kind() { destroy_data(env, val); return false; }
    if let Some(old) = state(env).objects.insert(obj.to_bits(), val) { destroy_data(env, old); }
    true
}
fn launch_data_new_fd(env: &mut Environment, val: i32) -> Obj { make(env, Data::Fd(val)) }
fn launch_data_get_fd(env: &mut Environment, obj: Obj) -> i32 { match data(env, obj) { Some(Data::Fd(val)) => *val, _ => -1 } }
fn launch_data_set_fd(env: &mut Environment, obj: Obj, val: i32) -> bool { replace_data(env, obj, Data::Fd(val)) }
fn launch_data_new_integer(env: &mut Environment, val: i64) -> Obj { make(env, Data::Integer(val)) }
fn launch_data_get_integer(env: &mut Environment, obj: Obj) -> i64 { match data(env, obj) { Some(Data::Integer(val)) => *val, _ => 0 } }
fn launch_data_set_integer(env: &mut Environment, obj: Obj, val: i64) -> bool { replace_data(env, obj, Data::Integer(val)) }
fn launch_data_new_real(env: &mut Environment, val: f64) -> Obj { make(env, Data::Real(val)) }
fn launch_data_get_real(env: &mut Environment, obj: Obj) -> f64 { match data(env, obj) { Some(Data::Real(val)) => *val, _ => 0.0 } }
fn launch_data_set_real(env: &mut Environment, obj: Obj, val: f64) -> bool { replace_data(env, obj, Data::Real(val)) }
fn launch_data_new_bool(env: &mut Environment, val: bool) -> Obj { make(env, Data::Bool(val)) }
fn launch_data_get_bool(env: &mut Environment, obj: Obj) -> bool { match data(env, obj) { Some(Data::Bool(val)) => *val, _ => false } }
fn launch_data_set_bool(env: &mut Environment, obj: Obj, val: bool) -> bool { replace_data(env, obj, Data::Bool(val)) }
fn launch_data_new_machport(env: &mut Environment, val: u32) -> Obj { make(env, Data::Machport(val)) }
fn launch_data_get_machport(env: &mut Environment, obj: Obj) -> u32 { match data(env, obj) { Some(Data::Machport(val)) => *val, _ => 0 } }
fn launch_data_set_machport(env: &mut Environment, obj: Obj, val: u32) -> bool { replace_data(env, obj, Data::Machport(val)) }

fn launch_data_get_errno(env: &mut Environment, obj: Obj) -> i32 { match data(env, obj) { Some(Data::Errno(val)) => *val, _ => 0 } }
fn copy_string(env: &mut Environment, val: ConstPtr<u8>) -> MutPtr<u8> {
    if val.is_null() { return Ptr::null(); }
    let bytes = env.mem.cstr_at(val).to_vec(); env.mem.alloc_and_write_cstr(&bytes)
}
fn launch_data_new_string(env: &mut Environment, val: ConstPtr<u8>) -> Obj {
    let ptr = copy_string(env, val); if ptr.is_null() { return Ptr::null(); }
    make(env, Data::String(ptr))
}
fn launch_data_get_string(env: &mut Environment, obj: Obj) -> ConstPtr<u8> {
    match data(env, obj) { Some(Data::String(ptr)) => ptr.cast_const(), _ => Ptr::null() }
}
fn launch_data_set_string(env: &mut Environment, obj: Obj, val: ConstPtr<u8>) -> bool {
    let ptr = copy_string(env, val); !ptr.is_null() && replace_data(env, obj, Data::String(ptr))
}
fn copy_opaque(env: &mut Environment, val: ConstVoidPtr, size: GuestUSize) -> MutVoidPtr {
    if size != 0 && val.is_null() { return Ptr::null(); }
    let bytes = if size == 0 { Vec::new() } else { env.mem.bytes_at(val.cast(), size).to_vec() };
    let ptr = env.mem.alloc(size.max(1));
    if size != 0 { env.mem.bytes_at_mut(ptr.cast(), size).copy_from_slice(&bytes); } ptr
}
fn launch_data_new_opaque(env: &mut Environment, val: ConstVoidPtr, size: GuestUSize) -> Obj {
    let ptr = copy_opaque(env, val, size); if ptr.is_null() { return Ptr::null(); }
    make(env, Data::Opaque(ptr, size))
}
fn launch_data_get_opaque(env: &mut Environment, obj: Obj) -> ConstVoidPtr {
    match data(env, obj) { Some(Data::Opaque(ptr, _)) => ptr.cast_const(), _ => Ptr::null() }
}
fn launch_data_get_opaque_size(env: &mut Environment, obj: Obj) -> GuestUSize {
    match data(env, obj) { Some(Data::Opaque(_, size)) => *size, _ => 0 }
}
fn launch_data_set_opaque(env: &mut Environment, obj: Obj, val: ConstVoidPtr, size: GuestUSize) -> bool {
    let ptr = copy_opaque(env, val, size); !ptr.is_null() && replace_data(env, obj, Data::Opaque(ptr, size))
}
fn launch_data_dict_insert(env: &mut Environment, obj: Obj, val: Obj, key: ConstPtr<u8>) -> bool {
    if key.is_null() || val == obj || data(env, val).is_none() { return false; }
    let key = env.mem.cstr_at(key).to_vec();
    let Some(Data::Dict(items)) = state(env).objects.get_mut(&obj.to_bits()) else { return false; };
    let previous = items.insert(key, val);
    if let Some(old) = previous { if old != val { launch_data_free(env, old); } }
    true
}
fn launch_data_dict_lookup(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> Obj {
    if key.is_null() { return Ptr::null(); }
    match data(env, obj) {
        Some(Data::Dict(items)) => items.get(env.mem.cstr_at(key)).copied().unwrap_or(Ptr::null()),
        _ => Ptr::null(),
    }
}
fn launch_data_dict_remove(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> bool {
    if key.is_null() { return false; }
    let key = env.mem.cstr_at(key).to_vec();
    let Some(Data::Dict(items)) = state(env).objects.get_mut(&obj.to_bits()) else { return false; };
    if let Some(old) = items.remove(&key) { launch_data_free(env, old); true } else { false }
}
fn launch_data_dict_get_count(env: &mut Environment, obj: Obj) -> GuestUSize {
    match data(env, obj) { Some(Data::Dict(items)) => items.len() as GuestUSize, _ => 0 }
}
fn launch_data_dict_iterate(env: &mut Environment, obj: Obj, callback: GuestFunction, context: MutVoidPtr) {
    if callback == GuestFunction::null_ptr() { return; }
    let Some(Data::Dict(items)) = data(env, obj).cloned() else { return; };
    for (key, val) in items {
        if data(env, val).is_none() { continue; }
        let key = env.mem.alloc_and_write_cstr(&key);
        let (): () = callback.call_from_host(env, (val, key.cast_const(), context));
        env.mem.free(key.cast());
    }
}
fn launch_data_array_set_index(env: &mut Environment, obj: Obj, val: Obj, index: GuestUSize) -> bool {
    if val == obj || data(env, val).is_none() || index > 1_000_000 { return false; }
    let Some(Data::Array(items)) = state(env).objects.get_mut(&obj.to_bits()) else { return false; };
    if index as usize >= items.len() { items.resize(index as usize + 1, Ptr::null()); }
    let old = std::mem::replace(&mut items[index as usize], val);
    if old != val { launch_data_free(env, old); }
    true
}
fn launch_data_array_get_index(env: &mut Environment, obj: Obj, index: GuestUSize) -> Obj {
    match data(env, obj) { Some(Data::Array(items)) => items.get(index as usize).copied().unwrap_or(Ptr::null()), _ => Ptr::null() }
}
fn launch_data_array_get_count(env: &mut Environment, obj: Obj) -> GuestUSize {
    match data(env, obj) { Some(Data::Array(items)) => items.len() as GuestUSize, _ => 0 }
}
fn copy_inner(env: &mut Environment, obj: Obj, depth: usize) -> Obj {
    if depth >= 64 { return Ptr::null(); }
    let Some(val) = data(env, obj).cloned() else { return Ptr::null(); };
    let val = match val {
        Data::Dict(items) => Data::Dict(items.into_iter().map(|(key, obj)| (key, copy_inner(env, obj, depth + 1))).collect()),
        Data::Array(items) => Data::Array(items.into_iter().map(|obj| copy_inner(env, obj, depth + 1)).collect()),
        Data::String(ptr) => Data::String(copy_string(env, ptr.cast_const())),
        Data::Opaque(ptr, size) => Data::Opaque(copy_opaque(env, ptr.cast_const(), size), size),
        val => val,
    };
    make(env, val)
}
fn launch_data_copy(env: &mut Environment, obj: Obj) -> Obj { copy_inner(env, obj, 0) }
fn launch_msg(env: &mut Environment, _message: Obj) -> Obj {
    make(env, Data::Errno(ENOTSUP))
}
fn launch_activate_socket(env: &mut Environment, _name: ConstPtr<u8>, fds: MutPtr<MutPtr<i32>>, count: MutPtr<GuestUSize>) -> i32 {
    if fds.is_null() || count.is_null() { return EINVAL; }
    env.mem.write(fds, Ptr::null()); env.mem.write(count, 0); ENOENT
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(launch_data_alloc(_)),
    export_c_func!(launch_data_free(_)),
    export_c_func!(launch_data_copy(_)),
    export_c_func!(launch_data_get_type(_)),
    export_c_func!(launch_data_get_errno(_)),
    export_c_func!(launch_data_new_string(_)),
    export_c_func!(launch_data_get_string(_)),
    export_c_func!(launch_data_set_string(_, _)),
    export_c_func!(launch_data_new_opaque(_, _)),
    export_c_func!(launch_data_get_opaque(_)),
    export_c_func!(launch_data_get_opaque_size(_)),
    export_c_func!(launch_data_set_opaque(_, _, _)),
    export_c_func!(launch_data_dict_insert(_, _, _)),
    export_c_func!(launch_data_dict_lookup(_, _)),
    export_c_func!(launch_data_dict_remove(_, _)),
    export_c_func!(launch_data_dict_get_count(_)),
    export_c_func!(launch_data_dict_iterate(_, _, _)),
    export_c_func!(launch_data_array_set_index(_, _, _)),
    export_c_func!(launch_data_array_get_index(_, _)),
    export_c_func!(launch_data_array_get_count(_)),
    export_c_func!(launch_msg(_)),
    export_c_func!(launch_activate_socket(_, _, _)),
    export_c_func!(launch_data_new_fd(_)),
    export_c_func!(launch_data_get_fd(_)),
    export_c_func!(launch_data_set_fd(_, _)),
    export_c_func!(launch_data_new_integer(_)),
    export_c_func!(launch_data_get_integer(_)),
    export_c_func!(launch_data_set_integer(_, _)),
    export_c_func!(launch_data_new_real(_)),
    export_c_func!(launch_data_get_real(_)),
    export_c_func!(launch_data_set_real(_, _)),
    export_c_func!(launch_data_new_bool(_)),
    export_c_func!(launch_data_get_bool(_)),
    export_c_func!(launch_data_set_bool(_, _)),
    export_c_func!(launch_data_new_machport(_)),
    export_c_func!(launch_data_get_machport(_)),
    export_c_func!(launch_data_set_machport(_, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/liblaunch.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[], function_exports: &[FUNCTIONS],
};
