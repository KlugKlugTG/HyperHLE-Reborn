/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//!
//! `CALayer`.

use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_animation::ca_transaction;
use crate::frameworks::core_animation::ca_transform3d::{CATransform3D, CATransform3DIdentity};
use crate::frameworks::core_foundation::time::CFTimeInterval;
use crate::frameworks::core_graphics::cg_affine_transform::{
    CGAffineTransform, CGAffineTransformIdentity,
};
use crate::frameworks::core_graphics::cg_bitmap_context::{
    self, CGBitmapContextCreate, CGBitmapContextCreateImage,
    CGBitmapContextGetHeight, CGBitmapContextGetWidth,
};
use crate::frameworks::core_graphics::cg_color::{CGColorHostObject, CGColorRef};
use crate::frameworks::core_graphics::cg_color_space::CGColorSpaceCreateDeviceRGB;
use crate::frameworks::core_graphics::cg_context::{
    draw_image_from_top_left, CGContextClearRect, CGContextClipToRect, CGContextConcatCTM,
    CGContextDrawImage, CGContextFillRect, CGContextRef, CGContextRelease, CGContextRestoreGState,
    CGContextSaveGState, CGContextScaleCTM, CGContextSetRGBFillColor, CGContextTranslateCTM,
};
use crate::frameworks::core_graphics::cg_image::{
    kCGImageAlphaNoneSkipFirst, kCGImageAlphaPremultipliedLast, kCGImageByteOrder32Big,
    kCGImageByteOrder32Little,
};
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::{self, get_static_str, to_rust_string};
use crate::matrix::Matrix;
use crate::mem::{GuestUSize, Ptr};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    ObjC,
};
use crate::{msg_super, Environment};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default, PartialEq)]
pub(crate) struct CALayerHostObject {
    // CAMetalLayer storage (Metal presentation path). Kept on the layer host
    // object so CALayer subclasses keep working with the CoreAnimation
    // machinery instead of carrying a foreign host object type.
    pub(crate) metal_device: id,
    pub(crate) metal_pixel_format: GuestUSize,
    pub(crate) metal_drawable_size: CGSize,
    pub(crate) metal_framebuffer_only: bool,
    delegate: id,
    pub(super) sublayers: Vec<id>,
    pub(super) superlayer: id,
    pub(super) bounds: CGRect,
    pub(super) position: CGPoint,
    pub(super) z_position: CGFloat, // <-- ДОБАВЛЕНО СВОЙСТВО Z-POSITION
    pub(super) anchor_point: CGPoint,
    anchor_point_z: CGFloat,
    pub(super) double_sided: bool,
    pub(super) preserves_3d: bool,
    pub(super) masks_to_bounds: bool,
    pub(super) affine_transform: CGAffineTransform,
    /// The full 3D transform. The 2D geometry APIs use `affine_transform`.
    pub(super) transform_3d: CATransform3D,
    /// `CALayer.sublayerTransform` — a transform applied to the layer's
    /// sublayers when they are rendered. Defaults to the identity matrix.
    pub(super) sublayer_transform: CATransform3D,
    pub(super) hidden: bool,
    pub(super) opaque: bool,
    pub(super) opacity: f32,
    pub(super) background_color: Option<CGColorHostObject>,
    /// CGImageRef for pattern backgrounds (set via colorWithPatternImage:)
    pub(super) background_pattern_cg_image: id,
    pub(super) background_pattern_gles_texture: Option<crate::gles::gles11_raw::types::GLuint>,
    pub(super) corner_radius: CGFloat,
    pub(super) border_width: CGFloat,
    pub(super) border_color: Option<CGColorHostObject>,
    pub(super) needs_display: bool,
    display_when_sized: bool,
    pub(super) needs_display_on_bounds_change: bool,
    pub(super) contents: id,
    pub(super) drawable_properties: id,
    style: id,
    pub(super) presented_pixels: Option<(Vec<u8>, u32, u32)>,
    /// Set once `presentRenderbuffer:` has drawn this layer's drawable
    /// straight to the window (GPU present path). That path never fills
    /// `presented_pixels`, but the compositor still needs to know the layer
    /// is live so it doesn't composite over (and swap away) the game's frames.
    pub(super) presented_directly: bool,
    pub(super) cg_context: Option<CGContextRef>,
    pub(super) gles_texture: Option<crate::gles::gles11_raw::types::GLuint>,
    pub(super) gles_texture_is_up_to_date: bool,
    /// Dimensions of the storage currently allocated for `gles_texture`, so
    /// the compositor can update it in place (`glTexSubImage2D`) rather than
    /// reallocating it (`glTexImage2D`) whenever the contents change.
    pub(super) gles_texture_size: Option<(u32, u32)>,
    pub(super) animations: HashMap<String, id>,
    pub(super) anonymous_animations: HashSet<id>,
    pub(super) name: Option<String>,
    pub(super) mask: id,
    /// `contentsGravity` — one of the `kCAGravity*` strings. Defaults to
    /// `"resize"` per Apple's CALayer documentation:
    /// <https://developer.apple.com/documentation/quartzcore/calayer/1410933-contentsgravity>
    pub(super) contents_gravity: String,
    /// `contentsRect` — sub-rectangle of the contents to draw, normalized
    /// (`[0..1]`). Defaults to the unit rectangle `(0,0,1,1)`.
    /// <https://developer.apple.com/documentation/quartzcore/calayer/1410893-contentsrect>
    pub(super) contents_rect: CGRect,
    /// `edgeAntialiasingMask` — bitmask of `CAEdgeAntialiasingMask` edges
    /// (left/right/top/bottom). Stored verbatim so the property
    /// round-trips through `-[CALayer edgeAntialiasingMask]`.
    /// <https://developer.apple.com/documentation/quartzcore/calayer/1410868-edgeantialiasingmask>
    pub(super) edge_antialiasing_mask: u32,
    /// `minificationFilter` / `magnificationFilter` — one of
    /// `kCAFilterLinear` / `kCAFilterNearest` / `kCAFilterTrilinear`.
    /// Defaults to `kCAFilterLinear` per Apple's CALayer reference.
    pub(super) minification_filter: String,
    pub(super) magnification_filter: String,
    /// `minificationFilterBias` — accepted for round-tripping. Defaults
    /// to 0.0 per Apple's docs.
    pub(super) minification_filter_bias: f32,
    /// Whether implicit animations are enabled for property changes on this
    /// layer. UIView-backing layers disable this; standalone CALayers enable
    /// it. TODO: Remove once CAActions are implemented.
    /// `-[CALayer contentsScale]` — multiplier from layer points to backing
    /// pixels. Real iOS defaults a layer backing a view to the view's
    /// `contentScaleFactor`, which in turn defaults to the screen's scale.
    /// EAGL (`renderbufferStorage:fromDrawable:`) derives the renderbuffer
    /// size from `bounds * contentsScale`, so this must round-trip for
    /// retina-aware apps to allocate correctly-sized buffers.
    pub(crate) contents_scale: CGFloat,
    pub(super) use_implicit_animations: bool,
}
impl HostObject for CALayerHostObject {}

impl CALayerHostObject {
    /// `None` if the layer itself shows nothing (its sublayers may), otherwise
    /// whether it covers everything behind it.
    pub(crate) fn coverage(&self) -> Option<bool> {
        let background = self.background_color.as_ref().map_or(0.0, |c| c.a) * self.opacity;
        let shows = background > 0.01
            || (self.opacity > 0.01
                && (self.contents != nil
                    || self.cg_context.is_some()
                    || self.background_pattern_cg_image != nil));
        shows.then_some(background >= 0.99)
    }

    // UIView starts opaque. An explicit translucent background still
    // needs alpha for the parts of drawRect: left clear by the guest.
    // https://developer.apple.com/documentation/uikit/uiview/clearscontextbeforedrawing
    fn can_discard_drawing_alpha(&self) -> bool {
        self.opaque && self.background_color.is_none_or(|color| color.a == 1.0)
    }

    /// A number in the geometry of the layer, by its key path. The structures
    /// themselves have no key-value coding.
    /// <https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/Key-ValueCodingExtensions/Key-ValueCodingExtensions.html>
    pub(super) fn geometry_field(&self, path: &str) -> Option<CGFloat> {
        if let Some(name) = path.strip_prefix("transform.") {
            return self.transform_3d.field(name);
        }
        Some(match path {
            "position.x" => self.position.x,
            "position.y" => self.position.y,
            "anchorPoint.x" => self.anchor_point.x,
            "anchorPoint.y" => self.anchor_point.y,
            "bounds.origin.x" => self.bounds.origin.x,
            "bounds.origin.y" => self.bounds.origin.y,
            "bounds.size.width" => self.bounds.size.width,
            "bounds.size.height" => self.bounds.size.height,
            "zPosition" => self.z_position,
            _ => return None,
        })
    }

    /// Changes only the stored value.
    pub(super) fn set_geometry_field(&mut self, path: &str, value: CGFloat) {
        if let Some(name) = path.strip_prefix("transform.") {
            if let Some(transform) = self.transform_3d.with_field(name, value) {
                self.transform_3d = transform;
                self.affine_transform = transform.to_affine();
            }
            return;
        }
        match path {
            "position.x" => self.position.x = value,
            "position.y" => self.position.y = value,
            "anchorPoint.x" => self.anchor_point.x = value,
            "anchorPoint.y" => self.anchor_point.y = value,
            "bounds.origin.x" => self.bounds.origin.x = value,
            "bounds.origin.y" => self.bounds.origin.y = value,
            "bounds.size.width" => self.bounds.size.width = value,
            "bounds.size.height" => self.bounds.size.height = value,
            "zPosition" => self.z_position = value,
            _ => (),
        }
    }

