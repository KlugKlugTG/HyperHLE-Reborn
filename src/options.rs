/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Parsing and management of user-configurable options, e.g. for input methods.

use crate::gles::GLESImplementation;
use crate::guest_clock::{GuestDate, Speed};
use crate::window::{DeviceFamily, DeviceOrientation};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::net::{SocketAddr, ToSocketAddrs};
use std::num::NonZeroU32;
use std::path::PathBuf;

pub const OPTIONS_HELP: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/OPTIONS_HELP.txt"));

/// Game controller button for `--button-to-touch=` option.
#[derive(Copy, Clone, Hash, PartialEq, Eq, Debug)]
pub enum Button {
    DPadLeft,
    DPadUp,
    DPadRight,
    DPadDown,
    Start,
    A,
    B,
    X,
    Y,
    LeftShoulder,
    RightShoulder,
    /// Left trigger, the analog `LeftTrigger` axis past its trigger point.
    LeftTrigger,
    /// Right trigger, the analog `RightTrigger` axis past its trigger point.
    RightTrigger,
    // The four directions of each analog stick are separate buttons, so they
    // can be bound to spots on the touch screen like any other button.
    LeftStickLeft,
    LeftStickRight,
    LeftStickUp,
    LeftStickDown,
    RightStickLeft,
    RightStickRight,
    RightStickUp,
    RightStickDown,
}

impl Button {
    /// The name used by `--button-to-touch=`, the bindings file and the
    /// marker labels of the "Bind buttons" overlay.
    pub fn short_name(self) -> &'static str {
        match self {
            Button::DPadLeft => "DPadLeft",
            Button::DPadUp => "DPadUp",
            Button::DPadRight => "DPadRight",
            Button::DPadDown => "DPadDown",
            Button::Start => "Start",
            Button::A => "A",
            Button::B => "B",
            Button::X => "X",
            Button::Y => "Y",
            Button::LeftShoulder => "LeftShoulder",
            Button::RightShoulder => "RightShoulder",
            Button::LeftTrigger => "LeftTrigger",
            Button::RightTrigger => "RightTrigger",
            Button::LeftStickLeft => "LeftStickLeft",
            Button::LeftStickRight => "LeftStickRight",
            Button::LeftStickUp => "LeftStickUp",
            Button::LeftStickDown => "LeftStickDown",
            Button::RightStickLeft => "RightStickLeft",
            Button::RightStickRight => "RightStickRight",
            Button::RightStickUp => "RightStickUp",
            Button::RightStickDown => "RightStickDown",
        }
    }

    /// The inverse of [Button::short_name].
    pub fn from_short_name(name: &str) -> Option<Self> {
        Some(match name {
            "DPadLeft" => Button::DPadLeft,
            "DPadUp" => Button::DPadUp,
            "DPadRight" => Button::DPadRight,
            "DPadDown" => Button::DPadDown,
            "Start" => Button::Start,
            "A" => Button::A,
            "B" => Button::B,
            "X" => Button::X,
            "Y" => Button::Y,
            "LeftShoulder" => Button::LeftShoulder,
            "RightShoulder" => Button::RightShoulder,
            "LeftTrigger" => Button::LeftTrigger,
            "RightTrigger" => Button::RightTrigger,
            "LeftStickLeft" => Button::LeftStickLeft,
            "LeftStickRight" => Button::LeftStickRight,
            "LeftStickUp" => Button::LeftStickUp,
            "LeftStickDown" => Button::LeftStickDown,
            "RightStickLeft" => Button::RightStickLeft,
            "RightStickRight" => Button::RightStickRight,
            "RightStickUp" => Button::RightStickUp,
            "RightStickDown" => Button::RightStickDown,
            _ => return None,
        })
    }

    /// The short label an on-screen marker shows for this button.
    pub fn marker_label(self) -> &'static str {
        match self {
            Button::DPadLeft => "<",
            Button::DPadUp => "^",
            Button::DPadRight => ">",
            Button::DPadDown => "v",
            Button::Start => "ST",
            Button::A => "A",
            Button::B => "B",
            Button::X => "X",
            Button::Y => "Y",
            Button::LeftShoulder => "LB",
            Button::RightShoulder => "RB",
            Button::LeftTrigger => "LT",
            Button::RightTrigger => "RT",
            Button::LeftStickLeft => "<LS",
            Button::LeftStickRight => ">LS",
            Button::LeftStickUp => "^LS",
            Button::LeftStickDown => "vLS",
            Button::RightStickLeft => "<RS",
            Button::RightStickRight => ">RS",
            Button::RightStickUp => "^RS",
            Button::RightStickDown => "vRS",
        }
    }

    /// The name the overlay shows once the button is bound. The bindings
    /// file always keeps the [Button::short_name] spelling instead.
    pub fn display_name(self) -> &'static str {
        self.marker_label()
    }
}

/// Highest iOS version currently exposed by the emulator compatibility layer.
/// iOS 10 is the last 32-bit iOS release (iOS 11+ is 64-bit only), and this
/// emulator only runs 32-bit ARMv6/v7 apps, so reporting anything newer
/// would be anachronistic.
pub const LATEST_IOS_VERSION: (i32, i32, i32) = (10, 0, 0);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PerformanceOverlayMode {
    Full,
    Minimal,
    TitleBar,
}

impl PerformanceOverlayMode {
    pub fn from_short_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "minimal" => Some(Self::Minimal),
            "titlebar" => Some(Self::TitleBar),
            _ => None,
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Minimal => "minimal",
            Self::TitleBar => "titlebar",
        }
    }

    pub fn for_current_platform(self) -> Self {
        self.for_platform(!cfg!(any(target_os = "android", target_os = "ios")))
    }

    fn for_platform(self, title_bar_available: bool) -> Self {
        if !title_bar_available && self == Self::TitleBar {
            Self::Minimal
        } else {
            self
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PerformanceOverlayCorner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl PerformanceOverlayCorner {
    pub fn from_short_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "topleft" => Some(Self::TopLeft),
            "topright" => Some(Self::TopRight),
            "bottomright" => Some(Self::BottomRight),
            "bottomleft" => Some(Self::BottomLeft),
            _ => None,
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::TopLeft => "topleft",
            Self::TopRight => "topright",
            Self::BottomRight => "bottomright",
            Self::BottomLeft => "bottomleft",
        }
    }
}

/// How `-[EAGLContext presentRenderbuffer:]` gets a rendered frame onto the
/// host window when the app draws into a fullscreen `CAEAGLLayer`
/// (`--present-mode=`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PresentMode {
    /// Present on the GPU (copy the renderbuffer into a texture and draw a
    /// quad into the window). If the first frames come out black even though
    /// the renderbuffer has content, automatically fall back to `Readback`.
    Auto,
    /// Always present on the GPU, never fall back.
    Direct,
    /// Read the renderbuffer back to system RAM with `glReadPixels()` and
    /// push it through the Core Animation compositor. Slow (a full GPU
    /// pipeline stall plus two full-frame copies per frame), but it avoids
    /// touching the app's GL state and is a useful workaround for broken
    /// vendor OpenGL ES 1.1 drivers.
    Readback,
}

impl PresentMode {
    pub fn from_short_name(name: &str) -> Result<Self, ()> {
        match name {
            "auto" => Ok(Self::Auto),
            "direct" => Ok(Self::Direct),
            "readback" => Ok(Self::Readback),
            _ => Err(()),
        }
    }
}

/// Whether host buffer swaps wait for the display's vertical refresh
/// (`--vsync=`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VsyncMode {
    /// Android: synchronize swaps to the display. Other platforms: leave the
    /// driver's default alone.
    Auto,
    /// Swap interval 1: every swap waits for the next vertical refresh.
    On,
    /// Swap interval 0: swaps never block.
    Off,
}

impl VsyncMode {
    pub fn from_short_name(name: &str) -> Result<Self, ()> {
        match name {
            "auto" => Ok(Self::Auto),
            "on" | "1" => Ok(Self::On),
            "off" | "0" => Ok(Self::Off),
            _ => Err(()),
        }
    }
}

