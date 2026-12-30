/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIGraphics.h`

use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::core_graphics::blend_mode::{kCGBlendModeCopy, CGBlendMode};
use crate::frameworks::core_graphics::cg_bitmap_context::{
    CGBitmapContextCreate, CGBitmapContextCreateImage,
};
use crate::frameworks::core_graphics::cg_context::{
    self, CGContextRef, CGContextRelease, CGContextRetain, CGContextScaleCTM, CGContextTranslateCTM,
};
use crate::frameworks::core_graphics::cg_image::{
    kCGImageAlphaNoneSkipFirst, kCGImageAlphaPremultipliedFirst, kCGImageByteOrder32Little,
    CGImageRelease,
};
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::mem::MutVoidPtr;
use crate::objc::{id, msg_class, nil};
use crate::{Environment, ThreadId};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct State {
    context_stacks: HashMap<ThreadId, Vec<(CGContextRef, Option<CGFloat>)>>,
}

// MARK: - Context stack

pub fn UIGraphicsPushContext(env: &mut Environment, context: CGContextRef) {
    push_context(env, context, None);
}

fn push_context(env: &mut Environment, context: CGContextRef, image_scale: Option<CGFloat>) {
    CGContextRetain(env, context);
    env.framework_state
        .uikit
        .ui_graphics
        .context_stacks
        .entry(env.current_thread)
        .or_default()
        .push((context, image_scale));
}

pub fn UIGraphicsPopContext(env: &mut Environment) {
    let stacks = &mut env.framework_state.uikit.ui_graphics.context_stacks;
    let Some(stack) = stacks.get_mut(&env.current_thread) else {
        return;
    };
    let entry = stack.pop();
    if stack.is_empty() {
        stacks.remove(&env.current_thread);
    }
    if let Some((context, _)) = entry {
        CGContextRelease(env, context);
    }
}

fn current_context(env: &Environment) -> Option<(CGContextRef, Option<CGFloat>)> {
    env.framework_state
        .uikit
        .ui_graphics
        .context_stacks
        .get(&env.current_thread)?
        .last()
        .copied()
}

pub fn UIGraphicsGetCurrentContext(env: &mut Environment) -> CGContextRef {
    current_context(env).map_or(nil, |(context, _)| context)
}

// MARK: - Image context

/// https://developer.apple.com/documentation/uikit/uigraphicsbeginimagecontextwithoptions(_:_:_:)
fn UIGraphicsBeginImageContextWithOptions(
    env: &mut Environment,
    size: CGSize,
    opaque: bool,
    scale: CGFloat,
) {
    let scale = if scale == 0.0 {
        super::ui_screen::screen_scale(env)
    } else {
        scale
    };
    let width = (size.width * scale).ceil() as u32;
    let height = (size.height * scale).ceil() as u32;
    let alpha = if opaque {
        kCGImageAlphaNoneSkipFirst
    } else {
        kCGImageAlphaPremultipliedFirst
    };
    let context = match width.checked_mul(4) {
        Some(stride) if width > 0 && height > 0 && stride.checked_mul(height).is_some() => {
            CGBitmapContextCreate(
                env,
                MutVoidPtr::null(),
                width,
                height,
                8,
                stride,
                nil,
                kCGImageByteOrder32Little | alpha,
            )
        }
        _ => nil,
    };
    if !context.is_null() {
        CGContextTranslateCTM(env, context, 0.0, height as CGFloat);
        CGContextScaleCTM(env, context, scale, -scale);
    }
    push_context(env, context, Some(scale));
    CGContextRelease(env, context);
}

fn UIGraphicsBeginImageContext(env: &mut Environment, size: CGSize) {
    UIGraphicsBeginImageContextWithOptions(env, size, false, 1.0);
}

/// Snapshot the current image context as a UIImage.
fn UIGraphicsGetImageFromCurrentImageContext(env: &mut Environment) -> id {
    let Some((context, Some(scale))) = current_context(env) else {
        return nil;
    };
    if context.is_null() {
        return nil;
    }
    let cg_image = CGBitmapContextCreateImage(env, context);
    let ui_image: id =
        msg_class![env; UIImage imageWithCGImage:cg_image scale:scale orientation:0i32];
    CGImageRelease(env, cg_image);
    ui_image
}

fn UIGraphicsEndImageContext(env: &mut Environment) {
    if matches!(current_context(env), Some((_, Some(_)))) {
        UIGraphicsPopContext(env);
    }
}

// MARK: - PDF context (stub)

fn UIGraphicsBeginPDFContextToFile(
    _env: &mut Environment,
    _path: id, // NSString*
    _bounds: CGRect,
    _document_info: id, // NSDictionary*
) -> bool {
    log!("UIGraphicsBeginPDFContextToFile: stubbed, returning false");
    false
}

fn UIGraphicsBeginPDFContextToData(
    _env: &mut Environment,
    _data: id, // NSMutableData*
    _bounds: CGRect,
    _document_info: id, // NSDictionary*
) {
    log!("UIGraphicsBeginPDFContextToData: stubbed");
}

fn UIGraphicsEndPDFContext(_env: &mut Environment) {
    log!("UIGraphicsEndPDFContext: stubbed");
}

fn UIGraphicsBeginPDFPage(_env: &mut Environment) {
    log!("UIGraphicsBeginPDFPage: stubbed");
}

fn UIGraphicsBeginPDFPageWithInfo(
    _env: &mut Environment,
    _bounds: CGRect,
    _page_info: id, // NSDictionary*
) {
    log!("UIGraphicsBeginPDFPageWithInfo: stubbed");
}

fn UIGraphicsGetPDFContextBounds(_env: &mut Environment) -> CGRect {
    CGRect {
        origin: crate::frameworks::core_graphics::CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: 0.0,
            height: 0.0,
        },
    }
}

// MARK: - Convenience rect fill / clip (commonly called without a full context
// setup)

/// <https://developer.apple.com/documentation/uikit/uirectfill(_:)>
fn UIRectFill(env: &mut Environment, rect: CGRect) {
    UIRectFillUsingBlendMode(env, rect, kCGBlendModeCopy);
}

fn UIRectFillUsingBlendMode(
    env: &mut Environment,
    rect: CGRect,
    blend_mode: CGBlendMode,
) {
    fill_rects(env, &[rect], blend_mode);
}

fn fill_rects(env: &mut Environment, rects: &[CGRect], blend_mode: CGBlendMode) {
    let ctx = UIGraphicsGetCurrentContext(env);
    if ctx.is_null() {
        return;
    }
    cg_context::CGContextSaveGState(env, ctx);
    cg_context::CGContextSetBlendMode(env, ctx, blend_mode);
    for &rect in rects {
        cg_context::CGContextFillRect(env, ctx, rect);
    }
    cg_context::CGContextRestoreGState(env, ctx);
}

/// A frame of one point inside the rectangle, in the fill color.
///
/// <https://developer.apple.com/documentation/uikit/uirectframe(_:)>
fn UIRectFrame(env: &mut Environment, rect: CGRect) {
    UIRectFrameUsingBlendMode(env, rect, kCGBlendModeCopy);
}

fn UIRectFrameUsingBlendMode(env: &mut Environment, rect: CGRect, blend_mode: CGBlendMode) {
    let CGRect { origin, size } = rect;
    if size.width <= 2.0 || size.height <= 2.0 {
        fill_rects(env, &[rect], blend_mode);
        return;
    }
    let edge = |x: CGFloat, y: CGFloat, width: CGFloat, height: CGFloat| CGRect {
        origin: CGPoint {
            x: origin.x + x,
            y: origin.y + y,
        },
        size: CGSize { width, height },
    };
    let edges = [
        edge(0.0, 0.0, size.width, 1.0),
        edge(0.0, size.height - 1.0, size.width, 1.0),
        edge(0.0, 1.0, 1.0, size.height - 2.0),
        edge(size.width - 1.0, 1.0, 1.0, size.height - 2.0),
    ];
    fill_rects(env, &edges, blend_mode);
}

fn UIRectClip(env: &mut Environment, rect: CGRect) {
    let ctx = UIGraphicsGetCurrentContext(env);
    if ctx.is_null() {
        return;
    }
    crate::frameworks::core_graphics::cg_context::CGContextClipToRect(env, ctx, rect);
}

pub const FUNCTIONS: FunctionExports = &[
    // Context stack
    export_c_func!(UIGraphicsPushContext(_)),
    export_c_func!(UIGraphicsPopContext()),
    export_c_func!(UIGraphicsGetCurrentContext()),
    // Image context
    export_c_func!(UIGraphicsBeginImageContext(_)),
    export_c_func!(UIGraphicsBeginImageContextWithOptions(_, _, _)),
    export_c_func!(UIGraphicsGetImageFromCurrentImageContext()),
    export_c_func!(UIGraphicsEndImageContext()),
    // PDF context stubs
    export_c_func!(UIGraphicsBeginPDFContextToFile(_, _, _)),
    export_c_func!(UIGraphicsBeginPDFContextToData(_, _, _)),
    export_c_func!(UIGraphicsEndPDFContext()),
    export_c_func!(UIGraphicsBeginPDFPage()),
    export_c_func!(UIGraphicsBeginPDFPageWithInfo(_, _)),
    export_c_func!(UIGraphicsGetPDFContextBounds()),
    // Rect helpers
    export_c_func!(UIRectFill(_)),
    export_c_func!(UIRectFillUsingBlendMode(_, _)),
    export_c_func!(UIRectFrame(_)),
    export_c_func!(UIRectFrameUsingBlendMode(_, _)),
    export_c_func!(UIRectClip(_)),
];