    /// The paths of the numbers that the value for a key path consists of.
    pub(super) fn geometry_fields(path: &str) -> Vec<&str> {
        match path {
            "transform.translation" => vec!["transform.translation.x", "transform.translation.y"],
            "bounds.origin" => vec!["bounds.origin.x", "bounds.origin.y"],
            "bounds.size" => vec!["bounds.size.width", "bounds.size.height"],
            _ => vec![path],
        }
    }

    pub(super) fn compare_z_position(objc: &ObjC, a: id, b: id) -> std::cmp::Ordering {
        let z_a = objc.borrow::<Self>(a).z_position;
        let z_b = objc.borrow::<Self>(b).z_position;
        z_a.partial_cmp(&z_b).unwrap_or(std::cmp::Ordering::Equal)
    }


    /// Snapshot render state without copying an entire EAGL readback frame.
    /// Pixel uploads invalidate gles_texture_is_up_to_date; forced EAGL
    /// presentations always draw, even when the geometry stays the same.
    pub(super) fn composition_snapshot(&mut self) -> Self {
        let pixels = self.presented_pixels.take();
        let mut snapshot = self.clone();
        if let Some((_, width, height)) = &pixels {
            snapshot.presented_pixels = Some((Vec::new(), *width, *height));
        }
        self.presented_pixels = pixels;
        snapshot
    }

    pub(super) fn delegate_for_debug(&self) -> id {
        self.delegate
    }
    // CAMetalLayer helpers: metal.rs lives in a sibling module tree, so it
    // cannot reach the pub(super) fields directly. Route frame/bounds access
    // through these methods.
    pub(crate) fn get_bounds_frame(&self) -> CGRect {
        self.bounds
    }
    pub(crate) fn set_bounds_metal(&mut self, bounds: CGRect) {
        self.bounds = bounds;
    }
    pub(crate) fn set_frame_metal(&mut self, frame: CGRect) {
        self.bounds = frame;
    }
    pub(super) fn superlayer_to_layer_transform(&self) -> CGAffineTransform {
        CGAffineTransform::make_translation(-self.bounds.origin.x, -self.bounds.origin.y)
            .concat(CGAffineTransform::make_translation(
                -self.bounds.size.width * self.anchor_point.x,
                -self.bounds.size.height * self.anchor_point.y,
            ))
            .concat(self.affine_transform)
            .concat(CGAffineTransform::make_translation(
                self.position.x,
                self.position.y,
            ))
    }

    pub(super) fn compositing_transform(&self) -> Matrix<4> {
        let (x, y, z) = self.anchor_position();
        let mut transform = self.transform_3d;
        let affine = self.affine_transform;
        // The presentation layer may have animated affine values.
        (transform.m11, transform.m12) = (affine.a, affine.b);
        (transform.m21, transform.m22) = (affine.c, affine.d);
        (transform.m41, transform.m42) = (affine.tx, affine.ty);
        Matrix::translate_3d(-x, -y, -z)
            .multiply(&transform.into())
            .multiply(&Matrix::translate_3d(self.position.x, self.position.y, self.z_position))
    }

    fn anchor_position(&self) -> (CGFloat, CGFloat, CGFloat) {
        (
            self.bounds.origin.x + self.bounds.size.width * self.anchor_point.x,
            self.bounds.origin.y + self.bounds.size.height * self.anchor_point.y,
            self.anchor_point_z,
        )
    }

    pub(super) fn compositing_sublayer_transform(&self) -> Matrix<4> {
        let (x, y, z) = self.anchor_position();
        Matrix::translate_3d(-x, -y, -z)
            .multiply(&self.sublayer_transform.into())
            .multiply(&Matrix::translate_3d(x, y, z))
    }
}

/// Set a CGImage as the tiled background pattern for this layer.
/// Called from UIView when a pattern-based UIColor is set as backgroundColor.
pub fn set_background_pattern_cg_image(env: &mut Environment, layer: id, cg_image: id) {
    use crate::objc::{release, retain};
    retain(env, cg_image);
    let old = env
        .objc
        .borrow::<CALayerHostObject>(layer)
        .background_pattern_cg_image;
    release(env, old);
    env.objc
        .borrow_mut::<CALayerHostObject>(layer)
        .background_pattern_cg_image = cg_image;
}

pub const kCAFilterLinear: &str = "kCAFilterLinear";
pub const kCAFilterNearest: &str = "kCAFilterNearest";
pub const kCAFilterTrilinear: &str = "kCAFilterTrilinear";
pub const kCAGravityCenter: &str = "center";
// Apple QuartzCore framework — `CALayer.h` declares these as
// `CA_EXTERN NSString * const kCAGravity*` strings. The literal values
// match what real Core Animation uses internally and what `isEqual:`
// comparisons on the contentsGravity property test against.
pub const kCAGravityResize: &str = "resize";
pub const kCAGravityResizeAspect: &str = "resizeAspect";
pub const kCAGravityResizeAspectFill: &str = "resizeAspectFill";
pub const kCAGravityTop: &str = "top";
pub const kCAGravityBottom: &str = "bottom";
pub const kCAGravityLeft: &str = "left";
pub const kCAGravityRight: &str = "right";
pub const kCAGravityTopLeft: &str = "topLeft";
pub const kCAGravityTopRight: &str = "topRight";
pub const kCAGravityBottomLeft: &str = "bottomLeft";
pub const kCAGravityBottomRight: &str = "bottomRight";

/// Where a layer's `contents` of `size` (in points) are drawn within its
/// `bounds` for a `contentsGravity` value. Unknown values behave like the
/// default, `kCAGravityResize`.
///
/// Apple: "The naming of contents gravity constants is based on the
/// direction of the vertical axis": with `contentsAreFlipped` NO, `top`
/// aligns to the maximum-Y edge, which on iOS is the bottom of the screen.
/// <https://developer.apple.com/documentation/quartzcore/calayer/1410933-contentsgravity>
pub(crate) fn contents_rect_for_gravity(gravity: &str, bounds: CGRect, size: CGSize) -> CGRect {
    let (bw, bh) = (bounds.size.width, bounds.size.height);
    let (w, h) = match gravity {
        kCAGravityResizeAspect | kCAGravityResizeAspectFill
            if size.width > 0.0 && size.height > 0.0 =>
        {
            let fit_x = bw / size.width;
            let fit_y = bh / size.height;
            let scale = if gravity == kCAGravityResizeAspect {
                fit_x.min(fit_y)
            } else {
                fit_x.max(fit_y)
            };
            (size.width * scale, size.height * scale)
        }
        kCAGravityCenter
        | kCAGravityTop
        | kCAGravityBottom
        | kCAGravityLeft
        | kCAGravityRight
        | kCAGravityTopLeft
        | kCAGravityTopRight
        | kCAGravityBottomLeft
        | kCAGravityBottomRight => (size.width, size.height),
        _ => return bounds,
    };
    let x = match gravity {
        kCAGravityLeft | kCAGravityTopLeft | kCAGravityBottomLeft => 0.0,
        kCAGravityRight | kCAGravityTopRight | kCAGravityBottomRight => bw - w,
        _ => (bw - w) / 2.0,
    };
    let y = match gravity {
        kCAGravityBottom | kCAGravityBottomLeft | kCAGravityBottomRight => 0.0,
        kCAGravityTop | kCAGravityTopLeft | kCAGravityTopRight => bh - h,
        _ => (bh - h) / 2.0,
    };
    CGRect {
        origin: CGPoint {
            x: bounds.origin.x + x,
            y: bounds.origin.y + y,
        },
        size: CGSize {
            width: w,
            height: h,
        },
    }
}

// CAShapeLayer line cap / line join constants. Apple's QuartzCore
// headers (`CAShapeLayer.h`) declare these as
// `CA_EXTERN NSString * const kCALineCap*` / `kCALineJoin*`. The literal
// values are the same strings the framework uses internally and the
// ones that `-[CAShapeLayer setLineCap:]` and similar setters compare
// against with `-[NSString isEqualToString:]`.
//
// References:
// * Apple [`CAShapeLayer.lineCap`](https://developer.apple.com/documentation/quartzcore/cashapelayer/1521905-linecap)
// * Apple [`CAShapeLayer.lineJoin`](https://developer.apple.com/documentation/quartzcore/cashapelayer/1521918-linejoin)
// * Apple [`CAShapeLayer.fillRule`](https://developer.apple.com/documentation/quartzcore/cashapelayer/1522146-fillrule)
pub const kCALineCapButt: &str = "butt";
pub const kCALineCapRound: &str = "round";
pub const kCALineCapSquare: &str = "square";
pub const kCALineJoinMiter: &str = "miter";
pub const kCALineJoinRound: &str = "round";
pub const kCALineJoinBevel: &str = "bevel";
pub const kCAFillRuleNonZero: &str = "non-zero";
pub const kCAFillRuleEvenOdd: &str = "even-odd";

// CATransition types / subtypes. From `CATransition.h`. Used by
// `setType:` / `setSubtype:` on CATransition.
pub const kCATransitionFade: &str = "fade";
pub const kCATransitionMoveIn: &str = "moveIn";
pub const kCATransitionPush: &str = "push";
pub const kCATransitionReveal: &str = "reveal";
pub const kCATransitionFromRight: &str = "fromRight";
pub const kCATransitionFromLeft: &str = "fromLeft";
pub const kCATransitionFromTop: &str = "fromTop";
pub const kCATransitionFromBottom: &str = "fromBottom";

