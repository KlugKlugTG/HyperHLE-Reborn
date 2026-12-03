/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CGShading.h`
//!
//! A `CGShading` describes a colour blend that varies along a linear axis
//! (axial) or between two circles (radial). Unlike a `CGGradient`, the
//! colours come from a guest-supplied `CGFunction` (see `cg_function.rs`)
//! that is evaluated with a single parameter: 0 at the start of the
//! geometry and 1 at its end.
//!
//! Useful resources:
//! - Apple's [`CGShading` reference](https://developer.apple.com/documentation/coregraphics/cgshading)
//! - [Quartz 2D Programming Guide: Shadings](https://developer.apple.com/library/archive/documentation/GraphicsImaging/Conceptual/drawingwithquartz2d/dq_shadings/dq_shadings.html)

use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::core_foundation::{CFRelease, CFRetain, CFTypeRef};
use crate::frameworks::core_graphics::cg_color_space::{
    kCGColorSpaceModelCMYK, kCGColorSpaceModelMonochrome, CGColorSpaceCreateDeviceRGB,
    CGColorSpaceGetModel, CGColorSpaceRef, CGColorSpaceRelease, CGColorSpaceRetain,
};
use crate::mem::GuestUSize;
use crate::frameworks::core_graphics::cg_function::{
    CGFunctionRef, CGFunctionRelease, CGFunctionRetain,
};
use crate::frameworks::core_graphics::{CGFloat, CGPoint};
use crate::objc::{objc_classes, nil, ClassExports, HostObject};
use crate::Environment;

pub type CGShadingRef = CFTypeRef;

/// The geometry along which a shading's colour varies. Points are in the
/// coordinate space of the context the shading is drawn into.
#[derive(Clone, Copy)]
pub enum CGShadingGeometry {
    /// Linear blend along the axis from `start` (parameter 0) to `end`
    /// (parameter 1).
    Axial { start: CGPoint, end: CGPoint },
    /// Blend between the circle (`start`, `start_radius`) at parameter 0 and
    /// the circle (`end`, `end_radius`) at parameter 1.
    Radial {
        start: CGPoint,
        start_radius: CGFloat,
        end: CGPoint,
        end_radius: CGFloat,
    },
}

/// A degenerate axial shading, used when a host object has to be
/// zero-initialised (`objc::ObjC::borrow` requires `Default`).
impl Default for CGShadingGeometry {
    fn default() -> Self {
        CGShadingGeometry::Axial {
            start: CGPoint::default(),
            end: CGPoint::default(),
        }
    }
}

#[derive(Default)]
pub struct CGShadingHostObject {
    /// Retained. Tells us how to interpret the function's output components.
    pub color_space: CGColorSpaceRef,
    /// Retained. 1-in, N-out colour function.
    pub function: CGFunctionRef,
    pub geometry: CGShadingGeometry,
    /// Paint beyond the start of the geometry with the start colour?
    pub extend_start: bool,
    /// Paint beyond the end of the geometry with the end colour?
    pub extend_end: bool,
}
impl HostObject for CGShadingHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// CGShading is a CFType in Apple's implementation; here it needs a class
// whose name isn't visible to apps.
@implementation _touchHLE_CGShading: NSObject

- (())dealloc {
    let (color_space, function) = {
        let host = env.objc.borrow::<CGShadingHostObject>(this);
        (host.color_space, host.function)
    };
    // Releasing the function is what fires the guest's `releaseInfo`
    // callback when the shading held the last reference to it.
    CGFunctionRelease(env, function);
    CGColorSpaceRelease(env, color_space);
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

};

fn create_shading(
    env: &mut Environment,
    color_space: CGColorSpaceRef,
    function: CGFunctionRef,
    geometry: CGShadingGeometry,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    if function.is_null() {
        // Apple's header marks `function` as nullable and the result as
        // nullable; a shading without a function has no colours to paint.
        log!("Warning: CGShadingCreate: NULL function, returning NULL");
        return nil;
    }
    let color_space = if color_space.is_null() {
        // Apple documents `space` as nullable. Without it the function's
        // output can't be interpreted, so fall back to device RGB (the
        // space used by the bitmap contexts this emulator draws into).
        log!("Warning: CGShadingCreate: NULL color space, assuming device RGB");
        CGColorSpaceCreateDeviceRGB(env)
    } else {
        CGColorSpaceRetain(env, color_space)
    };
    CGFunctionRetain(env, function);

    let host_object = Box::new(CGShadingHostObject {
        color_space,
        function,
        geometry,
        extend_start,
        extend_end,
    });
    let class = env.objc.get_known_class("_touchHLE_CGShading", &mut env.mem);
    env.objc.alloc_object(class, host_object, &mut env.mem)
}

/// `CGShadingRef CGShadingCreateAxial(CGColorSpaceRef space, CGPoint start,
///   CGPoint end, CGFunctionRef function, bool extendStart, bool extendEnd)`
///
/// <https://developer.apple.com/documentation/coregraphics/cgshadingcreateaxial>
fn CGShadingCreateAxial(
    env: &mut Environment,
    color_space: CGColorSpaceRef,
    start: CGPoint,
    end: CGPoint,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    create_shading(
        env,
        color_space,
        function,
        CGShadingGeometry::Axial { start, end },
        extend_start,
        extend_end,
    )
}

/// `CGShadingRef CGShadingCreateRadial(CGColorSpaceRef space, CGPoint start,
///   CGFloat startRadius, CGPoint end, CGFloat endRadius,
///   CGFunctionRef function, bool extendStart, bool extendEnd)`
///
/// <https://developer.apple.com/documentation/coregraphics/cgshadingcreateradial>
#[allow(clippy::too_many_arguments)]
fn CGShadingCreateRadial(
    env: &mut Environment,
    color_space: CGColorSpaceRef,
    start: CGPoint,
    start_radius: CGFloat,
    end: CGPoint,
    end_radius: CGFloat,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    create_shading(
        env,
        color_space,
        function,
        CGShadingGeometry::Radial {
            start,
            start_radius,
            end,
            end_radius,
        },
        extend_start,
        extend_end,
    )
}

/// `CGShadingRef CGShadingRetain(CGShadingRef shading)` — like `CFRetain`,
/// but tolerates NULL.
pub fn CGShadingRetain(env: &mut Environment, shading: CGShadingRef) -> CGShadingRef {
    if !shading.is_null() {
        CFRetain(env, shading)
    } else {
        shading
    }
}

/// `void CGShadingRelease(CGShadingRef shading)` — like `CFRelease`, but
/// tolerates NULL.
pub fn CGShadingRelease(env: &mut Environment, shading: CGShadingRef) {
    if !shading.is_null() {
        CFRelease(env, shading);
    }
}

/// `CFTypeID CGShadingGetTypeID(void)`
fn CGShadingGetTypeID(env: &mut Environment) -> GuestUSize {
    let class = env.objc.get_known_class("_touchHLE_CGShading", &mut env.mem);
    class.to_bits()
}

// MARK: - Parameter and colour maths

/// Position of `point` along the axis `start` → `end`: 0 at `start`, 1 at
/// `end`. Returns `None` when the point lies outside the axis and the
/// shading doesn't extend that far, or when the axis is degenerate (in which
/// case Quartz has no direction to vary the colour along).
pub fn axial_parameter(
    point: CGPoint,
    start: CGPoint,
    end: CGPoint,
    extend_start: bool,
    extend_end: bool,
) -> Option<CGFloat> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let length_squared = dx * dx + dy * dy;
    // Written so that NaN and infinities are rejected too.
    if length_squared <= 0.0 || !length_squared.is_finite() {
        return None;
    }
    let t = ((point.x - start.x) * dx + (point.y - start.y) * dy) / length_squared;
    if !t.is_finite() {
        return None;
    }
    if (t < 0.0 && !extend_start) || (t > 1.0 && !extend_end) {
        return None;
    }
    Some(t)
}

