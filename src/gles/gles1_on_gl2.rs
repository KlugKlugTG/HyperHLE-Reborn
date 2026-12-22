/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Implementation of OpenGL ES 1.1 on top of OpenGL 2.1 compatibility profile.
//!
//! The standard graphics drivers on most desktop operating systems do not
//! provide OpenGL ES 1.1, so we must provide it ourselves somehow.
//!
//! OpenGL ES 1.1 is based on OpenGL 1.5. Much of its core functionality (e.g.
//! the fixed-function pipeline) is considered legacy and not available in the
//! "core profile" for modern OpenGL versions, nor is it available at all in
//! later versions of OpenGL ES. However, OpenGL also has the "compatibility
//! profile" which still offers this legacy functionality.
//!
//! OpenGL 2.1 is the latest version that has a compatibility profile available
//! on macOS. It's also a version supported on various other OSes.
//! It is therefore a convenient target for our implementation.

use super::gl21compat_raw as gl21;
use super::gl21compat_raw::types::*;
use super::gles11_raw as gles11; // constants only

// GL 2.1 core lacks the OES_read_format names, but the numeric values are
// identical (0x8B9B / 0x8B98); alias them here for the GET_PARAMS table.
const IMPLEMENTATION_COLOR_READ_FORMAT_OES: GLenum = 0x8B9B;
const IMPLEMENTATION_COLOR_READ_TYPE_OES: GLenum = 0x8B98;
use super::gles_generic::GLES;
use super::util::{
    fixed_to_float, float_to_fixed, matrix_fixed_to_float, try_decode_pvrtc, PalettedTextureFormat,
    ParamTable, ParamType,
};
use super::GLESContext;
use crate::window::{GLContext, GLVersion, Window};
use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::sync::{Mutex, OnceLock};

// GLES BGRA extensions accept BGRA storage; desktop GL accepts BGRA only
// as the input channel order. Use RGBA storage without changing those bytes.
// https://registry.khronos.org/OpenGL/extensions/EXT/EXT_texture_format_BGRA8888.txt
// https://github.com/google/angle/blob/main/src/libANGLE/renderer/gl/formatutilsgl.cpp
fn desktop_texture_formats(internal: GLint, external: GLenum) -> (GLint, GLenum) {
    let internal = if internal as GLenum == gl21::BGRA {
        gl21::RGBA as GLint
    } else {
        internal
    };
    (internal, external)
}

#[cfg(test)]
#[test]
fn bgra_texture_upload_preserves_input_channel_order() {
    assert_eq!(
        desktop_texture_formats(gl21::BGRA as GLint, gl21::BGRA),
        (gl21::RGBA as GLint, gl21::BGRA),
    );
    assert_eq!(
        desktop_texture_formats(gl21::RGBA as GLint, gl21::BGRA),
        (gl21::RGBA as GLint, gl21::BGRA),
    );
    for format in [gl21::RGB, gl21::RGBA, gl21::ALPHA, gl21::LUMINANCE, gl21::LUMINANCE_ALPHA] {
        assert_eq!(desktop_texture_formats(format as GLint, format), (format as GLint, format));
    }
}

/// List of capabilities shared by OpenGL ES 1.1 and OpenGL 2.1.
///
/// Note: There can be arbitrarily many lights or clip planes, depending on
/// implementation limits. We might eventually need to check those rather than
/// just providing the minimum.
pub const CAPABILITIES: &[GLenum] = &[
    gl21::ALPHA_TEST,
    gl21::BLEND,
    gl21::COLOR_LOGIC_OP,
    gl21::CLIP_PLANE0,
    gl21::CLIP_PLANE1,
    gl21::CLIP_PLANE2,
    gl21::CLIP_PLANE3,
    gl21::CLIP_PLANE4,
    gl21::CLIP_PLANE5,
    gl21::LIGHT0,
    gl21::LIGHT1,
    gl21::LIGHT2,
    gl21::LIGHT3,
    gl21::LIGHT4,
    gl21::LIGHT5,
    gl21::LIGHT6,
    gl21::LIGHT7,
    gl21::COLOR_MATERIAL,
    gl21::CULL_FACE,
    gl21::DEPTH_TEST,
    gl21::DITHER,
    gl21::FOG,
    gl21::LIGHTING,
    gl21::LINE_SMOOTH,
    gl21::MULTISAMPLE,
    gl21::NORMALIZE,
    gl21::POINT_SMOOTH,
    gl21::POLYGON_OFFSET_FILL,
    gl21::RESCALE_NORMAL,
    gl21::SAMPLE_ALPHA_TO_COVERAGE,
    gl21::SAMPLE_ALPHA_TO_ONE,
    gl21::SAMPLE_COVERAGE,
    gl21::SCISSOR_TEST,
    gl21::STENCIL_TEST,
    gl21::TEXTURE_2D,
    // Same as POINT_SPRITE_OES from the GLES extension
    gl21::POINT_SPRITE,
];

pub const UNSUPPORTED_CAPABILITIES: &[GLenum] = &[
    0x8620, // GL_VERTEX_PROGRAM_NV
    gl21::TEXTURE,
];

/// Subset of [CAPABILITIES] that is part of desktop OpenGL 2.1 but NOT part of
/// the OpenGL ES 1.1 spec. A strict native ES 1.1 driver (e.g. ARM Mali on
/// Android) will return `GL_INVALID_ENUM` from `glEnable`, `glDisable` and
/// `glGetBooleanv` when handed any of these enums. The GL 2.1 emulation
/// backend [`super::gles1_on_gl2::GLES1OnGL2`] accepts them all because it
/// runs on a desktop GL 2.1 driver. Use [`super::GLES::is_native_es1`] to
/// decide whether to skip these in present-time state save/restore loops.
pub const CAPABILITIES_GL21_ONLY: &[GLenum] = &[
    // ES 1.1 has no logical-op stage; this enum is desktop-only.
    gl21::COLOR_LOGIC_OP,
];

pub struct ArrayInfo {
    /// Enum used by `glEnableClientState`, `glDisableClientState` and
    /// `glGetBoolean`.
    pub name: GLenum,
    /// Buffer binding enum for `glGetInteger`.
    pub buffer_binding: GLenum,
    /// Size enum for `glGetInteger`.
    size: Option<GLenum>,
    /// Stride enum for `glGetInteger`.
    stride: GLenum,
    /// Pointer enum for `glGetPointer`.
    pub pointer: GLenum,
}

struct ArrayStateBackup {
    array_index: usize,
    client_texture: Option<GLenum>,
    size: Option<GLint>,
    stride: GLsizei,
    pointer: *const GLvoid,
    buffer_binding: GLuint,
}

/// List of arrays shared by OpenGL ES 1.1 and OpenGL 2.1.
///
/// TODO: GL_POINT_SIZE_ARRAY_OES?
pub const ARRAYS: &[ArrayInfo] = &[
    ArrayInfo {
        name: gl21::COLOR_ARRAY,
        buffer_binding: gl21::COLOR_ARRAY_BUFFER_BINDING,
        size: Some(gl21::COLOR_ARRAY_SIZE),
        stride: gl21::COLOR_ARRAY_STRIDE,
        pointer: gl21::COLOR_ARRAY_POINTER,
    },
    ArrayInfo {
        name: gl21::NORMAL_ARRAY,
        buffer_binding: gl21::NORMAL_ARRAY_BUFFER_BINDING,
        size: None,
        stride: gl21::NORMAL_ARRAY_STRIDE,
        pointer: gl21::NORMAL_ARRAY_POINTER,
    },
    ArrayInfo {
        name: gl21::TEXTURE_COORD_ARRAY,
        buffer_binding: gl21::TEXTURE_COORD_ARRAY_BUFFER_BINDING,
        size: Some(gl21::TEXTURE_COORD_ARRAY_SIZE),
        stride: gl21::TEXTURE_COORD_ARRAY_STRIDE,
        pointer: gl21::TEXTURE_COORD_ARRAY_POINTER,
    },
    ArrayInfo {
        name: gl21::VERTEX_ARRAY,
        buffer_binding: gl21::VERTEX_ARRAY_BUFFER_BINDING,
        size: Some(gl21::VERTEX_ARRAY_SIZE),
        stride: gl21::VERTEX_ARRAY_STRIDE,
        pointer: gl21::VERTEX_ARRAY_POINTER,
    },
];

/// Table of `glGet` parameters shared by OpenGL ES 1.1 and OpenGL 2.1.
const GET_PARAMS: ParamTable = ParamTable(&[
    (gl21::ACTIVE_TEXTURE, ParamType::Int, 1),
    (gl21::ALIASED_POINT_SIZE_RANGE, ParamType::Float, 2),
    (gl21::ALIASED_LINE_WIDTH_RANGE, ParamType::Float, 2),
    (gl21::ALPHA_BITS, ParamType::Int, 1),
    (gl21::ALPHA_TEST, ParamType::Boolean, 1),
    // Type "R" per the GLES 1.1 spec Table 6.1: a plain float clamped to
    // [0, 1] on set; integer queries round to nearest (the generic Float
    // arm below implements that rounding).
    (gl21::ALPHA_TEST_REF, ParamType::Float, 1),
    (gl21::ARRAY_BUFFER_BINDING, ParamType::Int, 1),
    (gl21::BLEND, ParamType::Boolean, 1),
    (gl21::BLEND_DST, ParamType::Int, 1),
    (gl21::BLEND_SRC, ParamType::Int, 1),
    (gl21::BLUE_BITS, ParamType::Int, 1),
    (gl21::CLIENT_ACTIVE_TEXTURE, ParamType::Int, 1),
    // OpenGL (and therefore this passthrough backend) exposes exactly six
    // clip planes, which is also what the GLES 1.1 spec requires at minimum.
    (gl21::CLIP_PLANE0, ParamType::Boolean, 1),
    (gl21::CLIP_PLANE1, ParamType::Boolean, 1),
    (gl21::CLIP_PLANE2, ParamType::Boolean, 1),
    (gl21::CLIP_PLANE3, ParamType::Boolean, 1),
    (gl21::CLIP_PLANE4, ParamType::Boolean, 1),
    (gl21::CLIP_PLANE5, ParamType::Boolean, 1),
    (gl21::COLOR_ARRAY, ParamType::Boolean, 1),
    (gl21::COLOR_ARRAY_BUFFER_BINDING, ParamType::Int, 1),
    (gl21::COLOR_ARRAY_SIZE, ParamType::Int, 1),
    (gl21::COLOR_ARRAY_STRIDE, ParamType::Int, 1),
    (gl21::COLOR_ARRAY_TYPE, ParamType::Int, 1),
    (gl21::COLOR_CLEAR_VALUE, ParamType::Color, 4),
    (gl21::COLOR_LOGIC_OP, ParamType::Boolean, 1),
    (gl21::COLOR_MATERIAL, ParamType::Boolean, 1),
    (gl21::COLOR_WRITEMASK, ParamType::Boolean, 4),
    // The compressed-format list is dynamically sized; the `Int` getter arm
    // passes the query through to the host driver, which sizes the reply
    // itself (GL 2.1 supports both queries natively). The returned list is
    // the host driver's supported set, which is honest: those are exactly
    // the formats a compressed upload would succeed with.
    (gl21::NUM_COMPRESSED_TEXTURE_FORMATS, ParamType::Int, 1),
    (gl21::COMPRESSED_TEXTURE_FORMATS, ParamType::Int, 1),
    (gl21::CULL_FACE, ParamType::Boolean, 1),
    (gl21::CULL_FACE_MODE, ParamType::Int, 1),
    (gl21::CURRENT_COLOR, ParamType::Color, 4),
    // Type "R" (unclamped float vector): integer queries round to nearest.
    (gl21::CURRENT_NORMAL, ParamType::Float, 3),
    (gl21::CURRENT_TEXTURE_COORDS, ParamType::Float, 4),
    (gl21::DEPTH_BITS, ParamType::Int, 1),
    // Type "R": clamped to [0, 1] on set, rounded on integer queries.
    (gl21::DEPTH_CLEAR_VALUE, ParamType::Float, 1),
    (gl21::DEPTH_FUNC, ParamType::Int, 1),
    // Type "R", two components in [0, 1]; integer queries round.
    (gl21::DEPTH_RANGE, ParamType::Float, 2),
    (gl21::DEPTH_TEST, ParamType::Boolean, 1),
    (gl21::DEPTH_WRITEMASK, ParamType::Boolean, 1),
    (gl21::DITHER, ParamType::Boolean, 1),
    (gl21::ELEMENT_ARRAY_BUFFER_BINDING, ParamType::Int, 1),
    (gl21::FOG, ParamType::Boolean, 1),
    // TODO: FOG_COLOR (has special type conversion behavior)
    (gl21::FOG_HINT, ParamType::Int, 1),
    (gl21::FOG_MODE, ParamType::Int, 1),
    (gl21::FOG_DENSITY, ParamType::Float, 1),
    (gl21::FOG_START, ParamType::Float, 1),
    (gl21::FOG_END, ParamType::Float, 1),
    (gl21::FRONT_FACE, ParamType::Int, 1),
    (gl21::GREEN_BITS, ParamType::Int, 1),
    // OES_read_format: we can only guarantee what our ReadPixels path
    // handles natively, which is RGBA/UNSIGNED_BYTE (the commonly-reported
    // combination on iPhone OS PowerVR drivers as well).
    (IMPLEMENTATION_COLOR_READ_FORMAT_OES, ParamType::Int, 1),
    (IMPLEMENTATION_COLOR_READ_TYPE_OES, ParamType::Int, 1),
    (gl21::LIGHT_MODEL_AMBIENT, ParamType::Color, 4),
    (gl21::LIGHT_MODEL_TWO_SIDE, ParamType::Boolean, 1),
    // TODO: arbitrary number of lights?
    (gl21::LIGHT0, ParamType::Boolean, 1),
    (gl21::LIGHT1, ParamType::Boolean, 1),
    (gl21::LIGHT2, ParamType::Boolean, 1),
    (gl21::LIGHT3, ParamType::Boolean, 1),
    (gl21::LIGHT4, ParamType::Boolean, 1),
    (gl21::LIGHT5, ParamType::Boolean, 1),
    (gl21::LIGHT6, ParamType::Boolean, 1),
    (gl21::LIGHT7, ParamType::Boolean, 1),
    (gl21::LIGHTING, ParamType::Boolean, 1),
    (gl21::LINE_SMOOTH, ParamType::Boolean, 1),
    (gl21::LINE_SMOOTH_HINT, ParamType::Int, 1),
    (gl21::LINE_WIDTH, ParamType::Float, 1),
    (gl21::LOGIC_OP_MODE, ParamType::Int, 1),
    (gl21::MATRIX_MODE, ParamType::Int, 1),
    (gl21::MAX_CLIP_PLANES, ParamType::Int, 1),
    (gl21::MAX_LIGHTS, ParamType::Int, 1),
    (gl21::MAX_MODELVIEW_STACK_DEPTH, ParamType::Int, 1),
    (gl21::MAX_PROJECTION_STACK_DEPTH, ParamType::Int, 1),
    (gl21::MAX_TEXTURE_MAX_ANISOTROPY_EXT, ParamType::Float, 1),
    (gl21::MAX_TEXTURE_SIZE, ParamType::Int, 1),
    (gl21::MAX_TEXTURE_STACK_DEPTH, ParamType::Int, 1),
    (gl21::MAX_TEXTURE_UNITS, ParamType::Int, 1),
    (gl21::MAX_VIEWPORT_DIMS, ParamType::Int, 1),
    (gl21::MODELVIEW_MATRIX, ParamType::Float, 16),
    (gl21::MODELVIEW_STACK_DEPTH, ParamType::Int, 1),
    (gl21::MULTISAMPLE, ParamType::Boolean, 1),
    (gl21::NORMAL_ARRAY, ParamType::Boolean, 1),
    (gl21::NORMAL_ARRAY_BUFFER_BINDING, ParamType::Int, 1),
    (gl21::NORMAL_ARRAY_STRIDE, ParamType::Int, 1),
    (gl21::NORMAL_ARRAY_TYPE, ParamType::Int, 1),
    (gl21::NORMALIZE, ParamType::Boolean, 1),
    (gl21::PACK_ALIGNMENT, ParamType::Int, 1),
    (gl21::PERSPECTIVE_CORRECTION_HINT, ParamType::Int, 1),
    (gl21::POINT_DISTANCE_ATTENUATION, ParamType::Float, 3),
    (gl21::POINT_FADE_THRESHOLD_SIZE, ParamType::Float, 1),
    (gl21::POINT_SIZE, ParamType::Float, 1),
    // TODO: POINT_SIZE_ARRAY_OES etc? (not shared)
    (gl21::POINT_SIZE_MAX, ParamType::Float, 1),
    (gl21::POINT_SIZE_MIN, ParamType::Float, 1),
    (gl21::POINT_SIZE_RANGE, ParamType::Float, 2),
    (gl21::POINT_SMOOTH, ParamType::Boolean, 2),
    (gl21::POINT_SMOOTH_HINT, ParamType::Int, 2),
    (gl21::POINT_SPRITE, ParamType::Boolean, 1),
    (gl21::POLYGON_OFFSET_FACTOR, ParamType::Float, 1),
    (gl21::POLYGON_OFFSET_FILL, ParamType::Boolean, 1),
    (gl21::POLYGON_OFFSET_UNITS, ParamType::Float, 1),
    (gl21::PROJECTION_MATRIX, ParamType::Float, 16),
    (gl21::PROJECTION_STACK_DEPTH, ParamType::Int, 1),
    (gl21::RED_BITS, ParamType::Int, 1),
    (gl21::RESCALE_NORMAL, ParamType::Boolean, 1),
    (gl21::SAMPLE_ALPHA_TO_COVERAGE, ParamType::Boolean, 1),
    (gl21::SAMPLE_ALPHA_TO_ONE, ParamType::Boolean, 1),
    (gl21::SAMPLE_BUFFERS, ParamType::Int, 1),
    (gl21::SAMPLE_COVERAGE, ParamType::Boolean, 1),
    (gl21::SAMPLE_COVERAGE_INVERT, ParamType::Boolean, 1),
    (gl21::SAMPLE_COVERAGE_VALUE, ParamType::Float, 1),
    (gl21::SAMPLES, ParamType::Int, 1),
    (gl21::SCISSOR_BOX, ParamType::Int, 4),
    (gl21::SCISSOR_TEST, ParamType::Boolean, 1),
    (gl21::SHADE_MODEL, ParamType::Int, 1),
    (gl21::SMOOTH_LINE_WIDTH_RANGE, ParamType::Float, 2),
    (gl21::SMOOTH_POINT_SIZE_RANGE, ParamType::Float, 2),
    (gl21::STENCIL_BITS, ParamType::Int, 1),
    (gl21::STENCIL_CLEAR_VALUE, ParamType::Int, 1),
    (gl21::STENCIL_FAIL, ParamType::Int, 1),
    (gl21::STENCIL_FUNC, ParamType::Int, 1),
    (gl21::STENCIL_PASS_DEPTH_FAIL, ParamType::Int, 1),
    (gl21::STENCIL_PASS_DEPTH_PASS, ParamType::Int, 1),
    (gl21::STENCIL_REF, ParamType::Int, 1),
    (gl21::STENCIL_TEST, ParamType::Boolean, 1),
    (gl21::STENCIL_VALUE_MASK, ParamType::Int, 1),
    (gl21::STENCIL_WRITEMASK, ParamType::Int, 1),
    (gl21::SUBPIXEL_BITS, ParamType::Int, 1),
    (gl21::TEXTURE_2D, ParamType::Boolean, 1),
    (gl21::TEXTURE_BINDING_2D, ParamType::Int, 1),
    (gl21::TEXTURE_COORD_ARRAY, ParamType::Boolean, 1),
    (gl21::TEXTURE_COORD_ARRAY_BUFFER_BINDING, ParamType::Int, 1),
    (gl21::TEXTURE_COORD_ARRAY_SIZE, ParamType::Int, 1),
    (gl21::TEXTURE_COORD_ARRAY_STRIDE, ParamType::Int, 1),
    (gl21::TEXTURE_COORD_ARRAY_TYPE, ParamType::Int, 1),
    (gl21::TEXTURE_MATRIX, ParamType::Float, 16),
    (gl21::TEXTURE_STACK_DEPTH, ParamType::Int, 1),
    (gl21::UNPACK_ALIGNMENT, ParamType::Int, 1),
    (gl21::VIEWPORT, ParamType::Int, 4),
    (gl21::VERTEX_ARRAY, ParamType::Boolean, 1),
    (gl21::VERTEX_ARRAY_BUFFER_BINDING, ParamType::Int, 1),
    (gl21::VERTEX_ARRAY_SIZE, ParamType::Int, 1),
    (gl21::VERTEX_ARRAY_STRIDE, ParamType::Int, 1),
    (gl21::VERTEX_ARRAY_TYPE, ParamType::Int, 1),
    // OES_framebuffer_object -> EXT_framebuffer_object
    (gl21::FRAMEBUFFER_BINDING_EXT, ParamType::Int, 1),
    // APPLE_framebuffer_multisample: the read binding is a GLuint name,
    // not a float. Query it as an integer to preserve all of its bits.
    // https://github.com/KhronosGroup/OpenGL-Registry/blob/main/extensions/APPLE/APPLE_framebuffer_multisample.txt
    (0x8caa, ParamType::Int, 1),
    (gl21::RENDERBUFFER_BINDING_EXT, ParamType::Int, 1),
    // EXT_texture_lod_bias
    (gl21::MAX_TEXTURE_LOD_BIAS_EXT, ParamType::Float, 1),
    // OES_matrix_palette -> ARB_matrix_palette
    (gl21::MAX_PALETTE_MATRICES_ARB, ParamType::Int, 1),
    // OES_matrix_palette -> ARB_vertex_blend
    (gl21::MAX_VERTEX_UNITS_ARB, ParamType::Int, 1),
    // OpenGL ES 2.0 / GL 2.0
    (gl21::CURRENT_PROGRAM, ParamType::Int, 1),
    (gl21::MAX_VERTEX_ATTRIBS, ParamType::Int, 1),
    (gl21::MAX_VERTEX_UNIFORM_COMPONENTS, ParamType::Int, 1),
    (gl21::MAX_FRAGMENT_UNIFORM_COMPONENTS, ParamType::Int, 1),
    (gl21::MAX_VARYING_FLOATS, ParamType::Int, 1),
    (gl21::MAX_TEXTURE_IMAGE_UNITS, ParamType::Int, 1),
    (gl21::MAX_VERTEX_TEXTURE_IMAGE_UNITS, ParamType::Int, 1),
    (gl21::MAX_COMBINED_TEXTURE_IMAGE_UNITS, ParamType::Int, 1),
    (gl21::MAX_RENDERBUFFER_SIZE_EXT, ParamType::Int, 1),
]);

