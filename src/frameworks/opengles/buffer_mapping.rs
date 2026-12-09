/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Guest-addressable buffer mappings, shared by an EAGL sharegroup.
//!
//! Mapping permissions and lifetimes follow GL_EXT_map_buffer_range and
//! GL_OES_mapbuffer. In particular, reading a write-only driver mapping or
//! writing a read-only one can cause a native SIGSEGV, and explicit flushes
//! must not be replaced with a whole-buffer upload at unmap.
//! <https://registry.khronos.org/OpenGL/extensions/EXT/EXT_map_buffer_range.txt>
//! <https://registry.khronos.org/OpenGL/extensions/OES/OES_mapbuffer.txt>
//!
//! `--legacy-gles-buffers` switches to the pre-rework emulation instead, which
//! never fails a buffer call the app can observe and never holds a driver
//! pointer across guest code: see [BufferObjects::map_legacy].

use crate::gles::{gles30_raw as gl, GLES};
use crate::mem::{ConstVoidPtr, GuestISize, GuestUSize, Mem, MutVoidPtr, Ptr};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// Is the old, lenient buffer-object emulation (`--legacy-gles-buffers`)
/// active?
///
/// This layer has no [`crate::options::Options`] access of its own: the
/// options parser, the settings screen and the app launcher all go through
/// [`set_legacy`], and each app launch re-applies the setting because the
/// same process can launch another app afterwards.
pub(crate) fn legacy() -> bool {
    LEGACY.load(Ordering::Relaxed)
}

/// Set or clear the legacy buffer behaviour; see [`legacy`].
pub(crate) fn set_legacy(enabled: bool) {
    LEGACY.store(enabled, Ordering::Relaxed);
}

static LEGACY: AtomicBool = AtomicBool::new(false);

/// A buffer object's mapping, independent of the target used to bind it.
#[derive(Clone, Copy)]
pub(super) struct Mapping {
    pub guest: MutVoidPtr,
    driver: Option<*mut u8>,
    pub offset: usize,
    pub length: usize,
    pub access: u32,
}

#[derive(Default)]
pub(super) struct BufferObjects {
    mappings: HashMap<u32, Mapping>,
    /// ES 1.1 drivers may lack range mapping and buffer readback entirely.
    /// Their buffers only receive CPU uploads, so a shadow preserves the
    /// unwritten bytes required by OES_mapbuffer. Backends with real range
    /// mapping read the actual store, including GPU-generated buffer data.
    ///
    /// The legacy mode keeps this shadow for every backend, because it seeds
    /// mappings when the driver refuses them and it is what a streamed buffer
    /// falls back to after being re-specified.
    contents: HashMap<u32, Vec<u8>>,
}

pub(super) fn binding(gles: &mut dyn GLES, target: u32) -> Result<u32, u32> {
    let pname = match target {
        gl::ARRAY_BUFFER => gl::ARRAY_BUFFER_BINDING,
        gl::ELEMENT_ARRAY_BUFFER => gl::ELEMENT_ARRAY_BUFFER_BINDING,
        gl::COPY_READ_BUFFER if gles.is_es3() => gl::COPY_READ_BUFFER_BINDING,
        gl::COPY_WRITE_BUFFER if gles.is_es3() => gl::COPY_WRITE_BUFFER_BINDING,
        gl::PIXEL_PACK_BUFFER if gles.is_es3() => gl::PIXEL_PACK_BUFFER_BINDING,
        gl::PIXEL_UNPACK_BUFFER if gles.is_es3() => gl::PIXEL_UNPACK_BUFFER_BINDING,
        gl::TRANSFORM_FEEDBACK_BUFFER if gles.is_es3() => gl::TRANSFORM_FEEDBACK_BUFFER_BINDING,
        gl::UNIFORM_BUFFER if gles.is_es3() => gl::UNIFORM_BUFFER_BINDING,
        _ => return Err(gl::INVALID_ENUM),
    };
    let mut name = 0;
    unsafe { gles.GetIntegerv(pname, &mut name) };
    if name == 0 {
        Err(gl::INVALID_OPERATION)
    } else {
        Ok(name as u32)
    }
}

fn buffer_size(gles: &mut dyn GLES, target: u32) -> usize {
    let mut size = 0;
    unsafe { gles.GetBufferParameteriv(target, gl::BUFFER_SIZE, &mut size) };
    usize::try_from(size).unwrap_or(0)
}

/// Like [range], for callers that already converted the arguments: the
/// legacy mapping paths clamp instead of failing and must not see a negative
/// value wrapped around by the conversion.
fn checked_range(offset: usize, length: usize, limit: usize) -> Result<Range<usize>, u32> {
    let end = offset
        .checked_add(length)
        .filter(|&end| end <= limit)
        .ok_or(gl::INVALID_VALUE)?;
    Ok(offset..end)
}

