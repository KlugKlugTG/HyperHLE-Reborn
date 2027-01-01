/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! UIKit interface orientation policy and rotation transitions.

use super::ui_application::*;
use super::ui_device;
use super::ui_view::{ui_alert_panel, ui_window};
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGPoint, CGRect};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::foundation::NSUInteger;
use crate::objc::{id, msg, msg_class, nil, release, retain};
use crate::window::DeviceOrientation;
use crate::Environment;

const PLACEMENTS: [UIInterfaceOrientation; 4] = [
    UIInterfaceOrientationPortrait,
    UIInterfaceOrientationLandscapeRight,
    UIInterfaceOrientationLandscapeLeft,
    UIInterfaceOrientationPortraitUpsideDown,
];

#[derive(Default)]
pub(super) struct State {
    interface: Option<UIInterfaceOrientation>,
    active_controller: Option<(id, id, id)>,
    app_mask: Option<NSUInteger>,
    manually_set: bool,
    changing: bool,
    /// Whether the controller is being asked which orientations it supports.
    choosing: bool,
    /// What the app passed to `-setStatusBarOrientation:` during that.
    requested: Option<UIInterfaceOrientation>,
    /// A view whose geometry was just set, with its geometry before that, see
    /// [replaced_geometry].
    replaced: Option<ReplacedGeometry>,
}

#[derive(Copy, Clone)]
struct ReplacedGeometry {
    view: id,
    center: CGPoint,
    bounds: CGRect,
}

/// Before iOS 6, UIKit only rotates the first view that was added to a window.
/// We also rotate a view that is there to replace it, since most apps look
/// better with that. An app that rotates such a view itself, right after
/// adding it, counts on the geometry that UIKit has left alone, though.
/// <https://developer.apple.com/library/archive/qa/qa1688/_index.html>
pub(super) fn remember_geometry(env: &mut Environment, view: id, center: CGPoint, bounds: CGRect) {
    env.framework_state.uikit.orientation.replaced = Some(ReplacedGeometry {
        view,
        center,
        bounds,
    });
}

/// The center and bounds that `view` had before we rotated it, if that was in
/// the same pass of the run loop.
pub(super) fn replaced_geometry(env: &mut Environment, view: id) -> Option<(CGPoint, CGRect)> {
    let replaced = &mut env.framework_state.uikit.orientation.replaced;
    let geometry = replaced.take_if(|replaced| replaced.view == view)?;
    Some((geometry.center, geometry.bounds))
}

pub(super) fn forget_replaced_geometry(env: &mut Environment) {
    env.framework_state.uikit.orientation.replaced = None;
}

pub(super) fn for_device(pose: DeviceOrientation) -> UIInterfaceOrientation {
    match pose {
        DeviceOrientation::Portrait => UIInterfaceOrientationPortrait,
        DeviceOrientation::PortraitUpsideDown => UIInterfaceOrientationPortraitUpsideDown,
        DeviceOrientation::LandscapeLeft => UIInterfaceOrientationLandscapeRight,
        DeviceOrientation::LandscapeRight => UIInterfaceOrientationLandscapeLeft,
    }
}

fn device_for(interface: UIInterfaceOrientation) -> Option<DeviceOrientation> {
    match interface {
        UIInterfaceOrientationPortrait => Some(DeviceOrientation::Portrait),
        UIInterfaceOrientationPortraitUpsideDown => Some(DeviceOrientation::PortraitUpsideDown),
        UIInterfaceOrientationLandscapeRight => Some(DeviceOrientation::LandscapeLeft),
        UIInterfaceOrientationLandscapeLeft => Some(DeviceOrientation::LandscapeRight),
        _ => None,
    }
}

pub(super) fn current(env: &Environment) -> UIInterfaceOrientation {
    env.framework_state
        .uikit
        .orientation
        .interface
        .unwrap_or_else(|| for_device(env.options.initial_orientation))
}