const UNSUPPORTED_GET_PARAMS: ParamTable = ParamTable(&[
    (gl21::COMPRESSED_TEXTURE_FORMATS, ParamType::Int, 0), // Dynamically sized
]);

const POINT_PARAMS: ParamTable = ParamTable(&[
    (gl21::POINT_SIZE_MIN, ParamType::Float, 1),
    (gl21::POINT_SIZE_MAX, ParamType::Float, 1),
    (gl21::POINT_DISTANCE_ATTENUATION, ParamType::Float, 3),
    (gl21::POINT_FADE_THRESHOLD_SIZE, ParamType::Float, 1),
    (gl21::POINT_SMOOTH, ParamType::Boolean, 1),
]);

/// Table of `glFog` parameters shared by OpenGL ES 1.1 and OpenGL 2.1.
const FOG_PARAMS: ParamTable = ParamTable(&[
    // Despite only having f, fv, x and xv setters in OpenGL ES 1.1, this is
    // an integer! (You're meant to use the x/xv setter.)
    (gl21::FOG_MODE, ParamType::Int, 1),
    (gl21::FOG_DENSITY, ParamType::Float, 1),
    (gl21::FOG_START, ParamType::Float, 1),
    (gl21::FOG_END, ParamType::Float, 1),
    (gl21::FOG_COLOR, ParamType::Color, 4),
]);

/// Table of `glLight` parameters shared by OpenGL ES 1.1 and OpenGL 2.1.
const LIGHT_PARAMS: ParamTable = ParamTable(&[
    (gl21::AMBIENT, ParamType::Float, 4),
    (gl21::DIFFUSE, ParamType::Float, 4),
    (gl21::SPECULAR, ParamType::Float, 4),
    (gl21::POSITION, ParamType::Float, 4),
    (gl21::SPOT_CUTOFF, ParamType::Float, 1),
    (gl21::SPOT_DIRECTION, ParamType::Float, 3),
    (gl21::SPOT_EXPONENT, ParamType::Float, 1),
    (gl21::CONSTANT_ATTENUATION, ParamType::Float, 1),
    (gl21::LINEAR_ATTENUATION, ParamType::Float, 1),
    (gl21::QUADRATIC_ATTENUATION, ParamType::Float, 1),
]);

const LIGHT_MODEL_PARAMS: ParamTable = ParamTable(&[
    (gl21::LIGHT_MODEL_AMBIENT, ParamType::Float, 4),
    (gl21::LIGHT_MODEL_TWO_SIDE, ParamType::Boolean, 1),
]);

/// Table of `glMaterial` parameters shared by OpenGL ES 1.1 and OpenGL 2.1.
const MATERIAL_PARAMS: ParamTable = ParamTable(&[
    (gl21::AMBIENT, ParamType::Float, 4),
    (gl21::DIFFUSE, ParamType::Float, 4),
    (gl21::SPECULAR, ParamType::Float, 4),
    (gl21::EMISSION, ParamType::Float, 4),
    (gl21::SHININESS, ParamType::Float, 1),
    // Not a true parameter: it's equivalent to calling glMaterial twice, once
    // for GL_AMBIENT and once for GL_DIFFUSE.
    (gl21::AMBIENT_AND_DIFFUSE, ParamType::Float, 4),
]);

/// Table of `glTexEnv` parameters for the `GL_TEXTURE_ENV` target shared by
/// OpenGL ES 1.1 and OpenGL 2.1.
const TEX_ENV_PARAMS: ParamTable = ParamTable(&[
    (gl21::TEXTURE_ENV_MODE, ParamType::Int, 1),
    (gl21::COORD_REPLACE, ParamType::Int, 1),
    (gl21::COMBINE_RGB, ParamType::Int, 1),
    (gl21::COMBINE_ALPHA, ParamType::Int, 1),
    (gl21::SRC0_RGB, ParamType::Int, 1),
    (gl21::SRC1_RGB, ParamType::Int, 1),
    (gl21::SRC2_RGB, ParamType::Int, 1),
    (gl21::SRC0_ALPHA, ParamType::Int, 1),
    (gl21::SRC1_ALPHA, ParamType::Int, 1),
    (gl21::SRC2_ALPHA, ParamType::Int, 1),
    (gl21::OPERAND0_RGB, ParamType::Int, 1),
    (gl21::OPERAND1_RGB, ParamType::Int, 1),
    (gl21::OPERAND2_RGB, ParamType::Int, 1),
    (gl21::OPERAND0_ALPHA, ParamType::Int, 1),
    (gl21::OPERAND1_ALPHA, ParamType::Int, 1),
    (gl21::OPERAND2_ALPHA, ParamType::Int, 1),
    (gl21::TEXTURE_ENV_COLOR, ParamType::Float, 4),
    (gl21::RGB_SCALE, ParamType::Float, 1),
    (gl21::ALPHA_SCALE, ParamType::Float, 1),
]);

/// Table of `glTexParameter` parameters.
const TEX_PARAMS: ParamTable = ParamTable(&[
    (gl21::TEXTURE_MIN_FILTER, ParamType::Int, 1),
    (gl21::TEXTURE_MAG_FILTER, ParamType::Int, 1),
    (gl21::TEXTURE_WRAP_S, ParamType::Int, 1),
    (gl21::TEXTURE_WRAP_T, ParamType::Int, 1),
    (gl21::GENERATE_MIPMAP, ParamType::Int, 1),
    (gl21::TEXTURE_MAX_ANISOTROPY_EXT, ParamType::Float, 1),
    (gl21::MAX_TEXTURE_MAX_ANISOTROPY_EXT, ParamType::Float, 1),
]);

const UNSUPPORTED_TEX_PARAMS: ParamTable =
    ParamTable(&[(gl21::TEXTURE_MAX_LEVEL, ParamType::Float, 1)]);

const MATRIX_PALETTE_MIN_MATRICES: usize = 9;
const MATRIX_PALETTE_DEFAULT_UNITS: usize = 3;
const MATRIX_PALETTE_MAX_UNITS: usize = MATRIX_PALETTE_DEFAULT_UNITS;

/// Column-major flat 4×4 identity matrix.
const MATRIX_IDENTITY: [GLfloat; 16] = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0, //
];

/// Multiply two column-major flat 4×4 matrices, returning `a * b` using the
/// OpenGL convention (so that applying the result to a column vector is
/// equivalent to applying `b` then `a`). `m[col * 4 + row]` indexing.
fn mat4_multiply(a: &[GLfloat; 16], b: &[GLfloat; 16]) -> [GLfloat; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0f32;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[col * 4 + k];
            }
            out[col * 4 + row] = sum;
        }
    }
    out
}

/// Transform a 4-component column vector by a column-major flat 4×4 matrix.
fn mat4_transform(m: &[GLfloat; 16], v: [GLfloat; 4]) -> [GLfloat; 4] {
    let mut out = [0.0f32; 4];
    for row in 0..4 {
        out[row] = m[row] * v[0] + m[4 + row] * v[1] + m[8 + row] * v[2] + m[12 + row] * v[3];
    }
    out
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum MatrixModeState {
    ModelView,
    Projection,
    Texture,
    MatrixPalette,
}

#[derive(Copy, Clone, Debug)]
struct MatrixArrayPointerState {
    size: GLint,
    type_: GLenum,
    stride: GLsizei,
    pointer: *const GLvoid,
    enabled: bool,
    buffer_binding: GLuint,
}

impl Default for MatrixArrayPointerState {
    fn default() -> Self {
        MatrixArrayPointerState {
            size: 0,
            type_: 0,
            stride: 0,
            pointer: std::ptr::null(),
            enabled: false,
            buffer_binding: 0,
        }
    }
}

struct PalettedMip {
    width: GLsizei,
    height: GLsizei,
    row_bytes: usize,
    flat_nibbles: bool,
    indices: std::ops::Range<usize>,
}

// OES_compressed_paletted_texture stores one palette followed by level 0
// through |level|. PALETTE4 rows start with a high nibble; PALETTE8 rows
// contain width bytes, not whole words.
// https://registry.khronos.org/OpenGL/extensions/OES/OES_compressed_paletted_texture.txt
// https://github.com/google/angle/blob/main/src/libANGLE/formatutils.cpp
fn paletted_upload_layout(
    format: &PalettedTextureFormat,
    width: GLsizei,
    height: GLsizei,
    level: GLint,
    image_size: usize,
) -> Result<(usize, usize, Vec<PalettedMip>), GLenum> {
    if width < 0 || height < 0 || level > 0 {
        return Err(gl21::INVALID_VALUE);
    }
    let last_level = level.unsigned_abs();
    if last_level > (width.max(height).max(1) as u32).ilog2() {
        return Err(gl21::INVALID_VALUE);
    }

    let entry_size: usize = match format.palette_entry_type {
        gl21::UNSIGNED_BYTE if format.palette_entry_format == gl21::RGB => 3,
        gl21::UNSIGNED_BYTE => 4,
        gl21::UNSIGNED_SHORT_5_6_5
        | gl21::UNSIGNED_SHORT_4_4_4_4
        | gl21::UNSIGNED_SHORT_5_5_5_1 => 2,
        _ => unreachable!("unknown palette entry type"),
    };
    let palette_size = entry_size * if format.index_is_nibble { 16 } else { 256 };
    let mut offset = palette_size;
    let mut levels = Vec::new();
    for mip in 0..=last_level {
        let mip_width = if width == 0 { 0 } else { (width >> mip).max(1) };
        let mip_height = if height == 0 { 0 } else { (height >> mip).max(1) };
        let row_bytes = if format.index_is_nibble {
            (mip_width as usize).div_ceil(2)
        } else {
            mip_width as usize
        };
        let next_offset = row_bytes
            .checked_mul(mip_height as usize)
            .and_then(|bytes| offset.checked_add(bytes))
            .ok_or(gl21::INVALID_VALUE)?;
        levels.push(PalettedMip {
            width: mip_width,
            height: mip_height,
            row_bytes,
            flat_nibbles: false,
            indices: offset..next_offset,
        });
        offset = next_offset;
    }
    if offset != image_size {
        // Some payloads that the desktop translator used to accept before
        // canonical row packing supplied flat PALETTE4 index bits or
        // word-rounded PALETTE8 indices. Size disambiguates a single level.
        if level != 0 || width == 0 || height == 0 {
            return Err(gl21::INVALID_VALUE);
        }
        let texels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(gl21::INVALID_VALUE)?;
        let legacy_bytes = if format.index_is_nibble {
            texels.div_ceil(2)
        } else {
            texels
                .checked_add((4 - texels % 4) % 4)
                .ok_or(gl21::INVALID_VALUE)?
        };
        if palette_size.checked_add(legacy_bytes) != Some(image_size) {
            return Err(gl21::INVALID_VALUE);
        }
        if format.index_is_nibble {
            levels[0].flat_nibbles = true;
            levels[0].indices = palette_size..image_size;
        }
    }
    Ok((palette_size, entry_size, levels))
}

// A single compressed command must not change a smaller mip when its
// base image exceeds the texture limit that the guest sees.
// https://registry.khronos.org/OpenGL/specs/es/1.1/es_full_spec_1.1.pdf
fn with_supported_paletted_size(
    width: GLsizei,
    height: GLsizei,
    max_size: GLint,
    upload: impl FnOnce() -> Result<(), GLenum>,
) -> Result<(), GLenum> {
    if width > max_size || height > max_size {
        return Err(gl21::INVALID_VALUE);
    }
    upload()
}

fn expand_paletted_level(
    format: &PalettedTextureFormat,
    entry_size: usize,
    palette: &[u8],
    indices: &[u8],
    mip: &PalettedMip,
) -> Result<Vec<u8>, GLenum> {
    let size = (mip.width as usize)
        .checked_mul(mip.height as usize)
        .and_then(|pixels| pixels.checked_mul(entry_size))
        .ok_or(gl21::OUT_OF_MEMORY)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(size)
        .map_err(|_| gl21::OUT_OF_MEMORY)?;
    for y in 0..mip.height as usize {
        let row = y * mip.row_bytes;
        for x in 0..mip.width as usize {
            let index = if format.index_is_nibble {
                let (byte, component) = if mip.flat_nibbles {
                    let texel = y * mip.width as usize + x;
                    (texel / 2, texel % 2)
                } else {
                    (row + x / 2, x % 2)
                };
                (indices[byte] >> ((1 - component) * 4)) & 0xf
            } else {
                indices[row + x]
            };
            let start = index as usize * entry_size;
            output.extend_from_slice(&palette[start..start + entry_size]);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod paletted_texture_upload_tests {
    use super::*;

    #[test]
    fn palette4_missing_index_reports_error_without_calling_desktop_gl() {
        let mut state = new_gles1_on_gl2_state();
        let mut backend = GLES1OnGL2 { state: &mut state };
        let palette = [0u8; 32];
        unsafe {
            backend.CompressedTexImage2D(
                gles11::TEXTURE_2D,
                0,
                gles11::PALETTE4_RGB5_A1_OES,
                1,
                1,
                0,
                palette.len() as GLsizei,
                palette.as_ptr().cast(),
            );
            assert_eq!(backend.GetError(), gles11::INVALID_VALUE);
        }
        assert!(backend.state.compressed_texture_error.is_none());
    }

    #[test]
    fn oversized_paletted_base_leaves_all_mip_levels_unchanged() {
        let format = PalettedTextureFormat::get_info(gles11::PALETTE4_RGB8_OES).unwrap();
        let max = 4;
        for (width, height, image_size) in [(5, 1, 52), (1, 5, 55)] {
            let (_, _, levels) =
                paletted_upload_layout(&format, width, height, -1, image_size).unwrap();
            assert!(levels[1].width <= max && levels[1].height <= max);
            let mut calls = 0;
            let mut texture_levels = [(1, 1), (1, 1)];
            let result = with_supported_paletted_size(width, height, max, || {
                for (index, mip) in levels.iter().enumerate() {
                    calls += 1;
                    texture_levels[index] = (mip.width, mip.height);
                }
                Ok(())
            });
            assert_eq!(result, Err(gl21::INVALID_VALUE));
            assert_eq!(calls, 0);
            assert_eq!(texture_levels, [(1, 1), (1, 1)]);
        }
    }

    #[test]
    fn palette4_odd_rows_and_mips_use_high_nibbles_and_one_palette() {
        let format = PalettedTextureFormat::get_info(gles11::PALETTE4_RGB8_OES).unwrap();
        let (palette_size, entry_size, levels) =
            paletted_upload_layout(&format, 3, 2, -1, 53).unwrap();
        assert_eq!((palette_size, entry_size), (48, 3));
        assert_eq!(levels[0].indices, 48..52);
        assert_eq!(levels[1].indices, 52..53);
        let palette = (0u8..48).collect::<Vec<_>>();
        let base = expand_paletted_level(
            &format,
            entry_size,
            &palette,
            &[0x12, 0x3f, 0x45, 0x6f],
            &levels[0],
        )
        .unwrap();
        assert_eq!(base, (3u8..21).collect::<Vec<_>>());
        let mip = expand_paletted_level(&format, entry_size, &palette, &[0x7f], &levels[1])
            .unwrap();
        assert_eq!(mip, [21, 22, 23]);
    }

    #[test]
    fn palette4_flat_legacy_rows_match_canonical_pixels() {
        let format = PalettedTextureFormat::get_info(gles11::PALETTE4_RGBA8_OES).unwrap();
        let mut palette = [0u8; 64];
        let expected = [0xa1, 0xa2, 0xa3, 0xff, 0xb1, 0xb2, 0xb3, 0xff];
        palette[4..12].copy_from_slice(&expected);
        for (indices, flat) in [(&[0x12][..], true), (&[0x1a, 0x2b][..], false)] {
            let (_, entry_size, levels) =
                paletted_upload_layout(&format, 1, 2, 0, palette.len() + indices.len()).unwrap();
            assert_eq!(levels[0].flat_nibbles, flat);
            let pixels =
                expand_paletted_level(&format, entry_size, &palette, indices, &levels[0]).unwrap();
            assert_eq!(pixels, expected);
        }
        for (height, level, image_size) in [(1, 0, 64), (2, 0, 67), (2, -1, 66)] {
            assert!(matches!(
                paletted_upload_layout(&format, 1, height, level, image_size),
                Err(gl21::INVALID_VALUE)
            ));
        }
    }

    #[test]
    fn palette8_single_texel_accepts_tight_and_legacy_word_padded_data() {
        let format = PalettedTextureFormat::get_info(gles11::PALETTE8_RGBA8_OES).unwrap();
        let (palette_size, _, levels) =
            paletted_upload_layout(&format, 1, 1, 0, 1025).unwrap();
        assert_eq!(palette_size, 1024);
        assert_eq!(levels[0].indices, 1024..1025);
        let (_, _, padded) = paletted_upload_layout(&format, 1, 1, 0, 1028).unwrap();
        assert_eq!(padded[0].indices, 1024..1025);
        assert!(matches!(
            paletted_upload_layout(&format, 1, 1, 0, 1027),
            Err(gl21::INVALID_VALUE)
        ));
    }
}

pub struct GLES1OnGL2State {
    pointer_needs_translation: [bool; ARRAYS.len()],
    array_types: [GLenum; ARRAYS.len()],
    texture_translation_types: HashMap<GLenum, GLenum>,
    array_translation_buffers: [Vec<GLfloat>; ARRAYS.len()],
    texture_translation_buffers: HashMap<GLenum, Vec<GLfloat>>,
    /// `GL_ARRAY_BUFFER_BINDING` as it was before `translate_client_arrays`
    /// started rebinding buffers, so `restore_client_arrays` can put it
    /// back. `None` when no translation is in progress.
    translation_saved_array_buffer: Option<GLuint>,
    matrix_mode: MatrixModeState,
    matrix_palette_enabled: bool,
    current_palette_matrix: GLuint,
    palette_matrices: Vec<[GLfloat; 16]>,
    palette_weight_state: MatrixArrayPointerState,
    palette_index_state: MatrixArrayPointerState,
    compressed_texture_error: Option<GLenum>,
}

pub struct GLES1OnGL2Context {
    gl_ctx: GLContext,
    state: GLES1OnGL2State,
    is_loaded: bool,
}

/// Build the initial backend state. Centralised so both context constructors
/// stay in sync as fields are added.
fn new_gles1_on_gl2_state() -> GLES1OnGL2State {
    GLES1OnGL2State {
        pointer_needs_translation: [false; ARRAYS.len()],
        array_types: [gl21::FLOAT; ARRAYS.len()],
        texture_translation_types: HashMap::new(),
        array_translation_buffers: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        texture_translation_buffers: HashMap::new(),
        translation_saved_array_buffer: None,
        matrix_mode: MatrixModeState::ModelView,
        matrix_palette_enabled: false,
        current_palette_matrix: 0,
        // OES_matrix_palette: "all matrices are set to the identity" initially.
        palette_matrices: vec![MATRIX_IDENTITY; MATRIX_PALETTE_MIN_MATRICES],
        palette_weight_state: MatrixArrayPointerState::default(),
        palette_index_state: MatrixArrayPointerState::default(),
        compressed_texture_error: None,
    }
}

impl GLESContext for GLES1OnGL2Context {
    fn description() -> &'static str {
        "OpenGL ES 1.1 via touchHLE GLES1-on-GL2 layer"
    }

    fn new(window: &mut Window) -> Result<Self, String> {
        Ok(Self {
            gl_ctx: window.create_gl_context(GLVersion::GL21Compat)?,
            state: new_gles1_on_gl2_state(),
            is_loaded: false,
        })
    }

    fn make_current<'gl_ctx, 'win: 'gl_ctx>(
        &'gl_ctx mut self,
        window: &'win mut Window,
    ) -> crate::gles::CurrentGLES<'gl_ctx> {
        if self.gl_ctx.is_current() && self.is_loaded {
            return crate::gles::CurrentGLES::ES1OnGL2(GLES1OnGL2 {
                state: &mut self.state,
            });
        }

        unsafe {
            window.make_gl_context_current(&self.gl_ctx);
        }
        gl21::load_with(|s| window.gl_get_proc_address(s));
        self.is_loaded = true;

        crate::gles::CurrentGLES::ES1OnGL2(GLES1OnGL2 {
            state: &mut self.state,
        })
    }

    unsafe fn make_current_unchecked_for_window<'gl_ctx>(
        &'gl_ctx mut self,
        make_current_fn: &mut dyn FnMut(&GLContext),
        loader_fn: &mut dyn FnMut(&'static str) -> *const std::ffi::c_void,
    ) -> crate::gles::CurrentGLES<'gl_ctx> {
        if self.gl_ctx.is_current() && self.is_loaded {
            return crate::gles::CurrentGLES::ES1OnGL2(GLES1OnGL2 {
                state: &mut self.state,
            });
        }

        make_current_fn(&self.gl_ctx);
        gl21::load_with(loader_fn);
        self.is_loaded = true;

        crate::gles::CurrentGLES::ES1OnGL2(GLES1OnGL2 {
            state: &mut self.state,
        })
    }
}

