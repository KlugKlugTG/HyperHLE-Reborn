/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Offline CloudKit account discovery. No remote iCloud service is emulated.

use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{ConstantExports, HostConstant};
use crate::mem::{ConstVoidPtr, MutPtr, Ptr};
use crate::objc::{
    autorelease, id, msg, nil, objc_classes, release, ClassExports, HostObject,
    NSZonePtr,
};
use std::collections::VecDeque;

#[derive(Default)]
struct ContainerHostObject {
    identifier: id,
    pending: VecDeque<id>,
}
impl HostObject for ContainerHostObject {}

// CKAccountStatusNoAccount (NSInteger) on iOS 8+.
const CK_ACCOUNT_STATUS_NO_ACCOUNT: i32 = 3;

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation CKContainer: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<ContainerHostObject>::default(), &mut env.mem)
}

+ (id)defaultContainer {
    msg![env; this containerWithIdentifier:nil]
}

+ (id)containerWithIdentifier:(id)identifier {
    let container: id = msg![env; this alloc];
    let container: id = msg![env; container init];
    let identifier: id = msg![env; identifier copy];
    env.objc.borrow_mut::<ContainerHostObject>(container).identifier = identifier;
    autorelease(env, container)
}

- (id)containerIdentifier {
    env.objc.borrow::<ContainerHostObject>(this).identifier
}

// https://developer.apple.com/documentation/cloudkit/ckcontainer/accountstatus(completionhandler:)
- (())accountStatusWithCompletionHandler:(id)handler {
    if handler == nil {
        return;
    }
    let copied = crate::libc::blocks::_Block_copy(env, Ptr::from_bits(handler.to_bits()));
    let handler = Ptr::from_bits(copied.to_bits());
    env.objc.borrow_mut::<ContainerHostObject>(this).pending.push_back(handler);
    let sel = env.objc.register_host_selector(
        "_touchHLE_deliverCloudAccountStatus".to_string(), &mut env.mem);
    () = msg![env; this performSelector:sel withObject:nil afterDelay:0.0_f64];
}

- (())_touchHLE_deliverCloudAccountStatus {
    let handler = env.objc.borrow_mut::<ContainerHostObject>(this).pending.pop_front();
    let Some(handler) = handler else { return; };
    let block: MutPtr<u32> = Ptr::from_bits(handler.to_bits());
    let invoke = env.mem.read(block + 3);
    if invoke != 0 {
        let invoke = GuestFunction::from_addr_with_thumb_bit(invoke);
        let block_arg: ConstVoidPtr = block.cast().cast_const();
        <GuestFunction as CallFromHost<(), (ConstVoidPtr, i32, id)>>::call_from_host(
            &invoke, env, (block_arg, CK_ACCOUNT_STATUS_NO_ACCOUNT, nil));
    }
    crate::libc::blocks::_Block_release(env, Ptr::from_bits(handler.to_bits()));
}

- (())dealloc {
    let host = std::mem::take(env.objc.borrow_mut::<ContainerHostObject>(this));
    release(env, host.identifier);
    for handler in host.pending {
        crate::libc::blocks::_Block_release(env, Ptr::from_bits(handler.to_bits()));
    }
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

};

pub const CONSTANTS: ConstantExports = &[
    ("_CKErrorDomain", HostConstant::NSString("CKErrorDomain")),
    ("_CKAccountChangedNotification", HostConstant::NSString("CKAccountChangedNotification")),
];

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    path: "/System/Library/Frameworks/CloudKit.framework/CloudKit",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[CONSTANTS],
    function_exports: &[],
};
