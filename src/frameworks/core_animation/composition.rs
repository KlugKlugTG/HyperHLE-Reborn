/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The implementation of layer compositing.
//!
//! This is completely original; I don't think Apple document how this works and
//! I haven't attempted to reverse-engineer the details. As such, it probably
//! diverges wildly from what the real iPhone OS does.
#![allow(clippy::zero_ptr)] // alas, as you know, opengl

use super::ca_eagl_layer::find_fullscreen_eagl_layer;
use super::ca_layer::{contents_rect_for_gravity, kCAGravityResize, CALayerHostObject};
use crate::frameworks::core_animation::animation;
use crate::frameworks::core_graphics::cg_color::CGColorHostObject;
use crate::frameworks::core_graphics::cg_geometry::{rect_intersection, CGRectNull};
use crate::frameworks::core_graphics::{cg_bitmap_context, cg_image, CGFloat, CGRect, CGSize};
use crate::frameworks::core_surface;
use crate::frameworks::opengles::eagl;
use crate::gles::gles11_raw as gles11; // constants only
use crate::gles::gles11_raw::types::*;
use crate::gles::present::{present_frame, FpsCounter};
use crate::gles::util::{with_tight_rows, Rows};
use crate::gles::GLES; // constants only
use crate::image::Image;
use crate::matrix::Matrix;
use crate::mem::{Mem, SafeWrite};
use crate::objc::{id, msg, msg_class, nil, ObjC};
use crate::Environment;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct State {
    /// (texture, framebuffer, width, height). Keeping the dimensions here is
    /// important because Android can recreate/resize the SDL surface while the
    /// compositor state survives; reusing the old-sized texture otherwise
    /// makes the compositor sample undefined texels (often a black screen).
    texture_framebuffer: Option<(GLuint, GLuint, u32, u32)>,
    recomposite_next: Option<Instant>,
    /// Whether an own menu of HyperHLE was drawn on top of the last frame.
    had_overlay: bool,
    fps_counter: Option<FpsCounter>,
    misc_gl_objects: Option<MiscGlObjects>,
    last_scene: Option<CompositedScene>,
    layer_rgba: Vec<u8>,
    readback_drawable: Option<id>,
    last_readback_geometry: Option<(id, u32, u32, Matrix<4>)>,
    readback_geometry_reports: u8,
}

#[derive(PartialEq)]
struct CompositedScene {
    layers: Vec<(id, CALayerHostObject)>,
    viewport: (u32, u32, u32, u32),
    rotation: Matrix<2>,
    cursor: Option<(f32, f32, bool)>,
    scale: (u32, u32),
    framebuffer: u32,
    host_revision: u64,
}

// A composited EAGL frame only needs another draw when its layer tree or
// host presentation changes. Core Animation retains backing stores between
// commits; it does not rasterize unchanged layers on every run-loop poll.
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/CoreAnimationBasics/CoreAnimationBasics.html
fn snapshot_layers(objc: &mut ObjC, roots: &[id], mem: &Mem) -> Option<Vec<(id, CALayerHostObject)>> {
    fn visit(
        objc: &mut ObjC,
        mem: &Mem,
        layer: id,
        depth: usize,
        layers: &mut Vec<(id, CALayerHostObject)>,
        has_readback: &mut bool,
    ) -> bool {
        if depth >= 128 {
            return false;
        }
        let snapshot = objc
            .borrow_mut::<CALayerHostObject>(layer)
            .composition_snapshot();
        if !snapshot.hidden {
            // Animation values are calculated during composition; never
            // reuse a scene while an animation or bitmap redraw is pending.
            if core_surface::surface(objc, snapshot.contents)
                .is_some_and(|surface| surface.needs_recomposite(mem, snapshot.opaque))
                || snapshot.cg_context.is_some_and(|ctx| cg_bitmap_context::data_exposed(objc, ctx))
                || snapshot.needs_display
                || !snapshot.animations.is_empty()
                || !snapshot.anonymous_animations.is_empty()
            {
                return false;
            }
            *has_readback |= snapshot.presented_pixels.is_some();
        }
        let children = if snapshot.hidden {
            Vec::new()
        } else {
            snapshot.sublayers.clone()
        };
        layers.push((layer, snapshot));
        for child in children {
            if !visit(objc, mem, child, depth + 1, layers, has_readback) {
                return false;
            }
        }
        true
    }
    let mut layers = Vec::new();
    let mut has_readback = false;
    for &root in roots {
        if !visit(objc, mem, root, 0, &mut layers, &mut has_readback) {
            return None;
        }
    }
    // Keep the existing periodic compositor for apps with UIKit-only UI.
    has_readback.then_some(layers)
}

fn snapshot_scene(env: &mut Environment) -> Option<CompositedScene> {
    // Movie frames use present_pixels too. Each new frame invalidates
    // the texture, so an idle decoder need not force duplicate swaps.
    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    let roots: Vec<id> = windows
        .into_iter()
        .map(|window| msg![env; window layer])
        .collect();
    let layers = snapshot_layers(&mut env.objc, &roots, &env.mem)?;
    let window = env.window.as_ref()?;
    Some(CompositedScene {
        layers,
        viewport: window.gl_viewport(),
        rotation: window.compositor_rotation_matrix(),
        cursor: window.virtual_cursor_visible_at(),
        scale: (env.options.scale_hack.get(), env.options.ui_scale.get()),
        framebuffer: window.host_framebuffer(),
        host_revision: window.presentation_revision(),
    })
}

#[cfg(test)]
#[test]
fn compositor_reuse_observes_ui_changes_and_pending_animation() {
    let mut mem = crate::mem::Mem::new();
    mem.set_null_segment_size(0x1000);
    let mut objc = ObjC::new();
    objc.register_host_selectors(&mut mem);
    let class = objc.get_known_class("CALayer", &mut mem);
    let mut root_host = CALayerHostObject::default();
    root_host.opacity = 1.0;
    let root = objc.alloc_object(class, Box::new(root_host), &mut mem);
    let mut child_host = CALayerHostObject::default();
    child_host.opacity = 1.0;
    child_host.presented_pixels = Some((vec![255; 4], 1, 1));
    child_host.gles_texture_is_up_to_date = true;
    let child = objc.alloc_object(class, Box::new(child_host), &mut mem);
    objc.borrow_mut::<CALayerHostObject>(root)
        .sublayers
        .push(child);
    let first = snapshot_layers(&mut objc, &[root], &mem).unwrap();
    assert!(snapshot_layers(&mut objc, &[root], &mem).unwrap() == first);
    assert_eq!(
        objc.borrow::<CALayerHostObject>(child)
            .presented_pixels
            .as_ref()
            .unwrap()
            .0,
        vec![255; 4]
    );
    // Moving a UIKit overlay must invalidate an otherwise identical frame.
    objc.borrow_mut::<CALayerHostObject>(child).position.x = 5.0;
    assert!(snapshot_layers(&mut objc, &[root], &mem).unwrap() != first);
    objc.borrow_mut::<CALayerHostObject>(child).position.x = 0.0;
    objc.borrow_mut::<CALayerHostObject>(child)
        .gles_texture_is_up_to_date = false;
    assert!(snapshot_layers(&mut objc, &[root], &mem).unwrap() != first);
    objc.borrow_mut::<CALayerHostObject>(child).needs_display = true;
    assert!(snapshot_layers(&mut objc, &[root], &mem).is_none());
    objc.borrow_mut::<CALayerHostObject>(child).needs_display = false;
    objc.borrow_mut::<CALayerHostObject>(child)
        .animations
        .insert("opacity".into(), nil);
    assert!(snapshot_layers(&mut objc, &[root], &mem).is_none());
}

struct MiscGlObjects {
    /// Texture containing a single rounded corner.
    rounded_corner_texture: GLuint,
    /// [BASIC_SQUARE_POINTS], used as both vertex and texture co-ords for
    /// drawing simple textured quads.
    basic_square_buffer: GLuint,
    /// [FLIPPED_SQUARE_POINTS], used as texture co-ords for some textured
    /// quads.
    flipped_square_buffer: GLuint,
    /// 9-patch rounded corner texture co-ords (always the same).
    rounded_vertex_buffer: GLuint,
    /// 9-patch rounded corner vertex co-ords (varies with ratio of corner
    /// radius to overall rectangle size).
    rounded_tex_coord_buffer: GLuint,
    /// Index buffer for 9-patch (first 6 elements can be used for square).
    index_buffer: GLuint,
}

unsafe fn load_matrix(gles: &mut dyn GLES, matrix: Matrix<4>) {
    gles.LoadMatrixf(matrix.columns().as_ptr() as *const _);
}

/// Summary of an RGBA8 image, for the black-screen diagnostics below.
#[derive(Debug, PartialEq, Eq)]
struct RgbaStats {
    /// Pixels with at least one non-zero colour channel.
    non_black: usize,
    /// Pixels with a non-zero alpha channel.
    non_transparent: usize,
    /// Highest value of any channel.
    max: u8,
}

fn rgba_stats(pixels: &[u8]) -> RgbaStats {
    let mut stats = RgbaStats {
        non_black: 0,
        non_transparent: 0,
        max: 0,
    };
    for pixel in pixels.chunks_exact(4) {
        stats.max = stats.max.max(pixel.iter().copied().max().unwrap_or(0));
        if pixel[..3].iter().any(|&channel| channel != 0) {
            stats.non_black += 1;
        }
        if pixel[3] != 0 {
            stats.non_transparent += 1;
        }
    }
    stats
}

