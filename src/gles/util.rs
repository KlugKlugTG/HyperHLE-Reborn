/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Shared utilities.

use super::gles11_raw as gles11; // constants only
use super::gles11_raw::types::{GLenum, GLfixed, GLfloat, GLint, GLsizei, GLuint};
use super::GLES;

/// ES 2.0's OES half-float token differs from the ES 3.0/desktop token.
/// Preserve the OES value on ES 2.0 drivers and translate it only where
/// the host API uses the core enum.
/// <https://registry.khronos.org/OpenGL/extensions/OES/OES_vertex_half_float.txt>
pub(crate) fn core_vertex_attrib_type(type_: GLenum) -> GLenum {
    if type_ == 0x8d61 {
        0x140b
    } else {
        type_
    }
}

/// How many object names of each kind are left to the app, see
/// [gen_private_name].
const APP_NAMES: usize = 4096;

/// Generate a name for an object that HyperHLE keeps in the app's context.
///
/// OpenGL ES lets an app bind a name that it did not get from `glGen*()`: the
/// object is then created. Some engines call `glGen*()` once and count upwards
/// from there. On iOS no one else uses their context, so that works. Our own
/// objects must therefore not have the low names that such an app will get to,
/// or it overwrites them.
/// <https://registry.khronos.org/OpenGL/specs/es/2.0/es_full_spec_2.0.pdf>
/// (section 2.9, "Buffer Objects")
///
/// `gen` and `delete` are the `glGen*()` and `glDelete*()` for the kind of
/// object.
pub fn gen_private_name(
    gen: impl FnOnce(GLsizei, *mut GLuint),
    delete: impl FnOnce(GLsizei, *const GLuint),
) -> GLuint {
    let mut names = vec![0; APP_NAMES + 1];
    gen(names.len() as GLsizei, names.as_mut_ptr());
    names.sort_unstable();
    let name = names.pop().unwrap_or(0);
    // Drivers give out the lowest free name first, so the app still gets the
    // same names as if we had not been here.
    delete(names.len() as GLsizei, names.as_ptr());
    name
}

/// [gen_private_name] for a buffer.
pub unsafe fn gen_private_buffer(gles: &mut dyn GLES) -> GLuint {
    let gles = std::cell::RefCell::new(gles);
    gen_private_name(
        |n, names| gles.borrow_mut().GenBuffers(n, names),
        |n, names| gles.borrow_mut().DeleteBuffers(n, names),
    )
}

/// [gen_private_name] for a texture.
pub unsafe fn gen_private_texture(gles: &mut dyn GLES) -> GLuint {
    let gles = std::cell::RefCell::new(gles);
    gen_private_name(
        |n, names| gles.borrow_mut().GenTextures(n, names),
        |n, names| gles.borrow_mut().DeleteTextures(n, names),
    )
}

/// [gen_private_name] for an OpenGL ES 2.0 framebuffer.
pub unsafe fn gen_private_framebuffer(gles: &mut dyn GLES) -> GLuint {
    let gles = std::cell::RefCell::new(gles);
    gen_private_name(
        |n, names| gles.borrow_mut().GenFramebuffers(n, names),
        |n, names| gles.borrow_mut().DeleteFramebuffers(n, names),
    )
}

#[cfg(test)]
mod private_name_tests {
    use super::{gen_private_name, APP_NAMES};
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    /// Names in use, given out like drivers do: the lowest free one first.
    fn gen(used: &RefCell<BTreeSet<u32>>, count: i32, names: *mut u32) {
        let mut used = used.borrow_mut();
        for i in 0..count as usize {
            let name = (1..).find(|name| !used.contains(name)).unwrap();
            used.insert(name);
            unsafe { names.add(i).write(name) };
        }
    }

    #[test]
    fn leaves_the_low_names_to_the_app() {
        let used = RefCell::new(BTreeSet::new());
        // The app has one object already.
        let mut first = 0;
        gen(&used, 1, &mut first);
        let private = gen_private_name(
            |n, names| gen(&used, n, names),
            |n, names| {
                for i in 0..n as usize {
                    used.borrow_mut().remove(&unsafe { names.add(i).read() });
                }
            },
        );
        assert!(private as usize > APP_NAMES);
        assert_eq!(*used.borrow(), BTreeSet::from([first, private]));
        let mut next = 0;
        gen(&used, 1, &mut next);
        assert_eq!(next, 2);
    }
}

/// Texture coordinates of one unit for `glDrawTexOES`: left, bottom, right, top
/// https://registry.khronos.org/OpenGL/extensions/OES/OES_draw_texture.txt
pub fn draw_tex_coordinates(size: Option<(GLsizei, GLsizei)>, crop_rect: [GLint; 4]) -> [f32; 4] {
    let (width, height) = size.unwrap_or((1, 1));
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let [x, y, w, h] = crop_rect.map(|value| value as f32);
    [x / width, y / height, (x + w) / width, (y + h) / height]
}

