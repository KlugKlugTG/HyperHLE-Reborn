/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Core Foundation guest allocators and their callback contexts.

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{ConstantExports, FunctionExports, HostConstant};
use crate::environment::Environment;
use crate::export_c_func;
use crate::mem::{ConstPtr, ConstVoidPtr, MutPtr, MutVoidPtr, Ptr, SafeRead};
use crate::objc::{id, objc_classes, release, retain, ClassExports, HostObject};

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct CFAllocatorHostObject(u32);
unsafe impl SafeRead for CFAllocatorHostObject {}

impl CFAllocatorHostObject {
    pub fn is_system_default(&self) -> bool {
        self.0 == 1
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C, packed)]
struct AllocatorContext {
    version: i32,
    info: MutVoidPtr,
    retain: GuestFunction,
    release: GuestFunction,
    copy_description: GuestFunction,
    allocate: GuestFunction,
    reallocate: GuestFunction,
    deallocate: GuestFunction,
    preferred_size: GuestFunction,
}
unsafe impl SafeRead for AllocatorContext {}
impl HostObject for AllocatorContext {}

pub type CFAllocatorRef = ConstPtr<CFAllocatorHostObject>;
pub const kCFAllocatorDefault: CFAllocatorRef = Ptr::null();

fn constant_allocator(env: &mut Environment, marker: u32) -> ConstVoidPtr {
    let allocator = env.mem.alloc_and_write(CFAllocatorHostObject(marker)).cast_const();
    env.mem.alloc_and_write(allocator).cast().cast_const()
}

pub const CONSTANTS: ConstantExports = &[
    ("_kCFAllocatorDefault", HostConstant::NullPtr),
    ("_kCFAllocatorSystemDefault", HostConstant::Custom(|env| constant_allocator(env, 1))),
    ("_kCFAllocatorMalloc", HostConstant::Custom(|env| constant_allocator(env, 1))),
    ("_kCFAllocatorMallocZone", HostConstant::Custom(|env| constant_allocator(env, 1))),
    ("_kCFAllocatorNull", HostConstant::Custom(|env| constant_allocator(env, 2))),
    ("_kCFAllocatorUseContext", HostConstant::Custom(|env| constant_allocator(env, 3))),
];

fn effective_allocator(env: &Environment, allocator: CFAllocatorRef) -> CFAllocatorRef {
    if allocator.is_null() {
        env.framework_state.core_foundation.default_allocators
            .get(&env.current_thread).copied().unwrap_or(kCFAllocatorDefault)
    } else {
        allocator
    }
}

fn allocator_context(env: &Environment, allocator: CFAllocatorRef) -> Option<AllocatorContext> {
    let object = id::from_bits(allocator.to_bits());
    env.objc.get_host_object(object)
        .and_then(|host| host.as_any().downcast_ref::<AllocatorContext>()).copied()
}

fn CFAllocatorCreate(env: &mut Environment, _allocator: CFAllocatorRef, context: ConstPtr<AllocatorContext>) -> CFAllocatorRef {
    if context.is_null() { return kCFAllocatorDefault; }
    let mut context = env.mem.read(context);
    if context.version != 0 { return kCFAllocatorDefault; }
    let retain_callback = context.retain;
    if !retain_callback.to_ptr().is_null() {
        context.info = retain_callback.call_from_host(env, (context.info,));
    }
    let class = env.objc.get_known_class("_touchHLE_CFAllocator", &mut env.mem);
    let object = env.objc.alloc_object(class, Box::new(context), &mut env.mem);
    CFAllocatorRef::from_bits(object.to_bits())
}

fn CFAllocatorSetDefault(env: &mut Environment, allocator: CFAllocatorRef) {
    if allocator.is_null() { return; }
    if allocator_context(env, allocator).is_some() {
        retain(env, id::from_bits(allocator.to_bits()));
    }
    let old = env.framework_state.core_foundation.default_allocators.insert(env.current_thread, allocator);
    if let Some(old) = old {
        if allocator_context(env, old).is_some() {
            release(env, id::from_bits(old.to_bits()));
        }
    }
}

fn CFAllocatorAllocate(env: &mut Environment, allocator: CFAllocatorRef, size: i32, hint: u32) -> MutVoidPtr {
    if size <= 0 { return Ptr::null(); }
    let allocator = effective_allocator(env, allocator);
    if let Some(ctx) = allocator_context(env, allocator) {
        let allocate_callback = ctx.allocate;
        if allocate_callback.to_ptr().is_null() { return Ptr::null(); }
        return allocate_callback.call_from_host(env, (size, hint, ctx.info));
    }
    if allocator.is_null() || env.mem.read(allocator).is_system_default() {
        env.mem.alloc(size as u32)
    } else {
        Ptr::null()
    }
}