#[cfg(test)]
#[test]
fn rgba_stats_counts_black_and_transparent_pixels() {
    let stats = rgba_stats(&[
        0, 0, 0, 0, // transparent black
        0, 0, 0, 255, // opaque black
        10, 0, 0, 255, // opaque red
        0, 0, 5, 0, // transparent blue
        1, 2, 3, // incomplete pixel, ignored
    ]);
    assert_eq!(
        stats,
        RgbaStats {
            non_black: 2,
            non_transparent: 2,
            max: 255,
        }
    );
}

/// Read a rectangle of a framebuffer back as RGBA8.
unsafe fn composite_readback(
    gles: &mut dyn GLES,
    framebuffer: GLuint,
    rect: (u32, u32, u32, u32),
) -> Vec<u8> {
    let (x, y, width, height) = rect;
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, framebuffer);
    with_tight_rows(gles, Rows::Read, |gles| {
        gles.ReadPixels(
            x as _,
            y as _,
            width as _,
            height as _,
            gles11::RGBA,
            gles11::UNSIGNED_BYTE,
            pixels.as_mut_ptr() as *mut GLvoid,
        )
    });
    pixels
}

/// DIAG (TOUCHHLE_DUMP_COMPOSITE=1): read back the frame the compositor just
/// produced, from both the render-to-texture target and the host window
/// framebuffer, and log how much of it is non-black. A few frames are also
/// written to `composite-dump/*.ppm`. This tells apart "the layers were
/// composited black" from "the frame was lost while presenting it".
unsafe fn dump_composite_diag(
    gles: &mut dyn GLES,
    composite_framebuffer: GLuint,
    composite_size: (u32, u32),
    host_framebuffer: GLuint,
    viewport: (u32, u32, u32, u32),
) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static FRAME: AtomicU32 = AtomicU32::new(0);

    let frame = FRAME.fetch_add(1, Ordering::Relaxed);
    // The first frame is often legitimately blank. After that, one sample
    // every five seconds for the first two minutes is enough to follow a
    // session, and it keeps both the readback cost and the number of dump
    // files small.
    if frame != 0 && (frame % 300 != 0 || frame > 7200) {
        return;
    }

    let targets = [
        ("texture", composite_framebuffer, (0, 0, composite_size.0, composite_size.1)),
        ("window", host_framebuffer, viewport),
    ];
    for (name, framebuffer, rect) in targets {
        let pixels = composite_readback(gles, framebuffer, rect);
        let stats = rgba_stats(&pixels);
        let pixel_count = rect.2 as usize * rect.3 as usize;
        log!(
            "COMPOSITE-DIAG frame={} target={} rect=({}, {}, {}, {}) non_black={}/{} non_transparent={}/{} max={}",
            frame,
            name,
            rect.0,
            rect.1,
            rect.2,
            rect.3,
            stats.non_black,
            pixel_count,
            stats.non_transparent,
            pixel_count,
            stats.max
        );
        let path = format!("composite-dump/{}_f{:05}.ppm", name, frame);
        if std::fs::create_dir_all("composite-dump").is_ok() {
            crate::debug::write_ppm(&path, rect.2, rect.3, &crate::debug::rgba8_to_rgb8(&pixels));
        }
    }
    // Leave the host framebuffer bound, as `present_frame` did.
    gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, host_framebuffer);
    let _ = gles.GetError();
}

// Core Animation presents at refresh boundaries and drops missed frames.
// https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/Introduction/Introduction.html
const COMPOSITION_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

fn composition_deadline(previous: Option<Instant>, finished: Instant) -> Instant {
    let Some(previous) = previous else {
        return finished + COMPOSITION_INTERVAL;
    };
    if previous > finished {
        return previous;
    }
    let intervals =
        finished.duration_since(previous).as_nanos() / COMPOSITION_INTERVAL.as_nanos() + 1;
    u32::try_from(intervals)
        .ok()
        .and_then(|n| COMPOSITION_INTERVAL.checked_mul(n))
        .and_then(|advance| previous.checked_add(advance))
        .unwrap_or(finished + COMPOSITION_INTERVAL)
}

#[cfg(test)]
#[test]
fn composition_drops_missed_refreshes_without_immediate_redraw() {
    let now = Instant::now();
    assert_eq!(composition_deadline(None, now), now + COMPOSITION_INTERVAL);
    let due = now + COMPOSITION_INTERVAL;
    assert_eq!(composition_deadline(Some(due), now), due);
    assert_eq!(
        composition_deadline(Some(due), due),
        due + COMPOSITION_INTERVAL
    );
    let finished = due + COMPOSITION_INTERVAL * 4 + Duration::from_millis(2);
    let next = composition_deadline(Some(due), finished);
    assert_eq!(next, due + COMPOSITION_INTERVAL * 5);
    assert!(next > finished);
    assert!(next.duration_since(finished) <= COMPOSITION_INTERVAL);
}