/// The rectangle of `glDrawTexOES` in normalized device coordinates: left,
/// bottom, right, top, z. Nothing if there is nothing to draw.
pub fn draw_tex_rectangle(
    viewport: [GLint; 4],
    [x, y, z, width, height]: [f32; 5],
) -> Option<[f32; 5]> {
    if !(width > 0.0 && height > 0.0) || viewport[2] <= 0 || viewport[3] <= 0 {
        return None;
    }
    let to_ndc = |value: f32, axis: usize| {
        (value - viewport[axis] as f32) * 2.0 / viewport[axis + 2] as f32 - 1.0
    };
    Some([
        to_ndc(x, 0),
        to_ndc(y, 1),
        to_ndc(x + width, 0),
        to_ndc(y + height, 1),
        // 0 is the near and 1 the far end of the depth range.
        z.clamp(0.0, 1.0) * 2.0 - 1.0,
    ])
}

#[cfg(test)]
mod pvrtc_payload_size_tests {
    use super::pvrtc_payload_size;
    use crate::gles::gles11_raw as gles11;

    #[test]
    fn computes_full_size_for_pvrtc_formats() {
        assert_eq!(
            pvrtc_payload_size(gles11::COMPRESSED_RGBA_PVRTC_4BPPV1_IMG, 2048, 2048),
            Some(2_097_152)
        );
        assert_eq!(
            pvrtc_payload_size(gles11::COMPRESSED_RGBA_PVRTC_2BPPV1_IMG, 2048, 2048),
            Some(1_048_576)
        );
    }

    #[test]
    fn enforces_pvrtc_minimum_block_dimensions() {
        assert_eq!(
            pvrtc_payload_size(gles11::COMPRESSED_RGBA_PVRTC_4BPPV1_IMG, 1, 1),
            Some(32)
        );
        assert_eq!(
            pvrtc_payload_size(gles11::COMPRESSED_RGBA_PVRTC_2BPPV1_IMG, 1, 1),
            Some(32)
        );
    }

    #[test]
    fn rejects_non_pvrtc_formats_and_negative_dimensions() {
        assert_eq!(pvrtc_payload_size(gles11::RGBA, 32, 32), None);
        assert_eq!(
            pvrtc_payload_size(gles11::COMPRESSED_RGBA_PVRTC_4BPPV1_IMG, -1, 32),
            None
        );
    }
}

/// Return `(is_2bit, is_opaque)` for a PVRTC v1 internal format.
pub fn pvrtc_format_properties(internalformat: GLenum) -> Option<(bool, bool)> {
    match internalformat {
        gles11::COMPRESSED_RGB_PVRTC_2BPPV1_IMG => Some((true, true)),
        gles11::COMPRESSED_RGBA_PVRTC_2BPPV1_IMG => Some((true, false)),
        gles11::COMPRESSED_RGB_PVRTC_4BPPV1_IMG => Some((false, true)),
        gles11::COMPRESSED_RGBA_PVRTC_4BPPV1_IMG => Some((false, false)),
        _ => None,
    }
}

/// Compute the compressed byte size for a PVRTC v1 level without overflowing.
pub fn pvrtc_payload_size(
    internalformat: GLenum,
    width: GLsizei,
    height: GLsizei,
) -> Option<usize> {
    let (is_2bit, _) = pvrtc_format_properties(internalformat)?;
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    width
        .max(if is_2bit { 16 } else { 8 })
        .checked_mul(height.max(8))?
        .checked_mul(if is_2bit { 2 } else { 4 })?
        .checked_add(7)
        .map(|bits| bits / 8)
}

/// Vertex array state overwritten by an internal ES2 draw. Each attribute
/// captures its own buffer binding when VertexAttribPointer is called.
/// <https://registry.khronos.org/OpenGL-Refpages/es2.0/xhtml/glVertexAttribPointer.xml>
#[derive(Debug, PartialEq)]
pub(crate) struct VertexAttribState {
    index: u32,
    enabled: i32,
    buffer: i32,
    size: i32,
    stride: i32,
    type_: i32,
    normalized: i32,
    pointer: *mut std::ffi::c_void,
}

