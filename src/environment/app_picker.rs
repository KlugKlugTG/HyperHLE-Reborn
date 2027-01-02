//! App picker GUI.

mod access_prompt;
mod alert;
mod archive_store;
mod arrangement;
mod classic;
mod home_screen;
pub(crate) mod localization;
mod settings_list;
mod shortcut;
mod software_update;

use self::arrangement::Arrangement;
use self::home_screen::{run_folder, Drag, FolderContext, FolderResult, GridItem};
use self::localization::{Language, LanguagePreference, LocalizedViews, Text};
use crate::bundle::Bundle;
use crate::guest_clock::GuestDate;
use crate::frameworks::core_graphics::cg_affine_transform::{
    CGAffineTransform, CGAffineTransformIdentity,
};
use crate::frameworks::core_graphics::cg_bitmap_context::{
    CGBitmapContextCreate, CGBitmapContextCreateImage,
};
use crate::frameworks::core_graphics::cg_color_space::CGColorSpaceCreateDeviceRGB;
use crate::frameworks::core_graphics::cg_context::{
    CGContextFillRect, CGContextRelease, CGContextScaleCTM, CGContextSetRGBFillColor,
    CGContextTranslateCTM,
};
use crate::frameworks::core_graphics::cg_image::{self, kCGImageAlphaPremultipliedLast};
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_run_loop::run_run_loop_single_iteration;
use crate::frameworks::foundation::ns_string;
use crate::frameworks::foundation::NSInteger;
use crate::frameworks::uikit::ui_font::{
    UILineBreakModeClip, UITextAlignmentCenter, UITextAlignmentLeft, UITextAlignmentRight,
};
use crate::frameworks::uikit::ui_gesture_recognizer::{
    UISwipeGestureRecognizerDirectionLeft, UISwipeGestureRecognizerDirectionRight,
};
use crate::frameworks::uikit::ui_geometry::UIEdgeInsets;
use crate::frameworks::uikit::ui_graphics::{UIGraphicsPopContext, UIGraphicsPushContext};
use crate::frameworks::uikit::ui_view::ui_control::ui_button::UIButtonTypeCustom;
use crate::frameworks::uikit::ui_view::ui_control::{
    UIControlEventTouchCancel, UIControlEventTouchDown, UIControlEventTouchDragExit,
    UIControlEventTouchDragInside, UIControlEventTouchDragOutside, UIControlEventTouchUpInside,
    UIControlEventTouchUpOutside, UIControlEventValueChanged, UIControlStateNormal,
};
use crate::fs::BundleData;
use crate::image::{Image, load_image_cached};
use crate::mem::Ptr;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
};
use crate::options::{Options, PerformanceOverlayCorner, PerformanceOverlayMode};
use crate::paths;
use crate::window::DeviceOrientation;
use crate::Environment;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicI8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Cached information about a scanned app, stored on disk so the app picker
/// doesn't have to open and parse every `.ipa`/`.app` bundle on every launch.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct CachedApp {
    path: String,
    /// File modification time in nanoseconds since the Unix epoch.
    mtime_ns: u64,
    /// File size in bytes.
    size: u64,
    /// Raw PNG bytes of the app's icon, so it can be re-decoded from the
    /// image cache without re-opening the bundle.
    icon_bytes: Vec<u8>,
    /// Whether iOS would apply the pre-iOS 7 sheen effect to this icon
    /// (`UIPrerenderedIcon` is absent or NO). Needed because the picked icon
    /// bytes are cached before the corners are rounded.
    icon_adds_sheen: bool,
    display_name: String,
    bundle_id: String,
}

/// Path of the app scan cache file, inside the user data directory.
fn app_scan_cache_path() -> PathBuf {
    paths::user_data_base_path().join("app_scan_cache.json")
}

/// Reads the app scan cache from disk. Returns an empty map on any error.
fn read_app_scan_cache() -> HashMap<String, CachedApp> {
    let Ok(text) = std::fs::read_to_string(&app_scan_cache_path()) else {
        return HashMap::new();
    };
    let Ok(list) = serde_json::from_str::<Vec<CachedApp>>(&text) else {
        return HashMap::new();
    };
    list.into_iter().map(|app| (app.path.clone(), app)).collect()
}

/// Writes the app scan cache to disk. Errors are ignored: a failed write just
/// means re-scanning next time.
fn write_app_scan_cache(apps: &[CachedApp]) {
    let Ok(json) = serde_json::to_string(apps) else { return };
    if let Err(error) = std::fs::write(&app_scan_cache_path(), json) {
        log!("Warning: couldn't write app scan cache: {error}");
    }
}

/// File metadata used to decide whether a cached app entry is still valid.
fn file_signature(path: &Path) -> Option<(u64, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    let mtime = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos() as u64;
    Some((mtime, metadata.len()))
}

/// Pending left (-1) or right (+1) arrow key press, 0 if none. Written by the
/// window event handler and consumed by the picker loop.
static PENDING_ARROW_KEY: AtomicI8 = AtomicI8::new(0);
static PENDING_MOUSE_WHEEL: AtomicI32 = AtomicI32::new(0);

/// Records an arrow key press for the app picker to act on.
pub fn post_arrow_key(dir: i8) {
    PENDING_ARROW_KEY.store(dir, Ordering::Relaxed);
}

pub fn post_mouse_wheel(delta: i32) {
    PENDING_MOUSE_WHEEL.fetch_add(delta, Ordering::Relaxed);
}

struct AppInfo {
    path: PathBuf,
    display_name: String,
    /// `CFBundleIdentifier`, which also names the app's sandbox directory.
    bundle_id: String,
    icon: Option<Image>,
    /// `NSString*`
    display_name_ns_string: Option<id>,
    /// `UIImage*`
    icon_ui_image: Option<id>,
}

fn last_app_record_path() -> PathBuf {
    paths::user_data_base_path().join(paths::LAST_APP_FILE)
}

/// `HYPERHLE_AUTO_LAUNCH` names an app (file name, or a bundle id) inside the
/// apps directory to start immediately, bypassing the home screen. `1` means
/// "the only app there is". Only apps the picker itself would list are
/// accepted, so this can't be used to run something outside the apps folder.
fn auto_launch_app(apps_dir: &Path) -> Option<PathBuf> {
    // Android cannot set environment variables on the app process, so the same
    // request can also be written to a file in the user data directory.
    let request = match std::env::var("HYPERHLE_AUTO_LAUNCH") {
        Ok(value) => value,
        Err(_) => std::fs::read_to_string(
            paths::user_data_base_path().join(paths::AUTO_LAUNCH_FILE),
        )
        .ok()?,
    };
    let request = request.trim().to_string();
    let request = request.as_str();
    if request.is_empty() || request == "0" {
        return None;
    }
    let apps = enumerate_apps(apps_dir).ok()?;
    if request == "1" {
        return match apps.as_slice() {
            [only] => Some(only.path.clone()),
            _ => None,
        };
    }
    apps.iter()
        .find(|app| {
            app.path.file_name().is_some_and(|name| name == request)
                || app.bundle_id == request
                || app.display_name == request
        })
        .map(|app| app.path.clone())
}

fn read_last_app_path() -> Option<PathBuf> {
    let value = std::fs::read_to_string(last_app_record_path()).ok()?;
    Some(PathBuf::from(value.trim()))
}

fn remember_last_app_path(path: &Path) {
    if let Err(error) = std::fs::write(last_app_record_path(), path.to_string_lossy().as_bytes()) {
        log!("Warning: couldn't save last launched app path: {error}");
    }
}

/// App picker entry point. `auto_launch` names an app to start without showing
/// the home screen, which is how CI (and the simulator) starts a game on a
/// device where tapping the icon is not scriptable.
pub fn app_picker(options: Options, show_lock_screen: bool) -> Result<(PathBuf, Vec<String>), String> {
    let apps_dir = paths::user_data_base_path().join(paths::APPS_DIR);
    if let Some(app_path) = auto_launch_app(&apps_dir) {
        echo!("Auto-launching: {}", app_path.display());
        let option_args = options_for_shortcut(&options, &app_path);
        return Ok((app_path, option_args));
    }

    let apps = if !apps_dir.is_dir() {
        Err(AppListError::MissingDirectory)
    } else {
        enumerate_apps(&apps_dir).map_err(AppListError::ReadDirectory)
    };

    show_app_picker_gui(options, apps, show_lock_screen)
}

/// Remember the app that a shortcut starts, and get the options for it that the
/// app picker would use.
pub fn options_for_shortcut(options: &Options, app: &Path) -> Vec<String> {
    remember_last_app_path(app);
    let settings = PickerSettings::load(options, crate::window::angle_backend_available());
    settings.start_logging();
    settings.option_args()
}

#[derive(Debug)]
enum AppListError {
    MissingDirectory,
    ReadDirectory(std::io::Error),
}

impl AppListError {
    fn message(&self, language: Language, directory: &Path) -> String {
        let path = directory.display().to_string();
        match self {
            Self::MissingDirectory => language.format(Text::MissingAppsDirectory, &[&path]),
            Self::ReadDirectory(error) => {
                language.format(Text::ReadAppsDirectory, &[&path, &error.to_string()])
            }
        }
    }
}

/// Result of scanning one app bundle: metadata plus the icon's raw bytes
/// (so the icon can be re-decoded from cache without re-opening the bundle).
struct ScanResult {
    path: PathBuf,
    display_name: String,
    bundle_id: String,
    icon_bytes: Option<Vec<u8>>,
    /// See `CachedApp::icon_adds_sheen`.
    icon_adds_sheen: bool,
}

/// Scan a single `.app`/`.ipa` bundle, returning its metadata and icon bytes.
fn scan_one_app(app_path: &Path) -> Option<ScanResult> {
    let (bundle, fs) = BundleData::open_any(app_path)
        .and_then(|bundle_data| {
            Bundle::new_bundle_and_fs_from_host_path(
                bundle_data,
                /* read_only_mode: */ true,
            )
        })
        .ok()?;

    let display_name = bundle.display_name().to_owned();
    let bundle_id = bundle.bundle_identifier().to_owned();

    // Pick the icon exactly like `Bundle::load_icon` does (highest decoded
    // resolution, UIPrerenderedIcon for the sheen), but keep the raw bytes so
    // the scan cache can store them.
    let (icon_bytes, icon_adds_sheen) = match bundle.best_icon_data(&fs) {
        Ok((bytes, add_sheen)) => (Some(bytes), add_sheen),
        Err(e) => {
            log!(
                "Warning: couldn't load icon for app bundle {}: {} (displaying placeholder instead)",
                app_path.display(),
                e
            );
            (None, true)
        }
    };

    Some(ScanResult {
        path: app_path.to_path_buf(),
        display_name,
        bundle_id,
        icon_bytes,
        icon_adds_sheen,
    })
}

fn enumerate_apps(apps_dir: &Path) -> Result<Vec<AppInfo>, std::io::Error> {
    let cache = read_app_scan_cache();
    let mut apps = Vec::new();
    let mut refreshed_cache = Vec::new();
    let mut directories = vec![apps_dir.to_path_buf()];

    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory)? {
            let app_path = entry?.path();
            let extension = app_path.extension();
            if extension == Some(OsStr::new("app")) || extension == Some(OsStr::new("ipa")) {
                let signature = file_signature(&app_path);
                let cached = signature.and_then(|(mtime, size)| {
                    cache.get(app_path.to_str()?).filter(|c| c.mtime_ns == mtime && c.size == size)
                });

                if let Some(cached_app) = cached {
                    // Cache hit: reuse display_name and bundle_id, re-decode the
                    // icon from the image cache (raw RGBA, no PNG decode).
                    let icon = if cached_app.icon_bytes.is_empty() {
                        None
                    } else {
                        load_image_cached(&cached_app.icon_bytes)
                            .ok()
                            .map(|mut image| {
                                image.round_icon_corners(cached_app.icon_adds_sheen);
                                image
                            })
                    };
                    apps.push(AppInfo {
                        path: app_path,
                        display_name: cached_app.display_name.clone(),
                        bundle_id: cached_app.bundle_id.clone(),
                        icon,
                        display_name_ns_string: None,
                        icon_ui_image: None,
                    });
                    refreshed_cache.push(cached_app.clone());
                    continue;
                }

                // Cache miss (or first run): scan the bundle fully.
                let Some(scan) = scan_one_app(&app_path) else {
                    log!(
                        "Warning: couldn't open app bundle {} (skipping)",
                        app_path.display()
                    );
                    continue;
                };

                let icon = scan
                    .icon_bytes
                    .as_ref()
                    .and_then(|bytes| load_image_cached(bytes).ok())
                    .map(|mut image| {
                        image.round_icon_corners(scan.icon_adds_sheen);
                        image
                    });

                apps.push(AppInfo {
                    path: scan.path.clone(),
                    display_name: scan.display_name.clone(),
                    bundle_id: scan.bundle_id.clone(),
                    icon,
                    display_name_ns_string: None,
                    icon_ui_image: None,
                });

                if let Some((mtime, size)) = signature {
                    refreshed_cache.push(CachedApp {
                        path: scan.path.to_string_lossy().to_string(),
                        mtime_ns: mtime,
                        size,
                        icon_bytes: scan.icon_bytes.clone().unwrap_or_default(),
                        icon_adds_sheen: scan.icon_adds_sheen,
                        display_name: scan.display_name.clone(),
                        bundle_id: scan.bundle_id.clone(),
                    });
                }
            } else if app_path.is_dir() {
                directories.push(app_path);
            }
        }
    }

    // Persist the updated cache so the next launch can skip re-scanning.
    write_app_scan_cache(&refreshed_cache);

    apps.sort_by_key(|app| app.display_name.to_uppercase());
    Ok(apps)
}

fn sqlite_file_belongs_to_bundle(
    file_name: &str,
    bundle_id: &str,
    other_bundle_ids: &[&str],
) -> bool {
    let target_prefix = format!("{}_", sqlite_namespace(bundle_id));
    if !file_name.starts_with(target_prefix.as_str()) {
        return false;
    }
    !other_bundle_ids.iter().any(|other_id| {
        if *other_id == bundle_id {
            return false;
        }
        let other_prefix = format!("{}_", sqlite_namespace(other_id));
        other_prefix.len() > target_prefix.len() && file_name.starts_with(other_prefix.as_str())
    })
}

/// Deletes an app completely, like iOS does when an app and its data are
/// removed: the `.app` folder or `.ipa` file in the apps directory, the
/// sandbox folder (`Documents`, `Library`, ...) and the SQLite databases.
fn delete_app(app: &AppInfo, all_apps: &[AppInfo]) -> Result<(), String> {
    // The app goes first. If that fails, its data is kept.
    let removed = if app.path.is_dir() {
        std::fs::remove_dir_all(&app.path)
    } else {
        std::fs::remove_file(&app.path)
    };
    removed.map_err(|e| format!("couldn't delete {}: {}", app.path.display(), e))?;
    echo!("Deleted app: {}", app.path.display());

    // If another installed bundle/IPA shares the exact same bundle identifier,
    // keep the shared sandbox and SQLite databases intact.
    if all_apps
        .iter()
        .any(|other| other.path != app.path && other.bundle_id == app.bundle_id)
    {
        log!(
            "Keeping shared app data for {:?} because another bundle with the same ID remains installed",
            app.bundle_id
        );
        return Ok(());
    }

    // The app is already gone, so failures from here on are only logged.
    if is_plain_name(&app.bundle_id) {
        let sandbox_dir = paths::user_data_base_path()
            .join(paths::SANDBOX_DIR)
            .join(&app.bundle_id);
        if sandbox_dir.exists() {
            match std::fs::remove_dir_all(&sandbox_dir) {
                Ok(()) => echo!("Deleted app data: {}", sandbox_dir.display()),
                Err(e) => log!("Warning: couldn't delete {}: {}", sandbox_dir.display(), e),
            }
        }
    } else {
        log!(
            "Warning: not deleting the data of {:?}, its bundle identifier is not a plain name",
            app.bundle_id
        );
    }

    // touchHLE names each database `{namespace}_{file name}`. Exclude longer
    // sibling namespaces (`com.foo.game_hd_` when deleting `com.foo.game`).
    let other_bundle_ids: Vec<&str> = all_apps
        .iter()
        .filter(|other| other.path != app.path)
        .map(|other| other.bundle_id.as_str())
        .collect();
    let sqlite_dir = paths::user_data_base_path().join(paths::SQLITE_DIR);
    if let Ok(entries) = std::fs::read_dir(&sqlite_dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if sqlite_file_belongs_to_bundle(&file_name, &app.bundle_id, &other_bundle_ids)
                && path.is_file()
            {
                if let Err(e) = std::fs::remove_file(&path) {
                    log!("Warning: couldn't delete {}: {}", path.display(), e);
                }
            }
        }
    }
    Ok(())
}

/// The name that libsqlite3.rs uses for an app's databases.
fn sqlite_namespace(bundle_id: &str) -> String {
    bundle_id
        .replace('/', "_")
        .replace('\\', "_")
        .replace(':', "_")
        .replace(' ', "_")
}

/// Whether `name` is one ordinary path component, so that joining it onto a
/// directory can't point somewhere else (e.g. `..` or `a/b`).
fn is_plain_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        )
}

#[cfg(test)]
mod delete_app_tests {
    use super::*;

    #[test]
    fn sqlite_namespace_matches_libsqlite3() {
        assert_eq!(sqlite_namespace("com.example.game"), "com.example.game");
        assert_eq!(sqlite_namespace("com.example.my game"), "com.example.my_game");
    }

    #[test]
    fn only_plain_names_are_accepted() {
        assert!(is_plain_name("com.example.game"));
        assert!(!is_plain_name(""));
        assert!(!is_plain_name("."));
        assert!(!is_plain_name(".."));
        assert!(!is_plain_name("a/b"));
        assert!(!is_plain_name("a\\b"));
    }

    #[test]
    fn sqlite_prefix_excludes_longer_sibling_bundle_id() {
        let others = ["com.foo.game_hd", "com.bar.other"];
        assert!(sqlite_file_belongs_to_bundle(
            "com.foo.game_save.sqlite",
            "com.foo.game",
            &others
        ));
        assert!(!sqlite_file_belongs_to_bundle(
            "com.foo.game_hd_save.sqlite",
            "com.foo.game",
            &others
        ));
    }
}

/// Watch state for detecting a newly copied-in .ipa file.
struct IpaWatch {
    last_seen: Vec<(String, u64)>,
    dirty: bool,
    last_change: Option<Instant>,
}

/// List the .ipa files directly inside the apps directory, as (name, size).
///
/// The size matters: a file that is still being copied grows, and must not
/// be opened until it is complete. This is cheap enough to poll every
/// run-loop iteration, unlike a full [enumerate_apps], which opens every
/// app bundle.
fn list_top_level_ipa_files(apps_dir: &Path) -> Vec<(String, u64)> {
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(apps_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension() == Some(OsStr::new("ipa")) {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                files.push((name, size));
            }
        }
    }
    files.sort();
    files
}

/// How long the .ipa listing must stay unchanged before the app grid is
/// refreshed, so that a file that is still being copied is left alone.
const IPA_COPY_SETTLE_TIME: Duration = Duration::from_millis(500);

#[derive(Default)]
struct AppPickerDelegateHostObject {
    switch_motions: Vec<classic::SwitchMotion>,
    switches: HashMap<id, classic::SwitchTracking>,
    icon_tapped: id,
    // Set by the add-app tile; kept separately from icon_tapped because the
    // picker needs to wait for a newly copied IPA to settle before reloading.
    add_ipa: bool,
    recent_app_tapped: bool,
    status_accessory_tapped: bool,
    access_prompt_confirm: bool,
    access_prompt_cancel: bool,
    access_prompt_submit: bool,
    // Actions used by the built-in Internet Archive store screen.
    archive_store_close: bool,
    archive_store_search: bool,
    archive_store_previous: bool,
    archive_store_next: bool,
    archive_store_back: bool,
    archive_store_retry: bool,
    archive_store_cancel: bool,
    archive_store_item: Option<NSInteger>,
    archive_store_download: Option<NSInteger>,
    archive_store_tab: Option<NSInteger>,
    archive_store_sort: bool,
    archive_store_fuzzy: bool,
    archive_store_queue_action: Option<NSInteger>,
    archive_store_tap: Option<CGPoint>,
    settings_show: bool,
    settings_hide: bool,
    settings_page: Option<usize>,
    software_update_show: bool,
    software_update_back: bool,
    software_update_action: bool,
    software_update_learn_more: bool,
    scale_hack_default: bool,
    scale_hack1: bool,
    scale_hack2: bool,
    scale_hack3: bool,
    scale_hack4: bool,
    orientation_default: bool,
    orientation_landscape_left: bool,
    orientation_landscape_right: bool,
    orientation_portrait_upside_down: bool,
    analog_stick_tilt_controls: Option<bool>,
    network: Option<bool>,
    game_center_authenticated: Option<bool>,
    show_fps: Option<bool>,
    overlay_mode: Option<PerformanceOverlayMode>,
    overlay_corner: Option<PerformanceOverlayCorner>,
    cheat_engine: Option<bool>,
    granny_invincible: Option<bool>,
    fruit_ninja_invincible: Option<bool>,
    shadow_fight_invincible: Option<bool>,
    a8_money: Option<bool>,
    quick_menu: Option<bool>,
    /// "Bind buttons" (Settings > Display): the BlueStacks-style overlay.
    bind_buttons: Option<bool>,
    dladdr: Option<bool>,
    debug_log: Option<bool>,
    log_filter_choice: Option<crate::log::LogFilter>,
    log_filter_toggle: bool,
    /// `Some(..)` only when the user just flipped the switch: `None` means no
    /// change is pending. The saved state is tri-state (see `PickerSettings`).
    rotation_fix: Option<bool>,
    /// `Some(..)` only when the user just flipped the switch.
    fix_movie_player: Option<bool>,
    skip_movie_player: Option<bool>,
    /// `Some(..)` only when the user just flipped the "Fix text" switch.
    fix_text: Option<bool>,
    /// `Some(..)` only when the user just flipped the "Legacy GLES buffers"
    /// switch.
    legacy_gles_buffers: Option<bool>,
    /// `Some(..)` only when the user just flipped the "Stretch fix" switch.
    stretch_fix: Option<bool>,
    fps_limit_default: bool,
    fps_limit15: bool,
    fps_limit30: bool,
    fps_limit60: bool,
    fps_limit_off: bool,
    /// `Some(..)` only when the user just picked an entry of the RAM limiter
    /// dropdown.
    memory_limit_tag: Option<i32>,
    memory_limit_toggle: bool,
    memory_limit_scroll_to: Option<CGFloat>,
    /// `Some(..)` when a key of the custom-size keypad was tapped: a digit
    /// `0`-`9`, or [CUSTOM_LIMIT_BACKSPACE_KEY].
    memory_limit_custom_key: Option<i32>,
    memory_limit_custom_confirm: bool,
    memory_limit_custom_cancel: bool,
    date_tag: Option<i32>,
    date_toggle: bool,
    /// Like `memory_limit_custom_key`, for the date keypad.
    date_custom_key: Option<i32>,
    date_custom_confirm: bool,
    date_custom_cancel: bool,
    preserve_aspect_ratio: Option<bool>,
    show_lock_screen: Option<bool>,
    force_composition: Option<bool>,
    gles_native: Option<bool>,
    /// `Some(..)` only when the user just flipped the switch: `None` means no
    /// change is pending. The saved state is tri-state (see `PickerSettings`).
    no_gles3: Option<bool>,
    fullscreen: Option<bool>,
    device_model_tag: Option<i32>,
    device_model_toggle: bool,
    device_model_scroll_to: Option<CGFloat>,
    language_tag: Option<i32>,
    language_toggle: bool,
    ui_language: Option<LanguagePreference>,
    ui_language_toggle: bool,
    ui_language_scroll_to: Option<CGFloat>,
    language_scroll_to: Option<CGFloat>,
    /// Set when a finger goes down on an app icon (`UIControlEventTouchDown`).
    icon_touch_down: id,
    /// Set when a touch that started on an icon stops being a tap.
    icon_touch_cancelled: bool,
    /// Where the finger on an icon is in `picker_view`.
    icon_touch_point: CGPoint,
    /// Set when a finger that went down on an icon was lifted, wherever it was.
    icon_released: bool,
    /// The view that all others of the picker are in.
    picker_view: id,
    /// The tag of the button that was tapped in an alert.
    alert_button: Option<usize>,
    /// Set when an open folder should close.
    folder_close: bool,
    /// Set when the name of a folder has been typed in.
    folder_named: bool,
    remove_icon: Option<usize>,
    finish_icon_editing: bool,
    delete_cancel: bool,
    delete_confirm: bool,
    /// Set when the horizontal swipe recognizers fire (old-iOS page change).
    swipe_left: bool,
    swipe_right: bool,
    lock_screen_unlocked: bool,
    lock_slider_progress: f32,
    lock_thumb_range: f32,
    lock_slider_armed: bool,
}
impl HostObject for AppPickerDelegateHostObject {}

/// The framerate limits offered by the Display section, besides "Default"
/// (which leaves the command line and the options files in charge).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FpsLimit {
    Fps15,
    Fps30,
    Fps60,
    Off,
}

impl FpsLimit {
    /// The value of `--fps-limit=`, and the name used in the settings file.
    fn short_name(self) -> &'static str {
        match self {
            FpsLimit::Fps15 => "15",
            FpsLimit::Fps30 => "30",
            FpsLimit::Fps60 => "60",
            FpsLimit::Off => "off",
        }
    }

    fn from_short_name(value: &str) -> Option<Self> {
        match value {
            "15" => Some(FpsLimit::Fps15),
            "30" => Some(FpsLimit::Fps30),
            "60" => Some(FpsLimit::Fps60),
            "off" => Some(FpsLimit::Off),
            _ => None,
        }
    }

    /// The index of the segment button that shows this choice.
    fn segment_index(self) -> usize {
        match self {
            FpsLimit::Fps15 => 1,
            FpsLimit::Fps30 => 2,
            FpsLimit::Fps60 => 3,
            FpsLimit::Off => 4,
        }
    }
}

/// The choices offered by the "RAM Limiter" dropdown, in display order:
/// `None` is "Default" (the Device model decides), otherwise the cap in MiB.
/// The "Custom…" entry that opens the size keypad is appended by
/// [memory_limit_dropdown_spec] and tagged [MEMORY_LIMIT_CUSTOM_TAG].
const MEMORY_LIMIT_CHOICES: &[Option<u32>] = &[
    None,
    Some(32),
    Some(64),
    Some(128),
    Some(256),
    Some(512),
    Some(1024),
    Some(2048),
];

/// The dropdown tag of the "Custom…" entry, which is not a size of its own.
const MEMORY_LIMIT_CUSTOM_TAG: i32 = MEMORY_LIMIT_CHOICES.len() as i32;

/// The button title of the "RAM Limiter" dropdown for a choice.
fn memory_limit_label(language: Language, choice: Option<u32>) -> String {
    match choice {
        None => language.text(Text::Default).to_owned(),
        Some(mb) if mb >= 1024 && mb % 1024 == 0 => format!("{} GB", mb / 1024),
        Some(mb) => format!("{mb} MB"),
    }
}

/// The dropdown tag of a RAM limiter choice (`0` is "Default").
///
/// A size that isn't one of the presets is a custom one: it keeps the
/// "Custom…" row ticked, so reopening the settings screen still shows where
/// the current value came from.
fn memory_limit_tag(choice: Option<u32>) -> i32 {
    MEMORY_LIMIT_CHOICES
        .iter()
        .position(|candidate| *candidate == choice)
        .map_or(MEMORY_LIMIT_CUSTOM_TAG, |index| index as i32)
}

/// The RAM limiter choice of a dropdown tag.
///
/// The "Custom…" tag has no size of its own (it opens the keypad), so it maps
/// to `None` like any other tag that names no preset.
fn memory_limit_choice(tag: Option<i32>) -> Option<u32> {
    tag.and_then(|tag| MEMORY_LIMIT_CHOICES.get(tag as usize).copied().flatten())
}

/// Digits a custom size may have. Four allows "3072" and still refuses
/// nonsense like a pasted phone number.
const CUSTOM_LIMIT_MAX_DIGITS: usize = 4;
/// Smallest and largest custom sizes, in MiB. The upper bound leaves room for
/// the app's segments, stacks and the null segment inside the guest's 4 GiB
/// address space.
const CUSTOM_LIMIT_MIN_MB: u32 = 1;
const CUSTOM_LIMIT_MAX_MB: u32 = 3072;
/// Keypad tag of the backspace key (`0`-`9` are the digits).
const CUSTOM_LIMIT_BACKSPACE_KEY: i32 = 10;

/// The size a custom-limit keypad input means, in MiB.
///
/// This is the whole point of the keypad: the digits are mebibytes, so "10" is
/// 10 MB and "3000" is about 3 GB. `None` for an empty, non-numeric or
/// zero input, which leaves the previous cap alone; anything above the
/// ceiling is clamped rather than refused, since typing one digit too many
/// shouldn't lose the value.
fn custom_memory_limit_mb(input: &str) -> Option<u32> {
    if input.is_empty()
        || input.len() > CUSTOM_LIMIT_MAX_DIGITS
        || !input.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mb: u32 = input.parse().ok()?;
    if mb < CUSTOM_LIMIT_MIN_MB {
        return None;
    }
    Some(mb.min(CUSTOM_LIMIT_MAX_MB))
}

/// What the keypad shows above the digits: the size as the dropdown would
/// label it, so "3000" reads as "3000 MB" and "3072" as "3 GB".
fn custom_memory_limit_display(input: &str) -> String {
    if input.is_empty() {
        return "—".to_string();
    }
    match custom_memory_limit_mb(input) {
        // An actual number has the same label in both languages.
        Some(mb) => memory_limit_label(Language::English, Some(mb)),
        // Only reachable for "0": show what was typed so the keypad still
        // echoes the finger presses.
        None => format!("{input} MB"),
    }
}

const DATE_DEFAULT_TAG: i32 = 0;
const DATE_CUSTOM_TAG: i32 = 1;
/// The date keypad takes the eight digits of YYYYMMDD.
const DATE_DIGITS: usize = 8;

fn date_tag(date: Option<GuestDate>) -> i32 {
    if date.is_some() { DATE_CUSTOM_TAG } else { DATE_DEFAULT_TAG }
}

fn date_label(language: Language, date: Option<GuestDate>) -> String {
    date.map_or_else(|| language.text(Text::Default).to_owned(), |date| date.to_string())
}

/// What the date keypad shows above the digits: the date typed so far, with
/// the letters of the format in the places of the missing digits.
fn date_input_display(input: &str) -> String {
    let digits: String = input.chars().chain("YYYYMMDD".chars().skip(input.len())).collect();
    format!("{}-{}-{}", &digits[..4], &digits[4..6], &digits[6..])
}

#[derive(Clone, PartialEq)]
struct PickerSettings {
    scale_hack: Option<NonZeroU32>,
    orientation: Option<DeviceOrientation>,
    fullscreen: bool,
    preserve_aspect_ratio: bool,
    show_lock_screen: bool,
    gles_native: bool,
    force_composition: bool,
    show_fps: bool,
    /// `--dladdr`: use the real dyld image list for `dladdr()`.
    /// Global preference; app-specific options can override it.
    dladdr: bool,
    debug_log: Option<bool>,
    log_filter: crate::log::LogFilter,
    overlay_mode: PerformanceOverlayMode,
    overlay_corner: PerformanceOverlayCorner,
    /// `None` leaves these compatibility fixes to the command line and the
    /// app-specific options files. `Some(..)` is the global preference from
    /// Settings, used unless the selected app's profile specifies otherwise.
    rotation_fix: Option<bool>,
    fix_movie_player: Option<bool>,
    skip_movie_player: Option<bool>,
    /// `--fix-text`: use the newer Core Text font registration/lookup and
    /// em-based glyph metrics. `None` leaves the legacy text path in charge;
    /// `Some(..)` is an explicit choice from Settings > Graphics.
    fix_text: Option<bool>,
    /// `--no-gles3`: pretend the GPU has no OpenGL ES 3.0 support, so apps
    /// that feature-test for it take their older GLES renderer instead.
    /// `None` leaves the choice to the command line and the app-specific
    /// options files; `Some(..)` is the global preference from Settings >
    /// Graphics, including an explicit "off" for apps without a profile.
    no_gles3: Option<bool>,
    /// `--legacy-gles-buffers`: use the lenient pre-rework emulation of
    /// OpenGL ES buffer objects, for games whose streaming loaders assume a
    /// buffer mapping cannot fail. `None` keeps the default storage policy,
    /// `Some(..)` is an explicit choice from Settings > Graphics.
    legacy_gles_buffers: Option<bool>,
    /// "Stretch fix" (Settings > Graphics): launch the app with
    /// `--landscape-uiscreen-bounds --present-rotate=0`. That makes an app
    /// which allocates its renderbuffer before it is attached to a window see
    /// landscape UIScreen bounds, and stops the presenter from rotating (and
    /// so stretching) the frame a second time. `None` leaves the choice to
    /// the command line and the app-specific profiles; `Some(..)` is an
    /// explicit choice from Settings > Graphics.
    stretch_fix: Option<bool>,
    /// `None` leaves the FPS limit to the command line and the app-specific
    /// options files. `Some(..)` is an explicit choice from the Display
    /// section, which is re-emitted on every later launch.
    fps_limit: Option<FpsLimit>,
    /// `None` is the date of the host.
    guest_date: Option<GuestDate>,
    /// `None` is "Default" (the Device model decides, unless an options file
    /// sets the cap).
    /// `Some(..)` is an explicit "RAM Limiter" choice, in MiB.
    memory_limit_mb: Option<u32>,
    cheat_engine: bool,
    granny_invincible: Option<bool>,
    fruit_ninja_invincible: Option<bool>,
    shadow_fight_invincible: Option<bool>,
    a8_money: Option<bool>,
    /// Show the in-game quick menu (the pause button in the top-left corner).
    quick_menu: bool,
    /// Show the "Bind buttons" overlay (the gamepad-to-touch markers).
    bind_buttons: bool,
    network: bool,
    game_center_authenticated: bool,
    analog_stick_tilt_controls: bool,
    device_model_tag: Option<i32>,
    language_tag: Option<i32>,
    ui_language: LanguagePreference,
}

impl PickerSettings {
    /// Command-line options for an app that is started with these settings
    fn option_args(&self) -> Vec<String> {
        let show_fullscreen_row = !crate::window::Window::rotatable_fullscreen();
        let mut option_args = Vec::new();
        // Apply user-specified overrides
        if let Some(scale_hack) = self.scale_hack {
            option_args.push(format!("--scale-hack={}", scale_hack.get()));
        }
        if let Some(orientation) = self.orientation {
            option_args.push(
                match orientation {
                    DeviceOrientation::LandscapeLeft => "--landscape-left",
                    DeviceOrientation::LandscapeRight => "--landscape-right",
                    DeviceOrientation::PortraitUpsideDown => "--upside-down",
                    _ => todo!(),
                }
                .to_string(),
            );
        }
        if self.fullscreen {
            option_args.push("--fullscreen".to_string());
        } else {
            option_args.push("--no-fullscreen".to_string());
        }
        if show_fullscreen_row {
            option_args.push(
                if self.preserve_aspect_ratio {
                    "--preserve-aspect-ratio"
                } else {
                    "--no-preserve-aspect-ratio"
                }
                .to_string(),
            );
        }
        if !self.analog_stick_tilt_controls {
            option_args.push("--disable-analog-stick-tilt-controls".to_string());
        } else {
            option_args.push("--enable-analog-stick-tilt-controls".to_string());
        }
        if self.network {
            option_args.push("--allow-network-access".to_string());
        } else {
            option_args.push("--no-network-access".to_string());
        }
        option_args.push(quick_options_trainer_argument(self.cheat_engine).to_string());
        if let Some(enabled) = self.a8_money {
            let flag = if enabled { "--a8-money" } else { "--no-a8-money" };
            option_args.push(flag.to_string());
        }
        if let Some(enabled) = self.granny_invincible {
            option_args.push(
                if enabled { "--granny-invincible" } else { "--no-granny-invincible" }
                    .to_string(),
            );
        }
        if let Some(enabled) = self.fruit_ninja_invincible {
            option_args.push(
                if enabled {
                    "--fruit-ninja-invincible"
                } else {
                    "--no-fruit-ninja-invincible"
                }
                .to_string(),
            );
        }
        if let Some(enabled) = self.shadow_fight_invincible {
            option_args.push(
                if enabled {
                    "--shadow-fight-invincible"
                } else {
                    "--no-shadow-fight-invincible"
                }
                .to_string(),
            );
        }
        option_args.push(
            if self.dladdr {
                "--dladdr"
            } else {
                "--no-dladdr"
            }
            .to_string(),
        );
        option_args.push(
            if self.quick_menu {
                "--quick-menu"
            } else {
                "--no-quick-menu"
            }
            .to_string(),
        );
        option_args.push(
            if self.bind_buttons {
                "--bind-buttons"
            } else {
                "--no-bind-buttons"
            }
            .to_string(),
        );
        option_args.push(
            if self.game_center_authenticated {
                "--game-center-authenticated"
            } else {
                "--no-game-center-authenticated"
            }
            .to_string(),
        );

        let show_fps = self.show_fps && !crate::gles::perf_overlay::hidden_by_environment();
        let overlay = if show_fps { "on" } else { "off" };
        option_args.push(format!("--overlay={overlay}"));
        option_args.push(format!(
            "--overlay-mode={}",
            self.overlay_mode.short_name()
        ));
        option_args.push(format!(
            "--overlay-corner={}",
            self.overlay_corner.short_name()
        ));

        let force_composition = quick_options_force_composition_argument(self.force_composition);
        option_args.push(force_composition.to_string());

        if let Some(date) = self.guest_date {
            option_args.push(format!("--date={date}"));
        }
        option_args.extend(quick_options_limiter_arguments(
            self.fps_limit,
            self.memory_limit_mb,
        ));

        // The compatibility fixes are only emitted when the Settings screen
        // actually set them (see `quick_options_fix_arguments`).
        option_args.extend(quick_options_fix_arguments(
            self.rotation_fix,
            self.fix_movie_player,
            self.fix_text,
        ));
        if let Some(enabled) = self.skip_movie_player {
            option_args.push((if enabled { "--skip-movie-player" } else { "--no-skip-movie-player" }).to_string());
        }
        // Like the two fixes above, only emitted once the Settings screen made
        // an explicit choice, so an app-specific `--no-gles3` in the options
        // files survives an untouched switch.
        if let Some(enabled) = self.no_gles3 {
            option_args.push(quick_options_no_gles3_argument(enabled).to_string());
        }
        // Same policy as the switch above: an untouched switch leaves any
        // per-app `--legacy-gles-buffers` in the options files in charge.
        if let Some(enabled) = self.legacy_gles_buffers {
            option_args.push(quick_options_legacy_gles_buffers_argument(enabled).to_string());
        }
        // "Stretch fix": the two options always travel together, so an app
        // that draws in interface orientation gets landscape UIScreen bounds
        // and is not rotated a second time. An untouched switch emits
        // nothing, so app-specific profiles and the command line keep their
        // say, exactly like the other tri-state switches above.
        if let Some(enabled) = self.stretch_fix {
            option_args.extend(quick_options_stretch_fix_arguments(enabled));
        }
        // Always emit the global driver preference. The selected app's options
        // can specify a different driver when required.
        option_args.push(quick_options_gles_native_argument(self.gles_native).to_string());

        if let Some(tag) = self.device_model_tag {
            let tag = tag as NSInteger;
            if tag == DEVICE_TAG_DEFAULT {
                // No override — fall back to the app bundle / built-in default.
            } else if tag == DEVICE_TAG_AUTO {
                option_args.push("--device-family=auto".to_string());
            } else if let Some(family) = crate::window::DeviceFamily::for_tag(tag as usize) {
                option_args.push(format!("--device-family={}", family.option_name()));
            }
        }

        if let Some(arg) = language_argument(self.language_tag) {
            option_args.push(arg);
        }

        if let Some(enabled) = self.debug_log {
            option_args.push(if enabled { "--debug-log" } else { "--no-debug-log" }.to_string());
        }

        option_args.push(format!("--log-filter={}", self.log_filter.name()));
        option_args
    }