pub struct GLES1OnGL2<'a> {
    state: &'a mut GLES1OnGL2State,
}

impl GLES1OnGL2<'_> {
    /// If any fixed-point or signed-byte arrays are in use at the time of a
    /// draw call, this function converts the data to floating-point and
    /// replace the pointers. [Self::restore_client_arrays] can be called
    /// after to restore the original state.
    unsafe fn translate_client_arrays(
        &mut self,
        first: GLint,
        count: GLsizei,
    ) -> Vec<ArrayStateBackup> {
        let mut backups = Vec::new();
        if count == 0 {
            return backups;
        }
        let mut old_client_active_texture = 0;
        gl21::GetIntegerv(gl21::CLIENT_ACTIVE_TEXTURE, &mut old_client_active_texture);
        for (i, array_info) in ARRAYS.iter().enumerate() {
            // Decide whether we need to do anything for this array

            if !self.state.pointer_needs_translation[i] {
                continue;
            }

            // Every enabled client texture unit needs its own conversion and
            // backing storage, including units other than GL_ACTIVE_TEXTURE.
            let texture_units: Vec<_> = if array_info.name == gl21::TEXTURE_COORD_ARRAY {
                self.state
                    .texture_translation_types
                    .keys()
                    .copied()
                    .map(Some)
                    .collect()
            } else {
                vec![None]
            };
            for client_texture in texture_units {
                let source_type = if let Some(unit) = client_texture {
                    gl21::ClientActiveTexture(unit);
                    self.state.texture_translation_types[&unit]
                } else {
                    self.state.array_types[i]
                };

                let mut is_active = gl21::FALSE;
                gl21::GetBooleanv(array_info.name, &mut is_active);
                if is_active != gl21::TRUE {
                    continue;
                }

                let mut buffer_binding = 0;
                gl21::GetIntegerv(array_info.buffer_binding, &mut buffer_binding);

                // Remember the guest's GL_ARRAY_BUFFER binding before the
                // map/unbind below and the restore_client_arrays rebinds.
                // Leaving it changed desynchronizes the guest's binding from
                // the driver's, turning the next gl*Pointer offset into a
                // bogus client pointer.
                if self.state.translation_saved_array_buffer.is_none() {
                    let mut current_array_buffer: GLint = 0;
                    gl21::GetIntegerv(gl21::ARRAY_BUFFER_BINDING, &mut current_array_buffer);
                    self.state.translation_saved_array_buffer =
                        Some(current_array_buffer as GLuint);
                }

                // Get and back up data

                let size = array_info.size.map(|size_enum| {
                    let mut size: GLint = 0;
                    gl21::GetIntegerv(size_enum, &mut size);
                    size
                });
                let mut stride: GLsizei = 0;
                gl21::GetIntegerv(array_info.stride, &mut stride);
                let old_pointer = {
                    let mut pointer: *mut GLvoid = std::ptr::null_mut();
                    // The second argument to glGetPointerv must be a mutable
                    // pointer, but gl_generator generates the wrong signature
                    // by mistake, see https://github.com/brendanzab/gl-rs/issues/541
                    #[allow(clippy::unnecessary_mut_passed)]
                    gl21::GetPointerv(array_info.pointer, &mut pointer);
                    pointer.cast_const()
                };

                backups.push(ArrayStateBackup {
                    array_index: i,
                    client_texture,
                    size,
                    stride,
                    pointer: old_pointer,
                    buffer_binding: buffer_binding.try_into().unwrap(),
                });

                let pointer = if buffer_binding != 0 {
                    // Map the buffer *this* array sources from; it isn't
                    // necessarily the one currently bound to GL_ARRAY_BUFFER
                    // A previous iteration may have unbound it, or the guest
                    // may have bound another buffer since setting the array.
                    gl21::BindBuffer(gl21::ARRAY_BUFFER, buffer_binding as GLuint);
                    let mapped_buffer = gl21::MapBuffer(gl21::ARRAY_BUFFER, gl21::READ_ONLY);
                    assert!(!mapped_buffer.is_null());
                    // in this case the old_pointer is actually an offest!
                    mapped_buffer.add(old_pointer as usize)
                } else {
                    old_pointer
                };

                // Create translated array and substitute pointer

                let size = size.unwrap_or_else(|| {
                    assert!(array_info.name == gl21::NORMAL_ARRAY);
                    3
                });
                let buffer = if let Some(unit) = client_texture {
                    self.state
                        .texture_translation_buffers
                        .entry(unit)
                        .or_default()
                } else {
                    &mut self.state.array_translation_buffers[i]
                };
                Self::translate_array_elements(
                    buffer,
                    pointer.cast(),
                    source_type,
                    size,
                    stride,
                    first,
                    count,
                );

                if buffer_binding != 0 {
                    gl21::UnmapBuffer(gl21::ARRAY_BUFFER);
                }
                // The temporary data is always a client pointer, even when the
                // guest bound another VBO after setting its source pointer.
                gl21::BindBuffer(gl21::ARRAY_BUFFER, 0);

                let buffer_ptr: *const GLfloat = buffer.as_ptr();
                let buffer_ptr: *const GLvoid = buffer_ptr.cast();
                match array_info.name {
                    gl21::COLOR_ARRAY => gl21::ColorPointer(size, gl21::FLOAT, 0, buffer_ptr),
                    gl21::NORMAL_ARRAY => {
                        assert!(size == 3);
                        gl21::NormalPointer(gl21::FLOAT, 0, buffer_ptr)
                    }
                    gl21::TEXTURE_COORD_ARRAY => {
                        gl21::TexCoordPointer(size, gl21::FLOAT, 0, buffer_ptr)
                    }
                    gl21::VERTEX_ARRAY => gl21::VertexPointer(size, gl21::FLOAT, 0, buffer_ptr),
                    _ => unreachable!(),
                }
            }
        }
        gl21::ClientActiveTexture(old_client_active_texture as GLenum);
        backups
    }
    unsafe fn restore_client_arrays(&mut self, from_backup: Vec<ArrayStateBackup>) {
        let mut old_client_active_texture = 0;
        gl21::GetIntegerv(gl21::CLIENT_ACTIVE_TEXTURE, &mut old_client_active_texture);
        for backup in from_backup {
            let ArrayStateBackup {
                array_index,
                client_texture,
                size,
                stride,
                pointer,
                buffer_binding,
            } = backup;
            let array_info = &ARRAYS[array_index];

            // The pointer is an offset into `buffer_binding` if that is
            // non-zero, and a client pointer otherwise — in which case
            // GL_ARRAY_BUFFER must be unbound, or the driver would treat the
            // client pointer as an offset into whatever the previous
            // iteration left bound.
            gl21::BindBuffer(gl21::ARRAY_BUFFER, buffer_binding);

            match array_info.name {
                gl21::COLOR_ARRAY => {
                    gl21::ColorPointer(size.unwrap(), gl21::FLOAT, stride, pointer)
                }
                gl21::NORMAL_ARRAY => {
                    assert!(size.is_none());
                    gl21::NormalPointer(gl21::FLOAT, stride, pointer)
                }
                gl21::TEXTURE_COORD_ARRAY => {
                    gl21::ClientActiveTexture(client_texture.unwrap());
                    gl21::TexCoordPointer(size.unwrap(), gl21::FLOAT, stride, pointer);
                }
                gl21::VERTEX_ARRAY => {
                    gl21::VertexPointer(size.unwrap(), gl21::FLOAT, stride, pointer)
                }
                _ => unreachable!(),
            }
        }
        gl21::ClientActiveTexture(old_client_active_texture as GLenum);
        // Put the guest's GL_ARRAY_BUFFER binding back (see
        // translate_client_arrays).
        if let Some(saved) = self.state.translation_saved_array_buffer.take() {
            gl21::BindBuffer(gl21::ARRAY_BUFFER, saved);
        }
    }

    /// Keep vertex indices unchanged so indexed draws and nonzero `first`
    /// still address the same elements after expanding bytes or fixed point.
    unsafe fn translate_array_elements(
        buffer: &mut Vec<GLfloat>,
        pointer: *const u8,
        type_: GLenum,
        size: GLint,
        stride: GLsizei,
        first: GLint,
        count: GLsizei,
    ) {
        assert!(first >= 0 && count >= 0 && (1..=4).contains(&size) && stride >= 0);
        let (first, count, size, stride) = (
            first as usize,
            count as usize,
            size as usize,
            stride as usize,
        );
        buffer.clear();
        if count == 0 {
            return;
        }
        buffer.resize((first + count) * size, 0.0);
        for index in first..first + count {
            let mut vector = [0.0; 4];
            Self::read_array_element_f32(pointer, index, size, type_, stride, &mut vector);
            buffer[index * size..(index + 1) * size].copy_from_slice(&vector[..size]);
        }
    }

    /// Returns `true` if `GL_OES_matrix_palette` skinning is active for the
    /// current draw: the palette is enabled and both the weight and matrix
    /// index client arrays are enabled. When this is false the regular
    /// fixed-function path handles the draw.
    unsafe fn matrix_palette_active(&self) -> bool {
        self.state.matrix_palette_enabled
            && self.state.palette_weight_state.enabled
            && self.state.palette_index_state.enabled
    }

    /// Read one element of a client/array-buffer-backed pointer array as up to
    /// 4 `f32`s, decoding the source type. Used to gather vertex positions,
    /// blend weights and matrix indices for CPU skinning.
    ///
    /// `base` already points at element 0 in host memory (offset/buffer
    /// translation resolved by the caller). `stride` of 0 means tightly
    /// packed (`size * element_size`).
    unsafe fn read_array_element_f32(
        base: *const u8,
        index: usize,
        size: usize,
        type_: GLenum,
        stride: usize,
        out: &mut [GLfloat; 4],
    ) {
        let element_size = match type_ {
            gl21::BYTE | gl21::UNSIGNED_BYTE => 1usize,
            gl21::SHORT | gl21::UNSIGNED_SHORT => 2,
            gl21::FLOAT | gles11::FIXED => 4,
            _ => 4,
        };
        let effective_stride = if stride == 0 {
            size * element_size
        } else {
            stride
        };
        let elem_ptr = base.add(index * effective_stride);
        for c in 0..size {
            let comp_ptr = elem_ptr.add(c * element_size);
            out[c] = match type_ {
                gl21::FLOAT => (comp_ptr as *const GLfloat).read_unaligned(),
                gles11::FIXED => fixed_to_float((comp_ptr as *const GLfixed).read_unaligned()),
                gl21::UNSIGNED_BYTE => (comp_ptr as *const u8).read_unaligned() as GLfloat,
                gl21::BYTE => (comp_ptr as *const i8).read_unaligned() as GLfloat,
                gl21::UNSIGNED_SHORT => (comp_ptr as *const u16).read_unaligned() as GLfloat,
                gl21::SHORT => (comp_ptr as *const i16).read_unaligned() as GLfloat,
                _ => 0.0,
            };
        }
    }

    /// Resolve a client array pointer or a byte offset into a mapped VBO.
    /// Interleaved arrays share one mapping for their buffer object.
    unsafe fn resolve_array_base(
        pointer: *const GLvoid,
        buffer_binding: GLuint,
        mappings: &mut [(GLuint, *const u8)],
    ) -> *const u8 {
        if buffer_binding == 0 {
            return pointer.cast();
        }
        let base = if let Some((_, base)) = mappings.iter().find(|(id, _)| *id == buffer_binding) {
            *base
        } else {
            gl21::BindBuffer(gl21::ARRAY_BUFFER, buffer_binding);
            let mapped = gl21::MapBuffer(gl21::ARRAY_BUFFER, gl21::READ_ONLY) as *const u8;
            if mapped.is_null() {
                return std::ptr::null();
            }
            *mappings.iter_mut().find(|(id, _)| *id == 0).unwrap() = (buffer_binding, mapped);
            mapped
        };
        base.wrapping_add(pointer as usize)
    }

    /// Perform `GL_OES_matrix_palette` skinning on the CPU for vertex indices
    /// `[first, first + count)` and submit the transformed positions.
    ///
    /// Desktop GL 2.1 has no fixed-function palette skinning and Mesa does not
    /// expose `GL_ARB_matrix_palette`/`GL_ARB_vertex_blend`, so we compute eye
    /// coordinates ourselves following the OES_matrix_palette spec:
    ///
    /// ```text
    ///   eye = sum_i  w_i * (palette[index_i] * object)
    /// ```
    ///
    /// The blended positions are uploaded as a temporary `GL_FLOAT` vertex
    /// array and drawn with an identity MODELVIEW (the palette matrices are
    /// expected to already include the model-view transform, as set via
    /// glLoadPaletteFromModelViewMatrixOES / glLoadMatrix in palette mode).
    /// Returns `false` if skinning could not be performed (caller should fall
    /// back to a normal draw).
    unsafe fn skin_vertices(&mut self, first: GLint, count: GLsizei) -> Option<Vec<GLfloat>> {
        if first < 0 || count <= 0 {
            return None;
        }
        let first = first as usize;
        let count = count as usize;
        let vertex_count = first + count;

        // Gather the bound vertex (position) array via desktop GL queries.
        let mut vertex_enabled: GLboolean = 0;
        gl21::GetBooleanv(gl21::VERTEX_ARRAY, &mut vertex_enabled);
        if vertex_enabled != gl21::TRUE {
            return None;
        }
        let mut vertex_size: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_SIZE, &mut vertex_size);
        let mut vertex_type: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_TYPE, &mut vertex_type);
        let mut vertex_stride: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_STRIDE, &mut vertex_stride);
        let mut vertex_buffer_binding: GLint = 0;
        gl21::GetIntegerv(
            gl21::VERTEX_ARRAY_BUFFER_BINDING,
            &mut vertex_buffer_binding,
        );
        let mut vertex_pointer: *mut GLvoid = std::ptr::null_mut();
        #[allow(clippy::unnecessary_mut_passed)]
        gl21::GetPointerv(gl21::VERTEX_ARRAY_POINTER, &mut vertex_pointer);
        // Mapping the source buffers below rebinds GL_ARRAY_BUFFER; the
        // guest's binding must be intact again when we return.
        let mut old_array_buffer: GLint = 0;
        gl21::GetIntegerv(gl21::ARRAY_BUFFER_BINDING, &mut old_array_buffer);

        let vertex_size = vertex_size.clamp(2, 4) as usize;
        let weight = &self.state.palette_weight_state;
        let index = &self.state.palette_index_state;
        let weight_size = weight.size.clamp(1, MATRIX_PALETTE_MAX_UNITS as GLint) as usize;
        let index_size = index.size.clamp(1, MATRIX_PALETTE_MAX_UNITS as GLint) as usize;
        let units = weight_size.min(index_size);
        if units == 0 {
            return None;
        }

        let mut mappings = [(0, std::ptr::null()); 3];
        let [vertex_base, weight_base, index_base] = [
            (vertex_pointer.cast_const(), vertex_buffer_binding as GLuint),
            (weight.pointer, weight.buffer_binding),
            (index.pointer, index.buffer_binding),
        ]
        .map(|(pointer, buffer)| Self::resolve_array_base(pointer, buffer, &mut mappings));
        let unmap_buffers = || {
            for (buffer, _) in mappings.into_iter().filter(|(buffer, _)| *buffer != 0) {
                gl21::BindBuffer(gl21::ARRAY_BUFFER, buffer);
                gl21::UnmapBuffer(gl21::ARRAY_BUFFER);
            }
            gl21::BindBuffer(gl21::ARRAY_BUFFER, old_array_buffer as GLuint);
        };
        if vertex_base.is_null() || weight_base.is_null() || index_base.is_null() {
            unmap_buffers();
            return None;
        }

        let palette_count = self.state.palette_matrices.len();
        let mut out: Vec<GLfloat> = vec![0.0; vertex_count * vertex_size];

        for v in first..vertex_count {
            let mut object = [0.0f32, 0.0, 0.0, 1.0];
            Self::read_array_element_f32(
                vertex_base,
                v,
                vertex_size,
                vertex_type as GLenum,
                weight_stride_or(vertex_stride),
                &mut object,
            );

            let mut weights = [0.0f32; 4];
            Self::read_array_element_f32(
                weight_base,
                v,
                weight_size,
                weight.type_,
                weight.stride as usize,
                &mut weights,
            );
            let mut indices = [0.0f32; 4];
            Self::read_array_element_f32(
                index_base,
                v,
                index_size,
                index.type_,
                index.stride as usize,
                &mut indices,
            );

            let mut blended = [0.0f32; 4];
            let mut weight_sum = 0.0f32;
            for u in 0..units {
                let w = weights[u];
                if w == 0.0 {
                    continue;
                }
                weight_sum += w;
                let mat_index = (indices[u] as i64).clamp(0, (palette_count as i64) - 1) as usize;
                let transformed = mat4_transform(&self.state.palette_matrices[mat_index], object);
                for c in 0..4 {
                    blended[c] += w * transformed[c];
                }
            }
            // If the guest supplied no usable weights, fall back to the
            // untransformed position so the vertex is still placed sensibly.
            if weight_sum == 0.0 {
                blended = object;
            }

            for c in 0..vertex_size {
                out[v * vertex_size + c] = blended[c];
            }
        }

        unmap_buffers();

        Some(out)
    }

    /// Scan an index buffer to find the `[min, max]` vertex range referenced,
    /// returning `(first, count)` so the caller can skin exactly that range.
    /// Mirrors the range scan already used for array translation.
    unsafe fn indexed_draw_vertex_range(
        &mut self,
        count: GLsizei,
        type_: GLenum,
        indices: *const GLvoid,
    ) -> Option<(GLint, GLsizei)> {
        if count <= 0 {
            return None;
        }
        let mut index_buffer_binding = 0;
        gl21::GetIntegerv(
            gl21::ELEMENT_ARRAY_BUFFER_BINDING,
            &mut index_buffer_binding,
        );
        let base = if index_buffer_binding != 0 {
            let mapped = gl21::MapBuffer(gl21::ELEMENT_ARRAY_BUFFER, gl21::READ_ONLY);
            if mapped.is_null() {
                return None;
            }
            mapped.add(indices as usize)
        } else {
            indices
        };

        let mut first = usize::MAX;
        let mut last = usize::MIN;
        match type_ {
            gl21::UNSIGNED_BYTE => {
                let p: *const GLubyte = base.cast();
                for i in 0..(count as usize) {
                    let idx = p.add(i).read_unaligned() as usize;
                    first = first.min(idx);
                    last = last.max(idx);
                }
            }
            gl21::UNSIGNED_SHORT => {
                let p: *const GLushort = base.cast();
                for i in 0..(count as usize) {
                    let idx = p.add(i).read_unaligned() as usize;
                    first = first.min(idx);
                    last = last.max(idx);
                }
            }
            _ => {
                if index_buffer_binding != 0 {
                    gl21::UnmapBuffer(gl21::ELEMENT_ARRAY_BUFFER);
                }
                return None;
            }
        }
        if index_buffer_binding != 0 {
            gl21::UnmapBuffer(gl21::ELEMENT_ARRAY_BUFFER);
        }
        if first == usize::MAX {
            return None;
        }
        Some((first as GLint, (last + 1 - first) as GLsizei))
    }

    /// Temporarily install the CPU-skinned positions as the active vertex
    /// array, reset the MODELVIEW to identity (the palette matrices already
    /// carry the model-view transform per the OES spec), run `body`, then
    /// restore the previous vertex pointer and MODELVIEW matrix.
    unsafe fn with_skinned_vertex_array(
        &mut self,
        skinned: &[GLfloat],
        vertex_size: usize,
        body: impl FnOnce(),
    ) {
        // Back up the vertex array pointer/format so we can restore it.
        let mut old_size: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_SIZE, &mut old_size);
        let mut old_type: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_TYPE, &mut old_type);
        let mut old_stride: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_STRIDE, &mut old_stride);
        let mut old_buffer: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_BUFFER_BINDING, &mut old_buffer);
        let mut old_pointer: *mut GLvoid = std::ptr::null_mut();
        #[allow(clippy::unnecessary_mut_passed)]
        gl21::GetPointerv(gl21::VERTEX_ARRAY_POINTER, &mut old_pointer);
        // ... and the guest's GL_ARRAY_BUFFER binding, which is independent
        // of the vertex array's buffer and must survive this detour too.
        let mut old_array_buffer: GLint = 0;
        gl21::GetIntegerv(gl21::ARRAY_BUFFER_BINDING, &mut old_array_buffer);

        // Skinned positions are client-side floats: unbind any array buffer.
        gl21::BindBuffer(gl21::ARRAY_BUFFER, 0);
        gl21::VertexPointer(
            vertex_size as GLint,
            gl21::FLOAT,
            0,
            skinned.as_ptr().cast(),
        );

        // Palette matrices already include the model-view transform, so draw
        // with an identity MODELVIEW. Save & restore the real one.
        let mut old_matrix_mode: GLint = 0;
        gl21::GetIntegerv(gl21::MATRIX_MODE, &mut old_matrix_mode);
        gl21::MatrixMode(gl21::MODELVIEW);
        let mut modelview = [0.0; 16];
        gl21::GetFloatv(gl21::MODELVIEW_MATRIX, modelview.as_mut_ptr());
        gl21::LoadIdentity();

        body();

        gl21::LoadMatrixf(modelview.as_ptr());
        gl21::MatrixMode(old_matrix_mode as GLenum);

        // Restore the previous vertex array binding/pointer.
        gl21::BindBuffer(gl21::ARRAY_BUFFER, old_buffer as GLuint);
        gl21::VertexPointer(
            old_size,
            old_type as GLenum,
            old_stride,
            old_pointer.cast_const(),
        );
        gl21::BindBuffer(gl21::ARRAY_BUFFER, old_array_buffer as GLuint);
    }

    unsafe fn draw_arrays_skinned(
        &mut self,
        mode: GLenum,
        first: GLint,
        count: GLsizei,
        skinned: &[GLfloat],
    ) {
        let mut vertex_size: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_SIZE, &mut vertex_size);
        let vertex_size = vertex_size.clamp(2, 4) as usize;
        self.with_skinned_vertex_array(skinned, vertex_size, || {
            gl21::DrawArrays(mode, first, count);
        });
    }

    unsafe fn draw_elements_skinned(
        &mut self,
        mode: GLenum,
        count: GLsizei,
        type_: GLenum,
        indices: *const GLvoid,
        skinned: &[GLfloat],
    ) {
        let mut vertex_size: GLint = 0;
        gl21::GetIntegerv(gl21::VERTEX_ARRAY_SIZE, &mut vertex_size);
        let vertex_size = vertex_size.clamp(2, 4) as usize;
        self.with_skinned_vertex_array(skinned, vertex_size, || {
            gl21::DrawElements(mode, count, type_, indices);
        });
    }
}