// CAValueFunction names. From `CAValueFunction.h`. These identify
// channel-component functions used when binding scalar animations to
// matrix transform components (e.g. `rotation.x`, `translation.y`).
pub const kCAValueFunctionRotateX: &str = "rotateX";
pub const kCAValueFunctionRotateY: &str = "rotateY";
pub const kCAValueFunctionRotateZ: &str = "rotateZ";
pub const kCAValueFunctionScale: &str = "scale";
pub const kCAValueFunctionScaleX: &str = "scaleX";
pub const kCAValueFunctionScaleY: &str = "scaleY";
pub const kCAValueFunctionScaleZ: &str = "scaleZ";
pub const kCAValueFunctionTranslate: &str = "translate";
pub const kCAValueFunctionTranslateX: &str = "translateX";
pub const kCAValueFunctionTranslateY: &str = "translateY";
pub const kCAValueFunctionTranslateZ: &str = "translateZ";

// CALayer action key constants. From `CALayer.h`. Apps look up implicit
// animations under these keys in a layer's `actions` dictionary (or via
// `-[CALayer actionForKey:]`). The string values are exactly the key names.
pub const kCAOnOrderIn: &str = "onOrderIn";
pub const kCAOnOrderOut: &str = "onOrderOut";

pub const CONSTANTS: ConstantExports = &[
    ("_kCAFilterLinear", HostConstant::NSString(kCAFilterLinear)),
    (
        "_kCAFilterNearest",
        HostConstant::NSString(kCAFilterNearest),
    ),
    (
        "_kCAFilterTrilinear",
        HostConstant::NSString(kCAFilterTrilinear),
    ),
    (
        "_kCAGravityCenter",
        HostConstant::NSString(kCAGravityCenter),
    ),
    (
        "_kCAGravityResize",
        HostConstant::NSString(kCAGravityResize),
    ),
    (
        "_kCAGravityResizeAspect",
        HostConstant::NSString(kCAGravityResizeAspect),
    ),
    (
        "_kCAGravityResizeAspectFill",
        HostConstant::NSString(kCAGravityResizeAspectFill),
    ),
    ("_kCAGravityTop", HostConstant::NSString(kCAGravityTop)),
    (
        "_kCAGravityBottom",
        HostConstant::NSString(kCAGravityBottom),
    ),
    ("_kCAGravityLeft", HostConstant::NSString(kCAGravityLeft)),
    ("_kCAGravityRight", HostConstant::NSString(kCAGravityRight)),
    (
        "_kCAGravityTopLeft",
        HostConstant::NSString(kCAGravityTopLeft),
    ),
    (
        "_kCAGravityTopRight",
        HostConstant::NSString(kCAGravityTopRight),
    ),
    (
        "_kCAGravityBottomLeft",
        HostConstant::NSString(kCAGravityBottomLeft),
    ),
    (
        "_kCAGravityBottomRight",
        HostConstant::NSString(kCAGravityBottomRight),
    ),
    ("_kCALineCapButt", HostConstant::NSString(kCALineCapButt)),
    ("_kCALineCapRound", HostConstant::NSString(kCALineCapRound)),
    (
        "_kCALineCapSquare",
        HostConstant::NSString(kCALineCapSquare),
    ),
    (
        "_kCALineJoinMiter",
        HostConstant::NSString(kCALineJoinMiter),
    ),
    (
        "_kCALineJoinRound",
        HostConstant::NSString(kCALineJoinRound),
    ),
    (
        "_kCALineJoinBevel",
        HostConstant::NSString(kCALineJoinBevel),
    ),
    (
        "_kCAFillRuleNonZero",
        HostConstant::NSString(kCAFillRuleNonZero),
    ),
    (
        "_kCAFillRuleEvenOdd",
        HostConstant::NSString(kCAFillRuleEvenOdd),
    ),
    ("_kCAOnOrderIn", HostConstant::NSString(kCAOnOrderIn)),
    ("_kCAOnOrderOut", HostConstant::NSString(kCAOnOrderOut)),
    (
        "_kCAValueFunctionRotateX",
        HostConstant::NSString(kCAValueFunctionRotateX),
    ),
    (
        "_kCAValueFunctionRotateY",
        HostConstant::NSString(kCAValueFunctionRotateY),
    ),
    (
        "_kCAValueFunctionRotateZ",
        HostConstant::NSString(kCAValueFunctionRotateZ),
    ),
    (
        "_kCAValueFunctionScale",
        HostConstant::NSString(kCAValueFunctionScale),
    ),
    (
        "_kCAValueFunctionScaleX",
        HostConstant::NSString(kCAValueFunctionScaleX),
    ),
    (
        "_kCAValueFunctionScaleY",
        HostConstant::NSString(kCAValueFunctionScaleY),
    ),
    (
        "_kCAValueFunctionScaleZ",
        HostConstant::NSString(kCAValueFunctionScaleZ),
    ),
    (
        "_kCAValueFunctionTranslate",
        HostConstant::NSString(kCAValueFunctionTranslate),
    ),
    (
        "_kCAValueFunctionTranslateX",
        HostConstant::NSString(kCAValueFunctionTranslateX),
    ),
    (
        "_kCAValueFunctionTranslateY",
        HostConstant::NSString(kCAValueFunctionTranslateY),
    ),
    (
        "_kCAValueFunctionTranslateZ",
        HostConstant::NSString(kCAValueFunctionTranslateZ),
    ),
];
pub(super) fn alloc_layer(env: &mut Environment, class: id) -> id {
    let host_object = Box::new(CALayerHostObject {
        metal_device: nil,
        metal_pixel_format: 0,
        metal_drawable_size: CGSize {
            width: 0.0,
            height: 0.0,
        },
        metal_framebuffer_only: false,
        delegate: nil,
        sublayers: Vec::new(),
        superlayer: nil,
        bounds: CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 0.0, height: 0.0 }
        },
        position: CGPoint { x: 0.0, y: 0.0 },
        z_position: 0.0, // <-- ИНИЦИАЛИЗАЦИЯ Z-POSITION
        anchor_point: CGPoint { x: 0.5, y: 0.5 },
        anchor_point_z: 0.0,
        double_sided: true,
        preserves_3d: false,
        masks_to_bounds: false,
        affine_transform: CGAffineTransformIdentity,
        transform_3d: CATransform3DIdentity,
        sublayer_transform: CATransform3DIdentity,
        hidden: false,
        opaque: false,
        opacity: 1.0,
        background_color: None,
        background_pattern_cg_image: nil,
        background_pattern_gles_texture: None,
        corner_radius: 0.0,
        border_width: 0.0,
        border_color: None,
        needs_display: false,
        display_when_sized: false,
        needs_display_on_bounds_change: false,
        contents: nil,
        drawable_properties: nil,
        style: nil,
        presented_pixels: None,
        presented_directly: false,
        cg_context: None,
        gles_texture: None,
        gles_texture_is_up_to_date: false,
        gles_texture_size: None,
        animations: HashMap::new(),
        anonymous_animations: HashSet::new(),
        name: None,
        mask: nil,
        contents_gravity: kCAGravityResize.to_owned(),
        contents_rect: CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 1.0, height: 1.0 },
        },
        edge_antialiasing_mask: 0, // All edges disabled by default
        minification_filter: kCAFilterLinear.to_owned(),
        magnification_filter: kCAFilterLinear.to_owned(),
        minification_filter_bias: 0.0,
        use_implicit_animations: true,
        contents_scale: 1.0,
    });
    env.objc.alloc_object(class, host_object, &mut env.mem)
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation CALayer: NSObject

+ (id)alloc {
    alloc_layer(env, this)
}

+ (id)layer {
    let new_layer: id = msg![env; this alloc];
    msg![env; new_layer init]
}

- (id)style { env.objc.borrow::<CALayerHostObject>(this).style }
- (())setStyle:(id)value {
    let copy: id = if value == nil { nil } else { msg![env; value copy] };
    let old = env.objc.borrow::<CALayerHostObject>(this).style;
    env.objc.borrow_mut::<CALayerHostObject>(this).style = copy;
    release(env,old);
}

- (())dealloc {
    let &mut CALayerHostObject {
        drawable_properties,
        style,
        contents,
        superlayer,
        cg_context,
        mask,
        ref mut sublayers,
        ..
    } = env.objc.borrow_mut(this);
    let sublayers = std::mem::take(sublayers);

    if drawable_properties != nil { release(env, drawable_properties); }
    release(env,style);
    if contents != nil { release(env, contents); }
    if mask != nil { release(env, mask); }
    if let Some(cg_context) = cg_context { CGContextRelease(env, cg_context); }

    // On real iOS a layer being deallocated cannot have a superlayer,
    // because the superlayer's `sublayers` array holds a strong reference
    // and would keep the retain count above zero. In touchHLE the
    // retain/release accounting is occasionally off for games that mix
    // direct -release with cached `id` references (e.g. Chuzzle's alert-
    // view init path which produced HyperHLE log #3 — the dealloc fires
    // while the layer is still installed in the alert view hierarchy).
    // Panicking the whole emulator over a reference-counting glitch in
    // the guest is worse than the alternative, so we instead detach
    // ourselves from the superlayer gracefully. This matches what
    // CoreAnimation's own internal teardown does when a layer is force-
    // released through CFRelease while still parented.
    if superlayer != nil {
        log!(
            "Warning: CALayer {:?} is being deallocated while still attached \
             to superlayer {:?}; detaching to avoid a dangling sublayer \
             reference.",
            this,
            superlayer
        );
        let CALayerHostObject { sublayers: ref mut super_sublayers, .. } =
            env.objc.borrow_mut(superlayer);
        super_sublayers.retain(|&sublayer| sublayer != this);
        // Clear our own back-pointer so the recursive cleanup below sees a
        // clean state if something unexpected re-enters.
        env.objc.borrow_mut::<CALayerHostObject>(this).superlayer = nil;
    }

    for sublayer in sublayers {
        env.objc.borrow_mut::<CALayerHostObject>(sublayer).superlayer = nil;
        release(env, sublayer);
    }

    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)delegate { env.objc.borrow::<CALayerHostObject>(this).delegate }