    /// Start logging before an app is opened, not just after the guest
    /// environment has been constructed.
    fn start_logging(&self) {
        if let Some(enabled) = self.debug_log {
            crate::log::set_debug_log_enabled(enabled);
        }
        crate::log::start_log_filter(self.log_filter);
    }

    fn load(options: &Options, angle_backend_available: bool) -> Self {
        let (gles_native, _) = quick_options_gles_native_state(options, angle_backend_available);
        let mut settings = Self {
            scale_hack: None,
            orientation: None,
            fullscreen: options.fullscreen,
            preserve_aspect_ratio: options.preserve_aspect_ratio,
            show_lock_screen: true,
            gles_native,
            force_composition: options.force_composition,
            show_fps: options.performance_overlay_enabled,
            dladdr: options.dladdr,
            debug_log: options.debug_log.then_some(true),
            log_filter: options.log_filter,
            overlay_mode: options.performance_overlay_mode.for_current_platform(),
            overlay_corner: options.performance_overlay_corner,
            // A flag passed on the command line is already an explicit choice;
            // show it as such. Without one, the fixes stay "unset" so the
            // app-specific defaults in the options files still apply.
            rotation_fix: options.rotation_fix.then_some(true),
            fix_movie_player: options.fix_movie_player.then_some(true),
            skip_movie_player: options.skip_movie_player.then_some(true),
            fix_text: options.fix_text.then_some(true),
            no_gles3: options.no_gles3.then_some(true),
            legacy_gles_buffers: options.legacy_gles_buffers.then_some(true),
            // The fix is the pair of options; a command line that already
            // asked for both shows the switch as on.
            stretch_fix: stretch_fix_requested(options),
            // Both start as "untouched": the command line already sticks
            // around and the options files still get their say. Only the saved
            // settings file below can make these explicit.
            fps_limit: None,
            guest_date: None,
            memory_limit_mb: None,
            cheat_engine: quick_options_trainer_enabled(options),
            granny_invincible: options.granny_invincible.then_some(true),
            fruit_ninja_invincible: options.fruit_ninja_invincible.then_some(true),
            shadow_fight_invincible: options.shadow_fight_invincible.then_some(true),
            a8_money: options.a8_money.then_some(true),
            quick_menu: options.quick_menu,
            bind_buttons: options.bind_buttons,
            network: options.network_access,
            game_center_authenticated: options.game_center_authenticated,
            analog_stick_tilt_controls: options.analog_stick_tilt_controls,
            device_model_tag: None,
            language_tag: None,
            ui_language: LanguagePreference::Auto,
        };
        let path = paths::user_data_base_path().join(paths::PICKER_SETTINGS_FILE);
        let Ok(contents) = std::fs::read_to_string(path) else {
            return settings;
        };
        for line in contents.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "scale_hack" => {
                    settings.scale_hack = match value {
                        "default" => None,
                        _ => value.parse().ok().and_then(NonZeroU32::new),
                    }
                }
                "orientation" => {
                    settings.orientation = match value {
                        "default" => None,
                        "landscape-left" => Some(DeviceOrientation::LandscapeLeft),
                        "landscape-right" => Some(DeviceOrientation::LandscapeRight),
                        "upside-down" => Some(DeviceOrientation::PortraitUpsideDown),
                        _ => settings.orientation,
                    }
                }
                "fullscreen" => set_bool(value, &mut settings.fullscreen),
                "preserve_aspect_ratio" => set_bool(value, &mut settings.preserve_aspect_ratio),
                "show_lock_screen" => set_bool(value, &mut settings.show_lock_screen),
                "gles_native" => set_bool(value, &mut settings.gles_native),
                "force_composition" => set_bool(value, &mut settings.force_composition),
                "show_fps" => set_bool(value, &mut settings.show_fps),
                "dladdr" => set_bool(value, &mut settings.dladdr),
                "debug_log" => set_bool_override(value, &mut settings.debug_log),
                "log_filter" => settings.log_filter = crate::log::LogFilter::from_name(value).unwrap_or_default(),
                "overlay_mode" => {
                    if let Some(mode) = PerformanceOverlayMode::from_short_name(value) {
                        settings.overlay_mode = mode;
                    }
                }
                "overlay_corner" => {
                    if let Some(corner) = PerformanceOverlayCorner::from_short_name(value) {
                        settings.overlay_corner = corner;
                    }
                }
                "rotation_fix" => set_bool_override(value, &mut settings.rotation_fix),
                "fix_movie_player" => set_bool_override(value, &mut settings.fix_movie_player),
                "skip_movie_player" => set_bool_override(value, &mut settings.skip_movie_player),
                "fix_text" => set_bool_override(value, &mut settings.fix_text),
                "no_gles3" => set_bool_override(value, &mut settings.no_gles3),
                "legacy_gles_buffers" => {
                    set_bool_override(value, &mut settings.legacy_gles_buffers)
                }
                "stretch_fix" => set_bool_override(value, &mut settings.stretch_fix),
                "guest_date" => settings.guest_date = GuestDate::parse(value),
                "fps_limit" => {
                    settings.fps_limit = FpsLimit::from_short_name(value);
                }
                "memory_limit_mb" => {
                    settings.memory_limit_mb = match value {
                        "default" => None,
                        _ => value.parse().ok().filter(|mb| *mb > 0),
                    };
                }
                "cheat_engine" => set_bool(value, &mut settings.cheat_engine),
                "granny_invincible" => set_bool_override(value, &mut settings.granny_invincible),
                "fruit_ninja_invincible" => {
                    set_bool_override(value, &mut settings.fruit_ninja_invincible);
                }
                "shadow_fight_invincible" => {
                    set_bool_override(value, &mut settings.shadow_fight_invincible);
                }
                "a8_money" => set_bool_override(value, &mut settings.a8_money),
                "quick_menu" => set_bool(value, &mut settings.quick_menu),
                "bind_buttons" => set_bool(value, &mut settings.bind_buttons),
                "network" => set_bool(value, &mut settings.network),
                // Not the name of earlier versions. They saved that it's off
                // for everybody who saved anything, and it does more now.
                "game_center_sign_in" => {
                    set_bool(value, &mut settings.game_center_authenticated)
                }
                "analog_stick_tilt_controls" => {
                    set_bool(value, &mut settings.analog_stick_tilt_controls)
                }
                "device_model_tag" => settings.device_model_tag = parse_optional_tag(value),
                "language_tag" => settings.language_tag = parse_optional_tag(value),
                "ui_language" => settings.ui_language = LanguagePreference::from_saved(value),
                _ => (),
            }
        }
        settings.overlay_mode = settings.overlay_mode.for_current_platform();
        settings
    }

    fn save(&self) {
        let path = paths::user_data_base_path().join(paths::PICKER_SETTINGS_FILE);
        let orientation = match self.orientation {
            None => "default",
            Some(DeviceOrientation::LandscapeLeft) => "landscape-left",
            Some(DeviceOrientation::LandscapeRight) => "landscape-right",
            Some(DeviceOrientation::PortraitUpsideDown) => "upside-down",
            Some(DeviceOrientation::Portrait) => "default",
        };
        let contents = format!(
            "# Saved by the graphical settings screen.\n\
             scale_hack={}\n\
             orientation={orientation}\n\
             fullscreen={}\n\
             preserve_aspect_ratio={}\n\
             show_lock_screen={}\n\
             gles_native={}\n\
             force_composition={}\n\
             show_fps={}\n\
             dladdr={}\n\
             debug_log={}\n\
             log_filter={}\n\
             overlay_mode={}\n\
             overlay_corner={}\n\
             rotation_fix={}\n\
             fix_movie_player={}\n\
             skip_movie_player={}\n\
             fix_text={}\n\
             no_gles3={}\n\
             legacy_gles_buffers={}\n\
             stretch_fix={}\n\
             guest_date={}\n\
             fps_limit={}\n\
             memory_limit_mb={}\n\
             cheat_engine={}\n\
             granny_invincible={}\n\
             fruit_ninja_invincible={}\n\
             shadow_fight_invincible={}\n\
             a8_money={}\n\
             quick_menu={}\n\
             bind_buttons={}\n\
             network={}\n\
             game_center_sign_in={}\n\
             analog_stick_tilt_controls={}\n\
             device_model_tag={}\n\
             language_tag={}\n\
             ui_language={}\n",
            self.scale_hack
                .map_or_else(|| "default".to_string(), |n| n.to_string()),
            self.fullscreen,
            self.preserve_aspect_ratio,
            self.show_lock_screen,
            self.gles_native,
            self.force_composition,
            self.show_fps,
            self.dladdr,
            optional_bool(self.debug_log),
            self.log_filter.name(),
            self.overlay_mode.short_name(),
            self.overlay_corner.short_name(),
            optional_bool(self.rotation_fix),
            optional_bool(self.fix_movie_player),
            optional_bool(self.skip_movie_player),
            optional_bool(self.fix_text),
            optional_bool(self.no_gles3),
            optional_bool(self.legacy_gles_buffers),
            optional_bool(self.stretch_fix),
            self.guest_date.map_or_else(|| "default".to_string(), |date| date.to_string()),
            self.fps_limit.map_or("default", |limit| limit.short_name()),
            self.memory_limit_mb
                .map_or_else(|| "default".to_string(), |mb| mb.to_string()),
            self.cheat_engine,
            optional_bool(self.granny_invincible),
            optional_bool(self.fruit_ninja_invincible),
            optional_bool(self.shadow_fight_invincible),
            optional_bool(self.a8_money),
            self.quick_menu,
            self.bind_buttons,
            self.network,
            self.game_center_authenticated,
            self.analog_stick_tilt_controls,
            optional_tag(self.device_model_tag),
            optional_tag(self.language_tag),
            self.ui_language.saved(),
        );
        if let Err(error) = std::fs::write(path, contents) {
            log!("Warning: couldn't save app picker settings: {error}");
        }
    }
}

fn set_bool(value: &str, setting: &mut bool) {
    match value {
        "true" => *setting = true,
        "false" => *setting = false,
        _ => (),
    }
}

/// Reads a tri-state setting from the picker settings file. Only explicit
/// `true`/`false` values are overrides; `default` (or an unknown value) leaves
/// the value derived from the command line untouched, so a CLI flag is not
/// silently cancelled by a saved "untouched switch" line.
fn set_bool_override(value: &str, setting: &mut Option<bool>) {
    match value {
        "true" => *setting = Some(true),
        "false" => *setting = Some(false),
        _ => (),
    }
}

fn optional_bool(value: Option<bool>) -> &'static str {
    match value {
        None => "default",
        Some(true) => "true",
        Some(false) => "false",
    }
}

fn parse_optional_tag(value: &str) -> Option<i32> {
    if value == "default" {
        None
    } else {
        value.parse().ok()
    }
}

fn optional_tag(tag: Option<i32>) -> String {
    tag.map_or_else(|| "default".to_string(), |tag| tag.to_string())
}

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    // Not a real iOS dylib obviously. This shouldn't really be in the list of
    // dylibs if we can avoid it somehow (TODO?).
    path: "/.touchHLE/AppPickerHelpers.dylib",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[],
    function_exports: &[],
};

/// Be careful! These classes go in the normal class list, just like everything
/// else, so an app could try to instantiate them. Don't give them special
/// powers that could be exploited!
const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation _touchHLE_AppPickerDelegate: NSObject

- (())iconTapped:(id)sender {
    // There is no allocWithZone: that creates AppPickerDelegateHostObject, so
    // this downcast effectively acts as an assertion that this class is being
    // used within the app picker, so it can't be abused. :)
    let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(this);
    host_obj.icon_tapped = sender;
}

- (())addIpa {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).add_ipa = true;
}

- (())statusAccessoryTapped {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).status_accessory_tapped = true;
}
- (())accessPromptConfirm {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).access_prompt_confirm = true;
}
- (())accessPromptCancel {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).access_prompt_cancel = true;
}

- (())archiveStoreClose {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_close = true;
}
- (())archiveStoreSearch {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_search = true;
}
- (())archiveStorePrevious {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_previous = true;
}
- (())archiveStoreNext {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_next = true;
}
- (())archiveStoreBack {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_back = true;
}
- (())archiveStoreRetry {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_retry = true;
}
- (())archiveStoreCancel {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_cancel = true;
}
- (())archiveStoreItem:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_item = Some(tag);
}
- (())archiveStoreDownload:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_download = Some(tag);
}
- (())archiveStoreTab:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_tab = Some(tag);
}
- (())archiveStoreSort {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_sort = true;
}
- (())archiveStoreFuzzy {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_fuzzy = true;
}
- (())archiveStoreQueueAction:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_queue_action = Some(tag);
}
- (())archiveStoreTap:(id)sender {
    let view: id = msg![env; sender view];
    let point: CGPoint = msg![env; sender locationInView:view];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).archive_store_tap = Some(point);
}
- (())textFieldShouldReturn:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(this);
    if tag == access_prompt::FIELD_TAG {
        host.access_prompt_submit = true;
    } else if tag == home_screen::NAME_FIELD_TAG {
        host.folder_named = true;
    } else {
        host.archive_store_search = true;
    }
    drop(host);
    let _: bool = msg![env; sender resignFirstResponder];
}

- (())settingsShow {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).settings_show = true;
}
- (())settingsOpenPage:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).settings_page = Some(tag as usize);
}
- (())settingsBack {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).settings_page = Some(0);
}
- (())settingsHide {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).settings_hide = true;
}
- (())achievementsShow {
    use crate::achievements::dashboard;
    dashboard::open(dashboard::Page::Home, None);
}
- (())softwareUpdateShow {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).software_update_show = true;
}
- (())softwareUpdateBack {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).software_update_back = true;
}
- (())softwareUpdateAction {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).software_update_action = true;
}
- (())softwareUpdateLearnMore {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).software_update_learn_more = true;
}
- (())scaleHackDefault {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).scale_hack_default = true;
}
- (())scaleHack1 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).scale_hack1 = true;
}
- (())scaleHack2 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).scale_hack2 = true;
}
- (())scaleHack3 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).scale_hack3 = true;
}
- (())scaleHack4 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).scale_hack4 = true;
}
- (())orientationDefault {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).orientation_default = true;
}
- (())orientationLandscapeLeft {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).orientation_landscape_left = true;
}
- (())orientationLandscapeRight {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).orientation_landscape_right = true;
}
- (())orientationPortraitUpsideDown {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).orientation_portrait_upside_down = true;
}
- (())switchDown:(id)sender withEvent:(id)event {
    classic::switch_down(env, this, sender, event);
}
- (())switchDrag:(id)sender withEvent:(id)event {
    classic::switch_drag(env, this, sender, event);
}
- (())switchUp:(id)sender withEvent:(id)event {
    classic::switch_up(env, this, sender, event);
}
- (())switchCancel:(id)sender {
    classic::switch_up(env, this, sender, nil);
}
- (())analogStickTiltControls:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).analog_stick_tilt_controls = Some(switch_state);
}
- (())network:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).network = Some(switch_state);
}
- (())gameCenterAuthenticated:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).game_center_authenticated = Some(switch_state);
}
- (())rotationFix:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).rotation_fix = Some(switch_state);
}
- (())moviePlayerFix:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fix_movie_player = Some(switch_state);
}
- (())skipMoviePlayer:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).skip_movie_player = Some(switch_state);
}
- (())fixText:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fix_text = Some(switch_state);
}
- (())preserveAspectRatio:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).preserve_aspect_ratio = Some(switch_state);
}
- (())showLockScreen:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).show_lock_screen = Some(switch_state);
}
- (())forceComposition:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).force_composition = Some(switch_state);
}
- (())glesNative:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).gles_native = Some(switch_state);
}
- (())noGles3:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).no_gles3 = Some(switch_state);
}
- (())legacyGlesBuffers:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).legacy_gles_buffers = Some(switch_state);
}
- (())stretchFix:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).stretch_fix = Some(switch_state);
}
- (())overlayModeFull {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_mode = Some(PerformanceOverlayMode::Full);
}
- (())overlayModeMinimal {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_mode = Some(PerformanceOverlayMode::Minimal);
}
- (())overlayModeTitleBar {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_mode = Some(PerformanceOverlayMode::TitleBar);
}
- (())overlayCornerTopLeft {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_corner = Some(PerformanceOverlayCorner::TopLeft);
}
- (())overlayCornerTopRight {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_corner = Some(PerformanceOverlayCorner::TopRight);
}
- (())overlayCornerBottomRight {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_corner = Some(PerformanceOverlayCorner::BottomRight);
}
- (())overlayCornerBottomLeft {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).overlay_corner = Some(PerformanceOverlayCorner::BottomLeft);
}
- (())fpsLimitDefault {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fps_limit_default = true;
}
- (())fpsLimit15 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fps_limit15 = true;
}
- (())fpsLimit30 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fps_limit30 = true;
}
- (())fpsLimit60 {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fps_limit60 = true;
}
- (())fpsLimitOff {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fps_limit_off = true;
}
- (())memoryLimit:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).memory_limit_tag = Some(tag as i32);
}
- (())memoryLimitToggle {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).memory_limit_toggle = true;
}
- (())memoryLimitScroll:(id)sender forEvent:(id)event {
    if let Some(position) = dropdown_scroll_position(env, sender, event) {
        env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).memory_limit_scroll_to = Some(position);
    }
}
- (())memoryLimitCustomKey:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).memory_limit_custom_key = Some(tag as i32);
}
- (())memoryLimitCustomConfirm {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).memory_limit_custom_confirm = true;
}
- (())memoryLimitCustomCancel {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).memory_limit_custom_cancel = true;
}
- (())date:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).date_tag = Some(tag as i32);
}
- (())dateToggle {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).date_toggle = true;
}
- (())dateCustomKey:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).date_custom_key = Some(tag as i32);
}
- (())dateCustomConfirm {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).date_custom_confirm = true;
}
- (())dateCustomCancel {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).date_custom_cancel = true;
}
- (())showFPS:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).show_fps = Some(switch_state);
    env.window_mut().set_show_fps_counter(switch_state);
}
- (())cheatEngine:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).cheat_engine = Some(switch_state);
}
- (())a8Money:(id)switch {
    let enabled: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).a8_money = Some(enabled);
}
- (())grannyInvincible:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).granny_invincible = Some(switch_state);
}
- (())fruitNinjaInvincible:(id)switch {
    let enabled: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fruit_ninja_invincible = Some(enabled);
}
- (())shadowFightInvincible:(id)switch {
    let enabled: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).shadow_fight_invincible = Some(enabled);
}
- (())quickMenu:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).quick_menu = Some(switch_state);
}
- (())bindButtons:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).bind_buttons = Some(switch_state);
}
- (())dladdr:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).dladdr = Some(switch_state);
}
- (())debugLog:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).debug_log = Some(switch_state);
}
- (())logFilter:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).log_filter_choice =
        crate::log::LogFilter::ALL.get(tag as usize).copied();
}
- (())logFilterToggle {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).log_filter_toggle = true;
}
- (())fullscreen:(id)switch {
    let switch_state: bool = msg![env; switch isSelected];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).fullscreen = Some(switch_state);
}
- (())deviceModel:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).device_model_tag = Some(tag as i32);
}
- (())deviceModelToggle {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).device_model_toggle = true;
}
- (())deviceModelScroll:(id)sender forEvent:(id)event {
    if let Some(position) = dropdown_scroll_position(env, sender, event) {
        env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).device_model_scroll_to = Some(position);
    }
}
- (())language:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).language_tag = Some(tag as i32);
}
- (())languageToggle {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).language_toggle = true;
}
- (())languageScroll:(id)sender forEvent:(id)event {
    if let Some(position) = dropdown_scroll_position(env, sender, event) {
        env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).language_scroll_to = Some(position);
    }
}
- (())uiLanguage:(id)sender {
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).ui_language =
        LanguagePreference::ALL.get(tag as usize).copied();
}
- (())uiLanguageToggle {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).ui_language_toggle = true;
}
- (())uiLanguageScroll:(id)sender forEvent:(id)event {
    if let Some(position) = dropdown_scroll_position(env, sender, event) {
        env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).ui_language_scroll_to = Some(position);
    }
}
- (())iconTouchDown:(id)sender // UIButton*
           forEvent:(id)event { // UIEvent*
    note_icon_touch(env, this, sender, event);
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(this);
    host.icon_touch_down = sender;
    host.icon_released = false;
}
- (())iconDragged:(id)sender // UIButton*
         forEvent:(id)event { // UIEvent*
    note_icon_touch(env, this, sender, event);
}
- (())iconReleased:(id)_sender { // UIButton*
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).icon_released = true;
}
- (())alertButton:(id)sender { // UIButton*
    let tag: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).alert_button = Some(tag as usize);
}
- (())folderClose {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).folder_close = true;
}
- (())iconTouchCancelled:(id)_sender { // UIButton*
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).icon_touch_cancelled = true;
}
- (())removeIcon:(id)sender {
    let index: NSInteger = msg![env; sender tag];
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).remove_icon = Some(index as usize);
}
- (())finishIconEditing {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).finish_icon_editing = true;
}
- (())deleteCancel {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).delete_cancel = true;
}
- (())deleteConfirm {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).delete_confirm = true;
}
- (())swipeLeft {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).swipe_left = true;
}
- (())swipeRight {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).swipe_right = true;
}
- (())lockSliderDown:(id)sender {
    let value: f32 = msg![env; sender value];
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(this);
    host.lock_slider_armed = (value - host.lock_slider_progress).abs() <= host.lock_thumb_range;
}
- (())lockSliderChanged:(id)sender {
    let value: f32 = msg![env; sender value];
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(this);
    if host.lock_slider_armed { host.lock_slider_progress = value; }
}
- (())lockSliderReleased {
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(this);
    host.lock_screen_unlocked = host.lock_slider_armed && host.lock_slider_progress >= 0.96;
    host.lock_slider_armed = false;
}
- (())lockSliderCancelled {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).lock_slider_armed = false;
}
- (())openRecentApp {
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(this).recent_app_tapped = true;
}

@end

};

fn show_app_picker_gui(
    mut options: Options,
    apps: Result<Vec<AppInfo>, AppListError>,
    show_lock_screen: bool,
) -> Result<(PathBuf, Vec<String>), String> {
    if std::env::consts::OS == "ios" && options.scale_hack.get() == 1 {
        options.scale_hack = NonZeroU32::new(3).unwrap();
    }

    let icon = {
        let bytes: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/res/icon.png"));
        let mut image = Image::from_bytes(bytes).unwrap();
        // Should match Bundle::load_icon(): the corner radius scales with the
        // icon's resolution.
        image.round_icon_corners(/* add_sheen: */ true);
        image
    };
    let environment = Environment::new_without_app(options, icon)?;
    Ok(environment.run_app_picker(move |env| app_picker_inner(env, apps, show_lock_screen)))
}