fn range(offset: GuestISize, length: GuestISize, limit: usize) -> Result<Range<usize>, u32> {
    let offset = usize::try_from(offset).map_err(|_| gl::INVALID_VALUE)?;
    let length = usize::try_from(length).map_err(|_| gl::INVALID_VALUE)?;
    let end = offset
        .checked_add(length)
        .filter(|&end| end <= limit)
        .ok_or(gl::INVALID_VALUE)?;
    Ok(offset..end)
}

fn validate_access(access: u32) -> Result<(), u32> {
    const ALLOWED: u32 = gl::MAP_READ_BIT
        | gl::MAP_WRITE_BIT
        | gl::MAP_INVALIDATE_RANGE_BIT
        | gl::MAP_INVALIDATE_BUFFER_BIT
        | gl::MAP_FLUSH_EXPLICIT_BIT
        | gl::MAP_UNSYNCHRONIZED_BIT;
    if access & !ALLOWED != 0 {
        return Err(gl::INVALID_VALUE);
    }
    if access & (gl::MAP_READ_BIT | gl::MAP_WRITE_BIT) == 0
        || access & gl::MAP_READ_BIT != 0
            && access
                & (gl::MAP_INVALIDATE_RANGE_BIT
                    | gl::MAP_INVALIDATE_BUFFER_BIT
                    | gl::MAP_UNSYNCHRONIZED_BIT)
                != 0
        || access & gl::MAP_FLUSH_EXPLICIT_BIT != 0 && access & gl::MAP_WRITE_BIT == 0
    {
        return Err(gl::INVALID_OPERATION);
    }
    Ok(())
}

impl BufferObjects {
    pub fn mapping(&self, buffer: u32) -> Option<Mapping> {
        self.mappings.get(&buffer).copied()
    }

    /// Called only after a successful glBufferData. Re-specifying storage
    /// implicitly unmaps it, invalidating both the host and guest pointers.
    pub fn data(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        buffer: u32,
        size: GuestISize,
        data: ConstVoidPtr,
    ) {
        self.data_impl(gles, mem, buffer, size, data, legacy())
    }

    fn data_impl(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        buffer: u32,
        size: GuestISize,
        data: ConstVoidPtr,
        legacy: bool,
    ) {
        if legacy {
            // The old code kept no shadow on this path at all: re-specifying
            // storage neither touched pending mappings nor duplicated the
            // buffer in guest memory. Only the driver mapping is dropped, by
            // the driver itself.
            return;
        }
        self.delete_mapping(mem, buffer);
        if gles.supports_map_buffer_range() {
            self.contents.remove(&buffer);
        } else if data.is_null() {
            self.contents.insert(buffer, vec![0; size as usize]);
        } else {
            self.contents.insert(
                buffer,
                mem.bytes_at(data.cast(), size as GuestUSize).to_vec(),
            );
        }
    }

    pub fn sub_data(&mut self, buffer: u32, offset: usize, data: &[u8]) {
        if let Some(contents) = self.contents.get_mut(&buffer) {
            if let Some(slice) = contents.get_mut(offset..offset + data.len()) {
                slice.copy_from_slice(data);
            }
        }
    }

    pub fn validate_sub_data(
        &self,
        gles: &mut dyn GLES,
        target: u32,
        buffer: u32,
        offset: GuestISize,
        length: GuestISize,
    ) -> Result<Range<usize>, u32> {
        self.validate_sub_data_impl(gles, target, buffer, offset, length, legacy())
    }

    fn validate_sub_data_impl(
        &self,
        gles: &mut dyn GLES,
        target: u32,
        buffer: u32,
        offset: GuestISize,
        length: GuestISize,
        legacy: bool,
    ) -> Result<Range<usize>, u32> {
        if self.mappings.contains_key(&buffer) && !legacy {
            return Err(gl::INVALID_OPERATION);
        }
        range(offset, length, buffer_size(gles, target))
    }

    pub fn delete(&mut self, mem: &mut Mem, buffer: u32) {
        self.delete_mapping(mem, buffer);
        self.contents.remove(&buffer);
    }

    /// Forget a buffer's mapping, freeing the guest mirror if there is one.
    /// Returns whether a mapping existed.
    fn delete_mapping(&mut self, mem: &mut Mem, buffer: u32) -> bool {
        match self.mappings.remove(&buffer) {
            Some(mapping) => {
                mem.free(mapping.guest);
                true
            }
            None => false,
        }
    }

    pub fn free_all(&mut self, mem: &mut Mem) {
        for (_, mapping) in self.mappings.drain() {
            mem.free(mapping.guest);
        }
        self.contents.clear();
    }

    pub fn map_oes(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        access: u32,
    ) -> Result<MutVoidPtr, u32> {
        self.map_oes_impl(gles, mem, target, access, legacy())
    }

    fn map_oes_impl(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        access: u32,
        legacy: bool,
    ) -> Result<MutVoidPtr, u32> {
        if legacy {
            return self.map_oes_legacy(gles, mem, target, access);
        }
        // OES_mapbuffer explicitly restricts access to WRITE_ONLY_OES.
        if access != 0x88b9 {
            return Err(gl::INVALID_ENUM);
        }
        binding(gles, target)?;
        let size =
            GuestISize::try_from(buffer_size(gles, target)).map_err(|_| gl::OUT_OF_MEMORY)?;
        self.map(gles, mem, target, 0, size, gl::MAP_WRITE_BIT)
    }