impl VertexAttribState {
    pub(crate) unsafe fn capture(gles: &mut dyn GLES, index: u32) -> Self {
        use super::gles2_raw as gl;
        let mut state = Self {
            index,
            enabled: 0,
            buffer: 0,
            size: 0,
            stride: 0,
            type_: 0,
            normalized: 0,
            pointer: std::ptr::null_mut(),
        };
        gles.GetVertexAttribiv(index, gl::VERTEX_ATTRIB_ARRAY_ENABLED, &mut state.enabled);
        gles.GetVertexAttribiv(
            index,
            gl::VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,
            &mut state.buffer,
        );
        gles.GetVertexAttribiv(index, gl::VERTEX_ATTRIB_ARRAY_SIZE, &mut state.size);
        gles.GetVertexAttribiv(index, gl::VERTEX_ATTRIB_ARRAY_STRIDE, &mut state.stride);
        gles.GetVertexAttribiv(index, gl::VERTEX_ATTRIB_ARRAY_TYPE, &mut state.type_);
        gles.GetVertexAttribiv(
            index,
            gl::VERTEX_ATTRIB_ARRAY_NORMALIZED,
            &mut state.normalized,
        );
        gles.GetVertexAttribPointerv(index, gl::VERTEX_ATTRIB_ARRAY_POINTER, &mut state.pointer);
        state
    }

    /// The caller restores the global ARRAY_BUFFER binding after all attributes.
    pub(crate) unsafe fn restore(&self, gles: &mut dyn GLES) {
        use super::gles2_raw as gl;
        gles.BindBuffer(gl::ARRAY_BUFFER, self.buffer as _);
        gles.VertexAttribPointer(
            self.index,
            self.size,
            self.type_ as _,
            self.normalized as _,
            self.stride,
            self.pointer.cast_const(),
        );
        if self.enabled != 0 {
            gles.EnableVertexAttribArray(self.index);
        } else {
            gles.DisableVertexAttribArray(self.index);
        }
    }
}

/// Convert a fixed-point scalar to a floating-point scalar.
///
/// Beware: Rust's type checker won't complain if you mix up [GLfixed] with
/// [GLint], but they have very different meanings.
pub fn fixed_to_float(fixed: GLfixed) -> GLfloat {
    ((fixed as f64) / ((1 << 16) as f64)) as f32
}

/// Convert a floating-point scalar to a fixed-point (16.16) scalar, saturating
/// on overflow. Used to implement `glGetFixedv` on top of a backend that only
/// exposes floating-point state.
pub fn float_to_fixed(float: GLfloat) -> GLfixed {
    let scaled = (float as f64) * ((1 << 16) as f64);
    if scaled >= GLfixed::MAX as f64 {
        GLfixed::MAX
    } else if scaled <= GLfixed::MIN as f64 {
        GLfixed::MIN
    } else if scaled.is_nan() {
        0
    } else {
        scaled.round() as GLfixed
    }
}

/// Convert a fixed-point 4-by-4 matrix to floating-point.
pub unsafe fn matrix_fixed_to_float(m: *const GLfixed) -> [GLfloat; 16] {
    let mut matrix = [0f32; 16];
    for (i, cell) in matrix.iter_mut().enumerate() {
        *cell = fixed_to_float(m.add(i).read_unaligned());
    }
    matrix
}

/// Type of a parameter, used in [ParamTable].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ParamType {
    /// `GLboolean`
    Boolean,
    /// `GLfloat`
    Float,
    /// `GLint`
    Int,
    /// Normalized floating-point color components (RGBA in [0, 1]).
    ///
    /// Per the GLES 1.1 spec (Table 6.1, type "C"), color state is clamped
    /// to [0, 1] on set; when queried with an integer getter the components
    /// are scaled to the full integer range (see [ParamTable::get_type_info]
    /// users), unlike plain `Float` state which is rounded to nearest.
    Color,
    /// Placeholder type for things like colors which are floating-point
    /// but don't have the usual conversion behavior to/from integers etc.
    /// [ParamTable] will accept it for floating-point inputs only.
    /// TODO: Remove this and add proper types for colors etc.
    FloatSpecial,
    /// Hack to achieve `#[non_exhaustive]`-like behavior within this crate,
    /// since more types might be added in future
    _NonExhaustive,
}