/// `glVertexPointer` etc. treat a stride of 0 as tightly packed; this just
/// forwards the value (the readers handle the 0 case per-array).
fn weight_stride_or(stride: GLint) -> usize {
    stride as usize
}

impl GLES for GLES1OnGL2<'_> {
    fn supports_matrix_palette(&self) -> bool {
        true
    }

    fn is_gles1_on_gl2(&self) -> bool {
        true
    }

    fn supports_separate_framebuffer_bindings(&self) -> bool {
        gl21::BlitFramebufferEXT::is_loaded()
    }

    unsafe fn driver_description(&self) -> String {
        let version = CStr::from_ptr(gl21::GetString(gl21::VERSION) as *const _);
        let vendor = CStr::from_ptr(gl21::GetString(gl21::VENDOR) as *const _);
        let renderer = CStr::from_ptr(gl21::GetString(gl21::RENDERER) as *const _);
        // OpenGL's version string is just a number, so let's contextualize it.
        format!(
            "OpenGL {} / {} / {}",
            version.to_string_lossy(),
            vendor.to_string_lossy(),
            renderer.to_string_lossy()
        )
    }
    // Generic state manipulation
    unsafe fn GetError(&mut self) -> GLenum {
        self.state
            .compressed_texture_error
            .take()
            .unwrap_or_else(|| gl21::GetError())
    }
    unsafe fn Enable(&mut self, cap: GLenum) {
        if ARRAYS.iter().any(|&ArrayInfo { name, .. }| name == cap) {
            log_dbg!("Tolerating glEnable({:#x}) of client state", cap);
        } else if cap == gles11::MATRIX_PALETTE_OES {
            self.state.matrix_palette_enabled = true;
            return;
        } else if cap == gl21::PERSPECTIVE_CORRECTION_HINT
            || cap == gl21::SMOOTH
            || cap == gl21::FLAT
            || cap == gl21::BLEND_EQUATION
            || cap == gl21::TEXTURE
        {
            log_dbg!("Tolerating glEnable({:#x})", cap);
            return;
        } else if !CAPABILITIES.contains(&cap) {
            // Per the GLES 1.1 spec, invalid caps set GL_INVALID_ENUM but
            // must not crash. Apple's driver silently ignores unknown caps,
            // and at least Farm Frenzy passes GL_FLAT (0x1D00) here.
            log!(
                "Warning: Tolerating glEnable({:#x}) of unrecognized capability",
                cap
            );
            return;
        }
        gl21::Enable(cap);
    }
    unsafe fn IsEnabled(&mut self, cap: GLenum) -> GLboolean {
        if cap == gles11::MATRIX_PALETTE_OES {
            return if self.state.matrix_palette_enabled {
                gl21::TRUE
            } else {
                gl21::FALSE
            };
        }
        if cap == gles11::MATRIX_INDEX_ARRAY_OES {
            return if self.state.palette_index_state.enabled {
                gl21::TRUE
            } else {
                gl21::FALSE
            };
        }
        if cap == gles11::WEIGHT_ARRAY_OES {
            return if self.state.palette_weight_state.enabled {
                gl21::TRUE
            } else {
                gl21::FALSE
            };
        }
        if !(CAPABILITIES.contains(&cap)
            || ARRAYS.iter().any(|&ArrayInfo { name, .. }| name == cap))
        {
            log!(
                "Warning: glIsEnabled({:#x}) of unrecognized capability, returning false",
                cap
            );
            return gl21::FALSE;
        }
        gl21::IsEnabled(cap)
    }
    unsafe fn Disable(&mut self, cap: GLenum) {
        if cap == gles11::MATRIX_PALETTE_OES {
            self.state.matrix_palette_enabled = false;
            return;
        } else if CAPABILITIES.contains(&cap) {
            log_dbg!("glDisable{:#x}", cap);
        } else if ARRAYS.iter().any(|&ArrayInfo { name, .. }| name == cap) {
            log_dbg!("Tolerating glDisable({:#x}) of client state", cap);
        } else if UNSUPPORTED_CAPABILITIES.contains(&cap) {
            log_dbg!("Tolerating glDisable({:#x}) of unsupported capability", cap);
        } else if GET_PARAMS.contains(cap) || UNSUPPORTED_GET_PARAMS.contains(cap) {
            log_dbg!("Tolerating glDisable({:#x}) of parameter", cap);
        } else {
            static UNKNOWN_DISABLES: OnceLock<Mutex<HashSet<GLenum>>> = OnceLock::new();
            let first = UNKNOWN_DISABLES
                .get_or_init(|| std::sync::Mutex::new(HashSet::new()))
                .lock()
                .map(|mut seen| seen.insert(cap))
                .unwrap_or(true);
            if first {
                log!(
                    "Warning: Tolerating glDisable({:#x}) of unrecognized capability [first occurrence only]",
                    cap
                );
            }
            return;
        }
        gl21::Disable(cap);
    }
    unsafe fn ClientActiveTexture(&mut self, texture: GLenum) {
        gl21::ClientActiveTexture(texture);
    }
    unsafe fn EnableClientState(&mut self, array: GLenum) {
        if array == gles11::MATRIX_INDEX_ARRAY_OES {
            self.state.palette_index_state.enabled = true;
            return;
        }
        if array == gles11::WEIGHT_ARRAY_OES {
            self.state.palette_weight_state.enabled = true;
            return;
        }
        if CAPABILITIES.contains(&array) {
            log_dbg!(
                "Tolerating glEnableClientState({:#x}) of a capability",
                array
            );
        } else {
            assert!(ARRAYS.iter().any(|&ArrayInfo { name, .. }| name == array));
        }
        gl21::EnableClientState(array);
    }
    unsafe fn DisableClientState(&mut self, array: GLenum) {
        if array == gles11::MATRIX_INDEX_ARRAY_OES {
            self.state.palette_index_state.enabled = false;
            return;
        }
        if array == gles11::WEIGHT_ARRAY_OES {
            self.state.palette_weight_state.enabled = false;
            return;
        }
        if CAPABILITIES.contains(&array) {
            log_dbg!(
                "Tolerating glDisableClientState({:#x}) of a capability",
                array
            );
        } else {
            assert!(ARRAYS.iter().any(|&ArrayInfo { name, .. }| name == array));
        }
        gl21::DisableClientState(array);
    }
    unsafe fn GetBooleanv(&mut self, pname: GLenum, params: *mut GLboolean) {
        let (type_, count) = GET_PARAMS.get_type_info(pname);
        let count = usize::from(count.max(1));
        match type_ {
            ParamType::Boolean => {
                gl21::GetBooleanv(pname, params);
            }
            ParamType::Int => {
                // Per the GLES 1.1 spec, any non-zero integer maps to TRUE.
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count];
                gl21::GetIntegerv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = if v != 0 { gl21::TRUE } else { gl21::FALSE };
                }
            }
            ParamType::Float | ParamType::FloatSpecial => {
                // Any non-zero float maps to TRUE.
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count];
                gl21::GetFloatv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = if v != 0.0 { gl21::TRUE } else { gl21::FALSE };
                }
            }
            _ => gl21::GetBooleanv(pname, params),
        }
    }
    unsafe fn GetFloatv(&mut self, pname: GLenum, params: *mut GLfloat) {
        let (type_, count) = GET_PARAMS.get_type_info(pname);
        let count = usize::from(count.max(1));
        match type_ {
            ParamType::Float | ParamType::FloatSpecial => {
                gl21::GetFloatv(pname, params);
            }
            ParamType::Int => {
                // Integer state is widened to float verbatim.
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count];
                gl21::GetIntegerv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = v as GLfloat;
                }
            }
            ParamType::Boolean => {
                let mut tmp = [0u8; 16];
                let slice = &mut tmp[..count];
                gl21::GetBooleanv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = if v != 0 { 1.0 } else { 0.0 };
                }
            }
            _ => gl21::GetFloatv(pname, params),
        }
    }
    /// OpenGL ES 1.1 `glGetFixedv`. Desktop GL 2.1 does not have this entry
    /// point, so we route the query to `GetFloatv` / `GetIntegerv` /
    /// `GetBooleanv` based on the underlying parameter type and then convert
    /// each component to the 16.16 fixed-point representation the guest
    /// expects.
    unsafe fn GetFixedv(&mut self, pname: GLenum, params: *mut GLfixed) {
        let (type_, count) = GET_PARAMS.get_type_info(pname);
        let count = usize::from(count.max(1));
        match type_ {
            ParamType::Float | ParamType::FloatSpecial => {
                // OpenGL specifies float-to-fixed conversion as multiplication
                // by 2^16; see the GLES 1.1 spec, "Data Conversions".
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count];
                gl21::GetFloatv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = float_to_fixed(v);
                }
            }
            ParamType::Boolean => {
                // GL_TRUE / GL_FALSE map to 1 / 0 (no 16.16 scaling).
                let mut tmp = [0u8; 16];
                let slice = &mut tmp[..count];
                gl21::GetBooleanv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = if v != 0 { 1 } else { 0 };
                }
            }
            _ => {
                // Integer parameters are copied through verbatim: the GLES 1.1
                // spec says fixed-point queries against integer state must
                // not scale.
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count];
                gl21::GetIntegerv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = v as GLfixed;
                }
            }
        }
    }
    /// OpenGL ES 1.1 `glGetIntegerv`. Desktop GL implements this entry point,
    /// but only routes integer-typed state through it natively. For
    /// floating-point or boolean state, the GLES 1.1 spec (section 6.1.2,
    /// "Data Conversions") requires that the value be converted to an integer
    /// before being returned. Without explicit conversion, calling the host
    /// `glGetIntegerv` against e.g. a clamp-range float state can return
    /// undefined or always-zero values (and historically this code asserted,
    /// crashing the emulator). We mirror the conversion fan-out used by
    /// `GetFixedv` above: query the underlying state at its native type and
    /// convert each component per the spec.
    unsafe fn GetIntegerv(&mut self, pname: GLenum, params: *mut GLint) {
        // GL_OES_matrix_palette queries: the host desktop driver does not
        // expose GL_ARB_matrix_palette / GL_ARB_vertex_blend (Mesa never
        // implemented them), so answer these from our emulated state instead
        // of forwarding to gl21::GetIntegerv (which would set GL_INVALID_ENUM
        // and leave *params untouched).
        match pname {
            gles11::MAX_PALETTE_MATRICES_OES => {
                *params = self.state.palette_matrices.len() as GLint;
                return;
            }
            gles11::MAX_VERTEX_UNITS_OES => {
                *params = MATRIX_PALETTE_MAX_UNITS as GLint;
                return;
            }
            gles11::CURRENT_PALETTE_MATRIX_OES => {
                *params = self.state.current_palette_matrix as GLint;
                return;
            }
            gles11::MATRIX_INDEX_ARRAY_SIZE_OES => {
                *params = self.state.palette_index_state.size;
                return;
            }
            gles11::MATRIX_INDEX_ARRAY_TYPE_OES => {
                *params = self.state.palette_index_state.type_ as GLint;
                return;
            }
            gles11::MATRIX_INDEX_ARRAY_STRIDE_OES => {
                *params = self.state.palette_index_state.stride;
                return;
            }
            gles11::WEIGHT_ARRAY_SIZE_OES => {
                *params = self.state.palette_weight_state.size;
                return;
            }
            gles11::WEIGHT_ARRAY_TYPE_OES => {
                *params = self.state.palette_weight_state.type_ as GLint;
                return;
            }
            gles11::WEIGHT_ARRAY_STRIDE_OES => {
                *params = self.state.palette_weight_state.stride;
                return;
            }
            _ => {}
        }
        let (type_, count) = GET_PARAMS.get_type_info(pname);
        let count = usize::from(count.max(1));
        match type_ {
            ParamType::Int => {
                gl21::GetIntegerv(pname, params);
            }
            ParamType::Boolean => {
                // GL_TRUE / GL_FALSE map to 1 / 0.
                let mut tmp = [0u8; 16];
                let slice = &mut tmp[..count];
                gl21::GetBooleanv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = if v != 0 { 1 } else { 0 };
                }
            }
            ParamType::Float => {
                // Round to the nearest integer, clamped to the GLint range.
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count];
                gl21::GetFloatv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    let rounded = (v as f64).round();
                    let clamped = rounded.clamp(GLint::MIN as f64, GLint::MAX as f64);
                    *params.add(i) = clamped as GLint;
                }
            }
            ParamType::FloatSpecial => {
                // Normalized floating-point components (colors, clear values,
                // etc.) are scaled to the full GLint range per the GLES 1.1
                // spec table 6.1. We approximate the spec formula
                // c_i = round((2^32 - 1) * c_f - 1) / 2 by scaling by
                // GLint::MAX, which is well within float precision and
                // matches what real iPhone OS drivers return in practice.
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count];
                gl21::GetFloatv(pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    let scaled = (v as f64) * (GLint::MAX as f64);
                    let clamped = scaled.clamp(GLint::MIN as f64, GLint::MAX as f64);
                    *params.add(i) = clamped.round() as GLint;
                }
            }
            _ => {
                // Fallback for unknown/future param types: pass through to
                // the host driver and hope for the best, rather than
                // crashing the whole emulator.
                gl21::GetIntegerv(pname, params);
            }
        }
    }
    unsafe fn GetTexEnviv(&mut self, target: GLenum, pname: GLenum, params: *mut GLint) {
        let (type_, _count) = TEX_ENV_PARAMS.get_type_info(pname);
        assert!(type_ == ParamType::Int);
        assert_eq!(target, gl21::TEXTURE_ENV);
        gl21::GetTexEnviv(target, pname, params);
    }
    unsafe fn GetTexEnvfv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfloat) {
        let (type_, _count) = TEX_ENV_PARAMS.get_type_info(pname);
        assert!(type_ == ParamType::Float);
        assert_eq!(target, gl21::TEXTURE_ENV);
        gl21::GetTexEnvfv(target, pname, params);
    }
    unsafe fn GetTexEnvxv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfixed) {
        let (type_, count) = TEX_ENV_PARAMS.get_type_info(pname);
        assert_eq!(target, gl21::TEXTURE_ENV);
        // Desktop GL 2.1 doesn't have an `x`-typed `glGetTexEnv` entry point
        // (fixed-point is ES-only), so query through the float/int path and
        // convert per the ES 1.1 conversion rules.
        match type_ {
            ParamType::Float | ParamType::FloatSpecial => {
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetTexEnvfv(target, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = float_to_fixed(v);
                }
            }
            ParamType::Boolean => {
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetTexEnviv(target, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = if v != 0 { 1 } else { 0 };
                }
            }
            _ => {
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetTexEnviv(target, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = v as GLfixed;
                }
            }
        }
    }
    unsafe fn GetTexParameteriv(&mut self, target: GLenum, pname: GLenum, params: *mut GLint) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.assert_known_param(pname);
        gl21::GetTexParameteriv(target, pname, params);
    }
    unsafe fn GetTexParameterfv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfloat) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.assert_known_param(pname);
        gl21::GetTexParameterfv(target, pname, params);
    }
    unsafe fn GetTexParameterxv(&mut self, target: GLenum, pname: GLenum, params: *mut GLfixed) {
        assert!(target == gl21::TEXTURE_2D);
        let (type_, count) = TEX_PARAMS.get_type_info(pname);
        match type_ {
            ParamType::Float | ParamType::FloatSpecial => {
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetTexParameterfv(target, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = float_to_fixed(v);
                }
            }
            _ => {
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetTexParameteriv(target, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = v as GLfixed;
                }
            }
        }
    }
    unsafe fn GetClipPlanef(&mut self, plane: GLenum, equation: *mut GLfloat) {
        // Desktop GL 2.1 only has the double-precision entry point.
        let mut tmp = [0f64; 4];
        gl21::GetClipPlane(plane, tmp.as_mut_ptr());
        for (i, &v) in tmp.iter().enumerate() {
            *equation.add(i) = v as GLfloat;
        }
    }
    unsafe fn GetClipPlanex(&mut self, plane: GLenum, equation: *mut GLfixed) {
        let mut tmp = [0f64; 4];
        gl21::GetClipPlane(plane, tmp.as_mut_ptr());
        for (i, &v) in tmp.iter().enumerate() {
            *equation.add(i) = float_to_fixed(v as GLfloat);
        }
    }
    unsafe fn GetLightfv(&mut self, light: GLenum, pname: GLenum, params: *mut GLfloat) {
        LIGHT_PARAMS.assert_known_param(pname);
        gl21::GetLightfv(light, pname, params)
    }
    unsafe fn GetLightxv(&mut self, light: GLenum, pname: GLenum, params: *mut GLfixed) {
        let (type_, count) = LIGHT_PARAMS.get_type_info(pname);
        match type_ {
            ParamType::Float | ParamType::FloatSpecial => {
                let mut tmp = [0f32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetLightfv(light, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = float_to_fixed(v);
                }
            }
            _ => {
                let mut tmp = [0i32; 16];
                let slice = &mut tmp[..count as usize];
                gl21::GetLightiv(light, pname, slice.as_mut_ptr());
                for (i, &v) in slice.iter().enumerate() {
                    *params.add(i) = v as GLfixed;
                }
            }
        }
    }
    unsafe fn GetMaterialfv(&mut self, face: GLenum, pname: GLenum, params: *mut GLfloat) {
        assert!(face == gl21::FRONT || face == gl21::BACK);
        MATERIAL_PARAMS.assert_known_param(pname);
        gl21::GetMaterialfv(face, pname, params)
    }
    unsafe fn GetMaterialxv(&mut self, face: GLenum, pname: GLenum, params: *mut GLfixed) {
        assert!(face == gl21::FRONT || face == gl21::BACK);
        let (_type, count) = MATERIAL_PARAMS.get_type_info(pname);
        let mut tmp = [0f32; 16];
        let slice = &mut tmp[..count as usize];
        gl21::GetMaterialfv(face, pname, slice.as_mut_ptr());
        for (i, &v) in slice.iter().enumerate() {
            *params.add(i) = float_to_fixed(v);
        }
    }
    unsafe fn GetPointerv(&mut self, pname: GLenum, params: *mut *const GLvoid) {
        assert!(ARRAYS
            .iter()
            .any(|&ArrayInfo { pointer, .. }| pname == pointer));
        // The second argument to glGetPointerv must be a mutable pointer,
        // but gl_generator generates the wrong signature by mistake, see
        // https://github.com/brendanzab/gl-rs/issues/541
        gl21::GetPointerv(pname, params as *mut _ as *const _);
    }
    unsafe fn Hint(&mut self, target: GLenum, mode: GLenum) {
        assert!([
            gl21::FOG_HINT,
            gl21::GENERATE_MIPMAP_HINT,
            gl21::LINE_SMOOTH_HINT,
            gl21::PERSPECTIVE_CORRECTION_HINT,
            gl21::POINT_SMOOTH_HINT
        ]
        .contains(&target));
        if mode == 0x0 {
            log_dbg!("Tolerating glHint({:#x}, {:#x})", target, mode);
        } else {
            assert!(
                [gl21::FASTEST, gl21::NICEST, gl21::DONT_CARE].contains(&mode),
                "Unexpected mode in glHint({target:#x}, {mode:#x})"
            );
        }
        gl21::Hint(target, mode);
    }
    unsafe fn Finish(&mut self) {
        gl21::Finish();
    }
    unsafe fn Flush(&mut self) {
        gl21::Flush();
    }
    unsafe fn GetString(&mut self, name: GLenum) -> *const GLubyte {
        gl21::GetString(name)
    }

    // Other state manipulation
    unsafe fn AlphaFunc(&mut self, func: GLenum, ref_: GLclampf) {
        assert!([
            gl21::NEVER,
            gl21::LESS,
            gl21::EQUAL,
            gl21::LEQUAL,
            gl21::GREATER,
            gl21::NOTEQUAL,
            gl21::GEQUAL,
            gl21::ALWAYS
        ]
        .contains(&func));
        gl21::AlphaFunc(func, ref_)
    }
    unsafe fn AlphaFuncx(&mut self, func: GLenum, ref_: GLclampx) {
        self.AlphaFunc(func, fixed_to_float(ref_))
    }
    unsafe fn BlendFunc(&mut self, sfactor: GLenum, dfactor: GLenum) {
        let common_factors = [
            gl21::ZERO,
            gl21::ONE,
            gl21::SRC_ALPHA,
            gl21::ONE_MINUS_SRC_ALPHA,
            gl21::DST_ALPHA,
            gl21::ONE_MINUS_DST_ALPHA,
        ];
        let sfactors = [
            gl21::DST_COLOR,
            gl21::ONE_MINUS_DST_COLOR,
            gl21::SRC_ALPHA_SATURATE,
        ];
        let dfactors = [gl21::SRC_COLOR, gl21::ONE_MINUS_SRC_COLOR];
        assert!(
            common_factors.contains(&sfactor)
                || sfactors.contains(&sfactor)
                || dfactors.contains(&sfactor)
        );
        assert!(
            common_factors.contains(&dfactor)
                || sfactors.contains(&dfactor)
                || dfactors.contains(&dfactor)
        );
        if sfactors.contains(&dfactor) {
            log_dbg!("Tolerating sfactor {:#x} in dfactor argument", dfactor);
        }
        if dfactors.contains(&sfactor) {
            log_dbg!("Tolerating dfactor {:#x} in sfactor argument", sfactor);
        }
        gl21::BlendFunc(sfactor, dfactor);
    }
    unsafe fn BlendEquationOES(&mut self, mode: GLenum) {
        let functions = [
            gl21::FUNC_ADD,
            gl21::FUNC_SUBTRACT,
            gl21::FUNC_REVERSE_SUBTRACT,
        ];
        assert!(functions.contains(&mode));
        gl21::BlendEquation(mode);
    }
    unsafe fn ColorMask(
        &mut self,
        red: GLboolean,
        green: GLboolean,
        blue: GLboolean,
        alpha: GLboolean,
    ) {
        gl21::ColorMask(red, green, blue, alpha)
    }
    unsafe fn ClipPlanef(&mut self, plane: GLenum, equation: *const GLfloat) {
        let mut max_planes = 0;
        gl21::GetIntegerv(gl21::MAX_CLIP_PLANES, &mut max_planes);
        assert!(gl21::CLIP_PLANE0 <= plane && plane < (gl21::CLIP_PLANE0 + max_planes as u32));

        let mut equation_double: [GLdouble; 4] = [0.0; 4];
        #[allow(clippy::needless_range_loop)]
        for i in 0..4 {
            equation_double[i] = *equation.wrapping_add(i) as GLdouble;
        }
        gl21::ClipPlane(plane, &equation_double as _)
    }
    unsafe fn ClipPlanex(&mut self, plane: GLenum, equation: *const GLfixed) {
        let mut max_planes = 0;
        gl21::GetIntegerv(gl21::MAX_CLIP_PLANES, &mut max_planes);
        assert!(gl21::CLIP_PLANE0 <= plane && plane < (gl21::CLIP_PLANE0 + max_planes as u32));

        let mut equation_double: [GLdouble; 4] = [0.0; 4];
        #[allow(clippy::needless_range_loop)]
        for i in 0..4 {
            equation_double[i] = fixed_to_float(*equation.wrapping_add(i)) as GLdouble;
        }
        gl21::ClipPlane(plane, &equation_double as _)
    }
    unsafe fn CullFace(&mut self, mode: GLenum) {
        if mode == gl21::CCW {
            log_dbg!("Tolerating glCullFace({:#x})", mode);
        } else {
            assert!(
                [gl21::FRONT, gl21::BACK, gl21::FRONT_AND_BACK].contains(&mode),
                "Unexpected glCullFace({mode:#x})"
            );
        }
        gl21::CullFace(mode);
    }
    unsafe fn DepthFunc(&mut self, func: GLenum) {
        assert!([
            gl21::NEVER,
            gl21::LESS,
            gl21::EQUAL,
            gl21::LEQUAL,
            gl21::GREATER,
            gl21::NOTEQUAL,
            gl21::GEQUAL,
            gl21::ALWAYS
        ]
        .contains(&func));
        gl21::DepthFunc(func)
    }
    unsafe fn DepthMask(&mut self, flag: GLboolean) {
        gl21::DepthMask(flag)
    }
    unsafe fn FrontFace(&mut self, mode: GLenum) {
        assert!(mode == gl21::CW || mode == gl21::CCW);
        gl21::FrontFace(mode);
    }
    unsafe fn DepthRangef(&mut self, near: GLclampf, far: GLclampf) {
        gl21::DepthRange(near.into(), far.into())
    }
    unsafe fn DepthRangex(&mut self, near: GLclampx, far: GLclampx) {
        gl21::DepthRange(fixed_to_float(near).into(), fixed_to_float(far).into())
    }
    unsafe fn PolygonOffset(&mut self, factor: GLfloat, units: GLfloat) {
        gl21::PolygonOffset(factor, units)
    }
    unsafe fn PolygonOffsetx(&mut self, factor: GLfixed, units: GLfixed) {
        gl21::PolygonOffset(fixed_to_float(factor), fixed_to_float(units))
    }
    unsafe fn SampleCoverage(&mut self, value: GLclampf, invert: GLboolean) {
        gl21::SampleCoverage(value, invert)
    }
    unsafe fn SampleCoveragex(&mut self, value: GLclampx, invert: GLboolean) {
        gl21::SampleCoverage(fixed_to_float(value), invert)
    }
    unsafe fn ShadeModel(&mut self, mode: GLenum) {
        assert!(mode == gl21::FLAT || mode == gl21::SMOOTH);
        gl21::ShadeModel(mode);
    }
    unsafe fn Scissor(&mut self, x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
        gl21::Scissor(x, y, width, height)
    }
    unsafe fn Viewport(&mut self, x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
        gl21::Viewport(x, y, width, height)
    }
    unsafe fn LineWidth(&mut self, val: GLfloat) {
        gl21::LineWidth(val)
    }
    unsafe fn LineWidthx(&mut self, val: GLfixed) {
        gl21::LineWidth(fixed_to_float(val))
    }
    unsafe fn StencilFunc(&mut self, func: GLenum, ref_: GLint, mask: GLuint) {
        assert!([
            gl21::NEVER,
            gl21::LESS,
            gl21::EQUAL,
            gl21::LEQUAL,
            gl21::GREATER,
            gl21::NOTEQUAL,
            gl21::GEQUAL,
            gl21::ALWAYS
        ]
        .contains(&func));
        gl21::StencilFunc(func, ref_, mask);
    }
    unsafe fn StencilOp(&mut self, sfail: GLenum, dpfail: GLenum, dppass: GLenum) {
        for enum_ in [sfail, dpfail, dppass].iter() {
            assert!([
                gl21::KEEP,
                gl21::ZERO,
                gl21::REPLACE,
                gl21::INCR,
                gl21::DECR,
                gl21::INVERT,
            ]
            .contains(enum_));
        }
        gl21::StencilOp(sfail, dpfail, dppass);
    }
    unsafe fn StencilMask(&mut self, mask: GLuint) {
        gl21::StencilMask(mask);
    }
    unsafe fn LogicOp(&mut self, opcode: GLenum) {
        assert!([
            gl21::CLEAR,
            gl21::SET,
            gl21::COPY,
            gl21::COPY_INVERTED,
            gl21::NOOP,
            gl21::INVERT,
            gl21::AND,
            gl21::NAND,
            gl21::OR,
            gl21::NOR,
            gl21::XOR,
            gl21::EQUIV,
            gl21::AND_REVERSE,
            gl21::AND_INVERTED,
            gl21::OR_REVERSE,
            gl21::OR_INVERTED,
        ]
        .contains(&opcode));
        gl21::LogicOp(opcode);
    }

    // Points
    unsafe fn PointSize(&mut self, size: GLfloat) {
        gl21::PointSize(size)
    }
    unsafe fn PointSizex(&mut self, size: GLfixed) {
        gl21::PointSize(fixed_to_float(size))
    }
    unsafe fn PointParameterf(&mut self, pname: GLenum, param: GLfloat) {
        gl21::PointParameterf(pname, param)
    }
    unsafe fn PointParameterx(&mut self, pname: GLenum, param: GLfixed) {
        POINT_PARAMS.setx(
            |param| gl21::PointParameterf(pname, param),
            |_| unreachable!(), // no integer parameters exist
            pname,
            param,
        );
    }
    unsafe fn PointParameterfv(&mut self, pname: GLenum, params: *const GLfloat) {
        gl21::PointParameterfv(pname, params)
    }
    unsafe fn PointParameterxv(&mut self, pname: GLenum, params: *const GLfixed) {
        POINT_PARAMS.setxv(
            |params| gl21::PointParameterfv(pname, params),
            |_| unreachable!(), // no integer parameters exist
            pname,
            params,
        );
    }

    // Lighting and materials
    unsafe fn Fogf(&mut self, pname: GLenum, param: GLfloat) {
        FOG_PARAMS.assert_component_count(pname, 1);
        gl21::Fogf(pname, param);
    }
    unsafe fn Fogx(&mut self, pname: GLenum, param: GLfixed) {
        FOG_PARAMS.setx(
            |param| gl21::Fogf(pname, param),
            |param| gl21::Fogi(pname, param),
            pname,
            param,
        )
    }
    unsafe fn Fogfv(&mut self, pname: GLenum, params: *const GLfloat) {
        FOG_PARAMS.assert_known_param(pname);
        gl21::Fogfv(pname, params);
    }
    unsafe fn Fogxv(&mut self, pname: GLenum, params: *const GLfixed) {
        FOG_PARAMS.setxv(
            |params| gl21::Fogfv(pname, params),
            |params| gl21::Fogiv(pname, params),
            pname,
            params,
        )
    }
    unsafe fn Lightf(&mut self, light: GLenum, pname: GLenum, param: GLfloat) {
        LIGHT_PARAMS.assert_component_count(pname, 1);
        gl21::Lightf(light, pname, param);
    }
    unsafe fn Lightx(&mut self, light: GLenum, pname: GLenum, param: GLfixed) {
        LIGHT_PARAMS.setx(
            |param| gl21::Lightf(light, pname, param),
            |param| gl21::Lighti(light, pname, param),
            pname,
            param,
        )
    }
    unsafe fn Lightfv(&mut self, light: GLenum, pname: GLenum, params: *const GLfloat) {
        LIGHT_PARAMS.assert_known_param(pname);
        gl21::Lightfv(light, pname, params);
    }
    unsafe fn Lightxv(&mut self, light: GLenum, pname: GLenum, params: *const GLfixed) {
        LIGHT_PARAMS.setxv(
            |params| gl21::Lightfv(light, pname, params),
            |params| gl21::Lightiv(light, pname, params),
            pname,
            params,
        )
    }
    unsafe fn LightModelf(&mut self, pname: GLenum, param: GLfloat) {
        LIGHT_MODEL_PARAMS.assert_component_count(pname, 1);
        gl21::LightModelf(pname, param)
    }
    unsafe fn LightModelx(&mut self, pname: GLenum, param: GLfixed) {
        LIGHT_MODEL_PARAMS.setx(
            |param| gl21::LightModelf(pname, param),
            |param| gl21::LightModeli(pname, param),
            pname,
            param,
        )
    }
    unsafe fn LightModelfv(&mut self, pname: GLenum, params: *const GLfloat) {
        LIGHT_MODEL_PARAMS.assert_known_param(pname);
        gl21::LightModelfv(pname, params)
    }
    unsafe fn LightModelxv(&mut self, pname: GLenum, params: *const GLfixed) {
        LIGHT_MODEL_PARAMS.setxv(
            |param| gl21::LightModelfv(pname, param),
            |param| gl21::LightModeliv(pname, param),
            pname,
            params,
        )
    }
    unsafe fn Materialf(&mut self, face: GLenum, pname: GLenum, param: GLfloat) {
        assert!(face == gl21::FRONT_AND_BACK);
        MATERIAL_PARAMS.assert_component_count(pname, 1);
        gl21::Materialf(face, pname, param);
    }
    unsafe fn Materialx(&mut self, face: GLenum, pname: GLenum, param: GLfixed) {
        assert!(face == gl21::FRONT_AND_BACK);
        MATERIAL_PARAMS.setx(
            |param| gl21::Materialf(face, pname, param),
            |_| unreachable!(), // no integer parameters exist
            pname,
            param,
        )
    }
    unsafe fn Materialfv(&mut self, face: GLenum, pname: GLenum, params: *const GLfloat) {
        if face == gl21::FRONT || face == gl21::BACK {
            log!(
                "App is calling glMaterialfv({:#x}, {:#x}, {:?}) with wrong face value, ignoring",
                face,
                pname,
                params
            );
            return;
        }
        assert!(face == gl21::FRONT_AND_BACK);
        MATERIAL_PARAMS.assert_known_param(pname);
        gl21::Materialfv(face, pname, params);
    }
    unsafe fn Materialxv(&mut self, face: GLenum, pname: GLenum, params: *const GLfixed) {
        assert!(face == gl21::FRONT_AND_BACK);
        MATERIAL_PARAMS.setxv(
            |params| gl21::Materialfv(face, pname, params),
            |_| unreachable!(), // no integer parameters exist
            pname,
            params,
        )
    }

    // Buffers
    unsafe fn IsBuffer(&mut self, buffer: GLuint) -> GLboolean {
        gl21::IsBuffer(buffer)
    }
    unsafe fn GenBuffers(&mut self, n: GLsizei, buffers: *mut GLuint) {
        gl21::GenBuffers(n, buffers)
    }
    unsafe fn DeleteBuffers(&mut self, n: GLsizei, buffers: *const GLuint) {
        gl21::DeleteBuffers(n, buffers)
    }
    unsafe fn BindBuffer(&mut self, target: GLenum, buffer: GLuint) {
        assert!(target == gl21::ARRAY_BUFFER || target == gl21::ELEMENT_ARRAY_BUFFER);
        gl21::BindBuffer(target, buffer)
    }
    unsafe fn BufferData(
        &mut self,
        target: GLenum,
        size: GLsizeiptr,
        data: *const GLvoid,
        usage: GLenum,
    ) {
        assert!(target == gl21::ARRAY_BUFFER || target == gl21::ELEMENT_ARRAY_BUFFER);
        gl21::BufferData(target, size, data, usage)
    }

    unsafe fn BufferSubData(
        &mut self,
        target: GLenum,
        offset: GLintptr,
        size: GLsizeiptr,
        data: *const GLvoid,
    ) {
        assert!(target == gl21::ARRAY_BUFFER || target == gl21::ELEMENT_ARRAY_BUFFER);
        gl21::BufferSubData(target, offset, size, data)
    }

    // Non-pointers
    unsafe fn Color4f(&mut self, red: GLfloat, green: GLfloat, blue: GLfloat, alpha: GLfloat) {
        gl21::Color4f(red, green, blue, alpha)
    }
    unsafe fn Color4x(&mut self, red: GLfixed, green: GLfixed, blue: GLfixed, alpha: GLfixed) {
        gl21::Color4f(
            fixed_to_float(red),
            fixed_to_float(green),
            fixed_to_float(blue),
            fixed_to_float(alpha),
        )
    }
    unsafe fn Color4ub(&mut self, red: GLubyte, green: GLubyte, blue: GLubyte, alpha: GLubyte) {
        gl21::Color4ub(red, green, blue, alpha)
    }
    unsafe fn Normal3f(&mut self, nx: GLfloat, ny: GLfloat, nz: GLfloat) {
        gl21::Normal3f(nx, ny, nz)
    }
    unsafe fn Normal3x(&mut self, nx: GLfixed, ny: GLfixed, nz: GLfixed) {
        gl21::Normal3f(fixed_to_float(nx), fixed_to_float(ny), fixed_to_float(nz))
    }

    // Pointers
    unsafe fn ColorPointer(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        assert!(size == 4);
        self.state.array_types[0] = type_;
        if type_ == gles11::FIXED {
            // Translation deferred until draw call
            self.state.pointer_needs_translation[0] = true;
            gl21::ColorPointer(size, gl21::FLOAT, stride, pointer)
        } else {
            assert!(type_ == gl21::UNSIGNED_BYTE || type_ == gl21::FLOAT);
            self.state.pointer_needs_translation[0] = false;
            gl21::ColorPointer(size, type_, stride, pointer)
        }
    }
    unsafe fn NormalPointer(&mut self, type_: GLenum, stride: GLsizei, pointer: *const GLvoid) {
        self.state.array_types[1] = type_;
        if type_ == gles11::FIXED {
            // Translation deferred until draw call
            self.state.pointer_needs_translation[1] = true;
            gl21::NormalPointer(gl21::FLOAT, stride, pointer)
        } else {
            assert!(type_ == gl21::BYTE || type_ == gl21::SHORT || type_ == gl21::FLOAT);
            self.state.pointer_needs_translation[1] = false;
            gl21::NormalPointer(type_, stride, pointer)
        }
    }
    unsafe fn TexCoordPointer(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        assert!(size == 2 || size == 3 || size == 4);
        let mut active_texture: GLenum = 0;
        gl21::GetIntegerv(
            gl21::CLIENT_ACTIVE_TEXTURE,
            &mut active_texture as *mut _ as *mut _,
        );
        // ES 1.1 permits signed-byte coordinates, unlike desktop GL 2.1.
        // Convert them without normalization, just like integer vertices.
        // https://registry.khronos.org/OpenGL-Refpages/es1.1/xhtml/glTexCoordPointer.xml
        // https://registry.khronos.org/OpenGL-Refpages/gl2.1/xhtml/glTexCoordPointer.xml
        if type_ == gles11::FIXED || type_ == gl21::BYTE {
            // Translation deferred until draw call.
            // There is one texture co-ordinates pointer per texture unit.
            self.state
                .texture_translation_types
                .insert(active_texture, type_);
            self.state.pointer_needs_translation[2] = true;
            gl21::TexCoordPointer(size, gl21::FLOAT, stride, pointer)
        } else {
            assert!(type_ == gl21::SHORT || type_ == gl21::FLOAT);
            self.state.texture_translation_types.remove(&active_texture);
            if self.state.texture_translation_types.is_empty() {
                self.state.pointer_needs_translation[2] = false;
            }
            gl21::TexCoordPointer(size, type_, stride, pointer)
        }
    }
    unsafe fn VertexPointer(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        assert!(size == 2 || size == 3 || size == 4);
        self.state.array_types[3] = type_;
        if type_ == gles11::FIXED || type_ == gl21::BYTE {
            // Translation deferred until draw call
            self.state.pointer_needs_translation[3] = true;
            gl21::VertexPointer(size, gl21::FLOAT, stride, pointer)
        } else {
            assert!(type_ == gl21::SHORT || type_ == gl21::FLOAT);
            self.state.pointer_needs_translation[3] = false;
            gl21::VertexPointer(size, type_, stride, pointer)
        }
    }

    unsafe fn MatrixIndexPointerOES(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        // GL_OES_matrix_palette: per-vertex matrix indices for CPU skinning.
        // We capture the array description (and any bound buffer) here and
        // perform the actual blend in draw_with_matrix_palette at draw time.
        let mut buffer_binding: GLint = 0;
        gl21::GetIntegerv(gl21::ARRAY_BUFFER_BINDING, &mut buffer_binding);
        self.state.palette_index_state.size = size;
        self.state.palette_index_state.type_ = type_;
        self.state.palette_index_state.stride = stride;
        self.state.palette_index_state.pointer = pointer;
        self.state.palette_index_state.buffer_binding = buffer_binding as GLuint;
    }
    unsafe fn WeightPointerOES(
        &mut self,
        size: GLint,
        type_: GLenum,
        stride: GLsizei,
        pointer: *const GLvoid,
    ) {
        // GL_OES_matrix_palette: per-vertex blend weights for CPU skinning.
        let mut buffer_binding: GLint = 0;
        gl21::GetIntegerv(gl21::ARRAY_BUFFER_BINDING, &mut buffer_binding);
        self.state.palette_weight_state.size = size;
        self.state.palette_weight_state.type_ = type_;
        self.state.palette_weight_state.stride = stride;
        self.state.palette_weight_state.pointer = pointer;
        self.state.palette_weight_state.buffer_binding = buffer_binding as GLuint;
    }

    // Drawing
    unsafe fn DrawArrays(&mut self, mode: GLenum, first: GLint, count: GLsizei) {
        assert!([
            gl21::POINTS,
            gl21::LINE_STRIP,
            gl21::LINE_LOOP,
            gl21::LINES,
            gl21::TRIANGLE_STRIP,
            gl21::TRIANGLE_FAN,
            gl21::TRIANGLES
        ]
        .contains(&mode));

        // GL_OES_matrix_palette skinning: transform vertices on the CPU and
        // draw with the blended positions if palette skinning is active.
        if self.matrix_palette_active() {
            if let Some(skinned) = self.skin_vertices(first, count) {
                self.draw_arrays_skinned(mode, first, count, &skinned);
                return;
            }
        }

        let translated_arrays_state_backup = self.translate_client_arrays(first, count);

        gl21::DrawArrays(mode, first, count);

        self.restore_client_arrays(translated_arrays_state_backup);
    }
    unsafe fn DrawElements(
        &mut self,
        mode: GLenum,
        count: GLsizei,
        type_: GLenum,
        indices: *const GLvoid,
    ) {
        assert!([
            gl21::POINTS,
            gl21::LINE_STRIP,
            gl21::LINE_LOOP,
            gl21::LINES,
            gl21::TRIANGLE_STRIP,
            gl21::TRIANGLE_FAN,
            gl21::TRIANGLES
        ]
        .contains(&mode));
        assert!(type_ == gl21::UNSIGNED_BYTE || type_ == gl21::UNSIGNED_SHORT);

        // GL_OES_matrix_palette skinning for indexed draws: skin the full
        // range of referenced vertices, then draw with blended positions.
        if self.matrix_palette_active() {
            if let Some((first, vcount)) = self.indexed_draw_vertex_range(count, type_, indices) {
                if let Some(skinned) = self.skin_vertices(first, vcount) {
                    self.draw_elements_skinned(mode, count, type_, indices, &skinned);
                    return;
                }
            }
        }

        let translated_arrays_state_backup = if self
            .state
            .pointer_needs_translation
            .iter()
            .any(|&needs_translation| needs_translation)
        {
            // Scan the index buffer to find the range of data that may need
            // array translation.
            // TODO: Would it be more efficient to turn this into a
            // non-indexed draw-call instead?

            let mut index_buffer_binding = 0;
            gl21::GetIntegerv(
                gl21::ELEMENT_ARRAY_BUFFER_BINDING,
                &mut index_buffer_binding,
            );
            let indices = if index_buffer_binding != 0 {
                let mapped_buffer = gl21::MapBuffer(gl21::ELEMENT_ARRAY_BUFFER, gl21::READ_ONLY);
                assert!(!mapped_buffer.is_null());
                // in this case the indices is actually an offest!
                mapped_buffer.add(indices as usize)
            } else {
                indices
            };

            let mut first = usize::MAX;
            let mut last = usize::MIN;
            assert!(count >= 0);
            match type_ {
                gl21::UNSIGNED_BYTE => {
                    let indices_ptr: *const GLubyte = indices.cast();
                    for i in 0..(count as usize) {
                        let index = indices_ptr.add(i).read_unaligned();
                        first = first.min(index as usize);
                        last = last.max(index as usize);
                    }
                }
                gl21::UNSIGNED_SHORT => {
                    let indices_ptr: *const GLushort = indices.cast();
                    for i in 0..(count as usize) {
                        let index = indices_ptr.add(i).read_unaligned();
                        first = first.min(index as usize);
                        last = last.max(index as usize);
                    }
                }
                _ => unreachable!(),
            }

            let (first, count) = if first == usize::MAX && last == usize::MIN {
                assert!(count == 0);
                (0, 0)
            } else {
                (
                    first.try_into().unwrap(),
                    (last + 1 - first).try_into().unwrap(),
                )
            };

            if index_buffer_binding != 0 {
                gl21::UnmapBuffer(gl21::ELEMENT_ARRAY_BUFFER);
            }

            Some(self.translate_client_arrays(first, count))
        } else {
            None
        };

        gl21::DrawElements(mode, count, type_, indices);

        if let Some(translated_arrays_state_backup) = translated_arrays_state_backup {
            self.restore_client_arrays(translated_arrays_state_backup);
        }
    }

    // Clearing
    unsafe fn Clear(&mut self, mask: GLbitfield) {
        assert!(
            mask & !(gl21::COLOR_BUFFER_BIT | gl21::DEPTH_BUFFER_BIT | gl21::STENCIL_BUFFER_BIT)
                == 0
        );
        gl21::Clear(mask)
    }
    unsafe fn ClearColor(
        &mut self,
        red: GLclampf,
        green: GLclampf,
        blue: GLclampf,
        alpha: GLclampf,
    ) {
        gl21::ClearColor(red, green, blue, alpha)
    }
    unsafe fn ClearColorx(
        &mut self,
        red: GLclampx,
        green: GLclampx,
        blue: GLclampx,
        alpha: GLclampx,
    ) {
        gl21::ClearColor(
            fixed_to_float(red),
            fixed_to_float(green),
            fixed_to_float(blue),
            fixed_to_float(alpha),
        )
    }
    unsafe fn ClearDepthf(&mut self, depth: GLclampf) {
        gl21::ClearDepth(depth.into())
    }
    unsafe fn ClearDepthx(&mut self, depth: GLclampx) {
        self.ClearDepthf(fixed_to_float(depth))
    }
    unsafe fn ClearStencil(&mut self, s: GLint) {
        gl21::ClearStencil(s)
    }

    // Textures
    unsafe fn PixelStorei(&mut self, pname: GLenum, param: GLint) {
        assert!(pname == gl21::PACK_ALIGNMENT || pname == gl21::UNPACK_ALIGNMENT);
        assert!(param == 1 || param == 2 || param == 4 || param == 8);
        gl21::PixelStorei(pname, param)
    }
    unsafe fn ReadPixels(
        &mut self,
        x: GLint,
        y: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        type_: GLenum,
        pixels: *mut GLvoid,
    ) {
        gl21::ReadPixels(x, y, width, height, format, type_, pixels)
    }
    unsafe fn GenTextures(&mut self, n: GLsizei, textures: *mut GLuint) {
        gl21::GenTextures(n, textures)
    }
    unsafe fn DeleteTextures(&mut self, n: GLsizei, textures: *const GLuint) {
        gl21::DeleteTextures(n, textures)
    }
    unsafe fn ActiveTexture(&mut self, texture: GLenum) {
        gl21::ActiveTexture(texture)
    }
    unsafe fn IsTexture(&mut self, texture: GLuint) -> GLboolean {
        gl21::IsTexture(texture)
    }
    unsafe fn BindTexture(&mut self, target: GLenum, texture: GLuint) {
        assert!(target == gl21::TEXTURE_2D);
        gl21::BindTexture(target, texture)
    }
    unsafe fn TexParameteri(&mut self, target: GLenum, pname: GLenum, param: GLint) {
        assert!(target == gl21::TEXTURE_2D);
        if UNSUPPORTED_TEX_PARAMS.contains(pname) {
            log_dbg!(
                "Tolerating TexParameteri({:#x}, {:#x}) of parameter",
                target,
                pname
            );
        } else {
            TEX_PARAMS.assert_known_param(pname);
        }
        gl21::TexParameteri(target, pname, param);
    }
    unsafe fn TexParameterf(&mut self, target: GLenum, pname: GLenum, param: GLfloat) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.assert_known_param(pname);
        gl21::TexParameterf(target, pname, param);
    }
    unsafe fn TexParameterx(&mut self, target: GLenum, pname: GLenum, param: GLfixed) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.setx(
            |param| gl21::TexParameterf(target, pname, param),
            |param| gl21::TexParameteri(target, pname, param),
            pname,
            param,
        )
    }
    unsafe fn TexParameteriv(&mut self, target: GLenum, pname: GLenum, params: *const GLint) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.assert_known_param(pname);
        gl21::TexParameteriv(target, pname, params);
    }
    unsafe fn TexParameterfv(&mut self, target: GLenum, pname: GLenum, params: *const GLfloat) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.assert_known_param(pname);
        gl21::TexParameterfv(target, pname, params);
    }
    unsafe fn TexParameterxv(&mut self, target: GLenum, pname: GLenum, params: *const GLfixed) {
        assert!(target == gl21::TEXTURE_2D);
        TEX_PARAMS.setxv(
            |params| gl21::TexParameterfv(target, pname, params),
            |params| gl21::TexParameteriv(target, pname, params),
            pname,
            params,
        )
    }
    unsafe fn TexImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        format: GLenum,
        type_: GLenum,
        pixels: *const GLvoid,
    ) {
        assert!(target == gl21::TEXTURE_2D);
        assert!(level >= 0);
        let (internalformat, format) = desktop_texture_formats(internalformat, format);
        assert!(
            internalformat as GLenum == gl21::ALPHA
                || internalformat as GLenum == gl21::RGB
                || internalformat as GLenum == gl21::RGBA
                || internalformat as GLenum == gl21::LUMINANCE
                || internalformat as GLenum == gl21::LUMINANCE_ALPHA
        );
        assert!(border == 0);
        assert!(
            format == gl21::ALPHA
                || format == gl21::RGB
                || format == gl21::RGBA
                || format == gl21::LUMINANCE
                || format == gl21::LUMINANCE_ALPHA
                || format == gl21::BGRA
        );
        assert!(
            type_ == gl21::UNSIGNED_BYTE
                || type_ == gl21::UNSIGNED_SHORT_5_6_5
                || type_ == gl21::UNSIGNED_SHORT_4_4_4_4
                || type_ == gl21::UNSIGNED_SHORT_5_5_5_1
        );
        gl21::TexImage2D(
            target,
            level,
            internalformat,
            width,
            height,
            border,
            format,
            type_,
            pixels,
        )
    }
    unsafe fn TexSubImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        xoffset: GLint,
        yoffset: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        type_: GLenum,
        pixels: *const GLvoid,
    ) {
        assert!(target == gl21::TEXTURE_2D);
        assert!(level >= 0);
        assert!(
            format == gl21::ALPHA
                || format == gl21::RGB
                || format == gl21::RGBA
                || format == gl21::LUMINANCE
                || format == gl21::LUMINANCE_ALPHA
                || format == gl21::BGRA
        );
        assert!(
            type_ == gl21::UNSIGNED_BYTE
                || type_ == gl21::UNSIGNED_SHORT_5_6_5
                || type_ == gl21::UNSIGNED_SHORT_4_4_4_4
                || type_ == gl21::UNSIGNED_SHORT_5_5_5_1
        );
        gl21::TexSubImage2D(
            target, level, xoffset, yoffset, width, height, format, type_, pixels,
        )
    }
    unsafe fn CompressedTexImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        image_size: GLsizei,
        data: *const GLvoid,
    ) {
        if let Some(format) = PalettedTextureFormat::get_info(internalformat) {
            let upload = (|| -> Result<(), GLenum> {
                if target != gl21::TEXTURE_2D {
                    return Err(gl21::INVALID_ENUM);
                }
                if border != 0 {
                    return Err(gl21::INVALID_OPERATION);
                }
                let image_size = usize::try_from(image_size).map_err(|_| gl21::INVALID_VALUE)?;
                let (palette_size, entry_size, levels) =
                    paletted_upload_layout(&format, width, height, level, image_size)?;
                let mut max_size = 0;
                gl21::GetIntegerv(gl21::MAX_TEXTURE_SIZE, &mut max_size);
                with_supported_paletted_size(width, height, max_size, || {
                    // Paletted data is tightly packed, irrespective of the guest's
                    // unpack alignment. Preserve that setting for its next upload.
                    let data = if data.is_null() {
                        None
                    } else {
                        Some(std::slice::from_raw_parts(data.cast::<u8>(), image_size))
                    };
                    let mut old_alignment = 4;
                    gl21::GetIntegerv(gl21::UNPACK_ALIGNMENT, &mut old_alignment);
                    gl21::PixelStorei(gl21::UNPACK_ALIGNMENT, 1);
                    let result = (|| -> Result<(), GLenum> {
                        for (gl_level, mip) in levels.iter().enumerate() {
                            let pixels = data
                                .map(|data| {
                                    expand_paletted_level(
                                        &format,
                                        entry_size,
                                        &data[..palette_size],
                                        &data[mip.indices.clone()],
                                        mip,
                                    )
                                })
                                .transpose()?;
                            gl21::TexImage2D(
                                target,
                                gl_level as GLint,
                                format.palette_entry_format as GLint,
                                mip.width,
                                mip.height,
                                0,
                                format.palette_entry_format,
                                format.palette_entry_type,
                                pixels.as_ref().map_or(std::ptr::null(), |v| v.as_ptr().cast()),
                            );
                        }
                        Ok(())
                    })();
                    gl21::PixelStorei(gl21::UNPACK_ALIGNMENT, old_alignment);
                    result
                })
            })();
            if let Err(error) = upload {
                self.state.compressed_texture_error.get_or_insert(error);
            }
            return;
        }

        let Ok(image_size) = usize::try_from(image_size) else {
            self.state
                .compressed_texture_error
                .get_or_insert(gl21::INVALID_VALUE);
            return;
        };
        let data = if data.is_null() {
            &[]
        } else {
            std::slice::from_raw_parts(data.cast::<u8>(), image_size)
        };
        // IMG_texture_compression_pvrtc (only on Imagination/Apple GPUs).
        if try_decode_pvrtc(
            self,
            target,
            level,
            internalformat,
            width,
            height,
            border,
            data,
        ) {
            log_dbg!("Decoded PVRTC");
        } else {
            log!(
                "Warning: CompressedTexImage2D: unsupported internalformat {:#x}; skipping upload.",
                internalformat
            );
        }
    }
    unsafe fn CompressedTexSubImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        xoffset: GLint,
        yoffset: GLint,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        image_size: GLsizei,
        data: *const GLvoid,
    ) {
        assert!(target == gl21::TEXTURE_2D);
        assert!(level >= 0);
        // PVRTC sub-image updates are very rare (Apple's OpenGL ES 1.1
        // surface rejects them too), but if we ever see one we
        // software-decode the entire sub-region to RGBA and use the
        // uncompressed sub-image path. Paletted formats are not legal here
        // per the OES_compressed_paletted_texture spec.
        let data_slice = if data.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(data.cast::<u8>(), image_size as usize)
        };
        let is_pvrtc_2bit = matches!(
            format,
            gles11::COMPRESSED_RGB_PVRTC_2BPPV1_IMG | gles11::COMPRESSED_RGBA_PVRTC_2BPPV1_IMG
        );
        let is_pvrtc_4bit = matches!(
            format,
            gles11::COMPRESSED_RGB_PVRTC_4BPPV1_IMG | gles11::COMPRESSED_RGBA_PVRTC_4BPPV1_IMG
        );
        if is_pvrtc_2bit || is_pvrtc_4bit {
            let Ok(width_u) = u32::try_from(width) else {
                log!("Warning: CompressedTexSubImage2D: invalid width {width}; skipping.");
                return;
            };
            let Ok(height_u) = u32::try_from(height) else {
                log!("Warning: CompressedTexSubImage2D: invalid height {height}; skipping.");
                return;
            };
            let pixels = crate::image::decode_pvrtc(data_slice, is_pvrtc_2bit, width_u, height_u);
            gl21::TexSubImage2D(
                target,
                level,
                xoffset,
                yoffset,
                width,
                height,
                gl21::RGBA,
                gl21::UNSIGNED_BYTE,
                pixels.as_ptr() as *const _,
            );
            return;
        }
        // Forward any format the desktop driver natively understands.
        gl21::CompressedTexSubImage2D(
            target, level, xoffset, yoffset, width, height, format, image_size, data,
        )
    }
    unsafe fn CopyTexImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        internalformat: GLenum,
        x: GLint,
        y: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
    ) {
        assert!(target == gl21::TEXTURE_2D);
        assert!(level >= 0);
        assert!(
            internalformat as GLenum == gl21::ALPHA
                || internalformat as GLenum == gl21::RGB
                || internalformat as GLenum == gl21::RGBA
                || internalformat as GLenum == gl21::LUMINANCE
                || internalformat as GLenum == gl21::LUMINANCE_ALPHA
        );
        assert!(border == 0);
        gl21::CopyTexImage2D(target, level, internalformat, x, y, width, height, border)
    }
    unsafe fn CopyTexSubImage2D(
        &mut self,
        target: GLenum,
        level: GLint,
        xoffset: GLint,
        yoffset: GLint,
        x: GLint,
        y: GLint,
        width: GLsizei,
        height: GLsizei,
    ) {
        assert!(target == gl21::TEXTURE_2D);
        assert!(level >= 0);
        gl21::CopyTexSubImage2D(target, level, xoffset, yoffset, x, y, width, height)
    }
    unsafe fn TexEnvf(&mut self, target: GLenum, pname: GLenum, param: GLfloat) {
        match target {
            gl21::TEXTURE_ENV => {
                TEX_ENV_PARAMS.assert_component_count(pname, 1);
                gl21::TexEnvf(target, pname, param)
            }
            gl21::TEXTURE_FILTER_CONTROL_EXT => {
                assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
                gl21::TexEnvf(target, pname, param)
            }
            gl21::POINT_SPRITE => {
                assert!(pname == gl21::COORD_REPLACE);
                gl21::TexEnvf(target, pname, param)
            }
            gl21::TEXTURE_2D => {
                // This is not a valid TexEnvf target, but we're tolerating it
                // for a Driver case.
                assert_eq!(pname, gl21::TEXTURE_ENV_MODE);
                log_dbg!(
                    "Tolerating glTexEnvf(GL_TEXTURE_2D, TEXTURE_ENV_MODE, {})",
                    param
                );
                gl21::TexEnvf(target, pname, param)
            }
            _ => {
                log!(
                    "Warning: TexEnvf: unsupported target {:#x}; ignoring call.",
                    target
                );
            }
        }
    }
    unsafe fn TexEnvx(&mut self, target: GLenum, pname: GLenum, param: GLfixed) {
        match target {
            gl21::TEXTURE_ENV => TEX_ENV_PARAMS.setx(
                |param| gl21::TexEnvf(target, pname, param),
                |param| gl21::TexEnvi(target, pname, param),
                pname,
                param,
            ),
            gl21::TEXTURE_FILTER_CONTROL_EXT => {
                assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
                gl21::TexEnvf(target, pname, fixed_to_float(param))
            }
            gl21::POINT_SPRITE => {
                assert!(pname == gl21::COORD_REPLACE);
                gl21::TexEnvf(target, pname, fixed_to_float(param))
            }
            _ => {
                log!(
                    "Warning: TexEnvx: unsupported target {:#x}; ignoring call.",
                    target
                );
            }
        }
    }
    unsafe fn TexEnvi(&mut self, target: GLenum, pname: GLenum, param: GLint) {
        match target {
            gl21::TEXTURE_ENV => {
                TEX_ENV_PARAMS.assert_component_count(pname, 1);
                gl21::TexEnvi(target, pname, param)
            }
            gl21::TEXTURE_FILTER_CONTROL_EXT => {
                assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
                gl21::TexEnvi(target, pname, param)
            }
            gl21::POINT_SPRITE => {
                assert!(pname == gl21::COORD_REPLACE);
                gl21::TexEnvi(target, pname, param)
            }
            gl21::TEXTURE_2D => {
                // This is not a valid TexEnvi target, but we're tolerating it
                // for a Rayman 2 case.
                assert!(pname == gl21::TEXTURE_ENV_MODE);
                log_dbg!(
                    "Tolerating glTexEnvi(GL_TEXTURE_2D, TEXTURE_ENV_MODE, {})",
                    param
                );
                gl21::TexEnvi(target, pname, param)
            }
            _ => {
                log!(
                    "Warning: TexEnvi: unsupported target 0x{:X}, pname 0x{:X}; ignoring call.",
                    target,
                    pname
                );
            }
        }
    }
    unsafe fn TexEnvfv(&mut self, target: GLenum, pname: GLenum, params: *const GLfloat) {
        if target == gles11::TEXTURE_FILTER_CONTROL_EXT {
            assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
            unsafe {
                if !CStr::from_ptr(gl21::GetString(gl21::EXTENSIONS) as _)
                    .to_str()
                    .unwrap()
                    .contains("EXT_texture_lod_bias")
                {
                    log_dbg!("GL_EXT_texture_lod_bias is unsupported, skipping TexEnvfv({:#x}, {:#x}, ...) call", target, pname);
                    return;
                }
            };
        }
        match target {
            gl21::TEXTURE_ENV => {
                TEX_ENV_PARAMS.assert_known_param(pname);
                gl21::TexEnvfv(target, pname, params)
            }
            gl21::TEXTURE_FILTER_CONTROL_EXT => {
                assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
                gl21::TexEnvfv(target, pname, params)
            }
            gl21::POINT_SPRITE => {
                assert!(pname == gl21::COORD_REPLACE);
                gl21::TexEnvfv(target, pname, params)
            }
            _ => {
                log!(
                    "Warning: TexEnvfv: unsupported target {:#x}; ignoring call.",
                    target
                );
            }
        }
    }
    unsafe fn TexEnvxv(&mut self, target: GLenum, pname: GLenum, params: *const GLfixed) {
        match target {
            gl21::TEXTURE_ENV => TEX_ENV_PARAMS.setxv(
                |params| gl21::TexEnvfv(target, pname, params),
                |params| gl21::TexEnviv(target, pname, params),
                pname,
                params,
            ),
            gl21::TEXTURE_FILTER_CONTROL_EXT => {
                assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
                let param = fixed_to_float(params.read());
                gl21::TexEnvfv(target, pname, &param)
            }
            gl21::POINT_SPRITE => {
                assert!(pname == gl21::COORD_REPLACE);
                let param = fixed_to_float(params.read());
                gl21::TexEnvfv(target, pname, &param)
            }
            _ => {
                log!(
                    "Warning: TexEnvxv: unsupported target {:#x}; ignoring call.",
                    target
                );
            }
        }
    }
    unsafe fn TexEnviv(&mut self, target: GLenum, pname: GLenum, params: *const GLint) {
        match target {
            gl21::TEXTURE_ENV => {
                TEX_ENV_PARAMS.assert_known_param(pname);
                gl21::TexEnviv(target, pname, params)
            }
            gl21::TEXTURE_FILTER_CONTROL_EXT => {
                assert!(pname == gl21::TEXTURE_LOD_BIAS_EXT);
                gl21::TexEnviv(target, pname, params)
            }
            gl21::POINT_SPRITE => {
                assert!(pname == gl21::COORD_REPLACE);
                gl21::TexEnviv(target, pname, params)
            }
            _ => {
                log!(
                    "Warning: TexEnviv: unsupported target {:#x}; ignoring call.",
                    target
                );
            }
        }
    }

    unsafe fn MultiTexCoord4f(
        &mut self,
        target: GLenum,
        s: GLfloat,
        t: GLfloat,
        r: GLfloat,
        q: GLfloat,
    ) {
        gl21::MultiTexCoord4f(target, s, t, r, q)
    }
    unsafe fn MultiTexCoord4x(
        &mut self,
        target: GLenum,
        s: GLfixed,
        t: GLfixed,
        r: GLfixed,
        q: GLfixed,
    ) {
        gl21::MultiTexCoord4f(
            target,
            fixed_to_float(s),
            fixed_to_float(t),
            fixed_to_float(r),
            fixed_to_float(q),
        )
    }

    // Matrix stack operations
    unsafe fn MatrixMode(&mut self, mode: GLenum) {
        let new_mode = match mode {
            gl21::MODELVIEW => MatrixModeState::ModelView,
            gl21::PROJECTION => MatrixModeState::Projection,
            gl21::TEXTURE => MatrixModeState::Texture,
            // GL_MATRIX_PALETTE_OES == GL_MATRIX_PALETTE_ARB == 0x8840, from
            // OES_matrix_palette. Subsequent matrix-stack operations target the
            // palette slot selected by glCurrentPaletteMatrixOES. We emulate the
            // palette CPU-side (desktop GL 2.1 / Mesa do not expose working
            // fixed-function palette skinning), so don't forward this to the
            // host MatrixMode (it would raise GL_INVALID_ENUM).
            gles11::MATRIX_PALETTE_OES => MatrixModeState::MatrixPalette,
            _ => {
                log!(
                    "Warning: glMatrixMode({:#x}) selected an unrecognized matrix mode; \
                     ignoring matrix-stack writes until a supported mode is selected",
                    mode
                );
                self.state.matrix_mode = MatrixModeState::MatrixPalette;
                return;
            }
        };
        self.state.matrix_mode = new_mode;
        if new_mode != MatrixModeState::MatrixPalette {
            gl21::MatrixMode(mode);
        }
    }
    unsafe fn CurrentPaletteMatrixOES(&mut self, matrixpaletteindex: GLuint) {
        // INVALID_VALUE if index >= MAX_PALETTE_MATRICES_OES; clamp instead of
        // crashing so a misbehaving guest can't take the emulator down.
        if (matrixpaletteindex as usize) >= self.state.palette_matrices.len() {
            log!(
                "Warning: glCurrentPaletteMatrixOES({}) out of range (max {}); clamping",
                matrixpaletteindex,
                self.state.palette_matrices.len()
            );
            self.state.current_palette_matrix =
                (self.state.palette_matrices.len() as GLuint).saturating_sub(1);
            return;
        }
        self.state.current_palette_matrix = matrixpaletteindex;
    }
    unsafe fn LoadPaletteFromModelViewMatrixOES(&mut self) {
        // Copy the live GL MODELVIEW matrix into the current palette slot.
        let mut modelview = [0.0f32; 16];
        gl21::GetFloatv(gl21::MODELVIEW_MATRIX, modelview.as_mut_ptr());
        let idx = self.state.current_palette_matrix as usize;
        if let Some(slot) = self.state.palette_matrices.get_mut(idx) {
            *slot = modelview;
        }
    }
    unsafe fn LoadIdentity(&mut self) {
        if self.state.matrix_mode == MatrixModeState::MatrixPalette {
            let idx = self.state.current_palette_matrix as usize;
            if let Some(slot) = self.state.palette_matrices.get_mut(idx) {
                *slot = MATRIX_IDENTITY;
            }
            return;
        }
        gl21::LoadIdentity();
    }
    unsafe fn LoadMatrixf(&mut self, m: *const GLfloat) {
        if self.state.matrix_mode == MatrixModeState::MatrixPalette {
            let idx = self.state.current_palette_matrix as usize;
            if let Some(slot) = self.state.palette_matrices.get_mut(idx) {
                for (i, cell) in slot.iter_mut().enumerate() {
                    *cell = m.add(i).read_unaligned();
                }
            }
            return;
        }
        gl21::LoadMatrixf(m);
    }
    unsafe fn LoadMatrixx(&mut self, m: *const GLfixed) {
        let matrix = matrix_fixed_to_float(m);
        self.LoadMatrixf(matrix.as_ptr());
    }
    unsafe fn MultMatrixf(&mut self, m: *const GLfloat) {
        if self.state.matrix_mode == MatrixModeState::MatrixPalette {
            let idx = self.state.current_palette_matrix as usize;
            if let Some(slot) = self.state.palette_matrices.get(idx).copied() {
                let mut rhs = [0.0f32; 16];
                for (i, cell) in rhs.iter_mut().enumerate() {
                    *cell = m.add(i).read_unaligned();
                }
                let product = mat4_multiply(&slot, &rhs);
                if let Some(dst) = self.state.palette_matrices.get_mut(idx) {
                    *dst = product;
                }
            }
            return;
        }
        gl21::MultMatrixf(m);
    }
    unsafe fn MultMatrixx(&mut self, m: *const GLfixed) {
        let matrix = matrix_fixed_to_float(m);
        self.MultMatrixf(matrix.as_ptr());
    }
    unsafe fn PushMatrix(&mut self) {
        if self.state.matrix_mode == MatrixModeState::MatrixPalette {
            // The palette has no matrix stack (OES_matrix_palette issue #5);
            // ignore push/pop while in palette mode.
            return;
        }
        gl21::PushMatrix();
    }
    unsafe fn PopMatrix(&mut self) {
        if self.state.matrix_mode == MatrixModeState::MatrixPalette {
            return;
        }
        gl21::PopMatrix();
    }
    unsafe fn Orthof(
        &mut self,
        left: GLfloat,
        right: GLfloat,
        bottom: GLfloat,
        top: GLfloat,
        near: GLfloat,
        far: GLfloat,
    ) {
        gl21::Ortho(
            left.into(),
            right.into(),
            bottom.into(),
            top.into(),
            near.into(),
            far.into(),
        );
    }
    unsafe fn Orthox(
        &mut self,
        left: GLfixed,
        right: GLfixed,
        bottom: GLfixed,
        top: GLfixed,
        near: GLfixed,
        far: GLfixed,
    ) {
        gl21::Ortho(
            fixed_to_float(left).into(),
            fixed_to_float(right).into(),
            fixed_to_float(bottom).into(),
            fixed_to_float(top).into(),
            fixed_to_float(near).into(),
            fixed_to_float(far).into(),
        );
    }
    unsafe fn Frustumf(
        &mut self,
        left: GLfloat,
        right: GLfloat,
        bottom: GLfloat,
        top: GLfloat,
        near: GLfloat,
        far: GLfloat,
    ) {
        gl21::Frustum(
            left.into(),
            right.into(),
            bottom.into(),
            top.into(),
            near.into(),
            far.into(),
        );
    }
    unsafe fn Frustumx(
        &mut self,
        left: GLfixed,
        right: GLfixed,
        bottom: GLfixed,
        top: GLfixed,
        near: GLfixed,
        far: GLfixed,
    ) {
        gl21::Frustum(
            fixed_to_float(left).into(),
            fixed_to_float(right).into(),
            fixed_to_float(bottom).into(),
            fixed_to_float(top).into(),
            fixed_to_float(near).into(),
            fixed_to_float(far).into(),
        );
    }
    unsafe fn Rotatef(&mut self, angle: GLfloat, x: GLfloat, y: GLfloat, z: GLfloat) {
        gl21::Rotatef(angle, x, y, z);
    }
    unsafe fn Rotatex(&mut self, angle: GLfixed, x: GLfixed, y: GLfixed, z: GLfixed) {
        gl21::Rotatef(
            fixed_to_float(angle),
            fixed_to_float(x),
            fixed_to_float(y),
            fixed_to_float(z),
        );
    }
    unsafe fn Scalef(&mut self, x: GLfloat, y: GLfloat, z: GLfloat) {
        gl21::Scalef(x, y, z);
    }
    unsafe fn Scalex(&mut self, x: GLfixed, y: GLfixed, z: GLfixed) {
        gl21::Scalef(fixed_to_float(x), fixed_to_float(y), fixed_to_float(z));
    }
    unsafe fn Translatef(&mut self, x: GLfloat, y: GLfloat, z: GLfloat) {
        gl21::Translatef(x, y, z);
    }
    unsafe fn Translatex(&mut self, x: GLfixed, y: GLfixed, z: GLfixed) {
        gl21::Translatef(fixed_to_float(x), fixed_to_float(y), fixed_to_float(z));
    }

    // OES_framebuffer_object -> EXT_framebuffer_object
    unsafe fn GenFramebuffersOES(&mut self, n: GLsizei, framebuffers: *mut GLuint) {
        gl21::GenFramebuffersEXT(n, framebuffers)
    }
    unsafe fn GenRenderbuffersOES(&mut self, n: GLsizei, renderbuffers: *mut GLuint) {
        gl21::GenRenderbuffersEXT(n, renderbuffers)
    }
    unsafe fn IsFramebufferOES(&mut self, renderbuffer: GLuint) -> GLboolean {
        gl21::IsFramebufferEXT(renderbuffer)
    }
    unsafe fn IsRenderbufferOES(&mut self, renderbuffer: GLuint) -> GLboolean {
        gl21::IsRenderbufferEXT(renderbuffer)
    }
    unsafe fn BindFramebufferOES(&mut self, target: GLenum, framebuffer: GLuint) {
        gl21::BindFramebufferEXT(target, framebuffer)
    }
    unsafe fn BindRenderbufferOES(&mut self, target: GLenum, renderbuffer: GLuint) {
        gl21::BindRenderbufferEXT(target, renderbuffer)
    }
    unsafe fn RenderbufferStorageOES(
        &mut self,
        target: GLenum,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
    ) {
        gl21::RenderbufferStorageEXT(target, internalformat, width, height)
    }
    unsafe fn FramebufferRenderbufferOES(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        renderbuffertarget: GLenum,
        renderbuffer: GLuint,
    ) {
        gl21::FramebufferRenderbufferEXT(target, attachment, renderbuffertarget, renderbuffer)
    }
    unsafe fn FramebufferTexture2DOES(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        textarget: GLenum,
        texture: GLuint,
        level: i32,
    ) {
        gl21::FramebufferTexture2DEXT(target, attachment, textarget, texture, level)
    }
    unsafe fn GetFramebufferAttachmentParameterivOES(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        gl21::GetFramebufferAttachmentParameterivEXT(target, attachment, pname, params)
    }
    unsafe fn GetRenderbufferParameterivOES(
        &mut self,
        target: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        gl21::GetRenderbufferParameterivEXT(target, pname, params)
    }
    unsafe fn CheckFramebufferStatusOES(&mut self, target: GLenum) -> GLenum {
        gl21::CheckFramebufferStatusEXT(target)
    }
    unsafe fn DeleteFramebuffersOES(&mut self, n: GLsizei, framebuffers: *const GLuint) {
        gl21::DeleteFramebuffersEXT(n, framebuffers)
    }
    unsafe fn DeleteRenderbuffersOES(&mut self, n: GLsizei, renderbuffers: *const GLuint) {
        gl21::DeleteRenderbuffersEXT(n, renderbuffers)
    }
    unsafe fn GenerateMipmapOES(&mut self, target: GLenum) {
        gl21::GenerateMipmapEXT(target)
    }

    // GL_APPLE_framebuffer_multisample → GL_EXT_framebuffer_multisample +
    // GL_EXT_framebuffer_blit, which are baseline on every desktop GL that
    // can host this layer.
    unsafe fn RenderbufferStorageMultisampleAPPLE(
        &mut self,
        target: GLenum,
        samples: GLsizei,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
    ) {
        gl21::RenderbufferStorageMultisampleEXT(target, samples, internalformat, width, height)
    }
    unsafe fn ResolveMultisampleFramebufferAPPLE(&mut self) {
        // Apple's GL_APPLE_framebuffer_multisample doesn't take any arguments:
        // the source is whatever is currently bound to GL_READ_FRAMEBUFFER_APPLE
        // and the destination is whatever is currently bound to
        // GL_DRAW_FRAMEBUFFER_APPLE. Their numeric values are identical to
        // GL_READ_FRAMEBUFFER_EXT / GL_DRAW_FRAMEBUFFER_EXT, so we can hand
        // them straight to glBlitFramebufferEXT.
        //
        // Figure out the rectangle to blit from the READ framebuffer's color
        // attachment so that the blit covers exactly the rendered area.
        let mut color_rb: GLint = 0;
        gl21::GetFramebufferAttachmentParameterivEXT(
            gl21::READ_FRAMEBUFFER_EXT,
            gl21::COLOR_ATTACHMENT0_EXT,
            gl21::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME_EXT,
            &mut color_rb,
        );
        // Remember and restore the renderbuffer binding so we don't perturb
        // whatever the guest expects to be current.
        let mut old_rb: GLint = 0;
        gl21::GetIntegerv(gl21::RENDERBUFFER_BINDING_EXT, &mut old_rb);
        gl21::BindRenderbufferEXT(gl21::RENDERBUFFER_EXT, color_rb as GLuint);
        let mut width: GLint = 0;
        let mut height: GLint = 0;
        gl21::GetRenderbufferParameterivEXT(
            gl21::RENDERBUFFER_EXT,
            gl21::RENDERBUFFER_WIDTH_EXT,
            &mut width,
        );
        gl21::GetRenderbufferParameterivEXT(
            gl21::RENDERBUFFER_EXT,
            gl21::RENDERBUFFER_HEIGHT_EXT,
            &mut height,
        );
        gl21::BindRenderbufferEXT(gl21::RENDERBUFFER_EXT, old_rb as GLuint);

        gl21::BlitFramebufferEXT(
            0,
            0,
            width,
            height,
            0,
            0,
            width,
            height,
            gl21::COLOR_BUFFER_BIT,
            gl21::NEAREST,
        );
    }

    // Non-OES aliases for OES_framebuffer_object functions.
    // Some GLES1 apps call the suffix-free ES2-style names directly.
    unsafe fn GenFramebuffers(&mut self, n: GLsizei, framebuffers: *mut GLuint) {
        self.GenFramebuffersOES(n, framebuffers)
    }
    unsafe fn GenRenderbuffers(&mut self, n: GLsizei, renderbuffers: *mut GLuint) {
        self.GenRenderbuffersOES(n, renderbuffers)
    }
    unsafe fn IsFramebuffer(&mut self, framebuffer: GLuint) -> GLboolean {
        self.IsFramebufferOES(framebuffer)
    }
    unsafe fn IsRenderbuffer(&mut self, renderbuffer: GLuint) -> GLboolean {
        self.IsRenderbufferOES(renderbuffer)
    }
    unsafe fn BindFramebuffer(&mut self, target: GLenum, framebuffer: GLuint) {
        self.BindFramebufferOES(target, framebuffer)
    }
    unsafe fn BindRenderbuffer(&mut self, target: GLenum, renderbuffer: GLuint) {
        self.BindRenderbufferOES(target, renderbuffer)
    }
    unsafe fn RenderbufferStorage(
        &mut self,
        target: GLenum,
        internalformat: GLenum,
        width: GLsizei,
        height: GLsizei,
    ) {
        self.RenderbufferStorageOES(target, internalformat, width, height)
    }
    unsafe fn FramebufferRenderbuffer(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        renderbuffertarget: GLenum,
        renderbuffer: GLuint,
    ) {
        self.FramebufferRenderbufferOES(target, attachment, renderbuffertarget, renderbuffer)
    }
    unsafe fn FramebufferTexture2D(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        textarget: GLenum,
        texture: GLuint,
        level: i32,
    ) {
        self.FramebufferTexture2DOES(target, attachment, textarget, texture, level)
    }
    unsafe fn CheckFramebufferStatus(&mut self, target: GLenum) -> GLenum {
        self.CheckFramebufferStatusOES(target)
    }
    unsafe fn DeleteFramebuffers(&mut self, n: GLsizei, framebuffers: *const GLuint) {
        self.DeleteFramebuffersOES(n, framebuffers)
    }
    unsafe fn DeleteRenderbuffers(&mut self, n: GLsizei, renderbuffers: *const GLuint) {
        self.DeleteRenderbuffersOES(n, renderbuffers)
    }
    unsafe fn GenerateMipmap(&mut self, target: GLenum) {
        self.GenerateMipmapOES(target)
    }
    unsafe fn GetFramebufferAttachmentParameteriv(
        &mut self,
        target: GLenum,
        attachment: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        self.GetFramebufferAttachmentParameterivOES(target, attachment, pname, params)
    }
    unsafe fn GetRenderbufferParameteriv(
        &mut self,
        target: GLenum,
        pname: GLenum,
        params: *mut GLint,
    ) {
        self.GetRenderbufferParameterivOES(target, pname, params)
    }

    unsafe fn GetBufferParameteriv(&mut self, target: GLenum, pname: GLenum, params: *mut GLint) {
        gl21::GetBufferParameteriv(target, pname, params)
    }
    unsafe fn MapBufferOES(&mut self, target: GLenum, access: GLenum) -> *mut GLvoid {
        gl21::MapBuffer(target, access)
    }
    unsafe fn UnmapBufferOES(&mut self, target: GLenum) -> GLboolean {
        gl21::UnmapBuffer(target)
    }

    // OpenGL ES 2.0 entry points implemented on top of OpenGL 2.1's shader
    // pipeline. ES 2.0's GLSL 1.00 source is translated to desktop GLSL 1.20
    // by [super::gles2_glsl] before being passed to the driver.
    unsafe fn CreateShader(&mut self, type_: GLenum) -> GLuint {
        gl21::CreateShader(type_)
    }
    unsafe fn DeleteShader(&mut self, shader: GLuint) {
        gl21::DeleteShader(shader)
    }
    unsafe fn ShaderSource(
        &mut self,
        shader: GLuint,
        count: GLsizei,
        string: *const *const super::gles_generic::GLchar,
        length: *const GLint,
    ) {
        // Concatenate the GLSL ES source into one string, translate it to
        // desktop GLSL 1.20, and submit it as a single source string.
        let mut combined = String::new();
        for i in 0..count as usize {
            let str_ptr = *string.add(i);
            if str_ptr.is_null() {
                continue;
            }
            let bytes: &[u8] = if !length.is_null() && *length.add(i) >= 0 {
                let len = *length.add(i) as usize;
                std::slice::from_raw_parts(str_ptr as *const u8, len)
            } else {
                std::ffi::CStr::from_ptr(str_ptr).to_bytes()
            };
            combined.push_str(&String::from_utf8_lossy(bytes));
        }
        let translated = super::gles2_glsl::translate_glsl_es_to_120(&combined);
        let cstr = std::ffi::CString::new(translated).unwrap_or_default();
        let ptr = cstr.as_ptr();
        let len = cstr.as_bytes().len() as GLint;
        gl21::ShaderSource(shader, 1, &ptr, &len);
    }
    unsafe fn CompileShader(&mut self, shader: GLuint) {
        gl21::CompileShader(shader);
    }
    unsafe fn GetShaderiv(&mut self, shader: GLuint, pname: GLenum, params: *mut GLint) {
        gl21::GetShaderiv(shader, pname, params);
    }
    unsafe fn GetShaderInfoLog(
        &mut self,
        shader: GLuint,
        maxLength: GLsizei,
        length: *mut GLsizei,
        infoLog: *mut super::gles_generic::GLchar,
    ) {
        gl21::GetShaderInfoLog(shader, maxLength, length, infoLog);
    }
    unsafe fn IsShader(&mut self, shader: GLuint) -> GLboolean {
        gl21::IsShader(shader)
    }
    unsafe fn CreateProgram(&mut self) -> GLuint {
        gl21::CreateProgram()
    }
    unsafe fn DeleteProgram(&mut self, program: GLuint) {
        gl21::DeleteProgram(program);
    }
    unsafe fn AttachShader(&mut self, program: GLuint, shader: GLuint) {
        gl21::AttachShader(program, shader);
    }
    unsafe fn DetachShader(&mut self, program: GLuint, shader: GLuint) {
        gl21::DetachShader(program, shader);
    }
    unsafe fn LinkProgram(&mut self, program: GLuint) {
        gl21::LinkProgram(program);
    }
    unsafe fn UseProgram(&mut self, program: GLuint) {
        gl21::UseProgram(program);
    }
    unsafe fn GetProgramiv(&mut self, program: GLuint, pname: GLenum, params: *mut GLint) {
        gl21::GetProgramiv(program, pname, params);
    }
    unsafe fn GetProgramInfoLog(
        &mut self,
        program: GLuint,
        maxLength: GLsizei,
        length: *mut GLsizei,
        infoLog: *mut super::gles_generic::GLchar,
    ) {
        gl21::GetProgramInfoLog(program, maxLength, length, infoLog);
    }
    unsafe fn IsProgram(&mut self, program: GLuint) -> GLboolean {
        gl21::IsProgram(program)
    }
    unsafe fn ValidateProgram(&mut self, program: GLuint) {
        gl21::ValidateProgram(program);
    }
    unsafe fn BindAttribLocation(
        &mut self,
        program: GLuint,
        index: GLuint,
        name: *const super::gles_generic::GLchar,
    ) {
        gl21::BindAttribLocation(program, index, name);
    }
    unsafe fn GetAttribLocation(
        &mut self,
        program: GLuint,
        name: *const super::gles_generic::GLchar,
    ) -> GLint {
        gl21::GetAttribLocation(program, name)
    }
    unsafe fn GetUniformLocation(
        &mut self,
        program: GLuint,
        name: *const super::gles_generic::GLchar,
    ) -> GLint {
        gl21::GetUniformLocation(program, name)
    }
    unsafe fn GetActiveAttrib(
        &mut self,
        program: GLuint,
        index: GLuint,
        bufSize: GLsizei,
        length: *mut GLsizei,
        size: *mut GLint,
        type_: *mut GLenum,
        name: *mut super::gles_generic::GLchar,
    ) {
        gl21::GetActiveAttrib(program, index, bufSize, length, size, type_, name);
    }
    unsafe fn GetActiveUniform(
        &mut self,
        program: GLuint,
        index: GLuint,
        bufSize: GLsizei,
        length: *mut GLsizei,
        size: *mut GLint,
        type_: *mut GLenum,
        name: *mut super::gles_generic::GLchar,
    ) {
        gl21::GetActiveUniform(program, index, bufSize, length, size, type_, name);
    }
    unsafe fn EnableVertexAttribArray(&mut self, index: GLuint) {
        gl21::EnableVertexAttribArray(index);
    }
    unsafe fn DisableVertexAttribArray(&mut self, index: GLuint) {
        gl21::DisableVertexAttribArray(index);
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
        let type_ = super::util::core_vertex_attrib_type(type_);
        gl21::VertexAttribPointer(index, size, type_, normalized, stride, pointer);
    }
    unsafe fn VertexAttrib1f(&mut self, index: GLuint, x: GLfloat) {
        gl21::VertexAttrib1f(index, x);
    }
    unsafe fn VertexAttrib2f(&mut self, index: GLuint, x: GLfloat, y: GLfloat) {
        gl21::VertexAttrib2f(index, x, y);
    }
    unsafe fn VertexAttrib3f(&mut self, index: GLuint, x: GLfloat, y: GLfloat, z: GLfloat) {
        gl21::VertexAttrib3f(index, x, y, z);
    }
    unsafe fn VertexAttrib4f(
        &mut self,
        index: GLuint,
        x: GLfloat,
        y: GLfloat,
        z: GLfloat,
        w: GLfloat,
    ) {
        gl21::VertexAttrib4f(index, x, y, z, w);
    }
    unsafe fn VertexAttrib1fv(&mut self, index: GLuint, v: *const GLfloat) {
        gl21::VertexAttrib1fv(index, v);
    }
    unsafe fn VertexAttrib2fv(&mut self, index: GLuint, v: *const GLfloat) {
        gl21::VertexAttrib2fv(index, v);
    }
    unsafe fn VertexAttrib3fv(&mut self, index: GLuint, v: *const GLfloat) {
        gl21::VertexAttrib3fv(index, v);
    }
    unsafe fn VertexAttrib4fv(&mut self, index: GLuint, v: *const GLfloat) {
        gl21::VertexAttrib4fv(index, v);
    }
    unsafe fn Uniform1f(&mut self, location: GLint, v0: GLfloat) {
        gl21::Uniform1f(location, v0);
    }
    unsafe fn Uniform2f(&mut self, location: GLint, v0: GLfloat, v1: GLfloat) {
        gl21::Uniform2f(location, v0, v1);
    }
    unsafe fn Uniform3f(&mut self, location: GLint, v0: GLfloat, v1: GLfloat, v2: GLfloat) {
        gl21::Uniform3f(location, v0, v1, v2);
    }
    unsafe fn Uniform4f(
        &mut self,
        location: GLint,
        v0: GLfloat,
        v1: GLfloat,
        v2: GLfloat,
        v3: GLfloat,
    ) {
        gl21::Uniform4f(location, v0, v1, v2, v3);
    }
    unsafe fn Uniform1i(&mut self, location: GLint, v0: GLint) {
        gl21::Uniform1i(location, v0);
    }
    unsafe fn Uniform2i(&mut self, location: GLint, v0: GLint, v1: GLint) {
        gl21::Uniform2i(location, v0, v1);
    }
    unsafe fn Uniform3i(&mut self, location: GLint, v0: GLint, v1: GLint, v2: GLint) {
        gl21::Uniform3i(location, v0, v1, v2);
    }
    unsafe fn Uniform4i(&mut self, location: GLint, v0: GLint, v1: GLint, v2: GLint, v3: GLint) {
        gl21::Uniform4i(location, v0, v1, v2, v3);
    }
    unsafe fn Uniform1fv(&mut self, location: GLint, count: GLsizei, value: *const GLfloat) {
        gl21::Uniform1fv(location, count, value);
    }
    unsafe fn Uniform2fv(&mut self, location: GLint, count: GLsizei, value: *const GLfloat) {
        gl21::Uniform2fv(location, count, value);
    }
    unsafe fn Uniform3fv(&mut self, location: GLint, count: GLsizei, value: *const GLfloat) {
        gl21::Uniform3fv(location, count, value);
    }
    unsafe fn Uniform4fv(&mut self, location: GLint, count: GLsizei, value: *const GLfloat) {
        gl21::Uniform4fv(location, count, value);
    }
    unsafe fn Uniform1iv(&mut self, location: GLint, count: GLsizei, value: *const GLint) {
        gl21::Uniform1iv(location, count, value);
    }
    unsafe fn Uniform2iv(&mut self, location: GLint, count: GLsizei, value: *const GLint) {
        gl21::Uniform2iv(location, count, value);
    }
    unsafe fn Uniform3iv(&mut self, location: GLint, count: GLsizei, value: *const GLint) {
        gl21::Uniform3iv(location, count, value);
    }
    unsafe fn Uniform4iv(&mut self, location: GLint, count: GLsizei, value: *const GLint) {
        gl21::Uniform4iv(location, count, value);
    }
    unsafe fn UniformMatrix2fv(
        &mut self,
        location: GLint,
        count: GLsizei,
        transpose: GLboolean,
        value: *const GLfloat,
    ) {
        gl21::UniformMatrix2fv(location, count, transpose, value);
    }
    unsafe fn UniformMatrix3fv(
        &mut self,
        location: GLint,
        count: GLsizei,
        transpose: GLboolean,
        value: *const GLfloat,
    ) {
        gl21::UniformMatrix3fv(location, count, transpose, value);
    }
    unsafe fn UniformMatrix4fv(
        &mut self,
        location: GLint,
        count: GLsizei,
        transpose: GLboolean,
        value: *const GLfloat,
    ) {
        gl21::UniformMatrix4fv(location, count, transpose, value);
    }
    unsafe fn BlendColor(&mut self, r: GLclampf, g: GLclampf, b: GLclampf, a: GLclampf) {
        gl21::BlendColor(r, g, b, a);
    }
    unsafe fn BlendEquation(&mut self, mode: GLenum) {
        gl21::BlendEquation(mode);
    }
    unsafe fn BlendEquationSeparate(&mut self, modeRGB: GLenum, modeAlpha: GLenum) {
        gl21::BlendEquationSeparate(modeRGB, modeAlpha);
    }
    unsafe fn BlendFuncSeparate(
        &mut self,
        srcRGB: GLenum,
        dstRGB: GLenum,
        srcAlpha: GLenum,
        dstAlpha: GLenum,
    ) {
        gl21::BlendFuncSeparate(srcRGB, dstRGB, srcAlpha, dstAlpha);
    }
    unsafe fn StencilFuncSeparate(
        &mut self,
        face: GLenum,
        func: GLenum,
        ref_: GLint,
        mask: GLuint,
    ) {
        gl21::StencilFuncSeparate(face, func, ref_, mask);
    }
    unsafe fn StencilOpSeparate(
        &mut self,
        face: GLenum,
        sfail: GLenum,
        dpfail: GLenum,
        dppass: GLenum,
    ) {
        gl21::StencilOpSeparate(face, sfail, dpfail, dppass);
    }
    unsafe fn StencilMaskSeparate(&mut self, face: GLenum, mask: GLuint) {
        gl21::StencilMaskSeparate(face, mask);
    }
    unsafe fn GetVertexAttribiv(&mut self, index: GLuint, pname: GLenum, params: *mut GLint) {
        gl21::GetVertexAttribiv(index, pname, params);
    }
    unsafe fn GetVertexAttribfv(&mut self, index: GLuint, pname: GLenum, params: *mut GLfloat) {
        gl21::GetVertexAttribfv(index, pname, params);
    }
    unsafe fn GetVertexAttribPointerv(
        &mut self,
        index: GLuint,
        pname: GLenum,
        pointer: *mut *mut GLvoid,
    ) {
        gl21::GetVertexAttribPointerv(index, pname, pointer);
    }
    unsafe fn GetUniformiv(&mut self, program: GLuint, location: GLint, params: *mut GLint) {
        gl21::GetUniformiv(program, location, params);
    }
    unsafe fn GetUniformfv(&mut self, program: GLuint, location: GLint, params: *mut GLfloat) {
        gl21::GetUniformfv(program, location, params);
    }
    unsafe fn GetAttachedShaders(
        &mut self,
        program: GLuint,
        maxCount: GLsizei,
        count: *mut GLsizei,
        shaders: *mut GLuint,
    ) {
        gl21::GetAttachedShaders(program, maxCount, count, shaders);
    }
    unsafe fn GetShaderSource(
        &mut self,
        shader: GLuint,
        bufSize: GLsizei,
        length: *mut GLsizei,
        source: *mut super::gles_generic::GLchar,
    ) {
        gl21::GetShaderSource(shader, bufSize, length, source);
    }
    unsafe fn ReleaseShaderCompiler(&mut self) {
        // Desktop GL doesn't have ReleaseShaderCompiler; this is a hint and
        // safe to ignore.
    }
    unsafe fn GetShaderPrecisionFormat(
        &mut self,
        _shadertype: GLenum,
        precisiontype: GLenum,
        range: *mut GLint,
        precision: *mut GLint,
    ) {
        // Desktop GL 2.1 lacks this entry point. Report IEEE-754 single
        // precision floating point ranges and full integer ranges, which
        // matches the behaviour of typical desktop drivers.
        if !range.is_null() {
            let (rmin, rmax) = match precisiontype {
                gl21::INT_VEC2 // sentinel; we use the actual GL_LOW_INT etc.
                | 0x8DF3 /* GL_LOW_INT */ | 0x8DF4 /* GL_MEDIUM_INT */
                | 0x8DF5 /* GL_HIGH_INT */ => (31, 30),
                _ => (127, 127), // float types
            };
            *range.add(0) = rmin;
            *range.add(1) = rmax;
        }
        if !precision.is_null() {
            *precision = match precisiontype {
                0x8DF3..=0x8DF5 /* GL_HIGH_INT */ => 0,
                _ => 23, // mantissa bits
            };
        }
    }
    unsafe fn ShaderBinary(
        &mut self,
        _count: GLsizei,
        _shaders: *const GLuint,
        _binaryformat: GLenum,
        _binary: *const GLvoid,
        _length: GLsizei,
    ) {
        // Desktop GL 2.1 has no shader binary format we can pass through;
        // signal failure via GL_INVALID_ENUM.
        gl21::GetError(); // discard prior error
                          // GL has no direct way to set INVALID_ENUM, but
                          // issuing an invalid
                          // call achieves it. Easiest: call Enable with an
                          // invalid cap.
        gl21::Enable(0);
    }
}