/// For use by `NSRunLoop`: call this 60 times per second. Composites the app's
/// visible layers (i.e. UI) and presents it to the screen. Does nothing if
/// composition isn't in use or it's too soon (the latter check is skipped if
/// `force` is set to [true]).
///
/// Returns the time a recomposite is due, if any.
pub fn recomposite_if_necessary(env: &mut Environment, force: bool) -> Option<Instant> {
    // Compositing requires a window/render target. In headless mode there is
    // none, so there is nothing to composite; skip rather than touching the
    // absent window further down.
    if env.window.is_none() {
        return None;
    }

    // Run loops may poll much faster than the display refresh rate. Avoid
    // guest isHidden messages, image animation updates and a layer-tree
    // search when this iteration cannot present anything yet. Forced draws
    // still process changes immediately.
    // https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/Introduction/Introduction.html
    if !force {
        if let Some(next) = env
            .framework_state
            .core_animation
            .composition
            .recomposite_next
        {
            if next > Instant::now() {
                return Some(next);
            }
        }
    }

    let mut animation_state = animation::State::default();
    let window_count = env.framework_state.uikit.ui_view.ui_window.windows.len();
    let mut has_visible_window = false;
    for index in 0..window_count {
        let window = env.framework_state.uikit.ui_view.ui_window.windows[index];
        if !msg![env; window isHidden] {
            has_visible_window = true;
            break;
        }
    }
    if !has_visible_window {
        log_dbg!("No visible windows, skipping composition");
        return None;
    }

    crate::frameworks::uikit::ui_view::layout_windows_if_needed(env);

    // Advance any UIImageView frame animations before compositing.
    crate::frameworks::uikit::ui_view::ui_image_view::update_animations(env);

    let has_overlay = crate::achievements::is_drawing()
        || crate::achievements::dashboard::is_visible()
        || crate::quick_menu::is_open()
        || crate::trainer_ui::is_open();
    let composition = &mut env.framework_state.core_animation.composition;
    let had_overlay = std::mem::replace(&mut composition.had_overlay, has_overlay);

    let fullscreen_eagl_layer = find_fullscreen_eagl_layer(env);
    if fullscreen_eagl_layer != nil {
        let has_presented = {
            let host_obj = env.objc.borrow::<CALayerHostObject>(fullscreen_eagl_layer);
            host_obj.presented_pixels.is_some() || host_obj.presented_directly
        };
        // Once more when it was closed, without it.
        let needs_overlay = has_overlay || had_overlay;
        let is_direct = env
            .objc
            .borrow::<CALayerHostObject>(fullscreen_eagl_layer)
            .presented_directly;
        if has_presented
            && !force
            && !crate::frameworks::media_player::has_active_video(env)
            && (is_direct || !needs_overlay || !eagl::is_idle(env))
        {
            // EAGLContext normally presents the fullscreen drawable directly.
            // Native ES1 readback and movie overlays are the exceptions that
            // need the Core Animation compositor.
            //
            // The fast path is only valid once the EAGL layer has actually
            // presented at least one frame. Some apps (e.g. Doodle Jump) sit
            // on a UIKit screen — menus, cross-promo/"prize" popups — while the
            // fullscreen EAGL layer stays idle and never presents. In that
            // state the fast path would skip composition and leave the screen
            // blank, so fall through to the Core Animation compositor and draw
            // the UIKit view/layer tree instead. Once the app starts driving
            // GL (presentRenderbuffer sets presented_pixels on the readback
            // path, or presented_directly on the GPU path), the fast path
            // takes over again. Checking only presented_pixels made the
            // compositor keep swapping its own frame (with a black EAGL
            // layer) in between every GPU-presented game frame, which shows
            // up as constant black flicker.
            log_dbg!("Using CAEAGLLayer fast path, skipping composition");
            if needs_overlay && eagl::is_idle(env) {
                eagl::present_last_frame_again(env);
            }
            // Recheck UIKit overlays at the display rate instead of walking
            // the entire layer tree on every run-loop poll during gameplay.
            let next = Instant::now() + Duration::from_secs_f64(1.0 / 60.0);
            env.framework_state
                .core_animation
                .composition
                .recomposite_next = Some(next);
            return Some(next);
        }
    }

    // HyperHLE's own menus change although nothing in the app does.
    if !force && !has_overlay && !had_overlay {
        if let Some(scene) = snapshot_scene(env) {
            if env
                .framework_state
                .core_animation
                .composition
                .last_scene
                .as_ref()
                == Some(&scene)
            {
                let state = &mut env.framework_state.core_animation.composition;
                let next = composition_deadline(state.recomposite_next, Instant::now());
                state.recomposite_next = Some(next);
                return Some(next);
            }
        }
    }

    if env.options.print_fps
        || cfg!(target_os = "ios")
        || crate::gles::present::onscreen_fps_enabled()
    {
        env.framework_state
            .core_animation
            .composition
            .fps_counter
            .get_or_insert_with(FpsCounter::start)
            .count_frame(
                format_args!("Core Animation compositor"),
                env.options.print_fps,
            );
    }

    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    let window_layers: Vec<id> = windows
        .into_iter()
        .map(|window| {
            let layer: id = msg![env; window layer];
            // Ensure layer bitmaps are up to date.
            display_layers(env, layer);
            layer
        })
        .collect();

    let mut screen_bounds: CGRect = {
        let screen: id = msg_class![env; UIScreen mainScreen];
        msg![env; screen bounds]
    };
    let landscape_readback = landscape_readback_canvas(env, &window_layers, screen_bounds);
    if landscape_readback {
        screen_bounds.size = CGSize {
            width: screen_bounds.size.height,
            height: screen_bounds.size.width,
        };
    }
    env.window.as_mut().unwrap().set_landscape_readback(landscape_readback);
    let scale_hack: u32 = env.options.scale_hack.get();
    let ui_scale: u32 = env.options.ui_scale.get();
    let fb_width = screen_bounds.size.width as u32 * scale_hack * ui_scale;
    let fb_height = screen_bounds.size.height as u32 * scale_hack * ui_scale;
    let present_frame_args = (
        env.window().gl_viewport(),
        env.window().compositor_rotation_matrix(),
        env.window().virtual_cursor_visible_at(),
        env.window().perf_context_token(),
    );
    let host_framebuffer = env.window().host_framebuffer();
    if crate::env_flag_cached!("TOUCHHLE_TRACE_PRESENT") {
        let viewport = present_frame_args.0;
        let orientation = env.window().current_rotation();
        let scale = env.window().screen_scale();
        log_once!(
            "PRESENT-GEOM compositor screen={:?} scale={} \
             framebuffer={}x{} viewport={:?} orientation={:?}",
            screen_bounds, scale, fb_width, fb_height, viewport, orientation
        );
    }

    // TODO: draw status bar if it's not hidden

    // Initial state for layer tree traversal (see composite_layer_recursive)
    let cumulative_transform = Matrix::<4>::identity();
    let opacity = 1.0;

    let window = env.window.as_mut().unwrap();
    let mut gles = window.make_internal_gl_ctx_current();
    if !gles.supports_fixed_function() {
        log_once!(
            "Warning: the internal OpenGL ES context has no fixed-function \
             pipeline, so the Core Animation compositor cannot draw any layer \
             with it and the window will stay black."
        );
    }

    // The compositor shares the GL context with the guest app, but on real
    // iOS Core Animation composites on its own render queue: the app's GL
    // state (buffer bindings in particular) is never disturbed. The guest
    // relies on that — cocos2d-style engines bind a vertex/index VBO once
    // during initialisation and then pass pointer *offsets* every frame
    // without re-binding. Saving and restoring the bindings here keeps that
    // assumption valid, and keeps the guest-visible GLShadowState mirror
    // (see eagl::GLShadowState) consistent with the driver: leaving both
    // bindings at 0 (the old behaviour) made the next gl*Pointer(offset)
    // call be classified as a client pointer while the app meant it as an
    // offset into its still-bound VBO — sprite geometry then read garbage
    // and 2D games rendered only their clear colour.
    let mut saved_array_buffer: GLint = 0;
    let mut saved_element_array_buffer: GLint = 0;
    unsafe {
        gles.GetIntegerv(gles11::ARRAY_BUFFER_BINDING, &mut saved_array_buffer);
        // Swallow errors: some strict drivers reject individual binding
        // queries, and a wrong "0" only degrades to the old behaviour.
        let _ = gles.GetError();
        gles.GetIntegerv(
            gles11::ELEMENT_ARRAY_BUFFER_BINDING,
            &mut saved_element_array_buffer,
        );
        let _ = gles.GetError();
    }

    // On iOS, SDL2 draws into a framebuffer object of its own rather than 0,
    // and it recreates that object whenever the window leaves and re-enters
    // fullscreen — which is exactly what rotating the device does (see
    // `Window::rotate_device`). The value cached at window creation can
    // therefore be stale by now, and compositing into a stale framebuffer
    // produces a black screen. Ask for the current one while it is still bound,
    // before the render-to-texture setup below replaces the binding.
    let host_framebuffer = if cfg!(target_os = "ios") {
        let mut current = 0;
        unsafe {
            gles.GetIntegerv(gles11::FRAMEBUFFER_BINDING_OES, &mut current);
        }
        let current = current as u32;
        if current != host_framebuffer {
            log!(
                "Note: the host framebuffer changed since window creation ({} -> {}); \
                 compositing into the current one.",
                host_framebuffer,
                current
            );
        }
        current
    } else {
        host_framebuffer
    };

    // Set up GL objects needed for render-to-texture. We could draw directly
    // to the screen instead, but this way we can reuse the code for scaling and
    // rotating the screen and drawing the virtual cursor.
    let cached_texture_framebuffer = env
        .framework_state
        .core_animation
        .composition
        .texture_framebuffer;
    let cached_target_was_resized = cached_texture_framebuffer
        .map(|(_, _, old_width, old_height)| (old_width, old_height) != (fb_width, fb_height))
        .unwrap_or(false);
    let texture = if let Some((texture, framebuffer, old_width, old_height)) =
        cached_texture_framebuffer
    {
        unsafe {
            gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, framebuffer);
            if (old_width, old_height) != (fb_width, fb_height) {
                // Reallocate the compositor target when the Android surface or
                // scale changes. Sampling an old-sized texture is undefined on
                // strict native GLES1 drivers and commonly presents as black.
                gles.BindTexture(gles11::TEXTURE_2D, texture);
                gles.TexImage2D(
                    gles11::TEXTURE_2D,
                    0,
                    gles11::RGBA as _,
                    fb_width as _,
                    fb_height as _,
                    0,
                    gles11::RGBA,
                    gles11::UNSIGNED_BYTE,
                    std::ptr::null(),
                );
                gles.TexParameteri(
                    gles11::TEXTURE_2D,
                    gles11::TEXTURE_WRAP_S,
                    gles11::CLAMP_TO_EDGE as _,
                );
                gles.TexParameteri(
                    gles11::TEXTURE_2D,
                    gles11::TEXTURE_WRAP_T,
                    gles11::CLAMP_TO_EDGE as _,
                );
            }
        };
        texture
    } else {
        let mut texture = 0;
        let mut framebuffer = 0;
        unsafe {
            gles.GenTextures(1, &mut texture);
            gles.BindTexture(gles11::TEXTURE_2D, texture);
            gles.TexImage2D(
                gles11::TEXTURE_2D,
                0,
                gles11::RGBA as _,
                fb_width as _,
                fb_height as _,
                0,
                gles11::RGBA,
                gles11::UNSIGNED_BYTE,
                std::ptr::null(),
            );
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_MIN_FILTER,
                gles11::LINEAR as _,
            );
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_MAG_FILTER,
                gles11::LINEAR as _,
            );
            // This texture is the compositor's final frame. It is frequently
            // NPOT on phones, and GL_REPEAT makes strict GLES1 drivers mark it
            // incomplete and sample black.
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_WRAP_S,
                gles11::CLAMP_TO_EDGE as _,
            );
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_WRAP_T,
                gles11::CLAMP_TO_EDGE as _,
            );

            gles.GenFramebuffersOES(1, &mut framebuffer);
            gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, framebuffer);
            gles.FramebufferTexture2DOES(
                gles11::FRAMEBUFFER_OES,
                gles11::COLOR_ATTACHMENT0_OES,
                gles11::TEXTURE_2D,
                texture,
                0,
            );

            // ХАК: Убраны вызовы assert_eq!, которые убивали приложение
            // при ошибках GL (типа GL_OUT_OF_MEMORY = 1285)
            let _ = gles.GetError(); // Просто сбрасываем флаг текущей ошибки, чтобы он не висел
            let status = gles.CheckFramebufferStatusOES(gles11::FRAMEBUFFER_OES);
            if status != gles11::FRAMEBUFFER_COMPLETE_OES {
                log!(
                    "Warning: Core Animation compositor framebuffer is incomplete: {status:#x} ({fb_width}x{fb_height})"
                );
            }
        }
        env.framework_state
            .core_animation
            .composition
            .texture_framebuffer = Some((texture, framebuffer, fb_width, fb_height));
        texture
    };
    if cached_target_was_resized {
        env.framework_state
            .core_animation
            .composition
            .texture_framebuffer = Some((
            texture,
            cached_texture_framebuffer.unwrap().1,
            fb_width,
            fb_height,
        ));
    }
    let composite_framebuffer = env
        .framework_state
        .core_animation
        .composition
        .texture_framebuffer
        .map(|(_, framebuffer, _, _)| framebuffer)
        .unwrap_or(0);

    // Set up various other GL objects that will be reused on every frame.
    let misc_gl_objects = env
        .framework_state
        .core_animation
        .composition
        .misc_gl_objects
        .get_or_insert_with(|| {
            let dimension = 512usize; // way larger than any reasonable corner
            let mut image = Image::from_pixel_vec(
                vec![255u8; dimension * dimension * 4],
                (dimension as _, dimension as _),
            );
            image.round_corners(dimension as _, /* four_corners: */ false, /* add_sheen: */ false);

            let mut rounded_corner_texture = 0;
            unsafe {
                gles.GenTextures(1, &mut rounded_corner_texture);
                gles.BindTexture(gles11::TEXTURE_2D, rounded_corner_texture);
                // GENERATE_MIPMAP must be set before the texture upload.
                gles.TexParameteri(
                    gles11::TEXTURE_2D,
                    gles11::GENERATE_MIPMAP,
                    gles11::TRUE as _,
                );
                upload_rgba8_pixels(
                    gles.as_mut(),
                    image.pixels(),
                    (dimension as _, dimension as _),
                    None,
                );
                gles.TexParameteri(
                    gles11::TEXTURE_2D,
                    gles11::TEXTURE_MIN_FILTER,
                    gles11::LINEAR_MIPMAP_LINEAR as _,
                );
                gles.TexParameteri(
                    gles11::TEXTURE_2D,
                    gles11::TEXTURE_WRAP_S,
                    gles11::CLAMP_TO_EDGE as _,
                );
                gles.TexParameteri(
                    gles11::TEXTURE_2D,
                    gles11::TEXTURE_WRAP_T,
                    gles11::CLAMP_TO_EDGE as _,
                );
            }

            let [basic_square_buffer, flipped_square_buffer, rounded_vertex_buffer, rounded_tex_coord_buffer, index_buffer] = unsafe {
                let mut array_buffers = [0; 5];
                gles.GenBuffers(5, array_buffers.as_mut_ptr());
                array_buffers
            };
            unsafe {
                gles.BindBuffer(gles11::ARRAY_BUFFER, basic_square_buffer);
                upload_slice(gles.as_mut(), gles11::ARRAY_BUFFER, &BASIC_SQUARE_POINTS, gles11::STATIC_DRAW);
                gles.BindBuffer(gles11::ARRAY_BUFFER, flipped_square_buffer);
                upload_slice(gles.as_mut(), gles11::ARRAY_BUFFER, &FLIPPED_SQUARE_POINTS, gles11::STATIC_DRAW);
                gles.BindBuffer(gles11::ARRAY_BUFFER, rounded_vertex_buffer);
                upload_slice(gles.as_mut(), gles11::ARRAY_BUFFER, &[0f32; FLOATS_PER_9PATCH], gles11::DYNAMIC_DRAW);
                gles.BindBuffer(gles11::ARRAY_BUFFER, rounded_tex_coord_buffer);
                upload_slice(
                    gles.as_mut(),
                    gles11::ARRAY_BUFFER,
                    &make_9patch_coords([0.0, 1.0, 1.0, 0.0], [0.0, 1.0, 1.0, 0.0]),
                    gles11::STATIC_DRAW,
                );
                // Prevent accidental subsequent use.
                gles.BindBuffer(gles11::ARRAY_BUFFER, 0);

                gles.BindBuffer(gles11::ELEMENT_ARRAY_BUFFER, index_buffer);
                upload_slice(gles.as_mut(), gles11::ELEMENT_ARRAY_BUFFER, &make_9patch_indices(), gles11::STATIC_DRAW);
                // Prevent accidental subsequent use.
                gles.BindBuffer(gles11::ELEMENT_ARRAY_BUFFER, 0);
            }

            MiscGlObjects {
                rounded_corner_texture,
                basic_square_buffer,
                flipped_square_buffer,
                rounded_vertex_buffer,
                rounded_tex_coord_buffer,
                index_buffer,
            }
        });

    // Clear the framebuffer and set up state to prepare for rendering
    unsafe {
        gles.Viewport(0, 0, fb_width as _, fb_height as _);
        // The compositor owns this internal context, but its state persists
        // across frames. Reset the tests/masks that can make every fragment
        // fail or every color channel unwritable after a previous layer or
        // presentation pass. Native Adreno GLES1 is particularly strict here.
        gles.Disable(gles11::DEPTH_TEST);
        gles.Disable(gles11::STENCIL_TEST);
        gles.Disable(gles11::SCISSOR_TEST);
        gles.Disable(gles11::CULL_FACE);
        gles.FrontFace(gles11::CW);
        gles.CullFace(gles11::BACK);
        gles.ColorMask(gles11::TRUE, gles11::TRUE, gles11::TRUE, gles11::TRUE);
        gles.DepthMask(gles11::TRUE);
        gles.StencilMask(!0);
        gles.ClearColor(0.0, 0.0, 0.0, 1.0);
        gles.Clear(gles11::COLOR_BUFFER_BIT);
        gles.Color4f(1.0, 1.0, 1.0, 1.0);

        gles.MatrixMode(gles11::PROJECTION);
        // Scale down screen-space to normalized device co-ordinates, shift the
        // origin to be at the top-left rather than the center, and flip the
        // Y axis (OpenGL's points up, Core Animation's points down).
        // Using the projection matrix for this is more convenient than adding
        // an extra multiply to composite_layer_recursive.
        load_matrix(
            gles.as_mut(),
            flatten_depth().multiply(&Matrix::from(&Matrix::scale_2d(
                2.0 / screen_bounds.size.width,
                -2.0 / screen_bounds.size.height,
            )))
            .multiply(&Matrix::translate_3d(-1.0, 1.0, 0.0)),
        );
        gles.MatrixMode(gles11::MODELVIEW);
        gles.LoadIdentity();

        // One index buffer to rule them all
        gles.BindBuffer(gles11::ELEMENT_ARRAY_BUFFER, misc_gl_objects.index_buffer);
    }
    std::mem::drop(gles);

    if crate::env_flag_cached!("TOUCHHLE_DUMP_LAYER_TREE") {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        if N.fetch_add(1, Ordering::Relaxed) % 600 == 0 {
            log!(
                "COMPOSITE-GEOM screen={:?} framebuffer={}x{} viewport={:?} orientation={:?}",
                screen_bounds,
                fb_width,
                fb_height,
                present_frame_args.0,
                env.window().current_rotation()
            );
            fn dump(env: &Environment, layer: id, depth: usize) {
                let h = env.objc.borrow::<CALayerHostObject>(layer);
                let delegate: id = h.delegate_for_debug();
                let cls = |o: id| -> String {
                    if o == nil {
                        "nil".into()
                    } else {
                        let c = crate::objc::ObjC::read_isa(o, &env.mem);
                        env.objc.get_class_name(c).to_string()
                    }
                };
                let image = if h.contents != nil
                    && core_surface::surface(&env.objc, h.contents).is_none()
                {
                    let image = cg_image::borrow_image(&env.objc, h.contents);
                    Some((image.dimensions(), rgba_stats(image.pixels())))
                } else {
                    None
                };
                log!(
                    "LAYER {:indent$}{} ({:?}) delegate={} bounds={:?} pos={:?} transform={:?} hidden={} opaque={} opacity={} bg={:?} contents={} pixels={} ctx={} image={:?}",
                    "",
                    cls(layer),
                    layer,
                    cls(delegate),
                    h.bounds,
                    h.position,
                    h.affine_transform,
                    h.hidden,
                    h.opaque,
                    h.opacity,
                    h.background_color.map(|c| (c.r, c.g, c.b, c.a)),
                    h.contents != nil,
                    h.presented_pixels.as_ref().map(|p| (p.1, p.2)).is_some(),
                    h.cg_context.is_some(),
                    image,
                    indent = depth * 2
                );
                for &s in &h.sublayers {
                    dump(env, s, depth + 1);
                }
            }
            for &root in &window_layers {
                dump(env, root, 0);
            }
            for (i, t) in env.threads.iter().enumerate() {
                log!("THREAD {} current={} {:?}", i, i == env.current_thread, t);
            }
        }
    }

    // Assumes the windows in the list are ordered back-to-front.
    // TODO: this may not be correct once we support windowLevel.
    for root_layer in window_layers {
        // Here's where the actual drawing happens
        unsafe {
            composite_layer_recursive(
                env,
                &mut animation_state,
                root_layer,
                cumulative_transform,
                opacity,
                (scale_hack * ui_scale) as f32,
                fb_height as f32,
                None,
            );
        }
    }

    // Re-borrow
    let window = env.window.as_mut().unwrap();
    let mut gles = window.make_internal_gl_ctx_current();

    // Clean up some GL state
    unsafe {
        gles.Viewport(0, 0, fb_width as _, fb_height as _);
        gles.Color4f(1.0, 1.0, 1.0, 1.0);
        gles.Disable(gles11::BLEND);
        gles.Disable(gles11::CULL_FACE);
        gles.MatrixMode(gles11::PROJECTION);
        gles.LoadIdentity();
        gles.MatrixMode(gles11::MODELVIEW);
        gles.LoadIdentity();
        gles.BindBuffer(gles11::ARRAY_BUFFER, 0);
        gles.BindBuffer(gles11::ELEMENT_ARRAY_BUFFER, 0);

        // ХАК: Снова убираем assert_eq!(gles.GetError(), 0);
        // Мы прощаем OpenGL за потерю фокуса!
        let _ = gles.GetError();
    }

    // Present our rendered frame (bound to TEXTURE_2D). This copies it to the
    // host window framebuffer, so we need to unbind our internal framebuffer.
    unsafe {
        gles.BindTexture(gles11::TEXTURE_2D, texture);
        gles.BindFramebufferOES(gles11::FRAMEBUFFER_OES, host_framebuffer);
        present_frame(
            gles.as_mut(),
            present_frame_args.0,
            present_frame_args.1,
            present_frame_args.2,
            present_frame_args.3,
        );
        if crate::env_flag_cached!("TOUCHHLE_DUMP_COMPOSITE") {
            dump_composite_diag(
                gles.as_mut(),
                composite_framebuffer,
                (fb_width, fb_height),
                host_framebuffer,
                present_frame_args.0,
            );
        }
        // Hand the context back to the guest with the buffer bindings it
        // left behind (see the save at the top of this function).
        gles.BindBuffer(gles11::ARRAY_BUFFER, saved_array_buffer as _);
        gles.BindBuffer(
            gles11::ELEMENT_ARRAY_BUFFER,
            saved_element_array_buffer as _,
        );
        let _ = gles.GetError();
    }
    std::mem::drop(gles);
    window.swap_window();

    animation_state.update_started_and_finished_animations(env);
    let scene = snapshot_scene(env);
    env.framework_state.core_animation.composition.last_scene = scene;

    // A readback/composition can exceed one display interval. Schedule
    // against completion so NSRunLoop does not immediately redraw the same
    // frame and starve the next guest timer or input event.
    let state = &mut env.framework_state.core_animation.composition;
    let next = composition_deadline(state.recomposite_next, Instant::now());
    state.recomposite_next = Some(next);
    Some(next)
}