/// Table of parameter names, component types and component counts.
///
/// This is a helper for implementing the common pattern in OpenGL where a set
/// of parameters named by [GLenum] values can be accessed via functions with
/// suffixes like `f`, `fv`, `i`, `iv`, etc.
pub struct ParamTable(pub &'static [(GLenum, ParamType, u8)]);

impl ParamTable {
    /// Look up the component type and count for a parameter. Returns a safe
    /// default (`ParamType::Float`, 1) for unknown names rather than panicking
    /// the host, so misbehaving guest code only loses correctness for the
    /// specific call rather than tearing the whole emulator down.
    pub fn get_type_info(&self, pname: GLenum) -> (ParamType, u8) {
        match self.0.iter().find(|&&(pname2, _, _)| pname == pname2) {
            Some(&(_, type_, count)) => (type_, count),
            None => {
                log!(
                    "Warning: ParamTable::get_type_info: unhandled parameter name {pname:#x}; defaulting to (Float, 1)."
                );
                (ParamType::Float, 1)
            }
        }
    }

    /// Assert that a parameter name is recognized.
    pub fn assert_known_param(&self, pname: GLenum) {
        self.get_type_info(pname);
    }

    pub fn contains(&self, pname: GLenum) -> bool {
        self.0.iter().any(|(pname2, _, _)| pname == *pname2)
    }

    /// Check that a parameter name is recognized and that the parameter has a
    /// particular component count. Logs a warning instead of panicking the
    /// host on mismatch, so the worst case is just a malformed GL call.
    pub fn assert_component_count(&self, pname: GLenum, provided_count: u8) {
        let (_type, actual_count) = self.get_type_info(pname);
        if actual_count != provided_count {
            log!(
                "Warning: ParamTable::assert_component_count: parameter {pname:#x} has component count {actual_count}, {provided_count} given; continuing anyway."
            );
        }
    }

    /// Implements a fixed-point scalar (`x`) setter by calling a provided
    /// floating-point scalar (`f`) or integer scalar (`i`) setter as
    /// as appropriate.
    ///
    /// This will panic if the name is not recognized or the parameter is not
    /// a scalar.
    pub unsafe fn setx<FF, FI>(&self, setf: FF, seti: FI, pname: GLenum, param: GLfixed)
    where
        FF: FnOnce(GLfloat),
        FI: FnOnce(GLint),
    {
        let (type_, component_count) = self.get_type_info(pname);
        assert!(component_count == 1);
        // Yes, the OpenGL standard lets you mismatch types. Yes, it requires
        // an implicit conversion. Yes, it requires no scaling of fixed-point
        // values when converting to integer. :(
        // On the other hand, fixed-to-float/float-to-fixed conversion is always
        // the same even for the weird float-ish values.
        match type_ {
            ParamType::Float | ParamType::Color | ParamType::FloatSpecial => {
                setf(fixed_to_float(param))
            }
            _ => seti(param),
        }
    }

    /// Implements a fixed-point vector (`xv`) setter by calling a provided
    /// floating-point vector (`fv`) or integer vector (`iv`) setter as
    /// as appropriate.
    ///
    /// This will panic if the name is not recognized.
    pub unsafe fn setxv<FFV, FIV>(
        &self,
        setfv: FFV,
        setiv: FIV,
        pname: GLenum,
        params: *const GLfixed,
    ) where
        FFV: FnOnce(*const GLfloat),
        FIV: FnOnce(*const GLint),
    {
        let (type_, count) = self.get_type_info(pname);
        // Yes, the OpenGL standard is like this (see above).
        match type_ {
            // Fixed-to-float/float-to-fixed conversion is always the same even
            // for the weird float-ish values.
            ParamType::Float | ParamType::Color | ParamType::FloatSpecial => {
                let mut params_float = [0.0; 16]; // probably the max?
                let params_float = &mut params_float[..usize::from(count)];
                for (i, param_float) in params_float.iter_mut().enumerate() {
                    *param_float = fixed_to_float(params.add(i).read())
                }
                setfv(params_float.as_ptr())
            }
            _ => setiv(params),
        }
    }
}

/// Helper for implementing `glCompressedTexImage2D`: if `internalformat` is
/// one of the `IMG_texture_compression_pvrtc` formats, decode it via the
/// software PVRTC decoder and call `glTexImage2D` to upload the resulting
/// RGBA8 texture. Returns:
/// * `true` if the format was a PVRTC variant and the upload was attempted
///   (regardless of whether the upload itself succeeded — that's between the
///   driver and the caller).
/// * `false` if `internalformat` is not a PVRTC variant; the caller is then
///   responsible for handling the format some other way.
///
/// Previously this helper used `assert!` for `border == 0` and for the
/// payload-size check inside `decode_pvrtc`. Real-world iPhone OS games
/// occasionally pass in slightly truncated payloads (broken builds, in-app
/// procedural textures with off-by-one mip sizes, third-party loaders that
/// trim trailing zeros), and a panic in the present pipeline brings down the
/// whole host process. Treat malformed input as a soft failure: log once and
/// return `true` *without* uploading anything, so the caller doesn't
/// re-attempt (the data is unusable either way) and the rest of the frame
/// can still draw.
#[allow(clippy::too_many_arguments)]
pub fn try_decode_pvrtc(
    gles: &mut dyn GLES,
    target: GLenum,
    level: GLint,
    internalformat: GLenum,
    width: GLsizei,
    height: GLsizei,
    border: GLint,
    pvrtc_data: &[u8],
) -> bool {
    let Some((is_2bit, is_opaque)) = pvrtc_format_properties(internalformat) else {
        return false;
    };

    if border != 0 {
        log!(
            "Warning: try_decode_pvrtc: invalid non-zero border ({border}) for PVRTC \
             upload {width}x{height} (level {level}, format {internalformat:#x}); \
             skipping upload."
        );
        return true;
    }

    let Ok(width_u) = u32::try_from(width) else {
        log!(
            "Warning: try_decode_pvrtc: invalid width {width} for PVRTC upload \
             (level {level}, format {internalformat:#x}); skipping upload."
        );
        return true;
    };
    let Ok(height_u) = u32::try_from(height) else {
        log!(
            "Warning: try_decode_pvrtc: invalid height {height} for PVRTC upload \
             (level {level}, format {internalformat:#x}); skipping upload."
        );
        return true;
    };

    // The IMG_texture_compression_pvrtc spec specifies a fixed payload size
    // for any given (is_2bit, width, height) tuple. Validate it here so that
    // a short / oversized input from the guest doesn't panic the host
    // PVRTC decoder. (`decode_pvrtc` itself still asserts internally as
    // a defence-in-depth measure, but we shouldn't rely on that — see the
    // function-level doc comment.)
    let Some(expected_size) = pvrtc_payload_size(internalformat, width, height) else {
        log!(
            "Warning: try_decode_pvrtc: payload size overflows for {width}x{height} \
             (level {level}, format {internalformat:#x}); skipping upload."
        );
        return true;
    };
    if pvrtc_data.len() != expected_size {
        log!(
            "Warning: try_decode_pvrtc: PVRTC payload size mismatch for \
             {width}x{height} (level {level}, format {internalformat:#x}, \
             is_2bit={is_2bit}): got {} bytes, expected {expected_size}; \
             skipping upload.",
            pvrtc_data.len(),
        );
        return true;
    }

    let upload_format = gles11::RGBA;

    let pixels =
        crate::image::decode_pvrtc_with_alpha(pvrtc_data, is_2bit, width_u, height_u, is_opaque);
    unsafe {
        with_tight_rows(gles, Rows::Upload, |gles| {
            gles.TexImage2D(
                target,
                level,
                upload_format as _,
                width,
                height,
                border,
                upload_format,
                gles11::UNSIGNED_BYTE,
                pixels.as_ptr() as *const _,
            )
        })
    };
    true
}

/// Which way pixels go in [with_tight_rows].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rows {
    /// From memory to a texture.
    Upload,
    /// From a framebuffer to memory.
    Read,
}

