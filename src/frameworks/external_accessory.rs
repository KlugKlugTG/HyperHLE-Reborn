/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! ExternalAccessory.framework, with no attached MFi accessories.
//!
//! https://developer.apple.com/documentation/externalaccessory/eaaccessorymanager

use crate::dyld::{ConstantExports, HostConstant, HostDylib};
use crate::frameworks::foundation::ns_array;
use crate::objc::{autorelease, id, msg, objc_classes, ClassExports};

#[derive(Default)]
pub struct State {
    shared_manager: Option<id>,
}

// Missing notification names are particularly harmful: a nil name passed to
// NSNotificationCenter means "observe every notification", including movie
// playback and UIKit lifecycle notifications unrelated to accessories.
pub const CONSTANTS: ConstantExports = &[
    (
        "_EAAccessoryDidConnectNotification",
        HostConstant::NSString("EAAccessoryDidConnectNotification"),
    ),
    (
        "_EAAccessoryDidDisconnectNotification",
        HostConstant::NSString("EAAccessoryDidDisconnectNotification"),
    ),
    ("_EAAccessoryKey", HostConstant::NSString("EAAccessoryKey")),
    (
        "_EAAccessorySelectedKey",
        HostConstant::NSString("EAAccessorySelectedKey"),
    ),
];

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation EAAccessoryManager: NSObject

+ (id)sharedAccessoryManager {
    if let Some(manager) = env.framework_state.external_accessory.shared_manager {
        manager
    } else {
        let manager: id = msg![env; this new];
        env.framework_state.external_accessory.shared_manager = Some(manager);
        manager
    }
}

- (id)connectedAccessories {
    // No guest MFi accessory transport exists. Like an iPhone with no
    // accessories connected, return an empty array, not nil.
    let accessories = ns_array::from_vec(env, Vec::new());
    autorelease(env, accessories)
}

- (())registerForLocalNotifications {
    // No accessory transport can generate a connection/disconnection event.
}

- (())unregisterForLocalNotifications {}

@end

};

pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/ExternalAccessory.framework/ExternalAccessory",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[CONSTANTS],
    function_exports: &[],
};

#[cfg(test)]
mod tests {
    use crate::dyld::Dyld;
    use crate::frameworks::foundation::{ns_string, NSUInteger};
    use crate::objc::{
        class_addMethod, id, msg, msg_class, nil, objc_allocateClassPair, objc_registerClassPair,
        release, SEL,
    };
    use crate::Environment;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn accessory_connected(_env: &mut Environment, _this: id, _sel: SEL, _notif: id) {
        CALLS.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn accessory_observer_does_not_receive_movie_notifications() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let mut env = Environment::new_without_app(options, icon).unwrap();
        let env = &mut env;
        let pool: id = msg_class![env; NSAutoreleasePool new];
        let manager: id = msg_class![env; EAAccessoryManager sharedAccessoryManager];
        let again: id = msg_class![env; EAAccessoryManager sharedAccessoryManager];
        assert_ne!(manager, nil);
        assert_eq!(manager, again);
        let accessories: id = msg![env; manager connectedAccessories];
        assert_ne!(accessories, nil);
        let count: NSUInteger = msg![env; accessories count];
        assert_eq!(count, 0);

        let connect_addr =
            Dyld::constant_address(env, "_EAAccessoryDidConnectNotification").unwrap();
        let disconnect_addr =
            Dyld::constant_address(env, "_EAAccessoryDidDisconnectNotification").unwrap();
        let key_addr = Dyld::constant_address(env, "_EAAccessoryKey").unwrap();
        let connect: id = env.mem.read(connect_addr.cast());
        let disconnect: id = env.mem.read(disconnect_addr.cast());
        let key: id = env.mem.read(key_addr.cast());
        assert_ne!(connect, nil);
        assert_ne!(disconnect, nil);
        assert_ne!(key, nil);
        assert_ne!(connect, disconnect);

        let parent = env.objc.get_known_class("NSObject", &mut env.mem);
        let name = env
            .mem
            .alloc_and_write_cstr(b"AccessoryNotificationTestObserver");
        let class = objc_allocateClassPair(env, parent, name.cast_const(), 0);
        objc_registerClassPair(env, class);
        let selector = env
            .objc
            .lookup_selector_or_register("accessoryConnected:", &mut env.mem);
        let types = env.mem.alloc_and_write_cstr(b"v@:@");
        let imp = env.dyld.create_guest_function(
            &mut env.mem,
            "[test accessory notification]",
            &(accessory_connected as fn(&mut Environment, id, SEL, id)),
        );
        assert!(class_addMethod(
            env,
            class,
            selector,
            imp.to_ptr(),
            types.cast_const()
        ));
        let observer: id = msg![env; class new];
        let center: id = msg_class![env; NSNotificationCenter defaultCenter];
        CALLS.store(0, Ordering::Relaxed);
        () = msg![env; center addObserver:observer selector:selector name:connect object:nil];
        let movie = ns_string::get_static_str(env, "MPMoviePlayerPlaybackDidFinishNotification");
        () = msg![env; center postNotificationName:movie object:nil];
        () = msg![env; center postNotificationName:disconnect object:manager];
        assert_eq!(CALLS.load(Ordering::Relaxed), 0);
        () = msg![env; center postNotificationName:connect object:manager];
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
        () = msg![env; center removeObserver:observer];
        release(env, observer);
        release(env, pool);
    }
}
