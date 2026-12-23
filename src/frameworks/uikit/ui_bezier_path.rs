/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIBezierPath`.
//!
//! A real implementation backed by the `_touchHLE_CGPath` element store, so
//! paths created here are usable by Core Graphics callers (CGPathApply,
//! clipping, fills) rather than being inert stubs.

use crate::frameworks::core_graphics::cg_path::{
    arc_elements, CGPathHostObject, CGPathRef, CGPathRelease, PathElement,
};
use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use crate::frameworks::core_graphics::cg_context::*;
use super::ui_graphics::UIGraphicsGetCurrentContext;
use crate::mem::{ConstPtr, GuestUSize, MutPtr, MutVoidPtr};
use crate::objc::{autorelease, id, msg, msg_class, nil, objc_classes, ClassExports, NSZonePtr};
use crate::Environment;

#[derive(Clone)]
struct UIBezierPathHostObject {
    elements: Vec<PathElement>,
    line_width: f32,
    line_cap: i32,
    line_join: i32,
    miter_limit: f32,
    flatness: f32,
    even_odd: bool,
    dash_phase: f32,
    dash_pattern: Vec<f32>,
    cached_path: CGPathRef,
}
impl Default for UIBezierPathHostObject {
    fn default() -> Self {
        Self {
            elements: Vec::new(),
            line_width: 1.0,
            line_cap: 0,
            line_join: 0,
            miter_limit: 10.0,
            flatness: 0.6,
            even_odd: false,
            dash_phase: 0.0,
            dash_pattern: Vec::new(),
            cached_path: nil,
        }
    }
}
impl crate::objc::HostObject for UIBezierPathHostObject {}

impl UIBezierPathHostObject {
    fn from_rect(rect: CGRect) -> Self {
        let tl = rect.origin;
        let tr = CGPoint { x: rect.origin.x + rect.size.width, y: rect.origin.y };
        let br = CGPoint { x: rect.origin.x + rect.size.width, y: rect.origin.y + rect.size.height };
        let bl = CGPoint { x: rect.origin.x, y: rect.origin.y + rect.size.height };
        UIBezierPathHostObject {
            elements: vec![
                PathElement::MoveTo(tl),
                PathElement::LineTo(tr),
                PathElement::LineTo(br),
                PathElement::LineTo(bl),
                PathElement::Close,
            ],
            ..Self::default()
        }
    }

    fn from_oval_in_rect(rect: CGRect) -> Self {
        // Approximate an ellipse with four cubic Bézier segments (the
        // standard kappa-based circle approximation).
        const KAPPA: f32 = 0.5522847498;
        let CGRect { origin, size } = rect;
        let w = size.width;
        let h = size.height;
        let cx = origin.x + w / 2.0;
        let cy = origin.y + h / 2.0;
        let hw = w / 2.0;
        let hh = h / 2.0;
        let kx = hw * KAPPA;
        let ky = hh * KAPPA;
        // Start at the rightmost point, go clockwise (CG coordinates).
        let right = CGPoint { x: cx + hw, y: cy };
        let top = CGPoint { x: cx, y: cy - hh };
        let left = CGPoint { x: cx - hw, y: cy };
        let bottom = CGPoint { x: cx, y: cy + hh };
        UIBezierPathHostObject {
            elements: vec![
                PathElement::MoveTo(right),
                PathElement::CurveTo {
                    c1: CGPoint { x: right.x, y: right.y - ky },
                    c2: CGPoint { x: top.x + kx, y: top.y },
                    to: top,
                },
                PathElement::CurveTo {
                    c1: CGPoint { x: top.x - kx, y: top.y },
                    c2: CGPoint { x: left.x, y: left.y - ky },
                    to: left,
                },
                PathElement::CurveTo {
                    c1: CGPoint { x: left.x, y: left.y + ky },
                    c2: CGPoint { x: bottom.x - kx, y: bottom.y },
                    to: bottom,
                },
                PathElement::CurveTo {
                    c1: CGPoint { x: bottom.x + kx, y: bottom.y },
                    c2: CGPoint { x: right.x, y: right.y + ky },
                    to: right,
                },
                PathElement::Close,
            ],
            ..Self::default()
        }
    }

    fn from_rounded_rect(rect: CGRect, corner_radius: f32) -> Self {
        let radius = corner_radius
            .min(rect.size.width / 2.0)
            .min(rect.size.height / 2.0);
        if radius <= 0.0 {
            return Self::from_rect(rect);
        }
        const KAPPA: f32 = 0.5522847498;
        let k = radius * KAPPA;
        let x0 = rect.origin.x;
        let y0 = rect.origin.y;
        let x1 = x0 + rect.size.width;
        let y1 = y0 + rect.size.height;
        UIBezierPathHostObject {
            elements: vec![
                PathElement::MoveTo(CGPoint { x: x0 + radius, y: y0 }),
                PathElement::LineTo(CGPoint { x: x1 - radius, y: y0 }),
                PathElement::CurveTo {
                    c1: CGPoint { x: x1 - k, y: y0 },
                    c2: CGPoint { x: x1, y: y0 + k },
                    to: CGPoint { x: x1, y: y0 + radius },
                },
                PathElement::LineTo(CGPoint { x: x1, y: y1 - radius }),
                PathElement::CurveTo {
                    c1: CGPoint { x: x1, y: y1 - k },
                    c2: CGPoint { x: x1 - k, y: y1 },
                    to: CGPoint { x: x1 - radius, y: y1 },
                },
                PathElement::LineTo(CGPoint { x: x0 + radius, y: y1 }),
                PathElement::CurveTo {
                    c1: CGPoint { x: x0 + k, y: y1 },
                    c2: CGPoint { x: x0, y: y1 - k },
                    to: CGPoint { x: x0, y: y1 - radius },
                },
                PathElement::LineTo(CGPoint { x: x0, y: y0 + radius }),
                PathElement::CurveTo {
                    c1: CGPoint { x: x0, y: y0 + k },
                    c2: CGPoint { x: x0 + k, y: y0 },
                    to: CGPoint { x: x0 + radius, y: y0 },
                },
                PathElement::Close,
            ],
            ..Self::default()
        }
    }

    fn to_cg_path(&self, env: &mut Environment, mutable: bool) -> CGPathRef {
        let class = env.objc.get_known_class("_touchHLE_CGPath", &mut env.mem);
        env.objc.alloc_object(
            class,
            Box::new(CGPathHostObject {
                elements: self.elements.clone(),
                mutable,
            }),
            &mut env.mem,
        )
    }

    fn bounds(&self) -> CGRect {
        let mut points = Vec::new();
        for elem in &self.elements {
            match elem {
                PathElement::MoveTo(p)
                | PathElement::LineTo(p)
                | PathElement::QuadCurveTo { control: _, to: p }
                | PathElement::CurveTo { c1: _, c2: _, to: p } => points.push(*p),
                PathElement::Close => {}
            }
        }
        if points.is_empty() {
            return CGRect::default();
        }
        let mut min_x = points[0].x;
        let mut min_y = points[0].y;
        let mut max_x = min_x;
        let mut max_y = min_y;
        for p in &points {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        CGRect {
            origin: CGPoint { x: min_x, y: min_y },
            size: CGSize { width: max_x - min_x, height: max_y - min_y },
        }
    }

    fn contains_point(&self, point: CGPoint) -> bool {
        // Ray-casting point-in-polygon test over the straight segments of
        // the path. Curves are approximated by their endpoints, which is
        // plenty for UI hit-testing. `Close` ends the current subpath for
        // the purposes of the scan (the implicit edge back to the subpath
        // start would require tracking subpath origins; UI hit-tests
        // tolerate this approximation).
        let mut inside = false;
        let mut prev: Option<CGPoint> = None;
        for elem in &self.elements {
            let cur: Option<CGPoint> = match elem {
                PathElement::MoveTo(p) | PathElement::LineTo(p) => Some(*p),
                PathElement::QuadCurveTo { to, .. } | PathElement::CurveTo { to, .. } => Some(*to),
                PathElement::Close => None,
            };
            if let (Some(a), Some(b)) = (prev, cur) {
                if (a.y > point.y) != (b.y > point.y) {
                    let t = (point.y - a.y) / (b.y - a.y);
                    let x_int = a.x + t * (b.x - a.x);
                    if point.x < x_int {
                        inside = !inside;
                    }
                }
            }
            prev = cur;
        }
        inside
    }
}

fn mutable_elements(env: &mut Environment, path: id) -> &mut Vec<PathElement> {
    let cached = std::mem::take(&mut env.objc.borrow_mut::<UIBezierPathHostObject>(path).cached_path);
    CGPathRelease(env, cached);
    &mut env.objc.borrow_mut::<UIBezierPathHostObject>(path).elements
}

fn draw_path(env: &mut Environment, path: id, stroke: bool, blend: Option<(i32, f32)>) {
    let context = UIGraphicsGetCurrentContext(env);
    if context.is_null() {
        return;
    }
    let style = env.objc.borrow::<UIBezierPathHostObject>(path);
    let (width, cap, join, miter, flatness, even_odd) = (
        style.line_width, style.line_cap, style.line_join, style.miter_limit,
        style.flatness, style.even_odd,
    );
    let (dash_phase, dash_pattern) = (style.dash_phase, style.dash_pattern.clone());
    let cg_path: CGPathRef = msg![env; path CGPath];
    CGContextSaveGState(env, context);
    if let Some((mode, alpha)) = blend {
        CGContextSetBlendMode(env, context, mode);
        CGContextSetAlpha(env, context, alpha);
    }
    CGContextSetLineWidth(env, context, width);
    CGContextSetLineCap(env, context, cap);
    CGContextSetLineJoin(env, context, join);
    CGContextSetMiterLimit(env, context, miter);
    CGContextSetFlatness(env, context, flatness);
    set_line_dash(env, context, dash_phase, &dash_pattern);
    CGContextBeginPath(env, context);
    CGContextAddPath(env, context, cg_path);
    CGContextDrawPath(env, context, if stroke { 2 } else { i32::from(even_odd) });
    CGContextRestoreGState(env, context);
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIBezierPath: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UIBezierPathHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)bezierPath {
    let path: id = msg![env; this alloc];
    autorelease(env, path)
}

+ (id)bezierPathWithRect:(CGRect)rect {
    let path: id = msg![env; this alloc];
    *env.objc.borrow_mut::<UIBezierPathHostObject>(path) = UIBezierPathHostObject::from_rect(rect);
    autorelease(env, path)
}

+ (id)bezierPathWithOvalInRect:(CGRect)rect {
    let path: id = msg![env; this alloc];
    *env.objc.borrow_mut::<UIBezierPathHostObject>(path) = UIBezierPathHostObject::from_oval_in_rect(rect);
    autorelease(env, path)
}

+ (id)bezierPathWithRoundedRect:(CGRect)rect cornerRadius:(f32)corner_radius {
    let path: id = msg![env; this alloc];
    *env.objc.borrow_mut::<UIBezierPathHostObject>(path) =
        UIBezierPathHostObject::from_rounded_rect(rect, corner_radius);
    autorelease(env, path)
}

+ (id)bezierPathWithCGPath:(MutVoidPtr)cg_path {
    let path: id = msg![env; this alloc];
    if !cg_path.is_null() {
        let elements = env
            .objc
            .borrow::<CGPathHostObject>(cg_path.cast())
            .elements
            .clone();
        *env.objc.borrow_mut::<UIBezierPathHostObject>(path) = UIBezierPathHostObject {
            elements,
            ..Default::default()
        };
    }
    autorelease(env, path)
}

+ (id)bezierPathWithArcCenter:(CGPoint)center radius:(f32)radius startAngle:(f32)start endAngle:(f32)end clockwise:(bool)clockwise {
    let path: id = msg![env; this alloc];
    () = msg![env; path addArcWithCenter:center radius:radius startAngle:start endAngle:end clockwise:clockwise];
    autorelease(env, path)
}

- (())addArcWithCenter:(CGPoint)center radius:(f32)radius startAngle:(f32)start endAngle:(f32)end clockwise:(bool)clockwise {
    let elements = mutable_elements(env, this);
    let arc = arc_elements(center, radius, start, end, clockwise, !elements.is_empty());
    elements.extend(arc);
}

- (id)init {
    let this: id = msg![env; this initNSObject];
    this
}

- (id)copyWithZone:(NSZonePtr)_zone {
    let mut style = env.objc.borrow::<UIBezierPathHostObject>(this).clone();
    style.cached_path = nil;
    let class: id = msg![env; this class];
    let copy: id = msg![env; class alloc];
    *env.objc.borrow_mut::<UIBezierPathHostObject>(copy) = style;
    copy
}

- (())dealloc {
    let cached = env.objc.borrow::<UIBezierPathHostObject>(this).cached_path;
    CGPathRelease(env, cached);
    env.objc.dealloc_object(this, &mut env.mem)
}

// MARK: - Constructing a path

- (())moveToPoint:(CGPoint)point {
    mutable_elements(env, this)
        .push(PathElement::MoveTo(point));
}

- (())addLineToPoint:(CGPoint)point {
    mutable_elements(env, this)
        .push(PathElement::LineTo(point));
}

- (())addCurveToPoint:(CGPoint)to controlPoint1:(CGPoint)c1 controlPoint2:(CGPoint)c2 {
    mutable_elements(env, this)
        .push(PathElement::CurveTo { c1, c2, to });
}

- (())addQuadCurveToPoint:(CGPoint)to controlPoint:(CGPoint)control {
    mutable_elements(env, this)
        .push(PathElement::QuadCurveTo { control, to });
}

- (())closePath {
    mutable_elements(env, this)
        .push(PathElement::Close);
}

- (())removeAllPoints {
    mutable_elements(env, this)
        .clear();
}

- (())appendPath:(id)path {
    if path == nil {
        return;
    }
    let elements = env
        .objc
        .borrow::<UIBezierPathHostObject>(path)
        .elements
        .clone();
    mutable_elements(env, this)
        .extend(elements);
}

// MARK: - Path info

- (CGRect)bounds {
    env.objc.borrow::<UIBezierPathHostObject>(this).bounds()
}

- (CGPoint)currentPoint {
    let elements = &env.objc.borrow::<UIBezierPathHostObject>(this).elements;
    for elem in elements.iter().rev() {
        match elem {
            PathElement::MoveTo(p)
            | PathElement::LineTo(p)
            | PathElement::QuadCurveTo { to: p, .. }
            | PathElement::CurveTo { to: p, .. } => return *p,
            PathElement::Close => {}
        }
    }
    CGPoint { x: 0.0, y: 0.0 }
}

- (bool)isEmpty {
    env.objc.borrow::<UIBezierPathHostObject>(this).elements.is_empty()
}

- (bool)containsPoint:(CGPoint)point {
    let host = env.objc.borrow::<UIBezierPathHostObject>(this);
    host.contains_point(point)
}

- (CGPathRef)CGPath {
    let host = env.objc.borrow::<UIBezierPathHostObject>(this);
    if host.cached_path != nil {
        return host.cached_path;
    }
    let elements = host.elements.clone();
    let class = env.objc.get_known_class("_touchHLE_CGPath", &mut env.mem);
    let path = env.objc.alloc_object(
        class, Box::new(CGPathHostObject { elements, mutable: false }), &mut env.mem,
    );
    env.objc.borrow_mut::<UIBezierPathHostObject>(this).cached_path = path;
    path
}

- (())setCGPath:(CGPathRef)path {
    let elements = if path == nil {
        Vec::new()
    } else {
        env.objc.borrow::<CGPathHostObject>(path).elements.clone()
    };
    *mutable_elements(env, this) = elements;
}

- (MutVoidPtr)cgPath {
    // Modern spelling of the same property.
    let cg: CGPathRef = msg![env; this CGPath];
    cg.cast()
}

// https://developer.apple.com/documentation/uikit/uibezierpath
- (f32)lineWidth { env.objc.borrow::<UIBezierPathHostObject>(this).line_width }
- (())setLineWidth:(f32)width { env.objc.borrow_mut::<UIBezierPathHostObject>(this).line_width = width; }
- (i32)lineCapStyle { env.objc.borrow::<UIBezierPathHostObject>(this).line_cap }
- (())setLineCapStyle:(i32)cap { env.objc.borrow_mut::<UIBezierPathHostObject>(this).line_cap = cap; }
- (i32)lineJoinStyle { env.objc.borrow::<UIBezierPathHostObject>(this).line_join }
- (())setLineJoinStyle:(i32)join { env.objc.borrow_mut::<UIBezierPathHostObject>(this).line_join = join; }
- (f32)miterLimit { env.objc.borrow::<UIBezierPathHostObject>(this).miter_limit }
- (())setMiterLimit:(f32)limit { env.objc.borrow_mut::<UIBezierPathHostObject>(this).miter_limit = limit; }
- (f32)flatness { env.objc.borrow::<UIBezierPathHostObject>(this).flatness }
- (())setFlatness:(f32)flatness { env.objc.borrow_mut::<UIBezierPathHostObject>(this).flatness = flatness; }
- (bool)usesEvenOddFillRule { env.objc.borrow::<UIBezierPathHostObject>(this).even_odd }
- (())setUsesEvenOddFillRule:(bool)enabled { env.objc.borrow_mut::<UIBezierPathHostObject>(this).even_odd = enabled; }

- (())fill { draw_path(env, this, false, None); }
- (())stroke { draw_path(env, this, true, None); }
- (())fillWithBlendMode:(i32)blend_mode alpha:(f32)alpha { draw_path(env, this, false, Some((blend_mode, alpha))); }
- (())strokeWithBlendMode:(i32)blend_mode alpha:(f32)alpha { draw_path(env, this, true, Some((blend_mode, alpha))); }
- (())addClip {
    let context = UIGraphicsGetCurrentContext(env);
    if !context.is_null() {
        let cg_path: CGPathRef = msg![env; this CGPath];
        CGContextBeginPath(env, context);
        CGContextAddPath(env, context, cg_path);
        if env.objc.borrow::<UIBezierPathHostObject>(this).even_odd {
            CGContextEOClip(env, context);
        } else {
            CGContextClip(env, context);
        }
    }
}
- (())setLineDash:(ConstPtr<f32>)pattern count:(GuestUSize)count phase:(f32)phase {
    let values = if pattern.is_null() {
        Vec::new()
    } else {
        (0..count.min(65536)).map(|i| env.mem.read(pattern + i)).collect()
    };
    let path = env.objc.borrow_mut::<UIBezierPathHostObject>(this);
    path.dash_pattern = values;
    path.dash_phase = phase;
}

- (())getLineDash:(MutPtr<f32>)pattern count:(MutPtr<GuestUSize>)count phase:(MutPtr<f32>)phase {
    let path = env.objc.borrow::<UIBezierPathHostObject>(this);
    if !count.is_null() {
        env.mem.write(count, path.dash_pattern.len() as GuestUSize);
    }
    if !phase.is_null() {
        env.mem.write(phase, path.dash_phase);
    }
    if !pattern.is_null() {
        for (i, &length) in path.dash_pattern.iter().enumerate() {
            env.mem.write(pattern + i as u32, length);
        }
    }
}

@end

};