/// How many times the guest function is evaluated per drawn shading. The
/// results are interpolated linearly, so the number of host↔guest
/// transitions doesn't depend on the number of pixels painted. Shading
/// functions are blends, so this is visually indistinguishable from
/// evaluating every pixel.
pub const COLOR_TABLE_SAMPLES: usize = 256;

/// The guest function's colours, sampled once and then interpolated.
pub struct ShadingColorTable {
    /// RGBA in the context's working (device RGB) space, straight alpha.
    samples: Vec<(CGFloat, CGFloat, CGFloat, CGFloat)>,
}

impl ShadingColorTable {
    /// Colour at parameter `t`. Parameters outside 0…1 come from the
    /// nearest end of the table: a `CGFunction` clips its input to its
    /// domain, and a shading's domain is 0…1.
    pub fn sample(&self, t: CGFloat) -> (CGFloat, CGFloat, CGFloat, CGFloat) {
        let count = self.samples.len();
        if count == 0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        if count == 1 {
            return self.samples[0];
        }
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        let position = t * (count - 1) as CGFloat;
        let index = (position.floor() as usize).min(count - 1);
        let next = (index + 1).min(count - 1);
        let fraction = position - index as CGFloat;
        let lo = self.samples[index];
        let hi = self.samples[next];
        (
            lo.0 + fraction * (hi.0 - lo.0),
            lo.1 + fraction * (hi.1 - lo.1),
            lo.2 + fraction * (hi.2 - lo.2),
            lo.3 + fraction * (hi.3 - lo.3),
        )
    }
}