pub(super) fn display_pose(env: &Environment) -> DeviceOrientation {
    device_for(current(env)).unwrap()
}

pub(super) fn uses_modern_rotation(env: &Environment) -> bool {
    let os = env
        .options
        .ios_version
        .unwrap_or(crate::options::LATEST_IOS_VERSION);
    os.0 >= 6
        && env
            .bins
            .first()
            .and_then(|app| app.ios_sdk_major)
            .is_some_and(|sdk| sdk >= 6)
}

// Controller autorotation changed in iOS 6. The screen coordinate
// space changed separately in iOS 8. Engines linked against older SDKs
// still expect a portrait framebuffer and rotate their own projection.
// https://developer.apple.com/documentation/uikit/uicoordinatespace
fn supports_rotating_screen(os_major: i32, sdk_major: Option<u32>) -> bool {
    os_major >= 8 && sdk_major.is_some_and(|sdk| sdk >= 8)
}

pub(crate) fn use_interface_oriented_screen(env: &Environment) -> bool {
    // iOS 8 introduced the interface-oriented screen coordinate space.
    // Keep fixed coordinates for the legacy launch and manual rotation paths.
    // https://developer.apple.com/documentation/uikit/uiscreen/bounds
    let os = env
        .options
        .ios_version
        .unwrap_or(crate::options::LATEST_IOS_VERSION);
    let sdk = env.bins.first().and_then(|app| app.ios_sdk_major);
    supports_rotating_screen(os.0, sdk)
        && !env.options.manual_ui_rotation
        && env.options.present_rotate.is_none()
        && !env.options.landscape_uiscreen_bounds
        && env
            .bundle
            .uses_supported_launch_orientations(env.device_family())
}

fn opposite_landscape(orientation: UIInterfaceOrientation) -> Option<UIInterfaceOrientation> {
    match orientation {
        UIInterfaceOrientationLandscapeRight => Some(UIInterfaceOrientationLandscapeLeft),
        UIInterfaceOrientationLandscapeLeft => Some(UIInterfaceOrientationLandscapeRight),
        _ => None,
    }
}

fn mask_for(orientation: UIInterfaceOrientation) -> NSUInteger {
    if PLACEMENTS.contains(&orientation) {
        1 << orientation
    } else {
        0
    }
}

pub(super) fn default_controller_mask(env: &Environment) -> NSUInteger {
    let mask = PLACEMENTS.into_iter().map(mask_for).fold(0, |a, b| a | b);
    if env.device_family().is_ipad() {
        mask
    } else {
        mask & !mask_for(UIInterfaceOrientationPortraitUpsideDown)
    }
}

pub(super) fn default_app_mask(env: &mut Environment) -> NSUInteger {
    if let Some(mask) = env.framework_state.uikit.orientation.app_mask {
        return mask;
    }
    let declared = env
        .bundle
        .supported_interface_orientations(env.device_family());
    let mask = if declared.is_empty() {
        default_controller_mask(env)
    } else {
        declared
            .into_iter()
            .map(|pose| mask_for(for_device(pose)))
            .fold(0, |a, b| a | b)
    };
    env.framework_state.uikit.orientation.app_mask = Some(mask);
    mask
}