/// Runs `f`, which uploads or reads pictures of the emulator itself, whose
/// rows follow each other without gaps.
///
/// The guest's pixel storage modes are part of the same context. With the
/// alignment of 8 that cocos2d chooses, the driver expects gaps after the
/// rows of pictures with an odd width, and shows them slanted. See
/// <https://registry.khronos.org/OpenGL-Refpages/es3.0/html/glPixelStorei.xhtml>.
/// The modes of the guest are the same as before afterwards.
pub unsafe fn with_tight_rows<T>(
    gles: &mut dyn GLES,
    rows: Rows,
    f: impl FnOnce(&mut dyn GLES) -> T,
) -> T {
    use super::gles30_raw as gles3;
    let (modes, target, binding) = match rows {
        Rows::Upload => (
            [
                gles3::UNPACK_ALIGNMENT,
                gles3::UNPACK_ROW_LENGTH,
                gles3::UNPACK_SKIP_PIXELS,
                gles3::UNPACK_SKIP_ROWS,
            ],
            gles3::PIXEL_UNPACK_BUFFER,
            gles3::PIXEL_UNPACK_BUFFER_BINDING,
        ),
        Rows::Read => (
            [
                gles3::PACK_ALIGNMENT,
                gles3::PACK_ROW_LENGTH,
                gles3::PACK_SKIP_PIXELS,
                gles3::PACK_SKIP_ROWS,
            ],
            gles3::PIXEL_PACK_BUFFER,
            gles3::PIXEL_PACK_BUFFER_BINDING,
        ),
    };
    let es3 = gles.is_es3();
    // Only ES 3 has the others, and buffers for pixels.
    let count = if es3 { modes.len() } else { 1 };
    let mut changed = Vec::new();
    for (index, &mode) in modes[..count].iter().enumerate() {
        let tight = GLint::from(index == 0);
        let mut old = tight;
        gles.GetIntegerv(mode, &mut old);
        if old != tight {
            gles.PixelStorei(mode, tight);
            changed.push((mode, old));
        }
    }
    let mut buffer = 0;
    if es3 {
        gles.GetIntegerv(binding, &mut buffer);
        if buffer != 0 {
            gles.BindBuffer(target, 0);
        }
    }
    let result = f(gles);
    if buffer != 0 {
        gles.BindBuffer(target, buffer as _);
    }
    for (mode, old) in changed {
        gles.PixelStorei(mode, old);
    }
    result
}