fn app_picker_inner(
    env: &mut Environment,
    mut apps: Result<Vec<AppInfo>, AppListError>,
    show_lock_screen: bool,
) -> (PathBuf, Vec<String>) {
    let angle_backend_available = crate::window::angle_backend_available();
    let mut picker_settings = PickerSettings::load(&env.options, angle_backend_available);
    let arabic_available = localization::prepare_arabic_fonts(env);
    let resolve_language = |preference: LanguagePreference| {
        let language = preference.resolve(localization::system_language());
        if language == Language::Arabic && !arabic_available {
            Language::English
        } else {
            language
        }
    };
    let mut ui_language = resolve_language(picker_settings.ui_language);
    crate::achievements::set_language(ui_language);
    let mut localized = LocalizedViews::default();
    let apps_dir = paths::user_data_base_path().join(paths::APPS_DIR);
    // Note that objects are generally not released in this code, because they
    // don't need to be: the entire Environment is thrown away at the end.

    // Bypassing UIApplicationMain!
    let ui_application: id = msg_class![env; UIApplication new];
    let delegate = env
        .objc
        .get_known_class("_touchHLE_AppPickerDelegate", &mut env.mem);
    let delegate = env.objc.alloc_object(
        delegate,
        Box::<AppPickerDelegateHostObject>::default(),
        &mut env.mem,
    );
    () = msg![env; ui_application setDelegate:delegate];

    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];

    let window: id = msg_class![env; UIWindow alloc];
    let window: id = msg![env; window initWithFrame:bounds];

    let app_frame: CGRect = msg![env; screen applicationFrame];

    // Wallpaper
    let mut found_wallpaper = false;
    let mut wallpaper_view: Option<id> = None;
    for candidate in paths::WALLPAPER_FILES {
        let candidate = paths::user_data_base_path().join(candidate);
        if !candidate.exists() {
            continue;
        }
        found_wallpaper = true;

        let image = match std::fs::read(&candidate) {
            Ok(image) => image,
            Err(e) => {
                log!("Warning: couldn't read {}: {}", candidate.display(), e);
                break;
            }
        };
        let image = match Image::from_bytes(&image) {
            Ok(image) => image,
            Err(e) => {
                log!("Warning: couldn't decode {}: {}", candidate.display(), e);
                break;
            }
        };

        let image = cg_image::from_image(env, image);
        let image: id = msg_class![env; UIImage imageWithCGImage:image];
        let wallpaper: id = msg_class![env; UIImageView alloc];
        let wallpaper: id = msg![env; wallpaper initWithImage:image];
        // The wallpaper also covers the status bar strip above the
        // application frame, like the old iOS home screen.
        let status_offset = app_frame.origin.y;
        () = msg![env; wallpaper setFrame:(CGRect {
            origin: CGPoint {
                x: 0.0,
                y: 0.0,
            },
            size: CGSize {
                width: app_frame.size.width,
                height: app_frame.size.height + status_offset,
            },
        })];
        () = msg![env; wallpaper setAlpha:(1.0 as CGFloat)];
        () = msg![env; window addSubview:wallpaper];
        wallpaper_view = Some(wallpaper);
        break;
    }
    if !found_wallpaper {
        let CGSize { width, height } = app_frame.size;
        log!(
            "No wallpaper found; filename can be one of: {}; ideal size is {}×{} pixels",
            paths::WALLPAPER_FILES.join(", "),
            width,
            height,
        );
    }

    // Old-iOS status bar, drawn in the strip above the application frame. It
    // sits above the wallpaper, while the (transparent) main view is added
    // after it: the home screen shows the bar through the main view, but the
    // opaque Settings screen covers it when open.
    let (status_bar, status_time_label, status_charge_view) = if app_frame.origin.y >= 12.0 {
        let (bar, time, charge) =
            make_status_bar(env, delegate, bounds.size.width, app_frame.origin.y);
        () = msg![env; window addSubview:bar];
        // The level is cached at window creation, so reading it here is safe
        // even on Android (no JNI on this coroutine stack).
        update_battery_indicator(env, charge, crate::window::cached_battery_status());
        (Some(bar), Some(time), Some(charge))
    } else {
        (None, None, None)
    };

    let main_view: id = msg_class![env; UIView alloc];
    let main_view: id = msg![env; main_view initWithFrame:app_frame];
    () = msg![env; window addSubview:main_view];
    if let Some(bar) = status_bar {
        () = msg![env; window bringSubviewToFront:bar];
    }

    // Old-iOS home screen paging: swipe left/right anywhere on the home screen.
    // The recognizers are attached to the main view, so touches that land on
    // icons or on the dock are seen too.
    let swipe_left_selector = env.objc.lookup_selector_or_register("swipeLeft", &mut env.mem);
    let swipe_right_selector = env.objc.lookup_selector_or_register("swipeRight", &mut env.mem);
    let swipe_left: id = msg_class![env; UISwipeGestureRecognizer alloc];
    let swipe_left: id = msg![env;
        swipe_left initWithTarget:delegate action:swipe_left_selector];
    () = msg![env; swipe_left setDirection:UISwipeGestureRecognizerDirectionLeft];
    () = msg![env; main_view addGestureRecognizer:swipe_left];
    let swipe_right: id = msg_class![env; UISwipeGestureRecognizer alloc];
    let swipe_right: id = msg![env;
        swipe_right initWithTarget:delegate action:swipe_right_selector];
    () = msg![env; swipe_right setDirection:UISwipeGestureRecognizerDirectionRight];
    () = msg![env; main_view addGestureRecognizer:swipe_right];

    // Resolve the last launched app for the dock shortcut. The record is a
    // path under the apps directory, and is ignored if that app was removed.
    let remembered_app_path = read_last_app_path();
    let recent_app = apps.as_mut().ok().and_then(|apps| {
        let app = apps.iter_mut().find(|app| {
            remembered_app_path
                .as_ref()
                .is_some_and(|path| path == &app.path)
        })?;
        let image = if let Some(icon) = app.icon.as_ref() {
            let cg_image = cg_image::from_image(env, icon.clone());
            msg_class![env; UIImage imageWithCGImage:cg_image]
        } else {
            make_icon_from_text(
                env,
                &app.display_name.chars().take(2).collect::<String>(),
                28.0,
                0.0,
                (0.35, 0.35, 0.35, 1.0),
            )
        };
        Some((app.path.clone(), app.display_name.clone(), image))
    });
    let mut apps_error_label = nil;
    let mut icon_grid_stuff = match &mut apps {
        Ok(ref mut apps) => {
            env.objc
                .borrow_mut::<AppPickerDelegateHostObject>(delegate)
                .picker_view = main_view;
            let mut icon_grid_stuff = make_icon_grid(
                env, delegate, main_view, app_frame, &mut localized, ui_language,
            );
            icon_grid_stuff.arrange(apps, &apps_dir);
            update_icon_grid(env, &mut icon_grid_stuff, apps, 0, 0);
            Some(icon_grid_stuff)
        }
        Err(e) => {
            let label_frame = CGRect {
                origin: CGPoint { x: 10.0, y: 10.0 },
                size: CGSize {
                    width: app_frame.size.width - 20.0,
                    height: app_picker_grid_bottom(app_frame.size.height) - 20.0,
                },
            };
            let label: id = msg_class![env; UILabel alloc];
            let label: id = msg![env; label initWithFrame:label_frame];
            let text = ns_string::from_rust_string(env, e.message(ui_language, &apps_dir));
            () = msg![env; label setText:text];
            release(env, text);
            () = msg![env; label setTextAlignment:UITextAlignmentCenter];
            () = msg![env; label setNumberOfLines:0]; // unlimited
            let text_color: id = msg_class![env; UIColor lightGrayColor];
            () = msg![env; label setTextColor:text_color];
            let bg_color: id = msg_class![env; UIColor clearColor];
            () = msg![env; label setBackgroundColor:bg_color];
            () = msg![env; main_view addSubview:label];
            apps_error_label = label;
            None
        }
    };

    // Old-iOS page dots, and the dock with the shortcuts that aren't apps.
    let mut page_dots = Vec::new();
    if let Some(ref grid) = icon_grid_stuff {
        page_dots = make_page_dots(env, main_view, app_frame.size, grid.pages.len());
        update_page_dots(env, &page_dots, 0);
    }
    let dock = make_dock(
        env,
        delegate,
        main_view,
        app_frame.size,
        recent_app.as_ref().map(|(_, name, image)| (name.as_str(), *image)),
        &mut localized,
    );
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    env.window_mut()
        .set_preserve_aspect_ratio(picker_settings.preserve_aspect_ratio);
    let quick_options_gles_native_switch_enabled = angle_backend_available;
    let show_fullscreen_row = !crate::window::Window::rotatable_fullscreen();
    let overlay_hidden_by_environment = crate::gles::perf_overlay::hidden_by_environment();
    let initial_quick_options_show_fps =
        picker_settings.show_fps && !overlay_hidden_by_environment;
    let mut settings = setup_settings(
        env,
        delegate,
        main_view,
        app_frame,
        &picker_settings,
        initial_quick_options_show_fps,
        quick_options_gles_native_switch_enabled,
        show_fullscreen_row,
        &mut localized,
        ui_language,
    );
    let mut quick_options_scale_hack = picker_settings.scale_hack;
    let mut quick_options_fullscreen = picker_settings.fullscreen;
    let mut quick_options_orientation = picker_settings.orientation;
    let mut quick_options_analog_stick_tilt_controls = picker_settings.analog_stick_tilt_controls;
    let mut quick_options_network = picker_settings.network;
    let mut quick_options_show_fps = initial_quick_options_show_fps;
    let mut quick_options_overlay_mode = picker_settings.overlay_mode;
    let mut quick_options_overlay_corner = picker_settings.overlay_corner;
    let mut quick_options_rotation_fix = picker_settings.rotation_fix;
    let mut quick_options_fix_movie_player = picker_settings.fix_movie_player;
    let mut quick_options_skip_movie_player = picker_settings.skip_movie_player;
    let mut quick_options_fix_text = picker_settings.fix_text;
    let mut quick_options_fps_limit = picker_settings.fps_limit;
    let mut quick_options_memory_limit_mb = picker_settings.memory_limit_mb;
    let mut quick_options_preserve_aspect_ratio = picker_settings.preserve_aspect_ratio;
    let mut quick_options_show_lock_screen = picker_settings.show_lock_screen;
    let mut quick_options_force_composition_override = Some(picker_settings.force_composition);
    let mut quick_options_cheat_engine = picker_settings.cheat_engine;
    let mut quick_options_quick_menu = picker_settings.quick_menu;
    let mut quick_options_bind_buttons = picker_settings.bind_buttons;
    let mut quick_options_dladdr = picker_settings.dladdr;
    let mut quick_options_gles_native = picker_settings.gles_native;
    let mut quick_options_no_gles3 = picker_settings.no_gles3;
    let mut quick_options_legacy_gles_buffers = picker_settings.legacy_gles_buffers;
    let mut quick_options_stretch_fix = picker_settings.stretch_fix;
    let mut device_state = DropdownState {
        selected: picker_settings.device_model_tag,
        ..Default::default()
    };
    let mut language_state = DropdownState {
        selected: picker_settings.language_tag,
        ..Default::default()
    };
    let mut memory_limit_state = DropdownState {
        selected: Some(memory_limit_tag(picker_settings.memory_limit_mb)),
        ..Default::default()
    };
    let mut date_state = DropdownState {
        selected: Some(date_tag(picker_settings.guest_date)),
        ..Default::default()
    };
    let mut log_filter_state = DropdownState {
        selected: Some(picker_settings.log_filter as i32),
        ..Default::default()
    };
    let mut ui_language_state = DropdownState {
        selected: Some(picker_settings.ui_language as i32),
        ..Default::default()
    };
    let mut last_saved_picker_settings = picker_settings.clone();

    update_scale_hack_buttons(env, &settings.scale_hack_buttons, quick_options_scale_hack);
    update_orientation_buttons(env, &settings.orientation_buttons, quick_options_orientation);
    update_fps_limit_buttons(env, &settings.fps_limit_buttons, quick_options_fps_limit);
    update_performance_overlay_buttons(
        env,
        &settings.overlay_mode_buttons,
        &settings.overlay_corner_buttons,
        quick_options_overlay_mode,
        quick_options_overlay_corner,
    );
    refresh_dropdown(
        env,
        &settings.device_dropdown,
        &device_model_label_for_tag(ui_language, device_state.selected),
        &device_state,
    );
    refresh_dropdown(
        env,
        &settings.language_dropdown,
        language_label_for_tag(ui_language, language_state.selected),
        &language_state,
    );
    refresh_dropdown(
        env,
        &settings.memory_limit_dropdown,
        &memory_limit_label(ui_language, quick_options_memory_limit_mb),
        &memory_limit_state,
    );
    refresh_ui_language_dropdown(
        env, &settings, ui_language, picker_settings.ui_language, &ui_language_state,
    );

    refresh_date(env, &settings, ui_language, picker_settings.guest_date, &date_state);
    refresh_log_filter_dropdown(env, &settings, ui_language, picker_settings.log_filter, &log_filter_state);

    // Built after the settings screen, so that it is drawn on top of it.
    let delete_dialog = make_delete_dialog(env, delegate, main_view, app_frame.size, &mut localized);
    // Same for the RAM limiter's "Custom…" keypad.
    let custom_limit_dialog =
        make_keypad_dialog(env, delegate, main_view, app_frame.size, &mut localized, &RAM_KEYPAD);
    let date_dialog =
        make_keypad_dialog(env, delegate, main_view, app_frame.size, &mut localized, &DATE_KEYPAD);
    let mut date_input = String::new();
    // What has been typed into the keypad so far, in decimal digits.
    let mut custom_limit_input = String::new();

    localized.update(env, ui_language);
    () = msg![env; window makeKeyAndVisible];

    let mut current_page: usize = 0;
    // Discard arrow presses made before the picker was shown.
    PENDING_ARROW_KEY.store(0, Ordering::Relaxed);
    PENDING_MOUSE_WHEEL.store(0, Ordering::Relaxed);
    // If the user taps the dock's "Add .ipa" shortcut, this records the .ipa
    // files that existed at that moment; once a new one shows up, the app list
    // is re-enumerated.
    let mut awaited_ipa: Option<IpaWatch> = None;
    // The app icon under a finger that may turn into a long press, and when
    // the finger went down.
    let mut press: Option<(id, Instant)> = None;
    // The icon of the last long press. The release that ends it is not a tap.
    let mut long_pressed_icon: Option<id> = None;
    // The icon under a finger, and where it went down.
    let mut icon_touch: Option<(id, CGPoint)> = None;
    let mut drag: Option<Drag> = None;
    // Resolve the actual path again at confirmation, even if an import refreshed the grid.
    let mut pending_delete: Option<PathBuf> = None;

    // The status bar clock and battery only need refreshing now and then.
    let mut status_time = status_bar_time_string();
    let mut status_time_updated_at = Instant::now();
    let mut status_battery_updated_at = Instant::now();

    let mut chrome_views: Vec<id> = Vec::with_capacity(2 + page_dots.len());
    if let Some(bar) = status_bar {
        chrome_views.push(bar);
    }
    chrome_views.push(dock);
    chrome_views.extend(page_dots.iter().copied());

    let main_run_loop: id = msg_class![env; NSRunLoop mainRunLoop];
    if show_lock_screen && picker_settings.show_lock_screen {
        run_lock_screen(
            env,
            main_run_loop,
            delegate,
            main_view,
            app_frame.size,
            icon_grid_stuff.as_ref(),
            status_bar,
            status_time_label,
            dock,
            &page_dots,
        );
        if let Some(ref grid) = icon_grid_stuff {
            play_home_screen_unlock_animation(
                env,
                main_run_loop,
                delegate,
                grid,
                app_frame.size,
                wallpaper_view,
                &chrome_views,
            );
            PENDING_ARROW_KEY.store(0, Ordering::Relaxed);
        }
    }
    let folder_context = FolderContext {
        run_loop: main_run_loop,
        delegate,
        main_view,
        screen_size: app_frame.size,
        apps_dir: &apps_dir,
    };
    // If an app is picked, this loop returns. If the user quits touchHLE, the
    // process exits.
    let app_path = loop {
        run_run_loop_single_iteration(env, main_run_loop);

        classic::advance_switches(env, delegate);

        if status_time_updated_at.elapsed() >= Duration::from_secs(10) {
            status_time_updated_at = Instant::now();
            let now = status_bar_time_string();
            if now != status_time {
                status_time = now;
                if let Some(label) = status_time_label {
                    let text = ns_string::from_rust_string(env, status_time.clone());
                    () = msg![env; label setText:text];
                    release(env, text);
                }
            }
        }

        // Keep the battery indicator in sync with the real battery level. The
        // refresh itself must happen on the SDL thread on Android (SDL's
        // battery query uses JNI), and the picker runs on a coroutine stack.
        if let Some(charge) = status_charge_view {
            if status_battery_updated_at.elapsed() >= Duration::from_secs(30) {
                status_battery_updated_at = Instant::now();
                if env.window.is_some() {
                    env.on_parent_stack_in_coroutine(|_, _| crate::window::refresh_battery_cache());
                }
                update_battery_indicator(env, charge, crate::window::cached_battery_status());
            }
        }

        // Left/right arrow keys switch pages, like a swipe does.
        let arrow = PENDING_ARROW_KEY.swap(0, Ordering::Relaxed);
        if arrow != 0 && drag.is_none() {
            if let Some(grid) = icon_grid_stuff.as_mut() {
                let settings_view = settings.main_view;
                let settings_open: bool = !msg![env; settings_view isHidden];
                let new_page = if arrow > 0 {
                    current_page + 1
                } else {
                    current_page.wrapping_sub(1)
                };
                if !settings_open && pending_delete.is_none() && new_page < grid.pages.len() {
                    slide_to_page(
                        env,
                        main_run_loop,
                        delegate,
                        grid,
                        apps.as_mut().unwrap(),
                        new_page,
                        arrow as CGFloat,
                    );
                    current_page = new_page;
                    update_page_dots(env, &page_dots, current_page);
                }
            }
        }

        // Swipes are recognized when the finger lifts, so they can end on an
        // icon without opening it.
        let (swipe_left, swipe_right) = {
            let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
            (
                std::mem::take(&mut host_obj.swipe_left),
                std::mem::take(&mut host_obj.swipe_right),
            )
        };
        if (swipe_left || swipe_right) && drag.is_none() {
            {
                let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
                host_obj.icon_tapped = nil;
                host_obj.icon_touch_down = nil;
                host_obj.icon_touch_cancelled = false;
                host_obj.add_ipa = false;
                host_obj.settings_show = false;
                host_obj.settings_hide = false;
            }
            press = None;
            long_pressed_icon = None;
            icon_touch = None;
            if let Some(grid) = icon_grid_stuff.as_mut() {
                let settings_view = settings.main_view;
                let settings_open: bool = !msg![env; settings_view isHidden];
                let new_page = if swipe_left {
                    current_page + 1
                } else {
                    current_page.saturating_sub(1)
                };
                if !settings_open && pending_delete.is_none() && new_page < grid.pages.len() {
                    if new_page != current_page {
                        slide_to_page(
                            env,
                            main_run_loop,
                            delegate,
                            grid,
                            apps.as_mut().unwrap(),
                            new_page,
                            if swipe_left { 1.0 } else { -1.0 },
                        );
                        current_page = new_page;
                        update_page_dots(env, &page_dots, current_page);
                    }
                }
            }
            continue;
        }

        let (touch_down_icon, touch_cancelled, released, finger, mut icon_tapped) = {
            let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
            (
                std::mem::take(&mut host_obj.icon_touch_down),
                std::mem::take(&mut host_obj.icon_touch_cancelled),
                std::mem::take(&mut host_obj.icon_released),
                host_obj.icon_touch_point,
                std::mem::take(&mut host_obj.icon_tapped),
            )
        };
        if touch_down_icon != nil {
            icon_touch = Some((touch_down_icon, finger));
            press = Some((touch_down_icon, Instant::now()));
            long_pressed_icon = None;
        }
        if touch_cancelled {
            press = None;
        }
        if let Some(grid) = icon_grid_stuff.as_mut() {
            if let Some((button, pressed_at)) = press {
                if pressed_at.elapsed() >= APP_LONG_PRESS_DURATION && grid.icon_map.contains_key(&button) {
                    press = None;
                    long_pressed_icon = Some(button);
                    grid.set_editing(env, true);
                }
            }
            let (done, remove) = {
                let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
                (std::mem::take(&mut host.finish_icon_editing), host.remove_icon.take())
            };
            if done && pending_delete.is_none() && drag.is_none() {
                grid.set_editing(env, false);
            }
            if grid.editing_since.is_some() && pending_delete.is_none() {
                grid.animate_editing(env);
                if let Some(app) = remove.and_then(|i| apps.as_ref().ok()?.get(i)) {
                    pending_delete = Some(app.path.clone());
                    grid.update_edit_done_visibility(env, true);
                    show_delete_dialog(
                        env,
                        main_run_loop,
                        delegate,
                        &delete_dialog,
                        &app.display_name,
                        ui_language,
                    );
                } else if let Ok(apps) = apps.as_mut() {
                    if let (None, Some((icon, from))) = (&drag, icon_touch) {
                        if let Some(&index) = grid.icon_map.get(&icon) {
                            drag = Drag::start(env, main_view, icon, index, (from, finger));
                        }
                    }
                    if let Some(dragged) = drag.as_mut() {
                        let page = current_page;
                        grid.drag_to(
                            env,
                            &folder_context,
                            apps,
                            &mut current_page,
                            dragged,
                            finger,
                        );
                        if released {
                            let dragged = drag.take().unwrap();
                            grid.drop_icon(env, &folder_context, apps, &mut current_page, dragged);
                            // That was not a tap.
                            icon_tapped = nil;
                        }
                        if page != current_page || page_dots.len() != grid.pages.len() {
                            rebuild_page_dots(
                                env,
                                main_view,
                                app_frame.size,
                                &mut page_dots,
                                grid.pages.len(),
                            );
                            update_page_dots(env, &page_dots, current_page);
                        }
                    }
                }
            }
        }
        if released {
            icon_touch = None;
        }
        if icon_tapped != nil {
            press = None;
            // The release that ends a long press is not a tap.
            if long_pressed_icon.take() == Some(icon_tapped) {
                continue;
            }
            let (Some(grid), Ok(apps)) = (icon_grid_stuff.as_mut(), apps.as_mut()) else {
                continue;
            };
            if let Some(folder) = grid.folder_for_icon(icon_tapped) {
                let result = run_folder(
                    env,
                    &folder_context,
                    grid,
                    apps,
                    folder,
                    &mut current_page,
                );
                rebuild_page_dots(
                    env,
                    main_view,
                    app_frame.size,
                    &mut page_dots,
                    grid.pages.len(),
                );
                update_page_dots(env, &page_dots, current_page);
                icon_touch = None;
                match result {
                    FolderResult::Closed => (),
                    FolderResult::Launch(app, icon_frame, icon_image) => {
                        let app_path = apps[app].path.clone();
                        remember_last_app_path(&app_path);
                        echo!("Picked: {}", app_path.display());
                        play_app_launch_animation(
                            env,
                            main_run_loop,
                            delegate,
                            main_view,
                            app_frame.size,
                            icon_frame,
                            icon_image,
                        );
                        break app_path;
                    }
                    FolderResult::Delete(app) => {
                        env.objc
                            .borrow_mut::<AppPickerDelegateHostObject>(delegate)
                            .remove_icon = Some(app);
                    }
                    FolderResult::Menu(app) => {
                        shortcut::offer_shortcut(env, &folder_context, &apps[app], ui_language);
                    }
                    FolderResult::Drag(dragged) => drag = Some(dragged),
                }
                continue;
            }
            if grid.editing_since.is_some() {
                if let Some(app) = grid.app_for_icon(icon_tapped) {
                    shortcut::offer_shortcut(env, &folder_context, &apps[app], ui_language);
                }
                continue;
            }
            match grid.app_for_icon(icon_tapped) {
                Some(app_idx) => {
                    let app_path = apps[app_idx].path.clone();
                    remember_last_app_path(&app_path);
                    echo!("Picked: {}", app_path.display());
                    // iOS-style launch: the icon travels to the middle of the
                    // screen while the screen fades to black.
                    let icon_image: id = msg![env; icon_tapped currentImage];
                    let icon_frame: CGRect = msg![env; icon_tapped frame];
                    play_app_launch_animation(
                        env,
                        main_run_loop,
                        delegate,
                        main_view,
                        app_frame.size,
                        icon_frame,
                        icon_image,
                    );
                    break app_path;
                }
                None => (), // Tapped on a black space
            }
            continue;
        }
        let status_accessory_tapped = {
            let host = env
                .objc
                .borrow_mut::<AppPickerDelegateHostObject>(delegate);
            std::mem::take(&mut host.status_accessory_tapped)
        };
        if status_accessory_tapped {
            press = None;
            long_pressed_icon = None;
            let downloaded = access_prompt::run_access_prompt(
                env,
                main_run_loop,
                delegate,
                main_view,
                app_frame,
            ) && archive_store::run_archive_store(
                env,
                main_run_loop,
                delegate,
                main_view,
                app_frame,
                &apps_dir,
            );
            // Both screens use nested event loops. Do not let their touches or
            // swipes leak back into the home screen.
            {
                let host = env
                    .objc
                    .borrow_mut::<AppPickerDelegateHostObject>(delegate);
                host.icon_tapped = nil;
                host.icon_touch_down = nil;
                host.icon_touch_cancelled = false;
                host.swipe_left = false;
                host.swipe_right = false;
                host.status_accessory_tapped = false;
            }
            PENDING_ARROW_KEY.store(0, Ordering::Relaxed);
            press = None;
            long_pressed_icon = None;
            if downloaded {
                awaited_ipa = None;
                if let Some(grid) = icon_grid_stuff.as_mut() {
                    let page_count = reload_app_grid(
                        env,
                        grid,
                        &mut apps,
                        &mut current_page,
                        &apps_dir,
                    );
                    rebuild_page_dots(
                        env,
                        main_view,
                        app_frame.size,
                        &mut page_dots,
                        page_count,
                    );
                    update_page_dots(env, &page_dots, current_page);
                }
            }
            continue;
        }

        let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        if std::mem::take(&mut host_obj.recent_app_tapped) {
            if let Some((path, _, _)) = recent_app.as_ref() {
                echo!("Picked last launched app: {}", path.display());
                break path.clone();
            }
        }
        if std::mem::take(&mut host_obj.add_ipa) {
            // Snapshot the .ipa files that exist right now, so that when the
            // system file picker finishes, we can detect the new file and
            // refresh the app grid.
            awaited_ipa = Some(IpaWatch {
                last_seen: list_top_level_ipa_files(&apps_dir),
                dirty: false,
                last_change: None,
            });
            // MainActivity (Android) opens the system file picker and copies
            // the picked file into the apps directory. On other platforms,
            // the apps directory is opened in the file manager instead.
            if let Err(e) = crate::window::launch_ipa_picker(env) {
                echo!("Couldn't open IPA picker: {}", e);
            }
        } else if std::mem::take(&mut host_obj.settings_show) {
            settings.select_page(env, 0, None);
            if let Some(bar) = status_bar { () = msg![env; bar setUserInteractionEnabled:false]; }
            show_settings_screen(env, main_run_loop, delegate, &settings);
        } else if std::mem::take(&mut host_obj.settings_hide) {
            if device_state.open {
                device_state.open = false;
                refresh_dropdown(
                    env,
                    &settings.device_dropdown,
                    &device_model_label_for_tag(ui_language, device_state.selected),
                    &device_state,
                );
            }
            if language_state.open {
                language_state.open = false;
                refresh_dropdown(
                    env,
                    &settings.language_dropdown,
                    language_label_for_tag(ui_language, language_state.selected),
                    &language_state,
                );
            }
            if date_state.open {
                date_state.open = false;
                refresh_date(env, &settings, ui_language, picker_settings.guest_date, &date_state);
            }
            if log_filter_state.open {
                log_filter_state.open = false;
                refresh_log_filter_dropdown(env, &settings, ui_language, picker_settings.log_filter, &log_filter_state);
            }
            if ui_language_state.open {
                ui_language_state.open = false;
                refresh_ui_language_dropdown(
                    env, &settings, ui_language, picker_settings.ui_language, &ui_language_state,
                );
            }
            if memory_limit_state.open {
                memory_limit_state.open = false;
                refresh_dropdown(
                    env,
                    &settings.memory_limit_dropdown,
                    &memory_limit_label(ui_language, quick_options_memory_limit_mb),
                    &memory_limit_state,
                );
            }
            hide_settings_screen(env, main_run_loop, delegate, &settings);
            if let Some(bar) = status_bar { () = msg![env; bar setUserInteractionEnabled:true]; }
        } else if let Some(page) = host_obj.settings_page.take() {
            if !msg![env; (settings.main_view) isHidden] {
                settings.select_page(env, page, Some((main_run_loop, delegate)));
            }
        } else if std::mem::take(&mut host_obj.software_update_show) {
            software_update::run_software_update(
                env,
                main_run_loop,
                delegate,
                main_view,
                app_frame,
                ui_language,
            );
        } else if std::mem::take(&mut host_obj.scale_hack_default) {
            quick_options_scale_hack = None;
            update_scale_hack_buttons(env, &settings.scale_hack_buttons, quick_options_scale_hack);
        } else if std::mem::take(&mut host_obj.scale_hack1) {
            quick_options_scale_hack = NonZeroU32::new(1);
            update_scale_hack_buttons(env, &settings.scale_hack_buttons, quick_options_scale_hack);
        } else if std::mem::take(&mut host_obj.scale_hack2) {
            quick_options_scale_hack = NonZeroU32::new(2);
            update_scale_hack_buttons(env, &settings.scale_hack_buttons, quick_options_scale_hack);
        } else if std::mem::take(&mut host_obj.scale_hack3) {
            quick_options_scale_hack = NonZeroU32::new(3);
            update_scale_hack_buttons(env, &settings.scale_hack_buttons, quick_options_scale_hack);
        } else if std::mem::take(&mut host_obj.scale_hack4) {
            quick_options_scale_hack = NonZeroU32::new(4);
            update_scale_hack_buttons(env, &settings.scale_hack_buttons, quick_options_scale_hack);
        } else if std::mem::take(&mut host_obj.orientation_default) {
            quick_options_orientation = None;
            update_orientation_buttons(
                env,
                &settings.orientation_buttons,
                quick_options_orientation,
            );
        } else if std::mem::take(&mut host_obj.orientation_landscape_left) {
            quick_options_orientation = Some(DeviceOrientation::LandscapeLeft);
            update_orientation_buttons(
                env,
                &settings.orientation_buttons,
                quick_options_orientation,
            );
        } else if std::mem::take(&mut host_obj.orientation_landscape_right) {
            quick_options_orientation = Some(DeviceOrientation::LandscapeRight);
            update_orientation_buttons(
                env,
                &settings.orientation_buttons,
                quick_options_orientation,
            );
        } else if std::mem::take(&mut host_obj.orientation_portrait_upside_down) {
            quick_options_orientation = Some(DeviceOrientation::PortraitUpsideDown);
            update_orientation_buttons(
                env,
                &settings.orientation_buttons,
                quick_options_orientation,
            );
        } else if std::mem::take(&mut host_obj.fps_limit_default) {
            quick_options_fps_limit = None;
            update_fps_limit_buttons(env, &settings.fps_limit_buttons, quick_options_fps_limit);
        } else if std::mem::take(&mut host_obj.fps_limit15) {
            quick_options_fps_limit = Some(FpsLimit::Fps15);
            update_fps_limit_buttons(env, &settings.fps_limit_buttons, quick_options_fps_limit);
        } else if std::mem::take(&mut host_obj.fps_limit30) {
            quick_options_fps_limit = Some(FpsLimit::Fps30);
            update_fps_limit_buttons(env, &settings.fps_limit_buttons, quick_options_fps_limit);
        } else if std::mem::take(&mut host_obj.fps_limit60) {
            quick_options_fps_limit = Some(FpsLimit::Fps60);
            update_fps_limit_buttons(env, &settings.fps_limit_buttons, quick_options_fps_limit);
        } else if std::mem::take(&mut host_obj.fps_limit_off) {
            quick_options_fps_limit = Some(FpsLimit::Off);
            update_fps_limit_buttons(env, &settings.fps_limit_buttons, quick_options_fps_limit);
        } else if let Some(tag) = host_obj.date_tag.take() {
            date_state.open = false;
            if tag == DATE_CUSTOM_TAG {
                date_input = picker_settings
                    .guest_date
                    .map(|date| date.to_string().replace('-', ""))
                    .unwrap_or_default();
                show_keypad_dialog(env, &date_dialog, &date_input_display(&date_input));
            } else {
                picker_settings.guest_date = None;
            }
            date_state.selected = Some(date_tag(picker_settings.guest_date));
            refresh_date(env, &settings, ui_language, picker_settings.guest_date, &date_state);
        } else if std::mem::take(&mut host_obj.date_toggle) {
            date_state.open = !date_state.open;
            refresh_date(env, &settings, ui_language, picker_settings.guest_date, &date_state);
        } else if let Some(key) = host_obj.date_custom_key.take() {
            if key == CUSTOM_LIMIT_BACKSPACE_KEY {
                let _ = date_input.pop();
            } else if (0..=9).contains(&key) && date_input.len() < DATE_DIGITS {
                date_input.push(char::from(b'0' + key as u8));
            }
            set_keypad_dialog_text(env, &date_dialog, &date_input_display(&date_input));
        } else if std::mem::take(&mut host_obj.date_custom_confirm) {
            // Anything but a complete, existing date leaves the keypad open.
            if let Some(date) = GuestDate::parse(&date_input) {
                picker_settings.guest_date = Some(date);
                date_state.selected = Some(DATE_CUSTOM_TAG);
                hide_keypad_dialog(env, &date_dialog);
                refresh_date(env, &settings, ui_language, picker_settings.guest_date, &date_state);
            }
        } else if std::mem::take(&mut host_obj.date_custom_cancel) {
            hide_keypad_dialog(env, &date_dialog);
        } else if let Some(tag) = std::mem::take(&mut host_obj.memory_limit_tag) {
            memory_limit_state.selected = Some(tag);
            memory_limit_state.open = false;
            if tag == MEMORY_LIMIT_CUSTOM_TAG {
                // The "Custom…" row opens a keypad instead of setting a size.
                // It starts from the current cap, so an existing custom value
                // is easy to adjust.
                custom_limit_input = quick_options_memory_limit_mb
                    .map(|mb| mb.to_string())
                    .unwrap_or_default();
                show_keypad_dialog(
                    env,
                    &custom_limit_dialog,
                    &custom_memory_limit_display(&custom_limit_input),
                );
            } else {
                quick_options_memory_limit_mb = memory_limit_choice(Some(tag));
                refresh_dropdown(
                    env,
                    &settings.memory_limit_dropdown,
                    &memory_limit_label(ui_language, quick_options_memory_limit_mb),
                    &memory_limit_state,
                );
            }
        } else if let Some(key) = std::mem::take(&mut host_obj.memory_limit_custom_key) {
            if key == CUSTOM_LIMIT_BACKSPACE_KEY {
                let _ = custom_limit_input.pop();
            } else if (0..=9).contains(&key)
                && custom_limit_input.len() < CUSTOM_LIMIT_MAX_DIGITS
                // A leading zero would make "010" out of "10".
                && !(custom_limit_input.is_empty() && key == 0)
            {
                custom_limit_input.push(char::from(b'0' + key as u8));
            }
            set_keypad_dialog_text(
                env,
                &custom_limit_dialog,
                &custom_memory_limit_display(&custom_limit_input),
            );
        } else if std::mem::take(&mut host_obj.memory_limit_custom_confirm) {
            if let Some(mb) = custom_memory_limit_mb(&custom_limit_input) {
                quick_options_memory_limit_mb = Some(mb);
                memory_limit_state.selected = Some(MEMORY_LIMIT_CUSTOM_TAG);
                hide_keypad_dialog(env, &custom_limit_dialog);
                refresh_dropdown(
                    env,
                    &settings.memory_limit_dropdown,
                    &memory_limit_label(ui_language, quick_options_memory_limit_mb),
                    &memory_limit_state,
                );
            }
            // An empty or zero size leaves the dialog open: there is nothing
            // to apply, and closing it would look like it had been applied.
        } else if std::mem::take(&mut host_obj.memory_limit_custom_cancel) {
            hide_keypad_dialog(env, &custom_limit_dialog);
            memory_limit_state.selected = Some(memory_limit_tag(quick_options_memory_limit_mb));
            refresh_dropdown(
                env,
                &settings.memory_limit_dropdown,
                &memory_limit_label(ui_language, quick_options_memory_limit_mb),
                &memory_limit_state,
            );
        } else if std::mem::take(&mut host_obj.memory_limit_toggle) {
            memory_limit_state.open = !memory_limit_state.open;
            refresh_dropdown(
                env,
                &settings.memory_limit_dropdown,
                &memory_limit_label(ui_language, quick_options_memory_limit_mb),
                &memory_limit_state,
            );
        } else if let Some(position) = std::mem::take(&mut host_obj.memory_limit_scroll_to) {
            memory_limit_state.scroll =
                dropdown_scroll_at(position, settings.memory_limit_dropdown.items.len());
            refresh_dropdown(
                env,
                &settings.memory_limit_dropdown,
                &memory_limit_label(ui_language, quick_options_memory_limit_mb),
                &memory_limit_state,
            );
        } else if let Some(tag) = std::mem::take(&mut host_obj.device_model_tag) {
            device_state.selected = Some(tag);
            device_state.open = false;
            refresh_dropdown(
                env,
                &settings.device_dropdown,
                &device_model_label_for_tag(ui_language, device_state.selected),
                &device_state,
            );
        } else if std::mem::take(&mut host_obj.device_model_toggle) {
            device_state.open = !device_state.open;
            refresh_dropdown(
                env,
                &settings.device_dropdown,
                &device_model_label_for_tag(ui_language, device_state.selected),
                &device_state,
            );
        } else if let Some(position) = std::mem::take(&mut host_obj.device_model_scroll_to) {
            device_state.scroll = dropdown_scroll_at(position, settings.device_dropdown.items.len());
            refresh_dropdown(
                env,
                &settings.device_dropdown,
                &device_model_label_for_tag(ui_language, device_state.selected),
                &device_state,
            );
        } else if let Some(tag) = std::mem::take(&mut host_obj.language_tag) {
            language_state.selected = Some(tag);
            language_state.open = false;
            refresh_dropdown(
                env,
                &settings.language_dropdown,
                language_label_for_tag(ui_language, language_state.selected),
                &language_state,
            );
        } else if std::mem::take(&mut host_obj.language_toggle) {
            language_state.open = !language_state.open;
            refresh_dropdown(
                env,
                &settings.language_dropdown,
                language_label_for_tag(ui_language, language_state.selected),
                &language_state,
            );
        } else if let Some(position) = std::mem::take(&mut host_obj.language_scroll_to) {
            language_state.scroll = dropdown_scroll_at(position, settings.language_dropdown.items.len());
            refresh_dropdown(
                env,
                &settings.language_dropdown,
                language_label_for_tag(ui_language, language_state.selected),
                &language_state,
            );
        } else if let Some(mode) = host_obj.log_filter_choice.take() {
            picker_settings.log_filter = mode;
            log_filter_state.selected = Some(mode as i32);
            log_filter_state.open = false;
            refresh_log_filter_dropdown(env, &settings, ui_language, mode, &log_filter_state);
        } else if std::mem::take(&mut host_obj.log_filter_toggle) {
            log_filter_state.open = !log_filter_state.open;
            refresh_log_filter_dropdown(env, &settings, ui_language, picker_settings.log_filter, &log_filter_state);
        } else if let Some(preference) = host_obj.ui_language.take() {
            picker_settings.ui_language = preference;
            ui_language_state.selected = Some(preference as i32);
            ui_language_state.open = false;
            refresh_ui_language_dropdown(env, &settings, ui_language, preference, &ui_language_state);
        } else if std::mem::take(&mut host_obj.ui_language_toggle) {
            ui_language_state.open = !ui_language_state.open;
            if ui_language_state.open {
                if let Some(dropdown) = &settings.ui_language_dropdown {
                    ui_language_state.scroll = (picker_settings.ui_language as isize)
                        .clamp(0, dropdown_max_scroll(dropdown.items.len()));
                }
            }
            refresh_ui_language_dropdown(
                env, &settings, ui_language, picker_settings.ui_language, &ui_language_state,
            );
        } else if let Some(position) = std::mem::take(&mut host_obj.ui_language_scroll_to) {
            if let Some(dropdown) = &settings.ui_language_dropdown {
                ui_language_state.scroll = dropdown_scroll_at(position, dropdown.items.len());
                refresh_ui_language_dropdown(
                    env, &settings, ui_language, picker_settings.ui_language, &ui_language_state,
                );
            }
        } else if host_obj.delete_cancel || host_obj.delete_confirm {
            let confirm = host_obj.delete_confirm && !host_obj.delete_cancel;
            host_obj.delete_cancel = false;
            host_obj.delete_confirm = false;
            if let Some(path) = pending_delete.take() {
                hide_delete_dialog(env, main_run_loop, delegate, &delete_dialog);
                if confirm {
                    let result = apps
                        .as_ref()
                        .ok()
                        .and_then(|list| {
                            list.iter()
                                .find(|app| app.path == path)
                                .map(|app| delete_app(app, list))
                        })
                        .unwrap_or_else(|| Err("the app is no longer in the list".to_string()));
                    match result {
                        Ok(()) => {
                            if let Some(grid) = icon_grid_stuff.as_mut() {
                                let page_count = reload_app_grid(
                                    env,
                                    grid,
                                    &mut apps,
                                    &mut current_page,
                                    &apps_dir,
                                );
                                if apps.as_ref().is_ok_and(|list| list.is_empty()) {
                                    grid.set_editing(env, false);
                                }
                                rebuild_page_dots(
                                    env,
                                    main_view,
                                    app_frame.size,
                                    &mut page_dots,
                                    page_count,
                                );
                                update_page_dots(env, &page_dots, current_page);
                            }
                        }
                        Err(e) => echo!("Couldn't delete app: {}", e),
                    }
                }
                if let Some(grid) = icon_grid_stuff.as_ref() {
                    grid.update_edit_done_visibility(env, false);
                }
            }
        } else if let Some(enabled) = std::mem::take(&mut host_obj.analog_stick_tilt_controls) {
            quick_options_analog_stick_tilt_controls = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.network) {
            quick_options_network = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.game_center_authenticated) {
            picker_settings.game_center_authenticated = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.quick_menu) {
            quick_options_quick_menu = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.bind_buttons) {
            quick_options_bind_buttons = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.dladdr) {
            quick_options_dladdr = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.debug_log) {
            picker_settings.debug_log = Some(enabled);
        } else if let Some(enabled) = std::mem::take(&mut host_obj.cheat_engine) {
            quick_options_cheat_engine = enabled;
        } else if let Some(enabled) = std::mem::take(&mut host_obj.granny_invincible) {
            picker_settings.granny_invincible = Some(enabled);
        } else if let Some(enabled) = std::mem::take(&mut host_obj.fruit_ninja_invincible) {
            picker_settings.fruit_ninja_invincible = Some(enabled);
        } else if let Some(enabled) = std::mem::take(&mut host_obj.shadow_fight_invincible) {
            picker_settings.shadow_fight_invincible = Some(enabled);
        } else if let Some(enabled) = std::mem::take(&mut host_obj.a8_money) {
            picker_settings.a8_money = Some(enabled);
        } else if let Some(enabled) = std::mem::take(&mut host_obj.show_fps) {
            quick_options_show_fps = enabled;
            picker_settings.show_fps = enabled;
        } else if let Some(mode) = std::mem::take(&mut host_obj.overlay_mode) {
            quick_options_overlay_mode = mode;
            update_performance_overlay_buttons(
                env,
                &settings.overlay_mode_buttons,
                &settings.overlay_corner_buttons,
                quick_options_overlay_mode,
                quick_options_overlay_corner,
            );
            env.window_mut().set_performance_overlay_settings(
                quick_options_show_fps,
                quick_options_overlay_mode,
                quick_options_overlay_corner,
            );
        } else if let Some(corner) = std::mem::take(&mut host_obj.overlay_corner) {
            quick_options_overlay_corner = corner;
            update_performance_overlay_buttons(
                env,
                &settings.overlay_mode_buttons,
                &settings.overlay_corner_buttons,
                quick_options_overlay_mode,
                quick_options_overlay_corner,
            );
            env.window_mut().set_performance_overlay_settings(
                quick_options_show_fps,
                quick_options_overlay_mode,
                quick_options_overlay_corner,
            );
        } else if let Some(rotation_fix) = std::mem::take(&mut host_obj.rotation_fix) {
            quick_options_rotation_fix = Some(rotation_fix);
        } else if let Some(fix_movie_player) = std::mem::take(&mut host_obj.fix_movie_player) {
            quick_options_fix_movie_player = Some(fix_movie_player);
        } else if let Some(skip_movie_player) = std::mem::take(&mut host_obj.skip_movie_player) {
            quick_options_skip_movie_player = Some(skip_movie_player);
        } else if let Some(fix_text) = std::mem::take(&mut host_obj.fix_text) {
            quick_options_fix_text = Some(fix_text);
        } else if let Some(preserve_aspect_ratio) =
            std::mem::take(&mut host_obj.preserve_aspect_ratio)
        {
            quick_options_preserve_aspect_ratio = preserve_aspect_ratio;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            env.window_mut()
                .set_preserve_aspect_ratio(preserve_aspect_ratio);
        } else if let Some(enabled) = std::mem::take(&mut host_obj.show_lock_screen) {
            quick_options_show_lock_screen = enabled;
        } else if let Some(force_composition) = std::mem::take(&mut host_obj.force_composition) {
            quick_options_force_composition_override = Some(force_composition);
        } else if let Some(gles_native) = std::mem::take(&mut host_obj.gles_native) {
            quick_options_gles_native = gles_native || !crate::window::angle_backend_available();
        } else if let Some(no_gles3) = std::mem::take(&mut host_obj.no_gles3) {
            quick_options_no_gles3 = Some(no_gles3);
        } else if let Some(legacy_gles_buffers) =
            std::mem::take(&mut host_obj.legacy_gles_buffers)
        {
            quick_options_legacy_gles_buffers = Some(legacy_gles_buffers);
        } else if let Some(stretch_fix) = std::mem::take(&mut host_obj.stretch_fix) {
            quick_options_stretch_fix = Some(stretch_fix);
        } else if let Some(fullscreen) = std::mem::take(&mut host_obj.fullscreen) {
            quick_options_fullscreen = fullscreen;
        }

        let wheel = PENDING_MOUSE_WHEEL.swap(0, Ordering::Relaxed);
        if wheel != 0 && ui_language_state.open {
            if let Some(dropdown) = &settings.ui_language_dropdown {
                ui_language_state.scroll = (ui_language_state.scroll - wheel as isize)
                    .clamp(0, dropdown_max_scroll(dropdown.items.len()));
                refresh_ui_language_dropdown(
                    env, &settings, ui_language, picker_settings.ui_language, &ui_language_state,
                );
            }
        } else if wheel != 0 {
            let language_open = language_state.open;
            let memory_limit_open = memory_limit_state.open;
            let dropdown = if language_open {
                Some((&mut language_state, &settings.language_dropdown))
            } else if device_state.open {
                Some((&mut device_state, &settings.device_dropdown))
            } else if memory_limit_open {
                Some((&mut memory_limit_state, &settings.memory_limit_dropdown))
            } else {
                None
            };
            if let Some((state, dropdown)) = dropdown {
                state.scroll = (state.scroll - wheel as isize)
                    .clamp(0, dropdown_max_scroll(dropdown.items.len()));
                let label = if language_open {
                    language_label_for_tag(ui_language, state.selected).to_owned()
                } else if memory_limit_open {
                    memory_limit_label(ui_language, memory_limit_choice(state.selected))
                } else {
                    device_model_label_for_tag(ui_language, state.selected)
                };
                refresh_dropdown(env, dropdown, &label, state);
            } else if !msg![env; (settings.main_view) isHidden] {
                let scroll = settings.scroll_view;
                let offset: CGPoint = msg![env; scroll contentOffset];
                let bounds: CGRect = msg![env; scroll bounds];
                let content_size: CGSize = msg![env; scroll contentSize];
                let max_y = (content_size.height - bounds.size.height).max(0.0);
                let new_y = (offset.y - wheel as CGFloat * 40.0).clamp(0.0, max_y);
                if new_y != offset.y {
                    () = msg![env; scroll setContentOffset:(CGPoint { x: offset.x, y: new_y })];
                }
            }
        }

        picker_settings.scale_hack = quick_options_scale_hack;
        picker_settings.orientation = quick_options_orientation;
        picker_settings.fullscreen = quick_options_fullscreen;
        picker_settings.preserve_aspect_ratio = quick_options_preserve_aspect_ratio;
        picker_settings.show_lock_screen = quick_options_show_lock_screen;
        picker_settings.gles_native = quick_options_gles_native;
        picker_settings.force_composition =
            quick_options_force_composition_override.unwrap_or(env.options.force_composition);
        picker_settings.overlay_mode = quick_options_overlay_mode;
        picker_settings.overlay_corner = quick_options_overlay_corner;
        picker_settings.rotation_fix = quick_options_rotation_fix;
        picker_settings.fix_movie_player = quick_options_fix_movie_player;
        picker_settings.skip_movie_player = quick_options_skip_movie_player;
        picker_settings.fix_text = quick_options_fix_text;
        picker_settings.no_gles3 = quick_options_no_gles3;
        picker_settings.legacy_gles_buffers = quick_options_legacy_gles_buffers;
        picker_settings.stretch_fix = quick_options_stretch_fix;
        picker_settings.fps_limit = quick_options_fps_limit;
        picker_settings.memory_limit_mb = quick_options_memory_limit_mb;
        picker_settings.cheat_engine = quick_options_cheat_engine;
        picker_settings.quick_menu = quick_options_quick_menu;
        picker_settings.bind_buttons = quick_options_bind_buttons;
        picker_settings.dladdr = quick_options_dladdr;
        picker_settings.network = quick_options_network;
        picker_settings.analog_stick_tilt_controls = quick_options_analog_stick_tilt_controls;
        picker_settings.device_model_tag = device_state.selected;
        picker_settings.language_tag = language_state.selected;
        if picker_settings != last_saved_picker_settings {
            picker_settings.save();
            last_saved_picker_settings = picker_settings.clone();
        }

        let language = resolve_language(picker_settings.ui_language);
        if language != ui_language {
            ui_language = language;
            crate::achievements::set_language(language);
            localized.update(env, language);
            if let (Some(grid), Ok(apps)) = (&mut icon_grid_stuff, &apps) {
                grid.set_language(env, language, apps);
            }
            if let Err(error) = &apps {
                let text = ns_string::from_rust_string(env, error.message(language, &apps_dir));
                () = msg![env; apps_error_label setText:text];
                release(env, text);
            }
            update_dropdown_titles(env, &settings.device_dropdown, device_model_dropdown_spec(language));
            update_dropdown_titles(env, &settings.language_dropdown, language_dropdown_spec(language));
            update_dropdown_titles(env, &settings.memory_limit_dropdown, memory_limit_dropdown_spec(language));
            refresh_dropdown(
                env, &settings.device_dropdown,
                &device_model_label_for_tag(language, device_state.selected),
                &device_state,
            );
            refresh_dropdown(
                env, &settings.language_dropdown,
                language_label_for_tag(language, language_state.selected),
                &language_state,
            );
            refresh_dropdown(
                env, &settings.memory_limit_dropdown,
                &memory_limit_label(language, quick_options_memory_limit_mb),
                &memory_limit_state,
            );
            update_dropdown_titles(env, &settings.date_dropdown, date_dropdown_spec(language));
            refresh_date(env, &settings, language, picker_settings.guest_date, &date_state);
            update_dropdown_titles(env, &settings.log_filter_dropdown, log_filter_dropdown_spec(language));
            refresh_log_filter_dropdown(env, &settings, language, picker_settings.log_filter, &log_filter_state);
            if let Some(dropdown) = &settings.ui_language_dropdown {
                update_dropdown_titles(env, dropdown, ui_language_dropdown_spec(language));
            }
            refresh_ui_language_dropdown(
                env, &settings, language, picker_settings.ui_language, &ui_language_state,
            );
        }

        // Detect .ipa files copied in by the "+" tile flow and refresh the
        // grid once the new file has finished copying (its size stops
        // changing and has stayed stable for a moment).
        if let Some(watch) = &mut awaited_ipa {
            let new_listing = list_top_level_ipa_files(&apps_dir);
            if new_listing != watch.last_seen {
                watch.last_seen = new_listing;
                watch.dirty = true;
                watch.last_change = Some(Instant::now());
            } else if watch.dirty
                && watch
                    .last_change
                    .is_some_and(|t| t.elapsed() >= IPA_COPY_SETTLE_TIME)
            {
                watch.dirty = false;
                if let Some(grid) = icon_grid_stuff.as_mut() {
                    let page_count =
                        reload_app_grid(env, grid, &mut apps, &mut current_page, &apps_dir);
                    rebuild_page_dots(
                        env,
                        main_view,
                        app_frame.size,
                        &mut page_dots,
                        page_count,
                    );
                    update_page_dots(env, &page_dots, current_page);
                }
            }
        }
    };

    env.window_mut().set_performance_overlay_settings(
        quick_options_show_fps,
        quick_options_overlay_mode,
        quick_options_overlay_corner,
    );
    picker_settings.start_logging();

    // Return the environment so some parts of it can be salvaged.
    (app_path, picker_settings.option_args())
}

/// Old-iOS home screen layout: a fixed 4×4 icon grid above a row of page dots,
/// and a translucent dock along the bottom edge.
const APP_PICKER_ICON_COLS: usize = 4;
const APP_PICKER_ICON_ROWS: usize = 4;
const APP_PICKER_GRID_TOP: CGFloat = 6.0;
const APP_PICKER_SIDE_MARGIN: CGFloat = 10.0;
const APP_PICKER_ICON_MAX_SIZE: CGFloat = 60.0;
const APP_PICKER_ICON_MIN_SIZE: CGFloat = 24.0;
const APP_PICKER_ICON_GAP_X_MIN: CGFloat = 10.0;
const APP_PICKER_ICON_GAP_X_MAX: CGFloat = 20.0;
const APP_PICKER_LABEL_HEIGHT: CGFloat = 14.0;
const APP_PICKER_LABEL_TOP_GAP: CGFloat = 2.0;
const APP_PICKER_ROW_GAP_MIN: CGFloat = 2.0;
const APP_PICKER_CONTROLS_ROW_HEIGHT: CGFloat = 36.0;
/// Total height of the dock area, from the top of the dock icons to the
/// bottom of the screen. On iOS 6 the dock icons sit on the glass shelf:
/// their tops are 79pt from the bottom of the screen (57pt icon plus
/// 22pt below the icon), and the shelf itself is only the bottom 44pt
/// of that area (see `DOCK_GLASS_HEIGHT`).
const APP_PICKER_DOCK_HEIGHT: CGFloat = 79.0;
const APP_PICKER_EDIT_DONE_HEIGHT: CGFloat = 28.0;

