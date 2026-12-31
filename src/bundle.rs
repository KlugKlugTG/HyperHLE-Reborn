/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Utilities for working with bundles. So far we are only interested in the
//! application bundle.
//!
//! Relevant Apple documentation:
//! * [Bundle Programming Guide](https://developer.apple.com/library/archive/documentation/CoreFoundation/Conceptual/CFBundles/Introduction/Introduction.html)
//!   * [Anatomy of an iOS Application Bundle](https://developer.apple.com/library/archive/documentation/CoreFoundation/Conceptual/CFBundles/BundleTypes/BundleTypes.html)
//! * [Bundle Resources](https://developer.apple.com/documentation/bundleresources?language=objc)

use crate::fs::{BundleData, Fs, GuestPath, GuestPathBuf};
use crate::image::{Image, load_image_cached};
use crate::property_list;
use crate::window::{DeviceFamily, DeviceOrientation};
use plist::dictionary::Dictionary;
use plist::Value;

#[derive(Debug)]
pub struct Bundle {
    path: GuestPathBuf,
    plist: Dictionary,
    /// Immutable metadata used at every guest/JIT dispatch boundary. Avoid
    /// hashing the Info.plist dictionary for a value that never changes.
    identifier: String,
}

impl Bundle {
    /// See [Fs::new] for meaning of `read_only_mode`.
    pub fn new_bundle_and_fs_from_host_path(
        mut bundle_data: BundleData,
        read_only_mode: bool,
    ) -> Result<(Bundle, Fs), String> {
        let plist_bytes = bundle_data.read_plist()?;

        let plist = property_list::read(&plist_bytes)
            .map_err(|error| format!("Could not deserialize Info.plist: {error}"))?;

        let plist = plist
            .into_dictionary()
            .ok_or_else(|| "plist root value is not a dictionary".to_string())?;

        let bundle_name = format!(
            "{}.app",
            if let Some(canonical) = plist.get("CFBundleName") {
                canonical.as_string().unwrap()
            } else {
                bundle_data.bundle_name()
            }
        );
        let bundle_id = plist["CFBundleIdentifier"].as_string().unwrap().to_owned();

        let (fs, guest_path) = Fs::new(bundle_data, bundle_name, &bundle_id, read_only_mode);

        let bundle = Bundle {
            path: guest_path,
            plist,
            identifier: bundle_id,
        };

        Ok((bundle, fs))
    }

    /// Create a fake bundle (see [crate::Environment::new_without_app]).
    pub fn new_fake_bundle() -> Bundle {
        Bundle {
            path: GuestPathBuf::from(String::new()),
            plist: Dictionary::new(),
            identifier: "org.touchhle.app-picker".to_owned(),
        }
    }

    pub fn bundle_path(&self) -> &GuestPath {
        &self.path
    }

    pub fn bundle_identifier(&self) -> &str {
        &self.identifier
    }

    pub fn bundle_version(&self) -> &str {
        self.plist
            .get("CFBundleVersion")
            .or_else(|| self.plist.get("CFBundleShortVersionString"))
            .and_then(|v| v.as_string())
            .unwrap_or("0")
    }

