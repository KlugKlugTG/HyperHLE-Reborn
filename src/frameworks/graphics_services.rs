/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `GraphicsServices.framework`, the part that tells what the device can do.
//!
//! It is a private framework, but its two capability functions were in a
//! widely copied `UIDevice` category that looks them up with `dlsym` and
//! calls the result without a check.
//!
//! Resources:
//! - [The functions and names](https://github.com/theos/headers/blob/master/GraphicsServices/GSCapability.h)
//! - [The values on real devices](https://github.com/olliemunday/Purplish/tree/HEAD/native/tools/ios6),
//!   in the files whose names start with `GSCapabilities`. They are of the
//!   iPhone 3GS, iPhone 4, iPod touch 4 and iPad mini.
//! - [The hardware of each model](https://github.com/samhenrigold/legacystore/blob/HEAD/src/lib/emulator.ts)
//!   by the names used in `UIRequiredDeviceCapabilities`

use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::core_foundation::cf_string::CFStringRef;
use crate::frameworks::foundation::ns_dictionary::dict_from_keys_and_objects;
use crate::frameworks::foundation::ns_string::{get_static_str, to_rust_string};
use crate::objc::{id, msg, msg_class, nil, release, retain};
use crate::window::DeviceFamily;
use crate::Environment;

/// Whether the device has a feature. False for names that aren't known.
pub fn has_capability(model: DeviceFamily, name: &str) -> bool {
    use DeviceFamily::*;
    let ipad = model.is_ipad();
    let ipod = model.is_ipod_touch();
    let phone = !ipad && !ipod;
    let first_generation = matches!(model, iPhone | iPhone3G | iPodTouch | iPodTouch2);
    // Introduced with the iPhone 4, iPod touch 4 and iPad 2.
    let since_2010 = !first_generation && !matches!(model, iPhone3GS | iPodTouch3 | iPad);
    match name {
        "AppStore"
        | "MusicStore"
        | "accelerometer"
        | "armv6"
        | "encode-aac"
        | "encrypted-data-partition"
        | "international-settings"
        | "launch-applications-while-animating"
        | "load-thumbnails-while-scrolling"
        | "location-services"
        | "not-green-tea"
        | "opengles-1"
        | "stand-alone-contacts"
        | "tv-out-crossfade"
        | "volume-buttons"
        | "wifi" => true,

        "accessibility" | "all-features" | "applicationInstallation" | "armv7"
        | "h264-encoder" | "io-surface-backed-images" | "multitasking" | "opengles-2" => {
            !first_generation
        }
        "720p" | "displayport" | "front-facing-camera" | "gyroscope" | "venice" => since_2010,

        "bluetooth" | "gamekit" | "peer-peer" => !matches!(model, iPhone | iPodTouch),
        "microphone" => model != iPodTouch,
        "still-camera" => phone || since_2010,
        "video-camera" => model == iPhone3GS || since_2010,
        "auto-focus-camera" => {
            (phone && !first_generation)
                || model == iPodTouch5
                || (since_2010 && ipad && model != iPad2)
        }
        "camera-flash" => (phone && since_2010) || model == iPodTouch5,
        "bluetooth-le" => {
            since_2010 && !matches!(model, iPhone4 | iPodTouch4 | iPad2)
        }
        "magnetometer" => ipad || (phone && !first_generation),
        "gps" => phone && model != iPhone,
        "nike-ipod" | "voice-control" => !ipad && !first_generation,

        "any-telephony" | "contains-cellular-radio" | "cellular-data" | "piezo-clicker"
        | "proximity-sensor" | "sms" | "telephony" | "unified-ipod" => phone,
        "mms" | "voip" => phone && model != iPhone,
        "gas-gauge-battery" | "ringer-switch" => !ipod,
        "hide-non-default-apps" | "ipad" => ipad,
        "hidpi" => model.is_retina(),

        "armv7s" => matches!(
            model,
            iPhone5 | iPhone5c | iPhone6 | iPad4 | iPad5 | iPadMini2 | iPadMini3
        ),
        "metal" | "opengles-3" => matches!(model, iPhone6 | iPad5 | iPadMini2 | iPadMini3),
        "healthkit" => phone && !first_generation && !matches!(model, iPhone3GS | iPhone4),

        _ => false,
    }
}

type CFPropertyListRef = id;