const PAGE_DOT_SIZE: CGFloat = 7.0;
const PAGE_DOT_GAP: CGFloat = 9.0;

/// Side length of the bitmap used for app and dock icons. The on-screen size
/// is chosen separately by [app_picker_layout] so that the grid always fits.
const ICON_SIZE: CGSize = CGSize {
    width: 72.0,
    height: 72.0,
};

/// Top edge of a page dot in the row above the dock.
fn app_picker_dots_top(app_height: CGFloat) -> CGFloat {
    app_picker_grid_bottom(app_height) + (APP_PICKER_CONTROLS_ROW_HEIGHT - PAGE_DOT_SIZE) / 2.0
}

fn app_picker_edit_done_frame(screen_size: CGSize) -> CGRect {
    let width = 48.0;
    let right_margin = 5.0;
    let top = app_picker_grid_bottom(screen_size.height)
        + (APP_PICKER_CONTROLS_ROW_HEIGHT - APP_PICKER_EDIT_DONE_HEIGHT) / 2.0;
    rect(
        screen_size.width - right_margin - width,
        top,
        width,
        APP_PICKER_EDIT_DONE_HEIGHT,
    )
}

/// The page dots and the edit-mode Done button sit below the icon grid.
fn app_picker_grid_bottom(app_height: CGFloat) -> CGFloat {
    app_height - APP_PICKER_DOCK_HEIGHT - APP_PICKER_CONTROLS_ROW_HEIGHT
}

/// Geometry of the 4×4 icon grid.
#[derive(Clone, Copy, Debug)]
struct AppPickerLayout {
    /// Side length of one (square) icon cell.
    icon_size: CGFloat,
    /// Horizontal distance between icon cells.
    icon_gap_x: CGFloat,
    /// Vertical distance between icon rows.
    icon_gap_y: CGFloat,
    /// Top-left corner of the first icon cell.
    grid_origin: CGPoint,
    /// Size of an icon label, also used to space the rows.
    label_size: CGSize,
}

fn app_picker_layout(screen_width: CGFloat, screen_height: CGFloat) -> AppPickerLayout {
    let cols = APP_PICKER_ICON_COLS as CGFloat;
    let rows = APP_PICKER_ICON_ROWS as CGFloat;
    let inner_width = (screen_width - APP_PICKER_SIDE_MARGIN * 2.0).max(1.0);
    let row_chrome = APP_PICKER_LABEL_TOP_GAP + APP_PICKER_LABEL_HEIGHT;
    let available_height = (app_picker_grid_bottom(screen_height) - APP_PICKER_GRID_TOP).max(1.0);

    // The icons must fit both across (four columns) and down (four rows plus
    // labels). Small screens get smaller icons rather than fewer cells.
    let icon_by_width = (inner_width - APP_PICKER_ICON_GAP_X_MIN * (cols - 1.0)) / cols;
    let icon_by_height =
        (available_height - rows * row_chrome - APP_PICKER_ROW_GAP_MIN * (rows - 1.0)) / rows;
    let icon_size = icon_by_width
        .min(icon_by_height)
        .clamp(APP_PICKER_ICON_MIN_SIZE, APP_PICKER_ICON_MAX_SIZE)
        .floor();
    let icon_gap_x = ((inner_width - icon_size * cols) / (cols - 1.0))
        .clamp(0.0, APP_PICKER_ICON_GAP_X_MAX);
    let grid_width = icon_size * cols + icon_gap_x * (cols - 1.0);
    let cell_height = icon_size + row_chrome;
    let icon_gap_y = ((available_height - rows * cell_height) / (rows - 1.0))
        .max(APP_PICKER_ROW_GAP_MIN);

    AppPickerLayout {
        icon_size,
        icon_gap_x,
        icon_gap_y,
        grid_origin: CGPoint {
            x: (screen_width - grid_width) / 2.0,
            y: APP_PICKER_GRID_TOP,
        },
        label_size: CGSize {
            width: icon_size + icon_gap_x,
            height: APP_PICKER_LABEL_HEIGHT,
        },
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn classic_phone_picker_has_four_by_four_grid() {
        // A visible status bar leaves `UIScreen.applicationFrame` at 320x460.
        let layout = app_picker_layout(320.0, 460.0);
        assert_eq!(APP_PICKER_ICON_COLS, 4);
        assert_eq!(APP_PICKER_ICON_ROWS, 4);
        assert_eq!(layout.icon_size, 60.0);

        let last_row_bottom = layout.grid_origin.y
            + 4.0 * layout.icon_size
            + 3.0 * layout.icon_gap_y
            + 4.0 * (APP_PICKER_LABEL_TOP_GAP + APP_PICKER_LABEL_HEIGHT);
        assert!(last_row_bottom <= app_picker_grid_bottom(460.0) + 0.5);
    }

    #[test]
    fn edit_done_fits_between_the_icon_grid_and_dock() {
        for height in [460.0, 548.0] {
            let frame = app_picker_edit_done_frame(CGSize {
                width: 320.0,
                height,
            });
            assert!(frame.origin.y > app_picker_grid_bottom(height));
            assert!(frame.origin.y + frame.size.height < height - APP_PICKER_DOCK_HEIGHT);
        }
    }

    #[test]
    fn pages_hold_one_gridful_of_apps() {
        assert_eq!(compute_pages(16, 0), vec![0..0]);
        assert_eq!(compute_pages(16, 16), vec![0..16]);
        assert_eq!(compute_pages(16, 17), vec![0..16, 16..17]);
    }

    #[test]
    fn dock_matches_ios6_springboard_geometry() {
        // Measured on the iOS 6 reference screenshot (320pt wide screen):
        // 57pt icons starting 16pt from the edge, the glass shelf's top
        // edge 44pt from the bottom cutting across the icons 22pt above
        // their bottoms, and the labels 16pt from the bottom.
        assert_eq!(DOCK_ICON_SIZE, 57.0);
        assert_eq!(DOCK_SIDE_MARGIN, 16.0);
        assert_eq!(DOCK_ICON_GAP, 20.0);
        assert_eq!(DOCK_GLASS_HEIGHT, 44.0);
        assert_eq!(APP_PICKER_DOCK_HEIGHT, 79.0);

        // The shelf is a fixed 320pt wide: 16 + 57 + 20 + 57 + 20 + 57
        // + 20 + 57 + 16. On a wider screen it stays 320pt wide and
        // centred instead of stretching to fill the screen.
        let shelf_width = DOCK_SIDE_MARGIN * 2.0
            + DOCK_ICON_SIZE * 4.0
            + DOCK_ICON_GAP * 3.0;
        assert_eq!(shelf_width, 320.0);
        let shelf_x = ((568.0 - shelf_width) / 2.0).max(0.0);
        assert_eq!(shelf_x, 124.0);

        // The icons sit on the shelf: their tops are the top of the dock
        // area, 22pt of each icon is inside the shelf and the rest
        // protrudes above it.
        assert_eq!(DOCK_ICON_TOP, 0.0);
        let icon_bottom_from_dock_top = DOCK_ICON_TOP + DOCK_ICON_SIZE;
        let glass_top_from_dock_top = APP_PICKER_DOCK_HEIGHT - DOCK_GLASS_HEIGHT;
        assert_eq!(icon_bottom_from_dock_top - glass_top_from_dock_top, 22.0);
        assert_eq!(glass_top_from_dock_top - DOCK_ICON_TOP, 35.0);

        // Icon bottom, label and the bottom margin stack up to the dock
        // height, with the label 16pt from the bottom of the screen.
        let label_top = icon_bottom_from_dock_top + DOCK_LABEL_GAP;
        assert_eq!(APP_PICKER_DOCK_HEIGHT - label_top, 16.0);
        assert_eq!(
            APP_PICKER_DOCK_HEIGHT - (label_top + DOCK_LABEL_HEIGHT),
            4.0
        );

        // The reflection fills the 22pt of shelf below the icon down to
        // the bottom of the dock.
        let reflection_height = DOCK_ICON_SIZE * DOCK_REFLECTION_FRACTION as CGFloat;
        assert!((reflection_height - 22.0).abs() < 0.5);
        let reflection_bottom_from_bottom =
            APP_PICKER_DOCK_HEIGHT - (icon_bottom_from_dock_top + reflection_height);
        assert!(reflection_bottom_from_bottom.abs() < 0.5);
    }

    #[test]
    fn dock_labels_stay_on_screen_and_do_not_overlap() {
        // On a 320pt wide screen the four dock icons are 57pt with a
        // 20pt gap, starting 16pt from the edge.
        let width = 320.0;
        let count = 4.0;
        let gap = DOCK_ICON_GAP;
        assert_eq!(gap, 20.0);
        let step = DOCK_ICON_SIZE + gap;
        // `make_dock` centres the row, which lands on the side margin
        // when the gap is derived from it.
        let row_width = DOCK_ICON_SIZE * count + gap * (count - 1.0);
        let shelf_width = row_width + DOCK_SIDE_MARGIN * 2.0;
        assert_eq!(shelf_width, 320.0);
        let shelf_x = ((width - shelf_width) / 2.0).max(0.0);
        assert_eq!(shelf_x, 0.0);
        let first_x = shelf_x + DOCK_SIDE_MARGIN;
        assert_eq!(first_x, DOCK_SIDE_MARGIN);

        // Each label is only a little wider than its icon, so the
        // rightmost label (the recent app's, with the longest name)
        // stays on screen and neighbouring labels do not overlap.
        let label_width = DOCK_ICON_SIZE + DOCK_LABEL_SIDE_EXTRA * 2.0;
        assert_eq!(label_width, 77.0);
        assert!(label_width <= step);
        let last_icon_x = first_x + step * 3.0;
        let last_label_left = last_icon_x - DOCK_LABEL_SIDE_EXTRA;
        let last_label_right = last_label_left + label_width;
        assert!(last_label_left >= 0.0);
        assert!(last_label_right <= width);
        let first_label_left = first_x - DOCK_LABEL_SIDE_EXTRA;
        assert!(first_label_left >= 0.0);
    }
}

/// One full set of icon-grid cells on its own container view. Two of these
/// exist so that one page can slide out while the next slides in.
struct PageContainer {
    view: id,
    /// (icon button, name label) pairs.
    cells: Vec<(id, id)>,
}

struct IconGridStuff {
    containers: Vec<PageContainer>,
    /// Index into `containers` of the container currently on screen.
    visible: usize,
    /// Width of the picker screen, used by the page slide animation.
    screen_width: CGFloat,
    placeholder_icon: Option<id>,
    arrangement: Arrangement,
    /// What is on the home screen, in the order of `arrangement`.
    items: Vec<GridItem>,
    /// The items on each page
    pages: Vec<std::ops::Range<usize>>,
    /// Icons of folders, by the paths of the apps in them.
    folder_images: HashMap<Vec<PathBuf>, id>,
    /// The item that a finger drags. It is hidden in the grid.
    dragged: Option<usize>,
    /// The item that the dragged one would make a folder with.
    folder_target: Option<usize>,
    /// Maps an on-screen icon cell's button to the item it shows.
    icon_map: HashMap<id, usize>,
    badges: HashMap<id, id>,
    edit_done: id,
    editing_since: Option<Instant>,
    jiggle_frame: u64,
    language: Language,
}

fn make_icon_grid(
    env: &mut Environment,
    delegate: id,
    main_view: id,
    app_frame: CGRect,
    localized: &mut LocalizedViews,
    language: Language,
) -> IconGridStuff {
    let layout = app_picker_layout(app_frame.size.width, app_frame.size.height);
    let num_cols = APP_PICKER_ICON_COLS;
    let num_rows = APP_PICKER_ICON_ROWS;
    let cell_step_x = layout.icon_size + layout.icon_gap_x;
    let cell_step_y =
        layout.icon_size + APP_PICKER_LABEL_TOP_GAP + layout.label_size.height + layout.icon_gap_y;

    let mut badges = HashMap::new();
    let mut containers = Vec::new();
    for container_idx in 0..2 {
        // The container is a full-screen view, so moving it slides all its cells.
        let clear: id = msg_class![env; UIColor clearColor];
        let container = new_view(
            env,
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: app_frame.size,
            },
            clear,
        );
        if container_idx != 0 {
            () = msg![env; container setHidden:true];
        }
        () = msg![env; main_view addSubview:container];

        let mut cells = Vec::new();
        for i in 0..(num_cols * num_rows) {
            let col = i % num_cols;
            let row = i / num_cols;

            let origin = CGPoint {
                x: layout.grid_origin.x + (col as CGFloat) * cell_step_x,
                y: layout.grid_origin.y + (row as CGFloat) * cell_step_y,
            };
            let (icon_button, label, badge) =
                make_icon_cell(env, delegate, container, &layout, origin);
            badges.insert(icon_button, badge);
            cells.push((icon_button, label));
        }
        containers.push(PageContainer {
            view: container,
            cells,
        });
    }

    let edit_done = make_alert_button(
        env,
        delegate,
        app_picker_edit_done_frame(app_frame.size),
        "",
        classic::Finish::BarButton,
        true,
        "finishIconEditing",
    );
    let label: id = msg![env; edit_done titleLabel];
    let font: id = msg_class![env; UIFont boldSystemFontOfSize:12.0f32];
    () = msg![env; label setFont:font];
    localized.button(edit_done, Text::Done);
    () = msg![env; edit_done setHidden:true];
    () = msg![env; main_view addSubview:edit_done];
    IconGridStuff {
        badges,
        edit_done,
        editing_since: None,
        jiggle_frame: u64::MAX,
        containers,
        visible: 0,
        screen_width: app_frame.size.width,
        placeholder_icon: None,
        arrangement: Arrangement::load(),
        items: Vec::new(),
        pages: Vec::new(),
        folder_images: HashMap::new(),
        dragged: None,
        folder_target: None,
        icon_map: HashMap::new(),
        language,
    }
}

/// Makes an app icon at `origin`, its name below, and the badge that deletes
/// the app.
fn make_icon_cell(
    env: &mut Environment,
    delegate: id,
    parent: id,
    layout: &AppPickerLayout,
    origin: CGPoint,
) -> (id, id, id) {
    // The icon image view is inset slightly so the rounded corners aren't
    // clipped.
    let icon_inset = (layout.icon_size * 0.03).max(0.0);

    // Rounding is needed here to avoid a blurry or offset image.
    let icon_frame = rect(
        origin.x.round(),
        origin.y.round(),
        layout.icon_size,
        layout.icon_size,
    );
    let icon_button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; icon_button setFrame:icon_frame];
    let image_view: id = msg![env; icon_button imageView];
    let bounds: CGRect = msg![env; icon_button bounds];
    () = msg![env; image_view setFrame:(CGRect {
        origin: CGPoint {
            x: icon_inset,
            y: icon_inset,
        },
        size: CGSize {
            width: (bounds.size.width - icon_inset * 2.0).max(1.0),
            height: (bounds.size.height - icon_inset * 2.0).max(1.0),
        },
    })];
    let layer: id = msg![env; image_view layer];
    let gravity = ns_string::get_static_str(env, "resizeAspect");
    () = msg![env; layer setContentsGravity:gravity];
    // Finger-down starts a possible long press; leaving the icon or
    // lifting the finger outside it cancels that.
    for (selector, events) in [
        ("iconTapped:", UIControlEventTouchUpInside),
        ("iconTouchDown:forEvent:", UIControlEventTouchDown),
        (
            "iconTouchCancelled:",
            UIControlEventTouchDragExit
                | UIControlEventTouchUpOutside
                | UIControlEventTouchCancel,
        ),
        (
            "iconDragged:forEvent:",
            UIControlEventTouchDragInside | UIControlEventTouchDragOutside,
        ),
        (
            "iconReleased:",
            UIControlEventTouchUpInside
                | UIControlEventTouchUpOutside
                | UIControlEventTouchCancel,
        ),
    ] {
        let selector = env.objc.lookup_selector_or_register(selector, &mut env.mem);
        () = msg![env; icon_button addTarget:delegate
                                      action:selector
                            forControlEvents:events];
    }
    () = msg![env; parent addSubview:icon_button];

    // Rounding is needed here to avoid blurry text.
    let label_frame = CGRect {
        origin: CGPoint {
            x: (icon_frame.origin.x
                - (layout.label_size.width - layout.icon_size) / 2.0)
                .round(),
            y: (icon_frame.origin.y + layout.icon_size + APP_PICKER_LABEL_TOP_GAP)
                .round(),
        },
        size: layout.label_size,
    };
    let label: id = msg_class![env; UILabel alloc];
    let label: id = msg![env; label initWithFrame:label_frame];
    () = msg![env; label setTextAlignment:UITextAlignmentCenter];
    let font_size: CGFloat = layout.label_size.height - 3.0;
    let font: id = msg_class![env; UIFont boldSystemFontOfSize:font_size];
    () = msg![env; label setFont:font];
    // White with a soft shadow, like the old iOS home screen.
    let text_color: id = msg_class![env; UIColor whiteColor];
    () = msg![env; label setTextColor:text_color];
    let shadow_color = ui_color(env, 0.0, 0.0, 0.0, 0.7);
    () = msg![env; label setShadowColor:shadow_color];
    () = msg![env; label setShadowOffset:(CGSize {
        width: 0.0,
        height: 1.0,
    })];
    let bg_color: id = msg_class![env; UIColor clearColor];
    () = msg![env; label setBackgroundColor:bg_color];
    () = msg![env; parent addSubview:label];

    // As in FJSpringBoard, center a 44pt hit area on the icon's upper-left corner.
    let badge: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; badge setFrame:(rect(icon_frame.origin.x - 19.0, icon_frame.origin.y - 19.0, 44.0, 44.0))];
    let badge_image = classic::remove_badge_image(env);
    () = msg![env; badge setImage:badge_image forState:UIControlStateNormal];
    let remove_selector = env.objc.lookup_selector_or_register("removeIcon:", &mut env.mem);
    () = msg![env; badge addTarget:delegate action:remove_selector forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; badge setHidden:true];
    () = msg![env; parent addSubview:badge];
    (icon_button, label, badge)
}

/// Work out which apps go on each page of the icon grid. Every page is a full
/// 4×4 grid; the "+" tile and Settings live in the dock instead of taking
/// grid slots.
fn compute_pages(total_slots: usize, total_app_count: usize) -> Vec<std::ops::Range<usize>> {
    let total_slots = total_slots.max(1);
    let page_count = ((total_app_count + total_slots - 1) / total_slots).max(1);
    (0..page_count)
        .map(|page_idx| {
            let start = page_idx * total_slots;
            start..(start + total_slots).min(total_app_count)
        })
        .collect()
}

/// Renders a rounded, glossed app icon with the given background colour.
/// `draw` paints on top of the background at bitmap resolution, in
/// top-left-origin coordinates (y grows downwards).
fn make_icon(
    env: &mut Environment,
    bg_color: (CGFloat, CGFloat, CGFloat, CGFloat),
    draw: impl FnOnce(&mut Environment, id),
) -> id {
    make_icon_with_sheen(env, bg_color, true, draw)
}

fn make_icon_with_sheen(
    env: &mut Environment,
    bg_color: (CGFloat, CGFloat, CGFloat, CGFloat),
    add_sheen: bool,
    draw: impl FnOnce(&mut Environment, id),
) -> id {
    let ui_scale = env.options.ui_scale.get() as CGFloat;
    let color_space = CGColorSpaceCreateDeviceRGB(env);
    let context = CGBitmapContextCreate(
        env,
        Ptr::null(),
        (ICON_SIZE.width as u32).saturating_mul(env.options.ui_scale.get()),
        (ICON_SIZE.height as u32).saturating_mul(env.options.ui_scale.get()),
        8,
        4 * (ICON_SIZE.width as u32).saturating_mul(env.options.ui_scale.get()),
        color_space,
        kCGImageAlphaPremultipliedLast,
    );
    UIGraphicsPushContext(env, context);

    let scaled_width = ICON_SIZE.width * ui_scale;
    let scaled_height = ICON_SIZE.height * ui_scale;

    // The bitmap's rows are stored bottom-up; flip the transform so the
    // background and `draw` can use screen-like top-down coordinates.
    CGContextTranslateCTM(env, context, 0.0, scaled_height);
    CGContextScaleCTM(env, context, 1.0, -1.0);

    let (r, g, b, a) = bg_color;
    CGContextSetRGBFillColor(env, context, r, g, b, a);
    CGContextFillRect(
        env,
        context,
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: scaled_width,
                height: scaled_height,
            },
        },
    );

    draw(env, context);

    UIGraphicsPopContext(env);

    let cg_image = CGBitmapContextCreateImage(env, context);
    // Same gloss and (resolution-scaled) corner radius as `Bundle::load_icon()`.
    cg_image::borrow_image_mut(&mut env.objc, cg_image)
        .round_icon_corners(add_sheen);
    CGContextRelease(env, context);

    let ui_image: id = msg_class![env; UIImage imageWithCGImage:cg_image];
    release(env, cg_image);

    ui_image
}

/// Builds an icon with white text in the middle, e.g. "+" or "WWW".
fn make_icon_from_text(
    env: &mut Environment,
    text: &str,
    font_size: CGFloat,
    baseline_offset: CGFloat,
    bg_color: (CGFloat, CGFloat, CGFloat, CGFloat),
) -> id {
    make_icon(env, bg_color, |env, context| {
        let ui_scale = env.options.ui_scale.get() as CGFloat;
        let scaled_width = ICON_SIZE.width * ui_scale;
        let scaled_height = ICON_SIZE.height * ui_scale;
        let font: id = msg_class![env; UIFont systemFontOfSize:(font_size * ui_scale)];
        let string: id = ns_string::from_rust_string(env, text.to_string());
        let size: CGSize = msg![env; string sizeWithFont:font];
        CGContextSetRGBFillColor(env, context, 1.0, 1.0, 1.0, 1.0); // white
        let origin = CGPoint {
            x: scaled_width / 2.0 - size.width / 2.0,
            y: scaled_height / 2.0 - size.height / 2.0 + baseline_offset * ui_scale,
        };
        let _: CGSize = msg![env; string drawAtPoint:origin withFont:font];
        release(env, string);
    })
}

/// Fills one page container (`container_idx`) of the icon grid with the apps
/// of `page_idx`. The other container is left alone, so it can keep showing
/// the previous page while a slide animation runs.
fn update_icon_grid(
    env: &mut Environment,
    icon_grid_stuff: &mut IconGridStuff,
    apps: &mut [AppInfo],
    page_idx: usize,
    container_idx: usize,
) {
    let cells = icon_grid_stuff.containers[container_idx].cells.clone();
    for &(icon_button, _) in &cells {
        icon_grid_stuff.icon_map.remove(&icon_button);
    }

    let item_range = icon_grid_stuff.pages[page_idx].clone();
    let mut icon_iter = cells.iter();

    for index in item_range {
        let &(icon_button, label) = icon_iter.next().unwrap();
        let (image, text) = icon_grid_stuff.item_content(env, apps, index, label);
        () = msg![env; icon_button setImage:image forState:UIControlStateNormal];
        () = msg![env; label setText:text];
        let dragged = icon_grid_stuff.dragged == Some(index);
        let alpha: CGFloat = if dragged { 0.0 } else { 1.0 };
        () = msg![env; icon_button setAlpha:alpha];
        () = msg![env; label setAlpha:alpha];

        let badge = icon_grid_stuff.badges[&icon_button];
        let mut show_badge = false;
        // Folders can only be deleted by emptying them.
        if let GridItem::App(app) = icon_grid_stuff.items[index] {
            () = msg![env; badge setTag:(app as NSInteger)];
            let name = &apps[app].display_name;
            set_delete_badge_label(env, badge, icon_grid_stuff.language, name);
            show_badge = icon_grid_stuff.editing_since.is_some() && !dragged;
        }
        () = msg![env; badge setHidden:(!show_badge)];
        icon_grid_stuff.icon_map.insert(icon_button, index);
    }

    // Blank the unused cells at the end of the last page.
    for &(icon_button, label) in icon_iter {
        let badge = icon_grid_stuff.badges[&icon_button];
        () = msg![env; badge setHidden:true];
        () = msg![env; icon_button setImage:nil forState:UIControlStateNormal];
        () = msg![env; label setText:(ns_string::get_static_str(env, ""))];
    }
}

/// Name for below an icon, as an autoreleased `NSString*`
fn label_text(env: &mut Environment, name: &str, label: id) -> id {
    let font: id = msg![env; label font];
    let frame: CGRect = msg![env; label frame];
    let truncated = truncate_label_text(env, name, font, frame.size.width);
    let text = ns_string::from_rust_string(env, truncated);
    autorelease(env, text)
}

fn app_label_text(env: &mut Environment, app: &mut AppInfo, label: id) -> id {
    if let Some(text) = app.display_name_ns_string {
        return text;
    }
    let text = label_text(env, &app.display_name, label);
    let text = retain(env, text);
    app.display_name_ns_string = Some(text);
    text
}

fn set_delete_badge_label(env: &mut Environment, badge: id, language: Language, name: &str) {
    let label = ns_string::from_rust_string(env, language.format(Text::DeleteApp, &[name]));
    () = msg![env; badge setAccessibilityLabel:label];
    release(env, label);
}

impl IconGridStuff {
    fn set_language(&mut self, env: &mut Environment, language: Language, apps: &[AppInfo]) {
        self.language = language;
        for &button in self.icon_map.keys() {
            let app = self.app_for_icon(button);
            if let Some(app) = app.and_then(|app| apps.get(app)) {
                set_delete_badge_label(env, self.badges[&button], language, &app.display_name);
            }
        }
    }

    fn set_editing(&mut self, env: &mut Environment, editing: bool) {
        self.editing_since = editing.then(Instant::now);
        self.jiggle_frame = u64::MAX;
        self.update_edit_done_visibility(env, false);
        for container in &self.containers {
            for &(icon, _) in &container.cells {
                let badge = self.badges[&icon];
                () = msg![env; badge setHidden:(!editing || self.app_for_icon(icon).is_none())];
                if !editing {
                    () = msg![env; icon setTransform:CGAffineTransformIdentity];
                }
            }
        }
    }

    fn update_edit_done_visibility(&self, env: &mut Environment, delete_dialog_open: bool) {
        let hidden = self.editing_since.is_none() || delete_dialog_open;
        () = msg![env; (self.edit_done) setHidden:hidden];
    }

    fn animate_editing(&mut self, env: &mut Environment) {
        let cells = self.containers[self.visible].cells.clone();
        self.animate_icons(env, &cells);
    }

    /// Make the icons of an array of cells jiggle.
    fn animate_icons(&mut self, env: &mut Environment, cells: &[(id, id)]) {
        let Some(since) = self.editing_since else { return };
        let elapsed = since.elapsed().as_secs_f32();
        let frame = (elapsed * 30.0) as u64;
        if self.jiggle_frame == frame { return; }
        self.jiggle_frame = frame;
        for (index, &(icon, _)) in cells.iter().enumerate() {
            let phase = std::f32::consts::TAU * elapsed / 0.30 + index as f32 * 1.7;
            let mut transform = CGAffineTransform::make_rotation(2.0f32.to_radians() * phase.sin());
            // An icon grows when another one is about to go into it.
            if self.folder_target.is_some()
                && self.folder_target == self.icon_map.get(&icon).copied()
            {
                transform = transform.concat(CGAffineTransform::make_scale(1.2, 1.2));
            }
            () = msg![env; icon setTransform:transform];
        }
    }
}

/// Construct and display the iOS 6 lock screen over the picker wallpaper.
/// A rightward swipe dismisses the lock screen; a pulsing label recreates the
/// animated “slide to unlock” treatment.
fn run_lock_screen(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    parent: id,
    size: CGSize,
    grid: Option<&IconGridStuff>,
    status_bar: Option<id>,
    status_time_label: Option<id>,
    dock: id,
    page_dots: &[id],
) {
    if let Some(grid) = grid {
        for container in &grid.containers {
            let container_view = container.view;
            () = msg![env; container_view setHidden:true];
        }
    }
    () = msg![env; dock setHidden:true];
    for &dot in page_dots {
        () = msg![env; dot setHidden:true];
    }
    let clear: id = msg_class![env; UIColor clearColor];
    let lock = new_view(env, rect(0.0, 0.0, size.width, size.height), clear);
    if let Some(bar) = status_bar {
        // iOS 6 greys out the status strip on the lock screen. Use exactly the
        // clock panel's top tint so the two blend into one pane of glass.
        let status_glass = ui_color(env, 0.0, 0.0, 0.0, 0.62);
        () = msg![env; bar setBackgroundColor:status_glass];
    }

    // iOS 6 lock screen proportions: a dark glass panel over the top of the
    // screen holding the clock and date, and a glass strip along the bottom
    // holding the unlock slider. Both gradients are pre-rendered
    // bitmaps — the compositor can't draw gradients, and the previous
    // strip-stacking approach produced visible banding.
    let header_height = (size.height * 0.21).round();
    let header_image = make_vertical_gradient_image(
        env,
        size.width,
        header_height,
        &[
            (0.0, (0.0, 0.0, 0.0, 0.34)),
            (0.45, (0.0, 0.0, 0.0, 0.44)),
            (1.0, (0.0, 0.0, 0.0, 0.62)),
        ],
    );
    let header_view: id = msg_class![env; UIImageView alloc];
    let header_view: id =
        msg![env; header_view initWithFrame:(rect(0.0, 0.0, size.width, header_height))];
    () = msg![env; header_view setImage:header_image];
    () = msg![env; header_view setUserInteractionEnabled:false];
    let header_layer: id = msg![env; header_view layer];
    let stretch = ns_string::get_static_str(env, "resize");
    () = msg![env; header_layer setContentsGravity:stretch];
    () = msg![env; lock addSubview:header_view];
    // Thin light line along the top of the panel, separating it from the
    // (now grey) status strip above.
    let top_edge_color = ui_color(env, 1.0, 1.0, 1.0, 0.10);
    let top_edge = new_view(env, rect(0.0, 0.0, size.width, 1.0), top_edge_color);
    () = msg![env; lock addSubview:top_edge];
    // Bright hairline along the panel's lower edge with a soft shadow under
    // it, the way the iOS 6 lock screen separates the panel from the
    // wallpaper.
    let header_edge_color = ui_color(env, 1.0, 1.0, 1.0, 0.14);
    let header_edge = new_view(
        env,
        rect(0.0, header_height - 1.0, size.width, 1.0),
        header_edge_color,
    );
    () = msg![env; lock addSubview:header_edge];
    let header_shadow_color = ui_color(env, 0.0, 0.0, 0.0, 0.30);
    let header_shadow = new_view(env, rect(0.0, header_height, size.width, 1.0), header_shadow_color);
    () = msg![env; lock addSubview:header_shadow];

    let white: id = msg_class![env; UIColor whiteColor];
    let shadow = ui_color(env, 0.0, 0.0, 0.0, 0.55);
    let clock_font_size = (size.height * 0.135).round();
    // Text is drawn with its baseline at the frame's top plus the font's
    // ascent, so the frame has to start above the cap line of the digits.
    let clock_top = (header_height * 0.17 - clock_font_size * 0.24).max(0.0);
    let clock_height = (clock_font_size * 1.18).round();
    let clock = new_label(
        env,
        rect(0.0, clock_top, size.width, clock_height),
        &lock_screen_time_string(),
        clock_font_size,
        false,
        white,
    );
    () = msg![env; clock setTextAlignment:UITextAlignmentCenter];
    () = msg![env; clock setShadowColor:shadow];
    () = msg![env; clock setShadowOffset:(CGSize { width: 0.0, height: 1.0 })];
    () = msg![env; lock addSubview:clock];
    let date_font_size = (size.height * 0.042).round();
    // Cap line of the date: a little over one line above the panel's bottom
    // edge, so the descenders keep a strip of glass below them. Text starts
    // about half an em under its frame's top, hence the lift.
    let date_cap_top = header_height - date_font_size * 1.3;
    let date_top = (date_cap_top - date_font_size * 0.5).round();
    let date = new_label(
        env,
        rect(8.0, date_top, size.width - 16.0, (date_font_size * 1.7).round()),
        &lock_screen_date_string(),
        date_font_size,
        false,
        white,
    );
    () = msg![env; date setTextAlignment:UITextAlignmentCenter];
    () = msg![env; date setShadowColor:shadow];
    () = msg![env; date setShadowOffset:(CGSize { width: 0.0, height: 1.0 })];
    () = msg![env; lock addSubview:date];

    let bar_height = (size.height * 0.185).round();
    let bar_top = size.height - bar_height;
    let bar_image = make_vertical_gradient_image(
        env,
        size.width,
        bar_height,
        &[
            (0.0, (0.06, 0.07, 0.08, 0.60)),
            (0.10, (0.0, 0.0, 0.0, 0.50)),
            (1.0, (0.0, 0.0, 0.0, 0.68)),
        ],
    );
    let bar_view: id = msg_class![env; UIImageView alloc];
    let bar_view: id =
        msg![env; bar_view initWithFrame:(rect(0.0, bar_top, size.width, bar_height))];
    () = msg![env; bar_view setImage:bar_image];
    () = msg![env; bar_view setUserInteractionEnabled:false];
    let bar_layer: id = msg![env; bar_view layer];
    () = msg![env; bar_layer setContentsGravity:stretch];
    () = msg![env; lock addSubview:bar_view];
    let bar_edge_color = ui_color(env, 1.0, 1.0, 1.0, 0.18);
    let bar_edge = new_view(env, rect(0.0, bar_top, size.width, 1.0), bar_edge_color);
    () = msg![env; lock addSubview:bar_edge];

    // iOS 6 slider: a wide rounded-glass capsule centred in the strip. It is a
    // rounded rectangle with a brushed rim, not a fully round pill, and it
    // hangs slightly above the centre of the strip.
    let track_inset = 22.0;
    let track_width = (size.width - track_inset * 2.0).max(40.0);
    let track_height = (bar_height * 0.575).round();
    let track_top = bar_top + (bar_height * 0.155).round();
    let track_corner = ((track_height * 0.16).round() as f32).max(4.0);
    let track = new_view(
        env,
        rect(track_inset, track_top, track_width, track_height),
        clear,
    );
    let track_background: id = msg_class![env; UIImageView alloc];
    let track_background: id = msg![env; track_background initWithFrame:(rect(
        0.0,
        0.0,
        track_width,
        track_height,
    ))];
    let track_image = make_lock_track_image(env, track_width, track_height, track_corner);
    () = msg![env; track_background setImage:track_image];
    () = msg![env; track_background setUserInteractionEnabled:false];
    let track_background_layer: id = msg![env; track_background layer];
    () = msg![env; track_background_layer setContentsGravity:stretch];
    () = msg![env; track addSubview:track_background];
    () = msg![env; lock addSubview:track];
    // The silver thumb nearly fills the capsule's height, as in iOS 6.
    let thumb_margin = (track_height * 0.05).round();
    let thumb_height = track_height - thumb_margin * 2.0;
    let thumb_width = (thumb_height * 1.18).round();
    let label_margin = 16.0;
    // Render one label per glyph. The custom renderer does not reliably clip
    // duplicate full-string labels, so animating individual glyph alpha gives
    // a clean left-to-right sheen without any overprinted text.
    let shimmer_text = "slide to unlock";
    let label_font_size = (track_height * 0.45).round();
    let font: id = msg_class![env; UIFont systemFontOfSize:label_font_size];
    let whole_text = ns_string::from_rust_string(env, shimmer_text.to_string());
    let whole_size: CGSize = msg![env; whole_text sizeWithFont:font];
    release(env, whole_text);
    let mut shimmer_letters = Vec::new();
    let mut prefix = String::new();
    let mut prefix_width = 0.0 as CGFloat;
    // Centre the label in the space between the thumb and the capsule's far
    // end, so the glass shows the same gap on either side of the text.
    let text_left = thumb_margin + thumb_width + label_margin;
    let text_right = (track_width - label_margin).max(text_left);
    let text_start = text_left + ((text_right - text_left) - whole_size.width).max(0.0) * 0.5;
    for glyph in shimmer_text.chars() {
        prefix.push(glyph);
        let prefix_string = ns_string::from_rust_string(env, prefix.clone());
        let size: CGSize = msg![env; prefix_string sizeWithFont:font];
        release(env, prefix_string);
        let glyph_width = (size.width - prefix_width).max(1.0);
        let glyph_text = glyph.to_string();
        let color = ui_color(env, 1.0, 1.0, 1.0, 0.86);
        let letter = new_label(
            env,
            rect(text_start + prefix_width, 0.0, glyph_width + 0.5, track_height),
            &glyph_text,
            label_font_size,
            false,
            color,
        );
        () = msg![env; letter setTextAlignment:UITextAlignmentCenter];
        // These cells are sized to each glyph's advance in the full string.
        // Its standalone ink bounds can be slightly wider than that advance.
        () = msg![env; letter setLineBreakMode:UILineBreakModeClip];
        () = msg![env; track addSubview:letter];
        shimmer_letters.push(letter);
        prefix_width = size.width;
    }
    let thumb_image = make_lock_thumb_image(env);
    let knob: id = msg_class![env; UIImageView alloc];
    let knob: id = msg![env; knob initWithImage:thumb_image];
    () = msg![env; knob setFrame:(rect(thumb_margin, thumb_margin, thumb_width, thumb_height))];
    () = msg![env; track addSubview:knob];
    let arrow_image = make_lock_arrow_image(env);
    let arrow_view: id = msg_class![env; UIImageView alloc];
    let arrow_view: id = msg![env; arrow_view initWithImage:arrow_image];
    let arrow_width = (thumb_width * 0.66).round();
    let arrow_height = (thumb_height * 0.72).round();
    () = msg![env; arrow_view setFrame:(rect(
        (thumb_width - arrow_width) * 0.5,
        (thumb_height - arrow_height) * 0.5,
        arrow_width,
        arrow_height,
    ))];
    () = msg![env; knob addSubview:arrow_view];

    // A nearly transparent UISlider is the actual touch surface. Its value
    // drives the visible thumb continuously, so the arrow follows the finger
    // instead of only reacting after a swipe has already ended.
    let slider: id = msg_class![env; UISlider alloc];
    // Align UISlider's touch-value endpoints with the centers of the wide
    // custom thumb so the visual knob stays directly under the finger.
    let slider_start = thumb_margin + thumb_width * 0.5 - 11.5;
    let slider_width = track_width - slider_start * 2.0;
    let slider: id = msg![env; slider initWithFrame:(rect(
        slider_start,
        0.0,
        slider_width,
        track_height,
    ))];
    () = msg![env; slider setValue:0.0f32];
    // Keep the control itself fully hit-testable, but hide its stock blue/gray
    // track and thumb so only our custom glass slider is visible.
    let slider_parts: id = msg![env; slider subviews];
    let slider_part_count: usize = msg![env; slider_parts count];
    for index in 0..slider_part_count {
        let part: id = msg![env; slider_parts objectAtIndex:(index as usize)];
        () = msg![env; part setAlpha:(0.0 as CGFloat)];
    }
    let slider_selector = env.objc.lookup_selector_or_register("lockSliderChanged:", &mut env.mem);
    () = msg![env; slider addTarget:delegate
                              action:slider_selector
                    forControlEvents:UIControlEventValueChanged];
    for (name, events) in [
        ("lockSliderDown:", UIControlEventTouchDown),
        ("lockSliderReleased", UIControlEventTouchUpInside | UIControlEventTouchUpOutside),
        ("lockSliderCancelled", UIControlEventTouchCancel),
    ] {
        let action = env.objc.lookup_selector_or_register(name, &mut env.mem);
        () = msg![env; slider addTarget:delegate action:action forControlEvents:events];
    }
    env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate).lock_thumb_range =
        thumb_width * 0.5 / (track_width - thumb_width - thumb_margin * 2.0).max(1.0);
    () = msg![env; track addSubview:slider];
    () = msg![env; parent addSubview:lock];

    {
        let mut host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host.lock_screen_unlocked = false;
        host.lock_slider_progress = 0.0;
    }
    let started = Instant::now();
    let mut clock_updated = Instant::now();
    let mut shimmer_updated = Instant::now() - Duration::from_millis(34);
    let mut last_knob_progress = -1.0f32;
    loop {
        run_run_loop_single_iteration(env, run_loop);
        let (unlocked, mut progress) = {
            let host = env.objc.borrow::<AppPickerDelegateHostObject>(delegate);
            (host.lock_screen_unlocked, host.lock_slider_progress)
        };
        if unlocked { break; }
        let tracking: bool = msg![env; slider tracking];
        if !tracking && progress > 0.0 {
            // A partial swipe eases back to the start; a completed one is
            // handled above by the unlock transition.
            progress = (progress - 0.055).max(0.0);
            () = msg![env; slider setValue:progress];
            env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate).lock_slider_progress = progress;
        }
        if shimmer_updated.elapsed() >= Duration::from_millis(33) {
            shimmer_updated = Instant::now();
            let elapsed = started.elapsed().as_secs_f64();
            let sweep = (elapsed % 2.4) / 2.4 * (shimmer_letters.len() as f64 + 4.0) - 2.0;
            for (index, &letter) in shimmer_letters.iter().enumerate() {
                let distance = (index as f64 - sweep).abs();
                let glow = (1.0 - distance / 2.2).clamp(0.0, 1.0) as CGFloat;
                () = msg![env; letter setAlpha:((0.58 + glow * 0.42) * (1.0 - 3.5 * progress).max(0.0))];
            }
        }
        if progress != last_knob_progress {
            last_knob_progress = progress;
            let mut knob_frame: CGRect = msg![env; knob frame];
            let travel = (track_width - thumb_width - thumb_margin * 2.0).max(0.0);
            knob_frame.origin.x = thumb_margin + travel * progress as CGFloat;
            () = msg![env; knob setFrame:knob_frame];
        }
        if clock_updated.elapsed() >= Duration::from_secs(1) {
            clock_updated = Instant::now();
            // Keep both clocks on the same timestamp while the lock screen is
            // modal; the outer picker event loop is paused until unlock.
            let text = ns_string::from_rust_string(env, lock_screen_time_string());
            () = msg![env; clock setText:text];
            if let Some(status_time_label) = status_time_label {
                () = msg![env; status_time_label setText:text];
            }
            release(env, text);
        }
    }
    {
        let mut host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host.lock_screen_unlocked = false;
        host.lock_slider_progress = 0.0;
        host.swipe_right = false;
        host.swipe_left = false;
    }
    animate_for(env, run_loop, delegate, Duration::from_millis(480), |env, t| {
        let p = ease_in_out_cubic(t) as CGFloat;
        let mut frame: CGRect = msg![env; lock frame];
        frame.origin.y = -size.height * p;
        () = msg![env; lock setFrame:frame];
    });
    () = msg![env; lock setHidden:true];
    if let Some(bar) = status_bar {
        () = msg![env; bar setBackgroundColor:clear];
    }
    if let Some(grid) = grid {
        let active_container = grid.containers[grid.visible].view;
        () = msg![env; active_container setHidden:false];
    }
    () = msg![env; dock setHidden:false];
    for &dot in page_dots {
        () = msg![env; dot setHidden:false];
    }
}