#[cfg(test)]
#[test]
fn framebuffer_binding_queries_use_integer_state() {
    // GL_DRAW_FRAMEBUFFER_BINDING_APPLE aliases FRAMEBUFFER_BINDING_EXT.
    assert_eq!(GET_PARAMS.get_type_info(0x8ca6), (ParamType::Int, 1));
    assert_eq!(GET_PARAMS.get_type_info(0x8caa), (ParamType::Int, 1));
}

#[cfg(test)]
mod matrix_palette_tests {
    use super::{mat4_multiply, mat4_transform, MATRIX_IDENTITY};

    #[test]
    fn identity_transform_is_noop() {
        let v = [1.5, -2.0, 3.25, 1.0];
        assert_eq!(mat4_transform(&MATRIX_IDENTITY, v), v);
    }

    #[test]
    fn identity_multiply_is_noop() {
        // A non-trivial column-major matrix.
        let m = [
            1.0, 2.0, 3.0, 4.0, //
            5.0, 6.0, 7.0, 8.0, //
            9.0, 10.0, 11.0, 12.0, //
            13.0, 14.0, 15.0, 16.0, //
        ];
        assert_eq!(mat4_multiply(&MATRIX_IDENTITY, &m), m);
        assert_eq!(mat4_multiply(&m, &MATRIX_IDENTITY), m);
    }