/// Call `displayIfNeeded` on all relevant layers in the tree, so their bitmaps
/// are up to date before compositing.
fn display_layers(env: &mut Environment, root_layer: id) {
    // Tell layers to redraw themselves if needed.

    fn traverse(objc: &ObjC, layer: id, layers_needing_display: &mut Vec<id>) {
        let host_obj = objc.borrow::<CALayerHostObject>(layer);
        if host_obj.hidden {
            return;
        }
        if host_obj.needs_display {
            layers_needing_display.push(layer);
        }
        for &layer in &host_obj.sublayers {
            traverse(objc, layer, layers_needing_display);
        }
    }

    let mut layers_needing_display = Vec::new();
    traverse(&env.objc, root_layer, &mut layers_needing_display);

    for layer in layers_needing_display {
        () = msg![env; layer displayIfNeeded];
    }
}

// A legacy app can place a landscape-sized drawable directly in
// screen coordinates while UIScreen continues reporting portrait bounds.
// Require the drawable to cover the rotated screen without a transform
// that changes its axes. A landscape buffer inside an autorotated view
// still belongs to the normal portrait compositor.
fn covers_landscape_canvas(
    bounds: CGRect,
    transform: Matrix<4>,
    canvas: CGSize,
) -> bool {
    let point = |x, y| transform.transform([x, y, 0.0, 1.0]);
    let x = bounds.origin.x;
    let y = bounds.origin.y;
    let origin = point(x, y);
    let right = point(x + bounds.size.width, y);
    let bottom = point(x, y + bounds.size.height);
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    near(origin[0], 0.0)
        && near(origin[1], 0.0)
        && near(right[0], canvas.width)
        && near(right[1], 0.0)
        && near(bottom[0], 0.0)
        && near(bottom[1], canvas.height)
        && [origin, right, bottom].iter().all(|p| near(p[3], 1.0))
}