/// Interpret one evaluation of a shading function as straight-alpha device
/// RGB. Apple's header: the function is "a 1-in, N-out function, where N is
/// one more (for alpha) than the number of color components in the shading's
/// color space". Functions that omit the alpha output are treated as opaque.
fn components_to_rgba(
    model: crate::frameworks::core_graphics::cg_color_space::CGColorSpaceModel,
    components: &[CGFloat],
) -> (CGFloat, CGFloat, CGFloat, CGFloat) {
    let component = |index: usize, default: CGFloat| {
        components.get(index).copied().unwrap_or(default)
    };
    match model {
        kCGColorSpaceModelMonochrome => {
            let gray = component(0, 0.0);
            (gray, gray, gray, component(1, 1.0))
        }
        kCGColorSpaceModelCMYK => {
            let cyan = component(0, 0.0);
            let magenta = component(1, 0.0);
            let yellow = component(2, 0.0);
            let black = component(3, 0.0);
            (
                (1.0 - cyan) * (1.0 - black),
                (1.0 - magenta) * (1.0 - black),
                (1.0 - yellow) * (1.0 - black),
                component(4, 1.0),
            )
        }
        // RGB and anything we don't model: the first four outputs are
        // red, green, blue and alpha.
        _ => (
            component(0, 0.0),
            component(1, 0.0),
            component(2, 0.0),
            component(3, 1.0),
        ),
    }
}