fn CFAllocatorDeallocate(env: &mut Environment, allocator: CFAllocatorRef, ptr: MutVoidPtr) {
    if ptr.is_null() { return; }
    let allocator = effective_allocator(env, allocator);
    if let Some(ctx) = allocator_context(env, allocator) {
        let deallocate_callback = ctx.deallocate;
        if !deallocate_callback.to_ptr().is_null() {
            let _: () = deallocate_callback.call_from_host(env, (ptr, ctx.info));
        }
    } else if allocator.is_null() || env.mem.read(allocator).is_system_default() {
        env.mem.free(ptr);
    }
}

/// A buffer that an app handed over to an object. The object frees it when it
/// is deallocated, like `contentsDeallocator` in CoreFoundation.
#[derive(Default)]
pub struct OwnedBuffer {
    buffer: MutVoidPtr,
    allocator: CFAllocatorRef,
}

impl OwnedBuffer {
    pub fn new(env: &mut Environment, buffer: ConstVoidPtr, deallocator: CFAllocatorRef) -> Self {
        let allocator = effective_allocator(env, deallocator);
        if allocator_context(env, allocator).is_some() {
            retain(env, id::from_bits(allocator.to_bits()));
        }
        OwnedBuffer {
            buffer: buffer.cast_mut(),
            allocator,
        }
    }

    /// Whether the app frees the buffer with its own function.
    pub fn is_custom(&self, env: &Environment) -> bool {
        allocator_context(env, self.allocator).is_some()
    }

    /// Whether the buffer comes from `malloc()`. It stays with the app if the
    /// deallocator is `kCFAllocatorNull`.
    pub fn is_freed(&self, env: &Environment) -> bool {
        self.allocator.is_null() || env.mem.read(self.allocator).is_system_default()
    }

    pub fn free(self, env: &mut Environment) {
        CFAllocatorDeallocate(env, self.allocator, self.buffer);
        if allocator_context(env, self.allocator).is_some() {
            release(env, id::from_bits(self.allocator.to_bits()));
        }
    }
}

fn CFAllocatorReallocate(env: &mut Environment, allocator: CFAllocatorRef, ptr: MutVoidPtr, size: i32, hint: u32) -> MutVoidPtr {
    if size < 0 { return Ptr::null(); }
    if ptr.is_null() { return CFAllocatorAllocate(env, allocator, size, hint); }
    if size == 0 {
        CFAllocatorDeallocate(env, allocator, ptr);
        return Ptr::null();
    }
    let allocator = effective_allocator(env, allocator);
    if let Some(ctx) = allocator_context(env, allocator) {
        let reallocate_callback = ctx.reallocate;
        if reallocate_callback.to_ptr().is_null() { return Ptr::null(); }
        return reallocate_callback.call_from_host(env, (ptr, size, hint, ctx.info));
    }
    if allocator.is_null() || env.mem.read(allocator).is_system_default() {
        env.mem.realloc(ptr, size as u32)
    } else {
        Ptr::null()
    }
}

fn CFAllocatorGetDefault(env: &mut Environment) -> CFAllocatorRef {
    effective_allocator(env, kCFAllocatorDefault)
}

fn CFAllocatorGetContext(env: &mut Environment, allocator: CFAllocatorRef, context: MutPtr<AllocatorContext>) {
    if !context.is_null() {
        let ctx = allocator_context(env, effective_allocator(env, allocator)).unwrap_or_default();
        env.mem.write(context, ctx);
    }
}

fn CFGetAllocator(_env: &mut Environment, _cf: ConstVoidPtr) -> CFAllocatorRef {
    kCFAllocatorDefault
}

fn CFAllocatorGetPreferredSizeForSize(env: &mut Environment, allocator: CFAllocatorRef, size: i32, hint: u32) -> i32 {
    if size <= 0 { return 0; }
    if let Some(ctx) = allocator_context(env, effective_allocator(env, allocator)) {
        let preferred_size_callback = ctx.preferred_size;
        if !preferred_size_callback.to_ptr().is_null() {
            let preferred: i32 = preferred_size_callback.call_from_host(env, (size, hint, ctx.info));
            return preferred.max(size);
        }
    }
    size
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation _touchHLE_CFAllocator: NSObject

- (())dealloc {
    let ctx = *env.objc.borrow::<AllocatorContext>(this);
    let release_callback = ctx.release;
    if !release_callback.to_ptr().is_null() {
        let _: () = release_callback.call_from_host(env, (ctx.info,));
    }
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

};

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CFAllocatorCreate(_, _)),
    export_c_func!(CFAllocatorSetDefault(_)),
    export_c_func!(CFAllocatorAllocate(_, _, _)),
    export_c_func!(CFAllocatorDeallocate(_, _)),
    export_c_func!(CFAllocatorReallocate(_, _, _, _)),
    export_c_func!(CFAllocatorGetDefault()),
    export_c_func!(CFAllocatorGetContext(_, _)),
    export_c_func!(CFAllocatorGetPreferredSizeForSize(_, _, _)),
    export_c_func!(CFGetAllocator(_)),
];