- (())setDelegate:(id)delegate { env.objc.borrow_mut::<CALayerHostObject>(this).delegate = delegate; }

- (id)superlayer { env.objc.borrow::<CALayerHostObject>(this).superlayer }

- (id)sublayers {
    let layers = env.objc.borrow::<CALayerHostObject>(this).sublayers.clone();
    if layers.is_empty() {
        return nil;
    }
    for &layer in &layers {
        retain(env, layer);
    }
    let array = crate::frameworks::foundation::ns_array::from_vec(env, layers);
    autorelease(env, array)
}

- (())setSublayers:(id)layers {
    let count: u32 = msg![env; layers count];
    let mut requested = Vec::new();
    for index in 0..count {
        let child: id = msg![env; layers objectAtIndex:index];
        if child != this && child != nil && !requested.contains(&child) {
            retain(env, child);
            requested.push(child);
        }
    }
    let current = env.objc.borrow::<CALayerHostObject>(this).sublayers.clone();
    for child in current {
        () = msg![env; child removeFromSuperlayer];
    }
    for child in requested {
        () = msg![env; this addSublayer:child];
        release(env, child);
    }
}

- (CGFloat)anchorPointZ { env.objc.borrow::<CALayerHostObject>(this).anchor_point_z }
- (())setAnchorPointZ:(CGFloat)z { env.objc.borrow_mut::<CALayerHostObject>(this).anchor_point_z = z; }
- (bool)isDoubleSided { env.objc.borrow::<CALayerHostObject>(this).double_sided }
- (())setDoubleSided:(bool)enabled { env.objc.borrow_mut::<CALayerHostObject>(this).double_sided = enabled; }
- (bool)masksToBounds { env.objc.borrow::<CALayerHostObject>(this).masks_to_bounds }
- (())setMasksToBounds:(bool)enabled { env.objc.borrow_mut::<CALayerHostObject>(this).masks_to_bounds = enabled; }

// https://developer.apple.com/documentation/quartzcore/calayer/1410744-presentationlayer
// Apple returns a copy of the layer holding the values that are currently
// "in flight" (i.e. the state as displayed on screen mid-animation), or nil if
// the layer has not yet been committed for rendering. touchHLE has no separate
// presentation-layer tree — the model layer doubles as the render/presentation
// layer (see core_animation::composition) — so the correct approximation is to
// return the layer itself rather than nil. Games query this (e.g. to read
// `[[layer presentationLayer] position]` for hit-testing during a move
// animation), and returning nil would make them dereference a null object.
- (id)presentationLayer { this }

- (id)valueForKeyPath:(id)key_path {
    // https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/Key-ValueCodingExtensions/Key-ValueCodingExtensions.html
    let path = to_rust_string(env, key_path);
    let host_object = env.objc.borrow::<CALayerHostObject>(this);
    if let Some(value) = host_object.geometry_field(&path) {
        return msg_class![env; NSNumber numberWithFloat:value];
    }
    match &*path {
        "transform.translation" => {
            let transform = host_object.transform_3d;
            let size = CGSize { width: transform.m41, height: transform.m42 };
            msg_class![env; NSValue valueWithCGSize:size]
        }
        "bounds.size" => {
            let size = host_object.bounds.size;
            msg_class![env; NSValue valueWithCGSize:size]
        }
        "bounds.origin" => {
            let origin = host_object.bounds.origin;
            msg_class![env; NSValue valueWithCGPoint:origin]
        }
        _ => msg_super![env; this valueForKeyPath:key_path],
    }
}

- (())setValue:(id)value forKeyPath:(id)key_path {
    let path = to_rust_string(env, key_path);
    let fields = CALayerHostObject::geometry_fields(&path);
    let host_object = env.objc.borrow::<CALayerHostObject>(this);
    if host_object.geometry_field(fields[0]).is_none() {
        return msg_super![env; this setValue:value forKeyPath:key_path];
    }
    let mut changed = host_object.clone();
    for (index, field) in fields.iter().enumerate() {
        let value = geometry_value(env, value, &path, index);
        changed.set_geometry_field(field, value);
    }
    match path.split('.').next() {
        Some("transform") => {
            let transform = changed.transform_3d;
            msg![env; this setTransform:transform]
        }
        Some("position") => {
            let position = changed.position;
            msg![env; this setPosition:position]
        }
        Some("anchorPoint") => {
            let anchor_point = changed.anchor_point;
            msg![env; this setAnchorPoint:anchor_point]
        }
        Some("bounds") => {
            let bounds = changed.bounds;
            msg![env; this setBounds:bounds]
        }
        _ => {
            let z_position = changed.z_position;
            msg![env; this setZPosition:z_position]
        }
    }
}

// https://developer.apple.com/documentation/quartzcore/calayer/1410631-modellayer
// When sent to a presentation layer this returns the underlying model layer;
// when sent to a model layer it returns the layer itself. Since our model
// layer is its own presentation layer, returning `this` is correct in both
// cases.
- (id)modelLayer { this }

- (())addSublayer:(id)layer {
    if layer == nil { return; }
    if env.objc.borrow::<CALayerHostObject>(layer).superlayer == this {
        // The layer is already a sublayer of this layer. Per Core Animation,
        // re-adding an existing sublayer moves it to the top of the z-order,
        // i.e. the end of the sublayers array. Do this directly instead of
        // dispatching a `bringSublayerToFront:` selector, which is not a real
        // CALayer method and is never registered (sending it panics with
        // "Unknown selector").
        let CALayerHostObject { ref mut sublayers, .. } = env.objc.borrow_mut(this);
        if let Some(pos) = sublayers.iter().position(|&l| l == layer) {
            let moved = sublayers.remove(pos);
            sublayers.push(moved);
        }
    } else {
        retain(env, layer);
        () = msg![env; layer removeFromSuperlayer];
        env.objc.borrow_mut::<CALayerHostObject>(layer).superlayer = this;
        env.objc.borrow_mut::<CALayerHostObject>(this).sublayers.push(layer);
    }
}

- (())insertSublayer:(id)layer atIndex:(u32)idx {
    if layer == nil { return; }
    retain(env, layer);
    () = msg![env; layer removeFromSuperlayer];
    env.objc.borrow_mut::<CALayerHostObject>(layer).superlayer = this;
    let CALayerHostObject { ref mut sublayers, .. } = env.objc.borrow_mut(this);
    let insertion_index = (idx as usize).min(sublayers.len());
    sublayers.insert(insertion_index, layer);
}

- (())insertSublayer:(id)layer below:(id)sibling {
    if layer == nil { return; }
    retain(env, layer);
    () = msg![env; layer removeFromSuperlayer];
    env.objc.borrow_mut::<CALayerHostObject>(layer).superlayer = this;
    let CALayerHostObject { ref mut sublayers, .. } = env.objc.borrow_mut(this);
    if let Some(idx) = sublayers.iter().position(|&sublayer| sublayer == sibling) {
        sublayers.insert(idx, layer);
    } else {
        sublayers.push(layer);
    }
}

- (())insertSublayer:(id)layer above:(id)sibling {
    if layer == nil { return; }
    retain(env, layer);
    () = msg![env; layer removeFromSuperlayer];
    env.objc.borrow_mut::<CALayerHostObject>(layer).superlayer = this;
    let CALayerHostObject { ref mut sublayers, .. } = env.objc.borrow_mut(this);
    if let Some(idx) = sublayers.iter().position(|&sublayer| sublayer == sibling) {
        sublayers.insert(idx + 1, layer);
    } else {
        sublayers.push(layer);
    }
}

- (())replaceSublayer:(id)old_layer with:(id)new_layer {
    if old_layer == nil || new_layer == nil || old_layer == new_layer { return; }
    let old_idx = {
        let host = env.objc.borrow::<CALayerHostObject>(this);
        host.sublayers.iter().position(|&x| x == old_layer)
    };
    if old_idx.is_some() {
        retain(env, new_layer);
        () = msg![env; new_layer removeFromSuperlayer];
        let host = env.objc.borrow_mut::<CALayerHostObject>(this);
        if let Some(actual_idx) = host.sublayers.iter().position(|&x| x == old_layer) {
            host.sublayers[actual_idx] = new_layer;
            env.objc.borrow_mut::<CALayerHostObject>(new_layer).superlayer = this;
            env.objc.borrow_mut::<CALayerHostObject>(old_layer).superlayer = nil;
            release(env, old_layer);
        } else {
            release(env, new_layer);
        }
    }
}

- (())removeFromSuperlayer {
    let CALayerHostObject { ref mut superlayer, .. } = env.objc.borrow_mut(this);
    let superlayer = std::mem::take(superlayer);
    if superlayer == nil { return; }
    let CALayerHostObject { ref mut sublayers, .. } = env.objc.borrow_mut(superlayer);
    if let Some(idx) = sublayers.iter().position(|&sublayer| sublayer == this) {
        let sublayer = sublayers.remove(idx);
        if sublayer == this {
            release(env, this);
        }
    }
}

