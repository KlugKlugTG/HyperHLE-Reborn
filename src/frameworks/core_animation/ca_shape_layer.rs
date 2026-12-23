/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! https://developer.apple.com/documentation/quartzcore/cashapelayer

use super::ca_layer::{
    alloc_layer, kCAFillRuleEvenOdd, kCAFillRuleNonZero, kCALineCapButt, kCALineCapRound,
    kCALineCapSquare, kCALineJoinBevel, kCALineJoinMiter, kCALineJoinRound,
};
use crate::frameworks::core_graphics::cg_color::{self, CGColorRef};
use crate::frameworks::core_graphics::cg_context::*;
use crate::frameworks::core_graphics::cg_path::{CGPathCreateCopy, CGPathRef, CGPathRelease};
use crate::frameworks::core_graphics::CGFloat;
use crate::frameworks::foundation::ns_string::{get_static_str, to_rust_string};
use crate::objc::{id, msg, msg_super, nil, objc_classes, release, retain, ClassExports};
use crate::Environment;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct State {
    shapes: HashMap<id, Shape>,
}

#[derive(Clone)]
struct Shape {
    path: CGPathRef,
    fill: CGColorRef,
    stroke: CGColorRef,
    width: CGFloat,
    miter: CGFloat,
    cap: i32,
    join: i32,
    even_odd: bool,
    start: CGFloat,
    end: CGFloat,
    dash_phase: CGFloat,
    dash_pattern: id,
}

fn shape(env: &Environment, layer: id) -> &Shape {
    &env.framework_state.core_animation.shapes.shapes[&layer]
}

fn shape_mut(env: &mut Environment, layer: id) -> &mut Shape {
    env.framework_state.core_animation.shapes.shapes.get_mut(&layer).unwrap()
}

fn set_color(env: &mut Environment, layer: id, color: CGColorRef, fill: bool) {
    retain(env, color);
    let shape = shape_mut(env, layer);
    let old = std::mem::replace(if fill { &mut shape.fill } else { &mut shape.stroke }, color);
    release(env, old);
    () = msg![env; layer setNeedsDisplay];
}

pub(super) const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation CAShapeLayer: CALayer

+ (id)alloc {
    let layer = alloc_layer(env, this);
    let black = cg_color::from_rgba(env, (0.0, 0.0, 0.0, 1.0));
    env.framework_state.core_animation.shapes.shapes.insert(layer, Shape {
        path: nil, fill: black, stroke: nil, width: 1.0, miter: 10.0,
        cap: 0, join: 0, even_odd: false, start: 0.0, end: 1.0,
        dash_phase: 0.0, dash_pattern: nil,
    });
    () = msg![env; layer setNeedsDisplayOnBoundsChange:true];
    layer
}

- (())dealloc {
    if let Some(shape) = env.framework_state.core_animation.shapes.shapes.remove(&this) {
        CGPathRelease(env, shape.path);
        release(env, shape.fill);
        release(env, shape.stroke);
        release(env, shape.dash_pattern);
    }
    msg_super![env; this dealloc]
}

- (CGPathRef)path { shape(env, this).path }
- (())setPath:(CGPathRef)path {
    let path = if path.is_null() { nil } else { CGPathCreateCopy(env, path) };
    let old = std::mem::replace(&mut shape_mut(env, this).path, path);
    CGPathRelease(env, old);
    () = msg![env; this setNeedsDisplay];
}

- (CGColorRef)fillColor { shape(env, this).fill }
- (())setFillColor:(CGColorRef)color { set_color(env, this, color, true); }
- (CGColorRef)strokeColor { shape(env, this).stroke }
- (())setStrokeColor:(CGColorRef)color { set_color(env, this, color, false); }

- (CGFloat)lineWidth { shape(env, this).width }
- (())setLineWidth:(CGFloat)width {
    shape_mut(env, this).width = width.max(0.0);
    () = msg![env; this setNeedsDisplay];
}
- (CGFloat)miterLimit { shape(env, this).miter }
- (())setMiterLimit:(CGFloat)limit {
    shape_mut(env, this).miter = limit.max(0.0);
    () = msg![env; this setNeedsDisplay];
}

