/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Guest-local XPC objects and disconnected virtual connections.
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant, HostDylib};
use crate::libc::blocks::{_Block_copy, _Block_release};
use crate::mem::{ConstPtr, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::collections::{BTreeMap, HashMap};

type Obj = MutVoidPtr;
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind { Null, Bool, Int64, UInt64, Double, String, Data, Dictionary, Array, Connection, Error }

#[derive(Clone)]
enum Value {
    Null, Bool(bool), Int64(i64), UInt64(u64), Double(f64),
    String(MutPtr<u8>, GuestUSize), Data(MutPtr<u8>, GuestUSize),
    Dict(BTreeMap<Vec<u8>, Obj>), Array(Vec<Obj>),
    Connection { name: MutPtr<u8>, queue: Obj, handler: ConstVoidPtr, resumed: bool, notified: bool },
    Error,
}
impl Value {
    fn kind(&self) -> Kind {
        match self {
            Self::Null => Kind::Null, Self::Bool(_) => Kind::Bool,
            Self::Int64(_) => Kind::Int64, Self::UInt64(_) => Kind::UInt64,
            Self::Double(_) => Kind::Double, Self::String(..) => Kind::String,
            Self::Data(..) => Kind::Data, Self::Dict(_) => Kind::Dictionary,
            Self::Array(_) => Kind::Array, Self::Connection { .. } => Kind::Connection,
            Self::Error => Kind::Error,
        }
    }
}
struct Entry { refs: u32, value: Value }
#[derive(Default)]
pub struct State {
    objects: HashMap<u32, Entry>,
    types: HashMap<Kind, ConstVoidPtr>,
    error: Option<Obj>,
    interrupted: Option<Obj>,
    error_description: Option<MutPtr<u8>>,
    bool_true: Option<Obj>,
    bool_false: Option<Obj>,
}
fn state(env: &mut Environment) -> &mut State { &mut env.libc_state.system_components.xpc }
fn value(env: &Environment, obj: Obj) -> Option<&Value> {
    env.libc_state.system_components.xpc.objects.get(&obj.to_bits()).map(|e| &e.value)
}
fn make(env: &mut Environment, value: Value) -> Obj {
    let obj = env.mem.alloc(4);
    env.mem.write(obj.cast::<u32>(), 0);
    state(env).objects.insert(obj.to_bits(), Entry { refs: 1, value });
    obj
}
fn type_ptr(env: &mut Environment, kind: Kind) -> ConstVoidPtr {
    if let Some(&ptr) = state(env).types.get(&kind) { return ptr; }
    let ptr: ConstVoidPtr = env.mem.alloc_and_write(kind as u32 + 1).cast().cast_const();
    state(env).types.insert(kind, ptr); ptr
}
fn invalid(env: &mut Environment) -> Obj {
    if let Some(error) = state(env).error { return error; }
    let error = make(env, Value::Error);
    state(env).objects.get_mut(&error.to_bits()).unwrap().refs = u32::MAX;
    state(env).error = Some(error); error
}
fn interrupted(env: &mut Environment) -> Obj {
    if let Some(error) = state(env).interrupted { return error; }
    let error = make(env, Value::Error);
    state(env).objects.get_mut(&error.to_bits()).unwrap().refs = u32::MAX;
    state(env).interrupted = Some(error); error
}
fn xpc_retain(env: &mut Environment, obj: Obj) -> Obj {
    if let Some(entry) = state(env).objects.get_mut(&obj.to_bits()) {
        entry.refs = entry.refs.saturating_add(1); obj
    } else { Ptr::null() }
}
fn xpc_release(env: &mut Environment, obj: Obj) {
    let Some(entry) = state(env).objects.get_mut(&obj.to_bits()) else { return; };
    if entry.refs == u32::MAX { return; }
    if entry.refs > 1 { entry.refs -= 1; return; }
    let Some(entry) = state(env).objects.remove(&obj.to_bits()) else { return; };
    match entry.value {
        Value::Dict(items) => for item in items.into_values() { xpc_release(env, item); },
        Value::Array(items) => for item in items { xpc_release(env, item); },
        Value::String(ptr, _) | Value::Data(ptr, _) => if !ptr.is_null() { env.mem.free(ptr.cast()); },
        Value::Connection { name, handler, .. } => {
            if !name.is_null() { env.mem.free(name.cast()); }
            if !handler.is_null() { _Block_release(env, handler); }
        }
        _ => {}
    }
    env.mem.free(obj);
}
fn xpc_get_type(env: &mut Environment, obj: Obj) -> ConstVoidPtr {
    let Some(kind) = value(env, obj).map(Value::kind) else { return Ptr::null(); };
    type_ptr(env, kind)
}
fn xpc_null_create(env: &mut Environment) -> Obj { make(env, Value::Null) }
fn xpc_bool_create(env: &mut Environment, val: bool) -> Obj {
    let existing = if val { state(env).bool_true } else { state(env).bool_false };
    if let Some(obj) = existing { return obj; }
    let obj = make(env, Value::Bool(val));
    state(env).objects.get_mut(&obj.to_bits()).unwrap().refs = u32::MAX;
    if val { state(env).bool_true = Some(obj); } else { state(env).bool_false = Some(obj); }
    obj
}
fn xpc_bool_get_value(env: &mut Environment, obj: Obj) -> bool { match value(env, obj) { Some(Value::Bool(val)) => *val, _ => false } }
fn xpc_int64_create(env: &mut Environment, val: i64) -> Obj { make(env, Value::Int64(val)) }
fn xpc_int64_get_value(env: &mut Environment, obj: Obj) -> i64 { match value(env, obj) { Some(Value::Int64(val)) => *val, _ => 0 } }
fn xpc_uint64_create(env: &mut Environment, val: u64) -> Obj { make(env, Value::UInt64(val)) }
fn xpc_uint64_get_value(env: &mut Environment, obj: Obj) -> u64 { match value(env, obj) { Some(Value::UInt64(val)) => *val, _ => 0 } }
fn xpc_double_create(env: &mut Environment, val: f64) -> Obj { make(env, Value::Double(val)) }
fn xpc_double_get_value(env: &mut Environment, obj: Obj) -> f64 { match value(env, obj) { Some(Value::Double(val)) => *val, _ => 0.0 } }

fn xpc_string_create(env: &mut Environment, string: ConstPtr<u8>) -> Obj {
    if string.is_null() { return Ptr::null(); }
    let bytes = env.mem.cstr_at(string).to_vec();
    let ptr = env.mem.alloc_and_write_cstr(&bytes);
    make(env, Value::String(ptr, bytes.len() as GuestUSize))
}
fn xpc_string_get_string_ptr(env: &mut Environment, obj: Obj) -> ConstPtr<u8> {
    match value(env, obj) { Some(Value::String(ptr, _)) => ptr.cast_const(), _ => Ptr::null() }
}
fn xpc_string_get_length(env: &mut Environment, obj: Obj) -> GuestUSize {
    match value(env, obj) { Some(Value::String(_, len)) => *len, _ => 0 }
}
fn xpc_data_create(env: &mut Environment, data: ConstVoidPtr, len: GuestUSize) -> Obj {
    if len != 0 && data.is_null() { return Ptr::null(); }
    let bytes = if len == 0 { Vec::new() } else { env.mem.bytes_at(data.cast(), len).to_vec() };
    let ptr: MutPtr<u8> = env.mem.alloc(len.max(1)).cast();
    if len != 0 { env.mem.bytes_at_mut(ptr, len).copy_from_slice(&bytes); }
    make(env, Value::Data(ptr, len))
}
fn xpc_data_get_length(env: &mut Environment, obj: Obj) -> GuestUSize {
    match value(env, obj) { Some(Value::Data(_, len)) => *len, _ => 0 }
}
fn xpc_data_get_bytes_ptr(env: &mut Environment, obj: Obj) -> ConstVoidPtr {
    match value(env, obj) { Some(Value::Data(ptr, _)) => ptr.cast().cast_const(), _ => Ptr::null() }
}
fn xpc_data_get_bytes(env: &mut Environment, obj: Obj, out: MutVoidPtr, offset: GuestUSize, len: GuestUSize) -> GuestUSize {
    let Some(Value::Data(ptr, size)) = value(env, obj) else { return 0; };
    let (ptr, size) = (*ptr, *size);
    let count = size.saturating_sub(offset).min(len);
    if count == 0 || out.is_null() { return 0; }
    let bytes = env.mem.bytes_at(ptr + offset, count).to_vec();
    env.mem.bytes_at_mut(out.cast(), count).copy_from_slice(&bytes); count
}
fn xpc_dictionary_create(env: &mut Environment, keys: ConstPtr<ConstPtr<u8>>, values: ConstPtr<Obj>, count: GuestUSize) -> Obj {
    if count != 0 && (keys.is_null() || values.is_null()) { return Ptr::null(); }
    let obj = make(env, Value::Dict(BTreeMap::new()));
    for index in 0..count {
        let key = env.mem.read(keys + index);
        let val = env.mem.read(values + index);
        xpc_dictionary_set_value(env, obj, key, val);
    }
    obj
}
fn xpc_dictionary_create_empty(env: &mut Environment) -> Obj {
    xpc_dictionary_create(env, Ptr::null(), Ptr::null(), 0)
}
fn xpc_dictionary_set_value(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, val: Obj) {
    if key.is_null() || !matches!(value(env, obj), Some(Value::Dict(_))) || val == obj { return; }
    let key = env.mem.cstr_at(key).to_vec();
    let retained = xpc_retain(env, val);
    let Some(Entry { value: Value::Dict(items), .. }) = state(env).objects.get_mut(&obj.to_bits()) else { return; };
    let previous = if retained.is_null() { items.remove(&key) } else { items.insert(key, retained) };
    if let Some(previous) = previous { xpc_release(env, previous); }
}
fn xpc_dictionary_get_value(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> Obj {
    if key.is_null() { return Ptr::null(); }
    match value(env, obj) {
        Some(Value::Dict(items)) => items.get(env.mem.cstr_at(key)).copied().unwrap_or(Ptr::null()),
        _ => Ptr::null(),
    }
}
fn xpc_dictionary_get_count(env: &mut Environment, obj: Obj) -> GuestUSize {
    match value(env, obj) { Some(Value::Dict(items)) => items.len() as GuestUSize, _ => 0 }
}
fn xpc_array_create(env: &mut Environment, values: ConstPtr<Obj>, count: GuestUSize) -> Obj {
    if count != 0 && values.is_null() { return Ptr::null(); }
    let obj = make(env, Value::Array(Vec::new()));
    for index in 0..count {
        let val = env.mem.read(values + index);
        xpc_array_append_value(env, obj, val);
    }
    obj
}
fn xpc_array_set_value(env: &mut Environment, obj: Obj, index: GuestUSize, val: Obj) {
    let Some(Value::Array(items)) = value(env, obj) else { return; };
    if val.is_null() || val == obj || (index != GuestUSize::MAX && index as usize >= items.len()) { return; }
    let val = xpc_retain(env, val);
    if val.is_null() { return; }
    let Some(Entry { value: Value::Array(items), .. }) = state(env).objects.get_mut(&obj.to_bits()) else { return; };
    if index == GuestUSize::MAX { items.push(val); }
    else {
        let old = std::mem::replace(&mut items[index as usize], val);
        xpc_release(env, old);
    }
}
fn xpc_array_append_value(env: &mut Environment, obj: Obj, val: Obj) {
    xpc_array_set_value(env, obj, GuestUSize::MAX, val)
}
fn xpc_array_get_value(env: &mut Environment, obj: Obj, index: GuestUSize) -> Obj {
    match value(env, obj) { Some(Value::Array(items)) => items.get(index as usize).copied().unwrap_or(Ptr::null()), _ => Ptr::null() }
}
fn xpc_array_get_count(env: &mut Environment, obj: Obj) -> GuestUSize {
    match value(env, obj) { Some(Value::Array(items)) => items.len() as GuestUSize, _ => 0 }
}
fn xpc_dictionary_get_bool(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> bool {
    let val = xpc_dictionary_get_value(env, obj, key); xpc_bool_get_value(env, val)
}
fn xpc_dictionary_set_bool(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, val: bool) {
    let val = xpc_bool_create(env, val); xpc_dictionary_set_value(env, obj, key, val); xpc_release(env, val);
}
fn xpc_array_get_bool(env: &mut Environment, obj: Obj, index: GuestUSize) -> bool {
    let val = xpc_array_get_value(env, obj, index); xpc_bool_get_value(env, val)
}
fn xpc_array_set_bool(env: &mut Environment, obj: Obj, index: GuestUSize, val: bool) {
    let val = xpc_bool_create(env, val); xpc_array_set_value(env, obj, index, val); xpc_release(env, val);
}
fn xpc_dictionary_get_int64(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> i64 {
    let val = xpc_dictionary_get_value(env, obj, key); xpc_int64_get_value(env, val)
}
fn xpc_dictionary_set_int64(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, val: i64) {
    let val = xpc_int64_create(env, val); xpc_dictionary_set_value(env, obj, key, val); xpc_release(env, val);
}
fn xpc_array_get_int64(env: &mut Environment, obj: Obj, index: GuestUSize) -> i64 {
    let val = xpc_array_get_value(env, obj, index); xpc_int64_get_value(env, val)
}
fn xpc_array_set_int64(env: &mut Environment, obj: Obj, index: GuestUSize, val: i64) {
    let val = xpc_int64_create(env, val); xpc_array_set_value(env, obj, index, val); xpc_release(env, val);
}
fn xpc_dictionary_get_uint64(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> u64 {
    let val = xpc_dictionary_get_value(env, obj, key); xpc_uint64_get_value(env, val)
}
fn xpc_dictionary_set_uint64(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, val: u64) {
    let val = xpc_uint64_create(env, val); xpc_dictionary_set_value(env, obj, key, val); xpc_release(env, val);
}
fn xpc_array_get_uint64(env: &mut Environment, obj: Obj, index: GuestUSize) -> u64 {
    let val = xpc_array_get_value(env, obj, index); xpc_uint64_get_value(env, val)
}
fn xpc_array_set_uint64(env: &mut Environment, obj: Obj, index: GuestUSize, val: u64) {
    let val = xpc_uint64_create(env, val); xpc_array_set_value(env, obj, index, val); xpc_release(env, val);
}
fn xpc_dictionary_get_double(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> f64 {
    let val = xpc_dictionary_get_value(env, obj, key); xpc_double_get_value(env, val)
}
fn xpc_dictionary_set_double(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, val: f64) {
    let val = xpc_double_create(env, val); xpc_dictionary_set_value(env, obj, key, val); xpc_release(env, val);
}
fn xpc_array_get_double(env: &mut Environment, obj: Obj, index: GuestUSize) -> f64 {
    let val = xpc_array_get_value(env, obj, index); xpc_double_get_value(env, val)
}
fn xpc_array_set_double(env: &mut Environment, obj: Obj, index: GuestUSize, val: f64) {
    let val = xpc_double_create(env, val); xpc_array_set_value(env, obj, index, val); xpc_release(env, val);
}
fn xpc_dictionary_set_string(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, string: ConstPtr<u8>) {
    let val = xpc_string_create(env, string); if !val.is_null() { xpc_dictionary_set_value(env, obj, key, val); xpc_release(env, val); }
}
fn xpc_dictionary_set_data(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, data: ConstVoidPtr, len: GuestUSize) {
    let val = xpc_data_create(env, data, len); if !val.is_null() { xpc_dictionary_set_value(env, obj, key, val); xpc_release(env, val); }
}
fn xpc_dictionary_get_data(env: &mut Environment, obj: Obj, key: ConstPtr<u8>, len: MutPtr<GuestUSize>) -> ConstVoidPtr {
    let val = xpc_dictionary_get_value(env, obj, key); let size = xpc_data_get_length(env, val); if !len.is_null() { env.mem.write(len, size); } xpc_data_get_bytes_ptr(env, val)
}
fn xpc_array_set_string(env: &mut Environment, obj: Obj, index: GuestUSize, string: ConstPtr<u8>) {
    let val = xpc_string_create(env, string); if !val.is_null() { xpc_array_set_value(env, obj, index, val); xpc_release(env, val); }
}
fn xpc_array_set_data(env: &mut Environment, obj: Obj, index: GuestUSize, data: ConstVoidPtr, len: GuestUSize) {
    let val = xpc_data_create(env, data, len); if !val.is_null() { xpc_array_set_value(env, obj, index, val); xpc_release(env, val); }
}
fn xpc_array_get_data(env: &mut Environment, obj: Obj, index: GuestUSize, len: MutPtr<GuestUSize>) -> ConstVoidPtr {
    let val = xpc_array_get_value(env, obj, index); let size = xpc_data_get_length(env, val); if !len.is_null() { env.mem.write(len, size); } xpc_data_get_bytes_ptr(env, val)
}
fn xpc_array_get_string(env: &mut Environment, obj: Obj, index: GuestUSize) -> ConstPtr<u8> {
    let val = xpc_array_get_value(env, obj, index); xpc_string_get_string_ptr(env, val)
}

fn error_description(env: &mut Environment) -> ConstPtr<u8> {
    if let Some(ptr) = state(env).error_description { return ptr.cast_const(); }
    let ptr = env.mem.alloc_and_write_cstr(b"Connection invalid");
    state(env).error_description = Some(ptr); ptr.cast_const()
}
fn xpc_dictionary_get_string(env: &mut Environment, obj: Obj, key: ConstPtr<u8>) -> ConstPtr<u8> {
    if !key.is_null() && matches!(value(env, obj), Some(Value::Error))
        && env.mem.cstr_at(key) == b"XPCErrorDescription" { return error_description(env); }
    let val = xpc_dictionary_get_value(env, obj, key);
    xpc_string_get_string_ptr(env, val)
}
fn xpc_copy_description(env: &mut Environment, obj: Obj) -> MutPtr<u8> {
    let desc = match value(env, obj) { Some(val) => format!("<XPC {:?} {:#x}>", val.kind(), obj.to_bits()), None => "<invalid XPC object>".to_string() };
    env.mem.alloc_and_write_cstr(desc.as_bytes())
}
fn call_block(env: &mut Environment, block: ConstVoidPtr, message: Obj) {
    if block.is_null() { return; }
    let invoke: u32 = env.mem.read(block.cast::<u32>() + 3);
    if invoke != 0 {
        let (): () = GuestFunction::from_addr_with_thumb_bit(invoke).call_from_host(env, (block, message));
    }
}
fn hyperhle_xpc_deliver(env: &mut Environment, context: Obj) {
    let block: ConstVoidPtr = env.mem.read(context.cast::<ConstVoidPtr>());
    let message: Obj = env.mem.read(context.cast::<Obj>() + 1);
    env.mem.free(context);
    call_block(env, block, message);
    _Block_release(env, block);
    xpc_release(env, message);
}
fn enqueue_error(env: &mut Environment, queue: Obj, block: ConstVoidPtr) {
    if block.is_null() { return; }
    let block = _Block_copy(env, block);
    let message = invalid(env);
    let Ok(work) = env.dyld.create_proc_address(&mut env.mem, &mut env.cpu, "_hyperhle_xpc_deliver") else {
        call_block(env, block, message); _Block_release(env, block); return;
    };
    let context = env.mem.alloc(8);
    env.mem.write(context.cast::<ConstVoidPtr>(), block);
    env.mem.write(context.cast::<Obj>() + 1, message);
    // NULL target queues use the guest's simulated main queue for delivery.
    let queue = if queue.is_null() { Obj::from_bits(crate::libc::dispatch::main_queue(env)) } else { queue };
    crate::libc::dispatch::dispatch_async_f(env, queue, context, work);
}
fn xpc_connection_create(env: &mut Environment, name: ConstPtr<u8>, queue: Obj) -> Obj {
    let name = if name.is_null() { Ptr::null() } else {
        let bytes = env.mem.cstr_at(name).to_vec(); env.mem.alloc_and_write_cstr(&bytes)
    };
    make(env, Value::Connection { name, queue, handler: Ptr::null(), resumed: false, notified: false })
}
fn xpc_connection_create_mach_service(env: &mut Environment, name: ConstPtr<u8>, queue: Obj, _flags: u64) -> Obj {
    xpc_connection_create(env, name, queue)
}
fn xpc_connection_get_name(env: &mut Environment, obj: Obj) -> ConstPtr<u8> {
    match value(env, obj) { Some(Value::Connection { name, .. }) => name.cast_const(), _ => Ptr::null() }
}
fn notify_if_resumed(env: &mut Environment, obj: Obj) {
    let Some(Entry { value: Value::Connection { queue, handler, resumed, notified, .. }, .. }) = state(env).objects.get_mut(&obj.to_bits()) else { return; };
    if !*resumed || *notified || handler.is_null() { return; }
    *notified = true;
    let (queue, handler) = (*queue, *handler);
    enqueue_error(env, queue, handler);
}
fn xpc_connection_set_event_handler(env: &mut Environment, obj: Obj, handler: ConstVoidPtr) {
    if !matches!(value(env, obj), Some(Value::Connection { .. })) { return; }
    let handler = _Block_copy(env, handler);
    let Some(Entry { value: Value::Connection { handler: old, .. }, .. }) = state(env).objects.get_mut(&obj.to_bits()) else { return; };
    let old = std::mem::replace(old, handler);
    if !old.is_null() { _Block_release(env, old); }
    notify_if_resumed(env, obj);
}
fn xpc_connection_set_target_queue(env: &mut Environment, obj: Obj, queue: Obj) {
    if let Some(Entry { value: Value::Connection { queue: old, .. }, .. }) = state(env).objects.get_mut(&obj.to_bits()) { *old = queue; }
}
fn xpc_connection_resume(env: &mut Environment, obj: Obj) {
    if let Some(Entry { value: Value::Connection { resumed, .. }, .. }) = state(env).objects.get_mut(&obj.to_bits()) { *resumed = true; }
    notify_if_resumed(env, obj);
}
fn xpc_connection_activate(env: &mut Environment, obj: Obj) { xpc_connection_resume(env, obj); }
fn xpc_connection_cancel(env: &mut Environment, obj: Obj) { xpc_connection_resume(env, obj); }
fn xpc_connection_suspend(env: &mut Environment, obj: Obj) {
    if let Some(Entry { value: Value::Connection { resumed, .. }, .. }) = state(env).objects.get_mut(&obj.to_bits()) { *resumed = false; }
}
fn xpc_connection_send_message(env: &mut Environment, obj: Obj, _message: Obj) { notify_if_resumed(env, obj); }
fn xpc_connection_send_message_with_reply_sync(env: &mut Environment, _obj: Obj, _message: Obj) -> Obj { invalid(env) }
fn xpc_connection_send_message_with_reply(env: &mut Environment, _obj: Obj, _message: Obj, queue: Obj, handler: ConstVoidPtr) {
    enqueue_error(env, queue, handler);
}

pub const CONSTANTS: ConstantExports = &[
    ("__xpc_bool_true", HostConstant::Custom(|env| xpc_bool_create(env, true).cast_const())),
    ("__xpc_bool_false", HostConstant::Custom(|env| xpc_bool_create(env, false).cast_const())),
    ("__xpc_type_null", HostConstant::Custom(|env| type_ptr(env, Kind::Null))),
    ("__xpc_type_bool", HostConstant::Custom(|env| type_ptr(env, Kind::Bool))),
    ("__xpc_type_int64", HostConstant::Custom(|env| type_ptr(env, Kind::Int64))),
    ("__xpc_type_uint64", HostConstant::Custom(|env| type_ptr(env, Kind::UInt64))),
    ("__xpc_type_double", HostConstant::Custom(|env| type_ptr(env, Kind::Double))),
    ("__xpc_type_string", HostConstant::Custom(|env| type_ptr(env, Kind::String))),
    ("__xpc_type_data", HostConstant::Custom(|env| type_ptr(env, Kind::Data))),
    ("__xpc_type_dictionary", HostConstant::Custom(|env| type_ptr(env, Kind::Dictionary))),
    ("__xpc_type_array", HostConstant::Custom(|env| type_ptr(env, Kind::Array))),
    ("__xpc_type_connection", HostConstant::Custom(|env| type_ptr(env, Kind::Connection))),
    ("__xpc_type_error", HostConstant::Custom(|env| type_ptr(env, Kind::Error))),
    ("__xpc_error_connection_invalid", HostConstant::Custom(|env| invalid(env).cast_const())),
    ("__xpc_error_connection_interrupted", HostConstant::Custom(|env| interrupted(env).cast_const())),
    ("__xpc_error_key_description", HostConstant::Custom(|env| env.mem.alloc_and_write_cstr(b"XPCErrorDescription").cast().cast_const())),
];
pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(xpc_retain(_)),
    export_c_func!(xpc_release(_)),
    export_c_func!(xpc_get_type(_)),
    export_c_func!(xpc_null_create()),
    export_c_func!(xpc_string_create(_)),
    export_c_func!(xpc_string_get_string_ptr(_)),
    export_c_func!(xpc_string_get_length(_)),
    export_c_func!(xpc_data_create(_, _)),
    export_c_func!(xpc_data_get_length(_)),
    export_c_func!(xpc_data_get_bytes_ptr(_)),
    export_c_func!(xpc_data_get_bytes(_, _, _, _)),
    export_c_func!(xpc_dictionary_create(_, _, _)),
    export_c_func!(xpc_dictionary_create_empty()),
    export_c_func!(xpc_dictionary_set_value(_, _, _)),
    export_c_func!(xpc_dictionary_get_value(_, _)),
    export_c_func!(xpc_dictionary_get_count(_)),
    export_c_func!(xpc_array_create(_, _)),
    export_c_func!(xpc_array_set_value(_, _, _)),
    export_c_func!(xpc_array_get_value(_, _)),
    export_c_func!(xpc_array_append_value(_, _)),
    export_c_func!(xpc_array_get_count(_)),
    export_c_func!(xpc_copy_description(_)),
    export_c_func!(xpc_connection_create(_, _)),
    export_c_func!(xpc_connection_create_mach_service(_, _, _)),
    export_c_func!(xpc_connection_get_name(_)),
    export_c_func!(xpc_connection_set_event_handler(_, _)),
    export_c_func!(xpc_connection_set_target_queue(_, _)),
    export_c_func!(xpc_connection_resume(_)),
    export_c_func!(xpc_connection_activate(_)),
    export_c_func!(xpc_connection_cancel(_)),
    export_c_func!(xpc_connection_suspend(_)),
    export_c_func!(xpc_connection_send_message(_, _)),
    export_c_func!(xpc_connection_send_message_with_reply_sync(_, _)),
    export_c_func!(xpc_connection_send_message_with_reply(_, _, _, _)),
    export_c_func!(hyperhle_xpc_deliver(_)),
    export_c_func!(xpc_bool_create(_)),
    export_c_func!(xpc_bool_get_value(_)),
    export_c_func!(xpc_array_get_bool(_, _)),
    export_c_func!(xpc_array_set_bool(_, _, _)),
    export_c_func!(xpc_dictionary_get_bool(_, _)),
    export_c_func!(xpc_dictionary_set_bool(_, _, _)),
    export_c_func!(xpc_int64_create(_)),
    export_c_func!(xpc_int64_get_value(_)),
    export_c_func!(xpc_array_get_int64(_, _)),
    export_c_func!(xpc_array_set_int64(_, _, _)),
    export_c_func!(xpc_dictionary_get_int64(_, _)),
    export_c_func!(xpc_dictionary_set_int64(_, _, _)),
    export_c_func!(xpc_uint64_create(_)),
    export_c_func!(xpc_uint64_get_value(_)),
    export_c_func!(xpc_array_get_uint64(_, _)),
    export_c_func!(xpc_array_set_uint64(_, _, _)),
    export_c_func!(xpc_dictionary_get_uint64(_, _)),
    export_c_func!(xpc_dictionary_set_uint64(_, _, _)),
    export_c_func!(xpc_double_create(_)),
    export_c_func!(xpc_double_get_value(_)),
    export_c_func!(xpc_array_get_double(_, _)),
    export_c_func!(xpc_array_set_double(_, _, _)),
    export_c_func!(xpc_dictionary_get_double(_, _)),
    export_c_func!(xpc_dictionary_set_double(_, _, _)),
    export_c_func!(xpc_array_get_string(_, _)),
    export_c_func!(xpc_array_set_string(_, _, _)),
    export_c_func!(xpc_array_get_data(_, _, _)),
    export_c_func!(xpc_array_set_data(_, _, _, _)),
    export_c_func!(xpc_dictionary_get_string(_, _)),
    export_c_func!(xpc_dictionary_set_string(_, _, _)),
    export_c_func!(xpc_dictionary_get_data(_, _, _)),
    export_c_func!(xpc_dictionary_set_data(_, _, _, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/libxpc.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[CONSTANTS], function_exports: &[FUNCTIONS],
};