- (CGRect)bounds { env.objc.borrow::<CALayerHostObject>(this).bounds }
- (())setBounds:(CGRect)bounds {
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_bounds = std::mem::replace(&mut host_object.bounds, bounds);
    let changed = old_bounds != bounds;
    if host_object.display_when_sized
        && bounds.size.width.round() > 0.0 && bounds.size.height.round() > 0.0
    {
        host_object.display_when_sized = false;
        host_object.needs_display = true;
    }
    if host_object.use_implicit_animations && old_bounds != bounds {
        let old_bounds: id = msg_class![env; NSValue valueWithCGRect:old_bounds];
        let bounds: id = msg_class![env; NSValue valueWithCGRect:bounds];
        add_default_implied_basic_animation(env, this, "bounds", old_bounds, bounds);
    }
    if changed && env.objc.borrow::<CALayerHostObject>(this).needs_display_on_bounds_change {
        () = msg![env; this setNeedsDisplay];
    }
}

- (CGPoint)position { env.objc.borrow::<CALayerHostObject>(this).position }
- (())setPosition:(CGPoint)position {
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_position = std::mem::replace(&mut host_object.position, position);
    if host_object.use_implicit_animations && old_position != position {
        let old_position: id = msg_class![env; NSValue valueWithCGPoint:old_position];
        let position: id = msg_class![env; NSValue valueWithCGPoint:position];
        add_default_implied_basic_animation(env, this, "position", old_position, position);
    }
}

// --- ДОБАВЛЕНЫ МЕТОДЫ ДЛЯ Z-POSITION ---
- (CGFloat)zPosition { env.objc.borrow::<CALayerHostObject>(this).z_position }

- (CGFloat)contentsScale {
    env.objc.borrow::<CALayerHostObject>(this).contents_scale
}
- (())setContentsScale:(CGFloat)scale {
    let safe_scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    env.objc.borrow_mut::<CALayerHostObject>(this).contents_scale = safe_scale;
}
- (())setZPosition:(CGFloat)z_position { env.objc.borrow_mut::<CALayerHostObject>(this).z_position = z_position; }
// ---------------------------------------

- (CGPoint)anchorPoint { env.objc.borrow::<CALayerHostObject>(this).anchor_point }
- (())setAnchorPoint:(CGPoint)anchor_point {
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_anchor_point = std::mem::replace(&mut host_object.anchor_point, anchor_point);
    if host_object.use_implicit_animations && old_anchor_point != anchor_point {
        let old_anchor_point: id = msg_class![env; NSValue valueWithCGPoint:old_anchor_point];
        let anchor_point: id = msg_class![env; NSValue valueWithCGPoint:anchor_point];
        add_default_implied_basic_animation(env, this, "anchorPoint", old_anchor_point, anchor_point);
    }
}

- (CGAffineTransform)affineTransform { env.objc.borrow::<CALayerHostObject>(this).affine_transform }
- (())setAffineTransform:(CGAffineTransform)affine_transform {
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(this);
    host_obj.affine_transform = affine_transform;
    // Keep transform_3d in sync so a subsequent -transform read returns
    // the equivalent CATransform3D, matching iOS behaviour.
    host_obj.transform_3d = affine_transform_to_catransform3d(affine_transform);
}

// The affine projection is also used by the 2D frame and conversion APIs.
- (CATransform3D)transform { env.objc.borrow::<CALayerHostObject>(this).transform_3d }
- (())setTransform:(CATransform3D)transform {
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(this);
    host_obj.transform_3d = transform;
    host_obj.affine_transform = catransform3d_to_affine(transform);
}

// `-[CALayer sublayerTransform]` / `-setSublayerTransform:` — the
// `CATransform3D` applied to this layer's sublayers when rendering.
- (CATransform3D)sublayerTransform {
    env.objc.borrow::<CALayerHostObject>(this).sublayer_transform
}
- (())setSublayerTransform:(CATransform3D)transform {
    env.objc.borrow_mut::<CALayerHostObject>(this).sublayer_transform = transform;
}

- (CGRect)frame {
    let host_obj @ &CALayerHostObject { bounds, .. } = env.objc.borrow(this);
    host_obj.superlayer_to_layer_transform().apply_to_rect(CGRect {
        origin: CGPoint { x: bounds.origin.x, y: bounds.origin.y },
        size: bounds.size,
    })
}
- (())setFrame:(CGRect)frame {
    let CALayerHostObject { anchor_point, affine_transform, .. } = env.objc.borrow_mut(this);
    let inverse_transform = CGAffineTransform::make_translation(
        -frame.size.width * anchor_point.x,
        -frame.size.height * anchor_point.y,
    ).concat(*affine_transform).invert();
    let transformed_size = inverse_transform.apply_to_rect(CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: frame.size
    }).size;
    let transformed_offset = inverse_transform.apply_to_point(CGPoint { x: 0.0, y: 0.0 });
    let new_position = CGPoint {
        x: frame.origin.x + transformed_offset.x,
        y: frame.origin.y + transformed_offset.y,
    };
    // The inverse-transform round-trip above accumulates floating-point
    // error, so a frame whose origin/size are whole numbers can come back
    // as e.g. 320.000031 instead of 320.0. Real iOS reports clean integer
    // bounds back to apps that set integer frames; some games (e.g. Real
    // Racing 3) compare the layer's bounds against their own integer screen
    // size every frame and, on a mismatch, tear down and recreate their
    // EAGL framebuffer — looping forever and never rendering. Snap values
    // that are within a sub-pixel epsilon of an integer back to the exact
    // integer to match Apple's observed behaviour and break the loop.
    let new_position = CGPoint {
        x: snap_near_integer(new_position.x),
        y: snap_near_integer(new_position.y),
    };
    () = msg![env; this setPosition:new_position];
    let new_bounds = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: snap_near_integer(transformed_size.width),
            height: snap_near_integer(transformed_size.height),
        },
    };
    () = msg![env; this setBounds:new_bounds];
}

// Draw the model layer tree in the receiver's coordinate space.
// https://developer.apple.com/documentation/quartzcore/calayer/render(in:)
- (())renderInContext:(CGContextRef)ctx {
    if ctx.is_null() {
        log!("Warning: -[CALayer renderInContext:] called with NULL context");
        return;
    }
    render_layer_in_context(env, this, ctx, true);
}

- (bool)isHidden { env.objc.borrow::<CALayerHostObject>(this).hidden }
- (())setHidden:(bool)hidden {
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_hidden = std::mem::replace(&mut host_object.hidden, hidden);
    if host_object.use_implicit_animations && old_hidden != hidden {
        let old_hidden: id = msg_class![env; NSNumber numberWithBool:old_hidden];
        let hidden: id = msg_class![env; NSNumber numberWithBool:hidden];
        add_default_implied_basic_animation(env, this, "hidden", old_hidden, hidden);
    }
}

- (bool)isOpaque { env.objc.borrow::<CALayerHostObject>(this).opaque }
- (())setOpaque:(bool)opaque {
    let host = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_format = host.can_discard_drawing_alpha();
    host.opaque = opaque;
    if host.cg_context.is_some() && old_format != host.can_discard_drawing_alpha() {
        host.needs_display = true;
    }
}

- (f32)opacity { env.objc.borrow::<CALayerHostObject>(this).opacity }
- (())setOpacity:(f32)opacity {
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_opacity = std::mem::replace(&mut host_object.opacity, opacity);
    if host_object.use_implicit_animations && old_opacity != opacity {
        let old_opacity: id = msg_class![env; NSNumber numberWithFloat:old_opacity];
        let opacity: id = msg_class![env; NSNumber numberWithFloat:opacity];
        add_default_implied_basic_animation(env, this, "opacity", old_opacity, opacity);
    }
}

- (CGColorRef)backgroundColor {
    if let Some(bg_color) = env.objc.borrow::<CALayerHostObject>(this).background_color {
        let class = env.objc.get_known_class("_touchHLE_CGColor", &mut env.mem);
        let obj = env.objc.alloc_object(class, Box::new(bg_color), &mut env.mem);
        autorelease(env, obj)
    } else { nil }
}
- (())setBackgroundColor:(CGColorRef)new_color_ref {
    let old_color_ref: CGColorRef = msg![env; this backgroundColor];
    let new_color = if new_color_ref == nil { None } else { Some(*env.objc.borrow::<CGColorHostObject>(new_color_ref)) };
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let use_implicit = host_object.use_implicit_animations;
    let old_format = host_object.can_discard_drawing_alpha();
    host_object.background_color = new_color;
    if host_object.cg_context.is_some() && old_format != host_object.can_discard_drawing_alpha() {
        host_object.needs_display = true;
    }
    if use_implicit && old_color_ref != nil && new_color_ref != nil {
        add_default_implied_basic_animation(env, this, "backgroundColor", old_color_ref, new_color_ref);
    }
}

- (CGFloat)cornerRadius { env.objc.borrow::<CALayerHostObject>(this).corner_radius }
- (())setCornerRadius:(CGFloat)corner_radius {
    let host_object = env.objc.borrow_mut::<CALayerHostObject>(this);
    let old_corner_radius = std::mem::replace(&mut host_object.corner_radius, corner_radius);
    if host_object.use_implicit_animations && old_corner_radius != corner_radius {
        let old_corner_radius: id = msg_class![env; NSNumber numberWithFloat:old_corner_radius];
        let corner_radius: id = msg_class![env; NSNumber numberWithFloat:corner_radius];
        add_default_implied_basic_animation(env, this, "cornerRadius", old_corner_radius, corner_radius);
    }
}