fn make_lock_thumb_image(env: &mut Environment) -> id {
    let bytes: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/res/lock_thumb.png"));
    let image = Image::from_bytes(bytes).unwrap();
    let cg_image = cg_image::from_image(env, image);
    let ui_image: id = msg_class![env; UIImage imageWithCGImage:cg_image];
    release(env, cg_image);
    ui_image
}

/// Signed distance from a pixel centre to a rounded rectangle. Negative inside,
/// positive outside, in bitmap pixels.
#[allow(clippy::too_many_arguments)]
fn rounded_rect_distance(
    x: f32,
    y: f32,
    origin_x: f32,
    origin_y: f32,
    width: f32,
    height: f32,
    radius: f32,
) -> f32 {
    let radius = radius.min(width * 0.5).min(height * 0.5).max(0.0);
    let half_width = width * 0.5 - radius;
    let half_height = height * 0.5 - radius;
    let qx = (x - origin_x - width * 0.5).abs() - half_width;
    let qy = (y - origin_y - height * 0.5).abs() - half_height;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// Renders the lock screen's slider track: a dark glass capsule with a
/// brushed-metal rim, brightest along its top edge. The compositor can't draw
/// gradients or borders, so the whole shelf is baked into one bitmap.
fn make_lock_track_image(
    env: &mut Environment,
    width: CGFloat,
    height: CGFloat,
    corner: f32,
) -> id {
    let ui_scale = env.options.ui_scale.get().max(1) as f32;
    let pixel_width = ((width as f32 * ui_scale).round() as u32).max(1);
    let pixel_height = ((height as f32 * ui_scale).round() as u32).max(1);
    let radius = corner * ui_scale;
    let rim = (1.2 * ui_scale).max(1.0);
    let mut pixels = vec![0u8; (pixel_width * pixel_height * 4) as usize];
    for y in 0..pixel_height {
        let t = (y as f32 + 0.5) / pixel_height as f32;
        for x in 0..pixel_width {
            let distance = rounded_rect_distance(
                x as f32 + 0.5,
                y as f32 + 0.5,
                0.0,
                0.0,
                pixel_width as f32,
                pixel_height as f32,
                radius,
            );
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            // Dark glass body, a touch lighter at the top where the light falls.
            let shade = 0.055 + 0.05 * (1.0 - t).powf(1.6);
            let (mut red, mut green, mut blue) = (shade * 0.94, shade * 0.96, shade);
            let mut alpha = 0.94;
            if distance > -rim {
                // Brushed metal: bright along the top edge, dim at the bottom.
                let light = 0.24 + 0.48 * (1.0 - t).powf(1.4);
                red = light;
                green = light;
                blue = light;
                alpha = 0.88;
            }
            let alpha = alpha * coverage;
            let offset = ((y * pixel_width + x) * 4) as usize;
            pixels[offset] = (red.clamp(0.0, 1.0) * alpha * 255.0).round() as u8;
            pixels[offset + 1] = (green.clamp(0.0, 1.0) * alpha * 255.0).round() as u8;
            pixels[offset + 2] = (blue.clamp(0.0, 1.0) * alpha * 255.0).round() as u8;
            pixels[offset + 3] = (alpha * 255.0).round() as u8;
        }
    }
    let image = Image::from_pixels(pixel_width, pixel_height, pixels);
    let cg_image = cg_image::from_image(env, image);
    let ui_image: id =
        msg_class![env; UIImage imageWithCGImage:cg_image scale:(ui_scale as CGFloat)];
    release(env, cg_image);
    ui_image
}

fn make_lock_arrow_image(env: &mut Environment) -> id {
    let bytes: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/res/lock_arrow.png"));
    let image = Image::from_bytes(bytes).unwrap();
    let cg_image = cg_image::from_image(env, image);
    let ui_image: id = msg_class![env; UIImage imageWithCGImage:cg_image];
    release(env, cg_image);
    ui_image
}

#[cfg(unix)]
fn lock_screen_calendar_parts() -> (i32, i32, i32, i32, i32, i32) {
    unsafe {
        let mut now: libc::time_t = 0;
        libc::time(&mut now);
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() { return (14, 50, 3, 0, 21, 2026); }
        (tm.tm_hour, tm.tm_min, tm.tm_wday, tm.tm_mon, tm.tm_mday, tm.tm_year + 1900)
    }
}
#[cfg(not(unix))]
fn lock_screen_calendar_parts() -> (i32, i32, i32, i32, i32, i32) { (14, 50, 3, 0, 21, 2026) }
fn lock_screen_time_string() -> String {
    let (hour, minute, ..) = lock_screen_calendar_parts();
    format!("{:02}:{:02}", hour, minute)
}
fn lock_screen_date_string() -> String {
    let (_, _, weekday, month, day, _) = lock_screen_calendar_parts();
    let weekdays = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    format!("{}, {} {}", weekdays[weekday.clamp(0, 6) as usize], months[month.clamp(0, 11) as usize], day)
}

/// Builds a fake old-iOS status bar: signal bars, carrier, clock and battery.
/// Returns the bar itself, the clock label and the battery charge bar, which
/// the event loop updates.
fn make_status_bar(
    env: &mut Environment,
    delegate: id,
    width: CGFloat,
    height: CGFloat,
) -> (id, id, id) {
    let clear: id = msg_class![env; UIColor clearColor];
    let bar = new_view(env, rect(0.0, 0.0, width, height), clear);
    let white: id = msg_class![env; UIColor whiteColor];
    let shadow = ui_color(env, 0.0, 0.0, 0.0, 0.7);

    // Signal strength: four white bars of increasing height.
    let signal_width: CGFloat = 3.0;
    let signal_gap: CGFloat = 1.5;
    let signal_bottom = height - 4.0;
    for (idx, signal_height) in [4.0 as CGFloat, 6.0, 8.0, 10.0].iter().enumerate() {
        let signal = new_view(
            env,
            rect(
                5.0 + idx as CGFloat * (signal_width + signal_gap),
                signal_bottom - *signal_height,
                signal_width,
                *signal_height,
            ),
            white,
        );
        () = msg![env; bar addSubview:signal];
    }

    let carrier = new_label(
        env,
        rect(27.0, 1.0, width * 0.35, height - 2.0),
        "HyperHLE",
        12.0,
        true,
        white,
    );
    () = msg![env; carrier setShadowColor:shadow];
    () = msg![env; carrier setShadowOffset:(CGSize {
        width: 0.0,
        height: 1.0,
    })];
    () = msg![env; bar addSubview:carrier];

    let time = new_label(
        env,
        rect(0.0, 1.0, width, height - 2.0),
        &status_bar_time_string(),
        12.0,
        true,
        white,
    );
    () = msg![env; time setTextAlignment:UITextAlignmentCenter];
    () = msg![env; time setShadowColor:shadow];
    () = msg![env; time setShadowOffset:(CGSize {
        width: 0.0,
        height: 1.0,
    })];
    () = msg![env; bar addSubview:time];

    // Battery: a white rounded shell with a black inside and a charge bar.
    let battery = new_view(env, rect(width - BATTERY_RIGHT_INSET, 5.0, 24.0, 11.0), white);
    let battery_layer: id = msg![env; battery layer];
    () = msg![env; battery_layer setCornerRadius:(2.5 as CGFloat)];
    () = msg![env; bar addSubview:battery];

    let black: id = msg_class![env; UIColor blackColor];
    let battery_inner = new_view(
        env,
        rect(width - BATTERY_RIGHT_INSET + 1.5, 6.5, 21.0, 8.0),
        black,
    );
    () = msg![env; bar addSubview:battery_inner];
    let charge = new_view(
        env,
        rect(width - BATTERY_CHARGE_LEFT, 7.5, BATTERY_CHARGE_MAX_WIDTH, 6.0),
        white,
    );
    () = msg![env; bar addSubview:charge];
    let nub = new_view(env, rect(width - BATTERY_RIGHT_INSET + 24.5, 8.5, 2.0, 4.0), white);
    () = msg![env; bar addSubview:nub];
    access_prompt::add_status_target(env, delegate, bar, width);

    (bar, time, charge)
}

/// Left edge of the battery shell, measured from the right of the screen.
const BATTERY_RIGHT_INSET: CGFloat = 31.0;
/// Left edge of the charge bar, measured from the right of the screen.
const BATTERY_CHARGE_LEFT: CGFloat = 28.5;
/// Width of the charge bar when the battery is full.
const BATTERY_CHARGE_MAX_WIDTH: CGFloat = 15.0;

/// Updates the status bar's battery charge bar for the given percentage and
/// charging state, like the old iOS status bar: the fill grows with the level
/// and turns red when the battery is low.
fn update_battery_indicator(
    env: &mut Environment,
    charge_view: id,
    level: Option<(i32, crate::window::BatteryState)>,
) {
    let (percent, charging) = match level {
        Some((percent, state)) if percent >= 0 => {
            let charging = matches!(
                state,
                crate::window::BatteryState::Charging | crate::window::BatteryState::Full
            );
            (percent.clamp(0, 100) as CGFloat, charging)
        }
        // No battery information (a desktop, or SDL couldn't read the level):
        // show a full battery, as the picker always did before the level was
        // wired up. SDL reports -1 when the level is unknown.
        _ => (100.0, false),
    };
    let full: id = msg_class![env; UIColor whiteColor];
    let color: id = if charging {
        ui_color(env, 0.20, 0.85, 0.30, 1.0)
    } else if percent <= 20.0 {
        ui_color(env, 0.90, 0.15, 0.15, 1.0)
    } else {
        full
    };
    () = msg![env; charge_view setBackgroundColor:color];
    let width = if percent <= 0.0 {
        0.0
    } else {
        (BATTERY_CHARGE_MAX_WIDTH * percent / 100.0).max(1.5)
    };
    let frame: CGRect = msg![env; charge_view frame];
    () = msg![env; charge_view setFrame:(rect(
        frame.origin.x,
        7.5,
        width,
        6.0
    ))];
}

#[cfg(unix)]
fn status_bar_time_string() -> String {
    // SAFETY: `localtime_r` only writes into the provided `tm`.
    let tm = unsafe {
        let mut now: libc::time_t = 0;
        libc::time(&mut now);
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return "9:41".to_string();
        }
        tm
    };
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

#[cfg(not(unix))]
fn status_bar_time_string() -> String {
    "9:41".to_string()
}

/// Creates the page-dot row. The caller fills in the current page with
/// [update_page_dots].
fn make_page_dots(
    env: &mut Environment,
    main_view: id,
    screen_size: CGSize,
    page_count: usize,
) -> Vec<id> {
    let mut dots = Vec::with_capacity(page_count);
    // Old iOS only shows the indicator when there is more than one page.
    if page_count <= 1 {
        return dots;
    }
    let count = page_count as CGFloat;
    let total_width = PAGE_DOT_SIZE * count + PAGE_DOT_GAP * (count - 1.0);
    let first_x = (screen_size.width - total_width) / 2.0;
    let y = app_picker_dots_top(screen_size.height);
    let inactive = ui_color(env, 0.75, 0.75, 0.75, 0.45);
    for idx in 0..page_count {
        let dot = new_view(
            env,
            rect(
                first_x + idx as CGFloat * (PAGE_DOT_SIZE + PAGE_DOT_GAP),
                y,
                PAGE_DOT_SIZE,
                PAGE_DOT_SIZE,
            ),
            inactive,
        );
        let layer: id = msg![env; dot layer];
        () = msg![env; layer setCornerRadius:(PAGE_DOT_SIZE / 2.0)];
        () = msg![env; main_view addSubview:dot];
        dots.push(dot);
    }
    dots
}

/// Highlights the dot of the current page.
fn update_page_dots(env: &mut Environment, dots: &[id], current_page: usize) {
    let active: id = msg_class![env; UIColor whiteColor];
    let inactive = ui_color(env, 0.75, 0.75, 0.75, 0.45);
    for (idx, &dot) in dots.iter().enumerate() {
        let color = if idx == current_page { active } else { inactive };
        () = msg![env; dot setBackgroundColor:color];
    }
}

/// Re-creates the page dots after the number of pages changes.
fn rebuild_page_dots(
    env: &mut Environment,
    main_view: id,
    screen_size: CGSize,
    dots: &mut Vec<id>,
    page_count: usize,
) {
    for &dot in dots.iter() {
        () = msg![env; dot removeFromSuperview];
    }
    dots.clear();
    *dots = make_page_dots(env, main_view, screen_size, page_count);
}

/// Side length of a dock icon. The iOS 6 springboard uses 57pt icons
/// (measured on the reference screenshot: the Phone icon is 57pt wide,
/// starting 16pt from the left edge).
const DOCK_ICON_SIZE: CGFloat = 57.0;
/// Distance from the top edge of the dock area to the top of the icons.
/// The icons sit on the glass shelf, so their tops are the top of the
/// dock area: most of each icon protrudes above the shelf, exactly as
/// on iOS 6, where the shelf's top edge cuts across the lower third
/// of the icons.
const DOCK_ICON_TOP: CGFloat = 0.0;
/// Height of the glass shelf at the bottom of the dock area. On iOS 6
/// the shelf's top edge is 44pt from the bottom of the screen, 22pt
/// above the bottoms of the icons (so 22pt of each 57pt icon is inside
/// the shelf and 35pt protrudes above it).
const DOCK_GLASS_HEIGHT: CGFloat = 44.0;
const DOCK_LABEL_HEIGHT: CGFloat = 12.0;
const DOCK_LABEL_FONT_SIZE: CGFloat = 11.0;
/// Gap between the bottom of an icon and the top of its label. On iOS 6
/// the icon bottoms are 22pt from the bottom of the screen and the
/// labels start 16pt from the bottom, a 6pt gap; the reflection fills
/// that gap and continues behind the label.
const DOCK_LABEL_GAP: CGFloat = 6.0;
/// How much wider a dock label is than its icon (10pt on each side).
/// This is the same rule as the icon grid (`icon_size + icon_gap_x`,
/// where the gap is at most 20pt), so neighbouring labels tile without
/// overlapping and a long name truncates inside its own label instead
/// of spilling over the neighbouring label or off the screen edge.
const DOCK_LABEL_SIDE_EXTRA: CGFloat = 10.0;
/// Horizontal margin between the edge of the glass shelf and the
/// outermost dock icon (16pt in the iOS 6 springboard).
const DOCK_SIDE_MARGIN: CGFloat = 16.0;
/// Horizontal gap between dock icons. On the 320pt wide iPhone the
/// four 57pt icons with a 20pt gap fill the shelf exactly
/// (16 + 57 + 20 + 57 + 20 + 57 + 20 + 57 + 16 = 320). The gap is
/// fixed, not stretched to fill the screen: on a wider screen the
/// shelf stays 320pt wide and centred, with the icons clustered
/// in the middle, instead of being spread out to the edges.
const DOCK_ICON_GAP: CGFloat = 20.0;
/// Height of the reflection under an icon, as a fraction of the icon
/// size. On iOS 6 the reflection fills the 22pt of shelf below the 57pt
/// icon down to the bottom of the 79pt dock (`22.0 / 57.0`), so the
/// icon's glyph is mirrored in the glass behind its label.
const DOCK_REFLECTION_FRACTION: f32 = 22.0 / 57.0;
/// Fraction of the source icon's height that is foreshortened into the
/// [DOCK_REFLECTION_FRACTION] reflection on the tilted shelf, reaching
/// far enough up the icon to mirror the `+`, gear, and folder glyphs.
const DOCK_REFLECTION_SAMPLE_FRACTION: f32 = 0.56;
/// Peak opacity of the reflection below the icon; it fades to zero over
/// [DOCK_REFLECTION_FRACTION] of the icon's height.
const DOCK_REFLECTION_OPACITY: f32 = 0.68;
/// How much the reflection is weighted towards the icon's bright pixels. The
/// dock icons are mostly dark, and a straight mirror of them reads as a black
/// slab on the glass, so dark pixels are faded down (a floor of
/// `1.0 - DOCK_REFLECTION_CONTRAST`) while bright pixels are kept.
const DOCK_REFLECTION_CONTRAST: f32 = 0.40;
/// How far the reflected colour is lifted towards white so that the dark
/// grey dock icons (`0.25` luma) still read as a distinct glossy silver
/// reflection against the grey glass shelf.
const DOCK_REFLECTION_LIFT: f32 = 0.36;
/// Top horizontal inset (on each side) of the 3D perspective trapezoid
/// dock shelf on iOS 6 (10pt at the back/top edge, tapering out to 0pt
/// at the 4pt front bevel).
const DOCK_SHELF_TOP_INSET: f32 = 10.0;
/// Height of the vertical front bevel at the bottom of the iOS 6 dock
/// shelf (4pt at the bottom of the 44pt shelf).
const DOCK_SHELF_BEVEL_HEIGHT: f32 = 4.0;

/// Builds the old-iOS dock at the bottom of the home screen. The shortcuts
/// live outside the paged grid, so they stay in place while pages slide.
///
/// The dock is a full-width pane of translucent "glass" at the bottom of
/// the dock area, exactly like the iOS 6 springboard: a dark vertical
/// gradient, a bright lip along the top edge of the shelf with a hairline
/// shadow under it, and each icon mirrored and faded below itself so it
/// appears to stand on the glass. The icons themselves sit on the shelf,
/// protruding above it, so the wallpaper shows behind their upper parts.
fn make_dock(
    env: &mut Environment,
    delegate: id,
    main_view: id,
    screen_size: CGSize,
    recent_app: Option<(&str, id)>,
    localized: &mut LocalizedViews,
) -> id {
    let width = screen_size.width;
    let height = APP_PICKER_DOCK_HEIGHT;
    let top = screen_size.height - height;
    let clear: id = msg_class![env; UIColor clearColor];
    let dock = new_view(env, rect(0.0, top, width, height), clear);

    // The dock is a compact 320pt wide shelf centred on the screen,
    // exactly as on the 320pt wide iPhone: four 57pt icons with a
    // fixed 20pt gap and a 16pt margin inside the shelf. It is not
    // stretched to fill a wider screen.
    let count: CGFloat = 4.0;
    let gap = DOCK_ICON_GAP;
    let row_width = DOCK_ICON_SIZE * count + gap * (count - 1.0);
    let shelf_width = row_width + DOCK_SIDE_MARGIN * 2.0;
    let shelf_x = ((width - shelf_width) / 2.0).max(0.0);
    let first_x = shelf_x + DOCK_SIDE_MARGIN;

    // The Core Animation compositor can't draw gradients, so the glass shelf
    // is pre-rendered into a bitmap and stretched across the bottom of the
    // dock area. The area above the shelf stays transparent, so the icons
    // protruding above it show the wallpaper behind them, as on iOS 6.
    let glass_image = make_dock_glass_image(env, shelf_width, DOCK_GLASS_HEIGHT);
    let glass_view: id = msg_class![env; UIImageView alloc];
    let glass_view: id = msg![env; glass_view initWithFrame:(rect(
        shelf_x,
        height - DOCK_GLASS_HEIGHT,
        shelf_width,
        DOCK_GLASS_HEIGHT
    ))];
    () = msg![env; glass_view setImage:glass_image];
    () = msg![env; glass_view setUserInteractionEnabled:false];
    let glass_layer: id = msg![env; glass_view layer];
    let resize_gravity = ns_string::get_static_str(env, "resize");
    () = msg![env; glass_layer setContentsGravity:resize_gravity];
    () = msg![env; dock addSubview:glass_view];

    let plus_image = make_icon_from_text(env, "+", 50.0, -6.0, (0.25, 0.25, 0.25, 1.0));
    let settings_image = make_settings_app_icon(env);
    let recent_placeholder = make_icon_from_text(env, "▶", 34.0, 0.0, (0.25, 0.25, 0.25, 1.0));
    let browse_image = make_browse_app_icon(env);
    let step = DOCK_ICON_SIZE + gap;
    let add_label = make_dock_item(env, delegate, dock, first_x, plus_image, "", "addIpa", true);
    localized.bind_label(add_label, Text::AddIpa);
    let settings_label = make_dock_item(
        env,
        delegate,
        dock,
        first_x + step,
        settings_image,
        "",
        "settingsShow",
        true,
    );
    localized.bind_label(settings_label, Text::Settings);
    let (recent_label, recent_image) = recent_app
        .map(|(name, image)| (name, image))
        .unwrap_or(("", recent_placeholder));
    // The recent-app shortcut is not a dock app of its own: on iOS 6 a
    // dock icon's reflection is the springboard's mirror of a system
    // dock icon, and mirroring a photographic app icon here only
    // produced a bright, broken smear behind its label. It gets no
    // reflection.
    let recent_label = make_dock_item(
        env,
        delegate,
        dock,
        first_x + step * 3.0,
        recent_image,
        recent_label,
        "openRecentApp",
        false,
    );
    if recent_app.is_none() {
        localized.bind_label(recent_label, Text::RecentApp);
    }
    let browse_label = make_dock_item(
        env,
        delegate,
        dock,
        first_x + step * 2.0,
        browse_image,
        "",
        "addIpa",
        true,
    );
    localized.bind_label(browse_label, Text::Browse);
    () = msg![env; main_view addSubview:dock];
    dock
}

/// Adds one icon + label shortcut to the dock, with a mirrored reflection
/// below the icon when `reflect` is set.
fn make_dock_item(
    env: &mut Environment,
    delegate: id,
    dock: id,
    x: CGFloat,
    image: id,
    label_text: &str,
    action: &str,
    reflect: bool,
) -> id {
    // The reflection goes in first so that the icon is composited over the
    // top edge of it, like a real reflection in a glass shelf.
    let reflection_image = if reflect {
        make_dock_reflection_image(env, image)
    } else {
        nil
    };
    if reflection_image != nil {
        let reflection_height = DOCK_ICON_SIZE * DOCK_REFLECTION_FRACTION as CGFloat;
        let reflection_view: id = msg_class![env; UIImageView alloc];
        let reflection_view: id = msg![env; reflection_view initWithFrame:(rect(
            x,
            DOCK_ICON_TOP + DOCK_ICON_SIZE,
            DOCK_ICON_SIZE,
            reflection_height
        ))];
        () = msg![env; reflection_view setImage:reflection_image];
        () = msg![env; reflection_view setUserInteractionEnabled:false];
        let reflection_layer: id = msg![env; reflection_view layer];
        let gravity = ns_string::get_static_str(env, "resize");
        () = msg![env; reflection_layer setContentsGravity:gravity];
        () = msg![env; dock addSubview:reflection_view];
    }

    let icon_button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; icon_button setFrame:(rect(
        x,
        DOCK_ICON_TOP,
        DOCK_ICON_SIZE,
        DOCK_ICON_SIZE
    ))];
    () = msg![env; icon_button setImage:image forState:UIControlStateNormal];
    let image_view: id = msg![env; icon_button imageView];
    () = msg![env; image_view setFrame:(rect(0.0, 0.0, DOCK_ICON_SIZE, DOCK_ICON_SIZE))];
    let layer: id = msg![env; image_view layer];
    let gravity = ns_string::get_static_str(env, "resizeAspect");
    () = msg![env; layer setContentsGravity:gravity];
    let selector = env.objc.lookup_selector_or_register(action, &mut env.mem);
    () = msg![env; icon_button addTarget:delegate
                                  action:selector
                        forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; dock addSubview:icon_button];

    // The label is only a little wider than the icon (see
    // `DOCK_LABEL_SIDE_EXTRA`), so even the rightmost label stays on
    // screen and a long name truncates inside its own label.
    let label_width = DOCK_ICON_SIZE + DOCK_LABEL_SIDE_EXTRA * 2.0;
    let label_font: id = msg_class![env; UIFont boldSystemFontOfSize:DOCK_LABEL_FONT_SIZE];
    let truncated_label = truncate_label_text(env, label_text, label_font, label_width);
    let white: id = msg_class![env; UIColor whiteColor];
    let label = new_label(
        env,
        rect(
            x - (label_width - DOCK_ICON_SIZE) / 2.0,
            DOCK_ICON_TOP + DOCK_ICON_SIZE + DOCK_LABEL_GAP,
            label_width,
            DOCK_LABEL_HEIGHT,
        ),
        &truncated_label,
        DOCK_LABEL_FONT_SIZE,
        true,
        white,
    );
    () = msg![env; label setTextAlignment:UITextAlignmentCenter];
    let shadow = ui_color(env, 0.0, 0.0, 0.0, 0.8);
    () = msg![env; label setShadowColor:shadow];
    () = msg![env; label setShadowOffset:(CGSize {
        width: 0.0,
        height: 1.0,
    })];
    () = msg![env; dock addSubview:label];
    label
}

/// Renders a smooth vertical gradient into a `UIImage`, given colour stops as
/// `(position, (r, g, b, a))` pairs with straight (non-premultiplied)
/// colours, ordered by ascending position.
///
/// The Core Animation compositor can't draw gradients, and stacking dozens of
/// translucent strips (as the lock screen used to) bands visibly, so panels
/// like the lock screen's glass are baked into one bitmap instead.
fn make_vertical_gradient_image(
    env: &mut Environment,
    width: CGFloat,
    height: CGFloat,
    stops: &[(f32, (f32, f32, f32, f32))],
) -> id {
    if stops.is_empty() {
        return nil;
    }
    let ui_scale = env.options.ui_scale.get().max(1) as f32;
    let pixel_width = ((width as f32 * ui_scale).round() as u32).max(1);
    let pixel_height = ((height as f32 * ui_scale).round() as u32).max(1);
    let last_stop = stops.len() - 1;

    let mut pixels = vec![0u8; (pixel_width * pixel_height * 4) as usize];
    for y in 0..pixel_height {
        let t = y as f32 / (pixel_height.saturating_sub(1).max(1)) as f32;
        let (r, g, b, a) = if last_stop == 0 {
            stops[0].1
        } else {
            let mut lo = 0;
            while lo < last_stop && stops[lo + 1].0 < t {
                lo += 1;
            }
            let hi = (lo + 1).min(last_stop);
            let (p0, c0) = stops[lo];
            let (p1, c1) = stops[hi];
            let span = (p1 - p0).max(f32::EPSILON);
            let f = ((t - p0) / span).clamp(0.0, 1.0);
            (
                c0.0 + (c1.0 - c0.0) * f,
                c0.1 + (c1.1 - c0.1) * f,
                c0.2 + (c1.2 - c0.2) * f,
                c0.3 + (c1.3 - c0.3) * f,
            )
        };
        // The compositor blends premultiplied textures.
        let (pr, pg, pb) = (r * a, g * a, b * a);
        let bytes = [
            (pr.clamp(0.0, 1.0) * 255.0).round() as u8,
            (pg.clamp(0.0, 1.0) * 255.0).round() as u8,
            (pb.clamp(0.0, 1.0) * 255.0).round() as u8,
            (a.clamp(0.0, 1.0) * 255.0).round() as u8,
        ];
        for x in 0..pixel_width {
            let i = ((y * pixel_width + x) * 4) as usize;
            pixels[i..i + 4].copy_from_slice(&bytes);
        }
    }

    let image = Image::from_pixels(pixel_width, pixel_height, pixels);
    let cg_image = cg_image::from_image(env, image);
    let ui_image: id =
        msg_class![env; UIImage imageWithCGImage:cg_image scale:(ui_scale as CGFloat)];
    release(env, cg_image);
    ui_image
}

/// Renders the iOS 6 dock's 3D perspective trapezoid "glass" shelf into a
/// bitmap.
///
/// On iOS 6 (`SBDockView`), the dock is not a flat full-width bar: the top
/// 40pt surface is a perspective trapezoid whose left and right edges are
/// inset by 10pt at the back/top edge and slope outward to full width at
/// the front, with a 1pt silver-white border along the top and both
/// slanted sides, a horizontal radial spotlight, a diagonal specular gloss
/// split across the pane, and a 4pt vertical front bevel along the bottom.
/// All colours are premultiplied, matching the compositor's blending.
fn make_dock_glass_image(env: &mut Environment, width: CGFloat, height: CGFloat) -> id {
    let ui_scale = env.options.ui_scale.get().max(1) as f32;
    let pixel_width = ((width as f32 * ui_scale).round() as u32).max(1);
    let pixel_height = ((height as f32 * ui_scale).round() as u32).max(1);
    let width_points = (width as f32).max(1.0);
    let height_points = (height as f32).max(1.0);
    let bevel_top = (height_points - DOCK_SHELF_BEVEL_HEIGHT).max(1.0);
    let half_width = (width_points * 0.5).max(1.0);

    let mut pixels = vec![0u8; (pixel_width * pixel_height * 4) as usize];
    for y in 0..pixel_height {
        let y_points = (y as f32 + 0.5) / ui_scale;
        for x in 0..pixel_width {
            let x_points = (x as f32 + 0.5) / ui_scale;
            // Normalized distance from the horizontal centre of the shelf
            // (`0.0` in the middle, `1.0` at the left/right edges).
            let u = ((x_points - half_width).abs() / half_width).clamp(0.0, 1.0);
            let spot = (1.0 - u).powf(1.15);

            let (r, g, b, a) = if y_points < bevel_top {
                // Upper slanted trapezoid surface (`0..40pt`): the side
                // edges taper inward by `DOCK_SHELF_TOP_INSET` (10pt) at
                // `y = 0` and reach full width at `y = bevel_top`.
                let t_face = (y_points / bevel_top).clamp(0.0, 1.0);
                let inset = DOCK_SHELF_TOP_INSET * (1.0 - t_face);
                let dist_side = (x_points - inset).min(width_points - inset - x_points);
                if dist_side < -0.5 / ui_scale {
                    continue;
                }
                let edge_cov = ((dist_side + 0.5 / ui_scale) * ui_scale).clamp(0.0, 1.0);

                let base_alpha = 0.62 + 0.08 * t_face;
                let lum_below = 0.20 + 0.25 * spot;

                // Diagonal specular gloss line running from the bottom-left
                // of the upper face through `(width / 2, 21.3pt)` to the
                // top-right, dividing the brighter frosted upper-left pane
                // from the shaded lower-right pane.
                let gloss_y = 21.3 - 0.147 * (x_points - half_width);
                let gloss_mask = ((gloss_y - y_points + 0.4) / 0.8).clamp(0.0, 1.0);
                let gloss_boost = gloss_mask * (0.04 + 0.10 * spot);

                let lum = lum_below + gloss_boost;
                let mut r = lum * 0.98;
                let mut g = lum;
                let mut b = lum * 1.02;
                let mut a = base_alpha;

                // Crisp 1pt silver-white border along the back (top) edge
                // and down both slanted side edges of the trapezoid.
                let top_border = (1.0 - y_points / 1.1).clamp(0.0, 1.0);
                let side_border = (1.0 - dist_side.max(0.0) / 1.1).clamp(0.0, 1.0);
                let border = top_border.max(side_border);
                if border > 0.0 {
                    let b_alpha = border * (0.22 + 0.22 * spot);
                    r = r * (1.0 - b_alpha) + b_alpha;
                    g = g * (1.0 - b_alpha) + b_alpha;
                    b = b * (1.0 - b_alpha) + b_alpha;
                    a += b_alpha * (1.0 - a);
                }

                (r, g, b, a * edge_cov)
            } else {
                // 4pt vertical front bevel at the bottom of the shelf
                // (`40..44pt`), spanning the full width.
                let bevel_y = y_points - bevel_top;
                let mut lum = 0.30 + 0.32 * spot;
                if bevel_y < 0.8 {
                    lum += 0.05 * (1.0 - bevel_y / 0.8);
                } else if bevel_y > DOCK_SHELF_BEVEL_HEIGHT - 0.8 {
                    lum += 0.06 * ((bevel_y - (DOCK_SHELF_BEVEL_HEIGHT - 0.8)) / 0.8);
                }
                (lum * 0.98, lum, lum * 1.01, 0.72)
            };

            // Premultiply RGB by alpha for the compositor.
            let i = ((y * pixel_width + x) * 4) as usize;
            let a_clamped = a.clamp(0.0, 1.0);
            pixels[i] = ((r.clamp(0.0, 1.0) * a_clamped) * 255.0).round() as u8;
            pixels[i + 1] = ((g.clamp(0.0, 1.0) * a_clamped) * 255.0).round() as u8;
            pixels[i + 2] = ((b.clamp(0.0, 1.0) * a_clamped) * 255.0).round() as u8;
            pixels[i + 3] = (a_clamped * 255.0).round() as u8;
        }
    }

    let image = Image::from_pixels(pixel_width, pixel_height, pixels);
    let cg_image = cg_image::from_image(env, image);
    let ui_image: id = msg_class![env; UIImage imageWithCGImage:cg_image scale:(ui_scale as CGFloat)];
    release(env, cg_image);
    ui_image
}

/// Builds the faded, mirrored copy of a dock icon that sits under it, like
/// the reflection the classic iOS dock gave its icons in the glass.
///
/// The compositor has no layer masking, so the fade is baked into the pixels:
/// only the bottom part of the icon is mirrored and its alpha (including the
/// premultiplied colour channels) is ramped down towards the bottom edge.
fn make_dock_reflection_image(env: &mut Environment, icon: id) -> id {
    if icon == nil {
        return nil;
    }
    let cg_image_ref: cg_image::CGImageRef = msg![env; icon CGImage];
    if cg_image_ref.is_null() {
        return nil;
    }
    let (source_pixels, (width, height)) = {
        let image = cg_image::borrow_image(&env.objc, cg_image_ref);
        (image.pixels().to_vec(), image.dimensions())
    };
    if width == 0 || height == 0 {
        return nil;
    }

    let reflection_height =
        ((height as f32 * DOCK_REFLECTION_FRACTION).round() as u32).clamp(1, height);
    let sample_span = (height as f32 * DOCK_REFLECTION_SAMPLE_FRACTION).max(1.0);
    let mut pixels = vec![0u8; (width * reflection_height * 4) as usize];
    for y in 0..reflection_height {
        let t = y as f32 / reflection_height as f32;
        // Row 0 of the reflection mirrors the bottom row of the icon,
        // foreshortening the bottom `DOCK_REFLECTION_SAMPLE_FRACTION` of
        // the icon into the 22pt reflection on the tilted shelf.
        let source_offset = ((t * sample_span).round() as u32).min(height - 1);
        let source_y = height - 1 - source_offset;
        // A thin contact shadow along the very top of the reflection (`t < 0.06`)
        // separates the bottom edge of the icon from its reflection in the
        // glass shelf, as on iOS 6.
        let contact = (t / 0.06).clamp(0.35, 1.0);
        let fade = DOCK_REFLECTION_OPACITY * (1.0 - t).powf(1.15) * contact;
        let ghost_floor = 1.0 - DOCK_REFLECTION_CONTRAST;
        for x in 0..width {
            let src = ((source_y * width + x) * 4) as usize;
            let dst = ((y * width + x) * 4) as usize;
            // Source pixels are premultiplied, so undo that to get the colours
            // the icon actually shows.
            let source_alpha = source_pixels[src + 3] as f32 / 255.0;
            if source_alpha <= 0.0 {
                continue;
            }
            let mut lift = [0.0f32; 3];
            let mut luma = 0.0f32;
            for channel in 0..3 {
                let straight =
                    (source_pixels[src + channel] as f32 / 255.0 / source_alpha).min(1.0);
                luma += straight * [0.299, 0.587, 0.114][channel];
                lift[channel] = straight + (1.0 - straight) * DOCK_REFLECTION_LIFT;
            }
            // Dark pixels (the icon's body) fade out, bright ones (glyphs and
            // the gloss) are mirrored, like a real reflection in glass.
            let ghost = ghost_floor + DOCK_REFLECTION_CONTRAST * luma;
            let alpha = source_alpha * fade * ghost;
            for channel in 0..3 {
                pixels[dst + channel] = (lift[channel] * alpha * 255.0).round().min(255.0) as u8;
            }
            pixels[dst + 3] = (alpha * 255.0).round().min(255.0) as u8;
        }
    }

    let image = Image::from_pixels(width, reflection_height, pixels);
    let cg_image = cg_image::from_image(env, image);
    let scale: CGFloat = msg![env; icon scale];
    let ui_image: id = msg_class![env; UIImage imageWithCGImage:cg_image scale:scale];
    release(env, cg_image);
    ui_image
}

