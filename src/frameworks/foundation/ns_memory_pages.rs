/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Page allocation functions declared in `Foundation/NSZone.h`.

use super::ns_string::get_static_str;
use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{GuestUSize, Mem, MutVoidPtr, Ptr, PAGE_SIZE_ALIGN_MASK};
use crate::objc::{id, msg, msg_class, nil};
use crate::Environment;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct State {
    allocations: HashSet<MutVoidPtr>,
}

fn allocate_pages(mem: &mut Mem, bytes: GuestUSize) -> Option<MutVoidPtr> {
    let rounded = bytes.checked_add(PAGE_SIZE_ALIGN_MASK)? & !PAGE_SIZE_ALIGN_MASK;
    if rounded == 0 {
        return Some(Ptr::null());
    }
    let ptr = mem.alloc_aligned(rounded, PAGE_SIZE_ALIGN_MASK, 0);
    if ptr.is_null() {
        return None;
    }
    mem.bytes_at_mut(ptr.cast(), rounded).fill(0);
    Some(ptr)
}

fn NSAllocateMemoryPages(env: &mut Environment, bytes: GuestUSize) -> MutVoidPtr {
    let Some(ptr) = allocate_pages(&mut env.mem, bytes) else {
        // Foundation raises this exception when the requested pages cannot
        // be allocated.
        // https://developer.apple.com/documentation/foundation/nsallocatememorypages(_:)
        let name = get_static_str(env, "NSInvalidArgumentException");
        let reason = get_static_str(env, "NSAllocateMemoryPages failed");
        let exception: id =
            msg_class![env; NSException exceptionWithName:name reason:reason userInfo:nil];
        () = msg![env; exception raise];
        return Ptr::null();
    };
    if !ptr.is_null() {
        env.framework_state
            .foundation
            .ns_memory_pages
            .allocations
            .insert(ptr);
    }
    ptr
}

fn NSDeallocateMemoryPages(env: &mut Environment, ptr: MutVoidPtr, _bytes: GuestUSize) {
    if ptr.is_null() {
        return;
    }
    if env
        .framework_state
        .foundation
        .ns_memory_pages
        .allocations
        .remove(&ptr)
    {
        env.mem.free(ptr);
    } else {
        log!("Warning: NSDeallocateMemoryPages({ptr:?}) did not find an allocation");
    }
}

pub(super) const FUNCTIONS: FunctionExports = &[
    export_c_func!(NSAllocateMemoryPages(_)),
    export_c_func!(NSDeallocateMemoryPages(_, _)),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::PAGE_SIZE;

    #[test]
    fn pages_round_up_and_are_zeroed() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(PAGE_SIZE);
        let ptr = allocate_pages(&mut mem, PAGE_SIZE + 1).unwrap();
        assert_ne!(ptr.to_bits(), 0);
        assert_eq!(ptr.to_bits() & PAGE_SIZE_ALIGN_MASK, 0);
        assert_eq!(mem.malloc_size(ptr.cast_const()), PAGE_SIZE * 2);
        assert!(mem
            .bytes_at(ptr.cast(), PAGE_SIZE * 2)
            .iter()
            .all(|&byte| byte == 0));
        mem.free(ptr);
    }

    #[test]
    fn page_allocation_failure_does_not_touch_null_memory() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(PAGE_SIZE);
        mem.set_memory_limit(Some(PAGE_SIZE));
        assert!(allocate_pages(&mut mem, PAGE_SIZE + 1).is_none());
        assert!(allocate_pages(&mut mem, GuestUSize::MAX).is_none());
        mem.set_memory_limit(None);
    }
}