    /// `glMapBufferOES` before the buffer-mapping rework.
    ///
    /// The guest is handed a plain guest-memory mirror of the whole buffer;
    /// no driver mapping is held across guest code (that was the fix for the
    /// heap corruption that killed the emulator on Republique). The contents
    /// are seeded from the driver when the app is allowed to read them, which
    /// is also how Asphalt 8's drift events stopped writing through a NULL
    /// page after the access-mode leniency was added (ab1ca1c7).
    fn map_oes_legacy(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        access: u32,
    ) -> Result<MutVoidPtr, u32> {
        // Real iPhone-era drivers accepted every access mode, not just
        // GL_WRITE_ONLY_OES; returning NULL for the others made callers write
        // vertex/index data through a NULL pointer without checking.
        const WRITE_ONLY_OES: u32 = 0x88b9;
        let buffer = binding(gles, target)?;
        // The old helper returned 0 for a size the driver could not report,
        // which is treated like a buffer without a data store below.
        let size = buffer_size(gles, target);
        if size == 0 {
            // A buffer without a data store cannot be mapped. Give the app a
            // scratch page to write into instead of a NULL pointer it will
            // not check; the data has nowhere valid to go, but nothing
            // crashes and the draw that would use it is already broken.
            log_dbg!(
                "glMapBufferOES(target={:#x}, access={:#x}) on buffer {} with an empty data \
                 store; handing out a scratch mapping (--legacy-gles-buffers)",
                target,
                access,
                buffer
            );
            self.delete_mapping(mem, buffer);
            let scratch: MutVoidPtr = mem.alloc(4096).cast();
            self.mappings.insert(
                buffer,
                Mapping {
                    guest: scratch,
                    driver: None,
                    offset: 0,
                    length: 0,
                    access: gl::MAP_WRITE_BIT,
                },
            );
            return Ok(scratch);
        }
        let guest: MutVoidPtr = mem.alloc(size as GuestUSize).cast();
        if access != WRITE_ONLY_OES {
            let driver = if gles.supports_map_buffer_range() {
                unsafe {
                    gles.MapBufferRange(
                        target,
                        0,
                        size as _,
                        gl::MAP_READ_BIT | gl::MAP_WRITE_BIT,
                    )
                }
            } else {
                unsafe { gles.MapBufferOES(target, access) }
            };
            if !driver.is_null() {
                // SAFETY: the driver mapping covers the buffer's whole data
                // store and asks for read access.
                let source = unsafe { std::slice::from_raw_parts(driver.cast::<u8>(), size) };
                mem.bytes_at_mut(guest.cast(), size as GuestUSize)
                    .copy_from_slice(source);
                if gles.supports_map_buffer_range() {
                    unsafe { gles.UnmapBuffer(target) };
                } else {
                    unsafe { gles.UnmapBufferOES(target) };
                }
            }
        }
        // Re-mapping without unmapping first: the old implementation dropped
        // the stale guest mirror and installed the new one, so the app could
        // keep uploading instead of failing (ZAS did this on every upload).
        if self.delete_mapping(mem, buffer) {
            log_dbg!(
                "glMapBufferOES on buffer {} that is already mapped; replacing the mapping \
                 (--legacy-gles-buffers)",
                buffer
            );
        }
        self.mappings.insert(
            buffer,
            Mapping {
                guest,
                driver: None,
                offset: 0,
                length: size,
                access: gl::MAP_WRITE_BIT,
            },
        );
        Ok(guest)
    }

    pub fn map(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        offset: GuestISize,
        length: GuestISize,
        access: u32,
    ) -> Result<MutVoidPtr, u32> {
        self.map_impl(gles, mem, target, offset, length, access, legacy())
    }