    #[test]
    fn translation_transform_matches_gl_convention() {
        // Column-major translation by (10, 20, 30): translation in last column.
        let t = [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            10.0, 20.0, 30.0, 1.0, //
        ];
        let v = [1.0, 2.0, 3.0, 1.0];
        assert_eq!(mat4_transform(&t, v), [11.0, 22.0, 33.0, 1.0]);
    }

    #[test]
    fn multiply_then_transform_equals_sequential_transforms() {
        // Translate by (1,0,0) then scale by 2 about origin.
        let translate = [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            1.0, 0.0, 0.0, 1.0, //
        ];
        let scale = [
            2.0, 0.0, 0.0, 0.0, //
            0.0, 2.0, 0.0, 0.0, //
            0.0, 0.0, 2.0, 0.0, //
            0.0, 0.0, 0.0, 1.0, //
        ];
        // scale * translate applied to v == scale(translate(v))
        let combined = mat4_multiply(&scale, &translate);
        let v = [3.0, 4.0, 5.0, 1.0];
        let sequential = mat4_transform(&scale, mat4_transform(&translate, v));
        assert_eq!(mat4_transform(&combined, v), sequential);
    }

    #[test]
    fn weighted_blend_of_two_matrices() {
        // Two translations; blending with weights 0.5/0.5 yields the average.
        let a = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let mut b = a;
        b[12] = 10.0; // translate x by 10
        let v = [0.0, 0.0, 0.0, 1.0];
        let ta = mat4_transform(&a, v);
        let tb = mat4_transform(&b, v);
        let mut blended = [0.0f32; 4];
        for c in 0..4 {
            blended[c] = 0.5 * ta[c] + 0.5 * tb[c];
        }
        assert_eq!(blended, [5.0, 0.0, 0.0, 1.0]);
    }
}