/// Helper to build a `CGRect` from its components.
fn rect(x: CGFloat, y: CGFloat, width: CGFloat, height: CGFloat) -> CGRect {
    CGRect {
        origin: CGPoint { x, y },
        size: CGSize { width, height },
    }
}

fn ui_color(env: &mut Environment, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat) -> id {
    let color: id = msg_class![env; UIColor colorWithRed:r green:g blue:b alpha:a];
    color
}

/// Creates a plain `UIView` with the given frame and background colour.
fn new_view(env: &mut Environment, frame: CGRect, bg: id) -> id {
    let view: id = msg_class![env; UIView alloc];
    let view: id = msg![env; view initWithFrame:frame];
    () = msg![env; view setBackgroundColor:bg];
    view
}

/// Creates a transparent `UILabel` with the given text and style.
fn new_label(
    env: &mut Environment,
    frame: CGRect,
    text: &str,
    font_size: CGFloat,
    bold: bool,
    text_color: id,
) -> id {
    let label: id = msg_class![env; UILabel alloc];
    let label: id = msg![env; label initWithFrame:frame];
    let ns_text = ns_string::from_rust_string(env, text.to_string());
    () = msg![env; label setText:ns_text];
    let font: id = if bold {
        msg_class![env; UIFont boldSystemFontOfSize:font_size]
    } else {
        msg_class![env; UIFont systemFontOfSize:font_size]
    };
    () = msg![env; label setFont:font];
    () = msg![env; label setTextColor:text_color];
    let clear: id = msg_class![env; UIColor clearColor];
    () = msg![env; label setBackgroundColor:clear];
    label
}

/// Truncates `text` with a trailing horizontal ellipsis (`…`) when its
/// rendered width in `font` exceeds `max_width`, matching the single-line
/// tail truncation used on the iOS 6 SpringBoard for long app names.
fn truncate_label_text(env: &mut Environment, text: &str, font: id, max_width: CGFloat) -> String {
    if max_width <= 0.0 || text.chars().count() <= 1 {
        return text.to_string();
    }
    let full_ns = ns_string::from_rust_string(env, text.to_string());
    let full_size: CGSize = msg![env; full_ns sizeWithFont:font];
    release(env, full_ns);
    if full_size.width <= max_width {
        return text.to_string();
    }
    let mut best = String::new();
    let mut prefix = String::new();
    for ch in text.chars() {
        prefix.push(ch);
        let candidate = format!("{}…", prefix);
        let cand_ns = ns_string::from_rust_string(env, candidate.clone());
        let cand_size: CGSize = msg![env; cand_ns sizeWithFont:font];
        release(env, cand_ns);
        if cand_size.width > max_width {
            break;
        }
        best = candidate;
    }
    if best.is_empty() {
        text.to_string()
    } else {
        best
    }
}

fn set_view_x(env: &mut Environment, view: id, x: CGFloat) {
    let mut frame: CGRect = msg![env; view frame];
    frame.origin.x = x;
    () = msg![env; view setFrame:frame];
}

fn lerp_f(a: CGFloat, b: CGFloat, t: CGFloat) -> CGFloat {
    a + (b - a) * t
}

fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out_cubic(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Duration of the iOS 4-style radial icon fly-in when the picker opens.
const HOME_UNLOCK_DURATION: Duration = Duration::from_millis(600);
/// Initial scale of each icon and label at the start of the unlock fly-in.
const HOME_UNLOCK_START_SCALE: CGFloat = 1.65;
/// Fraction of the unlock duration by which the outermost corner icons are
/// staggered behind the innermost icons.
const HOME_UNLOCK_MAX_STAGGER: f64 = 0.22;
/// Base off-screen push distance as a fraction of the longer screen dimension,
/// ensuring even the innermost cells start outside the screen bounds.
const HOME_UNLOCK_BASE_PUSH_FACTOR: CGFloat = 0.55;
/// Extra radial distance multiplier applied to each cell's offset from the
/// grid center so outer rows/columns stay separated from inner ones in flight.
const HOME_UNLOCK_RADIAL_MULT: CGFloat = 1.85;
/// Duration of the page slide after a swipe or arrow-key press.
const PAGE_SLIDE_DURATION: Duration = Duration::from_millis(320);
/// Duration of the "app icon zooms to the middle, screen fades to black"
/// animation played when an app is picked.
/// Duration of the icon's move to the middle of the screen.
const APP_LAUNCH_MOVE_DURATION: Duration = Duration::from_millis(600);
/// How long the icon rests in the middle before it dissolves.
const APP_LAUNCH_CENTER_HOLD_DURATION: Duration = Duration::from_millis(400);
/// Duration of the dissolve of the icon into the black screen.
const APP_LAUNCH_DISSOLVE_DURATION: Duration = Duration::from_millis(500);
/// How long the black screen stays up before the app takes over.
const APP_LAUNCH_BLACK_HOLD_DURATION: Duration = Duration::from_millis(250);
/// Side length of the app icon at the centre of the launch animation.
const APP_LAUNCH_ICON_SIZE: CGFloat = 120.0;
/// How long an app icon must be held down before its delete dialog opens.
const APP_LONG_PRESS_DURATION: Duration = Duration::from_millis(500);

/// Runs the main run loop for `duration`, calling `step` with the linear
/// progress (0.0 to 1.0) before every iteration. Taps delivered while the
/// animation runs are dropped, because they would land on moving views.
fn animate_for(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    duration: Duration,
    mut step: impl FnMut(&mut Environment, f64),
) {
    let start = Instant::now();
    loop {
        let t = (start.elapsed().as_secs_f64() / duration.as_secs_f64()).min(1.0);
        step(env, t);
        run_run_loop_single_iteration(env, run_loop);
        let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host_obj.icon_tapped = nil;
        host_obj.icon_touch_down = nil;
        if t >= 1.0 {
            break;
        }
    }
}

/// Precomputed trajectory of one icon-grid cell for the iOS 4-style home
/// screen unlock animation.
#[derive(Clone, Copy, Debug)]
struct UnlockCellTarget {
    /// Initial X displacement (off-screen) relative to the resting slot.
    start_dx: CGFloat,
    /// Initial Y displacement (off-screen) relative to the resting slot.
    start_dy: CGFloat,
    /// Resting vertical distance from the icon center to its label center,
    /// so the label stays attached below the scaled icon during flight.
    label_offset_y: CGFloat,
    /// Normalized radial distance from the grid center (`0.0..=1.0`), used
    /// to stagger outer icons slightly behind inner ones.
    norm_dist: f64,
}

fn compute_unlock_cell_targets(
    icon_centers: &[CGPoint],
    label_offsets_y: &[CGFloat],
    screen_size: CGSize,
) -> Vec<UnlockCellTarget> {
    if icon_centers.is_empty() {
        return Vec::new();
    }
    let mut min_x = icon_centers[0].x;
    let mut max_x = icon_centers[0].x;
    let mut min_y = icon_centers[0].y;
    let mut max_y = icon_centers[0].y;
    for c in icon_centers {
        min_x = min_x.min(c.x);
        max_x = max_x.max(c.x);
        min_y = min_y.min(c.y);
        max_y = max_y.max(c.y);
    }
    let grid_center = CGPoint {
        x: (min_x + max_x) / 2.0,
        y: (min_y + max_y) / 2.0,
    };

    let mut max_dist: CGFloat = 0.0;
    let mut raw: Vec<(CGFloat, CGFloat, CGFloat)> = Vec::with_capacity(icon_centers.len());
    for c in icon_centers {
        let vx = c.x - grid_center.x;
        let vy = c.y - grid_center.y;
        let dist = (vx * vx + vy * vy).sqrt();
        max_dist = max_dist.max(dist);
        raw.push((vx, vy, dist));
    }

    let base_push = screen_size.width.max(screen_size.height) * HOME_UNLOCK_BASE_PUSH_FACTOR;
    raw.into_iter()
        .zip(label_offsets_y.iter().copied())
        .map(|((vx, vy, dist), label_offset_y)| {
            let (ux, uy) = if dist > 1e-3 {
                (vx / dist, vy / dist)
            } else {
                (0.0, -1.0)
            };
            let start_dx = ux * base_push + vx * HOME_UNLOCK_RADIAL_MULT;
            let start_dy = uy * base_push + vy * HOME_UNLOCK_RADIAL_MULT;
            let norm_dist = if max_dist > 1e-3 {
                (dist / max_dist) as f64
            } else {
                0.0
            };
            UnlockCellTarget {
                start_dx,
                start_dy,
                label_offset_y,
                norm_dist,
            }
        })
        .collect()
}

/// Returns `(dx, dy, label_dy, scale, alpha)` for `target` at global
/// animation progress `t` (`0.0..=1.0`).
fn unlock_cell_state_at(
    target: &UnlockCellTarget,
    t: f64,
) -> (CGFloat, CGFloat, CGFloat, CGFloat, CGFloat) {
    let t = t.clamp(0.0, 1.0);
    let delay = target.norm_dist * HOME_UNLOCK_MAX_STAGGER;
    let span = (1.0 - HOME_UNLOCK_MAX_STAGGER).max(1e-6);
    let local_t = ((t - delay) / span).clamp(0.0, 1.0);
    let p = ease_out_cubic(local_t) as CGFloat;
    let rem = 1.0 - p;
    let dx = target.start_dx * rem;
    let dy = target.start_dy * rem;
    let scale = lerp_f(HOME_UNLOCK_START_SCALE, 1.0, p);
    let label_dy = dy + target.label_offset_y * (scale - 1.0);
    let alpha = (local_t * 2.0).min(1.0) as CGFloat;
    (dx, dy, label_dy, scale, alpha)
}

fn apply_unlock_step(
    env: &mut Environment,
    cells: &[(id, id)],
    targets: &[UnlockCellTarget],
    wallpaper: Option<id>,
    chrome_views: &[id],
    t: f64,
) {
    let chrome_alpha = ease_out_cubic(t.clamp(0.0, 1.0)) as CGFloat;
    if let Some(wallpaper) = wallpaper {
        () = msg![env; wallpaper setAlpha:chrome_alpha];
    }
    for &view in chrome_views {
        () = msg![env; view setAlpha:chrome_alpha];
    }

    for (&(icon_button, label), target) in cells.iter().zip(targets.iter()) {
        let (dx, dy, label_dy, scale, alpha) = unlock_cell_state_at(target, t);
        let icon_transform = CGAffineTransform::make_scale(scale, scale)
            .concat(CGAffineTransform::make_translation(dx, dy));
        let label_transform = CGAffineTransform::make_scale(scale, scale)
            .concat(CGAffineTransform::make_translation(dx, label_dy));
        () = msg![env; icon_button setTransform:icon_transform];
        () = msg![env; icon_button setAlpha:alpha];
        () = msg![env; label setTransform:label_transform];
        () = msg![env; label setAlpha:alpha];
    }
}

/// Plays the iOS 4-style home screen unlock animation when the picker opens:
/// app icons and their labels fly in radially from outside the screen into
/// their grid slots, with inner icons leading and outer corners settling
/// right after.
#[allow(clippy::too_many_arguments)]
fn play_home_screen_unlock_animation(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    grid: &IconGridStuff,
    screen_size: CGSize,
    wallpaper: Option<id>,
    chrome_views: &[id],
) {
    let cells = grid.containers[grid.visible].cells.clone();
    let mut icon_centers = Vec::with_capacity(cells.len());
    let mut label_offsets_y = Vec::with_capacity(cells.len());
    for &(icon_button, label) in &cells {
        let icon_frame: CGRect = msg![env; icon_button frame];
        let label_frame: CGRect = msg![env; label frame];
        let icon_center = CGPoint {
            x: icon_frame.origin.x + icon_frame.size.width / 2.0,
            y: icon_frame.origin.y + icon_frame.size.height / 2.0,
        };
        let label_center_y = label_frame.origin.y + label_frame.size.height / 2.0;
        icon_centers.push(icon_center);
        label_offsets_y.push(label_center_y - icon_center.y);
    }
    let targets = compute_unlock_cell_targets(&icon_centers, &label_offsets_y, screen_size);

    // Render the initial off-screen state once before starting the timer so
    // first-frame texture creation doesn't eat into the animation duration.
    apply_unlock_step(env, &cells, &targets, wallpaper, chrome_views, 0.0);
    run_run_loop_single_iteration(env, run_loop);
    {
        let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host_obj.icon_tapped = nil;
        host_obj.icon_touch_down = nil;
    }

    animate_for(
        env,
        run_loop,
        delegate,
        HOME_UNLOCK_DURATION,
        |env, t| {
            apply_unlock_step(env, &cells, &targets, wallpaper, chrome_views, t);
        },
    );

    if let Some(wallpaper) = wallpaper {
        () = msg![env; wallpaper setAlpha:(1.0 as CGFloat)];
    }
    for &view in chrome_views {
        () = msg![env; view setAlpha:(1.0 as CGFloat)];
    }
    for &(icon_button, label) in &cells {
        () = msg![env; icon_button setTransform:CGAffineTransformIdentity];
        () = msg![env; icon_button setAlpha:(1.0 as CGFloat)];
        () = msg![env; label setTransform:CGAffineTransformIdentity];
        () = msg![env; label setAlpha:(1.0 as CGFloat)];
    }
}

/// Plays the iOS-style launch animation: the tapped icon travels to the middle
/// of the screen while the screen fades to black. The app then starts on top.
fn play_app_launch_animation(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    main_view: id,
    screen_size: CGSize,
    icon_frame: CGRect,
    icon: id,
) {
    let black: id = msg_class![env; UIColor blackColor];
    let overlay = new_view(
        env,
        rect(0.0, 0.0, screen_size.width, screen_size.height),
        black,
    );
    () = msg![env; overlay setAlpha:(0.0 as CGFloat)];
    () = msg![env; main_view addSubview:overlay];

    let icon_view: id = msg_class![env; UIImageView alloc];
    let icon_view: id = msg![env; icon_view initWithImage:icon];
    () = msg![env; icon_view setFrame:icon_frame];
    () = msg![env; main_view addSubview:icon_view];

    let target_x = (screen_size.width - APP_LAUNCH_ICON_SIZE) / 2.0;
    let target_y = (screen_size.height - APP_LAUNCH_ICON_SIZE) / 2.0;
    // 1. The icon travels to the middle of the screen and grows.
    animate_for(
        env,
        run_loop,
        delegate,
        APP_LAUNCH_MOVE_DURATION,
        |env, t| {
            let p = ease_in_out_cubic(t.min(1.0)) as CGFloat;
            let frame = rect(
                lerp_f(icon_frame.origin.x, target_x, p),
                lerp_f(icon_frame.origin.y, target_y, p),
                lerp_f(icon_frame.size.width, APP_LAUNCH_ICON_SIZE, p),
                lerp_f(icon_frame.size.height, APP_LAUNCH_ICON_SIZE, p),
            );
            () = msg![env; icon_view setFrame:frame];
            // The black background fades in behind the moving icon.
            () = msg![env; overlay setAlpha:(p as CGFloat)];
        },
    );
    // 2. The icon rests in the middle for a moment.
    animate_for(
        env,
        run_loop,
        delegate,
        APP_LAUNCH_CENTER_HOLD_DURATION,
        |_env, _t| {},
    );
    // 3. The icon dissolves into the black background.
    animate_for(
        env,
        run_loop,
        delegate,
        APP_LAUNCH_DISSOLVE_DURATION,
        |env, t| {
            let p = ease_in_out_cubic(t.min(1.0));
            () = msg![env; icon_view setAlpha:((1.0 - p) as CGFloat)];
        },
    );
    // 4. Hold on the black screen before the app takes over.
    animate_for(
        env,
        run_loop,
        delegate,
        APP_LAUNCH_BLACK_HOLD_DURATION,
        |_env, _t| {},
    );
}

/// Slides the icon grid to `new_page`. `direction` is +1.0 when moving to a
/// later page (the new page comes in from the right) and -1.0 for an earlier
/// one. The two page containers swap roles at the end.
fn slide_to_page(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    grid: &mut IconGridStuff,
    apps: &mut [AppInfo],
    new_page: usize,
    direction: CGFloat,
) {
    let front = grid.visible;
    let back = front ^ 1;
    let width = grid.screen_width;
    update_icon_grid(env, grid, apps, new_page, back);

    let front_view = grid.containers[front].view;
    let back_view = grid.containers[back].view;
    set_view_x(env, back_view, direction * width);
    () = msg![env; back_view setHidden:false];

    animate_for(env, run_loop, delegate, PAGE_SLIDE_DURATION, |env, t| {
        let p = classic::spring(t) as CGFloat;
        set_view_x(env, front_view, -direction * width * p);
        set_view_x(env, back_view, direction * width * (1.0 - p));
    });

    set_view_x(env, front_view, 0.0);
    () = msg![env; front_view setHidden:true];
    grid.visible = back;
}

/// Returns `(scale, alpha)` at progress `t` (`0.0..=1.0`) for the centered
/// pop-in (`open == true`) or pop-out (`open == false`) animation shared by
/// the Delete dialog and the Settings screen.
fn pop_dialog_state_at(t: f64, open: bool) -> (CGFloat, CGFloat) {
    let t = t.clamp(0.0, 1.0);
    let visible = if open {
        classic::spring(t)
    } else {
        1.0 - classic::spring(t)
    };
    let scale = DELETE_DIALOG_START_SCALE + (1.0 - DELETE_DIALOG_START_SCALE) * visible;
    (scale as CGFloat, visible as CGFloat)
}

/// Hides or restores Settings scroll rows that sit outside `main_view` while
/// `main_view` is scaled below full size, since the compositor does not clip
/// `UIScrollView` children to its bounds.
fn set_offscreen_scroll_items_hidden(
    env: &mut Environment,
    settings: &SettingsStuff,
    hide_offscreen: bool,
) {
    if !hide_offscreen {
        for &(view, _, _) in &settings.pages[settings.active_page].items {
            () = msg![env; view setHidden:false];
        }
        return;
    }
    let scroll_view = settings.scroll_view;
    let offset: CGPoint = msg![env; scroll_view contentOffset];
    let offset_y = offset.y;
    let top_limit = settings.scroll_origin_y;
    let bottom_limit = settings.full_height - 20.0;
    for &(view, top_y, bottom_y) in &settings.pages[settings.active_page].items {
        let top_in_settings = settings.scroll_origin_y + top_y - offset_y;
        let bottom_in_settings = settings.scroll_origin_y + bottom_y - offset_y;
        let offscreen = bottom_in_settings <= top_limit || top_in_settings >= bottom_limit;
        () = msg![env; view setHidden:offscreen];
    }
}

/// Opens the Settings screen with the same centered pop-in animation as
/// [show_delete_dialog]: the screen dims while the view grows from the center
/// and fades in over [DELETE_DIALOG_APPEAR_DURATION].
fn show_settings_screen(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    settings: &SettingsStuff,
) {
    let dimmer = settings.dimmer;
    let settings_view = settings.main_view;
    let (start_scale, _) = pop_dialog_state_at(0.0, true);
    let initial_transform = CGAffineTransform::make_scale(start_scale, start_scale);
    () = msg![env; dimmer setAlpha:(0.0 as CGFloat)];
    () = msg![env; dimmer setHidden:false];
    () = msg![env; settings_view setTransform:initial_transform];
    () = msg![env; settings_view setAlpha:(0.0 as CGFloat)];
    () = msg![env; settings_view setHidden:false];

    // Render one invisible frame before starting the timer so first-time
    // texture creation for Settings rows doesn't eat into the pop-in duration.
    run_run_loop_single_iteration(env, run_loop);
    {
        let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host_obj.icon_tapped = nil;
        host_obj.icon_touch_down = nil;
        host_obj.settings_show = false;
        host_obj.settings_hide = false;
    }

    set_offscreen_scroll_items_hidden(env, settings, true);
    animate_for(
        env,
        run_loop,
        delegate,
        DELETE_DIALOG_APPEAR_DURATION,
        |env, t| {
            let (scale, alpha) = pop_dialog_state_at(t, true);
            let transform = CGAffineTransform::make_scale(scale, scale);
            () = msg![env; settings_view setTransform:transform];
            () = msg![env; settings_view setAlpha:alpha];
            () = msg![env; dimmer setAlpha:alpha];
        },
    );
    () = msg![env; settings_view setTransform:CGAffineTransformIdentity];
    () = msg![env; settings_view setAlpha:(1.0 as CGFloat)];
    () = msg![env; dimmer setHidden:true];
    set_offscreen_scroll_items_hidden(env, settings, false);
    {
        let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host_obj.settings_show = false;
        host_obj.settings_hide = false;
    }
}

/// Closes the Settings screen with the same centered pop-out animation as
/// [hide_delete_dialog].
fn hide_settings_screen(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    settings: &SettingsStuff,
) {
    let dimmer = settings.dimmer;
    let settings_view = settings.main_view;
    () = msg![env; dimmer setAlpha:(1.0 as CGFloat)];
    () = msg![env; dimmer setHidden:false];
    set_offscreen_scroll_items_hidden(env, settings, true);

    animate_for(
        env,
        run_loop,
        delegate,
        DELETE_DIALOG_DISAPPEAR_DURATION,
        |env, t| {
            let (scale, alpha) = pop_dialog_state_at(t, false);
            let transform = CGAffineTransform::make_scale(scale, scale);
            () = msg![env; settings_view setTransform:transform];
            () = msg![env; settings_view setAlpha:alpha];
            () = msg![env; dimmer setAlpha:alpha];
        },
    );
    () = msg![env; dimmer setHidden:true];
    () = msg![env; settings_view setHidden:true];
    () = msg![env; settings_view setTransform:CGAffineTransformIdentity];
    () = msg![env; settings_view setAlpha:(1.0 as CGFloat)];
    set_offscreen_scroll_items_hidden(env, settings, false);
    {
        let host_obj = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
        host_obj.settings_show = false;
        host_obj.settings_hide = false;
    }
}

/// Loads a flat monochrome dock icon, applying the same rounded mask and
/// subtle gloss as the original gray picker icons.
fn make_dock_asset_icon(env: &mut Environment, bytes: &[u8]) -> id {
    let mut image = Image::from_bytes(bytes).unwrap();
    image.round_icon_corners(/* add_sheen: */ true);
    let cg_image = cg_image::from_image(env, image);
    let ui_image: id = msg_class![env; UIImage imageWithCGImage:cg_image];
    release(env, cg_image);
    ui_image
}

fn make_settings_app_icon(env: &mut Environment) -> id {
    let bytes: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/res/settings_icon.png"));
    make_dock_asset_icon(env, bytes)
}

fn make_browse_app_icon(env: &mut Environment) -> id {
    let bytes: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/res/browse_icon.png"));
    make_dock_asset_icon(env, bytes)
}

/// Blue for the selected segment, light grey for the others (iOS style).
fn update_segment_buttons(env: &mut Environment, buttons: &[id], selected_idx: usize) {
    for (idx, &button) in buttons.iter().enumerate() {
        let selected = idx == selected_idx;
        () = msg![env; button setSelected:selected];
        let title_color: id = if selected { msg_class![env; UIColor whiteColor] }
            else { classic::rgb(env, classic::HEADER) };
        let label: id = msg![env; button titleLabel];
        classic::etch(env, label, !selected);
        () = msg![env; button setTitleColor:title_color forState:UIControlStateNormal];
    }
}

fn update_scale_hack_buttons(env: &mut Environment, buttons: &[id], value: Option<NonZeroU32>) {
    update_segment_buttons(env, buttons, value.map_or(0, |v| v.get() as usize));
}

fn update_orientation_buttons(
    env: &mut Environment,
    buttons: &[id],
    value: Option<DeviceOrientation>,
) {
    update_segment_buttons(
        env,
        buttons,
        value.map_or(0, |v| match v {
            DeviceOrientation::LandscapeLeft => 1,
            DeviceOrientation::LandscapeRight => 2,
            DeviceOrientation::PortraitUpsideDown => 3,
            _ => panic!(),
        }),
    );
}

fn update_fps_limit_buttons(env: &mut Environment, buttons: &[id], value: Option<FpsLimit>) {
    update_segment_buttons(env, buttons, value.map_or(0, |v| v.segment_index()));
}

fn update_performance_overlay_buttons(
    env: &mut Environment,
    mode_buttons: &[id],
    corner_buttons: &[id],
    mode: PerformanceOverlayMode,
    corner: PerformanceOverlayCorner,
) {
    update_segment_buttons(
        env,
        mode_buttons,
        match mode {
            PerformanceOverlayMode::Full => 0,
            PerformanceOverlayMode::Minimal => 1,
            PerformanceOverlayMode::TitleBar => 2,
        },
    );
    update_segment_buttons(
        env,
        corner_buttons,
        match corner {
            PerformanceOverlayCorner::TopLeft => 0,
            PerformanceOverlayCorner::TopRight => 1,
            PerformanceOverlayCorner::BottomRight => 2,
            PerformanceOverlayCorner::BottomLeft => 3,
        },
    );
}

/// Creates a horizontal row of segment-style buttons inside `parent`.
fn make_segment_buttons(
    env: &mut Environment,
    delegate: id,
    parent: id,
    frame: CGRect,
    buttons: &[(Text, &'static str)],
    localized: &mut LocalizedViews,
) -> Vec<id> {
    // "Default" is a long word in many languages, and next to it there are
    // only numbers and symbols.
    let share = |title| if matches!(title, Text::Default) { 1.6 } else { 1.0 };
    let shares: CGFloat = buttons.iter().map(|&(title, _)| share(title)).sum();
    let mut x = frame.origin.x;
    let mut result = Vec::new();
    for &(title, selector) in buttons {
        let button_width = frame.size.width * share(title) / shares;
        let button_frame = rect(x, frame.origin.y, button_width, frame.size.height);
        x += button_width;
        let button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
        () = msg![env; button setFrame:button_frame];
        localized.button(button, title);
        // FIXME: manually calling layoutSubviews shouldn't be needed?
        () = msg![env; button layoutSubviews];
        let label: id = msg![env; button titleLabel];
        let font: id = msg_class![env; UIFont systemFontOfSize:(13.0 as CGFloat)];
        () = msg![env; label setFont:font];
        let sides = UIEdgeInsets { top: 0.0, left: 3.0, bottom: 0.0, right: 3.0 };
        () = msg![env; button setContentEdgeInsets:sides];
        classic::button(env, button, classic::Finish::Silver, 4.0);
        let selector = env.objc.lookup_selector_or_register(selector, &mut env.mem);
        () = msg![env; button addTarget:delegate
                                 action:selector
                       forControlEvents:UIControlEventTouchUpInside];
        () = msg![env; parent addSubview:button];
        result.push(button);
    }
    result
}

/// One row of the settings screen.
#[derive(Clone, Copy)]
enum SettingsRow {
    /// A label with a row of segment buttons below it.
    Segmented(Text, &'static [(Text, &'static str)]),
    /// The "Device model" row (its dropdown is a root-level overlay).
    DeviceDropdown,
    /// The "Language" row (its dropdown is a root-level overlay).
    LanguageDropdown,
    UiLanguageDropdown,
    LogFilterDropdown,
    /// The date that apps see.
    DateDropdown,
    /// The "RAM Limiter" row (its dropdown is a root-level overlay).
    MemoryLimitDropdown,
    /// Label and switch: (label, selector, initial state, enabled).
    Toggle(Text, &'static str, bool, bool),
    /// Navigation row with an optional Settings page index as its button tag.
    Navigation(Text, Text, &'static str, Option<usize>),
}

const SETTINGS_NAV_BAR_HEIGHT: CGFloat = 44.0;
const SETTINGS_GROUP_INSET: CGFloat = 10.0;
const SETTINGS_ROW_SIDE_INSET: CGFloat = 10.0;
const SETTINGS_ROW_HEIGHT: CGFloat = 44.0;
const SETTINGS_SEGMENT_ROW_HEIGHT: CGFloat = 71.0;
/// Width of the dropdown lists (list plus scrollbar).
const SETTINGS_DROPDOWN_MENU_WIDTH: CGFloat = 280.0;

fn settings_row_height(row: &SettingsRow) -> CGFloat {
    match row {
        SettingsRow::Segmented(..) => SETTINGS_SEGMENT_ROW_HEIGHT,
        _ => SETTINGS_ROW_HEIGHT,
    }
}

struct SettingsPage {
    title: id,
    /// Direct scroll view children, with their top and bottom positions.
    items: Vec<(id, CGFloat, CGFloat)>,
    content_height: CGFloat,
}

/// The views of the Settings screen that the event loop needs to update.
struct SettingsStuff {
    /// Dims the picker behind the Settings screen while it pops in or out.
    dimmer: id,
    /// Full-screen settings view (hidden until the Settings tile is tapped).
    main_view: id,
    /// Scrollable list of grouped rows below the navigation bar.
    scroll_view: id,
    pages: Vec<SettingsPage>,
    active_page: usize,
    landing_offset: CGFloat,
    back_button: id,
    /// Total height of `main_view`, including the status bar strip.
    full_height: CGFloat,
    /// Vertical origin of `scroll_view` inside `main_view`.
    scroll_origin_y: CGFloat,
    scale_hack_buttons: [id; 5],
    orientation_buttons: [id; 4],
    fps_limit_buttons: [id; 5],
    overlay_mode_buttons: Vec<id>,
    overlay_corner_buttons: Vec<id>,
    /// The "Device model" dropdown.
    device_dropdown: SettingsDropdown,
    /// The "Language" dropdown.
    language_dropdown: SettingsDropdown,
    ui_language_dropdown: Option<SettingsDropdown>,
    log_filter_dropdown: SettingsDropdown,
    date_dropdown: SettingsDropdown,
    /// The "RAM Limiter" dropdown.
    memory_limit_dropdown: SettingsDropdown,
}

impl SettingsPage {
    fn set_hidden(&self, env: &mut Environment, hidden: bool) {
        () = msg![env; (self.title) setHidden:hidden];
        for &(view, _, _) in &self.items {
            () = msg![env; view setHidden:hidden];
        }
    }

    fn slide(&self, env: &mut Environment, x: CGFloat, y: CGFloat, visibility: CGFloat) {
        let transform = CGAffineTransform::make_translation(x, y);
        for &(view, _, _) in &self.items {
            () = msg![env; view setTransform:transform];
        }
        let title_shift = CGAffineTransform::make_translation(x * 0.18, 0.0);
        () = msg![env; (self.title) setTransform:title_shift];
        () = msg![env; (self.title) setAlpha:visibility];
    }
}

impl SettingsStuff {
    fn select_page(&mut self, env: &mut Environment, index: usize, animation: Option<(id, id)>) {
        let Some(page) = self.pages.get(index) else {
            return;
        };
        let old_page = &self.pages[self.active_page];
        let scroll = self.scroll_view;
        let bounds: CGRect = msg![env; scroll bounds];
        let previous: CGPoint = msg![env; scroll contentOffset];
        if animation.is_none() {
            self.landing_offset = 0.0;
        } else if self.active_page == 0 {
            self.landing_offset = previous.y.clamp(
                0.0,
                (old_page.content_height - bounds.size.height).max(0.0),
            );
        }
        let size = CGSize {
            width: bounds.size.width,
            height: page.content_height,
        };
        let y = if index == 0 { self.landing_offset } else { 0.0 };
        () = msg![env; scroll setContentSize:size];
        () = msg![env; scroll setContentOffset:(CGPoint { x: 0.0, y })];
        () = msg![env; (self.back_button) setHidden:(index == 0)];

        if index != self.active_page {
            page.set_hidden(env, false);
            if let Some((run_loop, delegate)) = animation {
                // Both pages share one scroll view. Compensate for its new
                // offset so returning from a scrolled page doesn't jump.
                let dx = if index == 0 { -size.width } else { size.width };
                () = msg![env; scroll setUserInteractionEnabled:false];
                animate_for(env, run_loop, delegate, Duration::from_millis(280), |env, t| {
                    let p = ease_out_cubic(t) as CGFloat;
                    old_page.slide(env, -dx * p, y - previous.y, 1.0 - p);
                    page.slide(env, dx * (1.0 - p), 0.0, p);
                });
                () = msg![env; scroll setUserInteractionEnabled:true];
                old_page.slide(env, 0.0, 0.0, 1.0);
            }
            old_page.set_hidden(env, true);
            self.active_page = index;
        }
    }
}

/// The views of one settings dropdown: a button in a settings row, and a list
/// that opens over the whole Settings screen when the button is tapped.
struct SettingsDropdown {
    /// The button in the settings row. Its title shows the selection.
    button: id,
    /// The list (hidden until the button is tapped).
    menu: id,
    /// Dims the screen behind the open list; tapping it closes the list.
    dimmer: id,
    /// One button per choice, in the order of the spec's entries.
    items: Vec<id>,
    /// The scrollbar thumb shown alongside the list, or `nil` when all the
    /// entries fit and the list needs no scrollbar.
    thumb: id,
    /// Width of the list itself, excluding the scrollbar (if there is one).
    list_width: CGFloat,
}

/// What a settings dropdown offers, and which delegate selectors its buttons
/// call (the `&'static str` names are looked up when the views are built).
struct DropdownSpec {
    /// `(title, tag)` for each choice, in display order.
    entries: Vec<(String, NSInteger)>,
    toggle_selector: &'static str,
    item_selector: &'static str,
    scroll_selector: Option<&'static str>,
}

/// The state that the picker keeps for one settings dropdown.
#[derive(Default)]
struct DropdownState {
    /// The tag of the chosen entry, or `None` for the default.
    selected: Option<i32>,
    /// Whether the list is currently open.
    open: bool,
    /// Index of the first visible entry in the list.
    scroll: isize,
}

fn set_dropdown_open(env: &mut Environment, menu: id, dimmer: id, open: bool) {
    () = msg![env; menu setHidden:(!open)];
    () = msg![env; dimmer setHidden:(!open)];
}

/// Makes the dropdown match `state`: the list open or closed, the selection
/// highlighted, the list scrolled, and the button titled with `label`.
fn refresh_dropdown(
    env: &mut Environment,
    dropdown: &SettingsDropdown,
    label: &str,
    state: &DropdownState,
) {
    set_dropdown_open(env, dropdown.menu, dropdown.dimmer, state.open);
    update_dropdown_menu(
        env,
        &dropdown.items,
        dropdown.thumb,
        state.selected,
        state.scroll,
        dropdown.list_width,
    );
    set_picker_button_title(env, dropdown.button, label);
}

fn refresh_ui_language_dropdown(
    env: &mut Environment,
    settings: &SettingsStuff,
    language: Language,
    preference: LanguagePreference,
    state: &DropdownState,
) {
    if let Some(dropdown) = &settings.ui_language_dropdown {
        refresh_dropdown(env, dropdown, language.text(preference.title()), state);
    }
}

fn log_filter_title(language: Language, mode: crate::log::LogFilter) -> &'static str {
    if mode == crate::log::LogFilter::Default {
        language.text(Text::Default)
    } else {
        mode.title()
    }
}

fn refresh_log_filter_dropdown(
    env: &mut Environment,
    settings: &SettingsStuff,
    language: Language,
    mode: crate::log::LogFilter,
    state: &DropdownState,
) {
    refresh_dropdown(env, &settings.log_filter_dropdown, log_filter_title(language, mode), state);
    let button = settings.log_filter_dropdown.button;
    let label: id = msg![env; button titleLabel];
    if mode == crate::log::LogFilter::UndefinedInstruction {
        let font: id = msg_class![env; UIFont systemFontOfSize:(11.0 as CGFloat)];
        () = msg![env; label setFont:font];
    } else {
        let font: id = msg_class![env; UIFont systemFontOfSize:(16.0 as CGFloat)];
        () = msg![env; label setFont:font];
        localization::fit_arabic_label(env, label, log_filter_title(language, mode));
    }
}

fn set_picker_button_title(env: &mut Environment, button: id, title: &str) {
    let text = ns_string::from_rust_string(env, title.to_owned());
    () = msg![env; button setTitle:text forState:UIControlStateNormal];
    release(env, text);
    let label: id = msg![env; button titleLabel];
    localization::fit_arabic_label(env, label, title);
}

fn update_dropdown_titles(env: &mut Environment, dropdown: &SettingsDropdown, spec: DropdownSpec) {
    for (&button, (title, _)) in dropdown.items.iter().zip(spec.entries) {
        set_picker_button_title(env, button, &title);
    }
}

/// The largest scroll offset for a list of `item_count` entries.
fn dropdown_max_scroll(item_count: usize) -> isize {
    (item_count as isize - DEVICE_MENU_VISIBLE_ITEMS as isize).max(0)
}

/// Remember where the finger on an icon is.
fn note_icon_touch(env: &mut Environment, delegate: id, icon: id, event: id) {
    let touches: id = msg![env; event touchesForView:icon];
    let touch: id = msg![env; touches anyObject];
    if touch == nil {
        return;
    }
    let view = env
        .objc
        .borrow::<AppPickerDelegateHostObject>(delegate)
        .picker_view;
    let point: CGPoint = msg![env; touch locationInView:view];
    env.objc
        .borrow_mut::<AppPickerDelegateHostObject>(delegate)
        .icon_touch_point = point;
}

fn dropdown_scroll_position(env: &mut Environment, sender: id, event: id) -> Option<CGFloat> {
    let touches: id = msg![env; event touchesForView:sender];
    let touch: id = msg![env; touches anyObject];
    (touch != nil).then(|| {
        let point: CGPoint = msg![env; touch locationInView:sender];
        point.y
    })
}

fn dropdown_scroll_at(position: CGFloat, item_count: usize) -> isize {
    let travel = (DEVICE_MENU_VISIBLE_ITEMS as CGFloat) * DEVICE_MENU_ITEM_HEIGHT - 54.0;
    (((position - 27.0) / travel) * dropdown_max_scroll(item_count) as CGFloat)
        .round()
        .clamp(0.0, dropdown_max_scroll(item_count) as CGFloat) as isize
}

/// Builds the Settings screen: a navigation bar with a "Done" button, and a
/// scrollable list of grouped sections in the style of the iOS Settings app.
fn setup_settings(
    env: &mut Environment,
    delegate: id,
    super_view: id,
    app_frame: CGRect,
    picker_settings: &PickerSettings,
    show_fps: bool,
    gles_native_switch_enabled: bool,
    show_fullscreen_row: bool,
    localized: &mut LocalizedViews,
    language: Language,
) -> SettingsStuff {
    let width = app_frame.size.width;
    let height = app_frame.size.height;
    // The Settings screen covers the whole window, including the status bar
    // strip above the application frame. Nothing is clipped by the emulator,
    // so scrolled content must not be able to show up in that strip.
    let status_offset = app_frame.origin.y;
    let full_height = height + status_offset;
    let full_frame = rect(0.0, -status_offset, width, full_height);

    let dim_color = ui_color(env, 0.0, 0.0, 0.0, 0.4);
    let dimmer = new_view(env, full_frame, dim_color);
    () = msg![env; dimmer setHidden:true];
    () = msg![env; super_view addSubview:dimmer];

    let grouped_bg = classic::rgb(env, [211, 215, 224]);
    let settings_view = new_view(env, full_frame, grouped_bg);
    () = msg![env; settings_view setHidden:true];
    () = msg![env; super_view addSubview:settings_view];
    classic::stripes(env, settings_view, full_frame.size);

    let clear: id = msg_class![env; UIColor clearColor];
    let black: id = msg_class![env; UIColor blackColor];
    let white: id = msg_class![env; UIColor whiteColor];
    let gray_text = classic::rgb(env, classic::HEADER);
    let inner_width = width - 2.0 * SETTINGS_GROUP_INSET;
    let art = settings_list::SettingsArt::new(env, inner_width);
    let switch_images = classic::SwitchImages::new(env);
    let status_color = classic::rgb(env, [70, 97, 131]);
    let nav_bar = new_view(env, rect(0.0, 0.0, width, status_offset + SETTINGS_NAV_BAR_HEIGHT), status_color);
    classic::bar(env, nav_bar, rect(0.0, status_offset, width, SETTINGS_NAV_BAR_HEIGHT), classic::Finish::Navigation);
    () = msg![env; settings_view addSubview:nav_bar];

    let done: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; done setFrame:(rect(width - 57.0, status_offset + 7.0, 52.0, 30.0))];
    localized.button(done, Text::Done);
    // FIXME: manually calling layoutSubviews shouldn't be needed?
    () = msg![env; done layoutSubviews];
    () = msg![env; done setTitleColor:white forState:UIControlStateNormal];
    let done_label: id = msg![env; done titleLabel];
    let done_font: id = msg_class![env; UIFont boldSystemFontOfSize:(13.0 as CGFloat)];
    classic::button(env, done, classic::Finish::Selected, 5.0);
    classic::etch(env, done_label, false);
    () = msg![env; done_label setFont:done_font];
    let hide_selector = env.objc.lookup_selector_or_register("settingsHide", &mut env.mem);
    () = msg![env; done addTarget:delegate
                           action:hide_selector
                 forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; settings_view addSubview:done];

    let back: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; back setFrame:(rect(5.0, status_offset + 7.0, 76.0, 30.0))];
    localized.button(back, Text::Settings);
    let insets = UIEdgeInsets {
        top: 0.0,
        left: 11.0,
        bottom: 0.0,
        right: 3.0,
    };
    () = msg![env; back setContentEdgeInsets:insets];
    () = msg![env; back layoutSubviews];
    () = msg![env; back setTitleColor:white forState:UIControlStateNormal];
    let back_label: id = msg![env; back titleLabel];
    classic::back_button(env, back, classic::Finish::BarButton, 5.0);
    classic::etch(env, back_label, false);
    () = msg![env; back_label setFont:done_font];
    let back_selector = env.objc.lookup_selector_or_register("settingsBack", &mut env.mem);
    () = msg![env; back addTarget:delegate
                           action:back_selector
                 forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; back setHidden:true];
    () = msg![env; settings_view addSubview:back];

    // Scrollable content below the navigation bar.
    let scroll: id = msg_class![env; UIScrollView alloc];
    let scroll: id = msg![env; scroll initWithFrame:(rect(
        0.0,
        SETTINGS_NAV_BAR_HEIGHT + status_offset,
        width,
        height - SETTINGS_NAV_BAR_HEIGHT,
    ))];
    () = msg![env; scroll setBackgroundColor:clear];
    // Clip the scrolled content to the scroll view, so it never slides up
    // over the navigation bar.
    () = msg![env; scroll setClipsToBounds:true];
    () = msg![env; settings_view addSubview:scroll];
    // A fixed hairline shadow separates the bar from scrolling cells.
    for (dy, opacity) in [(0.0, 0.15), (1.0, 0.06)] {
        let color = ui_color(env, 0.0, 0.0, 0.0, opacity);
        let y = status_offset + SETTINGS_NAV_BAR_HEIGHT + dy;
        let shadow = new_view(env, rect(0.0, y, width, 1.0), color);
        () = msg![env; shadow setUserInteractionEnabled:false];
        () = msg![env; settings_view addSubview:shadow];
    }
    // The navigation bar must stay on top of the scrolled content.
    () = msg![env; settings_view bringSubviewToFront:nav_bar];
    () = msg![env; settings_view bringSubviewToFront:back];
    () = msg![env; settings_view bringSubviewToFront:done];

    let mut sections: Vec<(Text, Vec<SettingsRow>)> = Vec::new();
    let mut display_rows = vec![
        SettingsRow::Segmented(
            Text::ScaleHack,
            &[
                (Text::Default, "scaleHackDefault"),
                (Text::Off, "scaleHack1"),
                (Text::Scale2, "scaleHack2"),
                (Text::Scale3, "scaleHack3"),
                (Text::Scale4, "scaleHack4"),
            ],
        ),
        SettingsRow::Segmented(
            Text::Orientation,
            &[
                (Text::Default, "orientationDefault"),
                (Text::LeftArrow, "orientationLandscapeLeft"),
                (Text::RightArrow, "orientationLandscapeRight"),
                (Text::DownArrow, "orientationPortraitUpsideDown"),
            ],
        ),
        // The FPS limiter belongs with the rest of the presentation options.
        // Text::Default emits nothing, so the command line and the app-specific
        // options files keep their say.
        SettingsRow::Segmented(
            Text::FpsLimiter,
            &[
                (Text::Default, "fpsLimitDefault"),
                (Text::Fps15, "fpsLimit15"),
                (Text::Fps30, "fpsLimit30"),
                (Text::Fps60, "fpsLimit60"),
                (Text::Off, "fpsLimitOff"),
            ],
        ),
    ];
    display_rows.push(SettingsRow::Toggle(
        Text::BindButtons,
        "bindButtons:",
        picker_settings.bind_buttons,
        true,
    ));
    if show_fullscreen_row {
        display_rows.push(SettingsRow::Toggle(
            Text::FullscreenOverride,
            "fullscreen:",
            picker_settings.fullscreen,
            true,
        ));
    }
    // Both compatibility fixes are opt-in and may be enabled per-app in the
    // options files. Leaving a switch alone keeps those defaults; flipping it
    // (either way) is an explicit override for every later launch.
    display_rows.push(SettingsRow::Toggle(
        Text::RotationFix,
        "rotationFix:",
        picker_settings.rotation_fix.unwrap_or(false),
        true,
    ));
    sections.push((Text::Display, display_rows));
    let overlay_mode_options: &'static [(Text, &'static str)] =
        if cfg!(any(target_os = "android", target_os = "ios")) {
            &[(Text::Full, "overlayModeFull"), (Text::Minimal, "overlayModeMinimal")]
        } else {
            &[
                (Text::Full, "overlayModeFull"),
                (Text::Minimal, "overlayModeMinimal"),
                (Text::TitleBar, "overlayModeTitleBar"),
            ]
        };
    let mut graphics_rows = vec![
            SettingsRow::Toggle(
                Text::NativeGles,
                "glesNative:",
            picker_settings.gles_native,
                gles_native_switch_enabled,
            ),
            // Pretend the GPU has no ES 3.0 driver, like an iPhone/iPad older
            // than the A7. Engines that ship both a 3.0 and an older renderer
            // then use the older one instead of failing on the 3.0 path.
            SettingsRow::Toggle(
                Text::NoGles3,
                "noGles3:",
                picker_settings.no_gles3.unwrap_or(false),
                true,
            ),
            // Old, lenient buffer-object emulation: glMapBufferOES accepts
            // every access mode, re-maps a buffer that is still mapped and
            // falls back to a CPU copy when the driver refuses a mapping. The
            // strict default is what some streaming loaders (Gameloft's
            // Gangstar Vegas story mode) cannot cope with.
            SettingsRow::Toggle(
                Text::LegacyGlesBuffers,
                "legacyGlesBuffers:",
                picker_settings.legacy_gles_buffers.unwrap_or(false),
                true,
            ),
            // "Stretch fix": apps that build their renderbuffer from
            // UIScreen.bounds before the view is in a window get landscape
            // bounds, and the presenter stops turning the frame a second
            // time. Both options are the same pair the default options file
            // uses for those apps (e.g. Asphalt Xtreme).
            SettingsRow::Toggle(
                Text::StretchFix,
                "stretchFix:",
                picker_settings.stretch_fix.unwrap_or(false),
                true,
            ),
            SettingsRow::Toggle(
                Text::ForceComposition,
                "forceComposition:",
            picker_settings.force_composition,
                true,
            ),
        SettingsRow::Toggle(Text::PerformanceDisplay, "showFPS:", show_fps, true),
        SettingsRow::Segmented(Text::DisplayMode, overlay_mode_options),
        SettingsRow::Segmented(
            Text::ScreenCorner,
            &[
                (Text::TopLeft, "overlayCornerTopLeft"),
                (Text::TopRight, "overlayCornerTopRight"),
                (Text::BottomRight, "overlayCornerBottomRight"),
                (Text::BottomLeft, "overlayCornerBottomLeft"),
            ],
        ),
        SettingsRow::Toggle(
            Text::MoviePlayerFix,
            "moviePlayerFix:",
            picker_settings.fix_movie_player.unwrap_or(false),
            true,
        ),
        SettingsRow::Toggle(
            Text::SkipMoviePlayer,
            "skipMoviePlayer:",
            picker_settings.skip_movie_player.unwrap_or(false),
            true,
        ),
        // Opt-in: the newer Core Text handling fixes text in some Unity
        // titles (e.g. Brawl Stars) but breaks it in many others.
        SettingsRow::Toggle(
            Text::FixText,
            "fixText:",
            picker_settings.fix_text.unwrap_or(false),
            true,
        ),
    ];
    graphics_rows.push(SettingsRow::Toggle(
        Text::ShowLockScreen,
        "showLockScreen:",
        picker_settings.show_lock_screen,
        true,
    ));
    if show_fullscreen_row {
        graphics_rows.push(SettingsRow::Toggle(
            Text::PreserveAspectRatio,
            "preserveAspectRatio:",
            picker_settings.preserve_aspect_ratio,
            true,
    ));
    }
    sections.push((Text::Graphics, graphics_rows));
    sections.push((
        Text::Device,
        vec![
            SettingsRow::DeviceDropdown,
            SettingsRow::LanguageDropdown,
            SettingsRow::DateDropdown,
        ],
    ));
    sections.push((
        Text::Emulation,
        vec![
            SettingsRow::MemoryLimitDropdown,
            SettingsRow::Toggle(Text::CheatEngine, "cheatEngine:", picker_settings.cheat_engine, true),
            SettingsRow::Toggle(Text::QuickMenu, "quickMenu:", picker_settings.quick_menu, true),
            SettingsRow::Toggle(Text::ImplementDladdr, "dladdr:", picker_settings.dladdr, true),
            SettingsRow::Toggle(
                Text::DebugLog,
                "debugLog:",
                picker_settings.debug_log.unwrap_or(false),
                true,
            ),
            SettingsRow::LogFilterDropdown,
            SettingsRow::Toggle(Text::NetworkAccess, "network:", picker_settings.network, true),
            SettingsRow::Toggle(
                Text::GameCenter,
                "gameCenterAuthenticated:",
                picker_settings.game_center_authenticated,
                true,
            ),
            SettingsRow::Toggle(
                Text::TiltControls,
                "analogStickTiltControls:",
                picker_settings.analog_stick_tilt_controls,
                true,
            ),
        ],
    ));
    sections.push((
        Text::Hacks,
        vec![
            SettingsRow::Toggle(
                Text::Asphalt8MoneyHack,
                "a8Money:",
                picker_settings.a8_money.unwrap_or(false),
                true,
            ),
            SettingsRow::Toggle(
                Text::GrannyInvincible,
                "grannyInvincible:",
                picker_settings.granny_invincible.unwrap_or(false),
                true,
            ),
            SettingsRow::Toggle(
                Text::FruitNinjaInvincible,
                "fruitNinjaInvincible:",
                picker_settings.fruit_ninja_invincible.unwrap_or(false),
                true,
            ),
            SettingsRow::Toggle(
                Text::ShadowFightInvincible,
                "shadowFightInvincible:",
                picker_settings.shadow_fight_invincible.unwrap_or(false),
                true,
            ),
        ],
    ));
    if cfg!(target_os = "android") {
        sections.push((
            Text::General,
            vec![
                SettingsRow::Navigation(
                    Text::SoftwareUpdate,
                    Text::CheckUpdates,
                    "softwareUpdateShow",
                    None,
                ),
                SettingsRow::UiLanguageDropdown,
            ],
        ));
    }

    let mut landing_rows: Vec<_> = sections
        .iter()
        .enumerate()
        .map(|(index, (title, _))| {
            SettingsRow::Navigation(
                *title,
                Text::OpenAchievements,
                "settingsOpenPage:",
                Some(index + 1),
            )
        })
        .collect();
    // Keep game-related shortcuts together. Navigation tags still point
    // to the original page indices when General is present on Android.
    let before_general = landing_rows
        .iter()
        .position(|row| matches!(row, SettingsRow::Navigation(Text::General, ..)))
        .unwrap_or(landing_rows.len());
    landing_rows.insert(
        before_general,
        SettingsRow::Navigation(
            Text::Achievements,
            Text::OpenAchievements,
            "achievementsShow",
            None,
        ),
    );
    sections.insert(0, (Text::Settings, landing_rows));

    let side = SETTINGS_ROW_SIDE_INSET;
    let mut scale_hack_buttons: Vec<id> = Vec::new();
    let mut orientation_buttons: Vec<id> = Vec::new();
    let mut fps_limit_buttons: Vec<id> = Vec::new();
    let mut device_dropdown: Option<SettingsDropdown> = None;
    let mut language_dropdown: Option<SettingsDropdown> = None;
    let mut ui_language_dropdown = None;
    let mut log_filter_dropdown = None;
    let mut date_dropdown = None;
    let mut memory_limit_dropdown: Option<SettingsDropdown> = None;
    let mut overlay_mode_buttons = Vec::new();
    let mut overlay_corner_buttons = Vec::new();
    let mut pages = Vec::with_capacity(sections.len());
    // Where the lists of both dropdowns open: just under the navigation bar.
    let menu_origin = CGPoint {
        x: (width - SETTINGS_DROPDOWN_MENU_WIDTH) / 2.0,
        y: SETTINGS_NAV_BAR_HEIGHT + status_offset + 12.0,
    };

    for (index, (header, rows)) in sections.into_iter().enumerate() {
        let title = localized.label(
            env,
            rect(85.0, status_offset, width - 170.0, SETTINGS_NAV_BAR_HEIGHT),
            header,
            20.0,
            true,
            white,
        );
        () = msg![env; title setTextAlignment:UITextAlignmentCenter];
        classic::etch(env, title, false);
        () = msg![env; title setHidden:(index != 0)];
        () = msg![env; settings_view addSubview:title];

        let mut items = Vec::new();
        let mut content_height = 0.0;
        for (y, group_height, rows) in settings_list::groups(&rows) {
            let (rim, group) = art.group(env, scroll, y, inner_width, group_height, index != 0);
            items.push((rim, y - 1.0, y + group_height + 1.0));
            content_height = y + group_height + 18.0;

            let row_count = rows.len();
            let mut row_y: CGFloat = 0.0;
            for (index, row) in rows.iter().enumerate() {
                match *row {
                    SettingsRow::Segmented(label, buttons) => {
                        let label_view = localized.label(
                            env,
                            rect(side, row_y + 4.0, inner_width - 2.0 * side, 24.0),
                            label,
                            17.0,
                            true,
                            black,
                        );
                        () = msg![env; group addSubview:label_view];
                        let seg_buttons = make_segment_buttons(
                            env,
                            delegate,
                            group,
                            rect(side, row_y + 32.0, inner_width - 2.0 * side, 30.0),
                            buttons,
                            localized,
                        );
                        match buttons[0].1 {
                            "scaleHackDefault" => scale_hack_buttons = seg_buttons,
                            "orientationDefault" => orientation_buttons = seg_buttons,
                            "fpsLimitDefault" => fps_limit_buttons = seg_buttons,
                            "overlayModeFull" => overlay_mode_buttons = seg_buttons,
                            "overlayCornerTopLeft" => overlay_corner_buttons = seg_buttons,
                            _ => unreachable!(),
                        }
                    }
                    SettingsRow::DeviceDropdown
                    | SettingsRow::LanguageDropdown
                    | SettingsRow::MemoryLimitDropdown
                    | SettingsRow::UiLanguageDropdown
                    | SettingsRow::DateDropdown
                    | SettingsRow::LogFilterDropdown => {
                        let (key, spec, dropdown) = match *row {
                            SettingsRow::DeviceDropdown => (
                                Text::DeviceModel,
                                device_model_dropdown_spec(language),
                                &mut device_dropdown,
                            ),
                            SettingsRow::LanguageDropdown => (
                                if cfg!(target_os = "android") {
                                    Text::GuestLanguage
                                } else {
                                    Text::Language
                                },
                                language_dropdown_spec(language),
                                &mut language_dropdown,
                            ),
                            SettingsRow::MemoryLimitDropdown => (
                                Text::RamLimiter,
                                memory_limit_dropdown_spec(language),
                                &mut memory_limit_dropdown,
                            ),
                            SettingsRow::DateDropdown => (
                                Text::Date,
                                date_dropdown_spec(language),
                                &mut date_dropdown,
                            ),
                            SettingsRow::LogFilterDropdown => (
                                Text::SelectLog,
                                log_filter_dropdown_spec(language),
                                &mut log_filter_dropdown,
                            ),
                            SettingsRow::UiLanguageDropdown => (
                                Text::UiLanguage,
                                ui_language_dropdown_spec(language),
                                &mut ui_language_dropdown,
                            ),
                            _ => unreachable!(),
                        };
                        let label_view = localized.label(
                            env,
                            rect(side, row_y, inner_width * 0.43 - side, SETTINGS_ROW_HEIGHT),
                            key,
                            17.0,
                            true,
                            black,
                        );
                        () = msg![env; label_view setNumberOfLines:2];
                        () = msg![env; group addSubview:label_view];
                        let menu = make_settings_dropdown(
                            env,
                            delegate,
                            group,
                            settings_view,
                            rect(0.0, row_y, inner_width, SETTINGS_ROW_HEIGHT),
                            menu_origin,
                            spec,
                        );
                        localized.accessibility_label(menu.button, key);
                        art.pressed_tint(env, menu.button);
                        art.disclosure(env, group, inner_width, row_y);
                        *dropdown = Some(menu);
                    }
                    SettingsRow::Toggle(label_text, selector, default_state, enabled) => {
                        let switch_width = classic::SWITCH_WIDTH;
                        let label_view = localized.label(
                            env,
                            rect(
                                side,
                                row_y,
                                inner_width - 2.0 * side - switch_width - 8.0,
                                SETTINGS_ROW_HEIGHT,
                            ),
                            label_text,
                            17.0,
                            true,
                            black,
                        );
                        () = msg![env; label_view setTextAlignment:UITextAlignmentLeft];
                        // Allow two lines for longer translations.
                        () = msg![env; label_view setNumberOfLines:2];
                        () = msg![env; group addSubview:label_view];

                        let selector = env.objc.lookup_selector_or_register(selector, &mut env.mem);
                        let frame = rect(
                            inner_width - side - switch_width,
                            row_y,
                            switch_width,
                            SETTINGS_ROW_HEIGHT,
                        );
                        let switch = classic::make_switch(
                            env,
                            delegate,
                            frame,
                            &switch_images,
                            localized,
                            selector,
                            default_state,
                            enabled,
                        );
                        localized.accessibility_label(switch, label_text);
                        () = msg![env; group addSubview:switch];
                    }
                    SettingsRow::Navigation(..) => {
                        art.navigation(env, delegate, localized, group, inner_width, row_y, *row);
                    }
                }
                row_y += settings_row_height(row);
                if index + 1 < row_count {
                    art.rule(env, group, inner_width, row_y);
                }
            }
        }
        if index == 0 {
            let footer = new_label(
                env,
                rect(0.0, content_height, width, 18.0),
                &format!("{} ({})", crate::DISPLAY_NAME, crate::COMMIT_HASH),
                12.0,
                false,
                gray_text,
            );
            classic::etch(env, footer, true);
            () = msg![env; footer setTextAlignment:UITextAlignmentCenter];
            () = msg![env; scroll addSubview:footer];
            items.push((footer, content_height, content_height + 18.0));
            content_height += 30.0;
        }
        pages.push(SettingsPage {
            title,
            items,
            content_height,
        });
    }

    () = msg![env; scroll setContentSize:(CGSize { width, height: pages[0].content_height })];

    SettingsStuff {
        dimmer,
        main_view: settings_view,
        scroll_view: scroll,
        pages,
        active_page: 0,
        landing_offset: 0.0,
        back_button: back,
        full_height,
        scroll_origin_y: SETTINGS_NAV_BAR_HEIGHT + status_offset,
        scale_hack_buttons: scale_hack_buttons.try_into().unwrap(),
        orientation_buttons: orientation_buttons.try_into().unwrap(),
        fps_limit_buttons: fps_limit_buttons.try_into().unwrap(),
        overlay_mode_buttons,
        overlay_corner_buttons,
        device_dropdown: device_dropdown
            .expect("the settings screen always has a device model row"),
        language_dropdown: language_dropdown
            .expect("the settings screen always has a language row"),
        ui_language_dropdown,
        log_filter_dropdown: log_filter_dropdown.expect("Emulation has a Select log row"),
        date_dropdown: date_dropdown.expect("Device has a date row"),
        memory_limit_dropdown: memory_limit_dropdown
            .expect("the settings screen always has a RAM limiter row"),
    }
}