- (CGFloat)borderWidth { env.objc.borrow::<CALayerHostObject>(this).border_width }
- (())setBorderWidth:(CGFloat)border_width { env.objc.borrow_mut::<CALayerHostObject>(this).border_width = border_width; }

- (CGColorRef)borderColor {
    if let Some(border_color) = env.objc.borrow::<CALayerHostObject>(this).border_color {
        let class = env.objc.get_known_class("_touchHLE_CGColor", &mut env.mem);
        let obj = env.objc.alloc_object(class, Box::new(border_color), &mut env.mem);
        autorelease(env, obj)
    } else { nil }
}
- (())setBorderColor:(CGColorRef)new_color {
    let new_color = if new_color == nil { None } else { Some(*env.objc.borrow::<CGColorHostObject>(new_color)) };
    env.objc.borrow_mut::<CALayerHostObject>(this).border_color = new_color;
}

- (bool)needsDisplay { env.objc.borrow::<CALayerHostObject>(this).needs_display }
- (())setNeedsDisplay { env.objc.borrow_mut::<CALayerHostObject>(this).needs_display = true; }

- (())setNeedsDisplayInRect:(CGRect)_invalid_rect {
    // Apple docs (CALayer Reference):
    //   "Marks the region within the specified rectangle as needing to be
    //    updated. ... You should call this method when the layer's contents
    //    have changed and need to be redrawn."
    //
    // We currently track invalidation at whole-layer granularity rather
    // than per-rect, so the documented conservative thing is to mark the
    // entire layer as needing display. This still produces correct output
    // (just at the cost of a full -displayLayer:/-drawLayer:inContext:
    // round-trip instead of a partial one) and matches the iOS
    // documentation's wording that "calling setNeedsDisplay(in:) with the
    // bounds of the layer is equivalent to calling setNeedsDisplay()".
    env.objc.borrow_mut::<CALayerHostObject>(this).needs_display = true;
}

- (bool)needsDisplayOnBoundsChange { env.objc.borrow::<CALayerHostObject>(this).needs_display_on_bounds_change }
- (())setNeedsDisplayOnBoundsChange:(bool)value { env.objc.borrow_mut::<CALayerHostObject>(this).needs_display_on_bounds_change = value; }

- (())displayIfNeeded {
    let host = env.objc.borrow_mut::<CALayerHostObject>(this);
    if !std::mem::take(&mut host.needs_display) || host.preserves_3d { return; }
    // Respect layers that manage their own contents, including CAEAGLLayer.
    // Clear first so a new request made while drawing survives this pass.
    // https://developer.apple.com/documentation/quartzcore/calayer/display()
    () = msg![env; this display];
}

- (())display {
    let host = env.objc.borrow::<CALayerHostObject>(this);
    if host.preserves_3d { return; }
    let delegate = host.delegate;
    if delegate != nil && env.objc.object_has_method_named(&env.mem, delegate, "displayLayer:") {
        () = msg![env; delegate displayLayer:this];
        return;
    }
    let delegate_draws = delegate != nil
        && env.objc.object_has_method_named(&env.mem, delegate, "drawLayer:inContext:");
    if !delegate_draws && !env.objc.object_has_method_named(&env.mem, this, "drawInContext:") {
        return;
    }

    let &mut CALayerHostObject {
        cg_context,
        ref mut gles_texture_is_up_to_date,
        bounds: CGRect { origin, size },
        ..
    } = env.objc.borrow_mut(this);
    *gles_texture_is_up_to_date = false;

    let int_width = size.width.round() as GuestUSize;
    let int_height = size.height.round() as GuestUSize;
    // A view can be attached before layout gives it a drawable size.
    // Retry on the next usable bounds, without keeping the compositor
    // busy every frame while the size is still zero.
    if int_width == 0 || int_height == 0 {
        env.objc.borrow_mut::<CALayerHostObject>(this).display_when_sized = true;
        return;
    }

    // Guest drawing code can keep the bitmap pointer and index it using
    // the layer's pixel dimensions. Reserve host supersampling for host
    // callbacks. A guest drawRect: is invoked via UIView's host delegate.
    // https://developer.apple.com/documentation/quartzcore/calayer/contentsscale
    let drawer = if delegate_draws { delegate } else { this };
    let guest_draws = ["drawRect:", "drawLayer:inContext:", "drawInContext:"]
        .iter()
        .filter_map(|name| env.objc.lookup_selector(name))
        .any(|sel| env.objc.object_get_method_signature(&env.mem, drawer, sel).is_some());
    let host = env.objc.borrow::<CALayerHostObject>(this);
    let bgrx = guest_draws && host.can_discard_drawing_alpha();
    let scale = if guest_draws {
        host.contents_scale
    } else {
        env.options.ui_scale.get() as CGFloat
    };
    let scaled_width = (size.width * scale).round() as GuestUSize;
    let scaled_height = (size.height * scale).round() as GuestUSize;
    let Some(row_bytes) = scaled_width.checked_mul(4) else { return; };
    if row_bytes == 0 || scaled_height == 0 || row_bytes.checked_mul(scaled_height).is_none() {
        return;
    }

    let need_new_context = cg_context.is_none_or(|existing|
            CGBitmapContextGetWidth(env, existing) != scaled_width ||
            CGBitmapContextGetHeight(env, existing) != scaled_height ||
            cg_bitmap_context::is_bgrx(&env.objc, existing) != bgrx
    );
    let cg_context_before_resize = cg_context;
    let cg_context = if need_new_context {
        let color_space = CGColorSpaceCreateDeviceRGB(env);
        let cg_context = CGBitmapContextCreate(
            env, Ptr::null(), scaled_width, scaled_height, 8,
            row_bytes, color_space,
            if bgrx {
                kCGImageByteOrder32Little | kCGImageAlphaNoneSkipFirst
            } else {
                kCGImageByteOrder32Big | kCGImageAlphaPremultipliedLast
            }
        );
        crate::frameworks::core_graphics::cg_color_space::CGColorSpaceRelease(env, color_space);
        if cg_context == nil {
            return;
        }
        env.objc.borrow_mut::<CALayerHostObject>(this).cg_context = Some(cg_context);
        if let Some(old_context) = cg_context_before_resize {
            CGContextRelease(env, old_context);
        }
        cg_context
    } else {
        cg_context.unwrap()
    };
    // Save/restore so the scale/translate below never accumulate across
    // redraws of the same context.
    CGContextSaveGState(env, cg_context);
    cg_bitmap_context::set_layer_rows_top_down(env, cg_context, guest_draws);
    if guest_draws {
        // Match the row order exposed to guest drawing code while keeping
        // the layer's drawing coordinates unchanged.
        CGContextTranslateCTM(env, cg_context, 0.0, scaled_height as CGFloat);
        CGContextScaleCTM(env, cg_context, scale, -scale);
    } else {
        CGContextScaleCTM(env, cg_context, scale, scale);
    }
    CGContextTranslateCTM(env, cg_context, -origin.x, -origin.y);
    CGContextClearRect(env, cg_context, CGRect { origin, size });
    if delegate_draws {
        () = msg![env; delegate drawLayer:this inContext:cg_context];
    } else {
        () = msg![env; this drawInContext:cg_context];
    }
    if crate::env_flag_cached!("TOUCHHLE_TRACE_LAYER_DRAW") {
        // "The view exists but nothing appears" is either "the layer is never
        // displayed" or "it is displayed and draws nothing". This separates the
        // two: a layer whose bitmap is still blank after drawLayer: painted
        // nothing, whatever frames it reports.
        let delegate_class = ObjC::read_isa(if delegate != nil { delegate } else { this }, &env.mem);
        let delegate_class_name = env.objc.get_class_name(delegate_class).to_owned();
        let (_, _, data) = cg_bitmap_context::get_data(&env.objc, cg_context);
        // CGRect is packed, so referencing its fields (as format_args does)
        // would be an unaligned reference; copy them out first.
        let (origin_x, origin_y) = (origin.x, origin.y);
        // Guest addresses are 32-bit, so the byte count is too; guest-side
        // multiplication wraps exactly as the guest's own would.
        let byte_count = scaled_width
            .wrapping_mul(scaled_height)
            .wrapping_mul(4);
        let non_blank = if data.is_null() || byte_count == 0 {
            0
        } else {
            let bytes = env.mem.bytes_at(data.cast(), byte_count);
            bytes.chunks_exact(4).filter(|p| if bgrx { p[..3] != [0; 3] } else { p[3] != 0 }).count()
        };
        log!(
            "LAYER-DRAW {:?} {} {}x{} at {:.1},{:.1} painted={}/{}",
            this,
            delegate_class_name,
            int_width,
            int_height,
            origin_x,
            origin_y,
            non_blank,
            byte_count / 4
        );
    }
    CGContextRestoreGState(env, cg_context);
}

- (id)contents { env.objc.borrow::<CALayerHostObject>(this).contents }
- (())setContents:(id)new_contents {
    // Not all contents are images, but this ignores anything else.
    crate::frameworks::core_graphics::cg_image::refresh_image(env, new_contents);
    let host_obj = env.objc.borrow_mut::<CALayerHostObject>(this);
    host_obj.gles_texture_is_up_to_date = false;
    let old_contents = std::mem::replace(&mut host_obj.contents, new_contents);
    retain(env, new_contents);
    release(env, old_contents);
}

- (id)name {
    if let Some(ref name) = env.objc.borrow::<CALayerHostObject>(this).name {
        let string_id = ns_string::from_rust_string(env, name.clone());
        autorelease(env, string_id)
    } else { nil }
}

