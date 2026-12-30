/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CGBitmapContext.h`

use super::blend_mode::{composite, kCGBlendModeClear, kCGBlendModeNormal, CGBlendMode};
use super::cg_affine_transform::{CGAffineTransform, CGAffineTransformIdentity};
use super::cg_color_space::{
    kCGColorSpaceGenericCMYK, kCGColorSpaceGenericGray, kCGColorSpaceGenericRGB,
    kCGColorSpaceModelCMYK, kCGColorSpaceModelMonochrome, kCGColorSpaceModelRGB,
    alloc_color_space, CGColorSpaceHostObject, CGColorSpaceRef,
};
use super::cg_context::{CGContextHostObject, CGContextRef, CGContextSubclass};
use super::cg_image::{
    self, kCGBitmapAlphaInfoMask, kCGBitmapByteOrderMask, kCGImageAlphaFirst, kCGImageAlphaLast,
    kCGImageAlphaNone, kCGImageAlphaNoneSkipFirst, kCGImageAlphaNoneSkipLast, kCGImageAlphaOnly,
    kCGImageAlphaPremultipliedFirst, kCGImageAlphaPremultipliedLast, kCGImageByteOrder16Big,
    kCGImageByteOrder16Little, kCGImageByteOrder32Big, kCGImageByteOrder32Little,
    kCGImageByteOrderDefault, CGBitmapInfo, CGImageAlphaInfo, CGImageRef,
};
use super::{CGFloat, CGPoint, CGRect, CGSize};
use crate::dyld::{export_c_func, FunctionExports};
use crate::image::{gamma_decode, gamma_encode, Image};
use crate::mem::{GuestUSize, Mem, MutVoidPtr};
use crate::objc::ObjC;
use crate::Environment;

#[derive(Copy, Clone, Default)]
pub(super) struct CGBitmapContextData {
    pub(super) data: MutVoidPtr,
    pub(super) data_is_owned: bool,
    data_exposed: bool,
    layer_rows_top_down: bool,
    width: GuestUSize,
    height: GuestUSize,
    bits_per_component: GuestUSize,
    bytes_per_row: GuestUSize,
    color_space: &'static str,
    alpha_info: CGImageAlphaInfo,
    /// `bitmap_info & kCGBitmapByteOrderMask`.
    byte_order: CGBitmapInfo,
}

pub fn CGBitmapContextCreate(
    env: &mut Environment,
    data: MutVoidPtr,
    width: GuestUSize,
    height: GuestUSize,
    bits_per_component: GuestUSize,
    bytes_per_row: GuestUSize,
    color_space: CGColorSpaceRef,
    bitmap_info: u32,
) -> CGContextRef {
    let color_space_name = if color_space.is_null() {
        kCGColorSpaceGenericRGB
    } else {
        env.objc.borrow::<CGColorSpaceHostObject>(color_space).name
    };

    let component_count = match color_space_name {
        kCGColorSpaceGenericRGB => components_for_rgb(bitmap_info).unwrap_or(4),
        kCGColorSpaceGenericGray => components_for_gray(bitmap_info).unwrap_or(1),
        _ => {
            log!(
                "Warning: unknown color space '{}' in CGBitmapContextCreate, falling back to RGB",
                color_space_name
            );
            components_for_rgb(bitmap_info).unwrap_or(4)
        }
    };

    let color_space = color_space_name;

    let (data, data_is_owned, bytes_per_row) = if data.is_null() {
        let bytes_per_row = if bytes_per_row == 0 {
            let bytes_per_pixel = if bits_per_component == 5 {
                2
            } else {
                component_count
            };
            width.checked_mul(bytes_per_pixel).unwrap()
        } else {
            bytes_per_row
        };
        let total_size = bytes_per_row.checked_mul(height).unwrap();
        let data = env.mem.alloc(total_size);
        if data.is_null() {
            return crate::objc::nil;
        }
        (data, true, bytes_per_row)
    } else {
        (data, false, bytes_per_row)
    };

    let host_object = CGContextHostObject {
        subclass: CGContextSubclass::CGBitmapContext(CGBitmapContextData {
            data,
            data_is_owned,
            data_exposed: false,
            layer_rows_top_down: false,
            width,
            height,
            bits_per_component,
            bytes_per_row,
            color_space,
            alpha_info: bitmap_info & kCGBitmapAlphaInfoMask,
            byte_order: bitmap_info & kCGBitmapByteOrderMask,
        }),
        transform: CGAffineTransformIdentity,
        text_transform: None,
        rgb_fill_color: (0.0, 0.0, 0.0, 1.0),
        fill_color_space_model: match color_space_name {
            kCGColorSpaceGenericGray => kCGColorSpaceModelMonochrome,
            kCGColorSpaceGenericCMYK => kCGColorSpaceModelCMYK,
            _ => kCGColorSpaceModelRGB,
        },
        rgb_stroke_color: (0.0, 0.0, 0.0, 1.0),
        alpha: 1.0,
        line_width: 1.0,
        line_cap: 0,
        line_join: 0,
        dash_phase: 0.0,
        dash_lengths: Default::default(),
        miter_limit: 10.0,
        flatness: 0.0,
        blend_mode: 0,
        interpolation_quality: 2,
        // Quartz's default font state.
        font: crate::mem::Ptr::null(),
        font_size: 17.0,
        state_stack: Vec::new(),
        clip: None,
        path_elements: Vec::new(),
        // Apple defaults: rendering intent unspecified = `kCGRenderingIntentDefault` (0).
        rendering_intent: 0,
        shadow: crate::frameworks::core_graphics::cg_context::CGShadowState::default(),
    };

    let isa = env
        .objc
        .get_known_class("_touchHLE_CGContext", &mut env.mem);
    env.objc
        .alloc_object(isa, Box::new(host_object), &mut env.mem)
}

pub fn CGBitmapContextGetData(env: &mut Environment, context: CGContextRef) -> MutVoidPtr {
    let host = env.objc.borrow_mut::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(data) = &mut host.subclass;
    data.data_exposed = true;
    data.data
}

pub(crate) fn data_exposed(objc: &ObjC, context: CGContextRef) -> bool {
    let CGContextSubclass::CGBitmapContext(data) =
        objc.borrow::<CGContextHostObject>(context).subclass;
    data.data_exposed
}

pub(crate) fn set_layer_rows_top_down(env: &mut Environment, context: CGContextRef, value: bool) {
    let CGContextSubclass::CGBitmapContext(data) =
        &mut env.objc.borrow_mut::<CGContextHostObject>(context).subclass;
    data.layer_rows_top_down = value;
}

pub(crate) fn layer_rows_top_down(objc: &ObjC, context: CGContextRef) -> bool {
    let CGContextSubclass::CGBitmapContext(data) =
        objc.borrow::<CGContextHostObject>(context).subclass;
    data.layer_rows_top_down
}

pub(crate) fn is_bgrx(objc: &ObjC, context: CGContextRef) -> bool {
    let CGContextSubclass::CGBitmapContext(data) =
        objc.borrow::<CGContextHostObject>(context).subclass;
    data.alpha_info == kCGImageAlphaNoneSkipFirst && data.byte_order == kCGImageByteOrder32Little
}

pub fn CGBitmapContextGetWidth(env: &mut Environment, context: CGContextRef) -> GuestUSize {
    let host_obj = env.objc.borrow::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(bitmap_data) = host_obj.subclass;
    bitmap_data.width
}

pub fn CGBitmapContextGetHeight(env: &mut Environment, context: CGContextRef) -> GuestUSize {
    let host_obj = env.objc.borrow::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(bitmap_data) = host_obj.subclass;
    bitmap_data.height
}

fn CGBitmapContextGetBytesPerRow(env: &mut Environment, context: CGContextRef) -> GuestUSize {
    let host_obj = env.objc.borrow::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(bitmap_data) = host_obj.subclass;
    bitmap_data.bytes_per_row
}

/// The caller does not own the result.
/// <https://developer.apple.com/documentation/coregraphics/cgbitmapcontextgetcolorspace(_:)>
fn CGBitmapContextGetColorSpace(env: &mut Environment, context: CGContextRef) -> CGColorSpaceRef {
    if context.is_null() {
        return crate::objc::nil;
    }
    let host_obj = env.objc.borrow::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(bitmap_data) = host_obj.subclass;
    let color_space = alloc_color_space(env, bitmap_data.color_space);
    crate::objc::autorelease(env, color_space)
}

pub fn CGBitmapContextCreateImage(env: &mut Environment, context: CGContextRef) -> CGImageRef {
    let host_obj = env.objc.borrow::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(bitmap_data) = host_obj.subclass;

    if !matches!(bitmap_data.bits_per_component, 5 | 8) {
        log!("Warning: CGBitmapContextCreateImage called with bits_per_component = {}, which is not fully supported yet.", bitmap_data.bits_per_component);
    }

    let bpp = bytes_per_pixel(&bitmap_data) as usize;
    let data_size = bitmap_data.bytes_per_row * bitmap_data.height;

    let raw_pixels = env.mem.bytes_at(bitmap_data.data.cast(), data_size);

    let mut normalized_pixels =
        Vec::with_capacity((bitmap_data.width * bitmap_data.height * 4) as usize);

    let (r_offset, g_offset, b_offset, a_offset) = pixel_offsets(&bitmap_data);

    for y in 0..bitmap_data.height {
        let row_start = (y * bitmap_data.bytes_per_row) as usize;
        for x in 0..bitmap_data.width {
            let pixel_start = row_start + (x as usize * bpp);

            if pixel_start + bpp > raw_pixels.len() {
                normalized_pixels.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            if is_rgb555(&bitmap_data) {
                let (r, g, b) = read_rgb555(&bitmap_data, raw_pixels, pixel_start);
                normalized_pixels.extend_from_slice(&[r, g, b, 255]);
                continue;
            }

            let r = raw_pixels.get(pixel_start + r_offset).copied().unwrap_or(0);
            let g = raw_pixels.get(pixel_start + g_offset).copied().unwrap_or(0);
            let b = raw_pixels.get(pixel_start + b_offset).copied().unwrap_or(0);

            let a = if let Some(offset) = a_offset {
                raw_pixels.get(pixel_start + offset).copied().unwrap_or(255)
            } else {
                255
            };

            normalized_pixels.push(r);
            normalized_pixels.push(g);
            normalized_pixels.push(b);
            normalized_pixels.push(a);
        }
    }

    let image = Image::from_pixel_vec(normalized_pixels, (bitmap_data.width, bitmap_data.height));
    if is_rgb555(&bitmap_data) {
        cg_image::from_rgb555_image(env, image)
    } else if bitmap_data.color_space == kCGColorSpaceGenericGray && a_offset.is_none() {
        cg_image::from_grayscale_image(env, image)
    } else if cg_image::lacks_alpha(bitmap_data.alpha_info) {
        cg_image::from_no_alpha_image(env, image)
    } else {
        cg_image::from_image(env, image)
    }
}

fn components_for_rgb(bitmap_info: CGBitmapInfo) -> Result<GuestUSize, ()> {
    let byte_order = bitmap_info & kCGBitmapByteOrderMask;
    if !matches!(
        byte_order,
        kCGImageByteOrderDefault | kCGImageByteOrder32Big | kCGImageByteOrder32Little
    ) {
        return Err(());
    }

    let alpha_info = bitmap_info & kCGBitmapAlphaInfoMask;
    if (alpha_info | byte_order) != bitmap_info {
        return Err(());
    }
    match alpha_info & kCGBitmapAlphaInfoMask {
        kCGImageAlphaNone => Ok(3),
        kCGImageAlphaPremultipliedLast
        | kCGImageAlphaPremultipliedFirst
        | kCGImageAlphaLast
        | kCGImageAlphaFirst
        | kCGImageAlphaNoneSkipLast
        | kCGImageAlphaNoneSkipFirst => Ok(4),
        kCGImageAlphaOnly => Ok(1),
        _ => Err(()),
    }
}

fn components_for_gray(bitmap_info: CGBitmapInfo) -> Result<GuestUSize, ()> {
    let byte_order = bitmap_info & kCGBitmapByteOrderMask;
    if !matches!(
        byte_order,
        kCGImageByteOrderDefault
            | kCGImageByteOrder32Big
            | kCGImageByteOrder16Big
            | kCGImageByteOrder16Little
    ) {
        return Err(());
    }

    let alpha_info = bitmap_info & kCGBitmapAlphaInfoMask;
    if (alpha_info | byte_order) != bitmap_info {
        return Err(());
    }
    match alpha_info & kCGBitmapAlphaInfoMask {
        kCGImageAlphaNone => Ok(1),
        kCGImageAlphaPremultipliedLast
        | kCGImageAlphaPremultipliedFirst
        | kCGImageAlphaLast
        | kCGImageAlphaFirst
        | kCGImageAlphaNoneSkipLast
        | kCGImageAlphaNoneSkipFirst => Ok(2),
        kCGImageAlphaOnly => Ok(1),
        _ => Err(()),
    }
}

fn bytes_per_pixel(data: &CGBitmapContextData) -> GuestUSize {
    let &CGBitmapContextData {
        bits_per_component,
        color_space,
        alpha_info,
        ..
    } = data;
    if is_rgb555(data) {
        return 2;
    }
    if bits_per_component != 8 {
        // We don't currently support 16-bit-per-component or float bitmap
        // contexts. Clamp to the 8-bit interpretation so callers don't crash
        // outright; rendering may look wrong but the host stays alive.
        log!(
            "Warning: CGBitmapContext: unsupported bitsPerComponent {} (expected 8); \
             treating as 8.",
            bits_per_component
        );
    }
    match color_space {
        kCGColorSpaceGenericRGB => components_for_rgb(alpha_info).unwrap_or(4),
        kCGColorSpaceGenericGray => components_for_gray(alpha_info).unwrap_or(1),
        _ => components_for_rgb(alpha_info).unwrap_or(4),
    }
}

/// Whether this is the 16-bit RGB layout: 5 bits per component in a 16-bit
/// word whose top bit is unused (`kCGImageAlphaNoneSkipFirst`). It is the
/// only bits-per-component other than 8 that iPhone OS bitmap contexts
/// support. DoDonPachi Resurrection wraps its 16-bit texture data in one.
fn is_rgb555(data: &CGBitmapContextData) -> bool {
    data.bits_per_component == 5
}

fn rgb555_word_to_bytes(data: &CGBitmapContextData, word: u16) -> [u8; 2] {
    if data.byte_order == kCGImageByteOrder16Little {
        word.to_le_bytes()
    } else {
        word.to_be_bytes()
    }
}

/// Read the pixel at byte offset `idx` as 8-bit components.
fn read_rgb555(data: &CGBitmapContextData, pixels: &[u8], idx: usize) -> (u8, u8, u8) {
    let bytes = [pixels[idx], pixels[idx + 1]];
    let word = if data.byte_order == kCGImageByteOrder16Little {
        u16::from_le_bytes(bytes)
    } else {
        u16::from_be_bytes(bytes)
    };
    // Replicate the top bits into the bottom ones so 0x1f becomes 0xff.
    let expand = |c: u16| ((c << 3) | (c >> 2)) as u8;
    (
        expand((word >> 10) & 0x1f),
        expand((word >> 5) & 0x1f),
        expand(word & 0x1f),
    )
}

/// Write 8-bit components to the pixel at byte offset `idx`.
fn write_rgb555(data: &CGBitmapContextData, pixels: &mut [u8], idx: usize, rgb: (u8, u8, u8)) {
    let (r, g, b) = rgb;
    let word = (u16::from(r) >> 3) << 10 | (u16::from(g) >> 3) << 5 | u16::from(b) >> 3;
    pixels[idx..idx + 2].copy_from_slice(&rgb555_word_to_bytes(data, word));
}

fn get_pixels<'a>(data: &CGBitmapContextData, mem: &'a mut Mem) -> &'a mut [u8] {
    let pixel_data_size = data.height.checked_mul(data.bytes_per_row).unwrap();
    mem.bytes_at_mut(data.data.cast(), pixel_data_size)
}

fn blend_alpha(bg: f32, fg: f32) -> f32 {
    fg + bg * (1.0 - fg)
}

fn blend_straight(bg: (f32, f32, f32, f32), fg: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    if fg.3 == 0.0 {
        bg
    } else {
        let new_a = blend_alpha(bg.3, fg.3);
        (
            (fg.0 * fg.3 + bg.0 * bg.3 * (1.0 - fg.3)) / new_a,
            (fg.1 * fg.3 + bg.1 * bg.3 * (1.0 - fg.3)) / new_a,
            (fg.2 * fg.3 + bg.2 * bg.3 * (1.0 - fg.3)) / new_a,
            new_a,
        )
    }
}

fn blend_premultiplied(bg: (f32, f32, f32, f32), fg: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    (
        fg.0 + bg.0 * (1.0 - fg.3),
        fg.1 + bg.1 * (1.0 - fg.3),
        fg.2 + bg.2 * (1.0 - fg.3),
        blend_alpha(bg.3, fg.3),
    )
}

/// [composite] for pixels in the representation of the bitmap.
fn blend_with_mode(
    data: &CGBitmapContextData,
    mode: CGBlendMode,
    bg: (f32, f32, f32, f32),
    fg: (f32, f32, f32, f32),
) -> (f32, f32, f32, f32) {
    let premultiplied = matches!(
        data.alpha_info,
        kCGImageAlphaPremultipliedLast | kCGImageAlphaPremultipliedFirst
    );
    let to_premultiplied = |(r, g, b, a): (f32, f32, f32, f32)| {
        let scale = if premultiplied { 1.0 } else { a };
        [
            gamma_encode(r) * scale,
            gamma_encode(g) * scale,
            gamma_encode(b) * scale,
            a,
        ]
    };
    let [r, g, b, a] = composite(mode, to_premultiplied(bg), to_premultiplied(fg));
    // Without an alpha channel, the bitmap shows the result on black.
    let scale = match data.alpha_info {
        kCGImageAlphaLast | kCGImageAlphaFirst if a > 0.0 => 1.0 / a,
        _ => 1.0,
    };
    let convert = |c: f32| gamma_decode((c * scale).clamp(0.0, 1.0));
    (convert(r), convert(g), convert(b), a)
}

fn pixel_offsets(data: &CGBitmapContextData) -> (usize, usize, usize, Option<usize>) {
    let bpp = bytes_per_pixel(data);
    if data.color_space != kCGColorSpaceGenericGray {
        return cg_image::rgb_pixel_offsets(data.alpha_info, data.byte_order, bpp as usize);
    }
    let (gray, alpha) = match data.alpha_info {
        kCGImageAlphaPremultipliedLast | kCGImageAlphaLast => (0, Some(1)),
        kCGImageAlphaPremultipliedFirst | kCGImageAlphaFirst => (1, Some(0)),
        kCGImageAlphaNoneSkipFirst => (1, None),
        kCGImageAlphaOnly => (0, Some(0)),
        _ => (0, None),
    };
    let (gray, alpha) = if data.byte_order == kCGImageByteOrder16Little && bpp == 2 {
        (1 - gray, alpha.map(|a| 1 - a))
    } else {
        (gray, alpha)
    };
    (gray, gray, gray, alpha)
}

/// Offset of the unused byte in a pixel format without alpha, if it has one.
fn skipped_offset(data: &CGBitmapContextData) -> Option<usize> {
    let (r, g, b, alpha) = pixel_offsets(data);
    match (bytes_per_pixel(data), alpha) {
        (4, None) => Some(6 - r - g - b),
        (2, None) => Some(1 - r),
        _ => None,
    }
}

fn get_pixel(
    data: &CGBitmapContextData,
    pixels: &mut [u8],
    first_component_idx: usize,
) -> (f32, f32, f32, f32) {
    if is_rgb555(data) {
        let (r, g, b) = read_rgb555(data, pixels, first_component_idx);
        return (
            gamma_decode(r as f32 / 255.0),
            gamma_decode(g as f32 / 255.0),
            gamma_decode(b as f32 / 255.0),
            1.0,
        );
    }
    let pixel_offset = pixel_offsets(data);
    let pixel = (
        pixels[first_component_idx + pixel_offset.0] as f32 / 255.0,
        pixels[first_component_idx + pixel_offset.1] as f32 / 255.0,
        pixels[first_component_idx + pixel_offset.2] as f32 / 255.0,
        if let Some(alpha_offest) = pixel_offset.3 {
            pixels[first_component_idx + alpha_offest] as f32 / 255.0
        } else {
            1.0
        },
    );
    (
        gamma_decode(pixel.0),
        gamma_decode(pixel.1),
        gamma_decode(pixel.2),
        pixel.3,
    )
}

fn put_pixel(
    data: &CGBitmapContextData,
    pixels: &mut [u8],
    coords: (i32, i32),
    pixel: (CGFloat, CGFloat, CGFloat, CGFloat),
    mode: CGBlendMode,
    coverage: f32,
) {
    let (x, y) = coords;
    if x < 0 || y < 0 {
        return;
    }
    let (x, y) = (x as GuestUSize, y as GuestUSize);
    if x >= data.width || y >= data.height {
        return;
    }

    let y = data.height - 1 - y;
    let pixel_size = bytes_per_pixel(data);
    let first_component_idx = (y * data.bytes_per_row + x * pixel_size) as usize;

    let bg_pixel = get_pixel(data, pixels, first_component_idx);
    let (mut r, mut g, mut b, mut a) = if mode == kCGBlendModeNormal {
        match data.alpha_info {
            kCGImageAlphaLast | kCGImageAlphaFirst => blend_straight(bg_pixel, pixel),
            kCGImageAlphaPremultipliedLast | kCGImageAlphaPremultipliedFirst => {
                blend_premultiplied(bg_pixel, pixel)
            }
            kCGImageAlphaOnly => (pixel.0, pixel.1, pixel.2, blend_alpha(bg_pixel.3, pixel.3)),
            _ => blend_straight(bg_pixel, pixel),
        }
    } else {
        blend_with_mode(data, mode, bg_pixel, pixel)
    };
    if coverage < 1.0 {
        let fg = coverage;
        let bg = 1.0 - fg;
        let output_alpha = a * fg + bg_pixel.3 * bg;
        let (fg_weight, bg_weight) = if matches!(data.alpha_info, kCGImageAlphaLast | kCGImageAlphaFirst) && output_alpha > 0.0 {
            (fg * a / output_alpha, bg * bg_pixel.3 / output_alpha)
        } else {
            (fg, bg)
        };
        r = r * fg_weight + bg_pixel.0 * bg_weight;
        g = g * fg_weight + bg_pixel.1 * bg_weight;
        b = b * fg_weight + bg_pixel.2 * bg_weight;
        a = output_alpha;
    }
    let (r, g, b) = (gamma_encode(r), gamma_encode(g), gamma_encode(b));
    if is_rgb555(data) {
        let rgb = ((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8);
        write_rgb555(data, pixels, first_component_idx, rgb);
        return;
    }
    let pixel_offset = pixel_offsets(data);
    match data.alpha_info {
        kCGImageAlphaOnly => {
            pixels[first_component_idx] = (a * 255.0) as u8;
        }
        _ => {
            pixels[first_component_idx + pixel_offset.0] = (r * 255.0) as u8;
            pixels[first_component_idx + pixel_offset.1] = (g * 255.0) as u8;
            pixels[first_component_idx + pixel_offset.2] = (b * 255.0) as u8;
            // Drawing also makes the unused byte of e.g.
            // kCGImageAlphaNoneSkipLast opaque. Apps rely on it, for example
            // cocos2d uses such bitmaps as RGBA textures:
            // https://github.com/cocos2d/cocos2d-objc/blob/develop/cocos2d/CCTexture.m
            if let Some(alpha_offset) = pixel_offset.3.or_else(|| skipped_offset(data)) {
                pixels[first_component_idx + alpha_offset] = (a * 255.0) as u8;
            }
        }
    }
}

pub struct CGBitmapContextDrawer<'a> {
    bitmap_info: CGBitmapContextData,
    rgb_fill_color: (CGFloat, CGFloat, CGFloat, CGFloat),
    transform: CGAffineTransform,
    alpha: CGFloat,
    blend_mode: CGBlendMode,
    pixels: &'a mut [u8],
    clip: Option<std::rc::Rc<super::cg_context::ClipMask>>,
}
impl CGBitmapContextDrawer<'_> {
    pub fn new<'a>(
        objc: &ObjC,
        mem: &'a mut Mem,
        context: CGContextRef,
    ) -> CGBitmapContextDrawer<'a> {
        let &CGContextHostObject {
            subclass: CGContextSubclass::CGBitmapContext(bitmap_info),
            rgb_fill_color,
            transform,
            alpha,
            blend_mode,
            ref clip,
            ..
        } = objc.borrow(context);
        let pixels = get_pixels(&bitmap_info, mem);

        CGBitmapContextDrawer {
            bitmap_info,
            rgb_fill_color,
            transform,
            alpha,
            blend_mode,
            pixels,
            clip: clip.clone(),
        }
    }

    pub fn width(&self) -> GuestUSize {
        self.bitmap_info.width
    }

    /// Effective scale of the context's current transform: how many bitmap
    /// pixels one user-space unit covers. Text is rasterised at this
    /// resolution so it isn't blown up from point-sized glyph bitmaps.
    pub fn transform_scale(&self) -> f32 {
        let unit_x = self.transform.apply_to_size(CGSize {
            width: 1.0,
            height: 0.0,
        });
        let unit_y = self.transform.apply_to_size(CGSize {
            width: 0.0,
            height: 1.0,
        });
        unit_x
            .width
            .hypot(unit_x.height)
            .max(unit_y.width.hypot(unit_y.height))
    }
    pub fn height(&self) -> GuestUSize {
        self.bitmap_info.height
    }
    pub fn rgb_fill_color(&self) -> (CGFloat, CGFloat, CGFloat, CGFloat) {
        let alpha = self.rgb_fill_color.3 * self.alpha;
        let multiply_by = match self.bitmap_info.alpha_info {
            kCGImageAlphaPremultipliedLast | kCGImageAlphaPremultipliedFirst => alpha,
            _ => 1.0,
        };
        (
            gamma_decode(self.rgb_fill_color.0 * multiply_by),
            gamma_decode(self.rgb_fill_color.1 * multiply_by),
            gamma_decode(self.rgb_fill_color.2 * multiply_by),
            alpha,
        )
    }
    /// Draw a pixel with the blend mode of the context. `coverage` is the
    /// covered part of the pixel.
    pub fn put_pixel(
        &mut self,
        coords: (i32, i32),
        color: (CGFloat, CGFloat, CGFloat, CGFloat),
        coverage: f32,
    ) {
        let clip = self.clip.as_ref().map_or(255, |clip| clip.coverage_at(coords));
        let coverage = coverage * f32::from(clip) / 255.0;
        if coverage > 0.0 {
            put_pixel(
                &self.bitmap_info,
                self.pixels,
                coords,
                color,
                self.blend_mode,
                coverage,
            );
        }
    }

    /// Convert a straight sRGB source into the representation used by this
    /// bitmap's existing pixel blender, just as rgb_fill_color does.
    pub(super) fn put_srgba_pixel(
        &mut self,
        coords: (i32, i32),
        color: (CGFloat, CGFloat, CGFloat, CGFloat),
        coverage: f32,
    ) {
        let (r, g, b, a) = color;
        // With the normal mode, coverage has the same effect as alpha.
        let (a, coverage) = if self.blend_mode == kCGBlendModeNormal {
            (a * coverage, 1.0)
        } else {
            (a, coverage)
        };
        let a = a.clamp(0.0, 1.0);
        let factor = match self.bitmap_info.alpha_info {
            kCGImageAlphaPremultipliedLast | kCGImageAlphaPremultipliedFirst => a,
            _ => 1.0,
        };
        self.put_pixel(coords, (
            gamma_decode(r.clamp(0.0, 1.0) * factor),
            gamma_decode(g.clamp(0.0, 1.0) * factor),
            gamma_decode(b.clamp(0.0, 1.0) * factor),
            a,
        ), coverage);
    }

    pub fn iter_transformed_pixels(
        &self,
        untransformed_rect: CGRect,
    ) -> impl Iterator<Item = ((i32, i32), (f32, f32))> {
        let bounding_rect = self.transform.apply_to_rect(untransformed_rect);
        let x_start = bounding_rect.origin.x.round().max(0.0) as GuestUSize;
        let y_start = bounding_rect.origin.y.round().max(0.0) as GuestUSize;
        let x_end = (bounding_rect.origin.x + bounding_rect.size.width)
            .round()
            .min(self.width() as f32) as GuestUSize;
        let y_end = (bounding_rect.origin.y + bounding_rect.size.height)
            .round()
            .min(self.height() as f32) as GuestUSize;
        let inverse_transform = self.transform.invert();

        (y_start..y_end).flat_map(move |y| {
            (x_start..x_end).flat_map(move |x| {
                let untransformed = inverse_transform.apply_to_point(CGPoint {
                    x: x as f32 + 0.5,
                    y: y as f32 + 0.5,
                });
                let x_within =
                    (untransformed.x - untransformed_rect.origin.x) / untransformed_rect.size.width;
                let y_within = (untransformed.y - untransformed_rect.origin.y)
                    / untransformed_rect.size.height;
                if !(0.0..1.0).contains(&x_within) || !(0.0..1.0).contains(&y_within) {
                    None
                } else {
                    Some(((x as i32, y as i32), (x_within, y_within)))
                }
            })
        })
    }
}

pub(super) fn fill_rect(env: &mut Environment, context: CGContextRef, rect: CGRect, clear: bool) {
    let mut drawer = CGBitmapContextDrawer::new(&env.objc, &mut env.mem, context);
    if clear {
        drawer.blend_mode = kCGBlendModeClear;
    }
    let color = drawer.rgb_fill_color();
    for ((x, y), _) in drawer.iter_transformed_pixels(rect) {
        drawer.put_pixel((x, y), color, 1.0)
    }
}

pub(super) fn draw_image(
    env: &mut Environment,
    context: CGContextRef,
    rect: CGRect,
    image: CGImageRef,
    top_left_origin: bool,
) {
    draw_image_region(env, context, rect, image, top_left_origin, None, (None, None));
}

/// Draw a pixel-aligned image region, optionally repeating it at a scale.
pub(crate) fn draw_image_region(
    env: &mut Environment,
    context: CGContextRef,
    rect: CGRect,
    image: CGImageRef,
    top_left_origin: bool,
    source: Option<CGRect>,
    tile_scale: (Option<f32>, Option<f32>),
) {
    cg_image::refresh_image(env, image);
    let image = cg_image::borrow_image(&env.objc, image);
    let mut drawer = CGBitmapContextDrawer::new(&env.objc, &mut env.mem, context);
    let alpha = drawer.alpha;

    let (image_width, image_height) = image.dimensions();
    let source = source.unwrap_or(CGRect {
        origin: super::CGPoint::default(),
        size: super::CGSize {
            width: image_width as f32,
            height: image_height as f32,
        },
    });
    let destination_is_premultiplied = matches!(
        drawer.bitmap_info.alpha_info,
        kCGImageAlphaPremultipliedFirst | kCGImageAlphaPremultipliedLast
    );
    for ((x, y), (texel_x, texel_y)) in drawer.iter_transformed_pixels(rect) {
        let texel_y = if top_left_origin { texel_y } else { 1.0 - texel_y };
        let x_offset = match tile_scale.0 {
            Some(scale) => (texel_x * rect.size.width * scale) % source.size.width,
            None => source.size.width * texel_x,
        };
        let y_offset = match tile_scale.1 {
            Some(scale) => (texel_y * rect.size.height * scale) % source.size.height,
            None => source.size.height * texel_y,
        };
        let texel_x = (source.origin.x + x_offset) as u32;
        let texel_y = (source.origin.y + y_offset) as u32;
        let Some([r, g, b, a]) = image.get_pixel((texel_x, texel_y)) else {
            continue;
        };
        // Other modes can change the backdrop under transparent pixels.
        if (a == 0 || alpha == 0.0) && drawer.blend_mode == kCGBlendModeNormal {
            continue;
        }
        let source_alpha = f32::from(a) / 255.0;
        // Images store alpha-weighted components. The drawer's native color
        // representation depends on the destination's alpha format.
        let component_scale = if destination_is_premultiplied {
            alpha / 255.0
        } else {
            1.0 / f32::from(a.max(1))
        };
        let convert = |component| gamma_decode((f32::from(component) * component_scale).min(1.0));
        drawer.put_pixel((x, y), (convert(r), convert(g), convert(b), source_alpha * alpha), 1.0);
    }
}

#[allow(rustdoc::broken_intra_doc_links)]
pub fn get_data(objc: &ObjC, context: CGContextRef) -> (GuestUSize, GuestUSize, MutVoidPtr) {
    let host_obj = objc.borrow::<CGContextHostObject>(context);
    let CGContextSubclass::CGBitmapContext(bitmap_data) = host_obj.subclass;
    (bitmap_data.width, bitmap_data.height, bitmap_data.data)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CGBitmapContextCreate(_, _, _, _, _, _, _)),
    export_c_func!(CGBitmapContextCreateImage(_)),
    export_c_func!(CGBitmapContextGetData(_)),
    export_c_func!(CGBitmapContextGetColorSpace(_)),
    export_c_func!(CGBitmapContextGetWidth(_)),
    export_c_func!(CGBitmapContextGetHeight(_)),
    export_c_func!(CGBitmapContextGetBytesPerRow(_)),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn context(color_space: &'static str, bitmap_info: CGBitmapInfo) -> CGBitmapContextData {
        CGBitmapContextData {
            width: 1,
            height: 1,
            bits_per_component: 8,
            bytes_per_row: 4,
            color_space,
            alpha_info: bitmap_info & kCGBitmapAlphaInfoMask,
            byte_order: bitmap_info & kCGBitmapByteOrderMask,
            ..Default::default()
        }
    }

    #[test]
    fn rgb_component_offsets_follow_the_byte_order() {
        let rgb = kCGColorSpaceGenericRGB;
        // ARGB and RGBA words, stored big-endian.
        assert_eq!(
            pixel_offsets(&context(rgb, kCGImageAlphaPremultipliedFirst)),
            (1, 2, 3, Some(0))
        );
        assert_eq!(
            pixel_offsets(&context(
                rgb,
                kCGImageAlphaPremultipliedLast | kCGImageByteOrder32Big
            )),
            (0, 1, 2, Some(3))
        );
        // The same words stored little-endian: BGRA and ABGR in memory.
        assert_eq!(
            pixel_offsets(&context(
                rgb,
                kCGImageAlphaPremultipliedFirst | kCGImageByteOrder32Little
            )),
            (2, 1, 0, Some(3))
        );
        assert_eq!(
            pixel_offsets(&context(
                rgb,
                kCGImageAlphaPremultipliedLast | kCGImageByteOrder32Little
            )),
            (3, 2, 1, Some(0))
        );
        assert_eq!(
            pixel_offsets(&context(
                rgb,
                kCGImageAlphaNoneSkipFirst | kCGImageByteOrder32Little
            )),
            (2, 1, 0, None)
        );
    }

    #[test]
    fn gray_alpha_component_offsets_follow_the_byte_order() {
        let gray = kCGColorSpaceGenericGray;
        assert_eq!(
            pixel_offsets(&context(gray, kCGImageAlphaPremultipliedLast)),
            (0, 0, 0, Some(1))
        );
        assert_eq!(
            pixel_offsets(&context(
                gray,
                kCGImageAlphaPremultipliedLast | kCGImageByteOrder16Little
            )),
            (1, 1, 1, Some(0))
        );
        // A single component has no byte order to speak of.
        assert_eq!(
            pixel_offsets(&context(gray, kCGImageAlphaNone)),
            (0, 0, 0, None)
        );
    }

    #[test]
    fn little_endian_layouts_have_the_right_pixel_size() {
        let rgb = kCGColorSpaceGenericRGB;
        let gray = kCGColorSpaceGenericGray;
        let bgra = context(
            rgb,
            kCGImageAlphaPremultipliedFirst | kCGImageByteOrder32Little,
        );
        assert_eq!(bytes_per_pixel(&bgra), 4);
        let alpha_gray = context(
            gray,
            kCGImageAlphaPremultipliedLast | kCGImageByteOrder16Little,
        );
        assert_eq!(bytes_per_pixel(&alpha_gray), 2);
    }
}
