/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The photos of players and posts, and the one that the player wants to
//! send. All are WebP on the server, which makes them small:
//! <https://developers.google.com/speed/webp/docs/api>

use super::super::canvas::{Canvas, Picture};
use super::super::sync;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The number of the one that the player has chosen.
pub(super) const CHOSEN: &str = "chosen";
/// What the server accepts.
const MOST_BYTES: usize = 300 * 1024;
const MOST_SIDE: u32 = 2048;
/// How many are kept in memory, and on the disk.
const MOST_LOADED: usize = 60;
const MOST_SAVED: usize = 300;

const RETRY: Duration = Duration::from_secs(10);

enum State {
    Waiting,
    Loaded(Arc<Picture>),
    /// It's gone, can't be shown, or the connection broke. It's asked for
    /// again after a while.
    Failed(Instant),
}

#[derive(Default)]
struct Pictures {
    known: HashMap<String, State>,
    /// From old to new.
    order: Vec<String>,
    queue: Vec<String>,
    is_working: bool,
    /// Those that came since the last question.
    new: Vec<String>,
    chosen: Option<Arc<Picture>>,
}

static PICTURES: Mutex<Option<Pictures>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Pictures) -> R) -> R {
    let mut pictures = PICTURES.lock().unwrap_or_else(|e| e.into_inner());
    f(pictures.get_or_insert_with(Pictures::default))
}

/// Returns a photo, or asks for it. [take_new] tells when it's there.
pub(super) fn get(id: &str) -> Option<Arc<Picture>> {
    let must_start = with(|pictures| {
        if id == CHOSEN {
            return Err(pictures.chosen.clone());
        }
        match pictures.known.get(id) {
            Some(State::Loaded(picture)) => return Err(Some(picture.clone())),
            Some(State::Failed(at)) if at.elapsed() > RETRY => (),
            Some(_) => return Err(None),
            None => (),
        }
        pictures.known.insert(id.to_string(), State::Waiting);
        pictures.queue.push(id.to_string());
        Ok(!std::mem::replace(&mut pictures.is_working, true))
    });
    match must_start {
        Err(picture) => return picture,
        // One after the other: there can be many on a page.
        Ok(true) => drop(std::thread::spawn(work)),
        Ok(false) => (),
    }
    None
}

fn work() {
    loop {
        let next = with(|pictures| {
            let next = pictures.queue.pop();
            pictures.is_working = next.is_some();
            next
        });
        let Some(id) = next else {
            return;
        };
        let state = match load(&id) {
            Some(picture) => State::Loaded(Arc::new(picture)),
            None => State::Failed(Instant::now()),
        };
        with(|pictures| {
            pictures.known.insert(id.clone(), state);
            pictures.order.push(id.clone());
            pictures.new.push(id);
            while pictures.order.len() > MOST_LOADED {
                let old = pictures.order.remove(0);
                pictures.known.remove(&old);
            }
        });
        super::wake();
    }
}

/// Gets one from the disk or the server, which can take a while.
pub(super) fn load(id: &str) -> Option<Picture> {
    // It becomes the name of a file.
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return None;
    }
    let folder = folder();
    let path = folder.join(format!("{id}.webp"));
    if let Some(picture) = std::fs::read(&path).ok().and_then(|bytes| decode(&bytes)) {
        return Some(picture);
    }
    let bytes = sync::download(&format!("/v1/images/{id}")).ok()?;
    let picture = decode(&bytes)?;
    // A photo never changes, so it doesn't have to be asked for again. That
    // also saves the server's strength.
    if !cfg!(test) && std::fs::create_dir_all(&folder).is_ok() {
        clean(&folder);
        if let Err(error) = std::fs::write(&path, &bytes) {
            log!("Achievements: a photo can't be saved: {error}");
        }
    }
    Some(picture)
}

fn folder() -> PathBuf {
    crate::paths::user_data_base_path().join(crate::paths::ACHIEVEMENT_PHOTOS_DIR)
}

/// Removes the oldest photos when there are too many.
fn clean(folder: &std::path::Path) {
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|end| end == "webp"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    files.sort();
    let extra = files.len().saturating_sub(MOST_SAVED - 1);
    for (_, path) in files.drain(..extra) {
        let _ = std::fs::remove_file(path);
    }
}

/// Which photos have arrived since the last time.
pub(super) fn take_new() -> Vec<String> {
    with(|pictures| std::mem::take(&mut pictures.new))
}

/// Forgets what belongs to another account.
pub(super) fn forget() {
    with(|pictures| {
        pictures.known.clear();
        pictures.order.clear();
        pictures.queue.clear();
    });
}