pub(crate) fn note_eagl_readback(env: &mut Environment, drawable: id) {
    env.framework_state.core_animation.composition.readback_drawable = Some(drawable);
}

fn landscape_readback_canvas(env: &Environment, roots: &[id], screen: CGRect) -> bool {
    let Some(drawable) = env.framework_state.core_animation.composition.readback_drawable else {
        return false;
    };
    if !env.window().current_rotation().is_landscape()
        || screen.size.width >= screen.size.height
    {
        return false;
    }

    fn visit(
        objc: &ObjC,
        layer: id,
        drawable: id,
        parent: Matrix<4>,
        canvas: CGSize,
        depth: usize,
    ) -> bool {
        let host = objc.borrow::<CALayerHostObject>(layer);
        if depth >= 128 || host.hidden || host.opacity != 1.0 {
            return false;
        }
        let transform = host.compositing_transform().multiply(&parent);
        let covers_canvas = covers_landscape_canvas(host.bounds, transform, canvas);
        if host.masks_to_bounds && !covers_canvas {
            return false;
        }
        if layer == drawable
            && host.presented_pixels.as_ref().is_some_and(|(_, w, h)| w > h)
            && covers_canvas
            && host.animations.is_empty()
            && host.anonymous_animations.is_empty()
        {
            return true;
        }
        if !host.animations.is_empty() || !host.anonymous_animations.is_empty() {
            return false;
        }
        let sublayers = host.compositing_sublayer_transform();
        let sublayers = if host.preserves_3d {
            sublayers
        } else {
            sublayers.multiply(&flatten_depth())
        };
        let parent = sublayers.multiply(&transform);
        host.sublayers
            .iter()
            .rev()
            .any(|&child| visit(objc, child, drawable, parent, canvas, depth + 1))
    }

    let canvas = CGSize {
        width: screen.size.height,
        height: screen.size.width,
    };
    roots.iter().rev().any(|&root| {
        visit(&env.objc, root, drawable, Matrix::identity(), canvas, 0)
    })
}

fn flatten_depth() -> Matrix<4> {
    let mut columns = *Matrix::<4>::identity().columns();
    columns[2][2] = 0.0;
    Matrix::from_columns(columns)
}

/// Convert the axis-aligned screen extents of layer bounds to glScissor
/// coordinates and intersect them with the ancestor's clipping region.
fn layer_scissor(
    bounds: CGRect,
    transform: Matrix<4>,
    scale: f32,
    framebuffer_height: f32,
    ancestor: Option<[i32; 4]>,
) -> Option<[i32; 4]> {
    let x = bounds.origin.x;
    let y = bounds.origin.y;
    let right = x + bounds.size.width;
    let bottom = y + bounds.size.height;
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for (x, y) in [(x, y), (right, y), (right, bottom), (x, bottom)] {
        let [x, y, _, w] = transform.transform([x, y, 0.0, 1.0]);
        if w <= 0.0 {
            // The projected bounds cross the viewing plane. Use the
            // ancestor clip instead of clipping a potentially visible edge.
            return ancestor;
        }
        for (axis, value) in [x / w * scale, framebuffer_height - y / w * scale].into_iter().enumerate() {
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
        }
    }
    let mut rect = [
        min[0].floor() as i32, min[1].floor() as i32,
        max[0].ceil() as i32, max[1].ceil() as i32,
    ];
    if let Some(parent) = ancestor {
        rect[0] = rect[0].max(parent[0]);
        rect[1] = rect[1].max(parent[1]);
        rect[2] = rect[2].min(parent[2]);
        rect[3] = rect[3].min(parent[3]);
    }
    Some(rect)
}

unsafe fn apply_scissor(gles: &mut dyn GLES, clip: Option<[i32; 4]>) {
    if let Some([left, bottom, right, top]) = clip {
        gles.Enable(gles11::SCISSOR_TEST);
        gles.Scissor(left, bottom,
            right.saturating_sub(left).max(0), top.saturating_sub(bottom).max(0));
    } else {
        gles.Disable(gles11::SCISSOR_TEST);
    }
}

