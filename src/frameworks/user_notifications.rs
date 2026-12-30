/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Notification authorization on an emulated device without a host notification service.
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::{ConstantExports, HostConstant, HostDylib};
use crate::objc::{
    id, msg, msg_class, nil, objc_classes, ClassExports, HostObject,
    NSZonePtr,
};
use crate::Environment;

#[derive(Default)]
pub struct State {
    current_notification_center: Option<id>,
}

#[derive(Default)]
struct UNUserNotificationCenterHostObject {
    /// Weak reference
    delegate: id,
}
impl HostObject for UNUserNotificationCenterHostObject {}

fn block_invoke(env: &Environment, block: id) -> Option<GuestFunction> {
    if block == nil { return None; }
    let code = env.mem.read(block.cast::<u32>() + 3);
    (code != 0).then(|| GuestFunction::from_addr_with_thumb_bit(code))
}
pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);
@implementation UNUserNotificationCenter: NSObject
+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UNUserNotificationCenterHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// "Returns your app's notification center": there is only one, and it keeps
// the delegate that the app sets on it.
// https://developer.apple.com/documentation/usernotifications/unusernotificationcenter/current()
+ (id)currentNotificationCenter {
    if let Some(center) = env.framework_state.user_notifications.current_notification_center {
        return center;
    }
    let center: id = msg![env; this new];
    env.framework_state.user_notifications.current_notification_center = Some(center);
    center
}
- (id)delegate {
    env.objc.borrow::<UNUserNotificationCenterHostObject>(this).delegate
}
- (())setDelegate:(id)delegate {
    env.objc.borrow_mut::<UNUserNotificationCenterHostObject>(this).delegate = delegate;
}
- (())setNotificationCategories:(id)_categories {}
// Nothing is delivered, but the request itself is valid.
- (())addNotificationRequest:(id)_request withCompletionHandler:(id)completion {
    if let Some(invoke) = block_invoke(env, completion) {
        let _: () = invoke.call_from_host(env, (completion, nil));
    }
}
- (())removePendingNotificationRequestsWithIdentifiers:(id)_identifiers {}
- (())removeDeliveredNotificationsWithIdentifiers:(id)_identifiers {}
- (())requestAuthorizationWithOptions:(u32)_options completionHandler:(id)completion {
    // No bridge to the host's notification permission or delivery.
    // Report denial rather than promising notifications will be delivered.
    if let Some(invoke) = block_invoke(env,completion) {
        let _: () = invoke.call_from_host(env,(completion,false,nil));
    }
}
- (())getNotificationSettingsWithCompletionHandler:(id)completion {
    if let Some(invoke) = block_invoke(env,completion) {
        let settings: id = msg_class![env; UNNotificationSettings new];
        let _: () = invoke.call_from_host(env,(completion,settings));
        crate::objc::release(env,settings);
    }
}
- (())getPendingNotificationRequestsWithCompletionHandler:(id)completion {
    if let Some(invoke) = block_invoke(env,completion) {
        let empty: id = msg_class![env; NSArray array];
        let _: () = invoke.call_from_host(env,(completion,empty));
    }
}
- (())getDeliveredNotificationsWithCompletionHandler:(id)completion {
    if let Some(invoke) = block_invoke(env,completion) {
        let empty: id = msg_class![env; NSArray array];
        let _: () = invoke.call_from_host(env,(completion,empty));
    }
}
- (bool)supportsContentExtensions { false }
- (())removeAllPendingNotificationRequests {}
- (())removeAllDeliveredNotifications {}
@end
@implementation UNNotificationSettings: NSObject
- (i32)authorizationStatus { 1 }
- (i32)soundSetting { 1 }
- (i32)badgeSetting { 1 }
- (i32)alertSetting { 1 }
- (i32)notificationCenterSetting { 1 }
- (i32)lockScreenSetting { 1 }
- (i32)carPlaySetting { 1 }
- (i32)alertStyle { 0 }
@end
};
pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/UserNotifications.framework/UserNotifications",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[],
    function_exports: &[],
};
const AUTH_CONSTANTS: ConstantExports = &[
    ("_ASAuthorizationScopeEmail", HostConstant::NSString("email")),
    ("_ASAuthorizationScopeFullName", HostConstant::NSString("fullName")),
];
pub const AUTHENTICATION_DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/AuthenticationServices.framework/AuthenticationServices",
    aliases: &[],
    class_exports: &[],
    constant_exports: &[AUTH_CONSTANTS],
    function_exports: &[],
};
