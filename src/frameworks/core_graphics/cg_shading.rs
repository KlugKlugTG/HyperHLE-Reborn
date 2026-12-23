/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CGShading.h`
//!
//! Axial and radial shadings, painted by `CGContextDrawShading`. The
//! shading's `CGFunction` is sampled once into a 256-entry table (cached on
//! the shading) and then looked up per pixel, because the guest function
//! can't be called while the bitmap is borrowed for drawing.

use super::cg_bitmap_context::{
    CGBitmapContextDrawer, CGBitmapContextGetHeight, CGBitmapContextGetWidth,
};
use super::cg_color_space::{CGColorSpaceGetNumberOfComponents, CGColorSpaceRef};
use super::cg_context::{CGContextGetCTM, CGContextHostObject, CGContextRef};
use super::cg_function::{self, CGFunctionRef};
use super::{CGFloat, CGPoint, CGRect, CGSize};
use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::core_foundation::{CFRelease, CFRetain, CFTypeRef};
use crate::objc::{nil, objc_classes, ClassExports, HostObject};
use crate::Environment;

pub type CGShadingRef = CFTypeRef;

const LUT_SIZE: usize = 256;

#[derive(Copy, Clone)]
enum ShadingKind {
    Axial {
        start: (f64, f64),
        end: (f64, f64),
    },
    Radial {
        start: (f64, f64),
        start_radius: f64,
        end: (f64, f64),
        end_radius: f64,
    },
}

// Required by `ObjC::borrow` (host objects must be `Default`). Only used as a
// placeholder: real shadings are always built by `alloc_shading`.
impl Default for ShadingKind {
    fn default() -> Self {
        ShadingKind::Axial {
            start: (0.0, 0.0),
            end: (0.0, 0.0),
        }
    }
}

#[derive(Default)]
struct CGShadingHostObject {
    kind: ShadingKind,
    /// Retained.
    function: CGFunctionRef,
    /// Retained.
    color_space: CGColorSpaceRef,
    extend_start: bool,
    extend_end: bool,
    /// Premultiplication-free RGBA samples of the function over t = 0..1,
    /// filled on first draw.
    lut: Option<Vec<[f32; 4]>>,
}
impl HostObject for CGShadingHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation _touchHLE_CGShading: NSObject

- (())dealloc {
    let (function, space) = {
        let h = env.objc.borrow::<CGShadingHostObject>(this);
        (h.function, h.color_space)
    };
    if !function.is_null() {
        CFRelease(env, function);
    }
    if !space.is_null() {
        CFRelease(env, space);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

};

// MARK: - Pure math

/// Maps one function output to RGBA. CG requires the function to return the
/// colour space's components plus alpha, so the component count is taken from
/// the output length rather than from the colour space object.
fn components_to_rgba(v: &[CGFloat]) -> [f32; 4] {
    let c = |i: usize| v.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    match v.len() {
        0 => [0.0, 0.0, 0.0, 1.0],
        1 => [c(0), c(0), c(0), 1.0],      // gray
        2 => [c(0), c(0), c(0), c(1)],     // gray + alpha
        3 => [c(0), c(1), c(2), 1.0],      // RGB
        4 => [c(0), c(1), c(2), c(3)],     // RGB + alpha
        _ => {
            // CMYK + alpha
            let k = 1.0 - c(3);
            [(1.0 - c(0)) * k, (1.0 - c(1)) * k, (1.0 - c(2)) * k, c(4)]
        }
    }
}

fn lut_color(lut: &[[f32; 4]], t: f64) -> [f32; 4] {
    let last = lut.len() - 1;
    let pos = t.clamp(0.0, 1.0) * last as f64;
    let i = (pos.floor() as usize).min(last);
    let j = (i + 1).min(last);
    let f = (pos - i as f64) as f32;
    let mut out = [0.0; 4];
    for k in 0..4 {
        out[k] = lut[i][k] + (lut[j][k] - lut[i][k]) * f;
    }
    out
}

/// The shading parameter `t` (0..=1) at user-space point `p`, or `None` when
/// the point is not painted.
fn parameter_at(
    kind: ShadingKind,
    extend_start: bool,
    extend_end: bool,
    p: (f64, f64),
) -> Option<f64> {
    match kind {
        ShadingKind::Axial { start, end } => {
            let (dx, dy) = (end.0 - start.0, end.1 - start.1);
            let len2 = dx * dx + dy * dy;
            if len2 == 0.0 {
                return None;
            }
            let t = ((p.0 - start.0) * dx + (p.1 - start.1) * dy) / len2;
            if t < 0.0 {
                extend_start.then_some(0.0)
            } else if t > 1.0 {
                extend_end.then_some(1.0)
            } else {
                Some(t)
            }
        }
        ShadingKind::Radial {
            start,
            start_radius: r0,
            end,
            end_radius: r1,
        } => {
            // Circles c(s) = C0 + s(C1 - C0), r(s) = r0 + s(r1 - r0). Find
            // the largest valid s with |p - c(s)| = r(s) (later circles
            // paint over earlier ones):  a s^2 - 2 b s + c = 0.
            let (cdx, cdy) = (end.0 - start.0, end.1 - start.1);
            let dr = r1 - r0;
            let (pdx, pdy) = (p.0 - start.0, p.1 - start.1);
            let a = cdx * cdx + cdy * cdy - dr * dr;
            let b = pdx * cdx + pdy * cdy + r0 * dr;
            let c = pdx * pdx + pdy * pdy - r0 * r0;

            let candidates: [f64; 2] = if a.abs() < 1e-12 {
                if b.abs() < 1e-12 {
                    return None;
                }
                [c / (2.0 * b), f64::NAN]
            } else {
                let disc = b * b - a * c;
                if disc < 0.0 {
                    return None;
                }
                let sq = disc.sqrt();
                let (s1, s2) = ((b + sq) / a, (b - sq) / a);
                if s1 >= s2 {
                    [s1, s2]
                } else {
                    [s2, s1]
                }
            };
            for s in candidates {
                if !s.is_finite() || r0 + s * dr < 0.0 {
                    continue;
                }
                if s < 0.0 {
                    if extend_start {
                        return Some(0.0);
                    }
                    continue;
                }
                if s > 1.0 {
                    if extend_end {
                        return Some(1.0);
                    }
                    continue;
                }
                return Some(s);
            }
            None
        }
    }
}

// MARK: - Construction

// Quartz passes one input and expects all colour components plus alpha.
// https://developer.apple.com/library/archive/documentation/GraphicsImaging/Conceptual/drawingwithquartz2d/dq_shadings/dq_shadings.html
fn function_is_usable(
    env: &mut Environment,
    space: CGColorSpaceRef,
    function: CGFunctionRef,
) -> bool {
    let (domain, range) = cg_function::dimensions(env, function);
    let components = CGColorSpaceGetNumberOfComponents(env, space) as usize;
    domain == 1 && range == components + 1
}

fn alloc_shading(
    env: &mut Environment,
    kind: ShadingKind,
    space: CGColorSpaceRef,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    CFRetain(env, space);
    CFRetain(env, function);
    let class = env.objc.get_known_class("_touchHLE_CGShading", &mut env.mem);
    env.objc.alloc_object(
        class,
        Box::new(CGShadingHostObject {
            kind,
            function,
            color_space: space,
            extend_start,
            extend_end,
            lut: None,
        }),
        &mut env.mem,
    )
}

// CFGetTypeID uses the class pointer of the object.
fn CGShadingGetTypeID(env: &mut Environment) -> u32 {
    env.objc
        .get_known_class("_touchHLE_CGShading", &mut env.mem)
        .to_bits()
}

fn CGShadingCreateAxial(
    env: &mut Environment,
    space: CGColorSpaceRef,
    start: CGPoint,
    end: CGPoint,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    if space.is_null() || function.is_null() {
        return nil;
    }
    if ![start.x, start.y, end.x, end.y].iter().all(|v| v.is_finite()) {
        return nil;
    }
    if !function_is_usable(env, space, function) {
        log_dbg!("CGShadingCreateAxial: incompatible function dimensions");
        return nil;
    }
    let kind = ShadingKind::Axial {
        start: (start.x as f64, start.y as f64),
        end: (end.x as f64, end.y as f64),
    };
    alloc_shading(env, kind, space, function, extend_start, extend_end)
}

fn CGShadingCreateRadial(
    env: &mut Environment,
    space: CGColorSpaceRef,
    start: CGPoint,
    start_radius: CGFloat,
    end: CGPoint,
    end_radius: CGFloat,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    if space.is_null() || function.is_null() {
        return nil;
    }
    let all = [start.x, start.y, start_radius, end.x, end.y, end_radius];
    if !all.iter().all(|v| v.is_finite()) || start_radius < 0.0 || end_radius < 0.0 {
        return nil;
    }
    if !function_is_usable(env, space, function) {
        log_dbg!("CGShadingCreateRadial: incompatible function dimensions");
        return nil;
    }
    let kind = ShadingKind::Radial {
        start: (start.x as f64, start.y as f64),
        start_radius: start_radius as f64,
        end: (end.x as f64, end.y as f64),
        end_radius: end_radius as f64,
    };
    alloc_shading(env, kind, space, function, extend_start, extend_end)
}

pub fn CGShadingRetain(env: &mut Environment, shading: CGShadingRef) -> CGShadingRef {
    if !shading.is_null() {
        CFRetain(env, shading)
    } else {
        shading
    }
}

pub fn CGShadingRelease(env: &mut Environment, shading: CGShadingRef) {
    if !shading.is_null() {
        CFRelease(env, shading);
    }
}

// MARK: - Drawing

/// Samples the guest function over t = 0..1. Cached on the shading, so the
/// function must be pure (CG itself makes the same assumption).
fn shading_lut(env: &mut Environment, shading: CGShadingRef) -> Vec<[f32; 4]> {
    let (cached, function) = {
        let h = env.objc.borrow::<CGShadingHostObject>(shading);
        (h.lut.clone(), h.function)
    };
    if let Some(lut) = cached {
        return lut;
    }
    let lut: Vec<[f32; 4]> = (0..LUT_SIZE)
        .map(|i| {
            let t = i as CGFloat / (LUT_SIZE - 1) as CGFloat;
            let out = cg_function::evaluate(env, function, &[t]);
            components_to_rgba(&out)
        })
        .collect();
    env.objc.borrow_mut::<CGShadingHostObject>(shading).lut = Some(lut.clone());
    lut
}

/// The bitmap drawer applies the context's clip mask to each sample.
fn CGContextDrawShading(env: &mut Environment, context: CGContextRef, shading: CGShadingRef) {
    if context.is_null() || shading.is_null() {
        return;
    }
    let (kind, extend_start, extend_end) = {
        let h = env.objc.borrow::<CGShadingHostObject>(shading);
        (h.kind, h.extend_start, h.extend_end)
    };
    let lut = shading_lut(env, shading);

    // Inverse of the CTM, so each device pixel can be mapped back to user
    // space. The packed fields are copied out by value.
    let ctm = CGContextGetCTM(env, context);
    let (m_a, m_b, m_c, m_d, m_tx, m_ty) = (
        ctm.a as f64,
        ctm.b as f64,
        ctm.c as f64,
        ctm.d as f64,
        ctm.tx as f64,
        ctm.ty as f64,
    );
    let det = m_a * m_d - m_b * m_c;
    if !det.is_finite() || det.abs() < 1e-12 {
        return;
    }
    let to_user = |x: f64, y: f64| -> (f64, f64) {
        let (dx, dy) = (x - m_tx, y - m_ty);
        ((m_d * dx - m_c * dy) / det, (m_a * dy - m_b * dx) / det)
    };

    let width = CGBitmapContextGetWidth(env, context) as f64;
    let height = CGBitmapContextGetHeight(env, context) as f64;
    if width < 1.0 || height < 1.0 {
        return;
    }

    // The user-space bounding box of the whole bitmap.
    let corners = [
        to_user(0.0, 0.0),
        to_user(width, 0.0),
        to_user(0.0, height),
        to_user(width, height),
    ];
    let min_x = corners.iter().map(|p| p.0).fold(f64::MAX, f64::min);
    let min_y = corners.iter().map(|p| p.1).fold(f64::MAX, f64::min);
    let max_x = corners.iter().map(|p| p.0).fold(f64::MIN, f64::max);
    let max_y = corners.iter().map(|p| p.1).fold(f64::MIN, f64::max);
    let user_rect = CGRect {
        origin: CGPoint {
            x: min_x as f32,
            y: min_y as f32,
        },
        size: CGSize {
            width: (max_x - min_x) as f32,
            height: (max_y - min_y) as f32,
        },
    };

    let state = env.objc.borrow::<CGContextHostObject>(context);
    let alpha = state.alpha;
    let blend = state.blend_mode != 17; // kCGBlendModeCopy
    let mut drawer = CGBitmapContextDrawer::new(&env.objc, &mut env.mem, context);
    for ((x, y), _) in drawer.iter_transformed_pixels(user_rect) {
        let p = to_user(x as f64 + 0.5, y as f64 + 0.5);
        let Some(t) = parameter_at(kind, extend_start, extend_end, p) else {
            continue;
        };
        let [r, g, b, a] = lut_color(&lut, t);
        let a = a * alpha;
        // A transparent Copy replaces the destination; source-over does not.
        if blend && a == 0.0 {
            continue;
        }
        drawer.put_srgba_pixel((x, y), (r, g, b, a), blend);
    }
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CGShadingGetTypeID()),
    export_c_func!(CGShadingCreateAxial(_, _, _, _, _, _)),
    export_c_func!(CGShadingCreateRadial(_, _, _, _, _, _, _, _)),
    export_c_func!(CGShadingRetain(_)),
    export_c_func!(CGShadingRelease(_)),
    export_c_func!(CGContextDrawShading(_, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    const AXIAL: ShadingKind = ShadingKind::Axial {
        start: (0.0, 0.0),
        end: (10.0, 0.0),
    };
    const RADIAL: ShadingKind = ShadingKind::Radial {
        start: (0.0, 0.0),
        start_radius: 0.0,
        end: (0.0, 0.0),
        end_radius: 10.0,
    };

    #[test]
    fn axial_inside() {
        assert_eq!(parameter_at(AXIAL, false, false, (5.0, 0.0)), Some(0.5));
    }

    #[test]
    fn axial_extension() {
        assert_eq!(parameter_at(AXIAL, false, false, (-1.0, 0.0)), None);
        assert_eq!(parameter_at(AXIAL, true, false, (-1.0, 0.0)), Some(0.0));
        assert_eq!(parameter_at(AXIAL, false, false, (11.0, 0.0)), None);
        assert_eq!(parameter_at(AXIAL, false, true, (11.0, 0.0)), Some(1.0));
    }

    #[test]
    fn axial_zero_length_paints_nothing() {
        let kind = ShadingKind::Axial {
            start: (1.0, 1.0),
            end: (1.0, 1.0),
        };
        assert_eq!(parameter_at(kind, true, true, (1.0, 1.0)), None);
    }

    #[test]
    fn radial_concentric() {
        assert_eq!(parameter_at(RADIAL, false, false, (5.0, 0.0)), Some(0.5));
        // Outside the end circle.
        assert_eq!(parameter_at(RADIAL, false, false, (20.0, 0.0)), None);
        assert_eq!(parameter_at(RADIAL, false, true, (20.0, 0.0)), Some(1.0));
    }

    #[test]
    fn lut_interpolates_and_clamps() {
        let lut = [[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
        assert_eq!(lut_color(&lut, 0.5)[0], 0.5);
        assert_eq!(lut_color(&lut, -1.0)[0], 0.0);
        assert_eq!(lut_color(&lut, 1.0)[0], 1.0);
        assert_eq!(lut_color(&lut, 2.0)[0], 1.0);
    }

    #[test]
    fn components_by_length() {
        assert_eq!(components_to_rgba(&[]), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(components_to_rgba(&[0.5, 0.25]), [0.5, 0.5, 0.5, 0.25]);
        assert_eq!(components_to_rgba(&[1.0, 0.5, 0.0]), [1.0, 0.5, 0.0, 1.0]);
        // Out-of-range values are clamped.
        assert_eq!(components_to_rgba(&[2.0, -1.0, 0.5]), [1.0, 0.0, 0.5, 1.0]);
        // CMYK + alpha: no ink is white.
        assert_eq!(
            components_to_rgba(&[0.0, 0.0, 0.0, 0.0, 1.0]),
            [1.0, 1.0, 1.0, 1.0]
        );
    }
}