- (())setName:(id)name {
    let name_str = if name != nil { Some(ns_string::to_rust_string(env, name).into_owned()) } else { None };
    env.objc.borrow_mut::<CALayerHostObject>(this).name = name_str;
}

- (id)mask { env.objc.borrow::<CALayerHostObject>(this).mask }

- (())setMask:(id)mask {
    let old_mask = env.objc.borrow::<CALayerHostObject>(this).mask;
    if mask != old_mask {
        if mask != nil { retain(env, mask); }
        env.objc.borrow_mut::<CALayerHostObject>(this).mask = mask;
        if old_mask != nil { release(env, old_mask); }
    }
}

// Per Apple's CALayer reference:
// https://developer.apple.com/documentation/quartzcore/calayer/1410868-edgeantialiasingmask
- (())setEdgeAntialiasingMask:(u32)mask {
    env.objc.borrow_mut::<CALayerHostObject>(this).edge_antialiasing_mask = mask;
}
- (u32)edgeAntialiasingMask {
    env.objc.borrow::<CALayerHostObject>(this).edge_antialiasing_mask
}

// https://developer.apple.com/documentation/quartzcore/calayer/1410907-magnificationfilter
- (())setMagnificationFilter:(id)filter {
    let s = ns_string::to_rust_string(env, filter).into_owned();
    env.objc.borrow_mut::<CALayerHostObject>(this).magnification_filter = s;
}
- (id)magnificationFilter {
    let s = env.objc.borrow::<CALayerHostObject>(this).magnification_filter.clone();
    ns_string::from_rust_string(env, s)
}

// https://developer.apple.com/documentation/quartzcore/calayer/1410898-minificationfilter
- (())setMinificationFilter:(id)filter {
    let s = ns_string::to_rust_string(env, filter).into_owned();
    env.objc.borrow_mut::<CALayerHostObject>(this).minification_filter = s;
}
- (id)minificationFilter {
    let s = env.objc.borrow::<CALayerHostObject>(this).minification_filter.clone();
    ns_string::from_rust_string(env, s)
}

// https://developer.apple.com/documentation/quartzcore/calayer/1410933-contentsgravity
- (())setContentsGravity:(id)gravity {
    let s = ns_string::to_rust_string(env, gravity).into_owned();
    env.objc.borrow_mut::<CALayerHostObject>(this).contents_gravity = s;
}
- (id)contentsGravity {
    let s = env.objc.borrow::<CALayerHostObject>(this).contents_gravity.clone();
    ns_string::from_rust_string(env, s)
}

// https://developer.apple.com/documentation/quartzcore/calayer/1410893-contentsrect
- (())setContentsRect:(CGRect)rect {
    env.objc.borrow_mut::<CALayerHostObject>(this).contents_rect = rect;
    env.objc.borrow_mut::<CALayerHostObject>(this).gles_texture_is_up_to_date = false;
}
- (CGRect)contentsRect {
    env.objc.borrow::<CALayerHostObject>(this).contents_rect
}

- (())setMinificationFilterBias:(f32)bias {
    env.objc.borrow_mut::<CALayerHostObject>(this).minification_filter_bias = bias;
}
- (f32)minificationFilterBias {
    env.objc.borrow::<CALayerHostObject>(this).minification_filter_bias
}

- (bool)containsPoint:(CGPoint)point {
    let bounds: CGRect = msg![env; this bounds];
    let x_range = bounds.origin.x..(bounds.origin.x + bounds.size.width);
    let y_range = bounds.origin.y..(bounds.origin.y + bounds.size.height);
    let CGPoint {x, y} = point;
    x_range.contains(&x) && y_range.contains(&y)
}

- (CGPoint)convertPoint:(CGPoint)point fromLayer:(id)other {
    if this == other { return point; }
    transform_for_conversion(env, this, other).apply_to_point(point)
}
- (CGPoint)convertPoint:(CGPoint)point toLayer:(id)other {
    if this == other { return point; }
    transform_for_conversion(env, other, this).apply_to_point(point)
}
- (CGRect)convertRect:(CGRect)rect fromLayer:(id)other {
    if this == other { return rect; }
    transform_for_conversion(env, this, other).apply_to_rect(rect)
}
- (CGRect)convertRect:(CGRect)rect toLayer:(id)other {
    if this == other { return rect; }
    transform_for_conversion(env, other, this).apply_to_rect(rect)
}

- (())addAnimation:(id)anim forKey:(id)key {
    let duration: CFTimeInterval = msg![env; anim duration];
    if duration == 0.0 {
        let duration: CFTimeInterval = msg_class![env; CATransaction animationDuration];
        () = msg![env; anim setDuration:duration];
    }
    if key == nil {
        // Anonymous animation. If this exact animation object is already
        // attached, adding it again is a no-op (and we must not retain it a
        // second time, or it would leak).
        let inserted = env
            .objc
            .borrow_mut::<CALayerHostObject>(this)
            .anonymous_animations
            .insert(anim);
        if inserted {
            retain(env, anim);
        }
    } else {
        // Named animation. Adding an animation for a key that already exists
        // replaces (and releases) the previous one, per Core Animation.
        let key_string = to_rust_string(env, key).to_string();
        let previous = env
            .objc
            .borrow_mut::<CALayerHostObject>(this)
            .animations
            .insert(key_string, anim);
        if let Some(previous) = previous {
            release(env, previous);
        }
        retain(env, anim);
    }
}

- (())removeAnimationForKey:(id)key {
    let key_string = to_rust_string(env, key);
    if let Some(anim) = env.objc.borrow_mut::<CALayerHostObject>(this).animations.remove(&*key_string) {
        release(env, anim);
    };
}

// Apple: -[CALayer animationKeys] - returns the array of NSString keys of
// the currently attached named animations, or nil if there are none.
// https://developer.apple.com/documentation/quartzcore/calayer/animationkeys()
- (id)animationKeys {
    // Collect first to avoid borrow conflicts when constructing NSStrings.
    let keys: Vec<String> = env.objc
        .borrow::<CALayerHostObject>(this)
        .animations
        .keys()
        .cloned()
        .collect();
    if keys.is_empty() {
        return nil;
    }
    let mut ids = Vec::with_capacity(keys.len());
    for k in keys {
        ids.push(ns_string::from_rust_string(env, k));
    }
    let array = crate::frameworks::foundation::ns_array::from_vec(env, ids);
    crate::objc::autorelease(env, array)
}

// Apple: -[CALayer animationForKey:] - returns the CAAnimation for the
// given key, or nil if there is no such animation.
// https://developer.apple.com/documentation/quartzcore/calayer/animation(forkey:)
- (id)animationForKey:(id)key {
    if key == nil {
        return nil;
    }
    let key_string = to_rust_string(env, key).into_owned();
    env.objc
        .borrow::<CALayerHostObject>(this)
        .animations
        .get(&key_string)
        .copied()
        .unwrap_or(nil)
}

// --- ДОБАВЛЕННЫЙ МЕТОД: removeAllAnimations ---
- (())removeAllAnimations {
    let host = env.objc.borrow_mut::<CALayerHostObject>(this);

    // Забираем коллекции, оставляя пустые на их месте
    let named_animations = std::mem::take(&mut host.animations);
    let anonymous_animations = std::mem::take(&mut host.anonymous_animations);

    // Освобождаем память (release) для каждой именованной анимации
    for (_, anim) in named_animations {
        release(env, anim);
    }

    // Освобождаем память (release) для каждой анонимной анимации
    for anim in anonymous_animations {
        release(env, anim);
    }
}

@end

// https://developer.apple.com/documentation/quartzcore/catransformlayer
@implementation CATransformLayer: CALayer

+ (id)alloc {
    let layer = alloc_layer(env, this);
    env.objc.borrow_mut::<CALayerHostObject>(layer).preserves_3d = true;
    layer
}

- (id)hitTest:(CGPoint)_point { nil }

@end

};

/// Project a `CGAffineTransform` (2x3 matrix used by `setAffineTransform:`)
/// up into the equivalent `CATransform3D` used by `setTransform:`. This is
/// the documented `CATransform3DMakeAffineTransform(t)` mapping.
/// Snap a coordinate that is within a sub-pixel epsilon of a whole number
/// back to that exact integer. Used to undo floating-point drift from the
/// `setFrame:` -> bounds/position inverse-transform round-trip so that apps
/// reading back integer geometry see clean values (matching real iOS).
fn snap_near_integer(v: CGFloat) -> CGFloat {
    let rounded = v.round();
    if (v - rounded).abs() < 1.0e-3 {
        rounded
    } else {
        v
    }
}

fn affine_transform_to_catransform3d(t: CGAffineTransform) -> CATransform3D {
    CATransform3D::from_affine(t)
}

/// Collapse a `CATransform3D` to its 2x3 affine submatrix, the way the
/// system's `CATransform3DGetAffineTransform` does. The 3D-only entries
/// (m13/m14/m23/m24/m31..m34/m43/m44) are dropped — touchHLE's renderer
/// is 2D so layers with non-trivial 3D content just get their projected
/// 2D shadow.
fn catransform3d_to_affine(t: CATransform3D) -> CGAffineTransform {
    t.to_affine()
}

pub(crate) fn clear_drawing_backing(env: &mut Environment, layer: id) {
    let host = env.objc.borrow_mut::<CALayerHostObject>(layer);
    host.gles_texture_is_up_to_date = false;
    if let Some(context) = host.cg_context.take() {
        CGContextRelease(env, context);
    }
}

