/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIKeyboard` — host soft keyboard bridge and notification constants.

use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::foundation::{NSInteger, NSTimeInterval};
use crate::objc::{
    id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, TrivialHostObject,
};
use crate::Environment;

// MARK: - Notification names

pub const UIKeyboardWillShowNotification: &str = "UIKeyboardWillShowNotification";
pub const UIKeyboardDidShowNotification: &str = "UIKeyboardDidShowNotification";
pub const UIKeyboardWillHideNotification: &str = "UIKeyboardWillHideNotification";
pub const UIKeyboardDidHideNotification: &str = "UIKeyboardDidHideNotification";
pub const UIKeyboardWillChangeFrameNotification: &str = "UIKeyboardWillChangeFrameNotification";
pub const UIKeyboardDidChangeFrameNotification: &str = "UIKeyboardDidChangeFrameNotification";

// MARK: - UserInfo keys (iOS 3.2+)

pub const UIKeyboardFrameBeginUserInfoKey: &str = "UIKeyboardFrameBeginUserInfoKey";
pub const UIKeyboardFrameEndUserInfoKey: &str = "UIKeyboardFrameEndUserInfoKey";
pub const UIKeyboardAnimationDurationUserInfoKey: &str = "UIKeyboardAnimationDurationUserInfoKey";
pub const UIKeyboardAnimationCurveUserInfoKey: &str = "UIKeyboardAnimationCurveUserInfoKey";
pub const UIKeyboardIsLocalUserInfoKey: &str = "UIKeyboardIsLocalUserInfoKey";

// MARK: - Legacy userInfo keys (pre-iOS 3.2, still seen in old apps)

pub const UIKeyboardBoundsUserInfoKey: &str = "UIKeyboardBoundsUserInfoKey";
pub const UIKeyboardCenterBeginUserInfoKey: &str = "UIKeyboardCenterBeginUserInfoKey";
pub const UIKeyboardCenterEndUserInfoKey: &str = "UIKeyboardCenterEndUserInfoKey";

// MARK: - Keyboard type / appearance / return key

type UIKeyboardType = NSInteger;
const UIKeyboardTypeDefault: UIKeyboardType = 0;
const UIKeyboardTypeASCIICapable: UIKeyboardType = 1;
const UIKeyboardTypeNumbersAndPunctuation: UIKeyboardType = 2;
const UIKeyboardTypeURL: UIKeyboardType = 3;
const UIKeyboardTypeNumberPad: UIKeyboardType = 4;
const UIKeyboardTypePhonePad: UIKeyboardType = 5;
const UIKeyboardTypeNamePhonePad: UIKeyboardType = 6;
const UIKeyboardTypeEmailAddress: UIKeyboardType = 7;
const UIKeyboardTypeDecimalPad: UIKeyboardType = 8;
const UIKeyboardTypeTwitter: UIKeyboardType = 9;
const UIKeyboardTypeWebSearch: UIKeyboardType = 10;

type UIKeyboardAppearance = NSInteger;
const UIKeyboardAppearanceDefault: UIKeyboardAppearance = 0;
const UIKeyboardAppearanceDark: UIKeyboardAppearance = 1;
const UIKeyboardAppearanceLight: UIKeyboardAppearance = 2;
const UIKeyboardAppearanceAlert: UIKeyboardAppearance = UIKeyboardAppearanceDark;

type UIReturnKeyType = NSInteger;
const UIReturnKeyDefault: UIReturnKeyType = 0;
const UIReturnKeyGo: UIReturnKeyType = 1;
const UIReturnKeyGoogle: UIReturnKeyType = 2;
const UIReturnKeyJoin: UIReturnKeyType = 3;
const UIReturnKeyNext: UIReturnKeyType = 4;
const UIReturnKeyRoute: UIReturnKeyType = 5;
const UIReturnKeySearch: UIReturnKeyType = 6;
const UIReturnKeySend: UIReturnKeyType = 7;
const UIReturnKeyYahoo: UIReturnKeyType = 8;
const UIReturnKeyDone: UIReturnKeyType = 9;
const UIReturnKeyEmergencyCall: UIReturnKeyType = 10;
const UIReturnKeyContinue: UIReturnKeyType = 11;

type UITextAutocapitalizationType = NSInteger;
const UITextAutocapitalizationTypeNone: UITextAutocapitalizationType = 0;
const UITextAutocapitalizationTypeWords: UITextAutocapitalizationType = 1;
const UITextAutocapitalizationTypeSentences: UITextAutocapitalizationType = 2;
const UITextAutocapitalizationTypeAllCharacters: UITextAutocapitalizationType = 3;

type UITextAutocorrectionType = NSInteger;
const UITextAutocorrectionTypeDefault: UITextAutocorrectionType = 0;
const UITextAutocorrectionTypeNo: UITextAutocorrectionType = 1;
const UITextAutocorrectionTypeYes: UITextAutocorrectionType = 2;

type UITextSpellCheckingType = NSInteger;
const UITextSpellCheckingTypeDefault: UITextSpellCheckingType = 0;
const UITextSpellCheckingTypeNo: UITextSpellCheckingType = 1;
const UITextSpellCheckingTypeYes: UITextSpellCheckingType = 2;

pub const CONSTANTS: ConstantExports = &[
    // Notification names
    (
        "_UIKeyboardWillShowNotification",
        HostConstant::NSString(UIKeyboardWillShowNotification),
    ),
    (
        "_UIKeyboardDidShowNotification",
        HostConstant::NSString(UIKeyboardDidShowNotification),
    ),
    (
        "_UIKeyboardWillHideNotification",
        HostConstant::NSString(UIKeyboardWillHideNotification),
    ),
    (
        "_UIKeyboardDidHideNotification",
        HostConstant::NSString(UIKeyboardDidHideNotification),
    ),
    (
        "_UIKeyboardWillChangeFrameNotification",
        HostConstant::NSString(UIKeyboardWillChangeFrameNotification),
    ),
    (
        "_UIKeyboardDidChangeFrameNotification",
        HostConstant::NSString(UIKeyboardDidChangeFrameNotification),
    ),
    // UserInfo keys
    (
        "_UIKeyboardFrameBeginUserInfoKey",
        HostConstant::NSString(UIKeyboardFrameBeginUserInfoKey),
    ),
    (
        "_UIKeyboardFrameEndUserInfoKey",
        HostConstant::NSString(UIKeyboardFrameEndUserInfoKey),
    ),
    (
        "_UIKeyboardAnimationDurationUserInfoKey",
        HostConstant::NSString(UIKeyboardAnimationDurationUserInfoKey),
    ),
    (
        "_UIKeyboardAnimationCurveUserInfoKey",
        HostConstant::NSString(UIKeyboardAnimationCurveUserInfoKey),
    ),
    (
        "_UIKeyboardIsLocalUserInfoKey",
        HostConstant::NSString(UIKeyboardIsLocalUserInfoKey),
    ),
    // Legacy keys
    (
        "_UIKeyboardBoundsUserInfoKey",
        HostConstant::NSString(UIKeyboardBoundsUserInfoKey),
    ),
    (
        "_UIKeyboardCenterBeginUserInfoKey",
        HostConstant::NSString(UIKeyboardCenterBeginUserInfoKey),
    ),
    (
        "_UIKeyboardCenterEndUserInfoKey",
        HostConstant::NSString(UIKeyboardCenterEndUserInfoKey),
    ),
];

/// State for the private keyboard classes. These expose `+sharedInstance`,
/// which (like all Cocoa singletons) must return the *same* object on every
/// call. The previous implementation allocated a brand-new object each time,
/// so old apps that call `[UIKeyboard sharedInstance]` (or
/// `[UIKeyboardImpl sharedInstance]`) repeatedly — sometimes recursively, via
/// `+initialize`/`retain` chains — kept manufacturing fresh objects. That
/// churn is what tripped the `objc_msgSend` recursion guard (bailing out with
/// a nil return) and left the app messaging a half-built/freed object.
#[derive(Default)]
pub struct State {
    ui_keyboard_shared_instance: Option<id>,
    ui_keyboard_impl_shared_instance: Option<id>,
    /// The did-show or did-hide `NSNotification*` that is due when the current
    /// keyboard animation ends.
    pending_notification: Option<id>,
}

pub fn start_text_input(env: &mut crate::Environment) {
    if env.window.is_some() {
        env.on_parent_stack_in_coroutine(|window, _| window.start_text_input());
    }
}

pub fn stop_text_input(env: &mut crate::Environment) {
    if env.window.is_some() {
        env.on_parent_stack_in_coroutine(|window, _| window.stop_text_input());
    }
}

pub fn is_text_input_active(env: &mut crate::Environment) -> bool {
    if env.window.is_none() {
        return false;
    }
    let mut active = false;
    env.on_parent_stack_in_coroutine(|window, _| active = window.is_text_input_active());
    active
}

pub fn is_screen_keyboard_shown(env: &mut crate::Environment) -> bool {
    if env.window.is_none() {
        return false;
    }
    let mut shown = false;
    env.on_parent_stack_in_coroutine(|window, _| shown = window.is_screen_keyboard_shown());
    shown
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// MARK: - UIKeyboard (private internal class, seen in old apps via NIBs)

@implementation UIKeyboard: UIView

+ (id)sharedInstance {
    if let Some(existing) = env.framework_state.uikit.ui_keyboard.ui_keyboard_shared_instance {
        return existing;
    }
    let instance = env.objc.alloc_static_object(this, Box::new(TrivialHostObject), &mut env.mem);
    env.framework_state.uikit.ui_keyboard.ui_keyboard_shared_instance = Some(instance);
    instance
}

+ (bool)isInHardwareKeyboardMode {
    false
}

+ (bool)isOnScreen {
    is_screen_keyboard_shown(env)
}

+ (CGSize)defaultSizeForOrientation:(NSInteger)_orientation {
    // Standard iPhone keyboard size in portrait.
    CGSize { width: 320.0, height: 216.0 }
}

+ (CGSize)defaultSizeForInterfaceOrientation:(NSInteger)_orientation {
    CGSize { width: 320.0, height: 216.0 }
}

- (())orderInWithAnimation:(bool)_animated {
    start_text_input(env);
}

- (())orderOutWithAnimation:(bool)_animated {
    stop_text_input(env);
}

- (())activate {
    start_text_input(env);
}

- (())deactivate {
    stop_text_input(env);
}

- (bool)isVisible {
    is_screen_keyboard_shown(env)
}

@end

// MARK: - UIKeyboardImpl (private, accessed by some apps)

@implementation UIKeyboardImpl: NSObject

+ (id)sharedInstance {
    if let Some(existing) = env.framework_state.uikit.ui_keyboard.ui_keyboard_impl_shared_instance {
        return existing;
    }
    let instance = env.objc.alloc_static_object(this, Box::new(TrivialHostObject), &mut env.mem);
    env.framework_state.uikit.ui_keyboard.ui_keyboard_impl_shared_instance = Some(instance);
    instance
}

+ (id)activeInstance {
    if is_text_input_active(env) {
        msg_class![env; this sharedInstance]
    } else {
        nil
    }
}

- (())orderInWithAnimation:(bool)_animated {
    start_text_input(env);
}

- (())orderOutWithAnimation:(bool)_animated {
    stop_text_input(env);
}

- (())activate {
    start_text_input(env);
}

- (())deactivate {
    stop_text_input(env);
}

- (bool)isVisible {
    is_screen_keyboard_shown(env)
}

- (())setDelegate:(id)_delegate {
    log!("UIKeyboardImpl setDelegate: stubbed");
}

- (id)delegate {
    nil
}

- (())setReturnKeyType:(UIReturnKeyType)_type {
    // Stub.
}

- (UIReturnKeyType)returnKeyType {
    UIReturnKeyDefault
}

- (())setKeyboardType:(UIKeyboardType)_type {
    // Stub.
}

- (UIKeyboardType)keyboardType {
    UIKeyboardTypeDefault
}

- (())setKeyboardAppearance:(UIKeyboardAppearance)_appearance {
    // Stub.
}

- (UIKeyboardAppearance)keyboardAppearance {
    UIKeyboardAppearanceDefault
}

- (())setAutocorrectionType:(UITextAutocorrectionType)_type {
    // Stub.
}

- (UITextAutocorrectionType)autocorrectionType {
    UITextAutocorrectionTypeDefault
}

- (())setAutocapitalizationType:(UITextAutocapitalizationType)_type {
    // Stub.
}

- (UITextAutocapitalizationType)autocapitalizationType {
    UITextAutocapitalizationTypeNone
}

- (())setSpellCheckingType:(UITextSpellCheckingType)_type {
    // Stub.
}

- (UITextSpellCheckingType)spellCheckingType {
    UITextSpellCheckingTypeDefault
}

- (())setSecureTextEntry:(bool)_secure {
    // Stub.
}

- (bool)isSecureTextEntry {
    false
}

- (())updateForChangedSelection {
    // Stub.
}

- (())clearAutocorrection {
    // Stub.
}

@end

// MARK: - UITextInputTraits category stub (implemented as a standalone class
//          so other classes can reference these property names)

@implementation UITextInputTraits: NSObject
@end

};

/// How long the keyboard slides in or out, in seconds.
const ANIMATION_DURATION: NSTimeInterval = 0.25;
/// `UIViewAnimationCurve` value that UIKit uses for the keyboard.
const ANIMATION_CURVE: NSInteger = 7;

/// Post the keyboard notifications for a responder that apps move out of the
/// way of the keyboard themselves.
///
/// The reported frames are those of the iPhone keyboard: it takes the bottom
/// 216 points of the display in portrait and 162 in landscape. Minecraft PE
/// 0.16.2 discards typed characters when the frame is missing.
pub fn post_keyboard_notifications(env: &mut Environment, will_show: bool) {
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    let height = if bounds.size.width > bounds.size.height {
        162.0
    } else {
        216.0
    };
    let app: id = msg_class![env; UIApplication sharedApplication];
    post_notifications(env, will_show, app, height);
}

/// Post the keyboard notifications for a text field. SDL's text input bridge
/// does not place a keyboard in the guest view hierarchy, so the keyboard
/// covers nothing here and its height is reported as 0.
pub(super) fn post_text_field_notifications(env: &mut Environment, will_show: bool, sender: id) {
    post_notifications(env, will_show, sender, 0.0);
}

/// `userInfo` of the keyboard notifications.
/// <https://developer.apple.com/documentation/uikit/uikeyboardframeenduserinfokey>
///
/// The bounds and center keys are how apps got the geometry before iOS 3.2.
fn keyboard_user_info(env: &mut Environment, will_show: bool, height: CGFloat) -> id {
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    let bottom = bounds.origin.y + bounds.size.height;
    let size = CGSize {
        width: bounds.size.width,
        height,
    };
    let frame_at = |y| CGRect {
        origin: CGPoint {
            x: bounds.origin.x,
            y,
        },
        size,
    };
    // A hidden keyboard waits just below the display.
    let (visible, hidden) = (frame_at(bottom - height), frame_at(bottom));
    let (begin, end) = if will_show {
        (hidden, visible)
    } else {
        (visible, hidden)
    };
    let center_of = |frame: CGRect| CGPoint {
        x: frame.origin.x + frame.size.width / 2.0,
        y: frame.origin.y + frame.size.height / 2.0,
    };

    let info: id = msg_class![env; NSMutableDictionary dictionary];
    let keyboard_bounds = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size,
    };
    for (key, rect) in [
        (UIKeyboardFrameBeginUserInfoKey, begin),
        (UIKeyboardFrameEndUserInfoKey, end),
        (UIKeyboardBoundsUserInfoKey, keyboard_bounds),
    ] {
        let value: id = msg_class![env; NSValue valueWithCGRect:rect];
        let key = get_static_str(env, key);
        () = msg![env; info setObject:value forKey:key];
    }
    for (key, frame) in [
        (UIKeyboardCenterBeginUserInfoKey, begin),
        (UIKeyboardCenterEndUserInfoKey, end),
    ] {
        let point = center_of(frame);
        let value: id = msg_class![env; NSValue valueWithCGPoint:point];
        let key = get_static_str(env, key);
        () = msg![env; info setObject:value forKey:key];
    }
    let duration: id = msg_class![env; NSNumber numberWithDouble:ANIMATION_DURATION];
    let key = get_static_str(env, UIKeyboardAnimationDurationUserInfoKey);
    () = msg![env; info setObject:duration forKey:key];
    let curve: id = msg_class![env; NSNumber numberWithInteger:ANIMATION_CURVE];
    let key = get_static_str(env, UIKeyboardAnimationCurveUserInfoKey);
    () = msg![env; info setObject:curve forKey:key];
    info
}

/// Post the will-show or will-hide notification now, and the matching did-show
/// or did-hide one when the animation is over.
///
/// The second one must not come before the responder change is complete. Apple
/// describes UIKeyboardDidHideNotification as posted "immediately after the
/// dismissal of the keyboard", which is animated. Apps rely on having received
/// `textFieldDidEndEditing:` by then: Peggle leaves its name entry dialog in
/// its did-hide handler, but only if the text was accepted before.
/// <https://developer.apple.com/documentation/uikit/uikeyboarddidhidenotification>
fn post_notifications(env: &mut Environment, will_show: bool, sender: id, height: CGFloat) {
    let (will_name, did_name) = if will_show {
        (
            UIKeyboardWillShowNotification,
            UIKeyboardDidShowNotification,
        )
    } else {
        (
            UIKeyboardWillHideNotification,
            UIKeyboardDidHideNotification,
        )
    };
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    let post_selector = env
        .objc
        .register_host_selector("postNotification:".to_string(), &mut env.mem);

    // A reversed animation never finishes.
    let state = &mut env.framework_state.uikit.ui_keyboard;
    if let Some(pending) = state.pending_notification.take() {
        () = msg_class![env; NSObject cancelPreviousPerformRequestsWithTarget:center
                                                                     selector:post_selector
                                                                       object:pending];
        release(env, pending);
    }

    let info = keyboard_user_info(env, will_show, height);
    let did_name = get_static_str(env, did_name);
    let did: id = msg_class![env; NSNotification notificationWithName:did_name
                                                               object:sender
                                                             userInfo:info];
    retain(env, did);
    env.framework_state.uikit.ui_keyboard.pending_notification = Some(did);
    () = msg![env; center performSelector:post_selector
                               withObject:did
                               afterDelay:ANIMATION_DURATION];

    let will_name = get_static_str(env, will_name);
    () = msg![env; center postNotificationName:will_name object:sender userInfo:info];
}