fn app_mask(env: &mut Environment, window: id) -> NSUInteger {
    let app: id = msg_class![env; UIApplication sharedApplication];
    if app == nil {
        return default_app_mask(env);
    }
    let delegate: id = msg![env; app delegate];
    if delegate != nil
        && env.objc.object_has_method_named(
            &env.mem,
            delegate,
            "application:supportedInterfaceOrientationsForWindow:",
        )
    {
        msg![env; delegate application:app supportedInterfaceOrientationsForWindow:window]
    } else {
        msg![env; app supportedInterfaceOrientationsForWindow:window]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reason {
    Attach,
    Present,
    Device,
}

/// Reconsider the physical device pose on a rotation or an explicit retry.
pub(super) fn rotate_to_device(env: &mut Environment) {
    let window = ui_window::key_or_visible_window(env);
    reconsider(env, window, Reason::Device, true);
}

pub(super) fn controller_attached(env: &mut Environment, window: id) {
    reconsider(env, window, Reason::Attach, false);
}

pub(super) fn full_screen_presented(env: &mut Environment, window: id, animated: bool) {
    reconsider(env, window, Reason::Present, animated);
}

pub(super) fn window_removed(env: &mut Environment, window: id) {
    let state = &mut env.framework_state.uikit.orientation;
    if state
        .active_controller
        .is_some_and(|(active, _, _)| active == window)
    {
        state.active_controller = None;
        env.framework_state.uikit.autorotation_transform_applied = false;
    }
}

fn reconsider(env: &mut Environment, window: id, reason: Reason, animated: bool) {
    if window == nil
        || env.options.manual_ui_rotation
        || env.framework_state.uikit.orientation.changing
    {
        return;
    }
    let key = env.framework_state.uikit.ui_view.ui_window.key_window;
    if key.is_some_and(|key| key != window) {
        return;
    }

    let modern = uses_modern_rotation(env);
    let controller = ui_window::orientation_controller(env, window, modern);
    let view = if controller == nil {
        nil
    } else {
        super::ui_view_controller::loaded_view(env, controller)
    };
    // The view gets its layout once it is in the window.
    let installed = view != nil
        && env
            .objc
            .borrow::<super::ui_view::UIViewHostObject>(view)
            .superview
            == window;
    let active = (window, controller, if installed { view } else { nil });
    if reason == Reason::Attach
        && env.framework_state.uikit.orientation.active_controller == Some(active)
    {
        return;
    }
    env.framework_state.uikit.orientation.active_controller = Some(active);
    env.framework_state.uikit.orientation.changing = true;
    retain(env, window);
    if controller != nil {
        retain(env, controller);
    }

    env.framework_state.uikit.orientation.choosing = true;
    let chosen = choose_orientation(env, window, controller, reason, modern);
    env.framework_state.uikit.orientation.choosing = false;
    let requested = env.framework_state.uikit.orientation.requested.take();
    if let Some(orientation) = chosen {
        transition(env, window, controller, orientation, animated);
    }

    if controller != nil {
        release(env, controller);
    }
    env.framework_state.uikit.orientation.changing = false;
    // Some engines (e.g. cocos2d with its own rotation) refuse every
    // orientation, but turn their scene and the status bar to the one they
    // are asked about. The last one has to win, or the two sides disagree.
    // https://developer.apple.com/documentation/uikit/uiapplication/setstatusbarorientation(_:animated:)
    if let Some(target) = requested.filter(|_| chosen.is_none()) {
        set_status_bar(env, target, false);
    }
    release(env, window);
}

fn choose_orientation(
    env: &mut Environment,
    window: id,
    controller: id,
    reason: Reason,
    modern: bool,
) -> Option<UIInterfaceOrientation> {
    let previous = current(env);
    let physical = ui_device::interface_pose(env).map(for_device);
    if reason == Reason::Device && (physical.is_none() || physical == Some(previous)) {
        return None;
    }
    // The legacy status-bar setter locks manual orientation until UIKit
    // takes over layout. The app can still respond to the device notification.
    if env.framework_state.uikit.orientation.manually_set
        && (controller == nil || (!modern && reason == Reason::Device))
    {
        return None;
    }
    if !modern {
        if controller == nil {
            return None;
        }
        let target = if reason == Reason::Device {
            physical?
        } else {
            previous
        };
        let supported: bool = msg![env; controller shouldAutorotateToInterfaceOrientation:target];
        if supported || reason == Reason::Device {
            return supported.then_some(target);
        }
        let declared = env
            .bundle
            .supported_interface_orientations(env.device_family());
        // Pre-iOS 3.2 apps can express their entire policy through the
        // controller, without a UISupportedInterfaceOrientations array.
        // Only probe alternatives to the implicit portrait launch. A
        // legacy landscape launch may use a portrait controller with its
        // own rotated GL projection. Preserve that fixed coordinate space.
        let candidates = if declared.is_empty()
            && reason == Reason::Attach
            && target == UIInterfaceOrientationPortrait
            && env.framework_state.uikit.orientation.interface.is_none()
        {
            PLACEMENTS.to_vec()
        } else {
            // A landscape launch can also go to the other landscape side:
            // whoever holds an iPhone turns it until the interface follows.
            // Red Ball declares one side, and its menu only supports the
            // other.
            // https://developer.apple.com/library/archive/qa/qa1688/_index.html
            declared
                .into_iter()
                .map(for_device)
                .chain(opposite_landscape(target))
                .collect()
        };
        return candidates
            .into_iter()
            .filter(|&pose| pose != target)
            .find(|&pose| msg![env; controller shouldAutorotateToInterfaceOrientation:pose]);
    }

    if reason == Reason::Device && controller != nil {
        let should: bool = msg![env; controller shouldAutorotate];
        if !should {
            return None;
        }
    }
    let mut mask = app_mask(env, window);
    // The app turned the status bar to a side that it doesn't support, so it
    // draws its picture sideways (cocos2d's `setDeviceOrientation:` does).
    // The player still has to hold the device like that. Going back would
    // also tell the controller about a rotation that doesn't happen.
    if reason == Reason::Attach
        && env.framework_state.uikit.orientation.manually_set
        && !env.options.interface_oriented_screen
        && mask & mask_for(previous) == 0
    {
        return None;
    }
    if controller != nil {
        let controller_mask: NSUInteger = msg![env; controller supportedInterfaceOrientations];
        mask &= controller_mask;
    }
    let allows = |orientation| mask & mask_for(orientation) != 0;
    if reason == Reason::Device {
        return physical.filter(|&pose| allows(pose));
    }
    if reason == Reason::Present && controller != nil {
        let preferred: UIInterfaceOrientation =
            msg![env; controller preferredInterfaceOrientationForPresentation];
        if allows(preferred) {
            return Some(preferred);
        }
    }
    if allows(previous) {
        return Some(previous);
    }
    if let Some(physical) = physical.filter(|&pose| allows(pose)) {
        return Some(physical);
    }
    let declared = env
        .bundle
        .supported_interface_orientations(env.device_family());
    declared
        .into_iter()
        .map(for_device)
        .chain(PLACEMENTS)
        .find(|&pose| allows(pose))
}

pub(super) fn set_status_bar(
    env: &mut Environment,
    target: UIInterfaceOrientation,
    animated: bool,
) {
    if device_for(target).is_none() {
        return;
    }
    let state = &mut env.framework_state.uikit.orientation;
    if state.changing {
        if state.choosing {
            state.requested = Some(target);
        }
        return;
    }
    if crate::env_flag_cached!("TOUCHHLE_TRACE_ROTATION") {
        log!("ROTATION-DIAG application requested status bar orientation {target}");
    }
    let window = ui_window::key_or_visible_window(env);
    if window != nil && !env.options.manual_ui_rotation {
        let modern = uses_modern_rotation(env);
        let controller = ui_window::orientation_controller(env, window, modern);
        if controller != nil && (modern || env.framework_state.uikit.autorotation_transform_applied)
        {
            return;
        }
    }
    if env.options.interface_oriented_screen
        && default_app_mask(env) & mask_for(target) == 0
    {
        // The screen's coordinates turn with the interface, and that can't
        // turn to an orientation the app doesn't support. Such an app draws
        // its picture sideways in upright coordinates. Only the status bar,
        // and the way the player holds the device, change.
        // https://developer.apple.com/documentation/bundleresources/information-property-list/uisupportedinterfaceorientations
        env.options.interface_oriented_screen = false;
        if let Some(window) = &mut env.window {
            window.set_interface_oriented_screen(false);
        }
    }
    env.framework_state.uikit.orientation.manually_set = true;
    env.framework_state.uikit.orientation.changing = true;
    transition(env, window, nil, target, animated);
    env.framework_state.uikit.orientation.changing = false;
    super::legacy::update_status(env, window);
}

fn transition(
    env: &mut Environment,
    window: id,
    controller: id,
    target: UIInterfaceOrientation,
    animated: bool,
) {
    let previous = current(env);
    let changed = target != previous;
    let duration = if animated {
        STATUS_BAR_ROTATION_DURATION
    } else {
        0.0
    };
    if changed {
        if controller != nil {
            () = msg![env; controller willRotateToInterfaceOrientation:target duration:duration];
        }
        status_bar_notification(
            env,
            UIApplicationWillChangeStatusBarOrientationNotification,
            target,
        );
        let previous_bounds = if env.options.interface_oriented_screen {
            let screen: id = msg_class![env; UIScreen mainScreen];
            let bounds: CGRect = msg![env; screen bounds];
            Some(bounds)
        } else {
            None
        };
        env.framework_state.uikit.orientation.interface = Some(target);
        if env.window.is_some() {
            let pose = display_pose(env);
            env.on_parent_stack_in_coroutine(|window, _| window.rotate_device(pose));
        }
        if let Some(bounds) = previous_bounds {
            ui_window::resize_fullscreen_windows(env, bounds);
        }
        ui_alert_panel::orientation_changed(env);
    }

    let pose = display_pose(env);
    if controller != nil {
        ui_window::layout_oriented_view(env, window, controller, pose, changed.then_some(duration));
        if env.framework_state.uikit.autorotation_transform_applied {
            env.framework_state.uikit.orientation.manually_set = false;
        }
    } else {
        env.framework_state.uikit.autorotation_transform_applied = false;
    }
    if changed {
        if controller != nil {
            () = msg![env; controller didRotateFromInterfaceOrientation:previous];
        }
        status_bar_notification(
            env,
            UIApplicationDidChangeStatusBarOrientationNotification,
            previous,
        );
    }
    if crate::env_flag_cached!("TOUCHHLE_TRACE_ROTATION") {
        log!("ROTATION-DIAG interface {previous} -> {target}, controller={controller:?}");
    }
}

fn status_bar_notification(
    env: &mut Environment,
    name: &'static str,
    orientation: UIInterfaceOrientation,
) {
    let app: id = msg_class![env; UIApplication sharedApplication];
    if app == nil {
        return;
    }
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    let name = get_static_str(env, name);
    let key = get_static_str(env, UIApplicationStatusBarOrientationUserInfoKey);
    let value: id = msg_class![env; NSNumber numberWithInteger:orientation];
    let info: id = msg_class![env; NSDictionary dictionaryWithObject:value forKey:key];
    () = msg![env; center postNotificationName:name object:app userInfo:info];
}

pub(super) fn oriented_view_geometry(
    bounds: CGRect,
    pose: DeviceOrientation,
) -> (CGRect, CGPoint, CGAffineTransform) {
    let (center, _) = fixed_drawable_geometry(bounds, pose);
    let mut view_bounds = bounds;
    view_bounds.origin = CGPoint { x: 0.0, y: 0.0 };
    if pose.is_landscape() {
        view_bounds.size.width = bounds.size.height;
        view_bounds.size.height = bounds.size.width;
    }
    // The window maps display points back to portrait screen coordinates
    // with the inverse of its texture rotation (UIKit's Y axis is down).
    let transform = CGAffineTransform::make_rotation(-pose.rotation_angle());
    (view_bounds, center, transform)
}

// Fixed coordinates use the inverse of the controller rotation.
fn fixed_drawable_geometry(
    bounds: CGRect,
    pose: DeviceOrientation,
) -> (CGPoint, CGAffineTransform) {
    let center = CGPoint {
        x: bounds.origin.x + bounds.size.width / 2.0,
        y: bounds.origin.y + bounds.size.height / 2.0,
    };
    (
        center,
        CGAffineTransform::make_rotation(pose.rotation_angle()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::core_graphics::CGSize;
    use crate::matrix::Matrix;

    #[test]
    fn screen_coordinates_require_both_ios_8_and_the_ios_8_sdk() {
        for sdk in [None, Some(5), Some(6), Some(7)] {
            assert!(!supports_rotating_screen(12, sdk));
        }
        assert!(!supports_rotating_screen(7, Some(8)));
        assert!(supports_rotating_screen(8, Some(8)));
        assert!(supports_rotating_screen(12, Some(10)));
    }

    #[test]
    fn only_landscape_has_an_opposite_side() {
        let left = UIInterfaceOrientationLandscapeLeft;
        let right = UIInterfaceOrientationLandscapeRight;
        assert_eq!(opposite_landscape(left), Some(right));
        assert_eq!(opposite_landscape(right), Some(left));
        assert_eq!(opposite_landscape(UIInterfaceOrientationPortrait), None);
    }

    #[test]
    fn interface_landscape_values_follow_uikit() {
        assert_eq!(for_device(DeviceOrientation::LandscapeLeft), 3);
        assert_eq!(for_device(DeviceOrientation::LandscapeRight), 4);
        assert_eq!(
            PLACEMENTS
                .into_iter()
                .map(mask_for)
                .fold(0, |mask, bit| mask | bit),
            0x1e
        );
        for orientation in PLACEMENTS {
            assert_eq!(for_device(device_for(orientation).unwrap()), orientation);
        }
        assert_eq!(mask_for(0), 0);
    }

    #[test]
    fn full_screen_drawable_retains_native_coordinates_inside_rotated_root() {
        let screen = CGRect {
            origin: CGPoint::default(),
            size: CGSize {
                width: 320.0,
                height: 480.0,
            },
        };
        for orientation in PLACEMENTS {
            let pose = device_for(orientation).unwrap();
            let (bounds, _, root) = oriented_view_geometry(screen, pose);
            let (center, child) = fixed_drawable_geometry(bounds, pose);
            assert_eq!(center.x * 2.0, { bounds.size.width });
            assert_eq!(center.y * 2.0, { bounds.size.height });
            let p = CGPoint {
                x: 101.0,
                y: -173.0,
            };
            let mapped = root.apply_to_point(child.apply_to_point(p));
            assert!((mapped.x - p.x).abs() < 0.001);
            assert!((mapped.y - p.y).abs() < 0.001);
        }
    }

    #[test]
    fn root_bounds_and_transform_keep_interface_upright() {
        let window = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: 768.0,
                height: 1024.0,
            },
        };
        for orientation in PLACEMENTS {
            let pose = device_for(orientation).unwrap();
            let (bounds, center, transform) = oriented_view_geometry(window, pose);
            let size = bounds.size;
            let expected = if pose.is_landscape() {
                CGSize {
                    width: 1024.0,
                    height: 768.0,
                }
            } else {
                window.size
            };
            assert_eq!(size, expected);
            assert_eq!(center, CGPoint { x: 384.0, y: 512.0 });
            let y_flip = Matrix::<2>::y_flip();
            let angle = transform.b.atan2(transform.a);
            let composed = y_flip
                .multiply(&Matrix::z_rotation(pose.rotation_angle()))
                .multiply(&y_flip)
                .multiply(&Matrix::z_rotation(-angle));
            let [x, y] = composed.transform([0.25, 0.75]);
            assert!((x - 0.25).abs() < 1e-5 && (y - 0.75).abs() < 1e-5);
        }
    }
}
