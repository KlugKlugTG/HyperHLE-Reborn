/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Keeps the shaders and pipelines ANGLE compiled for the next launch.
//!
//! On iPhone OS, a shader is compiled for one known GPU. ANGLE has to
//! translate each GLSL program to SPIR-V and then have the Vulkan driver
//! compile a pipeline, which takes seconds for an app with a few hundred
//! shader combinations, and causes a hitch for each one first used during
//! gameplay. ANGLE can skip all of that work if the application stores the
//! results for it (Android does this for its own drivers, but not for a
//! bundled ANGLE):
//! <https://registry.khronos.org/EGL/extensions/ANDROID/EGL_ANDROID_blob_cache.txt>
//!
//! Without these callbacks ANGLE only has a 1 MiB cache in memory. See
//! `BlobCache` in <https://github.com/google/angle/blob/main/src/libANGLE/BlobCache.cpp>.
//!
//! ANGLE decides what a key means and checks what it gets back: its keys and
//! blobs cover the versions of ANGLE and the driver.

use crate::fastmap::FxHashMap;
use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};

const FILE_NAME: &str = "HyperHLE_shader_cache.bin";
const MAGIC: &[u8; 8] = b"HHLESC01";
/// Start over when the stored blobs take more space than this. They are also
/// kept in memory.
const MAX_LIVE_BYTES: usize = 32 * 1024 * 1024;
/// CRC-32 of the rest of the record, key length, value length.
const RECORD_HEADER_SIZE: usize = 12;

/// A map from key to blob, backed by a log file that new blobs are appended
/// to. A single file, because opening many small ones is slow on Android's
/// emulated storage.
struct Cache {
    blobs: FxHashMap<Box<[u8]>, Box<[u8]>>,
    live_bytes: usize,
    /// Writes happen on another thread, so they never delay a frame.
    writer: Option<Sender<Vec<u8>>>,
}

fn encode_record(key: &[u8], value: &[u8]) -> Vec<u8> {
    let mut record = Vec::with_capacity(RECORD_HEADER_SIZE + key.len() + value.len());
    record.extend_from_slice(&[0; 4]);
    record.extend_from_slice(&(key.len() as u32).to_le_bytes());
    record.extend_from_slice(&(value.len() as u32).to_le_bytes());
    record.extend_from_slice(key);
    record.extend_from_slice(value);
    let crc = crc32fast::hash(&record[4..]);
    record[..4].copy_from_slice(&crc.to_le_bytes());
    record
}

/// Split the first record off `data`. `None` if there is none, or if it is
/// damaged (e.g. the process was killed while writing it).
fn decode_record(data: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let field = |index: usize| -> Option<u32> {
        let bytes = data.get(index * 4..index * 4 + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().unwrap()))
    };
    let (crc, key_len, value_len) = (field(0)?, field(1)? as usize, field(2)? as usize);
    let key_end = RECORD_HEADER_SIZE.checked_add(key_len)?;
    let value_end = key_end.checked_add(value_len)?;
    let record = data.get(..value_end)?;
    if crc32fast::hash(&record[4..]) != crc {
        return None;
    }
    Some((
        &record[RECORD_HEADER_SIZE..key_end],
        &record[key_end..],
        &data[value_end..],
    ))
}

impl Cache {
    fn open(path: &Path) -> Cache {
        let mut cache = Cache {
            blobs: Default::default(),
            live_bytes: 0,
            writer: None,
        };
        let data = std::fs::read(path).unwrap_or_default();
        let mut intact = 0;
        if let Some(mut rest) = data.strip_prefix(MAGIC) {
            while let Some((key, value, next)) = decode_record(rest) {
                cache.insert(key, value);
                rest = next;
            }
            intact = data.len() - rest.len();
        }

        // Replaced blobs leave their old version in the file.
        let rewrite = intact != data.len()
            || data.is_empty()
            || cache.live_bytes > MAX_LIVE_BYTES
            || data.len() > cache.live_bytes * 2 + 1024 * 1024;
        if cache.live_bytes > MAX_LIVE_BYTES {
            cache.blobs.clear();
            cache.live_bytes = 0;
        }
        let file = if rewrite {
            cache.write_new_file(path)
        } else {
            std::fs::OpenOptions::new().append(true).open(path)
        };
        match file {
            Ok(file) => cache.start_writer(file),
            Err(e) => log!(
                "Warning: can't write {}: {}. Shaders will be compiled again on the next launch.",
                path.display(),
                e
            ),
        }
        cache
    }