/// Evaluate the guest function across 0…1 and convert the results to device
/// RGBA. Must not be called while the shading's host object is borrowed.
pub fn build_color_table(
    env: &mut Environment,
    color_space: CGColorSpaceRef,
    function: CGFunctionRef,
) -> ShadingColorTable {
    if function.is_null() {
        // Nothing to evaluate. An empty table samples as transparent, so
        // drawing the shading leaves the context untouched.
        return ShadingColorTable {
            samples: Vec::new(),
        };
    }
    let model = CGColorSpaceGetModel(env, color_space);
    let mut samples = Vec::with_capacity(COLOR_TABLE_SAMPLES);
    for index in 0..COLOR_TABLE_SAMPLES {
        let t = index as CGFloat / (COLOR_TABLE_SAMPLES - 1) as CGFloat;
        let components = super::cg_function::evaluate(env, function, &[t]);
        samples.push(components_to_rgba(model, &components));
    }
    ShadingColorTable { samples }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CGShadingCreateAxial(_, _, _, _, _, _)),
    export_c_func!(CGShadingCreateRadial(_, _, _, _, _, _, _, _)),
    export_c_func!(CGShadingRetain(_)),
    export_c_func!(CGShadingRelease(_)),
    export_c_func!(CGShadingGetTypeID()),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32, y: f32) -> CGPoint {
        CGPoint { x, y }
    }

    #[test]
    fn axial_parameter_is_the_projection_onto_the_axis() {
        let start = point(10.0, 0.0);
        let end = point(20.0, 0.0);
        assert_eq!(axial_parameter(point(10.0, 5.0), start, end, false, false), Some(0.0));
        assert_eq!(axial_parameter(point(15.0, -3.0), start, end, false, false), Some(0.5));
        assert_eq!(axial_parameter(point(20.0, 0.0), start, end, false, false), Some(1.0));
    }

    #[test]
    fn axial_parameter_honours_the_extension_flags() {
        let start = point(0.0, 0.0);
        let end = point(0.0, 10.0);
        assert_eq!(axial_parameter(point(4.0, -2.0), start, end, false, false), None);
        assert_eq!(axial_parameter(point(4.0, -2.0), start, end, true, false), Some(-0.2));
        assert_eq!(axial_parameter(point(4.0, 12.0), start, end, false, false), None);
        assert_eq!(axial_parameter(point(4.0, 12.0), start, end, false, true), Some(1.2));
    }

    #[test]
    fn axial_parameter_rejects_degenerate_axes() {
        let origin = point(3.0, 3.0);
        assert_eq!(axial_parameter(point(1.0, 1.0), origin, origin, true, true), None);
        let infinite = point(f32::INFINITY, 0.0);
        assert_eq!(axial_parameter(origin, origin, infinite, true, true), None);
    }

    #[test]
    fn colour_table_interpolates_and_clamps() {
        let table = ShadingColorTable {
            samples: vec![(0.0, 0.0, 0.0, 1.0), (1.0, 1.0, 1.0, 0.0)],
        };
        assert_eq!(table.sample(0.0), (0.0, 0.0, 0.0, 1.0));
        assert_eq!(table.sample(1.0), (1.0, 1.0, 1.0, 0.0));
        assert_eq!(table.sample(0.25), (0.25, 0.25, 0.25, 0.75));
        // The function clips its input to its domain, so do we.
        assert_eq!(table.sample(-3.0), (0.0, 0.0, 0.0, 1.0));
        assert_eq!(table.sample(7.0), (1.0, 1.0, 1.0, 0.0));
        assert_eq!(table.sample(f32::NAN), (0.0, 0.0, 0.0, 1.0));
    }

    #[test]
    fn colour_table_handles_degenerate_tables() {
        let empty = ShadingColorTable { samples: Vec::new() };
        assert_eq!(empty.sample(0.5), (0.0, 0.0, 0.0, 0.0));
        let single = ShadingColorTable {
            samples: vec![(0.2, 0.4, 0.6, 0.8)],
        };
        assert_eq!(single.sample(0.9), (0.2, 0.4, 0.6, 0.8));
    }

    #[test]
    fn function_output_is_converted_from_the_colour_space() {
        // Device RGB with alpha.
        assert_eq!(
            components_to_rgba(1, &[0.1, 0.2, 0.3, 0.4]),
            (0.1, 0.2, 0.3, 0.4)
        );
        // Device RGB without an alpha output is opaque.
        assert_eq!(components_to_rgba(1, &[0.1, 0.2, 0.3]), (0.1, 0.2, 0.3, 1.0));
        // Device gray.
        assert_eq!(
            components_to_rgba(kCGColorSpaceModelMonochrome, &[0.5, 0.25]),
            (0.5, 0.5, 0.5, 0.25)
        );
        // Device CMYK.
        assert_eq!(
            components_to_rgba(kCGColorSpaceModelCMYK, &[0.0, 0.0, 0.0, 1.0, 1.0]),
            (0.0, 0.0, 0.0, 1.0)
        );
    }
}
