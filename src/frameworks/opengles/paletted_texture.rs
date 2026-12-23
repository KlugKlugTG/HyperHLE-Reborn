/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! GL_OES_compressed_paletted_texture is a guest capability independent
//! of host PVRTC or indexed texture support.
//! <https://registry.khronos.org/OpenGL/extensions/OES/OES_compressed_paletted_texture.txt>

use super::eagl::GLShadowState;
use super::gles_guest::{current_bound_texture, preserve_texture_errors};
use crate::gles::util::PalettedTextureFormat;
use crate::gles::{gles11_raw as gl, gles30_raw as gl3, GLenum, GLint, GLsizei, GLES};
use crate::mem::{ConstVoidPtr, Mem};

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
        return Err(gl::INVALID_VALUE);
    }
    let last_level = level.unsigned_abs();
    if last_level > (width.max(height).max(1) as u32).ilog2() {
        return Err(gl::INVALID_VALUE);
    }

    let entry_size: usize = match format.palette_entry_type {
        gl::UNSIGNED_BYTE if format.palette_entry_format == gl::RGB => 3,
        gl::UNSIGNED_BYTE => 4,
        gl::UNSIGNED_SHORT_5_6_5
        | gl::UNSIGNED_SHORT_4_4_4_4
        | gl::UNSIGNED_SHORT_5_5_5_1 => 2,
        _ => unreachable!("unknown palette entry type"),
    };
    let palette_size = entry_size * if format.index_is_nibble { 16 } else { 256 };
    let mut offset = palette_size;
    let mut levels = Vec::with_capacity(last_level as usize + 1);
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
            .ok_or(gl::INVALID_VALUE)?;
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
            return Err(gl::INVALID_VALUE);
        }
        let texels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(gl::INVALID_VALUE)?;
        let legacy_bytes = if format.index_is_nibble {
            texels.div_ceil(2)
        } else {
            texels
                .checked_add((4 - texels % 4) % 4)
                .ok_or(gl::INVALID_VALUE)?
        };
        if palette_size.checked_add(legacy_bytes) != Some(image_size) {
            return Err(gl::INVALID_VALUE);
        }
        if format.index_is_nibble {
            levels[0].flat_nibbles = true;
            levels[0].indices = palette_size..image_size;
        }
    }
    Ok((palette_size, entry_size, levels))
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
        .ok_or(gl::OUT_OF_MEMORY)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(size)
        .map_err(|_| gl::OUT_OF_MEMORY)?;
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