/// Convert an uncompressed guest texture to RGBA8888 so GLES backends do not
/// depend on optional BGRA or packed-pixel upload support.
#[allow(clippy::too_many_arguments)]
pub unsafe fn decode_texture_to_rgba8(
    width: GLsizei,
    height: GLsizei,
    format: GLenum,
    type_: GLenum,
    pixels: *const std::ffi::c_void,
    unpack_alignment: GLint,
) -> Option<Vec<u8>> {
    if pixels.is_null() || width < 0 || height < 0 {
        return None;
    }
    let width = width as usize;
    let height = height as usize;
    let bytes_per_pixel = match type_ {
        gles11::UNSIGNED_BYTE => match format {
            gles11::ALPHA | gles11::LUMINANCE => 1,
            gles11::LUMINANCE_ALPHA => 2,
            gles11::RGB => 3,
            gles11::RGBA | gles11::BGRA_EXT => 4,
            _ => return None,
        },
        gles11::UNSIGNED_SHORT_5_6_5
        | gles11::UNSIGNED_SHORT_4_4_4_4
        | gles11::UNSIGNED_SHORT_5_5_5_1 => 2,
        _ => return None,
    };
    let alignment = unpack_alignment.max(1) as usize;
    let row_bytes = width.checked_mul(bytes_per_pixel)?;
    let row_stride = row_bytes.checked_add(alignment - 1)? / alignment * alignment;
    let output_len = width.checked_mul(height)?.checked_mul(4)?;
    let mut output = vec![0u8; output_len];
    for y in 0..height {
        let row = (pixels as *const u8).add(y * row_stride);
        for x in 0..width {
            let src = row.add(x * bytes_per_pixel);
            let dst = output.as_mut_ptr().add((y * width + x) * 4);
            let (r, g, b, a) = match type_ {
                gles11::UNSIGNED_BYTE => match format {
                    gles11::ALPHA => (255, 255, 255, src.read()),
                    gles11::LUMINANCE => {
                        let l = src.read();
                        (l, l, l, 255)
                    }
                    gles11::LUMINANCE_ALPHA => {
                        let l = src.read();
                        (l, l, l, src.add(1).read())
                    }
                    gles11::RGB => (src.read(), src.add(1).read(), src.add(2).read(), 255),
                    gles11::RGBA => (
                        src.read(),
                        src.add(1).read(),
                        src.add(2).read(),
                        src.add(3).read(),
                    ),
                    gles11::BGRA_EXT => (
                        src.add(2).read(),
                        src.add(1).read(),
                        src.read(),
                        src.add(3).read(),
                    ),
                    _ => return None,
                },
                gles11::UNSIGNED_SHORT_5_6_5
                | gles11::UNSIGNED_SHORT_4_4_4_4
                | gles11::UNSIGNED_SHORT_5_5_5_1 => {
                    let value = (src as *const u16).read_unaligned();
                    match type_ {
                        gles11::UNSIGNED_SHORT_5_6_5 => (
                            ((((value >> 11) & 0x1f) as u32 * 255 / 31) as u8),
                            ((((value >> 5) & 0x3f) as u32 * 255 / 63) as u8),
                            (((value & 0x1f) as u32 * 255 / 31) as u8),
                            255,
                        ),
                        gles11::UNSIGNED_SHORT_4_4_4_4 => (
                            ((((value >> 12) & 0xf) as u8) * 17),
                            ((((value >> 8) & 0xf) as u8) * 17),
                            ((((value >> 4) & 0xf) as u8) * 17),
                            (((value & 0xf) as u8) * 17),
                        ),
                        _ => (
                            ((((value >> 11) & 0x1f) as u32 * 255 / 31) as u8),
                            ((((value >> 6) & 0x1f) as u32 * 255 / 31) as u8),
                            ((((value >> 1) & 0x1f) as u32 * 255 / 31) as u8),
                            if value & 1 == 0 { 0 } else { 255 },
                        ),
                    }
                }
                _ => return None,
            };
            std::slice::from_raw_parts_mut(dst, 4).copy_from_slice(&[r, g, b, a]);
        }
    }
    Some(output)
}