/// Traverses the layer tree and draws each layer.
unsafe fn composite_layer_recursive(
    env: &mut Environment,
    animation_state: &mut animation::State,
    layer: id,
    cumulative_transform: Matrix<4>,
    opacity: CGFloat,
    scale: f32,
    framebuffer_height: f32,
    ancestor_clip: Option<[i32; 4]>,
) {
    // TODO: this can't handle zPosition among other things, but it is not
    //       supported yet :)
    // TODO: back-to-front drawing is not efficient, could we use front-to-back?

    // This is both acting as the presentationLayer and the private render layer
    // It might need to be reworked in the future into a guest presentationLayer
    //
    // PERF: the presentation layer is a clone of the layer's host object.
    // For a CAEAGLLayer presented through the compositor that would clone a
    // full frame of pixels (hundreds of KB to several MB) every time it is
    // composited, so take the pixels out for the duration of the clone and
    // leave only a placeholder (with the real dimensions) in the copy — the
    // upload below reads the pixels from the original layer anyway.
    let presented_pixels = env
        .objc
        .borrow_mut::<CALayerHostObject>(layer)
        .presented_pixels
        .take();
    let mut host_obj = animation_state.create_presentation_layer(env, layer);
    if let Some((pixels, width, height)) = presented_pixels {
        host_obj.presented_pixels = Some((Vec::new(), width, height));
        env.objc
            .borrow_mut::<CALayerHostObject>(layer)
            .presented_pixels = Some((pixels, width, height));
    }

    // DIAG (TOUCHHLE_DUMP_LAYER_TREE=1): what an animated layer looks like to
    // the compositor. The layer-tree dump above reads the model layer, which
    // can be fully visible while an animation holds the presentation layer at
    // opacity 0.
    if crate::env_flag_cached!("TOUCHHLE_DUMP_LAYER_TREE")
        && !(host_obj.animations.is_empty() && host_obj.anonymous_animations.is_empty())
    {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        if N.fetch_add(1, Ordering::Relaxed) % 120 == 0 {
            log!(
                "PRESENTATION layer={:?} opacity={} hidden={} bounds={:?} pos={:?} animations={}",
                layer,
                host_obj.opacity,
                host_obj.hidden,
                host_obj.bounds,
                host_obj.position,
                host_obj.animations.len() + host_obj.anonymous_animations.len()
            );
        }
    }

    if host_obj.hidden {
        return;
    }

    let cumulative_transform = host_obj.compositing_transform().multiply(&cumulative_transform);
    // Report the transform used to draw the readback surface, including
    // this layer and its ancestors. Limit output per emulated app.
    if let Some((_, width, height)) = &host_obj.presented_pixels {
        let geometry = (layer, *width, *height, cumulative_transform);
        let state = &mut env.framework_state.core_animation.composition;
        if state.readback_geometry_reports < 4
            && state.last_readback_geometry.as_ref() != Some(&geometry)
        {
            state.last_readback_geometry = Some(geometry);
            state.readback_geometry_reports += 1;
            let window = env.window();
            log!(
                "PRESENT-GEOM readback layer={layer:?} pixels={width}x{height} \
                 bounds={:?} modelview={cumulative_transform:?} screen_rotation={:?} \
                 orientation={:?} viewport={:?}",
                host_obj.bounds,
                window.compositor_rotation_matrix(),
                window.current_rotation(),
                window.gl_viewport(),
            );
        }
    }
    let children_transform = {
        let transform = host_obj.compositing_sublayer_transform();
        let transform = if host_obj.preserves_3d {
            transform
        } else {
            transform.multiply(&flatten_depth())
        };
        transform.multiply(&cumulative_transform)
    };
    let opacity = opacity * host_obj.opacity;
    if opacity <= 0.0 || host_obj.preserves_3d {
        // Transform layers contribute geometry and opacity to each child.
        // Transparent descendants still advance their animations.
        composite_sublayers(
            env, animation_state, host_obj.sublayers, children_transform,
            opacity, scale, framebuffer_height, ancestor_clip,
        );
        return;
    }

    let window = env.window.as_mut().unwrap();
    let mut gles = window.make_internal_gl_ctx_current();
    if host_obj.double_sided {
        gles.Disable(gles11::CULL_FACE);
    } else {
        gles.Enable(gles11::CULL_FACE);
    }
    let bounds = host_obj.bounds;
    gles.MatrixMode(gles11::MODELVIEW);
    load_matrix(
        gles.as_mut(),
        Matrix::<4>::from(&Matrix::scale_2d(bounds.size.width, bounds.size.height))
            .multiply(&Matrix::translate_3d(bounds.origin.x, bounds.origin.y, 0.0))
            .multiply(&cumulative_transform),
    );

    let clip = if host_obj.masks_to_bounds {
        let clip = layer_scissor(
            host_obj.bounds, cumulative_transform, scale, framebuffer_height, ancestor_clip,
        );
        apply_scissor(gles.as_mut(), clip);
        clip
    } else {
        ancestor_clip
    };

    // Draw background color, if any
    let have_background = if let Some(background_color) = host_obj.background_color {
        let misc = env
            .framework_state
            .core_animation
            .composition
            .misc_gl_objects
            .as_ref()
            .unwrap();

        let CGColorHostObject { r, g, b, a, .. } = background_color;
        gles.Color4f(
            r * a * opacity,
            g * a * opacity,
            b * a * opacity,
            a * opacity,
        );
        gles.Enable(gles11::BLEND);
        gles.BlendFunc(gles11::ONE, gles11::ONE_MINUS_SRC_ALPHA);

        let radius = host_obj.corner_radius;
        if radius == 0.0 {
            gles.Disable(gles11::TEXTURE_2D);
            gles.DisableClientState(gles11::TEXTURE_COORD_ARRAY);

            gles.EnableClientState(gles11::VERTEX_ARRAY);
            gles.BindBuffer(gles11::ARRAY_BUFFER, misc.basic_square_buffer);
            gles.VertexPointer(2, gles11::FLOAT, 0, 0 as *const GLvoid);

            gles.DrawElements(
                gles11::TRIANGLES,
                SQUARE_INDICES.len() as _,
                gles11::UNSIGNED_BYTE,
                0 as *const GLvoid,
            );
        } else {
            gles.Enable(gles11::TEXTURE_2D);
            gles.BindTexture(gles11::TEXTURE_2D, misc.rounded_corner_texture);
            gles.EnableClientState(gles11::TEXTURE_COORD_ARRAY);
            gles.BindBuffer(gles11::ARRAY_BUFFER, misc.rounded_tex_coord_buffer);
            gles.TexCoordPointer(2, gles11::FLOAT, 0, 0 as *const GLvoid);

            gles.EnableClientState(gles11::VERTEX_ARRAY);
            gles.BindBuffer(gles11::ARRAY_BUFFER, misc.rounded_vertex_buffer);
            upload_slice(
                gles.as_mut(),
                gles11::ARRAY_BUFFER,
                &make_9patch_coords(
                    [
                        0.0,
                        (radius / host_obj.bounds.size.width).min(0.5),
                        (1.0 - radius / host_obj.bounds.size.width).max(0.5),
                        1.0,
                    ],
                    [
                        0.0,
                        (radius / host_obj.bounds.size.height).min(0.5),
                        (1.0 - radius / host_obj.bounds.size.height).max(0.5),
                        1.0,
                    ],
                ),
                gles11::DYNAMIC_DRAW,
            );
            gles.VertexPointer(2, gles11::FLOAT, 0, 0 as *const GLvoid);

            gles.DrawElements(
                gles11::TRIANGLES,
                INDICES_PER_9PATCH as _,
                gles11::UNSIGNED_BYTE,
                0 as *const GLvoid,
            );
        };

        true
    } else {
        false
    };

    // Draw background pattern image (tiled), if any
    let have_background = if host_obj.background_pattern_cg_image != nil {
        let pattern_cg = host_obj.background_pattern_cg_image;
        let image = cg_image::borrow_image(&env.objc, pattern_cg);
        let (img_w, img_h) = image.dimensions();

        // Get or create the cached GL texture for this pattern
        let pattern_tex = {
            let orig = env.objc.borrow::<CALayerHostObject>(layer);
            orig.background_pattern_gles_texture
        };
        let tex = if let Some(t) = pattern_tex {
            t
        } else {
            let mut t: GLuint = 0;
            gles.GenTextures(1, &mut t);
            gles.BindTexture(gles11::TEXTURE_2D, t);
            let pixels = image.pixels();
            upload_rgba8_pixels(gles.as_mut(), pixels, (img_w, img_h), None);
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_WRAP_S,
                gles11::REPEAT as _,
            );
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_WRAP_T,
                gles11::REPEAT as _,
            );
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_MIN_FILTER,
                gles11::NEAREST as _,
            );
            gles.TexParameteri(
                gles11::TEXTURE_2D,
                gles11::TEXTURE_MAG_FILTER,
                gles11::NEAREST as _,
            );
            env.objc
                .borrow_mut::<CALayerHostObject>(layer)
                .background_pattern_gles_texture = Some(t);
            t
        };
        gles.BindTexture(gles11::TEXTURE_2D, tex);

        // Compute tiled texture coordinates
        let tile_x = host_obj.bounds.size.width / img_w as f32;
        let tile_y = host_obj.bounds.size.height / img_h as f32;
        let tiled_coords: [f32; 8] = [0.0, tile_y, 0.0, 0.0, tile_x, tile_y, tile_x, 0.0];

        let misc = env
            .framework_state
            .core_animation
            .composition
            .misc_gl_objects
            .as_ref()
            .unwrap();

        gles.Color4f(opacity, opacity, opacity, opacity);
        gles.Enable(gles11::BLEND);
        gles.BlendFunc(gles11::ONE, gles11::ONE_MINUS_SRC_ALPHA);
        gles.Enable(gles11::TEXTURE_2D);

        gles.EnableClientState(gles11::VERTEX_ARRAY);
        gles.BindBuffer(gles11::ARRAY_BUFFER, misc.basic_square_buffer);
        gles.VertexPointer(2, gles11::FLOAT, 0, 0 as *const GLvoid);

        gles.EnableClientState(gles11::TEXTURE_COORD_ARRAY);
        gles.BindBuffer(gles11::ARRAY_BUFFER, 0);
        gles.TexCoordPointer(2, gles11::FLOAT, 0, tiled_coords.as_ptr() as *const GLvoid);

        gles.DrawElements(
            gles11::TRIANGLES,
            SQUARE_INDICES.len() as _,
            gles11::UNSIGNED_BYTE,
            0 as *const GLvoid,
        );

        true
    } else {
        have_background
    };

    let need_texture = host_obj.presented_pixels.is_some()
        || host_obj.contents != nil
        || host_obj.cg_context.is_some();
    // A CoreSurface can change through a guest CPU pointer while its layer
    // retains the same contents object between frames; re-convert and
    // re-upload only when its backing bytes actually changed.
    let surface_changed = core_surface::surface(&env.objc, host_obj.contents)
        .is_some_and(|surface| surface.needs_recomposite(&env.mem, host_obj.opaque));
    // CGBitmapContextGetData exposes a writable pointer. Stores through
    // it do not call setNeedsDisplay or change the backing object's id.
    let bitmap_exposed = host_obj.contents == nil
        && host_obj.presented_pixels.is_none()
        && host_obj.cg_context.is_some_and(|ctx| cg_bitmap_context::data_exposed(&env.objc, ctx));
    let need_update = need_texture
        && (!host_obj.gles_texture_is_up_to_date || surface_changed || bitmap_exposed);

    if need_texture {
        if let Some(texture) = host_obj.gles_texture {
            gles.BindTexture(gles11::TEXTURE_2D, texture);
        } else {
            assert!(!host_obj.gles_texture_is_up_to_date);
            let mut texture = 0;
            gles.GenTextures(1, &mut texture);
            gles.BindTexture(gles11::TEXTURE_2D, texture);
            // Update original layer texture
            env.objc.borrow_mut::<CALayerHostObject>(layer).gles_texture = Some(texture);
        }
    }

    // Dimensions of the texture storage that already exists (if any), so the
    // uploads below can update it in place.
    let mut texture_size = host_obj.gles_texture_size;

    // Update original layer texture with CAEAGLLayer pixels (slow path), if any
    if need_update {
        let original_host_obj = env.objc.borrow_mut::<CALayerHostObject>(layer);
        if let Some((ref mut pixels, width, height)) = original_host_obj.presented_pixels {
            // The pixels are always RGBA, but if the layer is opaque then the
            // alpha channel is meant to be ignored. glTexImage2D() has no
            // option to ignore it, so let's manually set them to 255.
            if original_host_obj.opaque {
                let mut i = 3;
                while i < pixels.len() {
                    pixels[i] = 255;
                    i += 4;
                }
            }

            texture_size = Some(upload_rgba8_pixels(
                gles.as_mut(),
                pixels,
                (width, height),
                texture_size,
            ));
        }
    }

    // Update texture with CGImageRef or CGContextRef pixels, if any
    if need_update {
        if let Some(surface) = core_surface::surface(&env.objc, host_obj.contents) {
            if let Some(image) = surface.image(&env.mem, host_obj.opaque) {
                texture_size = Some(upload_rgba8_pixels(
                    gles.as_mut(), image.pixels(), image.dimensions(), texture_size,
                ));
                surface.mark_composited(&env.mem, host_obj.opaque);
            } else {
                texture_size = None;
            }
        } else if host_obj.contents != nil {
            let image = cg_image::borrow_image(&env.objc, host_obj.contents);

            // No special handling for opacity is needed here: the alpha channel
            // on an image is meaningful and won't be ignored.
            texture_size = Some(upload_rgba8_pixels(
                gles.as_mut(),
                image.pixels(),
                image.dimensions(),
                texture_size,
            ));
        } else if let Some(cg_context) = host_obj.cg_context {
            // Make sure this is in sync with the code in ca_layer.rs that
            // sets up the context!
            let (width, height, data) = cg_bitmap_context::get_data(&env.objc, cg_context);
            let size = width * height * 4;
            let pixels = env.mem.bytes_at(data.cast(), size);
            let pixels = if cg_bitmap_context::is_bgrx(&env.objc, cg_context) {
                let rgba = &mut env.framework_state.core_animation.composition.layer_rgba;
                opaque_bgrx_to_rgba(pixels, rgba);
                rgba.as_slice()
            } else {
                pixels
            };
            texture_size = Some(upload_rgba8_pixels(
                gles.as_mut(),
                pixels,
                (width, height),
                texture_size,
            ));
        }
    }

    if need_update {
        // Update original layer fields
        let original_host_obj = env.objc.borrow_mut::<CALayerHostObject>(layer);
        original_host_obj.gles_texture_is_up_to_date = true;
        original_host_obj.gles_texture_size = texture_size;
    }

    // Draw texture, if any
    if let Some(dimensions) = texture_size.filter(|_| need_texture) {
        let misc = env
            .framework_state
            .core_animation
            .composition
            .misc_gl_objects
            .as_ref()
            .unwrap();

        let mut cropped_tex_coords = None;
        // Must outlive the draw call, which reads it.
        let partial_tex_coords;
        // Apply gravity in local points before applying the layer transform.
        // Video and EAGL frames use the same geometry as assigned images.
        if (host_obj.contents != nil || host_obj.presented_pixels.is_some())
            && host_obj.contents_gravity != kCAGravityResize
        {
            let (width, height) = dimensions;
            let scale = host_obj.contents_scale;
            let part = host_obj.contents_rect.size;
            let size = CGSize {
                width: width as CGFloat * part.width / scale,
                height: height as CGFloat * part.height / scale,
            };
            let mut rect = contents_rect_for_gravity(
                &host_obj.contents_gravity,
                host_obj.bounds,
                size,
            );
            if host_obj.contents == nil {
                let (clipped, crop) = clip_presented_contents(rect, host_obj.bounds);
                rect = clipped;
                cropped_tex_coords = crop;
            }
            gles.MatrixMode(gles11::MODELVIEW);
            load_matrix(
                gles.as_mut(),
                Matrix::<4>::from(&Matrix::scale_2d(rect.size.width, rect.size.height))
                    .multiply(&Matrix::translate_3d(rect.origin.x, rect.origin.y, 0.0))
                    .multiply(&cumulative_transform),
            );
        }

        gles.Color4f(opacity, opacity, opacity, opacity);
        // Apple: `opaque` "affects only the backing store managed by Core
        // Animation. If you assign an image with an alpha channel to the
        // layer's contents property, that image retains its alpha channel
        // regardless of the value of this property."
        // https://developer.apple.com/documentation/quartzcore/calayer/1410763-isopaque
        if opacity == 1.0 && host_obj.opaque && !have_background && host_obj.contents == nil {
            gles.Disable(gles11::BLEND);
        } else {
            gles.Enable(gles11::BLEND);
            gles.BlendFunc(gles11::ONE, gles11::ONE_MINUS_SRC_ALPHA);
        }

        gles.EnableClientState(gles11::VERTEX_ARRAY);
        gles.BindBuffer(gles11::ARRAY_BUFFER, misc.basic_square_buffer);
        gles.VertexPointer(2, gles11::FLOAT, 0, 0 as *const GLvoid);

        gles.EnableClientState(gles11::TEXTURE_COORD_ARRAY);
        // Normal images will have top-to-bottom row order, but OpenGL ES
        // expects bottom-to-top, so flip the UVs in that case.
        if let Some(coords) = &cropped_tex_coords {
            gles.BindBuffer(gles11::ARRAY_BUFFER, 0);
            gles.TexCoordPointer(2, gles11::FLOAT, 0, coords.as_ptr().cast());
        } else {
            let top_down_backing = host_obj.presented_pixels.is_none()
                && host_obj.cg_context.is_some_and(|ctx| {
                    cg_bitmap_context::layer_rows_top_down(&env.objc, ctx)
                });
            let top_down = host_obj.contents != nil || top_down_backing;
            partial_tex_coords = contents_rect_tex_coords(host_obj.contents_rect, top_down);
            if let Some(coords) = &partial_tex_coords {
                gles.BindBuffer(gles11::ARRAY_BUFFER, 0);
                gles.TexCoordPointer(2, gles11::FLOAT, 0, coords.as_ptr().cast());
            } else {
                let tex_coord_buffer = if top_down {
                    misc.basic_square_buffer
                } else {
                    misc.flipped_square_buffer
                };
                gles.BindBuffer(gles11::ARRAY_BUFFER, tex_coord_buffer);
                gles.TexCoordPointer(2, gles11::FLOAT, 0, 0 as *const GLvoid);
            }
        }
        gles.Enable(gles11::TEXTURE_2D);
        gles.DrawElements(
            gles11::TRIANGLES,
            SQUARE_INDICES.len() as _,
            gles11::UNSIGNED_BYTE,
            0 as *const GLvoid,
        );
    }
    std::mem::drop(gles);

    composite_sublayers(
        env, animation_state, host_obj.sublayers, children_transform,
        opacity, scale, framebuffer_height, clip,
    );
    if host_obj.masks_to_bounds {
        let mut gles = env.window.as_mut().unwrap().make_internal_gl_ctx_current();
        apply_scissor(gles.as_mut(), ancestor_clip);
    }
}