    fn write_new_file(&self, path: &Path) -> std::io::Result<std::fs::File> {
        let mut data = MAGIC.to_vec();
        for (key, value) in &self.blobs {
            data.extend_from_slice(&encode_record(key, value));
        }
        // Do not lose the old file if this one can't be completed.
        let temporary_path = path.with_extension("tmp");
        std::fs::write(&temporary_path, data)?;
        std::fs::rename(&temporary_path, path)?;
        std::fs::OpenOptions::new().append(true).open(path)
    }

    fn start_writer(&mut self, mut file: std::fs::File) {
        let (sender, receiver) = channel::<Vec<u8>>();
        let spawned = std::thread::Builder::new()
            .name("shader-cache".to_string())
            .spawn(move || {
                for record in receiver {
                    if let Err(e) = file.write_all(&record) {
                        log!("Warning: can't write to the shader cache: {}", e);
                        return;
                    }
                }
            });
        if spawned.is_ok() {
            self.writer = Some(sender);
        }
    }

    fn insert(&mut self, key: &[u8], value: &[u8]) {
        self.live_bytes += key.len() + value.len();
        if let Some(old) = self.blobs.insert(key.into(), value.into()) {
            self.live_bytes -= key.len() + old.len();
        }
    }

    fn set(&mut self, key: &[u8], value: &[u8]) {
        if self.blobs.get(key).is_some_and(|old| **old == *value) {
            return;
        }
        self.insert(key, value);
        if let Some(writer) = &self.writer {
            // An error means that the thread gave up after a failed write.
            let _ = writer.send(encode_record(key, value));
        }
    }
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn lock_cache() -> MutexGuard<'static, Option<Cache>> {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `EGLsizeiANDROID` is `khronos_ssize_t`.
type Size = isize;
type SetBlobFunc = unsafe extern "C" fn(*const c_void, Size, *const c_void, Size);
type GetBlobFunc = unsafe extern "C" fn(*const c_void, Size, *mut c_void, Size) -> Size;

/// Safety: `data` must be valid for reads of `size` bytes.
unsafe fn blob<'a>(data: *const c_void, size: Size) -> Option<&'a [u8]> {
    if data.is_null() || size <= 0 || size > u32::MAX as Size {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(data.cast(), size as usize) })
}

/// May be called from any of ANGLE's threads.
unsafe extern "C" fn set_blob(
    key: *const c_void,
    key_size: Size,
    value: *const c_void,
    value_size: Size,
) {
    let (Some(key), Some(value)) = (unsafe { blob(key, key_size) }, unsafe {
        blob(value, value_size)
    }) else {
        return;
    };
    if let Some(cache) = lock_cache().as_mut() {
        cache.set(key, value);
    }
}

/// Returns the size of the stored blob, or 0 if there is none. The blob is only
/// copied if it fits.
unsafe extern "C" fn get_blob(
    key: *const c_void,
    key_size: Size,
    value: *mut c_void,
    value_size: Size,
) -> Size {
    let Some(key) = (unsafe { blob(key, key_size) }) else {
        return 0;
    };
    let cache = lock_cache();
    let Some(stored) = cache.as_ref().and_then(|cache| cache.blobs.get(key)) else {
        return 0;
    };
    if !value.is_null() && value_size >= stored.len() as Size {
        unsafe {
            std::ptr::copy_nonoverlapping(stored.as_ptr(), value.cast::<u8>(), stored.len());
        }
    }
    stored.len() as Size
}