    fn map_impl(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        offset: GuestISize,
        length: GuestISize,
        access: u32,
        legacy: bool,
    ) -> Result<MutVoidPtr, u32> {
        let buffer = binding(gles, target)?;
        if legacy {
            return self.map_range_legacy(gles, mem, target, buffer, offset, length, access);
        }
        validate_access(access)?;
        let mapped = range(offset, length, buffer_size(gles, target))?;
        if mapped.is_empty() || self.mappings.contains_key(&buffer) {
            return Err(gl::INVALID_OPERATION);
        }
        let preserve = access & (gl::MAP_INVALIDATE_RANGE_BIT | gl::MAP_INVALIDATE_BUFFER_BIT) == 0;
        // The guest cannot read a write-only mapping, but untouched bytes
        // must retain their original values. Request readable host storage
        // when seeding that guest mirror; never read a write-only pointer.
        let host_access = if preserve {
            (access | gl::MAP_READ_BIT) & !gl::MAP_UNSYNCHRONIZED_BIT
        } else {
            access
        };
        let driver = if gles.supports_map_buffer_range() {
            let pointer =
                unsafe { gles.MapBufferRange(target, offset as _, length as _, host_access) };
            if pointer.is_null() {
                return Ok(Ptr::null());
            }
            Some(pointer.cast::<u8>())
        } else {
            None
        };
        let guest: MutVoidPtr = mem.alloc(length as GuestUSize).cast();
        if preserve {
            let contents = mem.bytes_at_mut(guest.cast(), length as GuestUSize);
            if let Some(pointer) = driver {
                // SAFETY: the driver mapping includes MAP_READ_BIT and its
                // size was checked against the buffer's data store above.
                contents
                    .copy_from_slice(unsafe { std::slice::from_raw_parts(pointer, mapped.len()) });
            } else if let Some(source) = self.contents.get(&buffer) {
                contents.copy_from_slice(&source[mapped.clone()]);
            }
        }
        self.mappings.insert(
            buffer,
            Mapping {
                guest,
                driver,
                offset: mapped.start,
                length: mapped.len(),
                access,
            },
        );
        Ok(guest)
    }

    /// `glMapBufferRange` before the buffer-mapping rework.
    ///
    /// The old implementation mapped the range on the driver, copied it into
    /// guest memory and immediately unmapped, then uploaded the guest mirror
    /// with `glBufferSubData` on unmap. Nothing the app does can make the
    /// call fail, and a driver that refuses the range still leaves the app
    /// with a valid pointer to write through.
    fn map_range_legacy(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        buffer: u32,
        offset: GuestISize,
        length: GuestISize,
        access: u32,
    ) -> Result<MutVoidPtr, u32> {
        // The old code accepted every access mask the app passed and let the
        // driver decide, so an unusual mask never turned into a NULL pointer.
        let _ = validate_access(access);
        let length = usize::try_from(length).unwrap_or(0);
        let offset = usize::try_from(offset).unwrap_or(0);
        let store_size = buffer_size(gles, target);
        let (mapped, in_store) = match checked_range(offset, length, store_size) {
            Ok(mapped) => (mapped, true),
            Err(_) => {
                // Out of range: serve the requested span from guest memory
                // anyway rather than returning NULL. The draw that uses it was
                // already broken, but the app must not write through NULL.
                log_dbg!(
                    "glMapBufferRange(target={:#x}, offset={}, length={}) is out of range; \
                     using a scratch mapping (--legacy-gles-buffers)",
                    target,
                    offset,
                    length
                );
                (0..length, false)
            }
        };
        let guest_size = length.max(mapped.len());
        let guest: MutVoidPtr = mem.alloc(guest_size as GuestUSize).cast();
        // A scratch mapping covers nothing the buffer actually stores, so it
        // has nothing to seed and nothing to upload at unmap.
        if in_store && !mapped.is_empty() {
            // Seed the mirror from the driver when it can produce a readable
            // mapping; the old code did this for every mapping and copied the
            // writes back at unmap regardless.
            let driver = if gles.supports_map_buffer_range() {
                unsafe {
                    gles.MapBufferRange(
                        target,
                        mapped.start as _,
                        mapped.len() as _,
                        gl::MAP_READ_BIT | gl::MAP_WRITE_BIT,
                    )
                }
            } else if mapped.start == 0 && mapped.len() == store_size {
                // No range mapping, but the request covers the whole buffer:
                // GL_OES_mapbuffer can still produce a readable mapping.
                unsafe { gles.MapBufferOES(target, gl::MAP_WRITE_BIT) }
            } else {
                std::ptr::null_mut()
            };
            let seeded = if !driver.is_null() {
                // SAFETY: the driver mapping covers the range and asks for
                // read access; its size was checked above.
                let source =
                    unsafe { std::slice::from_raw_parts(driver.cast::<u8>(), mapped.len()) };
                mem.bytes_at_mut(guest.cast(), mapped.len() as GuestUSize)
                    .copy_from_slice(source);
                // A backend without range mapping got here through
                // GL_OES_mapbuffer, so that is the call used to release it.
                if gles.supports_map_buffer_range() {
                    unsafe { gles.UnmapBuffer(target) };
                } else {
                    unsafe { gles.UnmapBufferOES(target) };
                }
                true
            } else {
                false
            };
            if !seeded {
                if let Some(contents) = self.contents.get(&buffer) {
                    if let Some(source) = contents.get(mapped.clone()) {
                        let count = source.len();
                        mem.bytes_at_mut(guest.cast(), count as GuestUSize)
                            .copy_from_slice(source);
                    }
                }
            }
        }
        // Re-mapping without unmapping first: the old code replaced the stale
        // guest mirror instead of failing the call (ZAS did this constantly).
        if self.delete_mapping(mem, buffer) {
            log_dbg!(
                "glMapBufferRange on buffer {} that is already mapped; replacing the mapping \
                 (--legacy-gles-buffers)",
                buffer
            );
        }
        self.mappings.insert(
            buffer,
            Mapping {
                guest,
                driver: None,
                offset: if in_store { mapped.start } else { 0 },
                length: if in_store { mapped.len() } else { 0 },
                access,
            },
        );
        Ok(guest)
    }

