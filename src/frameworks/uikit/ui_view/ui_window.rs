/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIWindow`.
//!
//! Useful resources:
//! - [Technical Q&A QA1588: Automatic orientation support for iPhone and iPad apps](https://developer.apple.com/library/archive/qa/qa1588/_index.html)
//! - [Technical Q&A QA1688: Why won't my UIViewController rotate with the device?](https://developer.apple.com/library/archive/qa/qa1688/_index.html)

use super::UIViewHostObject;
use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_graphics::cg_affine_transform::{
    CGAffineTransform, CGAffineTransformIdentity,
};
use crate::frameworks::core_graphics::{CGPoint, CGRect};
use crate::frameworks::foundation::ns_string;
use crate::frameworks::uikit::ui_application::{
    UIInterfaceOrientationLandscapeLeft, UIInterfaceOrientationLandscapeRight,
    UIInterfaceOrientationPortraitUpsideDown,
};
use crate::frameworks::uikit::ui_device::{
    UIDeviceOrientationLandscapeLeft, UIDeviceOrientationLandscapeRight,
    UIDeviceOrientationPortraitUpsideDown,
};
use crate::objc::{
    id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports,
};
use std::collections::HashMap;

#[derive(Default)]
pub struct State {
    /// List of visible windows for internal purposes. Non-retaining!
    ///
    /// This is public because Core Animation also uses it.
    pub windows: Vec<id>,
    /// The most recent window which received `makeKeyAndVisible` message.
    /// Non-retaining!
    pub key_window: Option<id>,
    /// Per-window `rootViewController` association (iOS 4+).
    ///
    /// `UIWindow` itself derives from `UIView` whose host object is shared
    /// with every plain view; we therefore keep the root-VC association out
    /// of the per-view struct and indexed by window pointer instead. The VC
    /// is retained while the window holds it, mirroring Apple's documented
    /// strong-property semantics.
    pub root_view_controllers: HashMap<id, id>,
}

/// A fullscreen window must cover the native screen before UIKit rotates its
/// root view. Older engines can initially supply the interface-oriented size.
/// Keep smaller or offset windows in the coordinate space the app requested.
fn window_frame_before_autorotation(frame: CGRect, screen: CGRect) -> CGRect {
    let close = |a: f32, b: f32| (a - b).abs() < 0.01;
    if screen.size.width < screen.size.height
        && close(frame.origin.x, screen.origin.x)
        && close(frame.origin.y, screen.origin.y)
        && close(frame.size.width, screen.size.height)
        && close(frame.size.height, screen.size.width)
    {
        screen
    } else {
        frame
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIWindow: UIView

// TODO: more?

// UIApplication calls this before delivering touches to views, allowing
// subclasses to inspect or intercept the event by overriding sendEvent:.
// https://developer.apple.com/documentation/uikit/uiwindow/sendevent(_:)
- (())sendEvent:(id)event {
    crate::frameworks::uikit::ui_touch::send_event_to_views(env, this, event);
}

// UIWindow levels are only relevant when multiple windows overlap. The
// compositor already draws windows in insertion order, so retain the value
// for API compatibility without changing the single-screen ordering.
- (())setWindowLevel:(f32)_level { }
- (f32)windowLevel { 0.0 }

- (id)initWithFrame:(CGRect)frame {
    let this = msg_super![env; this initWithFrame:frame];
    // Undocumented: windows seem to be hidden by default on iOS, unlike views.
    // Super call to bypass the overriden setter on this class, which would post
    // a notification.
    () = msg_super![env; this setHidden:true];

    let list = &mut env.framework_state.uikit.ui_view.ui_window.windows;
    list.push(this);
    log_dbg!(
        "New window: {:?}. New list of all windows: {:?}",
        this,
        list,
    );

    this
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    let this = msg_super![env; this initWithCoder:coder];
    // Undocumented: windows seem to be hidden by default on iOS, unlike views.
    // Super call to bypass the overriden setter on this class, which would post
    // a notification.
    () = msg_super![env; this setHidden:true];

    // Real iOS forces UIWindow.frame to match UIScreen.bounds regardless of
    // whatever frame was encoded in the NIB. Interface Builder by default
    // uses a 320x460 canvas (status bar visible) for iPhone XIBs, so a
    // window loaded from a NIB will normally come out at 320x460 and miss
    // the bottom 20px of the screen. Apps that hide the status bar via
    // Info.plist (e.g. Minecraft PE 0.6.x) then end up with their EAGLView
    // sized to the truncated window, producing a visible offset/shift.
    //
    // Mirror Apple's behaviour by re-setting the frame to the full screen
    // bounds after the super decoder runs.
    let screen: id = msg_class![env; UIScreen mainScreen];
    let screen_bounds: CGRect = msg![env; screen bounds];
    let current_bounds: CGRect = msg![env; this bounds];
    if current_bounds.size != screen_bounds.size {
        log_dbg!(
            "UIWindow {:?}: overriding NIB-encoded size {:?} with UIScreen.bounds size {:?}",
            this,
            current_bounds.size,
            screen_bounds.size,
        );
        () = msg![env; this setFrame:screen_bounds];
    }

    let list = &mut env.framework_state.uikit.ui_view.ui_window.windows;
    list.push(this);
    log_dbg!(
        "New window: {:?}. New list of all windows: {:?}",
        this,
        list,
    );

    this
}

- (())dealloc {
    if let Some(key_window) = env.framework_state.uikit.ui_view.ui_window.key_window {
        if key_window == this {
            env.framework_state.uikit.ui_view.ui_window.key_window = None;
        }
    }
    // Release the strong `rootViewController` reference, if any.
    if let Some(root_vc) = env
        .framework_state
        .uikit
        .ui_view
        .ui_window
        .root_view_controllers
        .remove(&this)
    {
        release(env, root_vc);
    }
    let list = &mut env.framework_state.uikit.ui_view.ui_window.windows;
    // A window may be deallocated without ever being registered (e.g.
    // `[[UIWindow alloc] init]`, which skips both designated initializers).
    // Never panic on guest-driven paths.
    if let Some(idx) = list.iter().position(|&w| w == this) {
        list.remove(idx);
    }
    log_dbg!(
        "Deallocating window {:?}. New list of all windows: {:?}",
        this,
        list,
    );
    msg_super![env; this dealloc]
}

- (())layoutIfNeeded {
    log_dbg!("[(UIWindow*){:?} layoutIfNeeded]", this);
    // Честная реализация: немедленно форсируем пересчет layout'а,
    // отправляя сообщение layoutSubviews самому себе (наследуется от UIView)
    () = msg![env; this layoutSubviews];
}

// Permissive hit-testing for the application window.
//
// On real iOS, UIWindow's frame matches UIScreen.bounds and touches always
// land inside it, so the standard UIView hitTest implementation is fine.
// In touchHLE, however, the host window can be larger than the iPhone's
// virtual screen (Android phones, large desktop windows). Even with the
// touch-coordinate clamp in `transform_input_coords`, edge cases such as
// the rootViewController's view being rotated for landscape orientation
// can leave individual modal/overlay subviews positioned in such a way
// that a touch landing on them produces a window-coordinate point just
// outside of UIWindow's own bounds (off-by-one at the bottom row, status
// bar overlap, etc.). The default UIView.hitTest then early-exits via
// pointInside, returning nil for the entire touch — which is what
// produced the `SUPER HACK: Forcing rejected touch ...` log spam and
// stopped the in-game chat / Create World text fields from ever becoming
// first responder.
//
// Override hitTest to ALWAYS recurse into subviews. If any subview claims
// the touch we return it; otherwise we fall back to the window itself so
// touch dispatch is never lost. This matches Apple's documented intent:
// "Windows don't actively participate in event handling. They merely
// pass events on to their subviews."
- (id)hitTest:(CGPoint)point withEvent:(id)event {
    let subviews = env.objc.borrow::<super::UIViewHostObject>(this).subviews.clone();
    for subview in subviews.into_iter().rev() {
        let hidden: bool = msg![env; subview isHidden];
        let alpha: crate::frameworks::core_graphics::CGFloat = msg![env; subview alpha];
        let interactible: bool = msg![env; subview isUserInteractionEnabled];
        if hidden || alpha < 0.01 || !interactible { continue; }
        let sub_point: CGPoint = msg![env; subview convertPoint:point fromView:this];
        let hit: id = msg![env; subview hitTest:sub_point withEvent:event];
        if hit != nil { return hit; }
    }
    this
}

- (())setHidden:(bool)is_hidden {
    () = msg_super![env; this setHidden:is_hidden];

    let notif_name = ns_string::get_static_str(
        env,
        if is_hidden {
            UIWindowDidBecomeHiddenNotification
        } else {
            UIWindowDidBecomeVisibleNotification
        },
    );
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    () = msg![env; center postNotificationName:notif_name object:this userInfo:nil];

    log_dbg!("[(UIWindow*){:?} setHidden:{:?}]", this, is_hidden);
}

- (())makeKeyWindow {
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];

    if let Some(previous) = env.framework_state.uikit.ui_view.ui_window.key_window {
        if previous != this {
            let notif_name =
                ns_string::get_static_str(env, UIWindowDidResignKeyNotification);
            () = msg![env; center postNotificationName:notif_name object:previous userInfo:nil];
        }
    }

    env.framework_state.uikit.ui_view.ui_window.key_window = Some(this);

    let notif_name = ns_string::get_static_str(env, UIWindowDidBecomeKeyNotification);
    () = msg![env; center postNotificationName:notif_name object:this userInfo:nil];
}

- (bool)isKeyWindow {
    env.framework_state.uikit.ui_view.ui_window.key_window == Some(this)
}

- (())makeKeyAndVisible {
    // MakeKeyVisibleFix (from XaViewDnK fork): some engines (e.g. Asphalt 8's
    // Jet) create the window with a zero frame and only size it via
    // `makeKeyAndVisible`. Without this, the window stays 0x0 and every
    // layer composite is empty => black screen.
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    let frame: CGRect = msg![env; this frame];
    if frame.size.width <= 0.0 || frame.size.height <= 0.0 {
        log!("Fixing empty window frame to {:?}", bounds);
        () = msg![env; this setFrame:bounds];
    }

    // Bump the window to the top of the touch list (was a FIXME upstream).
    let list = &mut env.framework_state.uikit.ui_view.ui_window.windows;
    if let Some(idx) = list.iter().position(|&w| w == this) {
        let w = list.remove(idx);
        list.push(w);
    }

    () = msg![env; this makeKeyWindow];
    () = msg![env; this setHidden:false];
}

// Legacy iOS 2/3 pattern: [window setContentView:someView]
// Semantically equivalent to addSubview: for UIWindow.
- (())setContentView:(id)view {
    log_dbg!("[(UIWindow*){:?} setContentView:{:?}]", this, view);
    () = msg![env; this addSubview:view];
}

// Returns the first subview as the content view (legacy behaviour).
- (id)contentView {
    let subviews = &env.objc.borrow::<UIViewHostObject>(this).subviews;
    subviews.first().copied().unwrap_or(nil)
}

// Support for rootViewController (iOS 4+)
// Per Apple's [UIWindow Reference](https://developer.apple.com/documentation/uikit/uiwindow/1621581-rootviewcontroller):
// `rootViewController` is a strong reference. Setting a new root view
// controller installs its `-view` as a full-bounds subview of the window,
// optionally replacing the previously installed root view. We mirror that
// contract exactly: retain the new VC, release the old one, swap the
// associated view, and notify the existing appearance lifecycle through
// `-addSubview:`.
- (())setRootViewController:(id)view_controller {
    log_dbg!("[(UIWindow*){:?} setRootViewController:{:?}]", this, view_controller);
    if crate::env_flag_cached!("TOUCHHLE_TRACE_ROTATION") {
        let name = if view_controller == nil {
            "<nil>".to_string()
        } else {
            let vc_class: crate::objc::Class = msg![env; view_controller class];
            env.objc.get_class_name(vc_class).to_owned()
        };
        log!(
            "ROTATION-DIAG [UIWindow {:?} setRootViewController:{} {:?}]",
            this,
            name,
            view_controller
        );
    }

    let previous = env
        .framework_state
        .uikit
        .ui_view
        .ui_window
        .root_view_controllers
        .get(&this)
        .copied()
        .unwrap_or(nil);

    if previous == view_controller {
        return;
    }

    // Retain BEFORE releasing the old one, so that if the new VC was the
    // last strong holder of the old VC we don't temporarily drop it.
    if view_controller != nil {
        retain(env, view_controller);
    }

    if previous != nil {
        let previous_view: id = msg![env; previous view];
        if previous_view != nil {
            () = msg![env; previous_view removeFromSuperview];
        }
        release(env, previous);
    }

    if view_controller != nil {
        let view: id = msg![env; view_controller view];
        // Apple's docs: the root view controller's view is resized to fill
        // the window's bounds. Match the window bounds before adding so
        // -layoutSubviews observes the right geometry.
        let bounds: CGRect = msg![env; this bounds];
        () = msg![env; view setFrame:bounds];
        () = msg![env; this addSubview:view];
        env.framework_state
            .uikit
            .ui_view
            .ui_window
            .root_view_controllers
            .insert(this, view_controller);
    } else {
        env.framework_state
            .uikit
            .ui_view
            .ui_window
            .root_view_controllers
            .remove(&this);
    }
}

- (id)rootViewController {
    env.framework_state
        .uikit
        .ui_view
        .ui_window
        .root_view_controllers
        .get(&this)
        .copied()
        .unwrap_or(nil)
}

// UIResponder implementation
// From the Apple UIView docs regarding [UIResponder nextResponder]:
// "UIWindow returns the application object."
- (id)nextResponder {
    msg_class![env; UIApplication sharedApplication]
}

- (())addSubview:(id)view {
    log_dbg!("[(UIWindow*){:?} addSubview:{:?}] => ()", this, view);

    if view == nil || env.objc.borrow::<UIViewHostObject>(view).view_controller == nil {
        () = msg_super![env; this addSubview:view];
        return;
    }

    // Below we treat a special case of adding a view controller's view
    // to a window, in order to generate the appropriate display-related
    // notifications. Apple's UIViewController contract:
    //   - viewWillAppear: is sent before the view is added to the
    //     view hierarchy AND will become visible.
    //   - viewDidAppear:  is sent after that.
    // When the view is already a subview, [UIView addSubview:] still
    // moves it to the top of the subviews array (Apple docs:
    // "Calls to this method with a view that is already a subview
    //  result in the view being moved to the end of the subview list.")
    // After moving to the top there are no obstructing siblings, so the
    // appearance lifecycle is fired iff the view is not explicitly
    // hidden via -setHidden:YES. The previous TODO existed because
    // touchHLE had no way to detect this case; we now defer to
    // -isHidden, which mirrors UIKit's actual visibility test.
    let was_subview = env
        .objc
        .borrow::<UIViewHostObject>(this)
        .subviews
        .contains(&view);
    let view_hidden: bool = msg![env; view isHidden];
    let should_fire_appearance = !view_hidden;
    if was_subview {
        log_dbg!(
            "[(UIWindow*){:?} addSubview:{:?}]: re-adding existing subview; \
             moving to top, appearance lifecycle will{} fire (hidden={}).",
            this,
            view,
            if should_fire_appearance { "" } else { " not" },
            view_hidden
        );
    }

    let vc = env.objc.borrow::<UIViewHostObject>(view).view_controller;
    if should_fire_appearance {
        () = msg![env; vc viewWillAppear:false];
    }
    () = msg_super![env; this addSubview:view];
    if should_fire_appearance {
        () = msg![env; vc viewDidAppear:false];
    }

    // Support auto-rotation. This is currently only for apps that request a
    // non-portrait interface orientation via Info.plist, as we do not yet
    // support changes of orientation caused by device rotation (TODO).
    // FIXME: It's unclear when and where this auto-rotation is supposed to
    //        happen. It must have something to do with mounting the view
    //        controller to a window, so we do it here. QA1688 (see top of file)
    //        mentions a breaking behaviour change in iOS 6 that makes
    //        auto-rotation rely on rootViewController (a property only found in
    //        iOS 6), so the current implementation is specific to iOS <= 5.
    // FIXME: Are we supposed to notify the view somehow of the rotation?
    // FIXME: What do we do if shouldAutorotateToInterfaceOrientation:
    //        returns false? The status bar has already been rotated…
    // FIXME: The device orientation stored on env.window can come from one of
    //        three places (user/default options, setStatusBarOrientation: etc,
    //        Info.plist UIInterfaceOrientation etc). It's not clear if these
    //        are really equivalent and should all trigger autorotation.
    // `env.window` is `None` in headless mode; skip autorotation instead of
    // unwrapping (which would panic the host).
    let rotation = env.window.as_ref()
        .filter(|_| !env.options.manual_ui_rotation)
        .map(|window| window.current_rotation());
    if let Some(orientation) = rotation.and_then(|rotation| match rotation {
        crate::window::DeviceOrientation::LandscapeLeft => Some(UIDeviceOrientationLandscapeLeft),
        crate::window::DeviceOrientation::LandscapeRight => Some(UIDeviceOrientationLandscapeRight),
        crate::window::DeviceOrientation::PortraitUpsideDown => {
            Some(UIDeviceOrientationPortraitUpsideDown)
        }
        // Portrait is the default so we don't do anything here.
        crate::window::DeviceOrientation::Portrait => None,
    }) {
        // (UIInterfaceOrientation and UIDeviceOrientation are compatible enums,
        //  here we use whichever is clearer contextually.)
        let should = msg![env; vc shouldAutorotateToInterfaceOrientation:orientation];
        log_dbg!("[{:?} shouldAutorotateToInterfaceOrientation:{:?}] => {:?}", vc, orientation, should);
        if crate::env_flag_cached!("TOUCHHLE_TRACE_ROTATION") {
            // DIAG: also ask about the other landscape orientation. Real UIKit
            // asks with the interface orientation, whose landscape values are
            // the device values swapped (UIApplication.h), so this shows what
            // the app would answer for each one.
            let vc_class: crate::objc::Class = msg![env; vc class];
            let vc_class_name = env.objc.get_class_name(vc_class).to_owned();
            let other = if orientation == UIDeviceOrientationLandscapeLeft {
                UIDeviceOrientationLandscapeRight
            } else {
                UIDeviceOrientationLandscapeLeft
            };
            let other_should: bool = msg![env; vc shouldAutorotateToInterfaceOrientation:other];
            let device = env.window.as_ref().map(|window| window.current_rotation());
            log!(
                "ROTATION-DIAG autorotation view={:?} vc={} ({:?}) device={:?} asked={} should={} other_landscape={} other_should={}",
                view,
                vc_class_name,
                vc,
                device,
                orientation,
                should,
                other,
                other_should
            );
        }
        if should
            && crate::env_flag_cached!("TOUCHHLE_LANDSCAPE_UISCREEN_BOUNDS")
            && env.options.present_rotate == Some(0)
        {
            // The app is set up to report the *interface-oriented* screen size
            // (landscape UIScreen.bounds) and its presentation is not rotated
            // (`--present-rotate=0`), so the app builds its whole view
            // hierarchy in the orientation it draws in and there is nothing to
            // rotate: its window already has the landscape size, its views are
            // laid out from UIScreen.bounds in that same space, and the
            // renderbuffer matches.
            //
            // Rotating here anyway is what broke Asphalt Xtreme's hit-testing:
            // the transform (plus the frame the rotation re-applies) swapped
            // the root view's bounds to portrait while the app kept laying its
            // UI out for 480x320, so every tap was converted into a rotated
            // 320x480 space and landed on the wrong control.
            log!(
                "TOUCHHLE_LANDSCAPE_UISCREEN_BOUNDS=1 with --present-rotate=0: \
                 interface is already upright, skipping autorotation of view {:?}.",
                view
            );
        } else if should {
            log_dbg!("App requested autorotation; applying orientation transform to view {:?}.", view);
            let transform = match orientation {
                UIInterfaceOrientationLandscapeLeft => CGAffineTransform::make_rotation(-std::f32::consts::FRAC_PI_2),
                UIInterfaceOrientationLandscapeRight => CGAffineTransform::make_rotation(std::f32::consts::FRAC_PI_2),
                UIInterfaceOrientationPortraitUpsideDown => CGAffineTransform::make_rotation(std::f32::consts::PI),
                other => {
                    // UIInterfaceOrientation has Portrait/PortraitUpsideDown/
                    // LandscapeLeft/LandscapeRight; the first two are filtered
                    // out earlier (Portrait => None and PortraitUpsideDown
                    // isn't reachable from window::DeviceOrientation today).
                    // Fall back to the identity transform so an unexpected
                    // orientation can't take down the host.
                    log!(
                        "Warning: UIWindow autorotation: unsupported interface orientation {}; using identity transform.",
                        other
                    );
                    CGAffineTransformIdentity
                }
            };

            let screen: id = msg_class![env; UIScreen mainScreen];
            let screen_bounds: CGRect = msg![env; screen bounds];
            let old_window_frame: CGRect = msg![env; this frame];
            let window_frame = window_frame_before_autorotation(old_window_frame, screen_bounds);
            if window_frame != old_window_frame {
                log!(
                    "UIWindow {:?}: fitting fullscreen window to native screen {:?} before autorotation",
                    this,
                    window_frame
                );
                () = msg![env; this setFrame:window_frame];
            }
            let window_bounds: CGRect = msg![env; this bounds];
            let view_frame: CGRect = msg![env; view frame];
            log_dbg!("Old view frame: {view_frame:?}");

            () = msg![env; view setTransform:transform];
            env.framework_state.uikit.autorotation_transform_applied = true;

            // The root view fills the window in local coordinates. Its rotated
            // bounds must be landscape while the window stays in screen space;
            // otherwise EAGL allocates a portrait drawable for a landscape app.
            () = msg![env; view setFrame:window_bounds];

            let view_frame: CGRect = msg![env; view frame];
            log_dbg!("Root view frame after autorotation: {view_frame:?}");

            // The rotation swapped the view's bounds to landscape. UIKit lays
            // the root view controller's view out again when it rotates, and
            // apps depend on it: SDL 2's GL view recreates its renderbuffer
            // from the new layer bounds in -layoutSubviews, and its view
            // controller reports the new size to the game in
            // -viewDidLayoutSubviews. Without this, Costume Quest kept a
            // portrait renderbuffer and squeezed its landscape scene into it.
            () = msg![env; vc viewWillLayoutSubviews];
            () = msg![env; view layoutSubviews];
            () = msg![env; vc viewDidLayoutSubviews];
        }
    }
}

- (CGPoint)convertPoint:(CGPoint)point
             fromWindow:(id)other { // UIWindow*
    let this_layer: id = msg![env; this layer];
    // Resolves to nil if other is nil.
    let other_layer: id = msg![env; other layer];
    msg![env; this_layer convertPoint:point fromLayer:other_layer]
}
- (CGPoint)convertPoint:(CGPoint)point
               toWindow:(id)other { // UIWindow*
    let this_layer: id = msg![env; this layer];
    // Resolves to nil if other is nil.
    let other_layer: id = msg![env; other layer];
    msg![env; this_layer convertPoint:point toLayer:other_layer]
}

// Apple's
// <https://developer.apple.com/documentation/uikit/uiwindow/1621597-screen>:
// `screen` returns the `UIScreen` the window is currently displayed on,
// and the documented setter (`setScreen:`) is used by apps that wish to
// move a window to an external display. We emulate a single main screen
// only, so the getter always returns `+[UIScreen mainScreen]` and the
// setter is a no-op that just acknowledges the call to keep the
// "doesNotRecognizeSelector" warning from firing on apps that
// unconditionally call `window.screen = UIScreen.mainScreen` during
// `application:didFinishLaunchingWithOptions:`.
- (id)screen {
    msg_class![env; UIScreen mainScreen]
}
- (())setScreen:(id)_screen {
    log_dbg!(
        "[UIWindow setScreen:] ignored; touchHLE only emulates the main screen."
    );
}

@end

};

#[cfg(test)]
mod autorotation_tests {
    use super::*;
    use crate::frameworks::core_graphics::CGSize;
    use crate::window::DeviceFamily;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> CGRect {
        CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width, height },
        }
    }

    #[test]
    fn fullscreen_windows_use_native_screen_space_for_every_preset() {
        for family in [
            DeviceFamily::iPhone,
            DeviceFamily::iPhone3G,
            DeviceFamily::iPhone3GS,
            DeviceFamily::iPhone4,
            DeviceFamily::iPhone4s,
            DeviceFamily::iPhone5,
            DeviceFamily::iPhone5c,
            DeviceFamily::iPhone6,
            DeviceFamily::iPad,
            DeviceFamily::iPad2,
            DeviceFamily::iPad3,
            DeviceFamily::iPad4,
            DeviceFamily::iPad5,
            DeviceFamily::iPadMini,
            DeviceFamily::iPadMini2,
            DeviceFamily::iPadMini3,
            DeviceFamily::iPodTouch,
            DeviceFamily::iPodTouch2,
            DeviceFamily::iPodTouch3,
            DeviceFamily::iPodTouch4,
            DeviceFamily::iPodTouch5,
        ] {
            let (width, height) = family.portrait_size();
            let screen = rect(0.0, 0.0, width as f32, height as f32);
            let landscape = rect(0.0, 0.0, height as f32, width as f32);
            assert_eq!(window_frame_before_autorotation(landscape, screen), screen);
            assert_eq!(window_frame_before_autorotation(screen, screen), screen);
        }
    }

    #[test]
    fn preserves_partial_offset_and_interface_space_windows() {
        let screen = rect(0.0, 0.0, 320.0, 480.0);
        for frame in [
            rect(0.0, 0.0, 200.0, 160.0),
            rect(10.0, 20.0, 480.0, 320.0),
            rect(0.0, 0.0, 480.0, 300.0),
        ] {
            assert_eq!(window_frame_before_autorotation(frame, screen), frame);
        }
        let interface_screen = rect(0.0, 0.0, 480.0, 320.0);
        assert_eq!(
            window_frame_before_autorotation(screen, interface_screen),
            screen
        );
    }
}

/// Window life-cycle notifications.
///
/// Apple `UIWindow.h` declares each name as
/// `UIKIT_EXTERN NSNotificationName const ...`. The literal value
/// posted to `NSNotificationCenter` is the symbol's own name, which is
/// what `-[NSNotificationCenter addObserver:selector:name:object:]`
/// compares against with `-[NSString isEqualToString:]`.
///
/// References:
/// * Apple [UIWindow notifications](https://developer.apple.com/documentation/uikit/uiwindow)
const UIWindowDidBecomeKeyNotification: &str = "UIWindowDidBecomeKeyNotification";
const UIWindowDidResignKeyNotification: &str = "UIWindowDidResignKeyNotification";
const UIWindowDidBecomeHiddenNotification: &str = "UIWindowDidBecomeHiddenNotification";
const UIWindowDidBecomeVisibleNotification: &str = "UIWindowDidBecomeVisibleNotification";
/// Keyboard notifications
/// TODO: more keyboard notifications
pub const UIKeyboardWillShowNotification: &str = "UIKeyboardWillShowNotification";
pub const UIKeyboardDidShowNotification: &str = "UIKeyboardDidShowNotification";
pub const UIKeyboardWillHideNotification: &str = "UIKeyboardWillHideNotification";
pub const UIKeyboardDidHideNotification: &str = "UIKeyboardDidHideNotification";
pub const UIKeyboardBoundsUserInfoKey: &str = "UIKeyboardBoundsUserInfoKey";

pub const CONSTANTS: ConstantExports = &[
    (
        "_UIWindowDidBecomeKeyNotification",
        HostConstant::NSString(UIWindowDidBecomeKeyNotification),
    ),
    (
        "_UIWindowDidResignKeyNotification",
        HostConstant::NSString(UIWindowDidResignKeyNotification),
    ),
    (
        "_UIWindowDidBecomeHiddenNotification",
        HostConstant::NSString(UIWindowDidBecomeHiddenNotification),
    ),
    (
        "_UIWindowDidBecomeVisibleNotification",
        HostConstant::NSString(UIWindowDidBecomeVisibleNotification),
    ),
    // _UIKeyboardWillShowNotification, _UIKeyboardDidShowNotification,
    // _UIKeyboardWillHideNotification, _UIKeyboardDidHideNotification and
    // _UIKeyboardBoundsUserInfoKey are exported from
    // uikit::ui_keyboard::CONSTANTS; not duplicated here.
];