/// Give ANGLE the cache. Call this for each new window, with a context current
/// and before anything is drawn. ANGLE forgets the callbacks with the display.
pub fn install(get_proc_address: impl Fn(&str) -> *const c_void) {
    let get_current_display = get_proc_address("eglGetCurrentDisplay");
    let set_blob_cache_funcs = get_proc_address("eglSetBlobCacheFuncsANDROID");
    if get_current_display.is_null() || set_blob_cache_funcs.is_null() {
        log!("ANGLE has no blob cache support; shaders are compiled again on each launch.");
        return;
    }

    {
        let mut cache = lock_cache();
        if cache.is_none() {
            let path: PathBuf = crate::paths::user_data_base_path().join(FILE_NAME);
            let opened = Cache::open(&path);
            log!(
                "Shader cache: {} entries ({} KiB) from earlier launches.",
                opened.blobs.len(),
                opened.live_bytes / 1024
            );
            *cache = Some(opened);
        }
    }

    // SAFETY: the signatures are those of the EGL specification and the
    // extension. The callbacks are valid for the lifetime of the process.
    unsafe {
        let get_current_display: unsafe extern "system" fn() -> *mut c_void =
            std::mem::transmute(get_current_display);
        let set_blob_cache_funcs: unsafe extern "system" fn(*mut c_void, SetBlobFunc, GetBlobFunc) =
            std::mem::transmute(set_blob_cache_funcs);
        let display = get_current_display();
        if !display.is_null() {
            set_blob_cache_funcs(display, set_blob, get_blob);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "hyperhle-shader-cache-{}-{}.bin",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// Wait for the writer thread by ending its channel.
    fn close(mut cache: Cache, path: &Path, expected_size: u64) {
        cache.writer = None;
        for _ in 0..500 {
            if std::fs::metadata(path).is_ok_and(|m| m.len() >= expected_size) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the shader cache was not written");
    }

    #[test]
    fn blobs_survive_reopening_and_the_last_value_wins() {
        let path = temporary_path("reopen");
        let mut cache = Cache::open(&path);
        cache.set(b"a", b"first");
        cache.set(b"b", b"other");
        cache.set(b"a", b"second");
        cache.set(b"a", b"second"); // unchanged: not written again
        let size = MAGIC.len()
            + encode_record(b"a", b"first").len()
            + encode_record(b"b", b"other").len()
            + encode_record(b"a", b"second").len();
        close(cache, &path, size as u64);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), size as u64);

        let cache = Cache::open(&path);
        assert_eq!(&*cache.blobs[&b"a"[..]], b"second");
        assert_eq!(&*cache.blobs[&b"b"[..]], b"other");
        assert_eq!(cache.live_bytes, 1 + 6 + 1 + 5);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_damaged_end_only_loses_the_damaged_record() {
        let path = temporary_path("damaged");
        let mut data = MAGIC.to_vec();
        data.extend(encode_record(b"good", b"value"));
        let mut damaged = encode_record(b"bad", b"value");
        *damaged.last_mut().unwrap() ^= 1;
        data.extend(&damaged);
        std::fs::write(&path, &data).unwrap();

        let mut cache = Cache::open(&path);
        assert_eq!(cache.blobs.len(), 1);
        // Later blobs must not end up behind the damaged record.
        cache.set(b"new", b"value");
        let size = MAGIC.len()
            + encode_record(b"good", b"value").len()
            + encode_record(b"new", b"value").len();
        close(cache, &path, size as u64);
        assert_eq!(Cache::open(&path).blobs.len(), 2);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_file_of_another_format_is_replaced() {
        let path = temporary_path("format");
        std::fs::write(&path, b"something else entirely").unwrap();
        assert!(Cache::open(&path).blobs.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), MAGIC);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn callbacks_follow_the_egl_contract() {
        let mut cache = Cache {
            blobs: Default::default(),
            live_bytes: 0,
            writer: None,
        };
        cache.set(b"key", b"blob");
        *lock_cache() = Some(cache);
        let key = b"key";
        let get = |key: &[u8], buffer: &mut [u8]| unsafe {
            get_blob(
                key.as_ptr().cast(),
                key.len() as Size,
                buffer.as_mut_ptr().cast(),
                buffer.len() as Size,
            )
        };
        let size = unsafe {
            get_blob(
                key.as_ptr().cast(),
                key.len() as Size,
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(size, 4);
        let mut small = [0u8; 3];
        assert_eq!(get(key, &mut small), 4);
        assert_eq!(small, [0; 3]);
        let mut buffer = [0u8; 5];
        assert_eq!(get(key, &mut buffer), 4);
        assert_eq!(&buffer, b"blob\0");
        assert_eq!(get(b"missing", &mut buffer), 0);
        *lock_cache() = None;
    }
}