unsafe fn composite_sublayers(
    env: &mut Environment,
    animation_state: &mut animation::State,
    mut sublayers: Vec<id>,
    transform: Matrix<4>,
    opacity: CGFloat,
    scale: f32,
    framebuffer_height: f32,
    clip: Option<[i32; 4]>,
) {
    // Sort sublayers by zPosition for correct back-to-front compositing.
    // Per Apple's CALayer documentation (iOS 2.0+):
    //   "Sublayers that share the same value in their zPosition property
    //    are rendered in the order they appear in the sublayers array."
    sublayers.sort_by(|&a, &b| CALayerHostObject::compare_z_position(&env.objc, a, b));
    for child_layer in sublayers {
        composite_layer_recursive(
            env,
            animation_state,
            child_layer,
            transform,
            opacity,
            scale,
            framebuffer_height,
            clip,
        )
    }
}

const FLOATS_PER_POINT: usize = 2;
const BASIC_SQUARE_POINTS: [f32; 4 * FLOATS_PER_POINT] = [0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0];
const SQUARE_INDICES: [u8; 6] = [0, 1, 2, 2, 1, 3];
const FLIPPED_SQUARE_POINTS: [f32; 4 * FLOATS_PER_POINT] = [0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0];
/// Texture coordinates for showing only a part of the contents, or `None` if
/// all of it is shown. `contentsRect` is in units of the contents' size, with
/// the origin in its top left corner. Apps switch between the pictures of a
/// sprite sheet with it.
/// <https://developer.apple.com/documentation/quartzcore/calayer/1410866-contentsrect>
fn contents_rect_tex_coords(rect: CGRect, top_down: bool) -> Option<[f32; 8]> {
    let CGRect { origin, size } = rect;
    let (left, top, width, height) = (origin.x, origin.y, size.width, size.height);
    if (left, top, width, height) == (0.0, 0.0, 1.0, 1.0) {
        return None;
    }
    let mut coords = BASIC_SQUARE_POINTS;
    for point in coords.chunks_exact_mut(FLOATS_PER_POINT) {
        point[0] = left + point[0] * width;
        point[1] = top + point[1] * height;
        if !top_down {
            point[1] = 1.0 - point[1];
        }
    }
    Some(coords)
}

