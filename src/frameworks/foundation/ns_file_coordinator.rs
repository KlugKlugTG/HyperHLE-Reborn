/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Synchronous file coordination in the guest filesystem.

use crate::abi::{CallFromHost, GuestFunction};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::mem::{ConstVoidPtr, MutPtr};
use crate::objc::{id, msg_class, nil, objc_classes, ClassExports, HostObject, NSZonePtr};
use crate::Environment;

#[derive(Default)]
struct FileCoordinator {
    cancelled: bool,
}
impl HostObject for FileCoordinator {}

fn accessor(env: &mut Environment, coordinator: id, error: MutPtr<id>, block: ConstVoidPtr) -> Option<GuestFunction> {
    if env.objc.borrow::<FileCoordinator>(coordinator).cancelled {
        if !error.is_null() {
            let domain = get_static_str(env, "NSCocoaErrorDomain");
            let cancelled: id = msg_class![env; NSError errorWithDomain:domain code:3072i32 userInfo:nil];
            env.mem.write(error, cancelled);
        }
        return None;
    }
    if !error.is_null() {
        env.mem.write(error, nil);
    }
    (!block.is_null()).then(|| {
        let invoke = env.mem.read(block.cast::<u32>() + 3u32);
        GuestFunction::from_addr_with_thumb_bit(invoke)
    })
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSFileCoordinator: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<FileCoordinator>::default(), &mut env.mem)
}

- (id)initWithFilePresenter:(id)_presenter { this }

- (())cancel {
    env.objc.borrow_mut::<FileCoordinator>(this).cancelled = true;
}

- (())coordinateReadingItemAtURL:(id)url options:(u32)_options error:(MutPtr<id>)error byAccessor:(ConstVoidPtr)block {
    if let Some(call) = accessor(env, this, error, block) {
        let _: () = call.call_from_host(env, (block, url));
    }
}

- (())coordinateWritingItemAtURL:(id)url options:(u32)_options error:(MutPtr<id>)error byAccessor:(ConstVoidPtr)block {
    if let Some(call) = accessor(env, this, error, block) {
        let _: () = call.call_from_host(env, (block, url));
    }
}

- (())coordinateReadingItemAtURL:(id)read_url options:(u32)_read_options
       writingItemAtURL:(id)write_url options:(u32)_write_options
       error:(MutPtr<id>)error byAccessor:(ConstVoidPtr)block {
    if let Some(call) = accessor(env, this, error, block) {
        let _: () = call.call_from_host(env, (block, read_url, write_url));
    }
}

- (())coordinateWritingItemAtURL:(id)first options:(u32)_first_options
       writingItemAtURL:(id)second options:(u32)_second_options
       error:(MutPtr<id>)error byAccessor:(ConstVoidPtr)block {
    if let Some(call) = accessor(env, this, error, block) {
        let _: () = call.call_from_host(env, (block, first, second));
    }
}

@end

};