- (id)lineCap {
    let name = match shape(env, this).cap {
        1 => kCALineCapRound, 2 => kCALineCapSquare, _ => kCALineCapButt,
    };
    get_static_str(env, name)
}
- (())setLineCap:(id)cap {
    let value = match &*to_rust_string(env, cap) {
        kCALineCapRound => 1, kCALineCapSquare => 2, _ => 0,
    };
    shape_mut(env, this).cap = value;
    () = msg![env; this setNeedsDisplay];
}
- (id)lineJoin {
    let name = match shape(env, this).join {
        1 => kCALineJoinRound, 2 => kCALineJoinBevel, _ => kCALineJoinMiter,
    };
    get_static_str(env, name)
}
- (())setLineJoin:(id)join {
    let value = match &*to_rust_string(env, join) {
        kCALineJoinRound => 1, kCALineJoinBevel => 2, _ => 0,
    };
    shape_mut(env, this).join = value;
    () = msg![env; this setNeedsDisplay];
}
- (id)fillRule {
    let rule = if shape(env, this).even_odd { kCAFillRuleEvenOdd } else { kCAFillRuleNonZero };
    get_static_str(env, rule)
}
- (())setFillRule:(id)rule {
    let even_odd = to_rust_string(env, rule) == kCAFillRuleEvenOdd;
    shape_mut(env, this).even_odd = even_odd;
    () = msg![env; this setNeedsDisplay];
}

- (CGFloat)strokeStart { shape(env, this).start }
- (())setStrokeStart:(CGFloat)start {
    shape_mut(env, this).start = start.clamp(0.0, 1.0);
    () = msg![env; this setNeedsDisplay];
}
- (CGFloat)strokeEnd { shape(env, this).end }
- (())setStrokeEnd:(CGFloat)end {
    shape_mut(env, this).end = end.clamp(0.0, 1.0);
    () = msg![env; this setNeedsDisplay];
}
- (CGFloat)lineDashPhase { shape(env, this).dash_phase }
- (())setLineDashPhase:(CGFloat)phase {
    shape_mut(env, this).dash_phase = phase;
    () = msg![env; this setNeedsDisplay];
}
- (id)lineDashPattern { shape(env, this).dash_pattern }
- (())setLineDashPattern:(id)pattern {
    let pattern: id = msg![env; pattern copy];
    let old = std::mem::replace(&mut shape_mut(env, this).dash_pattern, pattern);
    release(env, old);
    () = msg![env; this setNeedsDisplay];
}

- (())drawInContext:(CGContextRef)context {
    let properties = shape(env, this).clone();
    if properties.path == nil || context.is_null() {
        return;
    }
    CGContextSaveGState(env, context);
    CGContextBeginPath(env, context);
    if properties.fill != nil {
        CGContextSetFillColorWithColor(env, context, properties.fill);
        CGContextAddPath(env, context, properties.path);
        CGContextDrawPath(env, context, i32::from(properties.even_odd));
    }
    if properties.stroke != nil && properties.end > properties.start {
        CGContextSetStrokeColorWithColor(env, context, properties.stroke);
        CGContextSetLineWidth(env, context, properties.width);
        CGContextSetLineCap(env, context, properties.cap);
        CGContextSetLineJoin(env, context, properties.join);
        CGContextSetMiterLimit(env, context, properties.miter);
        let pattern = properties.dash_pattern;
        let count: u32 = msg![env; pattern count];
        let mut lengths = Vec::new();
        for index in 0..count {
            let number: id = msg![env; pattern objectAtIndex:index];
            lengths.push(msg![env; number floatValue]);
        }
        CGContextAddPath(env, context, properties.path);
        stroke_path_segment(env, context, properties.start, properties.end,
            properties.dash_phase, &lengths);
    }
    CGContextRestoreGState(env, context);
}

@end

};