pub(super) fn choose(picture: Option<Picture>) {
    with(|pictures| {
        pictures.chosen = picture.map(Arc::new);
        pictures.new.push(CHOSEN.to_string());
    });
}
pub(super) fn chosen() -> Option<Arc<Picture>> {
    with(|pictures| pictures.chosen.clone())
}

/// Reads a file of the player.
pub(super) fn open(bytes: &[u8]) -> Option<Picture> {
    if let Some(picture) = decode(bytes) {
        return Some(picture);
    }
    let image = crate::image::Image::from_bytes(bytes).ok()?;
    let (width, height) = image.dimensions();
    let straight = |pixel: &[u8]| -> [u8; 4] {
        let alpha = u32::from(pixel[3]);
        let part = |value: u8| {
            (u32::from(value) * 255)
                .checked_div(alpha)
                .unwrap_or(0)
                .min(255) as u8
        };
        [part(pixel[0]), part(pixel[1]), part(pixel[2]), pixel[3]]
    };
    Some(Picture {
        width,
        height,
        pixels: image
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| straight(pixel))
            .collect(),
    })
}

/// Makes a picture smaller if a side is longer than `side`. For a square one,
/// the middle is taken.
pub(super) fn shrink(picture: &Picture, side: u32, is_square: bool) -> Picture {
    let (width, height) = (picture.width as f32, picture.height as f32);
    let size = if is_square {
        let side = width.min(height).min(side as f32);
        (side, side)
    } else {
        let zoom = (side as f32 / width.max(height)).min(1.0);
        (
            (width * zoom).round().max(1.0),
            (height * zoom).round().max(1.0),
        )
    };
    let mut canvas = Canvas::new(size, 1.0);
    canvas.image(picture, (0.0, 0.0), size, 0.0);
    canvas.picture()
}

fn decode(bytes: &[u8]) -> Option<Picture> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: the library reads only the bytes it's told of, and its memory
    // is copied and then given back.
    unsafe {
        let known = libwebp_sys::WebPGetInfo(bytes.as_ptr(), bytes.len(), &mut width, &mut height);
        if known == 0 || width.max(height) > MOST_SIDE as i32 {
            return None;
        }
        let pixels =
            libwebp_sys::WebPDecodeRGBA(bytes.as_ptr(), bytes.len(), &mut width, &mut height);
        if pixels.is_null() {
            return None;
        }
        let count = width as usize * height as usize * 4;
        let copy = std::slice::from_raw_parts(pixels, count).to_vec();
        libwebp_sys::WebPFree(pixels.cast());
        Some(Picture {
            width: width as u32,
            height: height as u32,
            pixels: copy,
        })
    }
}

/// Makes a file of it that the server accepts.
pub(super) fn encode(picture: &Picture) -> Option<Vec<u8>> {
    let mut picture = picture.clone();
    while picture.width >= 16 && picture.height >= 16 {
        for quality in [82.0, 70.0, 55.0, 40.0] {
            let mut output = std::ptr::null_mut();
            // SAFETY: as in `decode`. The picture has as many bytes as its
            // size says.
            let bytes = unsafe {
                let length = libwebp_sys::WebPEncodeRGBA(
                    picture.pixels.as_ptr(),
                    picture.width as i32,
                    picture.height as i32,
                    picture.width as i32 * 4,
                    quality,
                    &mut output,
                );
                if length == 0 || output.is_null() {
                    return None;
                }
                let copy = std::slice::from_raw_parts(output, length).to_vec();
                libwebp_sys::WebPFree(output.cast());
                copy
            };
            if bytes.len() <= MOST_BYTES {
                return Some(bytes);
            }
        }
        picture = shrink(&picture, picture.width.max(picture.height) * 3 / 4, false);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something that is hard to compress.
    fn noise(width: u32, height: u32) -> Picture {
        let mut state = 1u32;
        let pixels = (0..width * height * 4)
            .map(|index| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if index % 4 == 3 {
                    255
                } else {
                    (state >> 24) as u8
                }
            })
            .collect();
        Picture {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn photos_fit_into_what_the_server_accepts() {
        let small = shrink(&noise(400, 200), 100, false);
        assert_eq!((small.width, small.height), (100, 50));
        let square = shrink(&noise(400, 200), 256, true);
        assert_eq!((square.width, square.height), (200, 200));

        let photo = shrink(&noise(2000, 1000), 1600, false);
        assert_eq!((photo.width, photo.height), (1600, 800));
        let bytes = encode(&photo).unwrap();
        assert!(bytes.len() <= MOST_BYTES);
        assert_eq!(&bytes[8..12], b"WEBP");
        let back = decode(&bytes).unwrap();
        assert!(back.width <= 1600 && back.width == 2 * back.height);
        assert_eq!(open(&bytes), Some(back));
        assert!(decode(&bytes[..100]).is_none());
        assert!(open(b"not a picture").is_none());
    }
}