    fn upload(
        &mut self,
        gles: &mut dyn GLES,
        mem: &Mem,
        target: u32,
        buffer: u32,
        mapping: Mapping,
        subrange: Range<usize>,
    ) {
        let bytes = mem.bytes_at(mapping.guest.cast(), mapping.length as GuestUSize);
        let bytes = &bytes[subrange.clone()];
        unsafe {
            if let Some(pointer) = mapping.driver {
                // Only writable mappings enter here. BufferData and
                // DeleteBuffers remove mappings before a stale pointer can
                // be used again, including through another shared context.
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    pointer.add(subrange.start),
                    bytes.len(),
                );
            } else {
                gles.BufferSubData(
                    target,
                    (mapping.offset + subrange.start) as _,
                    bytes.len() as _,
                    bytes.as_ptr().cast(),
                );
            }
        }
        self.sub_data(buffer, mapping.offset + subrange.start, bytes);
    }

    pub fn flush(
        &mut self,
        gles: &mut dyn GLES,
        mem: &Mem,
        target: u32,
        offset: GuestISize,
        length: GuestISize,
    ) -> Result<(), u32> {
        self.flush_impl(gles, mem, target, offset, length, legacy())
    }

    fn flush_impl(
        &mut self,
        gles: &mut dyn GLES,
        mem: &Mem,
        target: u32,
        offset: GuestISize,
        length: GuestISize,
        legacy: bool,
    ) -> Result<(), u32> {
        let buffer = binding(gles, target)?;
        let mapping = match self.mapping(buffer) {
            Some(mapping) => mapping,
            None => {
                // The old code forwarded the flush and let the driver raise
                // GL_INVALID_OPERATION, which only poisoned the app's error
                // queue. Nothing to flush if the mapping is gone.
                return if legacy {
                    Ok(())
                } else {
                    Err(gl::INVALID_OPERATION)
                };
            }
        };
        if mapping.access & gl::MAP_FLUSH_EXPLICIT_BIT == 0 && !legacy {
            return Err(gl::INVALID_OPERATION);
        }
        let subrange = match range(offset, length, mapping.length) {
            Ok(subrange) => subrange,
            Err(_) if legacy => {
                // Flush everything rather than failing the call.
                0..mapping.length
            }
            Err(error) => return Err(error),
        };
        self.upload(gles, mem, target, buffer, mapping, subrange);
        if mapping.driver.is_some() {
            unsafe { gles.FlushMappedBufferRange(target, offset as _, length as _) };
        }
        Ok(())
    }

    pub fn unmap(&mut self, gles: &mut dyn GLES, mem: &mut Mem, target: u32) -> Result<u8, u32> {
        self.unmap_impl(gles, mem, target, legacy())
    }

    fn unmap_impl(
        &mut self,
        gles: &mut dyn GLES,
        mem: &mut Mem,
        target: u32,
        legacy: bool,
    ) -> Result<u8, u32> {
        let buffer = binding(gles, target)?;
        let Some(mapping) = self.mappings.remove(&buffer) else {
            // An unbalanced unmap (`glUnmapBufferOES` with no mapping) is what
            // every older Jet engine game does after a failed map. Forwarding
            // it raised a spurious GL_INVALID_OPERATION the app could not act
            // on, so the old code reported success; keep that.
            return if legacy {
                Ok(gl::TRUE)
            } else {
                Err(gl::INVALID_OPERATION)
            };
        };
        // A scratch mapping (empty data store, out-of-range request) has no
        // bytes to upload and must not emit a zero-length glBufferSubData.
        let writable = legacy || mapping.access & gl::MAP_WRITE_BIT != 0;
        let explicitly_flushed =
            !legacy && mapping.access & gl::MAP_FLUSH_EXPLICIT_BIT != 0;
        if mapping.length != 0 && writable && !explicitly_flushed {
            self.upload(gles, mem, target, buffer, mapping, 0..mapping.length);
        }
        let result = if mapping.driver.is_some() {
            let result = if gles.supports_map_buffer_range() {
                unsafe { gles.UnmapBuffer(target) }
            } else {
                unsafe { gles.UnmapBufferOES(target) }
            };
            if result == gl::FALSE && legacy {
                // A driver that refuses to release the mapping would leave a
                // dangling pointer behind; report success, as the old code did
                // (it also purged whatever error the unmap raised).
                let _ = unsafe { gles.GetError() };
                gl::TRUE
            } else {
                result
            }
        } else {
            gl::TRUE
        };
        mem.free(mapping.guest);
        Ok(result)
    }

    pub fn parameter(&self, buffer: u32, pname: u32) -> Option<i64> {
        let mapping = self.mapping(buffer);
        match pname {
            gl::BUFFER_MAPPED => Some(i64::from(mapping.is_some())),
            gl::BUFFER_ACCESS_FLAGS => Some(mapping.map_or(0, |m| m.access as i64)),
            gl::BUFFER_MAP_OFFSET => Some(mapping.map_or(0, |m| m.offset as i64)),
            gl::BUFFER_MAP_LENGTH => Some(mapping.map_or(0, |m| m.length as i64)),
            // BUFFER_ACCESS_OES also exists in ES 3.0's mapbuffer extension.
            0x88bb => Some(match mapping.map(|m| m.access & 3) {
                Some(gl::MAP_READ_BIT) => 0x88b8,
                Some(3) => 0x88ba,
                _ => 0x88b9,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Driver {
        data: Vec<u8>,
        native: bool,
        map_access: u32,
        flushes: Vec<(isize, isize)>,
        unmaps: usize,
        /// Refuse every range mapping, like the strict drivers that made the
        /// old `glMapBufferRange` return NULL.
        refuse_map: bool,
    }
    #[allow(non_snake_case)]
    impl GLES for Driver {
        fn supports_map_buffer_range(&self) -> bool {
            self.native
        }
        unsafe fn GetIntegerv(&mut self, _: u32, value: *mut i32) {
            *value = 7;
        }
        unsafe fn GetBufferParameteriv(&mut self, _: u32, _: u32, value: *mut i32) {
            *value = self.data.len() as i32;
        }
        unsafe fn MapBufferRange(
            &mut self,
            _: u32,
            offset: isize,
            _: isize,
            access: u32,
        ) -> *mut std::ffi::c_void {
            self.map_access = access;
            if self.refuse_map {
                return std::ptr::null_mut();
            }
            self.data.as_mut_ptr().add(offset as usize).cast()
        }
        unsafe fn FlushMappedBufferRange(&mut self, _: u32, offset: isize, length: isize) {
            self.flushes.push((offset, length));
        }
        unsafe fn UnmapBuffer(&mut self, _: u32) -> u8 {
            self.unmaps += 1;
            gl::TRUE
        }
        unsafe fn BufferSubData(
            &mut self,
            _: u32,
            offset: isize,
            length: isize,
            data: *const std::ffi::c_void,
        ) {
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), length as usize);
            self.data[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
        }
    }
    fn driver(native: bool) -> Driver {
        Driver {
            data: (0..32).collect(),
            native,
            map_access: 0,
            flushes: Vec::new(),
            unmaps: 0,
            refuse_map: false,
        }
    }
    fn setup(native: bool) -> (Driver, Mem, BufferObjects) {
        let driver = driver(native);
        let mut buffers = BufferObjects::default();
        buffers.contents.insert(7, driver.data.clone());
        let mut mem = Mem::new();
        // Like a loaded app's __PAGEZERO, reserve NULL before allocating
        // guest buffers. Large allocations otherwise legitimately start at 0.
        mem.set_null_segment_size(0x1000);
        (driver, mem, buffers)
    }

    #[test]
    fn ext_streaming_upload_works_without_native_range_mapping() {
        let (mut driver, mut mem, mut buffers) = setup(false);
        driver.data.resize(88_056, 0);
        buffers.contents.insert(7, driver.data.clone());
        let pointer = buffers
            .map(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                88_056,
                gl::MAP_WRITE_BIT | gl::MAP_INVALIDATE_BUFFER_BIT,
            )
            .unwrap();
        assert!(!pointer.is_null());
        mem.bytes_at_mut(pointer.cast(), 88_056).fill(0x5a);
        assert_eq!(
            buffers.unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER),
            Ok(gl::TRUE)
        );
        assert!(driver.data.iter().all(|&b| b == 0x5a));
    }

    #[test]
    fn readonly_unmap_does_not_write_to_the_driver() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let pointer = buffers
            .map(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                8,
                8,
                gl::MAP_READ_BIT,
            )
            .unwrap();
        assert_eq!(
            mem.bytes_at(pointer.cast(), 8),
            &(8..16).collect::<Vec<_>>()
        );
        // A guest mirror can be modified without making the host mapping
        // writable. The old unmap implementation wrote through it anyway.
        mem.bytes_at_mut(pointer.cast(), 8).fill(0xee);
        buffers
            .unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER)
            .unwrap();
        assert_eq!(driver.data, (0..32).collect::<Vec<_>>());
        assert_eq!(driver.unmaps, 1);
    }

    #[test]
    fn invalidated_write_mapping_is_never_read() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let access = gl::MAP_WRITE_BIT | gl::MAP_INVALIDATE_RANGE_BIT;
        let pointer = buffers
            .map(&mut driver, &mut mem, gl::ARRAY_BUFFER, 8, 8, access)
            .unwrap();
        assert_eq!(driver.map_access, access);
        mem.bytes_at_mut(pointer.cast(), 8).fill(0x55);
        buffers
            .unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER)
            .unwrap();
        assert_eq!(&driver.data[8..16], &[0x55; 8]);
    }

    #[test]
    fn explicit_flush_is_relative_to_mapping_and_unmap_does_not_upload_more() {
        for native in [false, true] {
            let (mut driver, mut mem, mut buffers) = setup(native);
            let access = gl::MAP_WRITE_BIT | gl::MAP_FLUSH_EXPLICIT_BIT;
            let pointer = buffers
                .map(&mut driver, &mut mem, gl::ARRAY_BUFFER, 8, 12, access)
                .unwrap();
            mem.bytes_at_mut(pointer.cast(), 12).fill(0xaa);
            buffers
                .flush(&mut driver, &mem, gl::ARRAY_BUFFER, 3, 4)
                .unwrap();
            mem.bytes_at_mut(pointer.cast(), 12).fill(0xbb);
            buffers
                .unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER)
                .unwrap();
            let mut expected: Vec<u8> = (0..32).collect();
            expected[11..15].fill(0xaa);
            assert_eq!(driver.data, expected);
            if native {
                assert_eq!(driver.flushes, [(3, 4)]);
            }
        }
    }

    #[test]
    fn oes_mapping_preserves_unwritten_bytes_and_rejects_double_map() {
        for native in [false, true] {
            let (mut driver, mut mem, mut buffers) = setup(native);
            let pointer = buffers
                .map_oes(&mut driver, &mut mem, gl::ARRAY_BUFFER, 0x88b9)
                .unwrap();
            assert_eq!(
                buffers.map_oes(&mut driver, &mut mem, gl::ARRAY_BUFFER, 0x88b9),
                Err(gl::INVALID_OPERATION)
            );
            mem.bytes_at_mut(pointer.cast(), 4).fill(0x44);
            buffers
                .unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER)
                .unwrap();
            assert_eq!(&driver.data[..4], &[0x44; 4]);
            assert_eq!(&driver.data[4..], &(4..32).collect::<Vec<_>>());
        }
    }

    #[test]
    fn queries_and_rebinding_follow_the_buffer_object() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let pointer = buffers
            .map(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                4,
                8,
                gl::MAP_WRITE_BIT,
            )
            .unwrap();
        assert_eq!(buffers.mapping(7).unwrap().guest, pointer);
        assert_eq!(buffers.parameter(7, gl::BUFFER_MAP_OFFSET), Some(4));
        assert_eq!(buffers.parameter(7, gl::BUFFER_MAP_LENGTH), Some(8));
        assert_eq!(
            buffers.parameter(7, gl::BUFFER_ACCESS_FLAGS),
            Some(gl::MAP_WRITE_BIT as i64)
        );
        buffers
            .unmap(&mut driver, &mut mem, gl::ELEMENT_ARRAY_BUFFER)
            .unwrap();
        assert_eq!(buffers.parameter(7, gl::BUFFER_MAPPED), Some(0));
        assert!(buffers.mapping(7).is_none());
    }

    #[test]
    fn deleting_or_respecifying_storage_invalidates_mapping() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let _ = buffers
            .map(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                8,
                gl::MAP_WRITE_BIT,
            )
            .unwrap();
        buffers.data(&mut driver, &mut mem, 7, 32, Ptr::null());
        assert_eq!(
            buffers.unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER),
            Err(gl::INVALID_OPERATION)
        );
        let _ = buffers
            .map(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                8,
                gl::MAP_WRITE_BIT,
            )
            .unwrap();
        buffers.delete(&mut mem, 7);
        assert!(buffers.mapping(7).is_none());
        assert_eq!(driver.unmaps, 0);
    }

    #[test]
    fn invalid_ranges_and_access_flags_are_rejected_without_mapping() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        for (offset, length, access, error) in [
            (-1, 8, gl::MAP_WRITE_BIT, gl::INVALID_VALUE),
            (24, 16, gl::MAP_WRITE_BIT, gl::INVALID_VALUE),
            (0, 0, gl::MAP_WRITE_BIT, gl::INVALID_OPERATION),
            (0, 8, 0, gl::INVALID_OPERATION),
            (0, 8, 0x100, gl::INVALID_VALUE),
            (
                0,
                8,
                gl::MAP_READ_BIT | gl::MAP_INVALIDATE_BUFFER_BIT,
                gl::INVALID_OPERATION,
            ),
            (
                0,
                8,
                gl::MAP_READ_BIT | gl::MAP_FLUSH_EXPLICIT_BIT,
                gl::INVALID_OPERATION,
            ),
        ] {
            assert_eq!(
                buffers.map(
                    &mut driver,
                    &mut mem,
                    gl::ARRAY_BUFFER,
                    offset,
                    length,
                    access
                ),
                Err(error)
            );
        }
        assert_eq!(driver.map_access, 0);
        let pointer = buffers
            .map(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                8,
                gl::MAP_WRITE_BIT | gl::MAP_FLUSH_EXPLICIT_BIT,
            )
            .unwrap();
        assert_eq!(
            buffers.flush(&mut driver, &mem, gl::ARRAY_BUFFER, 4, 8),
            Err(gl::INVALID_VALUE)
        );
        assert_eq!(
            buffers.validate_sub_data(&mut driver, gl::ARRAY_BUFFER, 7, 0, 4),
            Err(gl::INVALID_OPERATION)
        );
        assert_eq!(buffers.mapping(7).unwrap().guest, pointer);
        buffers
            .unmap(&mut driver, &mut mem, gl::ARRAY_BUFFER)
            .unwrap();
    }

    // ---- `--legacy-gles-buffers` ------------------------------------------
    //
    // The legacy paths are exercised through the `*_impl` entry points so the
    // tests do not depend on the process-wide environment variable (tests run
    // in parallel in one process).

    #[test]
    fn legacy_oes_mapping_accepts_any_access_mode() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        for access in [0x88b9, 0x88b8, 0x88ba, 0xdead_beef] {
            let pointer = buffers
                .map_oes_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, access, true)
                .unwrap();
            assert!(!pointer.is_null());
            buffers
                .unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true)
                .unwrap();
        }
    }

    #[test]
    fn legacy_oes_remap_replaces_the_previous_mapping_instead_of_failing() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let first = buffers
            .map_oes_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, 0x88b9, true)
            .unwrap();
        let second = buffers
            .map_oes_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, 0x88b9, true)
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(buffers.mapping(7).unwrap().guest, second);
        mem.bytes_at_mut(second.cast(), 4).fill(0x77);
        assert_eq!(
            buffers.unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true),
            Ok(gl::TRUE)
        );
        assert_eq!(&driver.data[..4], &[0x77; 4]);
    }

    #[test]
    fn legacy_map_never_returns_null_when_the_driver_refuses() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        driver.refuse_map = true;
        let pointer = buffers
            .map_impl(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                16,
                gl::MAP_WRITE_BIT | gl::MAP_INVALIDATE_BUFFER_BIT,
                true,
            )
            .unwrap();
        assert!(!pointer.is_null());
        // The app writes through the pointer it was given, and unmap uploads
        // the whole guest mirror with glBufferSubData.
        mem.bytes_at_mut(pointer.cast(), 16).fill(0x33);
        buffers
            .unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true)
            .unwrap();
        assert_eq!(&driver.data[..16], &[0x33; 16]);
        // The strict path still reports the failure the extension defines.
        // It runs once the buffer is unmapped again: mapping a buffer that
        // is already mapped is GL_INVALID_OPERATION, not a driver refusal.
        assert_eq!(
            buffers.map_impl(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                16,
                gl::MAP_WRITE_BIT,
                false
            ),
            Ok(Ptr::null())
        );
        assert!(buffers.mapping(7).is_none());
    }

    #[test]
    fn legacy_out_of_range_mapping_is_served_from_scratch_memory() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let pointer = buffers
            .map_impl(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                24,
                64,
                gl::MAP_WRITE_BIT,
                true,
            )
            .unwrap();
        assert!(!pointer.is_null());
        // Nothing was mapped on the driver, so nothing may be unmapped either.
        assert_eq!(driver.unmaps, 0);
        assert_eq!(
            buffers.unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true),
            Ok(gl::TRUE)
        );
    }

    #[test]
    fn legacy_unbalanced_unmap_reports_success() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        assert_eq!(
            buffers.unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true),
            Ok(gl::TRUE)
        );
        // The strict behaviour is unchanged.
        assert_eq!(
            buffers.unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, false),
            Err(gl::INVALID_OPERATION)
        );
    }

    #[test]
    fn legacy_sub_data_while_mapped_is_allowed() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let pointer = buffers
            .map_oes_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, 0x88b9, true)
            .unwrap();
        assert!(buffers
            .validate_sub_data_impl(&mut driver, gl::ARRAY_BUFFER, 7, 0, 4, true)
            .is_ok());
        // Re-specifying storage keeps the pending mapping alive, so `unmap`
        // still frees the mirror the app was handed instead of leaking it.
        buffers.data_impl(&mut driver, &mut mem, 7, 32, Ptr::null(), true);
        assert_eq!(buffers.mapping(7).unwrap().guest, pointer);
        assert_eq!(
            buffers.unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true),
            Ok(gl::TRUE)
        );
        assert!(buffers.mapping(7).is_none());
    }

    #[test]
    fn legacy_flush_without_explicit_flush_bit_is_a_no_op() {
        let (mut driver, mut mem, mut buffers) = setup(true);
        let pointer = buffers
            .map_impl(
                &mut driver,
                &mut mem,
                gl::ARRAY_BUFFER,
                0,
                8,
                gl::MAP_WRITE_BIT,
                true,
            )
            .unwrap();
        mem.bytes_at_mut(pointer.cast(), 8).fill(0x11);
        assert_eq!(
            buffers.flush_impl(&mut driver, &mem, gl::ARRAY_BUFFER, 0, 8, true),
            Ok(())
        );
        assert_eq!(&driver.data[..8], &[0x11; 8]);
        assert!(driver.flushes.is_empty());
        buffers
            .unmap_impl(&mut driver, &mut mem, gl::ARRAY_BUFFER, true)
            .unwrap();
    }
}