/// A bound ES 3 unpack buffer makes data an offset, including offset zero.
/// Map only the checked compressed range. While expanding it we must
/// unbind the buffer so TexImage2D reads the CPU scratch storage.
/// https://registry.khronos.org/OpenGL-Refpages/es3.0/html/glCompressedTexImage2D.xhtml
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn upload(
    gles: &mut dyn GLES,
    shadow: &mut GLShadowState,
    mem: &Mem,
    format: PalettedTextureFormat,
    target: GLenum,
    level: GLint,
    width: GLsizei,
    height: GLsizei,
    border: GLint,
    image_size: GLsizei,
    data: ConstVoidPtr,
) -> Result<(), GLenum> {
    if target != gl::TEXTURE_2D {
        return Err(gl::INVALID_ENUM);
    }
    if border != 0 {
        return Err(gl::INVALID_OPERATION);
    }
    let size = usize::try_from(image_size).map_err(|_| gl::INVALID_VALUE)?;
    let (palette_size, entry_size, levels) =
        paletted_upload_layout(&format, width, height, level, size)?;
    preserve_texture_errors(gles, shadow);
    let mut max_size = 0;
    gles.GetIntegerv(gl::MAX_TEXTURE_SIZE, &mut max_size);
    if width > max_size || height > max_size {
        return Err(gl::INVALID_VALUE);
    }

    let mut unpack_buffer = 0;
    if gles.is_es3() {
        gles.GetIntegerv(gl3::PIXEL_UNPACK_BUFFER_BINDING, &mut unpack_buffer);
    }
    let payload = if unpack_buffer != 0 {
        let mut capacity = 0;
        gles.GetBufferParameteriv(gl3::PIXEL_UNPACK_BUFFER, gl3::BUFFER_SIZE, &mut capacity);
        let offset = i32::try_from(data.to_bits()).map_err(|_| gl::INVALID_OPERATION)?;
        if capacity < image_size || offset > capacity - image_size {
            return Err(gl::INVALID_OPERATION);
        }
        let ptr = gles.MapBufferRange(
            gl3::PIXEL_UNPACK_BUFFER,
            offset as _,
            image_size as _,
            gl3::MAP_READ_BIT,
        );
        if ptr.is_null() {
            return Err(gl::INVALID_OPERATION);
        }
        gles.BindBuffer(gl3::PIXEL_UNPACK_BUFFER, 0);
        Some(std::slice::from_raw_parts(ptr.cast::<u8>(), size))
    } else if data.is_null() {
        None
    } else {
        if data.to_bits() < mem.null_segment_size() {
            return Err(gl::INVALID_VALUE);
        }
        let bytes = mem.bytes_at(data.cast(), image_size as _);
        if bytes.len() != size {
            return Err(gl::INVALID_VALUE);
        }
        Some(bytes)
    };

    // Compressed uploads ignore the guest's row layout. Expanded host
    // uploads must instead read tightly packed rows, even at tiny mips.
    let mut unpack = [
        (gl::UNPACK_ALIGNMENT, 1, 0),
        (gl3::UNPACK_ROW_LENGTH, 0, 0),
        (gl3::UNPACK_SKIP_PIXELS, 0, 0),
        (gl3::UNPACK_SKIP_ROWS, 0, 0),
    ];
    let count = if gles.is_es3() { unpack.len() } else { 1 };
    let unpack = &mut unpack[..count];
    for (name, tight, old) in unpack.iter_mut() {
        gles.GetIntegerv(*name, old);
        if old != tight {
            gles.PixelStorei(*name, *tight);
        }
    }

    let texture = current_bound_texture(gles, target);
    let result = (|| {
        for (index, mip) in levels.iter().enumerate() {
            let pixels = payload
                .map(|bytes| {
                    expand_paletted_level(
                        &format,
                        entry_size,
                        &bytes[..palette_size],
                        &bytes[mip.indices.clone()],
                        mip,
                    )
                })
                .transpose()?;
            let level = index as GLint;
            gles.TexImage2D(
                target,
                level,
                format.palette_entry_format as GLint,
                mip.width,
                mip.height,
                0,
                format.palette_entry_format,
                format.palette_entry_type,
                pixels
                    .as_ref()
                    .map_or(std::ptr::null(), |v| v.as_ptr().cast()),
            );
            let error = gles.GetError();
            if error != gl::NO_ERROR {
                return Err(error);
            }
            if let Some(texture) = texture {
                shadow.forget_pvrtc_texture_level(target, texture, level);
                crate::gles::perf_overlay::record_gl_image_allocation(
                    shadow.resource_group_token,
                    target,
                    texture,
                    level,
                    mip.width as u64 * mip.height as u64 * entry_size as u64,
                );
            }
        }
        Ok(())
    })();

    for &(name, tight, old) in unpack.iter() {
        if old != tight {
            gles.PixelStorei(name, old);
        }
    }
    if unpack_buffer != 0 {
        gles.BindBuffer(gl3::PIXEL_UNPACK_BUFFER, unpack_buffer as _);
        if gles.UnmapBuffer(gl3::PIXEL_UNPACK_BUFFER) == gl::FALSE {
            return Err(gl::INVALID_OPERATION);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gles::GLvoid;

    #[derive(Default)]
    struct Driver {
        alignment: GLint,
        error: GLenum,
        fail_upload: bool,
        uploads: Vec<(GLint, GLsizei, GLsizei, Option<Vec<u8>>)>,
    }

    #[allow(non_snake_case)]
    impl GLES for Driver {
        unsafe fn GetIntegerv(&mut self, name: GLenum, value: *mut GLint) {
            *value = match name {
                gl::MAX_TEXTURE_SIZE => 4,
                gl::TEXTURE_BINDING_2D => 7,
                gl::UNPACK_ALIGNMENT => self.alignment,
                _ => panic!("unexpected query {name:#x}"),
            };
        }

        unsafe fn PixelStorei(&mut self, name: GLenum, value: GLint) {
            assert_eq!(name, gl::UNPACK_ALIGNMENT);
            self.alignment = value;
        }

        unsafe fn GetError(&mut self) -> GLenum {
            std::mem::take(&mut self.error)
        }

        unsafe fn TexImage2D(
            &mut self,
            target: GLenum,
            level: GLint,
            internal: GLint,
            width: GLsizei,
            height: GLsizei,
            border: GLint,
            format: GLenum,
            ty: GLenum,
            data: *const GLvoid,
        ) {
            assert_eq!((target, border, self.alignment), (gl::TEXTURE_2D, 0, 1));
            assert_eq!(internal as GLenum, format);
            assert_eq!((format, ty), (gl::RGBA, gl::UNSIGNED_SHORT_5_5_5_1));
            if self.fail_upload {
                self.error = gl::OUT_OF_MEMORY;
                return;
            }
            let bytes = (!data.is_null()).then(|| {
                std::slice::from_raw_parts(data.cast::<u8>(), (width * height * 2) as usize)
                    .to_vec()
            });
            self.uploads.push((level, width, height, bytes));
        }
    }

    #[test]
    fn rejected_uploads_preserve_all_texture_levels() {
        let mem = Mem::new();
        let mut driver = Driver::default();
        let mut shadow = GLShadowState::default();
        let target = gl::TEXTURE_2D;
        shadow.record_pvrtc_texture_level(target, 7, 0, 2, 2, gl::COMPRESSED_RGB_PVRTC_4BPPV1_IMG);
        for (w, h, level, size) in [
            (1, 1, 0, 32), // A full RGB5_A1 palette but no texel.
            (5, 1, -1, 36), // Base too large, smaller mip would fit.
            (1, 5, -1, 39),
            (2, 2, -1, 34), // Missing the last mip.
            (1, 1, -1, 34),
            (1, 1, 1, 33),
            (1, 1, i32::MIN, 33),
            (-1, 1, 0, 32),
            (1, 1, 0, -1),
        ] {
            let format = PalettedTextureFormat::get_info(gl::PALETTE4_RGB5_A1_OES).unwrap();
            let result = unsafe {
                upload(
                    &mut driver, &mut shadow, &mem, format, target, level, w, h, 0, size,
                    ConstVoidPtr::from_bits(u32::MAX),
                )
            };
            assert_eq!(result, Err(gl::INVALID_VALUE));
        }
        assert!(driver.uploads.is_empty());
        assert!(shadow.pvrtc_texture_level(target, 7, 0).is_some());
    }

    #[test]
    fn packed_mips_preserve_unpack_state_and_pending_errors() {
        let mut mem = Mem::new();
        mem.set_null_segment_size(0x1000);
        let data = mem.alloc(35);
        let bytes = mem.bytes_at_mut(data.cast(), 35);
        bytes[2..8].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        bytes[32..].copy_from_slice(&[0x12, 0x21, 0x3f]);
        let mut driver = Driver {
            alignment: 8,
            error: gl::INVALID_ENUM,
            ..Default::default()
        };
        let mut shadow = GLShadowState::default();
        let target = gl::TEXTURE_2D;
        for level in [0, 1] {
            shadow.record_pvrtc_texture_level(target, 7, level, 1, 1, gl::COMPRESSED_RGB_PVRTC_4BPPV1_IMG);
        }
        let send = |driver: &mut Driver, shadow: &mut GLShadowState, data| unsafe {
            let format = PalettedTextureFormat::get_info(gl::PALETTE4_RGB5_A1_OES).unwrap();
            upload(driver, shadow, &mem, format, target, -1, 2, 2, 0, 35, data)
        };
        driver.fail_upload = true;
        assert_eq!(send(&mut driver, &mut shadow, data.cast_const()), Err(gl::OUT_OF_MEMORY));
        assert_eq!(driver.alignment, 8);
        assert!(shadow.pvrtc_texture_level(target, 7, 0).is_some());
        assert_eq!(shadow.errors.pop_front(), Some(gl::INVALID_ENUM));
        driver.fail_upload = false;
        send(&mut driver, &mut shadow, data.cast_const()).unwrap();
        assert_eq!(driver.alignment, 8);
        assert_eq!(driver.uploads[0], (0, 2, 2, Some(vec![1, 2, 3, 4, 3, 4, 1, 2])));
        assert_eq!(driver.uploads[1], (1, 1, 1, Some(vec![5, 6])));
        for level in [0, 1] {
            assert!(shadow.pvrtc_texture_level(target, 7, level).is_none());
        }
        send(&mut driver, &mut shadow, ConstVoidPtr::null()).unwrap();
        assert_eq!(driver.uploads[2], (0, 2, 2, None));
        assert_eq!(driver.uploads[3], (1, 1, 1, None));
    }

    #[test]
    fn palette4_odd_rows_and_mips_use_high_nibbles_and_one_palette() {
        let format = PalettedTextureFormat::get_info(gl::PALETTE4_RGB8_OES).unwrap();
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
        let format = PalettedTextureFormat::get_info(gl::PALETTE4_RGBA8_OES).unwrap();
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
                Err(gl::INVALID_VALUE)
            ));
        }
    }

    #[test]
    fn palette8_single_texel_accepts_tight_and_legacy_word_padded_data() {
        let format = PalettedTextureFormat::get_info(gl::PALETTE8_RGBA8_OES).unwrap();
        let (palette_size, _, levels) =
            paletted_upload_layout(&format, 1, 1, 0, 1025).unwrap();
        assert_eq!(palette_size, 1024);
        assert_eq!(levels[0].indices, 1024..1025);
        let (_, _, padded) = paletted_upload_layout(&format, 1, 1, 0, 1028).unwrap();
        assert_eq!(padded[0].indices, 1024..1025);
        assert!(matches!(
            paletted_upload_layout(&format, 1, 1, 0, 1027),
            Err(gl::INVALID_VALUE)
        ));
    }
}