/// Clip an oversized frame in layer coordinates and sample the same region
/// of the texture. Descendants and hit testing keep the real layer bounds.
fn clip_presented_contents(rect: CGRect, bounds: CGRect) -> (CGRect, Option<[f32; 8]>) {
    let clipped = rect_intersection(rect, bounds);
    if clipped == CGRectNull {
        return (CGRect::default(), None);
    }
    if clipped == rect {
        return (rect, None);
    }
    let left = (clipped.origin.x - rect.origin.x) / rect.size.width;
    let top = (clipped.origin.y - rect.origin.y) / rect.size.height;
    let right = left + clipped.size.width / rect.size.width;
    let bottom = top + clipped.size.height / rect.size.height;
    // The first vertex is the lower-left corner in layer coordinates. Frame
    // pixels from the decoder or glReadPixels are stored bottom-up.
    (
        clipped,
        Some([
            left,
            1.0 - bottom,
            left,
            1.0 - top,
            right,
            1.0 - bottom,
            right,
            1.0 - top,
        ]),
    )
}

// Opaque iOS bitmap backings have an unused high byte. Keep guest
// storage intact when converting little-endian xRGB to GL's RGBA.
fn opaque_bgrx_to_rgba(pixels: &[u8], rgba: &mut Vec<u8>) {
    rgba.resize(pixels.len(), 0);
    for (src, dst) in pixels.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
    }
}

#[cfg(test)]
mod presented_contents_tests {
    use super::*;
    use crate::frameworks::core_animation::ca_layer::{
        kCAGravityResizeAspect, kCAGravityResizeAspectFill,
    };
    use crate::frameworks::core_graphics::CGPoint;

    #[test]
    fn contents_rect_selects_part_of_the_image() {
        let rect = |x, y, width, height| CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width, height },
        };
        assert_eq!(contents_rect_tex_coords(rect(0.0, 0.0, 1.0, 1.0), true), None);
        // The second of four pictures stacked on top of each other.
        let second = rect(0.0, 0.25, 1.0, 0.25);
        assert_eq!(
            contents_rect_tex_coords(second, true),
            Some([0.0, 0.5, 0.0, 0.25, 1.0, 0.5, 1.0, 0.25])
        );
        assert_eq!(
            contents_rect_tex_coords(second, false),
            Some([0.0, 0.5, 0.0, 0.75, 1.0, 0.5, 1.0, 0.75])
        );
        assert_eq!(
            contents_rect_tex_coords(rect(0.0, 0.0, 1.0, 1.0 + 1.0), false),
            Some([0.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0])
        );
    }

    #[test]
    fn opaque_pixels_ignore_padding_and_refresh_after_direct_writes() {
        let mut rgba = Vec::new();
        opaque_bgrx_to_rgba(&[1, 2, 3, 0, 4, 5, 6, 42], &mut rgba);
        assert_eq!(rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
        opaque_bgrx_to_rgba(&[7, 8, 9, 0], &mut rgba);
        assert_eq!(rgba, [9, 8, 7, 255]);
    }

    #[test]
    fn only_a_fullscreen_upright_drawable_can_use_the_landscape_canvas() {
        use crate::frameworks::core_graphics::CGPoint;
        let canvas = CGSize { width: 480.0, height: 320.0 };
        let bounds = CGRect { origin: CGPoint::default(), size: canvas };
        assert!(covers_landscape_canvas(bounds, Matrix::identity(), canvas));
        let shifted = Matrix::translate_3d(20.0, 0.0, 0.0);
        assert!(!covers_landscape_canvas(bounds, shifted, canvas));
        let rotated = Matrix::from(&Matrix::z_rotation(std::f32::consts::FRAC_PI_2));
        assert!(!covers_landscape_canvas(bounds, rotated, canvas));
        let portrait = CGRect {
            origin: CGPoint::default(),
            size: CGSize { width: 320.0, height: 480.0 },
        };
        assert!(!covers_landscape_canvas(portrait, Matrix::identity(), canvas));
    }

    #[test]
    fn fits_and_crops_video_in_local_layer_coordinates() {
        let bounds = CGRect {
            origin: CGPoint { x: 10.0, y: 20.0 },
            size: CGSize { width: 480.0, height: 320.0 },
        };
        let video_size = CGSize { width: 640.0, height: 320.0 };
        let fit = contents_rect_for_gravity(kCAGravityResizeAspect, bounds, video_size);
        assert_eq!(
            clip_presented_contents(fit, bounds),
            (
                CGRect {
                    origin: CGPoint { x: 10.0, y: 60.0 },
                    size: CGSize { width: 480.0, height: 240.0 },
                },
                None,
            )
        );
        let fill = contents_rect_for_gravity(kCAGravityResizeAspectFill, bounds, video_size);
        assert_eq!(
            clip_presented_contents(fill, bounds),
            (bounds, Some([0.125, 0.0, 0.125, 1.0, 0.875, 0.0, 0.875, 1.0]))
        );
    }
}

const FLOATS_PER_9PATCH: usize = BASIC_SQUARE_POINTS.len() * 3 * 3;
const INDICES_PER_9PATCH: usize = SQUARE_INDICES.len() * 3 * 3;

fn make_9patch_coords(x_edges: [f32; 4], y_edges: [f32; 4]) -> [f32; FLOATS_PER_9PATCH] {
    let mut out_points = [0.0; FLOATS_PER_9PATCH];
    for (i, out_points_chunk) in out_points
        .chunks_exact_mut(BASIC_SQUARE_POINTS.len())
        .enumerate()
    {
        let (x, y) = (i % 3, i / 3);

        for (dst_xy, src_xy) in out_points_chunk
            .chunks_exact_mut(2)
            .zip(BASIC_SQUARE_POINTS.chunks_exact(2))
        {
            let (x1, x2) = (x_edges[x], x_edges[x + 1]);
            let (y1, y2) = (y_edges[y], y_edges[y + 1]);
            dst_xy[0] = x1 + src_xy[0] * (x2 - x1);
            dst_xy[1] = y1 + src_xy[1] * (y2 - y1);
        }
    }
    out_points
}

fn make_9patch_indices() -> [u8; INDICES_PER_9PATCH] {
    let mut out_indices = [0; SQUARE_INDICES.len() * 3 * 3];
    for (i, out_indices_chunk) in out_indices
        .chunks_exact_mut(SQUARE_INDICES.len())
        .enumerate()
    {
        for (out_index, in_index) in out_indices_chunk
            .iter_mut()
            .zip(SQUARE_INDICES.iter().copied())
        {
            *out_index = in_index + i as u8 * (BASIC_SQUARE_POINTS.len() / FLOATS_PER_POINT) as u8;
        }
    }
    out_indices
}

unsafe fn upload_slice<T: SafeWrite>(
    gles: &mut dyn GLES,
    target: GLenum,
    data: &[T],
    usage: GLenum,
) {
    gles.BufferData(
        target,
        std::mem::size_of_val(data) as _,
        data.as_ptr() as *const _,
        usage,
    )
}

/// Upload RGBA8 `pixels` to the texture bound to `GL_TEXTURE_2D`.
///
/// `current_size` is the size of the storage the texture already has (if it
/// was uploaded to before); when it matches, the contents are replaced in
/// place with `glTexSubImage2D`, which lets the driver update the existing
/// allocation instead of orphaning it and allocating a new one on every
/// change (a measurable per-frame cost for layers that update continuously,
/// e.g. a CAEAGLLayer presented through the compositor). Returns the size of
/// the texture storage afterwards.
unsafe fn upload_rgba8_pixels(
    gles: &mut dyn GLES,
    pixels: &[u8],
    dimensions: (u32, u32),
    current_size: Option<(u32, u32)>,
) -> (u32, u32) {
    if current_size == Some(dimensions) {
        with_tight_rows(gles, Rows::Upload, |gles| {
            gles.TexSubImage2D(
                gles11::TEXTURE_2D,
                0,
                0,
                0,
                dimensions.0 as _,
                dimensions.1 as _,
                gles11::RGBA,
                gles11::UNSIGNED_BYTE,
                pixels.as_ptr() as *const _,
            )
        });
        // The parameters below were already applied when the storage was
        // first created.
        return dimensions;
    }
    with_tight_rows(gles, Rows::Upload, |gles| {
        gles.TexImage2D(
            gles11::TEXTURE_2D,
            0,
            gles11::RGBA as _,
            dimensions.0 as _,
            dimensions.1 as _,
            0,
            gles11::RGBA,
            gles11::UNSIGNED_BYTE,
            pixels.as_ptr() as *const _,
        )
    });
    gles.TexParameteri(
        gles11::TEXTURE_2D,
        gles11::TEXTURE_MIN_FILTER,
        gles11::LINEAR as _,
    );
    gles.TexParameteri(
        gles11::TEXTURE_2D,
        gles11::TEXTURE_MAG_FILTER,
        gles11::LINEAR as _,
    );
    // Force CLAMP_TO_EDGE on both axes. The CAEAGLLayer pixel buffers we
    // upload here are virtually always NPOT (e.g. 480x320, 320x480), and
    // strict ES 1.1 drivers without GL_OES_texture_npot only support NPOT
    // textures with CLAMP_TO_EDGE wrapping; with GL_REPEAT the texture is
    // "incomplete" and samples as (0,0,0,1), making the whole composited
    // window appear black on Mali and similar tile-based GPUs even though
    // more permissive drivers (Mesa Zink, desktop GL) silently accept it.
    gles.TexParameteri(
        gles11::TEXTURE_2D,
        gles11::TEXTURE_WRAP_S,
        gles11::CLAMP_TO_EDGE as _,
    );
    gles.TexParameteri(
        gles11::TEXTURE_2D,
        gles11::TEXTURE_WRAP_T,
        gles11::CLAMP_TO_EDGE as _,
    );
    dimensions
}