/// Sentinel button tags for the device-model dropdown. Model buttons use their
/// picker tag (`DeviceFamily::tag`, at most 20) as their tag, so the sentinels
/// are placed well above that range.
const DEVICE_TAG_DEFAULT: NSInteger = 1000;
const DEVICE_TAG_AUTO: NSInteger = 1001;

/// How many rows of the device-model dropdown are visible at once before the
/// list has to be scrolled.
const DEVICE_MENU_VISIBLE_ITEMS: usize = 6;
/// Height of a single row in the device-model dropdown.
const DEVICE_MENU_ITEM_HEIGHT: CGFloat = 30.0;

/// The choices shown in the device-model dropdown, in display order, as
/// `(title, tag)` pairs: "Default" (no override), "Auto" (match host screen),
/// then one entry per [crate::window::DeviceFamily] in `ALL_SELECTABLE` order,
/// tagged with the model's own picker tag rather than its position, so that
/// saved settings survive changes to the display order.
fn device_model_entries(language: Language) -> Vec<(String, NSInteger)> {
    use crate::window::DeviceFamily;
    let mut entries: Vec<(String, NSInteger)> = Vec::new();
    entries.push((language.text(Text::Default).to_owned(), DEVICE_TAG_DEFAULT));
    entries.push((language.text(Text::Auto).to_owned(), DEVICE_TAG_AUTO));
    for family in DeviceFamily::ALL_SELECTABLE {
        let Some(tag) = family.tag() else {
            continue;
        };
        entries.push((family.display_name().to_string(), tag as NSInteger));
    }
    entries
}

/// The spec of the "Device model" dropdown.
fn device_model_dropdown_spec(language: Language) -> DropdownSpec {
    DropdownSpec {
        entries: device_model_entries(language),
        toggle_selector: "deviceModelToggle",
        item_selector: "deviceModel:",
        scroll_selector: Some("deviceModelScroll:forEvent:"),
    }
}

/// The languages offered by the "Language" dropdown, as `(title, value)`.
/// `value` is what `--preferred-languages=` gets. `None` means "Auto": no
/// override, so the game sees the host's own language settings. English is
/// the fallback.
const LANGUAGE_CHOICES: &[(Text, Option<&str>)] = &[
    (Text::Auto, None),
    (Text::English, Some("en")),
    (Text::Russian, Some("ru,en")),
    (Text::German, Some("de,en")),
    (Text::French, Some("fr,en")),
    (Text::Spanish, Some("es,en")),
    (Text::Italian, Some("it,en")),
    (Text::Portuguese, Some("pt,en")),
    (Text::Dutch, Some("nl,en")),
    (Text::Swedish, Some("sv,en")),
    (Text::Danish, Some("da,en")),
    (Text::Norwegian, Some("no,en")),
    (Text::Finnish, Some("fi,en")),
    (Text::Turkish, Some("tr,en")),
    (Text::Japanese, Some("ja,en")),
    (Text::Chinese, Some("zh-Hans,zh,en")),
];

/// The spec of the "Language" dropdown.
fn language_dropdown_spec(language: Language) -> DropdownSpec {
    DropdownSpec {
        entries: LANGUAGE_CHOICES
            .iter()
            .enumerate()
            .map(|(idx, &(title, _))| (language.text(title).to_owned(), idx as NSInteger))
            .collect(),
        toggle_selector: "languageToggle",
        item_selector: "language:",
        scroll_selector: Some("languageScroll:forEvent:"),
    }
}

fn date_dropdown_spec(language: Language) -> DropdownSpec {
    DropdownSpec {
        entries: vec![
            (language.text(Text::Default).to_owned(), DATE_DEFAULT_TAG as NSInteger),
            (language.text(Text::Custom).to_owned(), DATE_CUSTOM_TAG as NSInteger),
        ],
        toggle_selector: "dateToggle",
        item_selector: "date:",
        scroll_selector: None,
    }
}

fn refresh_date(
    env: &mut Environment,
    settings: &SettingsStuff,
    language: Language,
    date: Option<GuestDate>,
    state: &DropdownState,
) {
    refresh_dropdown(env, &settings.date_dropdown, &date_label(language, date), state);
}

fn log_filter_dropdown_spec(language: Language) -> DropdownSpec {
    DropdownSpec {
        entries: crate::log::LogFilter::ALL
            .iter()
            .map(|&mode| (log_filter_title(language, mode).to_owned(), mode as NSInteger))
            .collect(),
        toggle_selector: "logFilterToggle",
        item_selector: "logFilter:",
        scroll_selector: None,
    }
}

fn ui_language_dropdown_spec(language: Language) -> DropdownSpec {
    DropdownSpec {
        entries: LanguagePreference::ALL
            .iter()
            .map(|&preference| (language.text(preference.title()).to_owned(), preference as NSInteger))
            .collect(),
        toggle_selector: "uiLanguageToggle",
        item_selector: "uiLanguage:",
        scroll_selector: Some("uiLanguageScroll:forEvent:"),
    }
}

/// The spec of the "RAM Limiter" dropdown: the presets, then a "Custom…" row
/// at the bottom that opens the size keypad.
fn memory_limit_dropdown_spec(language: Language) -> DropdownSpec {
    DropdownSpec {
        entries: MEMORY_LIMIT_CHOICES
            .iter()
            .enumerate()
            .map(|(idx, choice)| (memory_limit_label(language, *choice), idx as NSInteger))
            .chain(std::iter::once((
                language.text(Text::Custom).to_owned(),
                MEMORY_LIMIT_CUSTOM_TAG as NSInteger,
            )))
            .collect(),
        toggle_selector: "memoryLimitToggle",
        item_selector: "memoryLimit:",
        scroll_selector: Some("memoryLimitScroll:forEvent:"),
    }
}

/// The button title of the language dropdown for the chosen tag.
fn language_label_for_tag(language: Language, tag: Option<i32>) -> &'static str {
    let idx = tag.unwrap_or(0) as usize;
    language.text(LANGUAGE_CHOICES.get(idx).map_or(Text::Auto, |choice| choice.0))
}

/// The launch argument for the chosen language, or `None` for "Auto".
fn language_argument(tag: Option<i32>) -> Option<String> {
    let idx = tag?;
    let &(_, codes) = LANGUAGE_CHOICES.get(idx as usize)?;
    codes.map(|codes| format!("--preferred-languages={codes}"))
}

/// Human-readable label for a device-model choice tag, used as the dropdown
/// button title.
fn device_model_label_for_tag(language: Language, tag: Option<i32>) -> String {
    use crate::window::DeviceFamily;
    match tag.map(|t| t as NSInteger) {
        None | Some(DEVICE_TAG_DEFAULT) => language.text(Text::Default).to_owned(),
        Some(DEVICE_TAG_AUTO) => language.text(Text::Auto).to_owned(),
        Some(idx) => DeviceFamily::for_tag(idx as usize)
            .map(|f| f.display_name().to_string())
            .unwrap_or_else(|| language.text(Text::Default).to_owned()),
    }
}

/// Re-lay-out and re-style the device-model dropdown list for the given scroll
/// offset and current selection. Items are positioned relative to `scroll`
/// (each row is `DEVICE_MENU_ITEM_HEIGHT` tall); rows outside the visible
/// window are hidden. The currently-selected item is highlighted in magenta,
/// the rest in dark gray. The scrollbar thumb is moved to reflect `scroll`.
fn update_dropdown_menu(
    env: &mut Environment,
    items: &[id],
    thumb: id,
    selected: Option<i32>,
    scroll: isize,
    list_width: CGFloat,
) {
    let visible_menu_height = (DEVICE_MENU_VISIBLE_ITEMS as CGFloat) * DEVICE_MENU_ITEM_HEIGHT;
    let max_scroll = (items.len() as isize).saturating_sub(DEVICE_MENU_VISIBLE_ITEMS as isize);

    for (j, &item) in items.iter().enumerate() {
        let y_pos = ((j as isize - scroll) as CGFloat) * DEVICE_MENU_ITEM_HEIGHT;
        let is_visible = y_pos >= 0.0 && y_pos < visible_menu_height;
        () = msg![env; item setHidden:(!is_visible)];
        if is_visible {
            let item_frame = CGRect {
                origin: CGPoint { x: 0.0, y: y_pos },
                size: CGSize {
                    width: list_width,
                    height: DEVICE_MENU_ITEM_HEIGHT,
                },
            };
            () = msg![env; item setFrame:item_frame];
        }
        let tag: NSInteger = msg![env; item tag];
        let is_selected = selected.is_some_and(|v| v as NSInteger == tag);
        let color = if is_selected { ui_color(env, 0.08, 0.40, 0.78, 1.0) } else { ui_color(env, 1.0, 1.0, 1.0, 1.0) };
        let text_color: id = if is_selected { msg_class![env; UIColor whiteColor] } else { msg_class![env; UIColor blackColor] };
        () = msg![env; item setBackgroundColor:color];
        () = msg![env; item setTitleColor:text_color forState:UIControlStateNormal];
    }

    // Position the scrollbar thumb proportionally to the scroll offset. A list
    // that fits has no thumb (and no track).
    if thumb == nil {
        return;
    }
    let thumb_height: CGFloat = 54.0;
    let travel = (visible_menu_height - thumb_height).max(0.0);
    let thumb_y = if max_scroll > 0 {
        (scroll as CGFloat / max_scroll as CGFloat) * travel
    } else {
        0.0
    };
    let thumb_frame = CGRect {
        origin: CGPoint {
            x: list_width,
            y: thumb_y,
        },
        size: CGSize {
            width: 24.0,
            height: thumb_height,
        },
    };
    () = msg![env; thumb setFrame:thumb_frame];
}

/// Builds a settings dropdown: a button in a settings row, whose title shows
/// the selection, plus a list that is shown as an overlay on the whole Settings
/// screen, with a dimmer behind it. The list holds one button per entry of
/// `spec`, a scrollbar track and thumb, and a draggable control over them.
/// The list starts out hidden, and its titles are set by
/// [refresh_dropdown].
fn make_settings_dropdown(
    env: &mut Environment,
    delegate: id,
    group_view: id,
    root_view: id,
    button_frame: CGRect,
    menu_origin: CGPoint,
    spec: DropdownSpec,
) -> SettingsDropdown {
    let DropdownSpec {
        entries,
        toggle_selector,
        item_selector,
        scroll_selector,
    } = spec;
    // Lists whose entries all fit need no scrollbar, so they use the whole
    // menu width instead of leaving a bare track next to the rows.
    let scrollable = entries.len() > DEVICE_MENU_VISIBLE_ITEMS;
    let scrollbar_width: CGFloat = 24.0;
    let list_width: CGFloat = if scrollable {
        SETTINGS_DROPDOWN_MENU_WIDTH - scrollbar_width
    } else {
        SETTINGS_DROPDOWN_MENU_WIDTH
    };
    let dark_gray: id = msg_class![env; UIColor darkGrayColor];
    let root_size: CGSize = {
        let bounds: CGRect = msg![env; root_view bounds];
        bounds.size
    };

    // Dimmer covering the whole Settings screen while the list is open.
    let dimmer: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; dimmer setFrame:(rect(0.0, 0.0, root_size.width, root_size.height))];
    let dim_color = ui_color(env, 0.0, 0.0, 0.0, 0.35);
    () = msg![env; dimmer setBackgroundColor:dim_color];
    let toggle_action =
        env.objc.lookup_selector_or_register(toggle_selector, &mut env.mem);
    () = msg![env; dimmer addTarget:delegate
                             action:toggle_action
                   forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; dimmer setHidden:true];
    () = msg![env; root_view addSubview:dimmer];

    // The toggle button, shown in the settings row. Its title is set by
    // `refresh_dropdown`.
    let button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    let blue = classic::rgb(env, classic::VALUE);
    () = msg![env; button setContentHorizontalAlignment:2i32];
    () = msg![env; button setTitleColor:blue forState:UIControlStateNormal];
    // The full row opens the list. Only the value column holds the title.
    let insets = UIEdgeInsets {
        top: 0.0,
        left: button_frame.size.width * 0.43,
        bottom: 0.0,
        right: settings_list::DETAIL_INSET,
    };
    () = msg![env; button setFrame:button_frame];
    () = msg![env; button setContentEdgeInsets:insets];
    let button_label: id = msg![env; button titleLabel];
    let button_font: id = msg_class![env; UIFont systemFontOfSize:(17.0 as CGFloat)];
    () = msg![env; button_label setFont:button_font];
    () = msg![env; button addTarget:delegate
                             action:toggle_action
                   forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; group_view addSubview:button];

    // The dropdown list, placed on the Settings screen (not inside the
    // scroll view, so it is never clipped). Clipped to its own bounds.
    let visible_menu_height = entries.len().min(DEVICE_MENU_VISIBLE_ITEMS) as CGFloat
        * DEVICE_MENU_ITEM_HEIGHT;
    let menu_frame = CGRect {
        origin: menu_origin,
        size: CGSize {
            width: SETTINGS_DROPDOWN_MENU_WIDTH,
            height: visible_menu_height,
        },
    };
    let menu_view: id = msg_class![env; UIView alloc];
    let menu_view: id = msg![env; menu_view initWithFrame:menu_frame];
    () = msg![env; menu_view setBackgroundColor:dark_gray];
    let layer: id = msg![env; menu_view layer];
    () = msg![env; layer setCornerRadius:8.0f32];
    () = msg![env; menu_view setClipsToBounds:true];
    () = msg![env; menu_view setHidden:true];
    () = msg![env; root_view addSubview:menu_view];

    // List items: one button per choice. Items that fall outside the initially
    // visible window are hidden; scrolling reveals them (see
    // `update_dropdown_menu`).
    let item_selector = env.objc.lookup_selector_or_register(item_selector, &mut env.mem);
    let white: id = msg_class![env; UIColor whiteColor];
    let mut items: Vec<id> = Vec::new();
    for (j, (title, tag)) in entries.into_iter().enumerate() {
        let y_pos = (j as CGFloat) * DEVICE_MENU_ITEM_HEIGHT;
        let item_frame = CGRect {
            origin: CGPoint { x: 0.0, y: y_pos },
            size: CGSize {
                width: list_width,
                height: DEVICE_MENU_ITEM_HEIGHT,
            },
        };
        let item_btn: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
        set_picker_button_title(env, item_btn, &title);
        () = msg![env; item_btn setTitleColor:white forState:UIControlStateNormal];
        () = msg![env; item_btn setFrame:item_frame];
        () = msg![env; item_btn layoutSubviews];
        () = msg![env; item_btn setTag:tag];
        if y_pos >= visible_menu_height {
            () = msg![env; item_btn setHidden:true];
        }
        () = msg![env; item_btn addTarget:delegate
                                   action:item_selector
                         forControlEvents:UIControlEventTouchUpInside];
        () = msg![env; menu_view addSubview:item_btn];
        items.push(item_btn);
    }

    // Scrollbar track (full height), thumb, and the control that supports
    // clicking the track and dragging the thumb. A list that fits gets none of
    // them: there is nothing to scroll.
    let thumb_view: id = if let Some(scroll_selector) = scroll_selector.filter(|_| scrollable) {
        let track_view: id = msg_class![env; UIView alloc];
        let track_frame = CGRect {
            origin: CGPoint {
                x: list_width,
                y: 0.0,
            },
            size: CGSize {
                width: scrollbar_width,
                height: visible_menu_height,
            },
        };
        let track_view: id = msg![env; track_view initWithFrame:track_frame];
        let track_color = ui_color(env, 0.87, 0.87, 0.89, 1.0);
        () = msg![env; track_view setBackgroundColor:track_color];
        () = msg![env; menu_view addSubview:track_view];

        let thumb_view: id = msg_class![env; UIView alloc];
        let thumb_frame = CGRect {
            origin: CGPoint {
                x: list_width,
                y: 0.0,
            },
            size: CGSize {
                width: scrollbar_width,
                height: 54.0,
            },
        };
        let thumb_view: id = msg![env; thumb_view initWithFrame:thumb_frame];
        let thumb_color = ui_color(env, 0.55, 0.55, 0.58, 1.0);
        () = msg![env; thumb_view setBackgroundColor:thumb_color];
        () = msg![env; menu_view addSubview:thumb_view];

        let clear: id = msg_class![env; UIColor clearColor];
        let scroll_btn: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
        () = msg![env; scroll_btn setFrame:track_frame];
        () = msg![env; scroll_btn setBackgroundColor:clear];
        let scroll_action =
            env.objc.lookup_selector_or_register(scroll_selector, &mut env.mem);
        () = msg![env; scroll_btn addTarget:delegate
                                   action:scroll_action
                         forControlEvents:(UIControlEventTouchDown | UIControlEventTouchDragInside | UIControlEventTouchDragExit | UIControlEventTouchDragOutside)];
        () = msg![env; menu_view addSubview:scroll_btn];

        thumb_view
    } else {
        nil
    };

    SettingsDropdown {
        button,
        menu: menu_view,
        dimmer,
        items,
        thumb: thumb_view,
        list_width,
    }
}

/// Re-reads the apps directory and redraws the icon grid to match. The current
/// page is kept if it still exists. If the directory can't be read, nothing
/// changes. Returns the new number of pages, for the page dots.
fn reload_app_grid(
    env: &mut Environment,
    grid: &mut IconGridStuff,
    apps: &mut Result<Vec<AppInfo>, AppListError>,
    current_page: &mut usize,
    apps_dir: &Path,
) -> usize {
    let mut new_apps = match enumerate_apps(apps_dir) {
        Ok(new_apps) => new_apps,
        Err(e) => {
            log!("Warning: couldn't reload the apps directory: {}", e);
            return grid.pages.len();
        }
    };
    grid.arrange(&new_apps, apps_dir);
    if *current_page >= grid.pages.len() {
        *current_page = grid.pages.len() - 1;
    }
    let visible = grid.visible;
    update_icon_grid(env, grid, &mut new_apps, *current_page, visible);
    *apps = Ok(new_apps);
    grid.pages.len()
}