#[cfg(test)]
mod client_array_tests {
    use super::{gl21, gles11, GLES1OnGL2};

    // ES 1.1 integer coordinates are converted directly, without color or
    // normal normalization. Desktop GL 2.1 cannot consume GL_BYTE coordinates.
    // https://registry.khronos.org/OpenGL-Refpages/es1.1/xhtml/glTexCoordPointer.xml
    #[test]
    fn signed_byte_coordinates_preserve_values_and_vertex_indices() {
        let coordinates: [i8; 6] = [-128, 127, -1, 2, 3, 0];
        let mut converted = Vec::new();
        unsafe {
            GLES1OnGL2::translate_array_elements(
                &mut converted,
                coordinates.as_ptr().cast(),
                gl21::BYTE,
                2,
                0,
                1,
                2,
            );
        }
        assert_eq!(converted, [0.0, 0.0, -1.0, 2.0, 3.0, 0.0]);
        unsafe {
            GLES1OnGL2::translate_array_elements(
                &mut converted,
                coordinates.as_ptr().cast(),
                gl21::BYTE,
                2,
                0,
                0,
                1,
            );
        }
        assert_eq!(converted, [-128.0, 127.0]);
    }

    #[test]
    fn interleaved_byte_vertices_respect_byte_stride() {
        let vertices: [i8; 15] = [0, 0, 0, 99, 99, -5, 7, 12, 99, 99, 127, -128, 1, 99, 99];
        let mut converted = Vec::new();
        unsafe {
            GLES1OnGL2::translate_array_elements(
                &mut converted,
                vertices.as_ptr().cast(),
                gl21::BYTE,
                3,
                5,
                1,
                2,
            );
        }
        assert_eq!(
            converted,
            [0.0, 0.0, 0.0, -5.0, 7.0, 12.0, 127.0, -128.0, 1.0]
        );
    }

    #[test]
    fn fixed_point_arrays_preserve_unaligned_interleaved_values() {
        let values: [i32; 12] = [0, 0, 0, 99, 32768, -65536, 98304, 99, 131072, 0, -32768, 99];
        let mut bytes = vec![0xff];
        for value in values {
            bytes.extend_from_slice(&value.to_ne_bytes());
        }
        let mut converted = Vec::new();
        unsafe {
            GLES1OnGL2::translate_array_elements(
                &mut converted,
                bytes.as_ptr().add(1),
                gles11::FIXED,
                3,
                16,
                1,
                2,
            );
        }
        assert_eq!(converted, [0.0, 0.0, 0.0, 0.5, -1.0, 1.5, 2.0, 0.0, -0.5]);
    }

    #[test]
    fn empty_draw_does_not_read_client_memory() {
        let mut converted = vec![1.0];
        unsafe {
            GLES1OnGL2::translate_array_elements(
                &mut converted,
                std::ptr::null(),
                gl21::BYTE,
                3,
                0,
                200,
                0,
            );
        }
        assert!(converted.is_empty());
    }
}