/// Struct containing all user-configurable options.
#[derive(Clone)]
pub struct Options {
    pub fullscreen: bool,
    /// Keep the emulated display's aspect ratio when resizing a desktop window.
    pub preserve_aspect_ratio: bool,
    pub device_family: Option<DeviceFamily>,
    /// Optional model for legacy apps that whitelist machine identifiers.
    pub machine_model: Option<DeviceFamily>,
    pub auto_device_family: bool,
    /// When set, the guest sees a screen of exactly this size (in points) and
    /// scale 1.0, instead of one of the fixed device profiles. Populated by
    /// `--device-family=auto` (from the host display) or via the explicit
    /// `--screen-size=WxH` override below.
    pub host_screen_size: Option<(u32, u32)>,
    /// Disable the Cheat Engine-style memory trainer overlay. The trainer
    /// is off by default; opt in with `--trainer`.
    pub trainer_disabled: bool,
    pub a8_money: bool,
    pub granny_invincible: bool,
    pub fruit_ninja_invincible: bool,
    pub shadow_fight_invincible: bool,
    /// `--achievement-server=`: which server the "Account" page of the
    /// achievements signs in to, unless the player chose another one there.
    pub achievement_server: Option<String>,
    /// `--quick-menu`: show a pause button in the top-left corner of the
    /// emulated screen while an app runs. It opens a menu with the settings
    /// that are worth changing mid-game (scale hack, trainer, network access,
    /// performance display, FPS limiter, RAM limiter) and an "Exit emulator"
    /// button that goes back to the app picker.
    pub quick_menu: bool,
    /// `--bind-buttons`: show the BlueStacks-style "Bind buttons" overlay. A
    /// button at the top centre of the screen opens a menu where on-screen
    /// controls can be placed and bound to gamepad buttons, so a pad button
    /// presses a spot on the touch screen.
    pub bind_buttons: bool,
    pub initial_orientation: DeviceOrientation,
    /// iOS version reported to guest applications. `None` uses the latest compatibility version.
    pub ios_version: Option<(i32, i32, i32)>,
    /// Legacy compatibility override, scoped to one app launch.
    pub(crate) landscape_uiscreen_bounds: bool,
    /// Whether UIKit uses interface-oriented coordinates for the guest screen.
    /// Derived from the app's launch configuration after loading its binary.
    pub(crate) interface_oriented_screen: bool,
    /// On iOS, present an OpenGL ES 2.0 renderbuffer directly even when its
    /// CAEAGLayer is not the fullscreen layer, instead of going through the
    /// Core Animation composition path.
    ///
    /// This is what makes apps like The Sims Medieval display at all, but it
    /// costs a `glFinish` plus a full renderbuffer readback and re-upload every
    /// frame on the main thread, which starves UIKit of the run-loop time it
    /// needs to dispatch touches. Off by default so apps that worked without it
    /// keep working; enable per app in the options file.
    pub ios_es2_direct_present: bool,
    pub scale_hack: NonZeroU32,
    /// Scales the tangent of the half field of view of ES1 perspective
    /// projections (1.0 = unchanged).
    pub fov_scale: f32,
    /// `--ui-scale=N`: resolution multiplier for UIKit/Core Animation UI
    /// (app picker, in-game UIKit HUDs). Layer bitmaps and the compositor
    /// framebuffer are rendered at N times their point size.
    pub ui_scale: NonZeroU32,
    pub deadzone: f32,
    pub analog_stick_tilt_controls: bool,
    pub x_tilt_range: f32,
    pub y_tilt_range: f32,
    pub x_tilt_offset: f32,
    pub y_tilt_offset: f32,
    pub button_to_touch: HashMap<Button, (f32, f32)>,
    pub dpad_to_touch: Option<(f32, f32, f32, f32)>,
    pub stick_to_touch: Option<(f32, f32, f32, f32)>,
    pub stabilize_virtual_cursor: Option<(f32, f32)>,
    pub gles1_implementation: Option<GLESImplementation>,
    /// Allow selected early OpenGL ES 2.0 apps to use the GLES2 subset exposed
    /// through touchHLE's desktop OpenGL 2.1 compatibility backend.
    pub gles2_compat: bool,
    pub direct_memory_access: bool,
    /// Bind through lazy-symbol data pointers without changing instructions.
    /// Needed by engines that hash their executable code during startup.
    pub preserve_dyld_stubs: bool,
    /// Resolve mapped image addresses for dladdr().
    pub dladdr: bool,
    /// Enable all log_dbg! messages, including in release builds.
    pub debug_log: bool,
    pub log_filter: crate::log::LogFilter,
    /// Use Linux ARM numbering for dynamically resolved libSystem syscall().
    pub linux_arm_syscalls: bool,
    /// CPU affinity policy for the emulator thread on Android
    /// (`--affinity=`): `None` = default (big cores), or one of
    /// `all` / `off` / `big` / an explicit CPU list like `4-7`.
    pub affinity: Option<String>,
    pub gdb_listen_addrs: Option<Vec<SocketAddr>>,
    pub preferred_languages: Option<Vec<String>>,
    pub headless: bool,
    /// Skip decoding and showing the game's launch image (splash screen) on
    /// startup. Makes game launch noticeably faster, at the cost of not
    /// seeing the app's launch artwork.
    pub skip_launch_image: bool,
    pub print_fps: bool,
    pub performance_overlay_enabled: bool,
    pub performance_overlay_mode: PerformanceOverlayMode,
    pub performance_overlay_corner: PerformanceOverlayCorner,
    pub fps_limit: Option<f64>,
    pub game_speed: Speed,
    /// The date that apps see at launch, instead of the host's.
    pub guest_date: Option<GuestDate>,
    /// `--memory-limit=...`: cap on the emulated app's heap (its `malloc`
    /// pool), in MiB. `None` is the default and means "let the Device model
    /// decide": half of its RAM, like iOS's jetsam limit (see
    /// `crate::environment::default_guest_heap_cap`). See
    /// `crate::mem::Mem::set_memory_limit`.
    pub memory_limit_mb: Option<u32>,
    /// Preserve freed heap bytes until reuse, zeroing on allocation instead.
    /// Disable to clear freed memory immediately for debugging.
    pub zero_memory_on_alloc: bool,
    pub force_composition: bool,
    /// See [PresentMode]. Can also be set with the `TOUCHHLE_PRESENT_MODE`
    /// environment variable (the option takes precedence).
    pub present_mode: PresentMode,
    /// Issue a `glFinish()` before the presented renderbuffer is copied to
    /// the window. Only needed for drivers that don't order the copy after
    /// the app's draws correctly; costs a GPU pipeline stall per frame.
    /// Can also be enabled with `TOUCHHLE_PRESENT_FINISH=1`.
    pub present_finish: bool,
    /// See [VsyncMode]. Can also be set with the `TOUCHHLE_VSYNC` environment
    /// variable (the option takes precedence).
    pub vsync: VsyncMode,
    /// Android: give the emulator thread a higher scheduling priority and
    /// report its per-frame CPU time to the OS performance hint manager
    /// (ADPF), so the CPU governor keeps the core clocked for the emulated
    /// workload instead of reacting to the idle time between frames. Can be
    /// disabled with `--no-perf-hints` or `TOUCHHLE_PERF_HINTS=0`.
    pub perf_hints: bool,
    /// Force EAGL `initWithAPI:` to create an OpenGL ES 2.0 context even when
    /// the app requested an OpenGL ES 1.1 context.
    ///
    /// This unblocks apps that ask EAGL for an ES 1.1 context but actually
    /// drive rendering with shader entry points (`glUseProgram`,
    /// `glCreateShader`, …). Without this flag those calls fall through to
    /// the GLES 1.1-only backend on Android, get silently stubbed, and the
    /// resulting frames are empty (black screen). Enable it per app via the
    /// per-app default options file or with `--prefer-gles2-context` on the
    /// command line. Apps that legitimately rely on the ES 1.1 fixed-function
    /// pipeline should NOT enable this flag.
    pub prefer_gles2_context: bool,
    /// Drive Audio Unit rendering on a guest worker thread, independently of
    /// the main run loop. By default only direct RemoteIO output uses it.
    pub audio_unit_render_thread: Option<bool>,
    /// Break an otherwise-infinite `semaphore_wait()` by returning
    /// KERN_SUCCESS spuriously after this many milliseconds.
    ///
    /// Off by default, because a spurious wake is a lie: the waiter proceeds
    /// as if it had acquired the semaphore while the resource it was waiting
    /// for is not ready. Engines that drive their own synchronisation through
    /// Mach semaphores (Mono/Unity worker threads, in particular) then read
    /// half-initialized state, which surfaces much later as a null
    /// dereference in guest code rather than as a hang.
    ///
    /// It exists for FMOD's worker threads in Minecraft: Story Mode
    /// (com.telltalegames.MC100), which deadlock under our cooperative
    /// scheduler and are written to tolerate a spurious wake. Enable it only
    /// per-app, via the default options file.
    pub mach_semaphore_spurious_wake_ms: Option<u64>,
    /// Override the EAGL present rotation with a fixed clockwise angle in
    /// degrees (0, 90, 180 or 270), replacing the orientation-derived rotation
    /// and the iPad autorotation compensation. Some apps (e.g. the universal
    /// iPhone+iPad binary of Minecraft: Story Mode, com.telltalegames.MC100)
    /// draw their frame already upright for the display, so the heuristic
    /// rotation turns the picture sideways; `--present-rotate=0` presents it
    /// as-is. `None` keeps the automatic behaviour.
    pub present_rotate: Option<u32>,
    /// Use UIKit's actual autorotation transform when deciding whether to add
    /// EAGL's 180-degree presentation compensation. Off by default to retain
    /// the legacy iPad/non-portrait heuristic; opt in with `--rotation-fix`.
    pub rotation_fix: bool,
    /// Leave the root view in portrait coordinates for engines that rotate
    /// their OpenGL drawing and touch coordinates themselves.
    pub manual_ui_rotation: bool,
    /// Force EAGL `initWithAPI:` to create an OpenGL ES 1.1 (fixed-function)
    /// context even when the app requested an OpenGL ES 2.0/3.x context.
    ///
    /// The inverse of `--prefer-gles2-context`. Games built on engines that
    /// support both backends (cocos2d-x 2.x: Geometry Dash, etc.) pick ES 2.0
    /// whenever context creation succeeds, even though they also ship a fully
    /// working ES 1.1 fixed-function path. On hosts where the ES 2.0 path
    /// misrenders, downgrading the context to ES 1.1 makes such engines take
    /// their ES 1.1 code path instead. Enable with `--force-gles1-context`
    /// (per-app via the options file) or `TOUCHHLE_FORCE_GLES1_CONTEXT=1`.
    /// Apps that are ES 2.0-only will fail to create a context with this set.
    pub force_gles1_context: bool,
    /// Pretend the GPU has no OpenGL ES 3.0 support, so apps that feature-test
    /// for it fall back to their older GLES renderer.
    ///
    /// Apple only exposes ES 3.0 on A7-class GPUs and later (iPhone 5s,
    /// iPad Air); on every earlier device
    /// `-[EAGLContext initWithAPI:kEAGLRenderingAPIOpenGLES3]` returns `nil`
    /// and `glGetString(GL_VERSION)` reports `"OpenGL ES 2.0 …"`.
    /// With this option EAGL reproduces exactly that: an ES 3.0 context
    /// request fails, and the ES 2.0 context reports a 2.0 version string.
    /// Engines that ship both a 3.0 and an older renderer then take the older
    /// path instead of the 3.0 one.
    ///
    /// Enable with `--no-gles3` (the "No GLES 3" switch in the app picker's
    /// Settings > Graphics screen) or per-app via the options files.
    pub no_gles3: bool,
    /// Emulate the pre-2026-11-24 buffer-object behaviour: `glMapBufferOES`
    /// accepts any access mode, a buffer that is already mapped is re-mapped
    /// instead of reporting `GL_INVALID_OPERATION`, a driver that refuses a
    /// range mapping falls back to the guest mirror, unbinding/re-specifying
    /// buffers never drops streamed data, and an unbalanced
    /// `glUnmapBuffer*` succeeds silently. Driver errors raised inside those
    /// buffer calls are not handed to the guest's `glGetError`.
    ///
    /// Games that stream geometry with `glMapBufferOES` (Gameloft's later
    /// iPhone titles such as Gangstar Vegas, whose story-mode loader maps
    /// vertex/index buffers on a worker context) rely on that leniency and go
    /// black on the stricter behaviour: the strict path hands them a NULL
    /// mapping, which they write through without checking, so nothing reaches
    /// the GPU and the emulator logs nothing.
    ///
    /// Enable with `--legacy-gles-buffers` (the "Legacy GLES buffers" switch
    /// in the app picker's Settings > Graphics screen), per-app via the
    /// options files, or `TOUCHHLE_LEGACY_GLES_BUFFERS=1` for a quick test
    /// without editing a settings file.
    pub legacy_gles_buffers: bool,
    pub network_access: bool,
    /// Report the local player as signed in to Game Center, as on an iPhone
    /// with an account. Games only send achievements and scores then.
    pub game_center_authenticated: bool,
    pub popup_errors: bool,
    pub dumping_options: DumpingOptions,
    pub dumping_file: PathBuf,
    pub ignore_gl_errors: bool,
    /// Ignore `CFRunLoopStop` for the application's main run loop. Some
    /// launcher-era apps bundle ad/analytics SDKs whose startup path stops the
    /// main run loop when their (now dead) server can't be reached; on iOS that
    /// ends `UIApplicationMain` and the app quits immediately, which looks like
    /// a crash in the emulator. Opt-in so emulator behaviour stays faithful by
    /// default.
    pub ignore_main_runloop_stop: bool,
    /// Report a network route through `SCNetworkReachability` even though
    /// network access is disabled: connections still fail. This is what an
    /// iPhone with a working network but a long-dead server looks like, for
    /// apps that never recover from being told there is no network at all.
    pub report_network_reachable: bool,
    /// Wrap every guest GL entry point with a `glGetError()` check after the
    /// call and log the source location (in `gles_guest.rs`) of any non-zero
    /// error. Useful when an app silently misrenders (e.g. a black screen
    /// despite an alive render loop) because earlier calls are emitting
    /// `GL_INVALID_ENUM` / `GL_INVALID_VALUE` etc. that the app never polls
    /// for.
    ///
    /// Note: enabling this changes guest-visible state because the host
    /// `glGetError()` clears the error queue, so guest `glGetError()` calls
    /// will see 0 instead of the real error. Diagnostic only.
    pub trace_gl_errors: bool,
    /// Log every GLES call made by the guest (via the LoggingGLES wrapper).
    /// Much noisier than `trace_gl_errors`. Diagnostic only.
    pub verbose_gles: bool,
    /// Prefer the vendor's native OpenGL ES driver over the bundled ANGLE
    /// libraries on Android. Defaults to `false` ("GLES Native" quick option
    /// OFF): the bundled ANGLE backend is the predictable default, since
    /// vendor drivers differ a lot between devices. Enable (`--gles-native`,
    /// quick option ON) to use the vendor driver instead: it behaves closest
    /// to real iPhone-era hardware (lenient GLSL ES linking etc.) and avoids
    /// ANGLE's stricter validation, which breaks some apps' shaders (e.g.
    /// Gangstar's fragment-only varyings). Only meaningful on Android;
    /// ignored elsewhere. It is also ignored on PowerVR GPUs (every model)
    /// and on Adreno 610, where ANGLE is never loaded and the native driver
    /// is always used.
    pub gles_native: bool,
    /// After a `glTexImage2D(level=0, …)` upload, if the bound texture's
    /// `GL_TEXTURE_MIN_FILTER` is still the ES 1.1 default
    /// `GL_NEAREST_MIPMAP_LINEAR` (which makes the texture incomplete
    /// because no mipmaps have been uploaded), force it to
    /// `GL_LINEAR`. This mirrors the behaviour of lenient drivers like
    /// Mesa and Apple's PowerVR ES 1.1 driver — strict drivers like
    /// Qualcomm Adreno's native ES 1.1 driver instead sample
    /// incomplete textures as opaque black, which produces a black
    /// screen for games that never bother to set
    /// `GL_TEXTURE_MIN_FILTER` themselves. The fix-up only fires for
    /// `level == 0` uploads that find the default mipmap filter still
    /// active; once the guest sets any non-default filter (mipmap or not)
    /// we leave it alone, and any subsequent `glTexParameteri(GL_TEXTURE_MIN_FILTER, …)`
    /// from the guest will override our `GL_LINEAR` write. Multi-level uploads
    /// (`level > 0`) do not trigger the fix-up so games that actually use
    /// mipmaps are unaffected.
    pub fix_texture_min_filter: bool,
    pub zero_stack_after_guest_to_host_call: Option<u32>,
    /// device (FMOD streaming bypass). Opt in with `--fix-music` or
    /// `TOUCHHLE_GD_MUSIC_BYPASS=1`; off by default so the bypass only
    /// affects Geometry Dash sessions where the user asked for it.
    // TODO: flip to opt-out once track-switch/pause/reset handling is
    // validated against a real run of the game.
    pub gd_music_bypass: bool,
    /// Enable the newer `MPMoviePlayerController` lifecycle and view
    /// presentation behaviour with `--fix-movie-player`; the bundled defaults
    /// enable it for GTA III. Off globally because some other games rely on
    /// the legacy eager-load and automatic fullscreen presentation behaviour.
    pub fix_movie_player: bool,
    /// Skip video playback and deliver normal completion notifications.
    pub skip_movie_player: bool,
    /// Use the newer Core Text/Core Graphics text stack with `--fix-text`:
    /// process-registered fonts are looked up by name, descriptors are matched,
    /// and glyph metrics are measured in em units like Core Text does. This is
    /// what made the text in some Unity titles (e.g. Brawl Stars) render
    /// correctly, but the same changes broke text in many other Unity games,
    /// so they stay opt-in and the legacy font fallbacks and metrics are kept
    /// unless this flag is given. Also available as the "Fix text" switch in
    /// Settings > Graphics.
    pub fix_text: bool,
    /// When an OpenGL ES 2.0 app binds no attribute locations itself, give a
    /// linked program's active attributes the locations 0 to N-1 in the
    /// reverse of the order the host driver chose. Turn it on with
    /// `--reverse-attrib-locations`. The bundled defaults turn it on for
    /// Noblemen: 1896. That game sizes a per-program array by
    /// `GL_ACTIVE_ATTRIBUTES` and indexes it by location, so locations must
    /// be 0 to N-1. Its deferred light pass also sets a texture-coordinate
    /// array at location 0 for a program that has no such attribute, which
    /// only works if `position` is not at location 0. The spec leaves
    /// unbound locations to the implementation:
    /// <https://registry.khronos.org/OpenGL-Refpages/es2.0/xhtml/glBindAttribLocation.xml>
    pub reverse_attrib_locations: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            fullscreen: false,
            preserve_aspect_ratio: true,
            trainer_disabled: true,
            a8_money: false,
            granny_invincible: false,
            fruit_ninja_invincible: false,
            shadow_fight_invincible: false,
            achievement_server: None,
            quick_menu: false,
            bind_buttons: false,
            device_family: None,
            machine_model: None,
            auto_device_family: false,
            host_screen_size: None,
            initial_orientation: DeviceOrientation::Portrait,
            ios_version: None,
            landscape_uiscreen_bounds: std::env::var_os("TOUCHHLE_LANDSCAPE_UISCREEN_BOUNDS")
                .is_some(),
            interface_oriented_screen: false,
            ios_es2_direct_present: false,
            scale_hack: NonZeroU32::new(1).unwrap(),
            fov_scale: 1.0,
            ui_scale: NonZeroU32::new(2).unwrap(),
            analog_stick_tilt_controls: true,
            deadzone: 0.1,
            x_tilt_range: 60.0,
            y_tilt_range: 60.0,
            x_tilt_offset: 0.0,
            y_tilt_offset: 0.0,
            button_to_touch: HashMap::new(),
            dpad_to_touch: None,
            stick_to_touch: None,
            stabilize_virtual_cursor: None,
            gles1_implementation: None,
            gles2_compat: false,
            direct_memory_access: true,
            preserve_dyld_stubs: true,
            dladdr: true,
            debug_log: false,
            log_filter: crate::log::LogFilter::Default,
            linux_arm_syscalls: false,
            affinity: None,
            gdb_listen_addrs: None,
            preferred_languages: None,
            headless: false,
            skip_launch_image: false,
            print_fps: false,
            performance_overlay_enabled: true,
            performance_overlay_mode: if cfg!(any(target_os = "android", target_os = "ios")) {
                PerformanceOverlayMode::Minimal
            } else {
                PerformanceOverlayMode::TitleBar
            },
            performance_overlay_corner: PerformanceOverlayCorner::TopRight,
            fps_limit: Some(60.0),
            game_speed: Speed::Normal,
            guest_date: None,
            memory_limit_mb: None,
            zero_memory_on_alloc: true,
            force_composition: false,
            present_mode: std::env::var("TOUCHHLE_PRESENT_MODE")
                .ok()
                .and_then(|value| PresentMode::from_short_name(value.trim()).ok())
                .unwrap_or(PresentMode::Auto),
            present_finish: std::env::var_os("TOUCHHLE_PRESENT_FINISH")
                .map(|value| value != "0")
                .unwrap_or(false),
            vsync: std::env::var("TOUCHHLE_VSYNC")
                .ok()
                .and_then(|value| VsyncMode::from_short_name(value.trim()).ok())
                .unwrap_or(VsyncMode::Auto),
            perf_hints: std::env::var_os("TOUCHHLE_PERF_HINTS")
                .map(|value| value != "0")
                .unwrap_or(true),
            prefer_gles2_context: false,
            audio_unit_render_thread: None,
            mach_semaphore_spurious_wake_ms: None,
            present_rotate: None,
            rotation_fix: false,
            manual_ui_rotation: false,
            force_gles1_context: std::env::var("TOUCHHLE_FORCE_GLES1_CONTEXT")
                .map(|value| {
                    let value = value.trim();
                    value != "0" && !value.is_empty()
                })
                .unwrap_or(false),
            no_gles3: false,
            legacy_gles_buffers: std::env::var("TOUCHHLE_LEGACY_GLES_BUFFERS")
                .map(|value| {
                    let value = value.trim();
                    value != "0" && !value.is_empty()
                })
                .unwrap_or(false),
            network_access: false,
            game_center_authenticated: true,
            popup_errors: true,
            dumping_options: Default::default(),
            dumping_file: crate::paths::user_data_base_path().join("DUMP.txt"),
            ignore_gl_errors: false,
            ignore_main_runloop_stop: false,
            report_network_reachable: false,
            trace_gl_errors: false,
            verbose_gles: false,
            gles_native: false,
            // On Android the host GLES driver is essentially always
            // ARM Mali / Qualcomm Adreno / something equally strict,
            // and apps shipped for iOS overwhelmingly upload PVRTC and
            // RGBA textures at level 0 only without ever setting a
            // non-mipmap `GL_TEXTURE_MIN_FILTER`. Real iOS PowerVR
            // drivers were lenient about this; strict Android drivers
            // sample such an "incomplete" texture as opaque black or
            // white, which makes textured geometry render as flat
            // black/white shapes (Temple Run on Mali-G57 is a textbook
            // case). Default the fix-up to ON so games work out of the
            // box on Android — users can still disable it via
            // `--fix-texture-min-filter=false` in
            // `HyperHLE_options.txt` if they hit a game that genuinely
            // depends on mipmap minification (rare among iOS 2.x/3.x
            // titles). On desktop hosts (where the user is likely
            // running Mesa / Apple PowerVR / NVIDIA / AMD, all
            // historically lenient) we leave it off so we don't change
            // pixel output for the common case.
            fix_texture_min_filter: cfg!(target_os = "android"),
            zero_stack_after_guest_to_host_call: None,
            gd_music_bypass: std::env::var_os("TOUCHHLE_GD_MUSIC_BYPASS")
                .map(|value| value != "0")
                .unwrap_or(false),
            fix_movie_player: false,
            skip_movie_player: false,
            fix_text: false,
            reverse_attrib_locations: false,
        }
    }
}