/// Width and height of the delete dialog's box, and the height of its row of
/// buttons at the bottom.
const DELETE_DIALOG_WIDTH: CGFloat = 284.0;
const DELETE_DIALOG_HEIGHT: CGFloat = 166.0;
const DELETE_DIALOG_BUTTON_HEIGHT: CGFloat = 44.0;

/// The confirmation shown after a long press on an app icon.
struct DeleteDialog {
    /// Covers the picker. Tapping it cancels.
    dimmer: id,
    /// The alert box, with its title, message and buttons.
    panel: id,
    /// Names the app being deleted.
    title: id,
}

/// Builds one button of an alert box.
fn make_alert_button(
    env: &mut Environment,
    delegate: id,
    frame: CGRect,
    title: &str,
    finish: classic::Finish,
    bold: bool,
    selector: &str,
) -> id {
    let button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; button setFrame:frame];
    let clear: id = msg_class![env; UIColor clearColor];
    () = msg![env; button setBackgroundColor:clear];
    let text = ns_string::from_rust_string(env, title.to_string());
    () = msg![env; button setTitle:text forState:UIControlStateNormal];
    release(env, text);
    let white: id = msg_class![env; UIColor whiteColor];
    () = msg![env; button setTitleColor:white forState:UIControlStateNormal];
    // FIXME: manually calling layoutSubviews shouldn't be needed?
    () = msg![env; button layoutSubviews];
    let label: id = msg![env; button titleLabel];
    let font: id = if bold {
        msg_class![env; UIFont boldSystemFontOfSize:(17.0 as CGFloat)]
    } else {
        msg_class![env; UIFont systemFontOfSize:(17.0 as CGFloat)]
    };
    () = msg![env; label setFont:font];
    classic::button(env, button, finish, 6.0);
    classic::etch(env, label, false);
    let sel = env.objc.lookup_selector_or_register(selector, &mut env.mem);
    () = msg![env; button addTarget:delegate
                             action:sel
                   forControlEvents:UIControlEventTouchUpInside];
    button
}

/// Builds the glass alert shown above the home screen.
/// It is hidden until [show_delete_dialog].
fn make_delete_dialog(
    env: &mut Environment,
    delegate: id,
    main_view: id,
    screen_size: CGSize,
    localized: &mut LocalizedViews,
) -> DeleteDialog {
    let dimmer: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; dimmer setFrame:(rect(0.0, 0.0, screen_size.width, screen_size.height))];
    let dim_color = ui_color(env, 0.0, 0.0, 0.0, 0.4);
    () = msg![env; dimmer setBackgroundColor:dim_color];
    let cancel_sel = env.objc.lookup_selector_or_register("deleteCancel", &mut env.mem);
    () = msg![env; dimmer addTarget:delegate
                             action:cancel_sel
                   forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; dimmer setHidden:true];
    () = msg![env; main_view addSubview:dimmer];

    let panel_frame = rect(
        (screen_size.width - DELETE_DIALOG_WIDTH) / 2.0,
        (screen_size.height - DELETE_DIALOG_HEIGHT) / 2.0,
        DELETE_DIALOG_WIDTH,
        DELETE_DIALOG_HEIGHT,
    );
    let white: id = msg_class![env; UIColor whiteColor];
    let panel = classic::alert_panel(env, panel_frame);
    () = msg![env; panel setHidden:true];
    () = msg![env; main_view addSubview:panel];

    let title = new_label(
        env,
        rect(12.0, 14.0, DELETE_DIALOG_WIDTH - 24.0, 44.0),
        "",
        17.0,
        true,
        white,
    );
    classic::etch(env, title, false);
    () = msg![env; title setTextAlignment:UITextAlignmentCenter];
    () = msg![env; title setNumberOfLines:2];
    () = msg![env; panel addSubview:title];

    let message_color = white;
    let message = localized.label(
        env,
        rect(12.0, 58.0, DELETE_DIALOG_WIDTH - 24.0, 52.0),
        Text::DeleteAppMessage,
        14.0,
        false,
        message_color,
    );
    classic::etch(env, message, false);
    () = msg![env; message setTextAlignment:UITextAlignmentCenter];
    () = msg![env; message setNumberOfLines:3];
    () = msg![env; panel addSubview:message];

    let button_y = DELETE_DIALOG_HEIGHT - DELETE_DIALOG_BUTTON_HEIGHT - 6.0;
    let half = DELETE_DIALOG_WIDTH / 2.0;
    let cancel = make_alert_button(
        env,
        delegate,
        rect(7.0, button_y, half - 10.0, DELETE_DIALOG_BUTTON_HEIGHT),
        "",
        classic::Finish::BarButton,
        true,
        "deleteCancel",
    );
    localized.button(cancel, Text::Cancel);
    () = msg![env; panel addSubview:cancel];
    let delete = make_alert_button(
        env,
        delegate,
        rect(half + 3.0, button_y, half - 10.0, DELETE_DIALOG_BUTTON_HEIGHT),
        "",
        classic::Finish::BarButton,
        false,
        "deleteConfirm",
    );
    localized.button(delete, Text::Delete);
    () = msg![env; panel addSubview:delete];

    DeleteDialog {
        dimmer,
        panel,
        title,
    }
}

/// How long the delete dialog takes to appear, and the scale its box starts
/// from (it grows to full size while it fades in).
const DELETE_DIALOG_APPEAR_DURATION: Duration = Duration::from_millis(200);
const DELETE_DIALOG_START_SCALE: f64 = 0.8;

/// Opens the delete dialog for the app called `app_name`, with the same
/// pop-in as an old iOS alert: the screen dims and the box grows and fades in.
fn show_delete_dialog(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    dialog: &DeleteDialog,
    app_name: &str,
    language: Language,
) {
    let title = ns_string::from_rust_string(env, language.format(Text::DeleteAppQuestion, &[app_name]));
    () = msg![env; (dialog.title) setText:title];
    release(env, title);
    () = msg![env; (dialog.dimmer) setAlpha:(0.0 as CGFloat)];
    () = msg![env; (dialog.dimmer) setHidden:false];
    () = msg![env; (dialog.panel) setAlpha:(0.0 as CGFloat)];
    () = msg![env; (dialog.panel) setHidden:false];

    animate_for(
        env,
        run_loop,
        delegate,
        DELETE_DIALOG_APPEAR_DURATION,
        |env, t| {
            let (scale, alpha) = pop_dialog_state_at(t, true);
            let transform = CGAffineTransform::make_scale(scale, scale);
            () = msg![env; (dialog.panel) setTransform:transform];
            () = msg![env; (dialog.panel) setAlpha:alpha];
            () = msg![env; (dialog.dimmer) setAlpha:alpha];
        },
    );
}

/// How long the delete dialog takes to disappear. It is the reverse of
/// [show_delete_dialog]: the box shrinks and fades out, and the screen clears.
const DELETE_DIALOG_DISAPPEAR_DURATION: Duration = Duration::from_millis(150);

/// Closes the delete dialog with the reverse of its pop-in animation. This
/// returns once the dialog is hidden.
fn hide_delete_dialog(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    dialog: &DeleteDialog,
) {
    animate_for(
        env,
        run_loop,
        delegate,
        DELETE_DIALOG_DISAPPEAR_DURATION,
        |env, t| {
            let (scale, alpha) = pop_dialog_state_at(t, false);
            let transform = CGAffineTransform::make_scale(scale, scale);
            () = msg![env; (dialog.panel) setTransform:transform];
            () = msg![env; (dialog.panel) setAlpha:alpha];
            () = msg![env; (dialog.dimmer) setAlpha:alpha];
        },
    );
    () = msg![env; (dialog.dimmer) setHidden:true];
    () = msg![env; (dialog.panel) setHidden:true];
}

/// Size of the custom-size keypad card, before it is shrunk to fit the screen.
const CUSTOM_LIMIT_DIALOG_WIDTH: CGFloat = 300.0;
const CUSTOM_LIMIT_DIALOG_HEIGHT: CGFloat = 320.0;
/// Height of the Cancel/Set row at the bottom of the card.
const CUSTOM_LIMIT_ACTION_HEIGHT: CGFloat = 40.0;
/// Where the keypad starts inside the card: below the title, hint and value.
const CUSTOM_LIMIT_KEYPAD_TOP: CGFloat = 84.0;

/// The texts of a [KeypadDialog] and the delegate selectors its buttons call.
struct KeypadSpec {
    title: Text,
    hint: Text,
    key_selector: &'static str,
    cancel_selector: &'static str,
    confirm_selector: &'static str,
}
const RAM_KEYPAD: KeypadSpec = KeypadSpec {
    title: Text::RamLimiter,
    hint: Text::RamSizeHint,
    key_selector: "memoryLimitCustomKey:",
    cancel_selector: "memoryLimitCustomCancel",
    confirm_selector: "memoryLimitCustomConfirm",
};
const DATE_KEYPAD: KeypadSpec = KeypadSpec {
    title: Text::Date,
    hint: Text::DateHint,
    key_selector: "dateCustomKey:",
    cancel_selector: "dateCustomCancel",
    confirm_selector: "dateCustomConfirm",
};

/// The "Custom…" keypad: a dimmed screen and a card showing the value being
/// typed above a tray of digit keys, in the style of the delete dialog below.
/// It is hidden until [show_keypad_dialog].
struct KeypadDialog {
    /// Covers the picker. Tapping it cancels.
    dimmer: id,
    /// The card with the digits and the value.
    panel: id,
    /// Shows what the typed digits currently mean ("10 MB", "2012-12-25").
    value: id,
}

/// Builds one key of a keypad.
fn make_keypad_key(
    env: &mut Environment,
    delegate: id,
    frame: CGRect,
    title: &str,
    tag: NSInteger,
    color: id,
    selector: &'static str,
) -> id {
    let button: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; button setFrame:frame];
    let clear: id = msg_class![env; UIColor clearColor];
    () = msg![env; button setBackgroundColor:clear];
    let text = ns_string::from_rust_string(env, title.to_string());
    () = msg![env; button setTitle:text forState:UIControlStateNormal];
    release(env, text);
    () = msg![env; button setTitleColor:color forState:UIControlStateNormal];
    // FIXME: manually calling layoutSubviews shouldn't be needed?
    () = msg![env; button layoutSubviews];
    let label: id = msg![env; button titleLabel];
    let font: id = msg_class![env; UIFont boldSystemFontOfSize:(20.0 as CGFloat)];
    () = msg![env; label setFont:font];
    // The key's meaning travels as the button's tag, so one delegate method
    // handles every digit plus Delete.
    () = msg![env; button setTag:tag];
    let sel = env.objc.lookup_selector_or_register(selector, &mut env.mem);
    () = msg![env; button addTarget:delegate
                             action:sel
                   forControlEvents:UIControlEventTouchUpInside];
    button
}

/// Builds a keypad (see [KeypadDialog]).
fn make_keypad_dialog(
    env: &mut Environment,
    delegate: id,
    main_view: id,
    screen_size: CGSize,
    localized: &mut LocalizedViews,
    spec: &KeypadSpec,
) -> KeypadDialog {
    let dimmer: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; dimmer setFrame:(rect(0.0, 0.0, screen_size.width, screen_size.height))];
    let dim_color = ui_color(env, 0.0, 0.0, 0.0, 0.4);
    () = msg![env; dimmer setBackgroundColor:dim_color];
    let cancel_sel = env.objc.lookup_selector_or_register(spec.cancel_selector, &mut env.mem);
    () = msg![env; dimmer addTarget:delegate
                             action:cancel_sel
                   forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; dimmer setHidden:true];
    () = msg![env; main_view addSubview:dimmer];

    // Like the delete dialog, but the card shrinks to fit: the keypad has to
    // work on a 480x320 screen as well as on a tall one.
    let width = (screen_size.width - 24.0)
        .min(CUSTOM_LIMIT_DIALOG_WIDTH)
        .max(190.0);
    let height = (screen_size.height - 24.0)
        .min(CUSTOM_LIMIT_DIALOG_HEIGHT)
        .max(220.0);
    let white: id = msg_class![env; UIColor whiteColor];
    let panel = classic::alert_panel(
        env,
        rect(
            (screen_size.width - width) / 2.0,
            (screen_size.height - height) / 2.0,
            width,
            height,
        ),
    );
    () = msg![env; panel setHidden:true];
    () = msg![env; main_view addSubview:panel];

    let black = white;
    let title = localized.label(
        env,
        rect(10.0, 8.0, width - 20.0, 22.0),
        spec.title,
        16.0,
        true,
        black,
    );
    () = msg![env; title setTextAlignment:UITextAlignmentCenter];
    () = msg![env; panel addSubview:title];

    let hint_color = white;
    let hint = localized.label(
        env,
        rect(10.0, 30.0, width - 20.0, 16.0),
        spec.hint,
        11.0,
        false,
        hint_color,
    );
    () = msg![env; hint setTextAlignment:UITextAlignmentCenter];
    () = msg![env; panel addSubview:hint];

    let blue = white;
    let value = new_label(
        env,
        rect(10.0, 48.0, width - 20.0, 30.0),
        "—",
        22.0,
        true,
        blue,
    );
    () = msg![env; value setTextAlignment:UITextAlignmentCenter];
    () = msg![env; panel addSubview:value];

    // 1-9, then Delete and 0, so the layout matches a phone keypad.
    let keys = [
        ["1", "2", "3"],
        ["4", "5", "6"],
        ["7", "8", "9"],
        ["", "0", ""],
    ];
    let keypad_height = (height - CUSTOM_LIMIT_ACTION_HEIGHT - CUSTOM_LIMIT_KEYPAD_TOP)
        .max(4.0 * 28.0);
    let key_height = keypad_height / 4.0;
    let key_width = width / 3.0;
    for (row, row_keys) in keys.iter().enumerate() {
        for (column, key) in row_keys.iter().enumerate() {
            let backspace = (row, column) == (3, 0);
            if key.is_empty() && !backspace {
                continue;
            }
            let tag = if backspace {
                CUSTOM_LIMIT_BACKSPACE_KEY as NSInteger
            } else {
                key.parse::<NSInteger>().unwrap_or(0)
            };
            let button = make_keypad_key(
                env,
                delegate,
                rect(
                    column as CGFloat * key_width,
                    CUSTOM_LIMIT_KEYPAD_TOP + row as CGFloat * key_height,
                    key_width,
                    key_height,
                ),
                key,
                tag,
                blue,
                spec.key_selector,
            );
            if backspace {
                localized.button(button, Text::Backspace);
            }
            () = msg![env; panel addSubview:button];
        }
    }

    let separator_color = ui_color(env, 0.82, 0.83, 0.85, 1.0);
    let actions_top = height - CUSTOM_LIMIT_ACTION_HEIGHT;
    let separator = new_view(env, rect(0.0, actions_top, width, 1.0), separator_color);
    () = msg![env; panel addSubview:separator];
    let half = width / 2.0;
    let v_separator = new_view(
        env,
        rect(half, actions_top, 1.0, CUSTOM_LIMIT_ACTION_HEIGHT),
        separator_color,
    );
    () = msg![env; panel addSubview:v_separator];
    let cancel = make_alert_button(
        env,
        delegate,
        rect(6.0, actions_top + 2.0, half - 9.0, CUSTOM_LIMIT_ACTION_HEIGHT - 6.0),
        "",
        classic::Finish::BarButton,
        false,
        spec.cancel_selector,
    );
    localized.button(cancel, Text::Cancel);
    () = msg![env; panel addSubview:cancel];
    let set = make_alert_button(
        env,
        delegate,
        rect(half + 3.0, actions_top + 2.0, half - 9.0, CUSTOM_LIMIT_ACTION_HEIGHT - 6.0),
        "",
        classic::Finish::Selected,
        true,
        spec.confirm_selector,
    );
    localized.button(set, Text::Set);
    () = msg![env; panel addSubview:set];

    KeypadDialog {
        dimmer,
        panel,
        value,
    }
}

/// Shows the keypad with `text` as its value line.
fn show_keypad_dialog(env: &mut Environment, dialog: &KeypadDialog, text: &str) {
    set_keypad_dialog_text(env, dialog, text);
    () = msg![env; (dialog.dimmer) setHidden:false];
    () = msg![env; (dialog.panel) setHidden:false];
}

/// Hides the keypad without changing the setting.
fn hide_keypad_dialog(env: &mut Environment, dialog: &KeypadDialog) {
    () = msg![env; (dialog.dimmer) setHidden:true];
    () = msg![env; (dialog.panel) setHidden:true];
}

/// Updates the value line of the keypad.
fn set_keypad_dialog_text(env: &mut Environment, dialog: &KeypadDialog, text: &str) {
    let text = ns_string::from_rust_string(env, text.to_owned());
    () = msg![env; (dialog.value) setText:text];
    release(env, text);
}

fn quick_options_trainer_enabled(options: &Options) -> bool {
    !options.trainer_disabled
}

fn quick_options_trainer_argument(enabled: bool) -> &'static str {
    if enabled {
        "--trainer"
    } else {
        "--no-trainer"
    }
}

fn quick_options_force_composition_argument(enabled: bool) -> &'static str {
    if enabled {
        "--force-composition"
    } else {
        "--no-force-composition"
    }
}

fn quick_options_rotation_fix_argument(enabled: bool) -> &'static str {
    if enabled {
        "--rotation-fix"
    } else {
        "--no-rotation-fix"
    }
}

/// `--no-gles3` pretends the GPU has no OpenGL ES 3.0 support; `--gles3`
/// (the explicit "off" of the switch) restores the default.
fn quick_options_no_gles3_argument(enabled: bool) -> &'static str {
    if enabled {
        "--no-gles3"
    } else {
        "--gles3"
    }
}

fn quick_options_legacy_gles_buffers_argument(enabled: bool) -> &'static str {
    if enabled {
        "--legacy-gles-buffers"
    } else {
        "--no-legacy-gles-buffers"
    }
}

/// Whether the options already ask for the "Stretch fix" pair, so the
/// Settings switch starts out on instead of "untouched".
fn stretch_fix_requested(options: &Options) -> Option<bool> {
    (options.landscape_uiscreen_bounds && options.present_rotate == Some(0)).then_some(true)
}

/// Launch arguments for the "Stretch fix" switch. The fix is the pair
/// `--landscape-uiscreen-bounds --present-rotate=0`: an app that asks
/// `UIScreen` for its size while its view is still detached gets landscape
/// bounds, and its frame is presented without the automatic rotation that
/// stretched the portrait buffer into a landscape window. The "off" pair
/// names both options explicitly, like the other tri-state switches, so a
/// global default (or a `TOUCHHLE_LANDSCAPE_UISCREEN_BOUNDS` from the
/// environment) is cleared when the user turned the switch off.
fn quick_options_stretch_fix_arguments(enabled: bool) -> Vec<String> {
    if enabled {
        vec![
            "--landscape-uiscreen-bounds".to_string(),
            "--present-rotate=0".to_string(),
        ]
    } else {
        vec![
            "--no-landscape-uiscreen-bounds".to_string(),
            "--no-present-rotate".to_string(),
        ]
    }
}

fn quick_options_fix_movie_player_argument(enabled: bool) -> &'static str {
    if enabled {
        "--fix-movie-player"
    } else {
        "--no-fix-movie-player"
    }
}

fn quick_options_fix_text_argument(enabled: bool) -> &'static str {
    if enabled {
        "--fix-text"
    } else {
        "--no-fix-text"
    }
}

/// Launch arguments for the compatibility fix switches. An untouched switch
/// (`None`) emits nothing; explicitly set switches supply global defaults.
/// App-specific options (e.g. GTA III) are applied after these arguments.
fn quick_options_fix_arguments(
    rotation_fix: Option<bool>,
    fix_movie_player: Option<bool>,
    fix_text: Option<bool>,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(enabled) = rotation_fix {
        args.push(quick_options_rotation_fix_argument(enabled).to_string());
    }
    if let Some(enabled) = fix_movie_player {
        args.push(quick_options_fix_movie_player_argument(enabled).to_string());
    }
    if let Some(enabled) = fix_text {
        args.push(quick_options_fix_text_argument(enabled).to_string());
    }
    args
}

/// Launch arguments for the Display section's FPS limiter and the Emulation
/// section's RAM limiter. `None` means "Default": nothing is emitted, so the
/// command line and the app-specific options files stay in charge.
fn quick_options_limiter_arguments(
    fps_limit: Option<FpsLimit>,
    memory_limit_mb: Option<u32>,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(limit) = fps_limit {
        args.push(format!("--fps-limit={}", limit.short_name()));
    }
    if let Some(mb) = memory_limit_mb {
        args.push(format!("--memory-limit={mb}"));
    }
    args
}

/// Returns `(native_enabled, switch_enabled)` for the probed ANGLE state.
fn quick_options_gles_native_state(options: &Options, angle_available: bool) -> (bool, bool) {
    (options.gles_native || !angle_available, angle_available)
}

/// Launch argument matching the "GLES Native" switch. Always emitted so that
/// the switch's choice overrides the base default, before per-app options.
fn quick_options_gles_native_argument(enabled: bool) -> &'static str {
    if enabled {
        "--gles-native"
    } else {
        "--no-gles-native"
    }
}

#[cfg(test)]
mod quick_options_trainer_tests {
    use super::*;

    #[test]
    fn trainer_toggle_defaults_off_and_emits_explicit_launch_option() {
        let mut options = Options::default();

        let mut enabled = quick_options_trainer_enabled(&options);
        assert!(!enabled);
        assert_eq!(quick_options_trainer_argument(enabled), "--no-trainer");

        options.parse_argument("--trainer").unwrap();
        enabled = quick_options_trainer_enabled(&options);
        assert!(enabled);
        assert_eq!(quick_options_trainer_argument(enabled), "--trainer");

        options.parse_argument("--no-trainer").unwrap();
        enabled = quick_options_trainer_enabled(&options);
        assert!(!enabled);
        assert_eq!(quick_options_trainer_argument(enabled), "--no-trainer");
    }
}

#[cfg(test)]
mod quick_options_gles_native_tests {
    use super::*;

    #[test]
    fn gles_native_switch_follows_backend_availability_and_option_state() {
        let mut options = Options::default();

        let (mut enabled, mut switch_enabled) = quick_options_gles_native_state(&options, true);
        assert!(!enabled);
        assert!(switch_enabled);
        assert_eq!(
            quick_options_gles_native_argument(enabled),
            "--no-gles-native"
        );

        (enabled, switch_enabled) = quick_options_gles_native_state(&options, false);
        assert!(enabled);
        assert!(!switch_enabled);
        assert_eq!(quick_options_gles_native_argument(enabled), "--gles-native");

        options.parse_argument("--gles-native").unwrap();
        (enabled, switch_enabled) = quick_options_gles_native_state(&options, true);
        assert!(enabled);
        assert!(switch_enabled);
        assert_eq!(quick_options_gles_native_argument(enabled), "--gles-native");

        (enabled, switch_enabled) = quick_options_gles_native_state(&options, false);
        assert!(enabled);
        assert!(!switch_enabled);

        options.parse_argument("--no-gles-native").unwrap();
        (enabled, switch_enabled) = quick_options_gles_native_state(&options, true);
        assert!(!enabled);
        assert!(switch_enabled);
        assert_eq!(
            quick_options_gles_native_argument(enabled),
            "--no-gles-native"
        );
    }
}

#[cfg(test)]
mod quick_options_force_composition_tests {
    use super::*;

    #[test]
    fn switch_argument_explicitly_sets_or_clears_the_option() {
        assert_eq!(
            quick_options_force_composition_argument(true),
            "--force-composition"
        );
        assert_eq!(
            quick_options_force_composition_argument(false),
            "--no-force-composition"
        );
    }
}

#[cfg(test)]
mod quick_options_no_gles3_tests {
    use super::*;

    #[test]
    fn switch_emits_explicit_arguments_both_ways() {
        assert_eq!(quick_options_no_gles3_argument(true), "--no-gles3");
        assert_eq!(quick_options_no_gles3_argument(false), "--gles3");
    }

    #[test]
    fn an_untouched_switch_keeps_options_file_defaults() {
        // "default" (what a never-flipped switch is saved as) must not emit
        // anything, so an app-specific --no-gles3 in the options files still
        // applies; flipping the switch sets the global preference.
        let mut setting = None;
        set_bool_override(optional_bool(setting), &mut setting);
        assert_eq!(setting, None);

        set_bool_override("true", &mut setting);
        assert_eq!(setting, Some(true));
        set_bool_override("false", &mut setting);
        assert_eq!(setting, Some(false));
    }
}

#[cfg(test)]
mod quick_options_legacy_gles_buffers_tests {
    use super::*;

    #[test]
    fn switch_emits_explicit_arguments_both_ways() {
        assert_eq!(
            quick_options_legacy_gles_buffers_argument(true),
            "--legacy-gles-buffers"
        );
        assert_eq!(
            quick_options_legacy_gles_buffers_argument(false),
            "--no-legacy-gles-buffers"
        );
    }

    #[test]
    fn the_saved_file_round_trips_all_three_states() {
        assert_eq!(optional_bool(None), "default");
        assert_eq!(optional_bool(Some(true)), "true");
        assert_eq!(optional_bool(Some(false)), "false");

        let mut setting = None;
        set_bool_override(optional_bool(setting), &mut setting);
        assert_eq!(setting, None);
        set_bool_override("true", &mut setting);
        assert_eq!(setting, Some(true));
        set_bool_override("false", &mut setting);
        assert_eq!(setting, Some(false));
    }
}

#[cfg(test)]
mod quick_options_stretch_fix_tests {
    use super::*;

    #[test]
    fn switch_emits_the_landscape_bounds_and_zero_rotation_pair() {
        assert_eq!(
            quick_options_stretch_fix_arguments(true),
            vec!["--landscape-uiscreen-bounds", "--present-rotate=0"]
        );
        // Turning it off names both options explicitly, so a global default
        // (an earlier launch's argument, or the environment variable the
        // Options default reads) is cleared instead of staying in effect.
        assert_eq!(
            quick_options_stretch_fix_arguments(false),
            vec!["--no-landscape-uiscreen-bounds", "--no-present-rotate"]
        );
    }

    #[test]
    fn the_arguments_parse_back_into_the_same_options() {
        // Start from the "off" state explicitly so the test does not depend
        // on TOUCHHLE_LANDSCAPE_UISCREEN_BOUNDS or any default.
        let mut options = Options::default();
        for arg in quick_options_stretch_fix_arguments(false) {
            assert!(options.parse_argument(&arg).unwrap(), "{arg}");
        }
        assert!(!options.landscape_uiscreen_bounds);
        assert_eq!(options.present_rotate, None);

        for arg in quick_options_stretch_fix_arguments(true) {
            assert!(options.parse_argument(&arg).unwrap(), "{arg}");
        }
        assert!(options.landscape_uiscreen_bounds);
        assert_eq!(options.present_rotate, Some(0));

        // An earlier option may have picked another angle; the "off"
        // arguments have to clear it rather than leave it in place.
        assert!(options.parse_argument("--present-rotate=180").unwrap());
        for arg in quick_options_stretch_fix_arguments(false) {
            assert!(options.parse_argument(&arg).unwrap(), "{arg}");
        }
        assert!(!options.landscape_uiscreen_bounds);
        assert_eq!(options.present_rotate, None);
    }
}

#[cfg(test)]
mod quick_options_fix_tests {
    use super::*;

    #[test]
    fn switches_emit_explicit_arguments_both_ways() {
        assert_eq!(quick_options_rotation_fix_argument(true), "--rotation-fix");
        assert_eq!(
            quick_options_rotation_fix_argument(false),
            "--no-rotation-fix"
        );
        assert_eq!(
            quick_options_fix_movie_player_argument(true),
            "--fix-movie-player"
        );
        assert_eq!(
            quick_options_fix_movie_player_argument(false),
            "--no-fix-movie-player"
        );
        assert_eq!(quick_options_fix_text_argument(true), "--fix-text");
        assert_eq!(quick_options_fix_text_argument(false), "--no-fix-text");

        assert!(quick_options_fix_arguments(None, None, None).is_empty());
        assert_eq!(
            quick_options_fix_arguments(Some(true), None, None),
            vec!["--rotation-fix"]
        );
        assert_eq!(
            quick_options_fix_arguments(None, Some(false), None),
            vec!["--no-fix-movie-player"]
        );
        assert_eq!(
            quick_options_fix_arguments(Some(false), Some(true), Some(true)),
            vec!["--no-rotation-fix", "--fix-movie-player", "--fix-text"]
        );
        assert_eq!(
            quick_options_fix_arguments(None, None, Some(false)),
            vec!["--no-fix-text"]
        );
    }

    #[test]
    fn saved_overrides_round_trip_without_cancelling_cli_flags() {
        // An untouched switch is saved as "default" and must not emit an
        // argument, so app-specific defaults (e.g. GTA III) still apply.
        let mut setting = None;
        assert_eq!(optional_bool(setting), "default");
        set_bool_override(optional_bool(setting), &mut setting);
        assert_eq!(setting, None);

        set_bool_override("true", &mut setting);
        assert_eq!(setting, Some(true));
        set_bool_override("false", &mut setting);
        assert_eq!(setting, Some(false));

        // A flag passed on the command line is an explicit choice that a
        // saved "default" line must not erase.
        let mut setting = Some(true);
        set_bool_override("default", &mut setting);
        assert_eq!(setting, Some(true));

        // Unknown values must not turn an explicit override into a default
        // (or the other way round).
        set_bool_override("garbage", &mut setting);
        assert_eq!(setting, Some(true));
    }
}

#[cfg(test)]
mod limiter_option_tests {
    use super::*;

    #[test]
    fn fps_limit_choices_map_to_arguments_and_back() {
        assert_eq!(FpsLimit::Fps15.short_name(), "15");
        assert_eq!(FpsLimit::Fps30.short_name(), "30");
        assert_eq!(FpsLimit::Fps60.short_name(), "60");
        assert_eq!(FpsLimit::Off.short_name(), "off");
        for choice in [FpsLimit::Fps15, FpsLimit::Fps30, FpsLimit::Fps60, FpsLimit::Off] {
            assert_eq!(FpsLimit::from_short_name(choice.short_name()), Some(choice));
        }
        assert_eq!(FpsLimit::from_short_name("default"), None);
        assert_eq!(FpsLimit::from_short_name("45"), None);
        assert_eq!(FpsLimit::Fps15.segment_index(), 1);
        assert_eq!(FpsLimit::Fps30.segment_index(), 2);
        assert_eq!(FpsLimit::Fps60.segment_index(), 3);
        assert_eq!(FpsLimit::Off.segment_index(), 4);
    }

    #[test]
    fn ram_limiter_choices_map_to_labels_and_tags() {
        assert_eq!(memory_limit_label(Language::English, None), "Default");
        assert_eq!(memory_limit_label(Language::English, Some(128)), "128 MB");
        assert_eq!(memory_limit_label(Language::English, Some(512)), "512 MB");
        assert_eq!(memory_limit_label(Language::English, Some(1024)), "1 GB");
        assert_eq!(memory_limit_label(Language::English, Some(2048)), "2 GB");

        assert_eq!(memory_limit_label(Language::English, Some(32)), "32 MB");
        assert_eq!(memory_limit_label(Language::English, Some(64)), "64 MB");
        assert_eq!(memory_limit_label(Language::English, Some(3000)), "3000 MB");
        // A size that isn't a round number of gigabytes stays in megabytes.
        assert_eq!(memory_limit_label(Language::English, Some(1536)), "1536 MB");
        assert_eq!(memory_limit_label(Language::English, Some(3072)), "3 GB");

        for (idx, choice) in MEMORY_LIMIT_CHOICES.iter().enumerate() {
            assert_eq!(memory_limit_tag(*choice), idx as i32);
            assert_eq!(memory_limit_choice(Some(idx as i32)), *choice);
        }
        // A size that isn't a preset keeps the "Custom…" row ticked.
        assert_eq!(memory_limit_tag(Some(10)), MEMORY_LIMIT_CUSTOM_TAG);
        assert_eq!(memory_limit_tag(Some(3000)), MEMORY_LIMIT_CUSTOM_TAG);
        // The "Custom…" row names no size of its own, so it applies nothing.
        assert_eq!(memory_limit_choice(Some(MEMORY_LIMIT_CUSTOM_TAG)), None);
        assert_eq!(memory_limit_choice(Some(i32::MAX)), None);
    }

    #[test]
    fn custom_ram_limiter_sizes_are_typed_in_megabytes() {
        assert_eq!(custom_memory_limit_mb("10"), Some(10));
        assert_eq!(custom_memory_limit_mb("3000"), Some(3000));
        assert_eq!(custom_memory_limit_mb("1"), Some(1));
        assert_eq!(custom_memory_limit_mb("3072"), Some(3072));
        // One digit too many is clamped rather than refused.
        assert_eq!(custom_memory_limit_mb("5000"), Some(CUSTOM_LIMIT_MAX_MB));
        // Nothing to apply.
        assert_eq!(custom_memory_limit_mb(""), None);
        assert_eq!(custom_memory_limit_mb("0"), None);
        assert_eq!(custom_memory_limit_mb("0000"), None);
        assert_eq!(custom_memory_limit_mb("12a"), None);
        assert_eq!(custom_memory_limit_mb("12345"), None);
        // The keypad echoes the size the way the dropdown would name it.
        assert_eq!(custom_memory_limit_display(""), "—");
        assert_eq!(custom_memory_limit_display("10"), "10 MB");
        assert_eq!(custom_memory_limit_display("3000"), "3000 MB");
        assert_eq!(custom_memory_limit_display("3072"), "3 GB");
        assert_eq!(custom_memory_limit_display("0"), "0 MB");
    }

    #[test]
    fn the_ram_limiter_dropdown_ends_with_a_custom_row() {
        let spec = memory_limit_dropdown_spec(Language::English);
        assert_eq!(spec.entries.len(), MEMORY_LIMIT_CHOICES.len() + 1);
        let (title, tag) = spec.entries.last().unwrap();
        assert_eq!(title.as_str(), "Custom…");
        assert_eq!(*tag, MEMORY_LIMIT_CUSTOM_TAG as NSInteger);
        // Every preset keeps the tag its position gives it.
        for (idx, (title, tag)) in spec.entries.iter().enumerate().take(MEMORY_LIMIT_CHOICES.len())
        {
            assert_eq!(*tag, idx as NSInteger);
            assert_eq!(title.as_str(), memory_limit_label(Language::English, MEMORY_LIMIT_CHOICES[idx]).as_str());
        }
    }

    #[test]
    fn limiter_arguments_are_only_emitted_for_explicit_choices() {
        assert!(quick_options_limiter_arguments(None, None).is_empty());
        assert_eq!(
            quick_options_limiter_arguments(Some(FpsLimit::Fps30), None),
            vec!["--fps-limit=30"]
        );
        assert_eq!(
            quick_options_limiter_arguments(None, Some(1024)),
            vec!["--memory-limit=1024"]
        );
        assert_eq!(
            quick_options_limiter_arguments(Some(FpsLimit::Off), Some(256)),
            vec!["--fps-limit=off", "--memory-limit=256"]
        );
    }
}

#[cfg(test)]
mod unlock_animation_tests {
    use super::*;

    #[test]
    fn ios4_unlock_flies_in_radially_from_off_screen_to_grid_slots() {
        let screen = CGSize {
            width: 320.0,
            height: 460.0,
        };
        let mut centers = Vec::new();
        let mut label_offsets = Vec::new();
        for row in 0..4 {
            for col in 0..3 {
                centers.push(CGPoint {
                    x: 69.0 + (col as CGFloat) * 91.0,
                    y: 80.0 + (row as CGFloat) * 88.0,
                });
                label_offsets.push(44.0);
            }
        }
        let targets = compute_unlock_cell_targets(&centers, &label_offsets, screen);
        assert_eq!(targets.len(), 12);

        // Every cell starts completely off-screen at t = 0.0 and lands at its
        // resting slot with identity scale and full opacity at t = 1.0.
        for (center, target) in centers.iter().zip(targets.iter()) {
            let (dx0, dy0, _, scale0, alpha0) = unlock_cell_state_at(target, 0.0);
            let start_x = center.x + dx0;
            let start_y = center.y + dy0;
            let off_screen = start_x < -ICON_SIZE.width / 2.0
                || start_x > screen.width + ICON_SIZE.width / 2.0
                || start_y < -ICON_SIZE.height / 2.0
                || start_y > screen.height + ICON_SIZE.height / 2.0;
            assert!(off_screen);
            assert!((scale0 - HOME_UNLOCK_START_SCALE).abs() < 1e-4);
            assert_eq!(alpha0, 0.0);

            let (dx1, dy1, label_dy1, scale1, alpha1) = unlock_cell_state_at(target, 1.0);
            assert!(dx1.abs() < 1e-4);
            assert!(dy1.abs() < 1e-4);
            assert!(label_dy1.abs() < 1e-4);
            assert!((scale1 - 1.0).abs() < 1e-4);
            assert!((alpha1 - 1.0).abs() < 1e-4);
        }

        // Corner cells are staggered behind inner cells.
        assert!(targets[0].norm_dist > targets[4].norm_dist);
    }
}

#[cfg(test)]
mod pop_dialog_animation_tests {
    use super::*;

    #[test]
    fn settings_and_delete_share_centered_pop_profile_and_timing() {
        assert_eq!(DELETE_DIALOG_APPEAR_DURATION, Duration::from_millis(200));
        assert_eq!(DELETE_DIALOG_DISAPPEAR_DURATION, Duration::from_millis(150));

        let (open_scale_0, open_alpha_0) = pop_dialog_state_at(0.0, true);
        assert!((open_scale_0 - DELETE_DIALOG_START_SCALE as CGFloat).abs() < 1e-5);
        assert_eq!(open_alpha_0, 0.0);

        let (open_scale_1, open_alpha_1) = pop_dialog_state_at(1.0, true);
        assert!((open_scale_1 - 1.0).abs() < 1e-5);
        assert!((open_alpha_1 - 1.0).abs() < 1e-5);

        let (close_scale_0, close_alpha_0) = pop_dialog_state_at(0.0, false);
        assert!((close_scale_0 - 1.0).abs() < 1e-5);
        assert!((close_alpha_0 - 1.0).abs() < 1e-5);

        let (close_scale_1, close_alpha_1) = pop_dialog_state_at(1.0, false);
        assert!((close_scale_1 - DELETE_DIALOG_START_SCALE as CGFloat).abs() < 1e-5);
        assert_eq!(close_alpha_1, 0.0);

        let (mid_open_scale, mid_open_alpha) = pop_dialog_state_at(0.5, true);
        let (mid_close_scale, mid_close_alpha) = pop_dialog_state_at(0.5, false);
        assert!(mid_open_scale > 0.95 && mid_open_alpha > 0.85);
        assert!((mid_open_alpha + mid_close_alpha - 1.0).abs() < 1e-5);
        assert!(mid_close_scale < 0.85);
    }
}

#[cfg(test)]
mod date_setting_tests {
    use super::*;

    #[test]
    fn date_keypad_shows_the_missing_digits() {
        assert_eq!(date_input_display(""), "YYYY-MM-DD");
        assert_eq!(date_input_display("20121"), "2012-1M-DD");
        assert_eq!(date_input_display("20121225"), "2012-12-25");
        let date = GuestDate::parse("20121225");
        assert_eq!(date_label(Language::English, date), "2012-12-25");
        assert_eq!(date_label(Language::English, None), "Default");
    }
}
