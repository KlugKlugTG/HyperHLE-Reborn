/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CAEAGLLayer`.

use super::ca_layer::CALayerHostObject;
use crate::frameworks::core_graphics::cg_affine_transform::{
    CGAffineTransform, CGAffineTransformIdentity,
};
use crate::frameworks::core_graphics::{CGPoint, CGRect};
use crate::frameworks::foundation::ns_string;
use crate::mem::Mem;
use crate::objc::{id, msg, msg_class, nil, objc_classes, release, Class, ClassExports, ObjC};
use crate::Environment;

// MARK: - EAGLDrawable property key constants
//
// These are the keys apps put in the drawableProperties dictionary.
// We export them as static strings so other modules can reference them.
pub const kEAGLDrawablePropertyRetainedBacking: &str = "RetainedBacking";
pub const kEAGLDrawablePropertyColorFormat: &str = "ColorFormat";

// kEAGLColorFormat values
pub const kEAGLColorFormatRGBA8: &str = "RGBA8";
pub const kEAGLColorFormatRGB565: &str = "RGB565";
pub const kEAGLColorFormatSRGBA8: &str = "SRGBA8";

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation CAEAGLLayer: CALayer

// =========================================================================
// MARK: - EAGLDrawable protocol
// =========================================================================

- (id)drawableProperties { // NSDictionary<NSString*, id>*
    env.objc.borrow::<CALayerHostObject>(this).drawable_properties
}

- (())setDrawableProperties:(id)props { // NSDictionary<NSString*, id>*
    // Store a copy — matches Apple's behaviour.
    let old = env.objc.borrow::<CALayerHostObject>(this).drawable_properties;
    let new_props: id = if props != nil { msg![env; props copy] } else { nil };
    release(env, old);
    env.objc.borrow_mut::<CALayerHostObject>(this).drawable_properties = new_props;

    // Log the properties the app is requesting so rendering issues are
    // easier to diagnose.
    if new_props != nil {
        let retained_key = ns_string::get_static_str(env, kEAGLDrawablePropertyRetainedBacking);
        let format_key    = ns_string::get_static_str(env, kEAGLDrawablePropertyColorFormat);

        let retained_val: id = msg![env; new_props objectForKey:retained_key];
        let format_val:   id = msg![env; new_props objectForKey:format_key];

        let retained_str = if retained_val != nil {
            let b: bool = msg![env; retained_val boolValue];
            if b { "YES" } else { "NO" }
        } else {
            "(not set)"
        };

        let format_str = if format_val != nil {
            ns_string::to_rust_string(env, format_val).into_owned()
        } else {
            "(not set)".to_string()
        };

        log_dbg!(
            "CAEAGLLayer setDrawableProperties: retainedBacking={} colorFormat={}",
            retained_str, format_str
        );
    }
}

// =========================================================================
// MARK: - Convenience helpers (read individual drawable properties)
// =========================================================================

// Returns YES if the backing store should be retained after presentation.
// Corresponds to kEAGLDrawablePropertyRetainedBacking.
- (bool)_touchHLE_retainedBacking {
    let props = env.objc.borrow::<CALayerHostObject>(this).drawable_properties;
    if props == nil { return false; }
    let key: id = ns_string::get_static_str(env, kEAGLDrawablePropertyRetainedBacking);
    let val: id = msg![env; props objectForKey:key];
    if val == nil { return false; }
    msg![env; val boolValue]
}

// Returns the requested color format string, or "kEAGLColorFormatRGBA8"
// as the default if not specified.
- (id)_touchHLE_colorFormat { // NSString*
    let props = env.objc.borrow::<CALayerHostObject>(this).drawable_properties;
    if props != nil {
        let key: id = ns_string::get_static_str(env, kEAGLDrawablePropertyColorFormat);
        let val: id = msg![env; props objectForKey:key];
        if val != nil { return val; }
    }
    ns_string::get_static_str(env, kEAGLColorFormatRGBA8)
}

// =========================================================================
// MARK: - CALayer overrides
// =========================================================================

// CAEAGLLayer is always opaque by default (unlike plain CALayer).
- (id)init {
    let _: () = msg![env; this setOpaque:true];
    this
}

// MARK: - Scale / Retina Support

// Inherit contentsScale from CALayer. EAGL views start at 1x and
// opt into high resolution with setContentScaleFactor: or setContentsScale:.

- (id)initWithLayer:(id)layer {
    let _: () = msg![env; this setOpaque:true];
    // Copy drawable properties from the source layer if it is also a
    // CAEAGLLayer.
    let ca_eagl_class: Class = msg_class![env; CAEAGLLayer class];
    let is_eagl: bool = msg![env; layer isKindOfClass:ca_eagl_class];
    if is_eagl {
        let src_props = env.objc.borrow::<CALayerHostObject>(layer).drawable_properties;
        if src_props != nil {
            let copy: id = msg![env; src_props copy];
            env.objc.borrow_mut::<CALayerHostObject>(this).drawable_properties = copy;
        }
    }
    this
}

// Prevent the layer from being drawn by Core Animation — its contents are
// managed exclusively by EAGL/OpenGL ES.
- (())display {
    // No-op: the layer is presented via EAGLContext presentRenderBuffer:.
}

- (())drawInContext:(id)_ctx { // CGContextRef
    // No-op: CAEAGLLayer content comes from OpenGL ES, not Core Graphics.
}

// =========================================================================
// MARK: - Description
// =========================================================================

- (id)description {
    let host = env.objc.borrow::<CALayerHostObject>(this);
    let opaque = host.opaque;
    let has_props = host.drawable_properties != nil;
    let s = format!(
        "<CAEAGLLayer: {:?}; opaque={}; drawableProperties={}>",
        this,
        opaque,
        if has_props { "(set)" } else { "(nil)" }
    );
    let cstr = env.mem.alloc_and_write_cstr(s.as_bytes());
    msg_class![env; NSString stringWithUTF8String:cstr]
}

@end

};

// Zero-area UIKit layers do not cover the fullscreen EAGL surface.
fn layer_has_visible_area(hidden: bool, opacity: f32, bounds: CGRect) -> bool {
    !hidden && opacity > 0.0 && bounds.size.width > 0.0 && bounds.size.height > 0.0
}

fn layer_subtree_may_draw_pixels(
    objc: &ObjC,
    mem: &Mem,
    eagl_class: Class,
    layer: id,
    depth: usize,
) -> bool {
    const MAX_DEPTH: usize = 128;
    if depth >= MAX_DEPTH {
        return true;
    }
    let host = objc.borrow::<CALayerHostObject>(layer);
    if host.hidden {
        return false;
    }
    if !host.animations.is_empty() || !host.anonymous_animations.is_empty() {
        return true;
    }
    if host.opacity <= 0.0 {
        return false;
    }
    // A clear input-only view can sit above the drawable without forcing
    // readback. A pending display or an EAGL layer can produce pixels even
    // before it has a backing store.
    if layer_has_visible_area(host.hidden, host.opacity, host.bounds)
        && (host.needs_display
            || host.contents != nil
            || host.cg_context.is_some()
            || host.presented_pixels.is_some()
            || host.presented_directly
            || host.background_color.is_some_and(|color| color.a > 0.0)
            || host.background_pattern_cg_image != nil
            || host.border_width > 0.0
            || objc.class_is_subclass_of(ObjC::read_isa(layer, mem), eagl_class))
    {
        return true;
    }
    host.sublayers
        .iter()
        .any(|&child| layer_subtree_may_draw_pixels(objc, mem, eagl_class, child, depth + 1))
}

// Match composite_sublayers: max_by selects the last child on a tie.
// https://developer.apple.com/documentation/quartzcore/calayer/sublayers
// https://developer.apple.com/documentation/quartzcore/calayer/zposition
fn frontmost_visible_sublayer(
    objc: &ObjC,
    mem: &Mem,
    eagl_class: Class,
    layer: id,
) -> Option<id> {
    objc.borrow::<CALayerHostObject>(layer)
        .sublayers
        .iter()
        .copied()
        .filter(|&child| layer_subtree_may_draw_pixels(objc, mem, eagl_class, child, 0))
        .max_by(|&a, &b| CALayerHostObject::compare_z_position(objc, a, b))
}

// =========================================================================
// MARK: - find_fullscreen_eagl_layer
// =========================================================================

/// Layer transforms that can still be presented directly to the host window.
/// The only non-identity transform UIKit applies to a fullscreen app view in
/// our compatibility layer is the device-orientation rotation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum FullscreenLayerTransform {
    Identity,
    DeviceRotation,
}

fn nearly_equal(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn nearly_equal_transform(a: CGAffineTransform, b: CGAffineTransform) -> bool {
    let CGAffineTransform {
        a: aa,
        b: ab,
        c: ac,
        d: ad,
        tx: atx,
        ty: aty,
    } = a;
    let CGAffineTransform {
        a: ba,
        b: bb,
        c: bc,
        d: bd,
        tx: btx,
        ty: bty,
    } = b;
    const TOLERANCE: f32 = 1.0e-5;
    nearly_equal(aa, ba, TOLERANCE)
        && nearly_equal(ab, bb, TOLERANCE)
        && nearly_equal(ac, bc, TOLERANCE)
        && nearly_equal(ad, bd, TOLERANCE)
        && nearly_equal(atx, btx, TOLERANCE)
        && nearly_equal(aty, bty, TOLERANCE)
}

fn classify_fullscreen_layer_transform(
    transform: CGAffineTransform,
    orientation: crate::window::DeviceOrientation,
) -> Option<FullscreenLayerTransform> {
    if nearly_equal_transform(transform, CGAffineTransformIdentity) {
        return Some(FullscreenLayerTransform::Identity);
    }

    let angle = match orientation {
        crate::window::DeviceOrientation::Portrait => return None,
        crate::window::DeviceOrientation::PortraitUpsideDown => std::f32::consts::PI,
        // A landscape app can show up with either quarter turn: UIKit
        // interface orientations and device orientations use opposite
        // handedness, so an app that autorotates its root view for
        // `UIInterfaceOrientationLandscapeRight` produces a +90 degree matrix
        // while the device reports `LandscapeLeft`, and vice versa. Both are
        // just quarter turns of an otherwise full-screen layer. The direct
        // presenter combines the layer's actual rotation with the window's.
        crate::window::DeviceOrientation::LandscapeLeft
        | crate::window::DeviceOrientation::LandscapeRight => std::f32::consts::FRAC_PI_2,
    };
    (nearly_equal_transform(transform, CGAffineTransform::make_rotation(angle))
        || nearly_equal_transform(transform, CGAffineTransform::make_rotation(-angle)))
    .then_some(FullscreenLayerTransform::DeviceRotation)
}

fn fullscreen_frame_matches_screen(frame: CGRect, screen: CGRect) -> bool {
    let CGRect {
        origin: frame_origin,
        size: frame_size,
    } = frame;
    let CGRect {
        origin: screen_origin,
        size: screen_size,
    } = screen;
    // Rotating an integer-sized UIKit view can leave a few floating-point
    // ulps in `frame`; a hundredth of a point is far below a visible pixel.
    const TOLERANCE: f32 = 0.01;
    nearly_equal(frame_origin.x, screen_origin.x, TOLERANCE)
        && nearly_equal(frame_origin.y, screen_origin.y, TOLERANCE)
        && nearly_equal(frame_size.width, screen_size.width, TOLERANCE)
        && nearly_equal(frame_size.height, screen_size.height, TOLERANCE)
}

// A detached landscape view can have the right size in the root's local
// coordinates while covering only part of the portrait-native window.
fn fits_rotated_root(
    root: &CALayerHostObject,
    drawable: &CALayerHostObject,
    screen: CGRect,
    orientation: crate::window::DeviceOrientation,
) -> bool {
    use crate::window::DeviceOrientation::{LandscapeLeft, LandscapeRight};
    if !matches!(orientation, LandscapeLeft | LandscapeRight)
        || root.hidden
        || root.opacity != 1.0
        || !root.sublayers.is_empty()
        || classify_fullscreen_layer_transform(root.affine_transform, orientation)
            != Some(FullscreenLayerTransform::DeviceRotation)
        || !nearly_equal_transform(drawable.affine_transform, CGAffineTransformIdentity)
    {
        return false;
    }
    let root_frame = root.superlayer_to_layer_transform().apply_to_rect(root.bounds);
    let local_frame = drawable
        .superlayer_to_layer_transform()
        .apply_to_rect(drawable.bounds);
    fullscreen_frame_matches_screen(root_frame, screen)
        && fullscreen_frame_matches_screen(local_frame, root.bounds)
}

pub(crate) fn rotated_root_for_drawable(
    env: &Environment,
    window: id,
    drawable: id,
    screen: CGRect,
    view_class: Class,
) -> Option<id> {
    use crate::frameworks::uikit::ui_view::UIViewHostObject;
    let children = &env.objc.borrow::<UIViewHostObject>(window).subviews;
    let &[root] = children.as_slice() else {
        return None;
    };
    if crate::objc::ObjC::read_isa(root, &env.mem) != view_class {
        return None;
    }
    let layer = env.objc.borrow::<UIViewHostObject>(root).layer;
    fits_rotated_root(
        env.objc.borrow::<CALayerHostObject>(layer),
        env.objc.borrow::<CALayerHostObject>(drawable),
        screen,
        env.window.as_ref()?.current_rotation(),
    )
    .then_some(root)
}

/// `find_fullscreen_eagl_layer` is consulted on every compositor frame, so
/// the `FULLSCREEN-DIAG` lines (TOUCHHLE_TRACE_PRESENT=1) are rate-limited:
/// the first few rejections, then one every few seconds.
fn fullscreen_diag_should_log() -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    static CALLS: AtomicU32 = AtomicU32::new(0);
    if !crate::env_flag_cached!("TOUCHHLE_TRACE_PRESENT") {
        return false;
    }
    let calls = CALLS.fetch_add(1, Ordering::Relaxed);
    calls < 12 || calls % 600 == 0
}

/// If there is an opaque `CAEAGLLayer` that covers the entire screen, this
/// returns a pointer to it. Otherwise, it returns [nil].
pub fn find_fullscreen_eagl_layer(env: &mut Environment) -> id {
    if env.options.force_composition {
        return nil;
    }

    let window_count = env.framework_state.uikit.ui_view.ui_window.windows.len();
    let mut top_window = None;
    for index in (0..window_count).rev() {
        let window = env.framework_state.uikit.ui_view.ui_window.windows[index];
        if msg![env; window isHidden] {
            continue;
        }
        let layer: id = msg![env; window layer];
        let bounds = env.objc.borrow::<CALayerHostObject>(layer).bounds;
        if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
            top_window = Some(window);
            break;
        }
    }
    let Some(top_window) = top_window else {
        return nil;
    };

    let screen_bounds: CGRect = {
        let screen: id = msg_class![env; UIScreen mainScreen];
        msg![env; screen bounds]
    };

    let Some(orientation) = env.window.as_ref().map(|window| window.current_rotation()) else {
        return nil;
    };
    let mut layer: id = msg![env; top_window layer];
    // Accumulate each layer's local-to-superlayer transform so child EAGL
    // layers inside an autorotated root view are checked in screen space too.
    let mut parent_to_screen = CGAffineTransformIdentity;
    let mut saw_device_rotation = false;
    let eagl_class: Class = msg_class![env; CAEAGLLayer class];

    loop {
        // assert!(layer != nil);

        let (
            affine_transform,
            layer_bounds,
            superlayer_to_layer_transform,
            anchor_point,
            hidden,
            opacity,
        ) = {
            let host = env.objc.borrow::<CALayerHostObject>(layer);
            (
                host.affine_transform,
                host.bounds,
                host.superlayer_to_layer_transform(),
                host.anchor_point,
                host.hidden,
                host.opacity,
            )
        };
        let transform_kind = classify_fullscreen_layer_transform(affine_transform, orientation);
        let layer_to_screen = superlayer_to_layer_transform.concat(parent_to_screen);
        let layer_frame = layer_to_screen.apply_to_rect(CGRect {
            origin: layer_bounds.origin,
            size: layer_bounds.size,
        });

        // UIKit's iOS 5-style autorotation sets the root view's transform to
        // the device rotation, then resets its frame to the full-screen bounds.
        // Requiring an identity transform here made landscape EAGL views look
        // non-fullscreen, so `presentRenderbuffer:` fell back to glReadPixels
        // plus software Core Animation composition on every frame. Accept one
        // exact device-rotation transform, but only when the transformed frame
        // still covers the whole screen. The GPU presenter applies the
        // configured orientation compensation itself. Arbitrary transforms,
        // scaled views and nested/double rotations keep the safe compositor
        // path.
        let transform_is_usable = match transform_kind {
            Some(FullscreenLayerTransform::Identity) => true,
            Some(FullscreenLayerTransform::DeviceRotation) if !saw_device_rotation => {
                saw_device_rotation = true;
                true
            }
            _ => false,
        };
        if !fullscreen_frame_matches_screen(layer_frame, screen_bounds)
            || layer_bounds.origin != (CGPoint { x: 0.0, y: 0.0 })
            || anchor_point != (CGPoint { x: 0.5, y: 0.5 })
            || hidden
            || opacity != 1.0
            || !transform_is_usable
        {
            if fullscreen_diag_should_log() {
                log!(
                    "FULLSCREEN-DIAG layer {:?} rejected: frame={:?} screen={:?} frame_match={} bounds={:?} bounds_origin={:?} anchor={:?} hidden={} opacity={} transform={:?} sl2l={:?} orientation={:?} transform_kind={:?} transform_usable={}",
                    layer,
                    layer_frame,
                    screen_bounds,
                    fullscreen_frame_matches_screen(layer_frame, screen_bounds),
                    layer_bounds,
                    layer_bounds.origin,
                    anchor_point,
                    hidden,
                    opacity,
                    affine_transform,
                    superlayer_to_layer_transform,
                    orientation,
                    transform_kind,
                    transform_is_usable
                );
            }
            return nil;
        }

        parent_to_screen = layer_to_screen;
        if let Some(next) = frontmost_visible_sublayer(&env.objc, &env.mem, eagl_class, layer) {
            layer = next;
        } else {
            break;
        }
    }

    if !env.objc.borrow::<CALayerHostObject>(layer).opaque {
        if fullscreen_diag_should_log() {
            log!("FULLSCREEN-DIAG layer {:?} rejected: not opaque", layer);
        }
        return nil;
    }

    if !msg![env; layer isKindOfClass:eagl_class] {
        if fullscreen_diag_should_log() {
            log!("FULLSCREEN-DIAG layer {:?} rejected: not a CAEAGLLayer", layer);
        }
        return nil;
    }

    layer
}

#[cfg(test)]
mod fullscreen_layer_tests {
    use super::*;
    use crate::window::DeviceOrientation;

    #[test]
    fn accepts_identity_and_landscape_quarter_turns() {
        assert_eq!(
            classify_fullscreen_layer_transform(
                CGAffineTransformIdentity,
                DeviceOrientation::LandscapeLeft,
            ),
            Some(FullscreenLayerTransform::Identity),
        );
        // `UIInterfaceOrientation` and `UIDeviceOrientation` are mirror images,
        // so an app can arrive with either quarter turn for a given device
        // orientation.
        for orientation in [
            DeviceOrientation::LandscapeLeft,
            DeviceOrientation::LandscapeRight,
        ] {
            for angle in [std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2] {
                assert_eq!(
                    classify_fullscreen_layer_transform(
                        CGAffineTransform::make_rotation(angle),
                        orientation,
                    ),
                    Some(FullscreenLayerTransform::DeviceRotation),
                    "{orientation:?} should accept a {} degree layer rotation",
                    angle.to_degrees(),
                );
            }
        }
    }

    #[test]
    fn portrait_only_accepts_identity() {
        assert_eq!(
            classify_fullscreen_layer_transform(
                CGAffineTransform::make_rotation(std::f32::consts::FRAC_PI_2),
                DeviceOrientation::Portrait,
            ),
            None,
        );
        assert_eq!(
            classify_fullscreen_layer_transform(
                CGAffineTransform::make_rotation(std::f32::consts::PI),
                DeviceOrientation::PortraitUpsideDown,
            ),
            Some(FullscreenLayerTransform::DeviceRotation),
        );
    }

    #[test]
    fn rejects_transforms_that_change_fullscreen_coverage() {
        assert_eq!(
            classify_fullscreen_layer_transform(
                CGAffineTransform::make_rotation(std::f32::consts::FRAC_PI_4),
                DeviceOrientation::LandscapeLeft,
            ),
            None,
        );
        assert_eq!(
            classify_fullscreen_layer_transform(
                CGAffineTransform::make_scale(0.9, 1.0),
                DeviceOrientation::LandscapeLeft,
            ),
            None,
        );
        assert_eq!(
            classify_fullscreen_layer_transform(
                CGAffineTransform::make_translation(1.0, 0.0),
                DeviceOrientation::LandscapeLeft,
            ),
            None,
        );
    }

    #[test]
    fn autorotated_child_eagl_layer_covers_a_portrait_uikit_screen() {
        let screen = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 320.0,
                height: 568.0,
            },
        };
        let mut window_layer = CALayerHostObject::default();
        window_layer.bounds = screen;
        window_layer.position = CGPoint { x: 160.0, y: 284.0 };
        window_layer.anchor_point = CGPoint { x: 0.5, y: 0.5 };
        window_layer.affine_transform = CGAffineTransformIdentity;
        let window_to_screen = window_layer.superlayer_to_layer_transform();

        let mut root_view_layer = CALayerHostObject::default();
        root_view_layer.bounds = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 568.0,
                height: 320.0,
            },
        };
        root_view_layer.position = CGPoint { x: 160.0, y: 284.0 };
        root_view_layer.anchor_point = CGPoint { x: 0.5, y: 0.5 };
        root_view_layer.affine_transform =
            CGAffineTransform::make_rotation(-std::f32::consts::FRAC_PI_2);
        let root_view_to_screen = root_view_layer
            .superlayer_to_layer_transform()
            .concat(window_to_screen);

        let mut eagl_layer = CALayerHostObject::default();
        eagl_layer.bounds = root_view_layer.bounds;
        eagl_layer.position = CGPoint { x: 284.0, y: 160.0 };
        eagl_layer.anchor_point = CGPoint { x: 0.5, y: 0.5 };
        eagl_layer.affine_transform = CGAffineTransformIdentity;
        let eagl_to_parent = eagl_layer.superlayer_to_layer_transform();
        let eagl_to_screen = eagl_to_parent.concat(root_view_to_screen);
        let eagl_bounds = eagl_layer.bounds;
        let eagl_bounds_rect = CGRect {
            origin: eagl_bounds.origin,
            size: eagl_bounds.size,
        };
        let local_frame = eagl_to_parent.apply_to_rect(eagl_bounds_rect);
        let screen_frame = eagl_to_screen.apply_to_rect(eagl_bounds_rect);

        assert_eq!(
            classify_fullscreen_layer_transform(
                root_view_layer.affine_transform,
                DeviceOrientation::LandscapeLeft,
            ),
            Some(FullscreenLayerTransform::DeviceRotation),
        );
        assert_eq!(
            classify_fullscreen_layer_transform(
                eagl_layer.affine_transform,
                DeviceOrientation::LandscapeLeft,
            ),
            Some(FullscreenLayerTransform::Identity),
        );
        assert!(!fullscreen_frame_matches_screen(local_frame, screen));
        assert!(fullscreen_frame_matches_screen(screen_frame, screen));

        root_view_layer.opacity = 1.0;
        let fits = |root: &CALayerHostObject, orientation| {
            fits_rotated_root(root, &eagl_layer, screen, orientation)
        };
        assert!(fits(&root_view_layer, DeviceOrientation::LandscapeLeft));
        assert!(!fits(&root_view_layer, DeviceOrientation::Portrait));
        root_view_layer.hidden = true;
        assert!(!fits(&root_view_layer, DeviceOrientation::LandscapeLeft));
        root_view_layer.hidden = false;
        root_view_layer.position.x = 100.0;
        assert!(!fits(&root_view_layer, DeviceOrientation::LandscapeLeft));
    }

    #[test]
    fn rejects_frames_that_do_not_cover_the_screen() {
        let screen = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 320.0,
                height: 568.0,
            },
        };
        let almost_fullscreen = CGRect {
            origin: CGPoint { x: -0.002, y: 0.003 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 320.001,
                height: 567.999,
            },
        };
        let partial = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 319.0,
                height: 568.0,
            },
        };

        assert!(fullscreen_frame_matches_screen(almost_fullscreen, screen));
        assert!(!fullscreen_frame_matches_screen(partial, screen));
    }
}

#[cfg(test)]
mod layer_visibility_tests {
    use super::*;

    #[test]
    fn visible_overlays_prevent_direct_presentation_in_compositor_order() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(0x1000);
        let mut objc = ObjC::new();
        objc.register_host_selectors(&mut mem);
        let class = objc.get_known_class("CALayer", &mut mem);
        let eagl = objc.get_known_class("CAEAGLLayer", &mut mem);
        let mut host = CALayerHostObject::default();
        host.opacity = 1.0;
        host.bounds.size.width = 320.0;
        host.bounds.size.height = 480.0;
        let gl = objc.alloc_object(eagl, Box::new(host.clone()), &mut mem);
        let overlay = objc.alloc_object(class, Box::new(host.clone()), &mut mem);
        host.sublayers = vec![gl, overlay];
        let root = objc.alloc_object(class, Box::new(host), &mut mem);
        let front = |objc: &ObjC| frontmost_visible_sublayer(objc, &mem, eagl, root).unwrap();
        assert_eq!(front(&objc), gl);
        objc.borrow_mut::<CALayerHostObject>(overlay).needs_display = true;
        assert_eq!(front(&objc), overlay);
        objc.borrow_mut::<CALayerHostObject>(gl).z_position = 1.0;
        assert_eq!(front(&objc), gl);
        objc.borrow_mut::<CALayerHostObject>(overlay).z_position = 2.0;
        assert_eq!(front(&objc), overlay);
        objc.borrow_mut::<CALayerHostObject>(overlay).hidden = true;
        assert_eq!(front(&objc), gl);
        objc.borrow_mut::<CALayerHostObject>(overlay).hidden = false;
        objc.borrow_mut::<CALayerHostObject>(overlay).opacity = 0.0;
        assert_eq!(front(&objc), gl);
    }

    #[test]
    fn treats_zero_sized_and_invisible_layers_as_non_occluding() {
        let no_bounds = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 0.0,
                height: 480.0,
            },
        };
        let fullscreen = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: crate::frameworks::core_graphics::CGSize {
                width: 320.0,
                height: 480.0,
            },
        };

        assert!(!layer_has_visible_area(false, 1.0, no_bounds));
        assert!(!layer_has_visible_area(true, 1.0, fullscreen));
        assert!(!layer_has_visible_area(false, 0.0, fullscreen));
        assert!(layer_has_visible_area(false, 1.0, fullscreen));
    }
}

/// Rotation, in radians, that Core Animation applies to `layer` on its way to
/// the screen: the `affineTransform` rotations of the layer itself and of every
/// ancestor up to the window, added together.
///
/// `presentRenderbuffer:` normally hands the frame to the compositor, which
/// applies these transforms for us. The GPU presenter bypasses the compositor
/// and draws the renderbuffer straight into the window, so it has to apply the
/// same rotation; without it, an app that lets UIKit autorotate its root view
/// (all iOS 5-style landscape games) is presented a quarter turn out.
pub fn layer_screen_rotation(env: &mut Environment, layer: id) -> f32 {
    let mut rotation = 0.0;
    let mut current = layer;
    while current != nil {
        let (transform, superlayer) = {
            let host = env.objc.borrow::<CALayerHostObject>(current);
            (host.affine_transform, host.superlayer)
        };
        rotation += transform.b.atan2(transform.a);
        current = superlayer;
    }
    snap_to_quarter_turn(rotation)
}

/// Snaps float noise onto the nearest quarter turn. Autorotation produces
/// matrices like `{ a: -4.371139e-8, b: 1.0 }`, whose `atan2` is 1.5707965
/// rather than exactly PI/2; presenting with that residue resamples the frame
/// and makes it soft.
fn snap_to_quarter_turn(rotation: f32) -> f32 {
    let quarter = std::f32::consts::FRAC_PI_2;
    let snapped = (rotation / quarter).round() * quarter;
    if (rotation - snapped).abs() < 1e-3 {
        snapped
    } else {
        rotation
    }
}

#[cfg(test)]
mod layer_rotation_tests {
    use super::*;

    #[test]
    fn snaps_quarter_turn_float_noise() {
        let quarter = std::f32::consts::FRAC_PI_2;
        // Autorotation leaves a little noise in the transform, so the
        // accumulated angle lands just beside a quarter turn.
        assert_eq!(snap_to_quarter_turn(quarter + 1e-6), quarter);
        assert_eq!(snap_to_quarter_turn(-quarter - 1e-6), -quarter);
        assert_eq!(
            snap_to_quarter_turn(std::f32::consts::PI + 1e-6),
            std::f32::consts::PI
        );
        assert_eq!(snap_to_quarter_turn(0.0), 0.0);
        // A rotation that is not a quarter turn is passed through untouched.
        assert_eq!(snap_to_quarter_turn(0.3), 0.3);
    }
}

// =========================================================================
// MARK: - Pixel buffer helpers (used by EAGLContext)
// =========================================================================

/// Takes the pixel buffer out of the layer so it can be refilled by
/// `EAGLContext presentRenderBuffer:`. Pass the buffer back via
/// [present_pixels] once it is filled.
pub fn get_pixels_vec_for_presenting(env: &mut Environment, layer: id) -> Vec<u8> {
    env.objc
        .borrow_mut::<CALayerHostObject>(layer)
        .presented_pixels
        .take()
        .map(|(vec, _w, _h)| vec)
        .unwrap_or_default()
}

/// Clears pixels previously presented by a movie player view.
pub fn clear_presented_pixels(env: &mut Environment, layer: id) {
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(layer);
    host_obj.presented_pixels = None;
    host_obj.presented_directly = false;
    host_obj.gles_texture_is_up_to_date = false;
}

/// Records that `EAGLContext presentRenderbuffer:` presented this layer's
/// drawable directly to the window, bypassing `presented_pixels`.
pub fn mark_presented_directly(env: &mut Environment, layer: id) {
    env.objc
        .borrow_mut::<CALayerHostObject>(layer)
        .presented_directly = true;
}

/// Stores the new rendered frame in the layer and marks the GLES texture as
/// stale. Data must be in RGBA8 format.
pub fn present_pixels(env: &mut Environment, layer: id, pixels: Vec<u8>, width: u32, height: u32) {
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(layer);
    host_obj.presented_pixels = Some((pixels, width, height));
    host_obj.gles_texture_is_up_to_date = false;
}

/// Returns whether the layer's backing store should be retained after
/// presentation (i.e. `kEAGLDrawablePropertyRetainedBacking` is YES).
/// Convenience wrapper for use by `EAGLContext`.
pub fn is_retained_backing(env: &mut Environment, layer: id) -> bool {
    msg![env; layer _touchHLE_retainedBacking]
}

/// Returns the drawable's pixel width (from the presented pixel buffer if
/// available, otherwise from the layer's bounds).
pub fn drawable_width(env: &mut Environment, layer: id) -> u32 {
    let host = env.objc.borrow::<CALayerHostObject>(layer);
    if let Some((_, w, _)) = host.presented_pixels {
        return w;
    }
    host.bounds.size.width as u32
}

/// Returns the drawable's pixel height.
pub fn drawable_height(env: &mut Environment, layer: id) -> u32 {
    let host = env.objc.borrow::<CALayerHostObject>(layer);
    if let Some((_, _, h)) = host.presented_pixels {
        return h;
    }
    host.bounds.size.height as u32
}
