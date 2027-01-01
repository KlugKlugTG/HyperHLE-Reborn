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

use super::{ControllerAppearance, UIViewHostObject};
use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_graphics::{CGPoint, CGRect};
use crate::frameworks::foundation::ns_string;
use crate::frameworks::uikit::{ui_orientation, ui_view_controller};
use crate::window::DeviceOrientation;
use crate::Environment;
use crate::objc::{
    id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports,
};
use std::collections::HashMap;

#[derive(Default)]
pub struct State {
    /// List of visible windows for internal purposes. Non-retaining!
    ///
    /// This is public because Core Animation also uses it. The topmost window
    /// is the last one: they are sorted by their level.
    pub windows: Vec<id>,
    /// The windows whose `windowLevel` isn't `UIWindowLevelNormal`.
    levels: HashMap<id, f32>,
    /// The most recent window which received `makeKeyAndVisible` message.
    /// Non-retaining!
    pub key_window: Option<id>,
    pub(in crate::frameworks::uikit) status: Option<id>,
    pub(in crate::frameworks::uikit) status_minute: i64,
    /// Per-window `rootViewController` association (iOS 4+).
    ///
    /// `UIWindow` itself derives from `UIView` whose host object is shared
    /// with every plain view; we therefore keep the root-VC association out
    /// of the per-view struct and indexed by window pointer instead. The VC
    /// is retained while the window holds it, mirroring Apple's documented
    /// strong-property semantics.
    pub root_view_controllers: HashMap<id, id>,
    /// Hidden windows that don't show the view of their root view controller
    /// yet, with the number of subviews they had when it was set.
    pending_root_views: HashMap<id, usize>,
    /// The `undoManager` of the windows it was requested from.
    undo_managers: HashMap<id, id>,
    /// Weak references to the windows that came from a nib.
    decoded_windows: std::collections::HashSet<id>,
}

impl State {
    fn level(&self, window: id) -> f32 {
        self.levels.get(&window).copied().unwrap_or(0.0)
    }

    /// Put a window above the others of its level, but below higher levels.
    /// <https://developer.apple.com/documentation/uikit/uiwindow/windowlevel>
    fn bring_to_front(&mut self, window: id) {
        self.windows.retain(|&other| other != window);
        let level = self.level(window);
        let index = self
            .windows
            .iter()
            .rposition(|&other| self.level(other) <= level)
            .map_or(0, |index| index + 1);
        self.windows.insert(index, window);
    }
}

/// The app's own windows, without those of alerts.
pub(crate) fn app_windows(env: &Environment) -> Vec<id> {
    let windows = &env.framework_state.uikit.ui_view.ui_window.windows;
    windows
        .iter()
        .copied()
        .filter(|&window| !super::ui_alert_panel::is_alert_window(env, window))
        .collect()
}