/// Draw CPU-accessible layer contents for -renderInContext:.
fn render_layer_in_context(env: &mut Environment, layer: id, ctx: CGContextRef, root: bool) {
    if env.objc.borrow::<CALayerHostObject>(layer).hidden {
        return;
    }
    () = msg![env; layer displayIfNeeded];
    let (bounds, transform, sublayers, background_color, contents, backing, masks_to_bounds, preserves_3d) = {
        let host: &CALayerHostObject = env.objc.borrow(layer);
        (
            host.bounds,
            (!root).then(|| host.superlayer_to_layer_transform()),
            host.sublayers.clone(),
            host.background_color,
            host.contents,
            host.cg_context,
            host.masks_to_bounds,
            host.preserves_3d,
        )
    };

    CGContextSaveGState(env, ctx);
    if let Some(transform) = transform {
        CGContextConcatCTM(env, ctx, transform);
    }
    if masks_to_bounds && !preserves_3d {
        CGContextClipToRect(env, ctx, bounds);
    }
    if !preserves_3d {
        if let Some(c) = background_color {
            CGContextSetRGBFillColor(env, ctx, c.r, c.g, c.b, c.a);
            CGContextFillRect(env, ctx, bounds);
        }

        if let Some(surface) = crate::frameworks::core_surface::surface(&env.objc, contents) {
            let opaque = env.objc.borrow::<CALayerHostObject>(layer).opaque;
            if let Some(image) = surface.image(&env.mem, opaque) {
                let image = crate::frameworks::core_graphics::cg_image::from_image(env, image);
                draw_image_from_top_left(env, ctx, bounds, image);
                crate::frameworks::core_graphics::cg_image::CGImageRelease(env, image);
            }
        } else if contents != nil {
            let width = crate::frameworks::core_graphics::cg_image::CGImageGetWidth(env, contents);
            if width != 0 {
                draw_image_from_top_left(env, ctx, bounds, contents);
            }
        } else if let Some(backing) = backing {
            // The layer backing was drawn with positive device Y pointing
            // down in layer space, so its bitmap rows are reversed.
            let image = CGBitmapContextCreateImage(env, backing);
            if cg_bitmap_context::layer_rows_top_down(&env.objc, backing) {
                draw_image_from_top_left(env, ctx, bounds, image);
            } else {
                CGContextDrawImage(env, ctx, bounds, image);
            }
            crate::frameworks::core_graphics::cg_image::CGImageRelease(env, image);
        }
    }

    // Recurse into sublayers; CA documents sublayers as drawn in array
    // order, which is back-to-front on iOS.
    for child in sublayers {
        render_layer_in_context(env, child, ctx, false);
    }

    CGContextRestoreGState(env, ctx);
}

pub fn remove_anonymous_animation(env: &mut Environment, layer: id, animation: id) {
    let removed = env
        .objc
        .borrow_mut::<CALayerHostObject>(layer)
        .anonymous_animations
        .remove(&animation);
    // Removing an animation that is no longer attached (e.g. it was already
    // cleared by -removeAllAnimations, or its completion handler ran twice)
    // is a no-op, matching Core Animation semantics. Only release the retain
    // taken in -addAnimation:forKey: when we actually removed it here, so the
    // retain count stays balanced and we never double-free.
    if removed {
        release(env, animation);
    }
}

fn transform_for_conversion(env: &mut Environment, this: id, other: id) -> CGAffineTransform {
    let need_common_ancestor = this != nil && other != nil;
    assert!(!(this == nil && other == nil));

    let mut this_map = HashMap::from([(this, CGAffineTransformIdentity)]);
    let mut other_map = HashMap::from([(other, CGAffineTransformIdentity)]);
    let mut this_superlayer = this;
    let mut this_transform = CGAffineTransformIdentity;
    let mut other_superlayer = other;
    let mut other_transform = CGAffineTransformIdentity;
    let (common_ancestor, this_transform, other_transform) = loop {
        if this_superlayer != nil {
            let this_hostobj: &CALayerHostObject = env.objc.borrow(this_superlayer);
            let next = this_hostobj.superlayer;
            let next_transform =
                this_transform.concat(this_hostobj.superlayer_to_layer_transform());
            if need_common_ancestor && next != nil {
                if let Some(&other_transform) = other_map.get(&next) {
                    break (next, next_transform, other_transform);
                }
                this_map.insert(next, next_transform);
            }
            this_superlayer = next;
            this_transform = next_transform;
        }

        if other_superlayer != nil {
            let other_hostobj: &CALayerHostObject = env.objc.borrow(other_superlayer);
            let next = other_hostobj.superlayer;
            let next_transform =
                other_transform.concat(other_hostobj.superlayer_to_layer_transform());
            if need_common_ancestor && next != nil {
                if let Some(&this_transform) = this_map.get(&next) {
                    break (next, this_transform, next_transform);
                }
                other_map.insert(next, next_transform);
            }
            other_superlayer = next;
            other_transform = next_transform;
        }

        if this_superlayer == nil && other_superlayer == nil {
            if need_common_ancestor {
                // Disconnected layers (e.g. one was removed from its
                // superview, or a CATransition snapshot layer is being
                // queried after it was detached) have no path between
                // them. Real Core Animation tolerates this and returns
                // the identity transform from the partial walk; mirror
                // that instead of panicking.
                log!(
                    "Warning: Layers {:?} and {:?} have no common ancestor; \
                     falling back to identity transform.",
                    this,
                    other
                );
                break (nil, this_transform, other_transform);
            } else {
                break (nil, this_transform, other_transform);
            }
        }
    };

    let _ = common_ancestor;
    other_transform.concat(this_transform.invert())
}

/// One of the numbers in the value for a key path. See
/// [`CALayerHostObject::geometry_fields`].
pub(super) fn geometry_value(
    env: &mut Environment,
    value: id,
    path: &str,
    index: usize,
) -> CGFloat {
    match path {
        "transform.translation" | "bounds.size" => {
            let size: CGSize = msg![env; value CGSizeValue];
            [size.width, size.height][index]
        }
        "bounds.origin" => {
            let origin: CGPoint = msg![env; value CGPointValue];
            [origin.x, origin.y][index]
        }
        _ => msg![env; value floatValue],
    }
}

/// Add a default implicit `CABasicAnimation` for a property change on a layer.
///
/// When a CALayer's animatable property is changed outside of an explicit
/// animation block, Core Animation implicitly animates the transition using
/// the layer's default action (a `CABasicAnimation` over ~0.25s, controlled by
/// the current `CATransaction`). UIView-backing layers opt out of this (see
/// `set_use_implicit_animations`), matching UIKit's behaviour where view
/// property changes are only animated inside an animation block.
fn add_default_implied_basic_animation(
    env: &mut Environment,
    layer: id,
    key_path: &'static str,
    from_value: id,
    to_value: id,
) {
    let key_path = get_static_str(env, key_path);
    let animation = msg_class![env; CABasicAnimation animationWithKeyPath:key_path];
    () = msg![env; animation setFromValue: from_value];
    () = msg![env; animation setToValue: to_value];
    ca_transaction::State::add_animation(env, layer, animation);
}

/// Enable or disable implicit animations for property changes on a layer.
pub fn set_use_implicit_animations(env: &mut Environment, layer: id, enable: bool) {
    env.objc
        .borrow_mut::<CALayerHostObject>(layer)
        .use_implicit_animations = enable;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> CGRect {
        CGRect {
            origin: CGPoint { x, y },
            size: CGSize {
                width: w,
                height: h,
            },
        }
    }

    #[test]
    fn translucent_background_keeps_clear_pixels_in_guest_drawing() {
        let mut layer = CALayerHostObject::default();
        layer.opaque = true;
        assert!(layer.can_discard_drawing_alpha());
        for alpha in [0.0, 0.5, 1.0] {
            layer.background_color = Some(CGColorHostObject {
                color_space_name: "RGB",
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: alpha,
            });
            assert_eq!(layer.can_discard_drawing_alpha(), alpha == 1.0);
        }
        layer.opaque = false;
        assert!(!layer.can_discard_drawing_alpha());
    }

    #[test]
    fn contents_gravity_positions_contents() {
        let bounds = rect(0.0, 0.0, 160.0, 60.0);
        let size = CGSize {
            width: 63.0,
            height: 35.0,
        };
        let at = |gravity| contents_rect_for_gravity(gravity, bounds, size);
        assert_eq!(at(kCAGravityResize), bounds);
        assert_eq!(at("unknown"), bounds);
        assert_eq!(at(kCAGravityCenter), rect(48.5, 12.5, 63.0, 35.0));
        assert_eq!(at(kCAGravityLeft), rect(0.0, 12.5, 63.0, 35.0));
        assert_eq!(at(kCAGravityRight), rect(97.0, 12.5, 63.0, 35.0));
        // Gravity names follow a Y-up axis: "top" is the maximum-Y edge.
        assert_eq!(at(kCAGravityTop), rect(48.5, 25.0, 63.0, 35.0));
        assert_eq!(at(kCAGravityBottomLeft), rect(0.0, 0.0, 63.0, 35.0));

        let square = CGSize {
            width: 10.0,
            height: 10.0,
        };
        let fit = contents_rect_for_gravity(kCAGravityResizeAspect, bounds, square);
        assert_eq!(fit, rect(50.0, 0.0, 60.0, 60.0));
        let fill = contents_rect_for_gravity(kCAGravityResizeAspectFill, bounds, square);
        assert_eq!(fill, rect(0.0, -50.0, 160.0, 160.0));
    }
}