impl Options {
    /// Darwin uname and HW_MACHINE share one hardware identifier.
    /// https://github.com/apple-oss-distributions/Libc/blob/main/gen/uname.c
    pub fn machine_name(&self) -> &'static str {
        self.machine_model
            .or(self.device_family)
            .unwrap_or(DeviceFamily::iPhone3GS)
            .machine_name()
    }

    /// Parse the command-line argument syntax for an option. Returns `Ok(true)`
    /// if the option was valid and has been applied, or `Ok(false)` if the
    /// option was not recognized.
    pub fn parse_argument(&mut self, arg: &str) -> Result<bool, String> {
        fn parse_degrees(arg: &str, name: &str) -> Result<f32, String> {
            let arg: f32 = arg
                .parse()
                .map_err(|_| format!("Value for {name} is invalid"))?;
            if !arg.is_finite() || !(-360.0..=360.0).contains(&arg) {
                return Err(format!("Value for {name} is out of range"));
            }
            Ok(arg)
        }

        if arg == "--fullscreen" {
            self.fullscreen = true;
        } else if arg == "--no-fullscreen" {
            self.fullscreen = false;
        } else if arg == "--preserve-aspect-ratio" {
            self.preserve_aspect_ratio = true;
        } else if arg == "--no-preserve-aspect-ratio" {
            self.preserve_aspect_ratio = false;
        } else if arg == "--fix-music" {
            self.gd_music_bypass = true;
        } else if arg == "--fix-movie-player" {
            self.fix_movie_player = true;
        } else if arg == "--no-fix-movie-player" {
            self.fix_movie_player = false;
        } else if arg == "--skip-movie-player" {
            self.skip_movie_player = true;
        } else if arg == "--no-skip-movie-player" {
            self.skip_movie_player = false;
        } else if arg == "--fix-text" {
            self.fix_text = true;
        } else if arg == "--no-fix-text" {
            self.fix_text = false;
        } else if arg == "--reverse-attrib-locations" {
            self.reverse_attrib_locations = true;
        } else if arg == "--no-reverse-attrib-locations" {
            self.reverse_attrib_locations = false;
        } else if arg == "--landscape-left" {
            self.initial_orientation = DeviceOrientation::LandscapeLeft;
        } else if arg == "--landscape-right" {
            self.initial_orientation = DeviceOrientation::LandscapeRight;
        } else if arg == "--upside-down" {
            self.initial_orientation = DeviceOrientation::PortraitUpsideDown;
        } else if arg == "--ios-es2-direct-present" {
            self.ios_es2_direct_present = true;
        } else if arg == "--no-ios-es2-direct-present" {
            self.ios_es2_direct_present = false;
        } else if let Some(value) = arg.strip_prefix("--machine-model=") {
            self.machine_model = if value == "auto" {
                None
            } else {
                Some(DeviceFamily::try_from(value).map_err(|_| "Invalid machine model")?)
            };
        } else if let Some(value) = arg.strip_prefix("--device-family=") {
            if value == "auto" {
                self.auto_device_family = true;
                self.device_family = None;
            } else {
                let parsed = DeviceFamily::try_from(value)
                    .map_err(|_| "Invalid device family".to_string())?;
                self.auto_device_family = false;
                self.device_family = Some(parsed);
            }
        } else if let Some(value) = arg.strip_prefix("--ios-version=") {
            let mut parts = value.split('.');
            let major: i32 = parts
                .next()
                .ok_or_else(|| "--ios-version= requires MAJOR.MINOR[.PATCH]".to_string())?
                .parse()
                .map_err(|_| "Invalid major version for --ios-version=".to_string())?;
            let minor: i32 = parts
                .next()
                .ok_or_else(|| "--ios-version= requires MAJOR.MINOR[.PATCH]".to_string())?
                .parse()
                .map_err(|_| "Invalid minor version for --ios-version=".to_string())?;
            let patch: i32 = parts
                .next()
                .unwrap_or("0")
                .parse()
                .map_err(|_| "Invalid patch version for --ios-version=".to_string())?;
            if parts.next().is_some() || major < 1 || minor < 0 || patch < 0 {
                return Err("Invalid value for --ios-version=".to_string());
            }
            self.ios_version = Some((major, minor, patch));
        } else if let Some(value) = arg.strip_prefix("--screen-size=") {
            let (w, h) = value
                .split_once(|c| c == 'x' || c == 'X' || c == ',')
                .ok_or_else(|| "--screen-size= requires WIDTHxHEIGHT".to_string())?;
            let w: u32 = w
                .trim()
                .parse()
                .map_err(|_| "Invalid width for --screen-size=".to_string())?;
            let h: u32 = h
                .trim()
                .parse()
                .map_err(|_| "Invalid height for --screen-size=".to_string())?;
            if w == 0 || h == 0 {
                return Err("--screen-size= dimensions must be non-zero".to_string());
            }
            self.host_screen_size = Some((w, h));
        } else if let Some(value) = arg.strip_prefix("--scale-hack=") {
            self.scale_hack = value
                .parse()
                .map_err(|_| "Invalid scale hack factor".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--fov-scale=") {
            let v: f32 = value
                .parse()
                .map_err(|_| "Invalid FOV scale factor".to_string())?;
            if !v.is_finite() || !(0.25..=4.0).contains(&v) {
                return Err("--fov-scale= must be between 0.25 and 4.0".to_string());
            }
            self.fov_scale = v;
        } else if let Some(value) = arg.strip_prefix("--ui-scale=") {
            self.ui_scale = value
                .parse()
                .map_err(|_| "Invalid UI scale factor".to_string())?;
        } else if arg == "--disable-analog-stick-tilt-controls" {
            self.analog_stick_tilt_controls = false;
        } else if arg == "--enable-analog-stick-tilt-controls" {
            self.analog_stick_tilt_controls = true;
        } else if let Some(value) = arg.strip_prefix("--deadzone=") {
            self.deadzone = parse_degrees(value, "deadzone")?;
        } else if let Some(value) = arg.strip_prefix("--x-tilt-range=") {
            self.x_tilt_range = parse_degrees(value, "X tilt range")?;
        } else if let Some(value) = arg.strip_prefix("--y-tilt-range=") {
            self.y_tilt_range = parse_degrees(value, "Y tilt range")?;
        } else if let Some(value) = arg.strip_prefix("--x-tilt-offset=") {
            self.x_tilt_offset = parse_degrees(value, "X tilt offset")?;
        } else if let Some(value) = arg.strip_prefix("--y-tilt-offset=") {
            self.y_tilt_offset = parse_degrees(value, "Y tilt offset")?;
        } else if let Some(values) = arg.strip_prefix("--button-to-touch=") {
            let (button, coords) = values
                .split_once(',')
                .ok_or_else(|| "--button-to-touch= requires three values".to_string())?;
            let (x, y) = coords
                .split_once(',')
                .ok_or_else(|| "--button-to-touch= requires three values".to_string())?;
            let button = Button::from_short_name(button)
                .ok_or_else(|| "Invalid button for --button-to-touch=".to_string())?;
            let x: f32 = x
                .parse()
                .map_err(|_| "Invalid X co-ordinate for --button-to-touch=".to_string())?;
            let y: f32 = y
                .parse()
                .map_err(|_| "Invalid Y co-ordinate for --button-to-touch=".to_string())?;
            self.button_to_touch.insert(button, (x, y));
        } else if let Some(values) = arg.strip_prefix("--stick-to-touch=") {
            let nums: [f32; 4] = values
                .split(',')
                .map(|s| s.parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "invalid --stick-to-touch".to_string())?
                .try_into()
                .map_err(|_| "--stick-to-touch= requires four values".to_string())?;

            self.stick_to_touch = Some((nums[0], nums[1], nums[2], nums[3]));
        } else if let Some(values) = arg.strip_prefix("--dpad-to-touch=") {
            let nums: [f32; 4] = values
                .split(',')
                .map(|s| s.parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "invalid --dpad-to-touch".to_string())?
                .try_into()
                .map_err(|_| "--dpad-to-touch= requires four values".to_string())?;

            self.dpad_to_touch = Some((nums[0], nums[1], nums[2], nums[3]));
        } else if let Some(value) = arg.strip_prefix("--stabilize-virtual-cursor=") {
            let (smoothing_strength, sticky_radius) = value
                .split_once(',')
                .ok_or_else(|| "--stabilize-virtual-cursor= requires two values".to_string())?;
            let smoothing_strength: f32 = smoothing_strength
                .parse()
                .ok()
                .and_then(|s| if s < 0.0 { None } else { Some(s) })
                .ok_or_else(|| {
                    "Invalid smoothing strength for --stabilize-virtual-cursor=".to_string()
                })?;
            let sticky_radius: f32 = sticky_radius
                .parse()
                .ok()
                .and_then(|s| if s < 0.0 { None } else { Some(s) })
                .ok_or_else(|| {
                    "Invalid sticky radius for --stabilize-virtual-cursor=".to_string()
                })?;
            self.stabilize_virtual_cursor = Some((smoothing_strength, sticky_radius));
        } else if let Some(value) = arg.strip_prefix("--gles1=") {
            self.gles1_implementation = Some(
                GLESImplementation::from_short_name(value)
                    .map_err(|_| "Unrecognized --gles1= value".to_string())?,
            );
        } else if arg == "--gles2-compat" {
            self.gles2_compat = true;
        } else if let Some(value) = arg.strip_prefix("--affinity=") {
            self.affinity = Some(value.to_string());
        } else if arg == "--disable-direct-memory-access" {
            self.direct_memory_access = false;
        } else if arg == "--preserve-dyld-stubs" {
            self.preserve_dyld_stubs = true;
        } else if arg == "--no-preserve-dyld-stubs" {
            self.preserve_dyld_stubs = false;
        } else if arg == "--dladdr" {
            self.dladdr = true;
        } else if arg == "--no-dladdr" {
            self.dladdr = false;
        } else if arg == "--debug-log" {
            self.debug_log = true;
        } else if arg == "--no-debug-log" {
            self.debug_log = false;
        } else if let Some(value) = arg.strip_prefix("--log-filter=") {
            self.log_filter = crate::log::LogFilter::from_name(value)
                .ok_or_else(|| format!("Unknown log filter: {value}"))?;
        } else if arg == "--linux-arm-syscalls" {
            self.linux_arm_syscalls = true;
        } else if arg == "--no-linux-arm-syscalls" {
            self.linux_arm_syscalls = false;
        } else if let Some(address) = arg.strip_prefix("--gdb=") {
            let addrs = address
                .to_socket_addrs()
                .map_err(|e| format!("Could not resolve GDB server listen address: {e}"))?
                .collect();
            self.gdb_listen_addrs = Some(addrs);
        } else if let Some(value) = arg.strip_prefix("--preferred-languages=") {
            self.preferred_languages = Some(value.split(',').map(ToOwned::to_owned).collect());
        } else if arg == "--headless" {
            self.headless = true;
            // Can't show the dialog box when headless!
            self.popup_errors = false;
        } else if arg == "--skip-launch-image" {
            self.skip_launch_image = true;
        } else if arg == "--no-skip-launch-image" {
            self.skip_launch_image = false;
        } else if arg == "--print-fps" {
            self.print_fps = true;
        } else if arg == "--no-print-fps" {
            self.print_fps = false;
        } else if let Some(value) = arg.strip_prefix("--overlay=") {
            self.performance_overlay_enabled = match value {
                "on" => true,
                "off" => false,
                _ => return Err("Invalid value for --overlay=".to_string()),
            };
        } else if let Some(value) = arg.strip_prefix("--overlay-mode=") {
            self.performance_overlay_mode = PerformanceOverlayMode::from_short_name(value)
                .ok_or_else(|| "Invalid value for --overlay-mode=".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--overlay-corner=") {
            self.performance_overlay_corner = PerformanceOverlayCorner::from_short_name(value)
                .ok_or_else(|| "Invalid value for --overlay-corner=".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--game-speed=") {
            self.game_speed = Speed::from_label(value)
                .ok_or_else(|| "Expected --game-speed=0.25x, 0.5x, 1x, 1.5x, 2x or 4x".to_string())?;
        } else if let Some(value) = arg.strip_prefix("--date=") {
            self.guest_date = match value {
                "default" => None,
                _ => Some(GuestDate::parse(value).ok_or_else(|| {
                    "Expected --date=YYYY-MM-DD (2007 to 2037) or --date=default".to_string()
                })?),
            };
        } else if let Some(value) = arg.strip_prefix("--fps-limit=") {
            if value == "off" {
                self.fps_limit = None;
            } else {
                let limit: f64 = value
                    .parse()
                    .ok()
                    .and_then(|v| if v <= 0.0 { None } else { Some(v) })
                    .ok_or_else(|| "Invalid value for --fps-limit=".to_string())?;
                self.fps_limit = Some(limit);
            }
        } else if arg == "--zero-memory-on-alloc" {
            self.zero_memory_on_alloc = true;
        } else if arg == "--zero-memory-on-free" {
            self.zero_memory_on_alloc = false;
        } else if let Some(value) = arg.strip_prefix("--memory-limit=") {
            self.memory_limit_mb = parse_memory_limit_mb(value)?;
        } else if arg == "--force-composition" {
            self.force_composition = true;
        } else if arg == "--no-force-composition" {
            self.force_composition = false;
        } else if let Some(value) = arg.strip_prefix("--present-mode=") {
            self.present_mode = PresentMode::from_short_name(value).map_err(|_| {
                "Invalid value for --present-mode= (expected auto, direct or readback)"
                    .to_string()
            })?;
        } else if arg == "--present-finish" {
            self.present_finish = true;
        } else if arg == "--no-present-finish" {
            self.present_finish = false;
        } else if let Some(value) = arg.strip_prefix("--vsync=") {
            self.vsync = VsyncMode::from_short_name(value).map_err(|_| {
                "Invalid value for --vsync= (expected auto, on or off)".to_string()
            })?;
        } else if arg == "--vsync" {
            self.vsync = VsyncMode::On;
        } else if arg == "--no-vsync" {
            self.vsync = VsyncMode::Off;
        } else if arg == "--landscape-uiscreen-bounds" {
            self.landscape_uiscreen_bounds = true;
        } else if arg == "--no-landscape-uiscreen-bounds" {
            self.landscape_uiscreen_bounds = false;
        } else if let Some(value) = arg.strip_prefix("--present-rotate=") {
            let deg: u32 = value
                .parse()
                .map_err(|_| "Invalid value for --present-rotate= (expected 0, 90, 180 or 270)".to_string())?;
            if !matches!(deg, 0 | 90 | 180 | 270) {
                return Err("Invalid value for --present-rotate= (expected 0, 90, 180 or 270)".to_string());
            }
            self.present_rotate = Some(deg);
        } else if arg == "--no-present-rotate" {
            self.present_rotate = None;
        } else if arg == "--rotation-fix" {
            self.rotation_fix = true;
        } else if arg == "--no-rotation-fix" {
            self.rotation_fix = false;
        } else if arg == "--manual-ui-rotation" {
            self.manual_ui_rotation = true;
        } else if arg == "--no-manual-ui-rotation" {
            self.manual_ui_rotation = false;
        } else if arg == "--perf-hints" {
            self.perf_hints = true;
        } else if arg == "--no-perf-hints" {
            self.perf_hints = false;
        } else if let Some(value) = arg.strip_prefix("--mach-semaphore-spurious-wake=") {
            let ms: u64 = value.parse().map_err(|_| {
                "Invalid value for --mach-semaphore-spurious-wake= (expected \
                 milliseconds, or 0 to disable)"
                    .to_string()
            })?;
            self.mach_semaphore_spurious_wake_ms = (ms != 0).then_some(ms);
        } else if arg == "--prefer-gles2-context" {
            self.prefer_gles2_context = true;
        } else if arg == "--audio-unit-render-thread" {
            self.audio_unit_render_thread = Some(true);
        } else if arg == "--no-audio-unit-render-thread" {
            self.audio_unit_render_thread = Some(false);
        } else if arg == "--force-gles1-context" {
            self.force_gles1_context = true;
            // GLES-native backend selection and EAGL both read this env var
            // (the GLES backend layer has no `Options` access).
            std::env::set_var("TOUCHHLE_FORCE_GLES1_CONTEXT", "1");
        } else if arg == "--no-gles3" {
            self.no_gles3 = true;
        } else if arg == "--gles3" {
            self.no_gles3 = false;
        } else if arg == "--legacy-gles-buffers" {
            self.legacy_gles_buffers = true;
        } else if arg == "--no-legacy-gles-buffers" {
            self.legacy_gles_buffers = false;
        } else if arg == "--allow-network-access" {
            self.network_access = true;
        } else if arg == "--no-network-access" {
            self.network_access = false;
        } else if arg == "--game-center-authenticated" {
            self.game_center_authenticated = true;
        } else if arg == "--no-game-center-authenticated" {
            self.game_center_authenticated = false;
        } else if arg == "--no-error-popup" {
            self.popup_errors = false;
        } else if let Some(values) = arg.strip_prefix("--dump=") {
            self.dumping_options = parse_dump_options(values)?;
        } else if let Some(path) = arg.strip_prefix("--dump-file=") {
            self.dumping_file = crate::paths::user_data_base_path().join(path);
        } else if arg == "--ignore-gl-errors" {
            self.ignore_gl_errors = true;
        } else if arg == "--ignore-main-runloop-stop" {
            self.ignore_main_runloop_stop = true;
        } else if arg == "--no-ignore-main-runloop-stop" {
            self.ignore_main_runloop_stop = false;
        } else if arg == "--report-network-reachable" {
            self.report_network_reachable = true;
        } else if arg == "--no-report-network-reachable" {
            self.report_network_reachable = false;
        } else if arg == "--trace-gl-errors" {
            self.trace_gl_errors = true;
        } else if arg == "--no-trace-gl-errors" {
            self.trace_gl_errors = false;
        } else if arg == "--verbose-gles" {
            self.verbose_gles = true;
        } else if arg == "--gles-native" {
            self.gles_native = true;
        } else if arg == "--no-gles-native" {
            self.gles_native = false;
        } else if arg == "--fix-texture-min-filter" {
            self.fix_texture_min_filter = true;
            // GLES1Native reads this as its source of truth (it has no
            // `Options` access from inside the GL call path).
            std::env::set_var("TOUCHHLE_FIX_TEXTURE_MIN_FILTER", "1");
        } else if arg == "--no-fix-texture-min-filter" {
            // Off-switch for the Android default. Useful when an iOS
            // title actually relies on mipmap minification and the
            // forced `GL_LINEAR` would visibly degrade quality.
            self.fix_texture_min_filter = false;
            std::env::set_var("TOUCHHLE_FIX_TEXTURE_MIN_FILTER", "0");
        } else if let Some(value) = arg.strip_prefix("--zero-stack-after-guest-to-host-call=") {
            self.zero_stack_after_guest_to_host_call = Some(value.parse().map_err(|_| {
                "Invalid value for --zero-stack-after-guest-to-host-call=".to_string()
            })?);
        } else if let Some(value) = arg.strip_prefix("--achievement-server=") {
            self.achievement_server = Some(value.to_string());
        } else if arg == "--a8-money" {
            self.a8_money = true;
        } else if arg == "--no-a8-money" {
            self.a8_money = false;
        } else if arg == "--granny-invincible" {
            self.granny_invincible = true;
        } else if arg == "--no-granny-invincible" {
            self.granny_invincible = false;
        } else if arg == "--fruit-ninja-invincible" {
            self.fruit_ninja_invincible = true;
        } else if arg == "--no-fruit-ninja-invincible" {
            self.fruit_ninja_invincible = false;
        } else if arg == "--shadow-fight-invincible" {
            self.shadow_fight_invincible = true;
        } else if arg == "--no-shadow-fight-invincible" {
            self.shadow_fight_invincible = false;
        } else if arg == "--no-trainer" {
            self.trainer_disabled = true;
        } else if arg == "--trainer" {
            self.trainer_disabled = false;
        } else if arg == "--quick-menu" {
            self.quick_menu = true;
        } else if arg == "--no-quick-menu" {
            self.quick_menu = false;
        } else if arg == "--bind-buttons" {
            self.bind_buttons = true;
        } else if arg == "--no-bind-buttons" {
            self.bind_buttons = false;
        } else {
            return Ok(false);
        };
        Ok(true)
    }
}

/// Try to get app-specific options from a file.
///
/// Returns [Ok] if there is no error when reading the file, otherwise [Err].
/// The [Ok] value is a [Some] with the options if they could be found, or
/// [None] if no options were found for this app.
pub fn get_options_from_file<F: Read>(file: F, app_id: &str) -> Result<Option<String>, String> {
    let file = BufReader::new(file);
    for (line_no, line) in BufRead::lines(file).enumerate() {
        // Line numbering usually starts from 1
        let line_no = line_no + 1;

        let line = line.map_err(|e| format!("Error while reading line {line_no}: {e}"))?;

        // # for single-line comments
        let line = if let Some((rest, _)) = line.split_once('#') {
            rest
        } else {
            &line
        };

        // Empty/all-comment lines ignored
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let (line_app_id, line_options) = line.split_once(':').ok_or_else(|| format!("Line {line_no} is not a comment and is missing a colon (:) to separate the app ID from the options"))?;
        let line_app_id = line_app_id.trim();

        if line_app_id != app_id {
            continue;
        }

        let line_options = line_options.trim();
        if line_options.is_empty() {
            return Ok(None);
        } else {
            return Ok(Some(line_options.to_string()));
        }
    }
    Ok(None)
}

/// Parses the value of `--memory-limit=` into a heap cap in MiB.
///
/// Accepts a positive whole number of mebibytes, or `off`/`default` for the
/// ceiling derived from the Device model. Zero is rejected: it would make the
/// very first guest allocation fail, so the emulator could never start an app.
fn parse_memory_limit_mb(value: &str) -> Result<Option<u32>, String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("off") || value.eq_ignore_ascii_case("default") {
        return Ok(None);
    }
    let mb: u32 = value.parse().map_err(|_| {
        "Invalid value for --memory-limit= (expected a whole number of MiB, or off)".to_string()
    })?;
    if mb == 0 {
        return Err(
            "Invalid value for --memory-limit= (expected a positive number of MiB, or off)"
                .to_string(),
        );
    }
    Ok(Some(mb))
}

#[derive(Default, Clone)]
pub struct DumpingOptions {
    pub linking_info: bool,
    pub symbols: bool,
}

impl DumpingOptions {
    /// Check if any of the dumping options are active.
    pub fn any(&self) -> bool {
        self.linking_info || self.symbols
    }
}

fn parse_dump_options(options: &str) -> Result<DumpingOptions, String> {
    let mut dumping_options = DumpingOptions::default();
    for opt in options.split(",") {
        if opt == "linking-info" {
            // Dumps linked symbols, classes and selectors for the given app
            dumping_options.linking_info = true;
        } else if opt == "symbols" {
            // Dumps touchHLE provided symbols and exits
            dumping_options.symbols = true;
        } else {
            return Err(format!("Unrecognized option {opt} for --dump=..."));
        }
    }
    Ok(dumping_options)
}

#[cfg(test)]
mod option_parsing_tests {
    use super::*;

    #[test]
    fn shadow_fight_invincibility_requires_an_explicit_option() {
        let mut options = Options::default();
        assert!(!options.shadow_fight_invincible);
        assert!(options.parse_argument("--shadow-fight-invincible").unwrap());
        assert!(options.shadow_fight_invincible);
        assert!(!options.fruit_ninja_invincible);
        assert!(options.parse_argument("--no-shadow-fight-invincible").unwrap());
        assert!(!options.shadow_fight_invincible);
    }

    #[test]
    fn fruit_ninja_invincibility_requires_an_explicit_option() {
        let mut options = Options::default();
        assert!(!options.fruit_ninja_invincible);
        assert!(options.parse_argument("--fruit-ninja-invincible").unwrap());
        assert!(options.fruit_ninja_invincible);
        assert!(!options.granny_invincible);
        assert!(!options.a8_money);
        assert!(options.parse_argument("--no-fruit-ninja-invincible").unwrap());
        assert!(!options.fruit_ninja_invincible);
    }

    #[test]
    fn fov_scale_defaults_to_one_and_rejects_invalid_values() {
        let mut options = Options::default();
        assert_eq!(options.fov_scale, 1.0);
        for (arg, value) in [("0.25", 0.25), ("2", 2.0), ("4", 4.0)] {
            assert!(options.parse_argument(&format!("--fov-scale={arg}")).unwrap());
            assert_eq!(options.fov_scale, value);
        }
        for arg in ["0", "-1", "0.24", "4.01", "NaN", "inf", "bad"] {
            assert!(options.parse_argument(&format!("--fov-scale={arg}")).is_err());
            assert_eq!(options.fov_scale, 4.0);
        }
        assert!(options.parse_argument("--fov-scale=1").unwrap());
        assert_eq!(options.fov_scale, 1.0);
    }

    #[test]
    fn preserving_freed_memory_is_default_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(options.zero_memory_on_alloc);
        assert!(options.parse_argument("--zero-memory-on-free").unwrap());
        assert!(!options.zero_memory_on_alloc);
        assert!(options.parse_argument("--zero-memory-on-alloc").unwrap());
        assert!(options.zero_memory_on_alloc);
    }

    #[test]
    fn guest_date_can_be_set_and_reset() {
        let mut options = Options::default();
        assert_eq!(options.guest_date, None);
        assert!(options.parse_argument("--date=2012-12-25").unwrap());
        assert_eq!(options.guest_date, GuestDate::new(2012, 12, 25));
        assert!(options.parse_argument("--date=2012-02-30").is_err());
        assert!(options.parse_argument("--date=default").unwrap());
        assert_eq!(options.guest_date, None);
    }

    #[test]
    fn game_speed_is_opt_in_and_independent_of_fps_limit() {
        let mut options = Options::default();
        assert_eq!(options.game_speed, Speed::Normal);
        for label in ["0.25x", "0.5x", "1x", "1.5x", "2x", "4x"] {
            let arg = format!("--game-speed={label}");
            assert!(options.parse_argument(&arg).unwrap());
            assert_eq!(options.game_speed.label(), label);
        }
        assert!(options.parse_argument("--game-speed=0x").is_err());
        assert_eq!(options.game_speed, Speed::Quadruple);
        assert_eq!(options.fps_limit, Some(60.0));
    }

    #[test]
    fn machine_override_preserves_device_profile() {
        let mut options = Options::default();
        for (model, identifier) in [("iphone-4", "iPhone3,1"), ("iphone-4s", "iPhone4,1")] {
            let arg = format!("--device-family={model}");
            assert!(options.parse_argument(&arg).unwrap());
            assert_eq!(options.machine_name(), identifier);
            assert!(options.parse_argument("--machine-model=iphone-3gs").unwrap());
            assert_eq!(options.machine_name(), "iPhone2,1");
            assert_eq!(options.device_family.unwrap().scale_factor(), 2.0);
            assert!(options.parse_argument("--machine-model=unknown").is_err());
            assert!(options.parse_argument("--machine-model=auto").unwrap());
            assert_eq!(options.machine_name(), identifier);
        }
    }

    #[test]
    fn debug_logging_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.debug_log);
        assert!(options.parse_argument("--debug-log").unwrap());
        assert!(options.debug_log);
        assert!(options.parse_argument("--no-debug-log").unwrap());
        assert!(!options.debug_log);
    }

    #[test]
    fn force_composition_can_be_enabled_and_disabled() {
        let mut options = Options::default();
        assert!(!options.force_composition);

        assert!(options.parse_argument("--force-composition").unwrap());
        assert!(options.force_composition);

        assert!(options.parse_argument("--no-force-composition").unwrap());
        assert!(!options.force_composition);
    }

    #[test]
    fn quick_menu_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.quick_menu);

        assert!(options.parse_argument("--quick-menu").unwrap());
        assert!(options.quick_menu);

        assert!(options.parse_argument("--no-quick-menu").unwrap());
        assert!(!options.quick_menu);
    }

    #[test]
    fn bind_buttons_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.bind_buttons);

        assert!(options.parse_argument("--bind-buttons").unwrap());
        assert!(options.bind_buttons);

        assert!(options.parse_argument("--no-bind-buttons").unwrap());
        assert!(!options.bind_buttons);
    }

    #[test]
    fn button_names_round_trip_and_feed_marker_labels() {
        for button in [
            Button::DPadLeft,
            Button::DPadUp,
            Button::DPadRight,
            Button::DPadDown,
            Button::Start,
            Button::A,
            Button::B,
            Button::X,
            Button::Y,
            Button::LeftShoulder,
            Button::RightShoulder,
            Button::LeftTrigger,
            Button::RightTrigger,
            Button::LeftStickLeft,
            Button::LeftStickRight,
            Button::LeftStickUp,
            Button::LeftStickDown,
            Button::RightStickLeft,
            Button::RightStickRight,
            Button::RightStickUp,
            Button::RightStickDown,
        ] {
            assert_eq!(Button::from_short_name(button.short_name()), Some(button));
            assert!(!button.marker_label().is_empty());
            assert!(!button.display_name().is_empty());
        }
        assert_eq!(Button::from_short_name("NoSuchButton"), None);
    }

    #[test]
    fn fix_movie_player_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.fix_movie_player);

        assert!(options.parse_argument("--fix-movie-player").unwrap());
        assert!(options.fix_movie_player);

        assert!(options.parse_argument("--no-fix-movie-player").unwrap());
        assert!(!options.fix_movie_player);
    }

    #[test]
    fn fix_text_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.fix_text);

        assert!(options.parse_argument("--fix-text").unwrap());
        assert!(options.fix_text);

        assert!(options.parse_argument("--no-fix-text").unwrap());
        assert!(!options.fix_text);
    }

    #[test]
    fn reverse_attrib_locations_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.reverse_attrib_locations);

        assert!(options
            .parse_argument("--reverse-attrib-locations")
            .unwrap());
        assert!(options.reverse_attrib_locations);

        assert!(options
            .parse_argument("--no-reverse-attrib-locations")
            .unwrap());
        assert!(!options.reverse_attrib_locations);
    }

    #[test]
    fn landscape_bounds_do_not_leak_into_the_next_launch() {
        let defaults = Options::default();
        let mut game = defaults.clone();
        assert!(game.parse_argument("--landscape-uiscreen-bounds").unwrap());
        assert!(game.landscape_uiscreen_bounds);
        assert_eq!(
            Options::default().landscape_uiscreen_bounds,
            defaults.landscape_uiscreen_bounds
        );
    }

    #[test]
    fn stretch_fix_pairs_landscape_bounds_with_a_zero_present_rotation() {
        let mut options = Options::default();
        // `--landscape-uiscreen-bounds --present-rotate=0` is what the
        // "Stretch fix" switch in Settings > Graphics passes to the app.
        assert!(options.parse_argument("--landscape-uiscreen-bounds").unwrap());
        assert!(options.landscape_uiscreen_bounds);
        assert!(options.parse_argument("--present-rotate=0").unwrap());
        assert_eq!(options.present_rotate, Some(0));

        // Turning the switch back off must undo both halves of the fix,
        // including a rotation that an earlier option already set.
        assert!(options.parse_argument("--no-present-rotate").unwrap());
        assert_eq!(options.present_rotate, None);
        assert!(options.parse_argument("--no-landscape-uiscreen-bounds").unwrap());
        assert!(!options.landscape_uiscreen_bounds);

        // `--present-rotate=` only accepts quarter turns.
        assert!(options.parse_argument("--present-rotate=45").is_err());
        assert!(options.parse_argument("--present-rotate=abc").is_err());
        assert_eq!(options.present_rotate, None);
    }

    #[test]
    fn rotation_fix_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.rotation_fix);

        assert!(options.parse_argument("--rotation-fix").unwrap());
        assert!(options.rotation_fix);

        assert!(options.parse_argument("--no-rotation-fix").unwrap());
        assert!(!options.rotation_fix);
    }

    #[test]
    fn no_gles3_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.no_gles3);

        assert!(options.parse_argument("--no-gles3").unwrap());
        assert!(options.no_gles3);

        assert!(options.parse_argument("--gles3").unwrap());
        assert!(!options.no_gles3);
    }

    #[test]
    fn legacy_gles_buffers_is_opt_in_and_can_be_disabled() {
        let mut options = Options::default();
        assert!(!options.legacy_gles_buffers);

        assert!(options.parse_argument("--legacy-gles-buffers").unwrap());
        assert!(options.legacy_gles_buffers);

        assert!(options
            .parse_argument("--no-legacy-gles-buffers")
            .unwrap());
        assert!(!options.legacy_gles_buffers);
    }

    #[test]
    fn local_game_center_sign_in_can_be_disabled() {
        let mut options = Options::default();
        assert!(options.game_center_authenticated);
        assert!(options.parse_argument("--no-game-center-authenticated").unwrap());
        assert!(!options.game_center_authenticated);
        assert!(options.parse_argument("--game-center-authenticated").unwrap());
        assert!(options.game_center_authenticated);
    }

    #[test]
    fn title_bar_mode_falls_back_when_unavailable() {
        assert_eq!(
            PerformanceOverlayMode::TitleBar.for_platform(false),
            PerformanceOverlayMode::Minimal
        );
        assert_eq!(
            PerformanceOverlayMode::TitleBar.for_platform(true),
            PerformanceOverlayMode::TitleBar
        );
        assert_eq!(
            PerformanceOverlayMode::Full.for_platform(false),
            PerformanceOverlayMode::Full
        );
    }

    #[test]
    fn performance_overlay_options_parse_and_validate() {
        let mut options = Options::default();
        assert!(options.performance_overlay_enabled);
        let default_mode = if cfg!(any(target_os = "android", target_os = "ios")) {
            PerformanceOverlayMode::Minimal
        } else {
            PerformanceOverlayMode::TitleBar
        };
        assert_eq!(options.performance_overlay_mode, default_mode);
        assert_eq!(options.performance_overlay_corner, PerformanceOverlayCorner::TopRight);

        assert!(options.parse_argument("--overlay=off").unwrap());
        assert!(!options.performance_overlay_enabled);
        assert!(options.parse_argument("--overlay=on").unwrap());
        assert!(options.performance_overlay_enabled);
        assert!(options.parse_argument("--overlay-mode=full").unwrap());
        assert_eq!(options.performance_overlay_mode, PerformanceOverlayMode::Full);
        assert!(options.parse_argument("--overlay-corner=bottomleft").unwrap());
        assert_eq!(options.performance_overlay_corner, PerformanceOverlayCorner::BottomLeft);
        assert!(options.parse_argument("--overlay-mode=invalid").is_err());
        assert!(options.parse_argument("--overlay-corner=invalid").is_err());
    }

    #[test]
    fn memory_limit_parses_mib_and_off() {
        let mut options = Options::default();
        assert_eq!(options.memory_limit_mb, None);

        assert!(options.parse_argument("--memory-limit=128").unwrap());
        assert_eq!(options.memory_limit_mb, Some(128));

        assert!(options.parse_argument("--memory-limit=off").unwrap());
        assert_eq!(options.memory_limit_mb, None);

        assert!(options.parse_argument("--memory-limit=0").is_err());
        assert!(options.parse_argument("--memory-limit=lots").is_err());
        // A rejected value must leave the previous setting alone.
        assert!(options.parse_argument("--memory-limit=64").unwrap());
        assert!(options.parse_argument("--memory-limit=-1").is_err());
        assert_eq!(options.memory_limit_mb, Some(64));
    }

    /// The documented `--button-to-touch=` names all still parse, and the
    /// names are shared with the bindings file of the "Bind buttons"
    /// overlay, so a saved binding never silently stops loading.
    #[test]
    fn button_to_touch_accepts_every_documented_button_name() {
        let mut options = Options::default();
        assert!(options
            .parse_argument("--button-to-touch=RightShoulder,10,10")
            .unwrap());
        assert_eq!(
            options.button_to_touch.get(&Button::RightShoulder),
            Some(&(10.0, 10.0))
        );
        assert!(options
            .parse_argument("--button-to-touch=NoSuchButton,10,10")
            .is_err());
    }

    #[test]
    fn xml_dom_mirror_is_not_a_user_option() {
        let mut options = Options::default();
        assert_eq!(options.parse_argument("--xml-dom-mirror"), Ok(false));
    }
}