/// Load the root view controller's view, if necessary, and fill the window
/// with it.
fn install_root_view(env: &mut Environment, window: id) {
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    let pending = state.pending_root_views.remove(&window);
    let Some(&view_controller) = state.root_view_controllers.get(&window) else {
        return;
    };
    let above = pending.map_or(Vec::new(), |index| {
        let subviews = &env.objc.borrow::<UIViewHostObject>(window).subviews;
        subviews.get(index..).unwrap_or_default().to_vec()
    });
    let view: id = msg![env; view_controller view];
    let bounds: CGRect = msg![env; window bounds];
    () = msg![env; view setFrame:bounds];
    () = msg![env; window addSubview:view];
    // Views that were added after the controller was set stay above its view.
    for subview in above {
        if subview != view {
            () = msg![env; window bringSubviewToFront:subview];
        }
    }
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

/// Show the window of the main nib if the app is launched and showed none.
///
/// Apple doesn't document this. Real Football 2010 for iPad shipped without
/// a `makeKeyAndVisible` or any other call that shows its window, and its nib
/// doesn't list the window as visible either.
pub(in crate::frameworks::uikit) fn show_nib_window_after_launch(env: &mut Environment) {
    let windows = app_windows(env);
    for &window in &windows {
        if !msg![env; window isHidden] {
            return;
        }
    }
    let state = &env.framework_state.uikit.ui_view.ui_window;
    let window = windows
        .into_iter()
        .find(|window| state.decoded_windows.contains(window));
    if let Some(window) = window {
        log!("The app is launched but shows no window, showing {window:?} of its nib");
        () = msg![env; window makeKeyAndVisible];
    }
}

pub(crate) fn key_or_visible_window(env: &mut Environment) -> id {
    let state = &env.framework_state.uikit.ui_view.ui_window;
    if let Some(window) = state.key_window {
        return window;
    }
    app_windows(env).into_iter().rev().find(|&window| {
        let hidden: bool = msg![env; window isHidden];
        !hidden
    }).unwrap_or(nil)
}

pub(in crate::frameworks::uikit) fn orientation_controller(env: &mut Environment, window: id, modern: bool) -> id {
    let root: id = msg![env; window rootViewController];
    // Some apps linked with the iOS 6 SDK still install the controller's
    // view directly. Use its modern orientation mask only for a single
    // full-window view. A sheet or overlay must not orient the window.
    let root = if root == nil {
        if modern {
            let children = &env.objc.borrow::<UIViewHostObject>(window).subviews;
            let &[child] = children.as_slice() else {
                return nil;
            };
            let view = env.objc.borrow::<UIViewHostObject>(child);
            if view.view_controller == nil {
                return nil;
            }
            let frame: CGRect = msg![env; child frame];
            let bounds: CGRect = msg![env; window bounds];
            if (frame.origin.x - bounds.origin.x).abs() > 0.01
                || (frame.origin.y - bounds.origin.y).abs() > 0.01
                || (frame.size.width - bounds.size.width).abs() > 0.01
                || (frame.size.height - bounds.size.height).abs() > 0.01
            {
                return nil;
            }
        }
        let view = env.objc.borrow::<UIViewHostObject>(window);
        view.subviews.iter().rev().find_map(|&view| {
            let vc = env.objc.borrow::<UIViewHostObject>(view).view_controller;
            (vc != nil && ui_view_controller::is_legacy_root(env, vc)).then_some(vc)
        }).unwrap_or(nil)
    } else {
        root
    };
    ui_view_controller::top_full_screen_controller(env, window, root)
}

pub(in crate::frameworks::uikit) fn resize_fullscreen_windows(
    env: &mut Environment,
    previous_bounds: CGRect,
) {
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    if bounds == previous_bounds {
        return;
    }

    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    for &window in &windows {
        retain(env, window);
    }
    for window in windows {
        let frame: CGRect = msg![env; window frame];
        if frame == previous_bounds {
            () = msg![env; window setFrame:bounds];
        }
        release(env, window);
    }
}

pub(in crate::frameworks::uikit) fn layout_oriented_view(
    env: &mut Environment,
    window: id,
    controller: id,
    pose: DeviceOrientation,
    duration: Option<f64>,
) {
    let view = ui_view_controller::loaded_view(env, controller);
    if view == nil || env.objc.borrow::<UIViewHostObject>(view).superview != window {
        return;
    }
    if env.options.landscape_uiscreen_bounds
        && env.options.present_rotate == Some(0)
    {
        return;
    }
    let previous_pose = env.objc.borrow::<UIViewHostObject>(view).interface_rotation;
    env.framework_state.uikit.autorotation_transform_applied = pose != DeviceOrientation::Portrait;
    if previous_pose == Some(pose) || (previous_pose.is_none() && pose == DeviceOrientation::Portrait) {
        return;
    }

    retain(env, view);
    let screen: id = msg_class![env; UIScreen mainScreen];
    let screen_bounds: CGRect = msg![env; screen bounds];
    let old_frame: CGRect = msg![env; window frame];
    let frame = window_frame_before_autorotation(old_frame, screen_bounds);
    if frame != old_frame {
        () = msg![env; window setFrame:frame];
    }
    let window_bounds: CGRect = msg![env; window bounds];
    let interface_space = env.options.interface_oriented_screen;
    let layout_pose = if interface_space { DeviceOrientation::Portrait } else { pose };
    let (mut bounds, center, transform) =
        ui_orientation::oriented_view_geometry(window_bounds, layout_pose);
    let old_bounds: CGRect = msg![env; view bounds];
    let old_center: CGPoint = msg![env; view center];
    bounds.origin = old_bounds.origin;
    env.objc.borrow_mut::<UIViewHostObject>(view).interface_rotation = Some(pose);
    if !interface_space {
        () = msg![env; view setTransform:transform];
    }
    () = msg![env; view setCenter:center];
    () = msg![env; view setBounds:bounds];
    if let Some(duration) = duration {
        let orientation = ui_orientation::for_device(pose);
        () = msg![env; controller willAnimateRotationToInterfaceOrientation:orientation duration:duration];
    }
    () = msg![env; view setNeedsLayout];
    () = msg![env; view layoutIfNeeded];
    if crate::env_flag_cached!("TOUCHHLE_TRACE_ROTATION") {
        log!("ROTATION-DIAG root view {view:?} orientation={pose:?} bounds={bounds:?} transform={transform:?}");
    }
    if previous_pose.is_none() && !interface_space && !ui_orientation::uses_modern_rotation(env) {
        let subviews = &env.objc.borrow::<UIViewHostObject>(window).subviews;
        let is_second = subviews.iter().any(|&other| {
            let vc = env.objc.borrow::<UIViewHostObject>(other).view_controller;
            other != view && vc != nil && ui_view_controller::is_legacy_root(env, vc)
        });
        if is_second {
            ui_orientation::remember_geometry(env, view, old_center, old_bounds);
        }
    }
    release(env, view);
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

- (())setWindowLevel:(f32)level {
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    if level.is_nan() || state.level(this) == level {
        return;
    }
    state.levels.insert(this, level);
    if state.windows.contains(&this) {
        state.bring_to_front(this);
    }
}
- (f32)windowLevel {
    env.framework_state.uikit.ui_view.ui_window.level(this)
}

// Early UIKit paired this initializer with setContentView:.
- (id)initWithContentRect:(CGRect)rect {
    msg![env; this initWithFrame:rect]
}

- (id)initWithFrame:(CGRect)frame {
    let this = msg_super![env; this initWithFrame:frame];
    // Undocumented: windows seem to be hidden by default on iOS, unlike views.
    // Super call to bypass the overriden setter on this class, which would post
    // a notification.
    () = msg_super![env; this setHidden:true];

    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    state.bring_to_front(this);
    log_dbg!(
        "New window: {:?}. New list of all windows: {:?}",
        this,
        state.windows,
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

    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    state.decoded_windows.insert(this);
    state.bring_to_front(this);
    log_dbg!(
        "New window: {:?}. New list of all windows: {:?}",
        this,
        state.windows,
    );

    this
}

- (id)undoManager {
    if let Some(&manager) = env.framework_state.uikit.ui_view.ui_window.undo_managers.get(&this) {
        return manager;
    }
    let manager: id = msg_class![env; NSUndoManager new];
    env.framework_state.uikit.ui_view.ui_window.undo_managers.insert(this, manager);
    manager
}

- (())dealloc {
    ui_orientation::window_removed(env, this);
    let undo_managers = &mut env.framework_state.uikit.ui_view.ui_window.undo_managers;
    if let Some(manager) = undo_managers.remove(&this) {
        release(env, manager);
    }
    if let Some(key_window) = env.framework_state.uikit.ui_view.ui_window.key_window {
        if key_window == this {
            env.framework_state.uikit.ui_view.ui_window.key_window = None;
        }
    }
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    state.pending_root_views.remove(&this);
    state.decoded_windows.remove(&this);
    env.framework_state.uikit.ui_view.ui_window.levels.remove(&this);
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
    let state = &env.framework_state.uikit.ui_view.ui_window;
    if !is_hidden && state.pending_root_views.contains_key(&this) {
        install_root_view(env, this);
    }
    if is_hidden || env.objc.borrow::<UIViewHostObject>(this).subviews.iter()
        .any(|&view| env.objc.borrow::<UIViewHostObject>(view).view_controller != nil)
    {
        crate::frameworks::uikit::legacy::update_status(env, this);
    }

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

// UIKit dispatches these hooks separately from the notifications.
// https://developer.apple.com/documentation/uikit/uiwindow/resignkey()
- (())resignKeyWindow {}

- (())becomeKeyWindow {}

- (())makeKeyWindow {
    let key = &mut env.framework_state.uikit.ui_view.ui_window.key_window;
    if *key == Some(this) {
        return;
    }
    let previous = key.take();
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    if let Some(previous) = previous {
        retain(env, previous);
        () = msg![env; previous resignKeyWindow];
        let name = ns_string::get_static_str(env, UIWindowDidResignKeyNotification);
        () = msg![env; center postNotificationName:name object:previous userInfo:nil];
        release(env, previous);
        // A callback may have made another window key.
        if env.framework_state.uikit.ui_view.ui_window.key_window.is_some() {
            return;
        }
    }

    env.framework_state.uikit.ui_view.ui_window.key_window = Some(this);
    ui_orientation::controller_attached(env, this);
    () = msg![env; this becomeKeyWindow];
    if env.framework_state.uikit.ui_view.ui_window.key_window == Some(this) {
        let name = ns_string::get_static_str(env, UIWindowDidBecomeKeyNotification);
        () = msg![env; center postNotificationName:name object:this userInfo:nil];
    }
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
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    if state.windows.contains(&this) {
        state.bring_to_front(this);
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
        let loaded: bool = msg![env; previous isViewLoaded];
        if loaded {
            let previous_view: id = msg![env; previous view];
            () = msg![env; previous_view removeFromSuperview];
        }
        release(env, previous);
    }

    let hidden: bool = msg![env; this isHidden];
    let subview_count = env.objc.borrow::<UIViewHostObject>(this).subviews.len();
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    if view_controller != nil {
        state.root_view_controllers.insert(this, view_controller);
        // A hidden window doesn't need the view, so iOS loads it once the
        // window becomes visible. Apps rely on this: some set the root view
        // controller from inside its own -loadView.
        // https://developer.apple.com/documentation/uikit/uiviewcontroller/view
        if hidden {
            state.pending_root_views.insert(this, subview_count);
            // UIKit doesn't wait with a window that was made by a nib. It asks
            // for the orientations first: 2K Drive computes its frame there,
            // and needs the OpenGL context of the view right after this call.
            if state.decoded_windows.contains(&this) {
                ui_orientation::controller_attached(env, this);
                let _: id = msg![env; view_controller view];
            }
        } else {
            install_root_view(env, this);
        }
    } else {
        state.root_view_controllers.remove(&this);
        state.pending_root_views.remove(&this);
        ui_orientation::controller_attached(env, this);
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

- (id)window {
    this
}

- (())addSubview:(id)view {
    log_dbg!("[(UIWindow*){:?} addSubview:{:?}] => ()", this, view);

    if view == nil || env.objc.borrow::<UIViewHostObject>(view).view_controller == nil {
        () = msg_super![env; this addSubview:view];
        return;
    }

    let vc = env.objc.borrow::<UIViewHostObject>(view).view_controller;
    let view_hidden: bool = msg![env; view isHidden];
    // Full-screen presentation runs its own appearance callbacks.
    let is_presenting = ui_view_controller::is_presenting(env, vc);
    let notify_appearance = !view_hidden && !is_presenting
        && super::controller_appearance(env, view) == ControllerAppearance::Disappeared;
    if notify_appearance {
        super::set_controller_appearance(env, view, ControllerAppearance::Appeared);
        () = msg![env; vc viewWillAppear:false];
    }
    () = msg_super![env; this addSubview:view];
    if !is_presenting {
        ui_orientation::controller_attached(env, this);
    }
    if notify_appearance {
        () = msg![env; vc viewDidAppear:false];
    }
    if !view_hidden {
        crate::frameworks::uikit::legacy::update_status(env, this);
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

#[cfg(test)]
mod level_tests {
    use super::*;

    // https://developer.apple.com/documentation/uikit/uiwindow/windowlevel
    #[test]
    fn windows_are_sorted_by_level_and_then_by_age() {
        let mut state = State::default();
        let [game, overlay, alert] = [16u32, 32, 48].map(id::from_bits);
        state.bring_to_front(game);
        state.levels.insert(alert, 2000.0);
        state.bring_to_front(alert);
        state.bring_to_front(overlay);
        assert_eq!(state.windows, [game, overlay, alert]);
        state.bring_to_front(game);
        assert_eq!(state.windows, [overlay, game, alert]);
        state.levels.insert(game, -1.0);
        state.bring_to_front(game);
        assert_eq!(state.windows, [game, overlay, alert]);
    }
}