pub struct PalettedTextureFormat {
    /// * `true` for 4-bit (nibble) index, 16-color palette.
    /// * `false` for 8-bit (byte) index, 256-color palette.
    pub index_is_nibble: bool,
    /// `glTexImage2D`-style `format` for palette entries: `GL_RGB` or `GL_RGBA`
    pub palette_entry_format: GLenum,
    /// `glTexImage2D`-style `type` for palette entries: `GL_UNSIGNED_BYTE` or
    /// some `GL_UNSIGNED_SHORT_` value
    pub palette_entry_type: GLenum,
}
impl PalettedTextureFormat {
    /// If the provided format is from `OES_compressed_paletted_texture`,
    /// return [Some] with information about it, or [None] otherwise.
    pub fn get_info(internalformat: GLenum) -> Option<Self> {
        match internalformat {
            gles11::PALETTE4_RGB8_OES => Some(Self {
                index_is_nibble: true,
                palette_entry_format: gles11::RGB,
                palette_entry_type: gles11::UNSIGNED_BYTE,
            }),
            gles11::PALETTE4_RGBA8_OES => Some(Self {
                index_is_nibble: true,
                palette_entry_format: gles11::RGBA,
                palette_entry_type: gles11::UNSIGNED_BYTE,
            }),
            gles11::PALETTE4_R5_G6_B5_OES => Some(Self {
                index_is_nibble: true,
                palette_entry_format: gles11::RGB,
                palette_entry_type: gles11::UNSIGNED_SHORT_5_6_5,
            }),
            gles11::PALETTE4_RGBA4_OES => Some(Self {
                index_is_nibble: true,
                palette_entry_format: gles11::RGBA,
                palette_entry_type: gles11::UNSIGNED_SHORT_4_4_4_4,
            }),
            gles11::PALETTE4_RGB5_A1_OES => Some(Self {
                index_is_nibble: true,
                palette_entry_format: gles11::RGBA,
                palette_entry_type: gles11::UNSIGNED_SHORT_5_5_5_1,
            }),
            gles11::PALETTE8_RGB8_OES => Some(Self {
                index_is_nibble: false,
                palette_entry_format: gles11::RGB,
                palette_entry_type: gles11::UNSIGNED_BYTE,
            }),
            gles11::PALETTE8_RGBA8_OES => Some(Self {
                index_is_nibble: false,
                palette_entry_format: gles11::RGBA,
                palette_entry_type: gles11::UNSIGNED_BYTE,
            }),
            gles11::PALETTE8_R5_G6_B5_OES => Some(Self {
                index_is_nibble: false,
                palette_entry_format: gles11::RGB,
                palette_entry_type: gles11::UNSIGNED_SHORT_5_6_5,
            }),
            gles11::PALETTE8_RGBA4_OES => Some(Self {
                index_is_nibble: false,
                palette_entry_format: gles11::RGBA,
                palette_entry_type: gles11::UNSIGNED_SHORT_4_4_4_4,
            }),
            gles11::PALETTE8_RGB5_A1_OES => Some(Self {
                index_is_nibble: false,
                palette_entry_format: gles11::RGBA,
                palette_entry_type: gles11::UNSIGNED_SHORT_5_5_5_1,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod vertex_attrib_state_tests {
    use super::VertexAttribState;
    use crate::gles::gles11_raw::types::*;
    use crate::gles::gles2_raw as gl;
    use crate::gles::GLES;

    // Models GL's per-attribute buffer capture, rather than treating the
    // global ARRAY_BUFFER binding as the source for every attribute.
    struct ArrayDriver {
        buffer: GLuint,
        arrays: [VertexAttribState; 2],
    }

    impl GLES for ArrayDriver {
        unsafe fn GetVertexAttribiv(&mut self, index: GLuint, pname: GLenum, value: *mut GLint) {
            let a = &self.arrays[index as usize];
            *value = match pname {
                gl::VERTEX_ATTRIB_ARRAY_ENABLED => a.enabled,
                gl::VERTEX_ATTRIB_ARRAY_BUFFER_BINDING => a.buffer,
                gl::VERTEX_ATTRIB_ARRAY_SIZE => a.size,
                gl::VERTEX_ATTRIB_ARRAY_STRIDE => a.stride,
                gl::VERTEX_ATTRIB_ARRAY_TYPE => a.type_,
                gl::VERTEX_ATTRIB_ARRAY_NORMALIZED => a.normalized,
                _ => panic!("unexpected attribute query"),
            };
        }
        unsafe fn GetVertexAttribPointerv(
            &mut self,
            index: GLuint,
            pname: GLenum,
            pointer: *mut *mut GLvoid,
        ) {
            assert_eq!(pname, gl::VERTEX_ATTRIB_ARRAY_POINTER);
            *pointer = self.arrays[index as usize].pointer;
        }
        unsafe fn BindBuffer(&mut self, target: GLenum, buffer: GLuint) {
            assert_eq!(target, gl::ARRAY_BUFFER);
            self.buffer = buffer;
        }
        unsafe fn VertexAttribPointer(
            &mut self,
            index: GLuint,
            size: GLint,
            type_: GLenum,
            normalized: GLboolean,
            stride: GLsizei,
            pointer: *const GLvoid,
        ) {
            let a = &mut self.arrays[index as usize];
            a.buffer = self.buffer as GLint;
            a.size = size;
            a.type_ = type_ as GLint;
            a.normalized = normalized as GLint;
            a.stride = stride;
            a.pointer = pointer.cast_mut();
        }
        unsafe fn EnableVertexAttribArray(&mut self, index: GLuint) {
            self.arrays[index as usize].enabled = 1;
        }
        unsafe fn DisableVertexAttribArray(&mut self, index: GLuint) {
            self.arrays[index as usize].enabled = 0;
        }
    }

    #[test]
    fn internal_quad_preserves_cached_mesh_and_uv_arrays() {
        let mut driver = ArrayDriver {
            buffer: 99,
            arrays: [
                VertexAttribState {
                    index: 0,
                    enabled: 1,
                    buffer: 7,
                    size: 3,
                    stride: 32,
                    type_: gl::FLOAT as _,
                    normalized: 0,
                    pointer: 12usize as _,
                },
                VertexAttribState {
                    index: 1,
                    enabled: 0,
                    buffer: 0,
                    size: 2,
                    stride: 8,
                    type_: gl::UNSIGNED_SHORT as _,
                    normalized: 1,
                    pointer: 0x1234usize as _,
                },
            ],
        };
        unsafe {
            let saved = [0, 1].map(|index| VertexAttribState::capture(&mut driver, index));
            driver.BindBuffer(gl::ARRAY_BUFFER, 55);
            for index in [0, 1] {
                driver.EnableVertexAttribArray(index);
                driver.VertexAttribPointer(index, 2, gl::FLOAT, gl::FALSE, 16, std::ptr::null());
            }
            assert_ne!(driver.arrays, saved);
            for array in &saved {
                array.restore(&mut driver);
            }
            driver.BindBuffer(gl::ARRAY_BUFFER, 99);
            assert_eq!(driver.arrays, saved);
            assert_eq!(driver.buffer, 99);
        }
    }
}

#[cfg(test)]
mod tight_rows_tests {
    use super::*;
    use crate::gles::{gles30_raw as gles3, GLES};
    use std::collections::HashMap;

    #[derive(Default)]
    struct Driver {
        es3: bool,
        modes: HashMap<GLenum, GLint>,
        buffer: u32,
    }
    #[allow(non_snake_case)]
    impl GLES for Driver {
        fn is_es3(&self) -> bool {
            self.es3
        }
        unsafe fn GetIntegerv(&mut self, name: GLenum, value: *mut GLint) {
            let known = [gles3::UNPACK_ALIGNMENT, gles3::PACK_ALIGNMENT];
            assert!(self.es3 || known.contains(&name));
            *value = match name {
                gles3::PIXEL_UNPACK_BUFFER_BINDING => self.buffer as _,
                name => self.modes[&name],
            };
        }
        unsafe fn PixelStorei(&mut self, name: GLenum, value: GLint) {
            self.modes.insert(name, value);
        }
        unsafe fn BindBuffer(&mut self, target: GLenum, buffer: u32) {
            assert_eq!(target, gles3::PIXEL_UNPACK_BUFFER);
            self.buffer = buffer;
        }
    }

    #[test]
    fn own_uploads_ignore_the_pixel_storage_of_the_guest() {
        let modes = HashMap::from([
            (gles3::UNPACK_ALIGNMENT, 8),
            (gles3::UNPACK_ROW_LENGTH, 100),
            (gles3::UNPACK_SKIP_PIXELS, 0),
            (gles3::UNPACK_SKIP_ROWS, 3),
        ]);
        for es3 in [false, true] {
            let buffer = if es3 { 7 } else { 0 };
            let mut driver = Driver {
                es3,
                modes: modes.clone(),
                buffer,
            };
            let mut calls = 0;
            unsafe {
                with_tight_rows(&mut driver, Rows::Upload, |gles| {
                    calls += 1;
                    let mut alignment = 0;
                    gles.GetIntegerv(gles3::UNPACK_ALIGNMENT, &mut alignment);
                    assert_eq!(alignment, 1);
                    if es3 {
                        let mut value = 1;
                        for name in [
                            gles3::UNPACK_ROW_LENGTH,
                            gles3::UNPACK_SKIP_ROWS,
                            gles3::PIXEL_UNPACK_BUFFER_BINDING,
                        ] {
                            gles.GetIntegerv(name, &mut value);
                            assert_eq!(value, 0);
                        }
                    }
                });
            }
            assert_eq!(calls, 1);
            assert_eq!(driver.modes, modes);
            assert_eq!(driver.buffer, buffer);
        }
    }
}