    pub(crate) fn short_version(&self) -> &str {
        self.plist
            .get("CFBundleShortVersionString")
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| self.bundle_version())
    }

    pub fn bundle_localizations(&self) -> &[Value] {
        static EMPTY_VAL: Vec<Value> = Vec::new();
        self.plist
            .get("CFBundleLocalizations")
            .and_then(|v| v.as_array())
            .unwrap_or(&EMPTY_VAL)
    }

    /// Canonical name for the bundle according to Info.plist
    pub fn canonical_bundle_name(&self) -> Option<&str> {
        self.plist
            .get("CFBundleName")
            .map(|name| name.as_string().unwrap())
    }

    /// Name for the bundle, either the canonical name or, if there isn't one,
    /// the name this bundle has in the filesystem.
    pub fn bundle_name(&self) -> &str {
        self.path.file_name().unwrap().strip_suffix(".app").unwrap()
    }

    pub fn display_name(&self) -> &str {
        if let Some(display_name) = self.plist.get("CFBundleDisplayName") {
            display_name.as_string().unwrap()
        } else {
            ""
        }
    }

    /// Older linkers omit the SDK field in LC_VERSION_MIN_IPHONEOS. Xcode
    /// records the build SDK separately from the minimum deployment target.
    pub(crate) fn build_sdk_major(&self) -> Option<u32> {
        self.build_sdk_version().map(|(major, _)| major)
    }

    pub(crate) fn build_sdk_version(&self) -> Option<(u32, u32)> {
        let sdk = self.plist.get("DTSDKName")?.as_string()?;
        let mut parts = sdk.strip_prefix("iphoneos")?.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        Some((major, minor))
    }

    pub fn minimum_os_version(&self) -> Option<String> {
        // `MinimumOSVersion` is documented as a string (e.g. "3.0"), but some
        // bundles — particularly 64-bit App Store builds — encode it as a
        // real number (3.0) or integer (3) in their binary Info.plist.
        // `as_string().unwrap()` panicked on those, taking down the whole
        // emulator. Accept any of those encodings and normalise to a string.
        self.plist.get("MinimumOSVersion").and_then(|v| {
            if let Some(s) = v.as_string() {
                Some(s.to_string())
            } else if let Some(i) = v.as_signed_integer() {
                Some(i.to_string())
            } else if let Some(u) = v.as_unsigned_integer() {
                Some(u.to_string())
            } else {
                v.as_real().map(|r| {
                    // Format e.g. 3.0 as "3", 6.1 as "6.1" — the consumer in
                    // lib.rs parses major/minor numerically and tolerates a
                    // missing minor component.
                    if r.fract() == 0.0 {
                        format!("{}", r as i64)
                    } else {
                        format!("{}", r)
                    }
                })
            }
        })
    }

    /// Return positive requirements. In the dictionary form, false excludes
    /// a feature rather than requiring it.
    pub fn required_device_capabilities(&self) -> Vec<&str> {
        match self.plist.get("UIRequiredDeviceCapabilities") {
            Some(Value::Dictionary(dict)) => dict
                .iter()
                .filter(|(_, value)| value.as_boolean() == Some(true))
                .map(|(key, _)| key.as_str())
                .collect(),
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_string).collect(),
            _ => Vec::new(),
        }
    }

    /// A pinned model takes precedence within a supported device class. In
    /// Auto mode the screen match is only a preference. Apps can also use
    /// the hardware identifier to choose resources for the required GPU.
    pub(crate) fn select_device_family(
        &self,
        pinned: Option<DeviceFamily>,
        screen_match: Option<DeviceFamily>,
    ) -> DeviceFamily {
        let families = self.device_family_array();
        let supports = |model: &DeviceFamily| {
            families
                .iter()
                .any(|family| family.is_ipad() == model.is_ipad())
        };
        if let Some(model) = pinned {
            if supports(&model) {
                return model;
            }
            log!("Warning: {model:?} is outside the app's device families {families:?}, ignoring.");
        }

        // Preserve the historical phone preference for universal apps.
        let model = screen_match.filter(supports).unwrap_or_else(|| {
            if supports(&DeviceFamily::iPhone) {
                // The last phone without a Retina display was sold until iOS 6
                // came out. Apps for iOS 6 and newer are made for the display
                // of the later ones, and some have no smaller graphics: My Om
                // Nom draws everything twice as large as the screen on it.
                // https://en.wikipedia.org/wiki/IPhone_3GS
                if self.minimum_os_version_number() >= (6, 0) {
                    DeviceFamily::iPhone4
                } else {
                    DeviceFamily::iPhone3GS
                }
            } else {
                DeviceFamily::iPad2
            }
        });
        if self.required_device_capabilities().contains(&"opengles-3") {
            if model.is_ipad() {
                DeviceFamily::iPadMini2
            } else {
                DeviceFamily::iPhone6
            }
        } else {
            // An app never ran on a model that did not get the iOS version it
            // needs, and can depend on what the newer ones have, like RAM. It
            // was also not offered on one without the features it requires.
            // https://developer.apple.com/library/archive/documentation/General/Reference/InfoPlistKeyReference/Articles/iPhoneOSKeys.html
            model.at_least(
                self.minimum_os_version_number(),
                &self.required_device_capabilities(),
            )
        }
    }

    /// `MinimumOSVersion` as (major, minor), zero where it can't be parsed.
    pub(crate) fn minimum_os_version_number(&self) -> (u32, u32) {
        let version = self.minimum_os_version().unwrap_or_default();
        let mut parts = version.split('.').map(|part| part.parse().unwrap_or(0));
        (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
    }

    pub fn executable_path(&self) -> GuestPathBuf {
        // FIXME: Is this key optional? All iPhone apps seem to have it.
        self.path
            .join(self.plist["CFBundleExecutable"].as_string().unwrap())
    }

    /// Find the launch image for the given device family.
    ///
    /// Returns [None] if the bundle has no launch image. The returned path uses
    /// the spelling stored in the bundle: app bundles were built on
    /// case-insensitive volumes, so a plist entry like `Default@2x.png` may
    /// match a file actually named `default@2x.png`. Returning the spelling
    /// from the plist for such a file made the caller's exact-match check fail
    /// even though the log said the image was being used.
    pub fn launch_image_path(
        &self,
        fs: &Fs,
        device_family: DeviceFamily,
        orientation: DeviceOrientation,
    ) -> Option<(GuestPathBuf, bool)> {
        // Check if there's a custom base name in plist
        let base_name = self
            .plist
            .get("UILaunchImageFile")
            .and_then(Value::as_string)
            .unwrap_or("Default");

        if device_family.is_ipad() {
            let sides = match orientation {
                DeviceOrientation::Portrait => ["Portrait", "Portrait"],
                DeviceOrientation::PortraitUpsideDown => ["PortraitUpsideDown", "Portrait"],
                DeviceOrientation::LandscapeLeft => ["LandscapeRight", "Landscape"],
                DeviceOrientation::LandscapeRight => ["LandscapeLeft", "Landscape"],
            };
            let scales = if device_family.is_retina() { ["@2x", ""] } else { ["", "@2x"] };
            let names: Vec<_> = sides.into_iter().flat_map(|side| {
                scales.into_iter().flat_map(move |scale| {
                    [format!("{base_name}-{side}{scale}~ipad.png"),
                     format!("{base_name}-{side}{scale}.png")]
                })
            }).collect();
            if let Some(path) = self.first_existing_file(fs, names.iter().map(String::as_str)) {
                log!("Using launch image: {}", path.as_str());
                return Some((path, true));
            }
        }

        // Try device-specific variants first, then fallback to base name
        let candidates = if device_family.is_ipad() {
            if device_family.is_retina() {
                vec![
                    format!("{}@2x~ipad.png", base_name), // iPad Retina
                    format!("{}~ipad.png", base_name),    // iPad non-Retina
                    format!("{}@2x.png", base_name),      // Fallback Retina
                    format!("{}.png", base_name),         // Fallback
                ]
            } else {
                vec![
                    format!("{}~ipad.png", base_name),    // iPad non-Retina
                    format!("{}@2x~ipad.png", base_name), // iPad Retina
                    format!("{}.png", base_name),         // Fallback
                ]
            }
        } else if device_family.is_phone_667() {
            vec![
                format!("{}-667h@2x.png", base_name), // iPhone 6 (4.7-inch)
                format!("{}-568h@2x.png", base_name), // iPhone 5 (4-inch)
                format!("{}@2x.png", base_name),      // iPhone Retina
                format!("{}.png", base_name),         // iPhone non-Retina
            ]
        } else if device_family.is_phone_568() {
            vec![
                format!("{}-568h@2x.png", base_name), // iPhone 5 (4-inch)
                format!("{}@2x.png", base_name),      // iPhone Retina
                format!("{}.png", base_name),         // iPhone non-Retina
            ]
        } else if device_family.is_retina() {
            vec![
                format!("{}@2x.png", base_name), // iPhone Retina
                format!("{}.png", base_name),    // iPhone non-Retina
            ]
        } else {
            vec![
                format!("{}@2x.png", base_name), // iPhone Retina (fallback)
                format!("{}.png", base_name),    // iPhone non-Retina
            ]
        };

        if let Some(path) = self.first_existing_file(fs, candidates.iter().map(String::as_str)) {
            log!("Using launch image: {}", path.as_str());
            return Some((path, false));
        }

        // Final fallback: a plain `Default.png` in the bundle, whatever the
        // plist said.
        if let Some(path) = self.first_existing_file(fs, ["Default.png"].into_iter()) {
            log!("Using launch image: {}", path.as_str());
            return Some((path, false));
        }

        log!("Warning: No launch image found");
        None
    }

    /// The first of `names` that exists in the bundle root, with the spelling
    /// that is actually stored there.
    fn first_existing_file<'a>(
        &self,
        fs: &Fs,
        names: impl Iterator<Item = &'a str>,
    ) -> Option<GuestPathBuf> {
        for name in names {
            let path = self.path.join(name);
            // Resolve the case first: `fs.is_file()` matches the VFS spelling
            // exactly, while the plist may use another case.
            let Some(resolved) = fs.resolve_case_insensitive_path(&path) else {
                continue;
            };
            if fs.is_file(&resolved) {
                return Some(resolved);
            }
        }
        None
    }

    pub fn status_bar_hidden(&self) -> bool {
        self.plist
            .get("UIStatusBarHidden")
            .and_then(|v| v.as_boolean())
            .unwrap_or(false)
    }

    /// Resolve all candidate icon files declared by the bundle's
    /// Info.plist, in priority order. Returns paths from most-specific
    /// to least-specific so callers can fall back when a file is
    /// missing on disk.
    ///
    /// Apple's documented lookup order (see "App Icons on iPhone, iPod
    /// touch, and iPad", `CFBundleIcons` reference, and historical
    /// `CFBundleIconFile`):
    ///
    /// 1. `CFBundleIcons` (iOS 5+) → `CFBundlePrimaryIcon` →
    ///    `CFBundleIconFiles[]` (an array of stem names; iOS picks the
    ///    one whose suffix matches the device class — `@2x.png`,
    ///    `@2x~ipad.png`, …; we just try the literal name and the
    ///    explicit "@2x.png"/".png" decorations).
    /// 2. `CFBundleIconFile` (legacy single-string key, iOS 2/3/4).
    /// 3. Hard-coded defaults: `Icon.png`, `icon.png`,
    ///    `Icon@2x.png`.
    pub fn icon_path_candidates(&self) -> Vec<GuestPathBuf> {
        let mut candidates: Vec<String> = Vec::new();

        let push = |candidates: &mut Vec<String>, name: &str| {
            let lower = name.to_lowercase();
            if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
                candidates.push(name.to_string());
            } else {
                candidates.push(format!("{name}.png"));
                candidates.push(format!("{name}@2x.png"));
                candidates.push(format!("{name}.jpg"));
            }
        };

        // 1. CFBundleIcons → CFBundlePrimaryIcon → CFBundleIconFiles (iOS 5+).
        if let Some(icons) = self.plist.get("CFBundleIcons") {
            if let Some(dict) = icons.as_dictionary() {
                if let Some(primary) = dict.get("CFBundlePrimaryIcon") {
                    if let Some(primary_dict) = primary.as_dictionary() {
                        if let Some(files) = primary_dict.get("CFBundleIconFiles") {
                            if let Some(arr) = files.as_array() {
                                for entry in arr {
                                    if let Some(s) = entry.as_string() {
                                        push(&mut candidates, s);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // The iPad-specific variant (`CFBundleIcons~ipad`) lives at the
        // top level too.
        if let Some(icons) = self.plist.get("CFBundleIcons~ipad") {
            if let Some(dict) = icons.as_dictionary() {
                if let Some(primary) = dict.get("CFBundlePrimaryIcon") {
                    if let Some(primary_dict) = primary.as_dictionary() {
                        if let Some(files) = primary_dict.get("CFBundleIconFiles") {
                            if let Some(arr) = files.as_array() {
                                for entry in arr {
                                    if let Some(s) = entry.as_string() {
                                        push(&mut candidates, s);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. CFBundleIconFiles[] at the top level (rare; iOS 3.2+ aux key).
        if let Some(files) = self.plist.get("CFBundleIconFiles") {
            if let Some(arr) = files.as_array() {
                for entry in arr {
                    if let Some(s) = entry.as_string() {
                        push(&mut candidates, s);
                    }
                }
            }
        }

        // 3. Legacy CFBundleIconFile (iOS 2/3/4).
        if let Some(filename) = self.plist.get("CFBundleIconFile") {
            if let Some(s) = filename.as_string() {
                push(&mut candidates, s);
            }
        }

        // 4. Hard-coded defaults documented in
        //    "Icon Files" of the iPhone Application Programming Guide.
        for default in [
            "Icon.png",
            "icon.png",
            "Icon@2x.png",
            "Icon-72.png",
            "Icon-Small.png",
        ] {
            candidates.push(default.to_string());
        }

        // Deduplicate while preserving order.
        let mut seen = std::collections::HashSet::new();
        candidates.retain(|c| seen.insert(c.clone()));

        candidates
            .into_iter()
            .map(|name| self.path.join(name))
            .collect()
    }

    fn icon_path(&self) -> GuestPathBuf {
        // Backwards-compatible single-path accessor: return the first
        // candidate produced by the full lookup. The new `load_icon`
        // path tries all of them in order before giving up.
        self.icon_path_candidates()
            .into_iter()
            .next()
            .unwrap_or_else(|| self.path.join("Icon.png"))
    }

    /// Pick the highest-resolution icon file in the bundle.
    ///
    /// Returns the raw (still encoded) icon bytes and whether iOS would add
    /// the pre-iOS 7 sheen effect, so a caller that caches decoded images can
    /// re-apply the same decoration without re-opening the bundle. See
    /// `UIPrerenderedIcon`:
    /// <https://developer.apple.com/library/archive/qa/qa1614/_index.html>
    pub fn best_icon_data(&self, fs: &Fs) -> Result<(Vec<u8>, bool), String> {
        let candidates = self.icon_path_candidates();
        // Old bundles usually ship several icon files: `Icon.png` is 57×57
        // while `Icon@2x.png` is 114×114, and there may be even bigger iPad
        // variants. Picking the first file that exists (which may be the
        // small one) makes the app picker show a blurry, upscaled icon, so
        // decode every candidate and keep the highest-resolution one.
        let mut best: Option<Vec<u8>> = None;
        let mut best_area: u64 = 0;
        let mut found_any = false;
        let mut last_err: Option<String> = None;
        for path in &candidates {
            let bytes = match fs.read(path) {
                Ok(bytes) => bytes,
                Err(_) => {
                    last_err = Some(format!("missing: {}", path.as_str()));
                    continue;
                }
            };
            found_any = true;
            match load_image_cached(&bytes) {
                Ok(image) => {
                    let (width, height) = image.dimensions();
                    let area = u64::from(width) * u64::from(height);
                    if area > best_area {
                        best_area = area;
                        best = Some(bytes);
                    }
                }
                Err(e) => {
                    last_err = Some(format!("Could not parse icon image: {e}"));
                }
            }
        }
        let Some(bytes) = best else {
            // Mirror the historical phrasing so any tooling that scrapes
            // the warning still recognises it. If some icon files existed but
            // none could be decoded, report why instead.
            return Err(if found_any {
                last_err.unwrap_or_else(|| "Could not parse icon image".to_string())
            } else {
                "Could not read icon file".to_string()
            });
        };
        // UIPrerenderedIcon is used to avoid iOS applying a sheen effect,
        // should be boolean, but some apps use a string, so we check both.
        // Default if it does not exist is NO/false.
        let add_sheen = !self
            .plist
            .get("UIPrerenderedIcon")
            .and_then(|v| v.as_boolean().or(v.as_string().map(|s| s == "YES")))
            .unwrap_or(false);
        Ok((bytes, add_sheen))
    }

    /// Load icon and round off its corners (and add sheen if needed) for
    /// display.
    pub fn load_icon(&self, fs: &Fs) -> Result<Image, String> {
        let (bytes, add_sheen) = self.best_icon_data(fs)?;
        let mut image = load_image_cached(&bytes)?;
        // iPhone OS icons are 57px by 57px and the OS always applies a
        // rounded corner (see e.g. documentation of UIPrerenderedIcon). The
        // radius scales with the icon's resolution, so `@2x`/`@3x` icons get
        // proportionally rounded corners rather than nearly square ones.
        image.round_icon_corners(add_sheen);
        Ok(image)
    }

    pub fn main_nib_filename(&self, device_family: Option<DeviceFamily>) -> Option<&str> {
        // TODO: extend this logic for all device-specific keys
        if let Some(device_family) = device_family {
            if device_family.is_ipad() && self.plist.get("NSMainNibFile~ipad").is_some() {
                return self
                    .plist
                    .get("NSMainNibFile~ipad")
                    .map(|v| v.as_string().unwrap());
            }
        }
        self.plist
            .get("NSMainNibFile")
            .map(|v| v.as_string().unwrap())
    }

    /// The value of `UIMainStoryboardFile` (or its `~ipad` device-specific
    /// variant) from `Info.plist`, if any. This is the modern (iOS 5+)
    /// replacement for `NSMainNibFile`: the value is the base name (without
    /// extension) of a compiled storyboard found in the bundle resources
    /// (e.g. `Main` resolves to `Base.lproj/Main~iphone.storyboardc/` on
    /// iPhone).
    pub fn main_storyboard_filename(&self, device_family: Option<DeviceFamily>) -> Option<&str> {
        if let Some(device_family) = device_family {
            if device_family.is_ipad() && self.plist.get("UIMainStoryboardFile~ipad").is_some() {
                return self
                    .plist
                    .get("UIMainStoryboardFile~ipad")
                    .map(|v| v.as_string().unwrap());
            }
        }
        self.plist
            .get("UIMainStoryboardFile")
            .map(|v| v.as_string().unwrap())
    }

    /// Returns the physical poses corresponding to the interface orientations.
    pub fn supported_interface_orientations(&self, family: DeviceFamily) -> Vec<DeviceOrientation> {
        orientations_for_key(&self.plist, "UISupportedInterfaceOrientations", family)
    }

    pub(crate) fn uses_supported_launch_orientations(&self, family: DeviceFamily) -> bool {
        !self.supported_interface_orientations(family).is_empty()
            && orientations_for_key(&self.plist, "UIInterfaceOrientation", family).is_empty()
    }

    pub fn initial_interface_orientation(&self, family: DeviceFamily) -> DeviceOrientation {
        let supported = self.supported_interface_orientations(family);
        let legacy = orientations_for_key(&self.plist, "UIInterfaceOrientation", family);
        // No physical landscape preference at launch. If portrait is not
        // supported, follow the app's ordering of the two landscape sides.
        let default_pose = DeviceOrientation::Portrait;
        select_initial_orientation(&supported, &legacy, default_pose)
    }

    pub fn device_family_array(&self) -> Vec<DeviceFamily> {
        // Apple docs: UIDeviceFamily is an Array of Numbers (1=iPhone, 2=iPad).
        // https://developer.apple.com/documentation/bundleresources/information-property-list/uidevicefamily
        // We additionally accept strings ("1", "2", "iphone", "ipad") because
        // a few real-world plists serialise the values that way; ignore
        // unknown entries instead of panicking the emulator.
        let Some(v) = self.plist.get("UIDeviceFamily") else {
            return vec![DeviceFamily::iPhone];
        };
        let Some(arr) = v.as_array() else {
            log!(
                "UIDeviceFamily has unexpected plist type {:?}; defaulting to iPhone.",
                v
            );
            return vec![DeviceFamily::iPhone];
        };
        let mut families = Vec::new();
        for o in arr {
            let parsed = match o {
                Value::Integer(i) => i.as_unsigned().and_then(|n| DeviceFamily::try_from(n).ok()),
                Value::String(s) => {
                    // First try numeric; fall back to symbolic name.
                    s.parse::<u64>()
                        .ok()
                        .and_then(|n| DeviceFamily::try_from(n).ok())
                        .or_else(|| DeviceFamily::try_from(s.as_str()).ok())
                }
                _ => None,
            };
            match parsed {
                Some(family) => families.push(family),
                None => log!(
                    "UIDeviceFamily entry {:?} is not a recognised device family; ignoring.",
                    o
                ),
            }
        }
        if families.is_empty() {
            vec![DeviceFamily::iPhone]
        } else {
            families
        }
    }
}
fn orientations_for_key(plist: &Dictionary, key: &str, family: DeviceFamily) -> Vec<DeviceOrientation> {
    use DeviceOrientation::*;

    let idiom = if family.is_ipad() { "ipad" } else { "iphone" };
    for key in [format!("{key}~{idiom}"), key.to_owned()] {
        let Some(value) = plist.get(&key) else { continue };
        // Accept the comma-separated strings found in some older bundles.
        let entries: Vec<_> = match value {
            Value::Array(array) => array.iter().filter_map(Value::as_string).collect(),
            Value::String(string) => string.split(',').collect(),
            _ => continue,
        };
        let orientations: Vec<_> = entries
            .into_iter()
            .filter_map(|entry| match entry.trim() {
                "UIInterfaceOrientationPortrait" => Some(Portrait),
                "UIInterfaceOrientationPortraitUpsideDown" => Some(PortraitUpsideDown),
                "UIInterfaceOrientationLandscapeLeft" => Some(LandscapeRight),
                "UIInterfaceOrientationLandscapeRight" | "UIInterfaceOrientationLandscape" => {
                    Some(LandscapeLeft)
                }
                _ => None,
            })
            .collect();
        if !orientations.is_empty() {
            return orientations;
        }
    }
    Vec::new()
}

fn select_initial_orientation(
    supported: &[DeviceOrientation],
    legacy: &[DeviceOrientation],
    device: DeviceOrientation,
) -> DeviceOrientation {
    // Use the current pose if supported, otherwise use the first declared
    // orientation. The pre-3.2 key only supplies an initial orientation.
    if supported.contains(&device) {
        device
    } else {
        supported.first().or_else(|| legacy.first()).copied().unwrap_or(DeviceOrientation::Portrait)
    }
}

#[cfg(test)]
mod device_selection_tests {
    use super::*;

    // https://developer.apple.com/support/required-device-capabilities/
    #[test]
    fn required_es3_selects_a_capable_model_in_a_supported_class() {
        use DeviceFamily::*;
        let mut bundle = Bundle::new_fake_bundle();
        let key = "UIDeviceFamily";
        bundle.plist.insert(
            "UIRequiredDeviceCapabilities".into(),
            Value::Array(vec![Value::String("opengles-3".into())]),
        );
        assert_eq!(bundle.select_device_family(None, Some(iPad3)), iPhone6);
        bundle.plist.insert(
            key.into(),
            Value::Array(vec![Value::from(1), Value::from(2)]),
        );
        assert_eq!(bundle.select_device_family(None, None), iPhone6);
        assert_eq!(bundle.select_device_family(None, Some(iPhone5)), iPhone6);
        assert_eq!(bundle.select_device_family(None, Some(iPad3)), iPadMini2);
        assert_eq!(bundle.select_device_family(Some(iPhone4s), None), iPhone4s);
        bundle
            .plist
            .insert(key.into(), Value::Array(vec![Value::from(2)]));
        assert_eq!(bundle.select_device_family(None, None), iPadMini2);
        assert_eq!(bundle.select_device_family(Some(iPhone5), None), iPadMini2);
        bundle.plist.remove("UIRequiredDeviceCapabilities");
        assert_eq!(bundle.select_device_family(None, None), iPad2);
    }

    // Asphalt 8 requires a gyroscope, and draws its interface twice as large
    // as the screen of an iPhone 3GS, which has none.
    #[test]
    fn the_model_has_the_required_capabilities() {
        use DeviceFamily::*;
        let mut bundle = Bundle::new_fake_bundle();
        let mut select = |capabilities: &[&str], family: u64| {
            let capabilities = capabilities.iter().map(|&name| Value::from(name));
            bundle.plist.insert(
                "UIRequiredDeviceCapabilities".into(),
                Value::Array(capabilities.collect()),
            );
            bundle.plist.insert(
                "UIDeviceFamily".into(),
                Value::Array(vec![Value::from(family)]),
            );
            (
                bundle.select_device_family(None, None),
                bundle.select_device_family(Some(iPhone3GS), None),
            )
        };
        assert_eq!(select(&["armv7", "opengles-2", "gps"], 1).0, iPhone3GS);
        assert_eq!(
            select(&["opengles-2", "armv7", "gyroscope"], 1),
            (iPhone4, iPhone3GS)
        );
        assert_eq!(select(&["front-facing-camera"], 1).0, iPhone4);
        assert_eq!(select(&["bluetooth-le"], 1).0, iPhone4s);
        assert_eq!(select(&["armv7s"], 1).0, iPhone5);
        assert_eq!(select(&["gyroscope"], 2).0, iPad2);
        assert_eq!(select(&["auto-focus-camera"], 2).0, iPad4);
        assert_eq!(select(&["camera-flash"], 2).0, iPad2);
        assert_eq!(select(&["something-else"], 1).0, iPhone3GS);
    }

    // https://en.wikipedia.org/wiki/List_of_iOS_and_iPadOS_devices
    #[test]
    fn the_model_supports_the_minimum_os_version() {
        use DeviceFamily::*;
        let mut bundle = Bundle::new_fake_bundle();
        let mut select = |version: &str, families: &[u64], screen| {
            let families = families.iter().map(|&family| Value::from(family));
            bundle
                .plist
                .insert("UIDeviceFamily".into(), Value::Array(families.collect()));
            bundle
                .plist
                .insert("MinimumOSVersion".into(), Value::String(version.into()));
            (
                bundle.select_device_family(None, screen),
                bundle.select_device_family(Some(iPhone3GS), screen),
            )
        };
        assert_eq!(select("3.0", &[1], None).0, iPhone3GS);
        assert_eq!(select("5.1.1", &[1], None).0, iPhone3GS);
        assert_eq!(select("6.0", &[1], None).0, iPhone4);
        assert_eq!(select("7.0", &[1], None).0, iPhone4);
        // The user's choice stays.
        assert_eq!(select("8.0", &[1, 2], None), (iPhone4s, iPhone3GS));
        assert_eq!(select("8.0", &[1, 2], Some(iPhone5)).0, iPhone5);
        assert_eq!(select("8.0", &[1, 2], Some(iPad2)).0, iPad2);
        assert_eq!(select("10", &[1], None).0, iPhone5);
        assert_eq!(select("10.0", &[2], None).0, iPad4);
        assert_eq!(select("11.0", &[1], None).0, iPhone5);
        assert_eq!(select("nonsense", &[1], None).0, iPhone3GS);
    }

    // https://developer.apple.com/documentation/bundleresources/information-property-list/uirequireddevicecapabilities
    #[test]
    fn only_positive_dictionary_capabilities_affect_device_selection() {
        let mut bundle = Bundle::new_fake_bundle();
        let mut capabilities = Dictionary::new();
        capabilities.insert("opengles-3".into(), Value::Boolean(false));
        capabilities.insert("armv7".into(), Value::Boolean(true));
        let key = "UIRequiredDeviceCapabilities";
        bundle
            .plist
            .insert(key.into(), Value::Dictionary(capabilities.clone()));
        assert_eq!(bundle.required_device_capabilities(), ["armv7"]);
        assert_eq!(
            bundle.select_device_family(None, None),
            DeviceFamily::iPhone3GS
        );
        let screen = DeviceFamily::iPhone5;
        assert_eq!(bundle.select_device_family(None, Some(screen)), screen);

        capabilities.insert("opengles-3".into(), Value::Boolean(true));
        bundle
            .plist
            .insert(key.into(), Value::Dictionary(capabilities));
        assert_eq!(
            bundle.select_device_family(None, None),
            DeviceFamily::iPhone6
        );
    }
}

#[cfg(test)]
mod orientation_tests {
    use super::*;
    use DeviceOrientation::*;

    #[test]
    fn reads_device_specific_orientation_and_legacy_initial_pose() {
        let mut plist = Dictionary::new();
        plist.insert("UISupportedInterfaceOrientations".into(), Value::Array(vec![
            Value::String("invalid".into()),
            Value::String("UIInterfaceOrientationPortrait".into()),
        ]));
        plist.insert("UISupportedInterfaceOrientations~ipad".into(), Value::String(
            "UIInterfaceOrientationLandscapeLeft, UIInterfaceOrientationLandscapeRight".into(),
        ));
        let key = "UISupportedInterfaceOrientations";
        assert_eq!(orientations_for_key(&plist, key, DeviceFamily::iPhone3GS), [Portrait]);
        let ipad = orientations_for_key(&plist, key, DeviceFamily::iPad2);
        assert_eq!(ipad, [LandscapeRight, LandscapeLeft]);
        assert_eq!(select_initial_orientation(&ipad, &[], Portrait), LandscapeRight);
        assert_eq!(select_initial_orientation(&ipad, &[], LandscapeLeft), LandscapeLeft);
        assert_eq!(select_initial_orientation(&[], &[PortraitUpsideDown], Portrait), PortraitUpsideDown);
    }
}