/// `CFPropertyListRef GSSystemCopyCapability(CFStringRef)`: NULL for a feature
/// that isn't known, or the whole list for NULL.
fn GSSystemCopyCapability(env: &mut Environment, capability: CFStringRef) -> CFPropertyListRef {
    if capability == nil {
        return nil;
    }
    let name = to_rust_string(env, capability);
    let model = env.device_family();
    match name.as_ref() {
        "marketing-name" => retain_static(env, marketing_name(model)),
        "device-name" | "device-name-localized" => {
            let name = if model.is_ipad() {
                "iPad"
            } else if model.is_ipod_touch() {
                "iPod"
            } else {
                "iPhone"
            };
            retain_static(env, name)
        }
        "screen-dimensions" => {
            let scale = model.scale_factor();
            let (width, height) = model.portrait_size();
            let values = [
                ("main-screen-width", width as f32 * scale),
                ("main-screen-height", height as f32 * scale),
                ("main-screen-orientation", 0.0),
                ("main-screen-scale", scale),
            ]
            .map(|(key, value)| {
                let key = get_static_str(env, key);
                let value: id = msg_class![env; NSNumber numberWithFloat:value];
                (key, value)
            });
            dict_from_keys_and_objects(env, &values)
        }
        name => {
            if !has_capability(model, name) {
                log_dbg!("GSSystemCopyCapability({:?}) => NULL", name);
                return nil;
            }
            let value: id = msg_class![env; NSNumber numberWithBool:true];
            retain(env, value)
        }
    }
}

fn retain_static(env: &mut Environment, string: &'static str) -> id {
    let string = get_static_str(env, string);
    retain(env, string)
}

/// The name without the generation for the iPod touch and iPad. The phones
/// have theirs in it.
fn marketing_name(model: DeviceFamily) -> &'static str {
    match model {
        DeviceFamily::iPadMini | DeviceFamily::iPadMini2 | DeviceFamily::iPadMini3 => "iPad mini",
        _ if model.is_ipad() => "iPad",
        _ if model.is_ipod_touch() => "iPod touch",
        _ => model.display_name(),
    }
}

fn GSSystemCopySubcapability(
    env: &mut Environment,
    capability: CFStringRef,
    subcapability: CFStringRef,
) -> CFPropertyListRef {
    let value = GSSystemCopyCapability(env, capability);
    if value == nil {
        return nil;
    }
    let dictionary = env.objc.get_known_class("NSDictionary", &mut env.mem);
    let result: id = if msg![env; value isKindOfClass:dictionary] {
        let result: id = msg![env; value objectForKey:subcapability];
        retain(env, result)
    } else {
        nil
    };
    release(env, value);
    result
}

fn GSSystemHasCapability(env: &mut Environment, capability: CFStringRef) -> bool {
    if capability == nil {
        return false;
    }
    let name = to_rust_string(env, capability);
    has_capability(env.device_family(), &name)
}

fn GSSystemCanTakePhoto(env: &mut Environment) -> bool {
    has_capability(env.device_family(), "still-camera")
}

fn GSSystemGetTelephonyCapability(env: &mut Environment) -> bool {
    has_capability(env.device_family(), "telephony")
}

fn GSSystemHasTelephonyCapability(env: &mut Environment) -> bool {
    GSSystemGetTelephonyCapability(env)
}

fn GSSystemGetCellularDataCapability(env: &mut Environment) -> bool {
    has_capability(env.device_family(), "cellular-data")
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(GSSystemCopyCapability(_)),
    export_c_func!(GSSystemCopySubcapability(_, _)),
    export_c_func!(GSSystemHasCapability(_)),
    export_c_func!(GSSystemCanTakePhoto()),
    export_c_func!(GSSystemGetTelephonyCapability()),
    export_c_func!(GSSystemHasTelephonyCapability()),
    export_c_func!(GSSystemGetCellularDataCapability()),
];

#[cfg(test)]
mod tests {
    use super::has_capability;
    use crate::window::DeviceFamily::*;

    // From the capability files linked at the top.
    #[test]
    fn hardware_matches_the_files_of_real_devices() {
        for name in ["gyroscope", "front-facing-camera", "camera-flash", "hidpi", "720p"] {
            assert!(!has_capability(iPhone3GS, name), "{name}");
            assert!(has_capability(iPhone4, name), "{name}");
        }
        for name in ["magnetometer", "auto-focus-camera", "gps", "telephony"] {
            assert!(has_capability(iPhone3GS, name), "{name}");
            assert!(!has_capability(iPodTouch4, name), "{name}");
        }
        assert!(has_capability(iPadMini, "bluetooth-le"));
        assert!(!has_capability(iPhone4, "bluetooth-le"));
        assert!(!has_capability(iPadMini, "camera-flash"));
        assert!(!has_capability(iPhone6, "no such feature"));
    }
}
