/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Shortcuts on the desktop, or the home screen of the device, that start an
//! app without going through the app picker.

use super::home_screen::FolderContext;
use super::*;
use crate::image::Image;

/// Makes the emulator start an app with the settings from the app picker.
pub(super) const ARGUMENT: &str = "--app-picker-settings";

/// Both the width and the height of a shortcut's icon. This is the biggest size
/// in an ICO file.
const ICON_SIDE: u32 = 256;

/// Whether shortcuts can be made on this system. iOS only lets the user add
/// apps to its home screen.
pub(super) fn is_supported() -> bool {
    std::env::consts::OS != "ios"
}

/// A copy of an icon in the size for shortcuts.
fn resize_icon(icon: &Image) -> Vec<u8> {
    let (width, height) = icon.dimensions();
    let pixels = icon.pixels();
    let mut result = Vec::with_capacity((ICON_SIDE * ICON_SIDE * 4) as usize);
    let position = |i: u32, size: u32| {
        let position = (i as f32 + 0.5) * size as f32 / ICON_SIDE as f32 - 0.5;
        let position = position.clamp(0.0, (size - 1) as f32);
        let first = position.floor() as u32;
        (first, (first + 1).min(size - 1), position.fract())
    };
    for y in 0..ICON_SIDE {
        let (y0, y1, fy) = position(y, height);
        for x in 0..ICON_SIDE {
            let (x0, x1, fx) = position(x, width);
            let mut pixel = [0.0; 4];
            for (x, y, weight) in [
                (x0, y0, (1.0 - fx) * (1.0 - fy)),
                (x1, y0, fx * (1.0 - fy)),
                (x0, y1, (1.0 - fx) * fy),
                (x1, y1, fx * fy),
            ] {
                let offset = ((y * width + x) * 4) as usize;
                for (sum, &value) in pixel.iter_mut().zip(&pixels[offset..offset + 4]) {
                    *sum += value as f32 * weight;
                }
            }
            // Our images have premultiplied alpha, but PNG files don't.
            let alpha = pixel[3] / 255.0;
            for value in &mut pixel[..3] {
                *value = if alpha > 0.0 { *value / alpha } else { 0.0 };
            }
            result.extend(pixel.map(|value| value.round().clamp(0.0, 255.0) as u8));
        }
    }
    result
}

fn icon_png(icon: &Image) -> Vec<u8> {
    let pixels = resize_icon(icon);
    let mut png: Vec<u8> = Vec::new();
    let side = ICON_SIDE as i32;
    let out = (&raw mut png).cast();
    assert!(icon.write_png_image(out, side, side, &pixels, side * 4) != 0);
    png
}

/// An ICO file with a PNG image of [ICON_SIDE], which Windows supports since
/// Vista: <https://learn.microsoft.com/en-us/windows/win32/uxguide/vis-icons>
fn ico(png: &[u8]) -> Vec<u8> {
    let mut ico = Vec::new();
    for value in [0u16, 1, 1] {
        ico.extend(value.to_le_bytes());
    }
    // A width and height of 0 means 256.
    ico.extend([0, 0, 0, 0]);
    for value in [1u16, 32] {
        ico.extend(value.to_le_bytes());
    }
    for value in [png.len() as u32, 6 + 16] {
        ico.extend(value.to_le_bytes());
    }
    ico.extend(png);
    ico
}

/// An ICNS file with a PNG image of [ICON_SIDE]
fn icns(png: &[u8]) -> Vec<u8> {
    let mut icns = Vec::new();
    icns.extend(b"icns");
    icns.extend((png.len() as u32 + 16).to_be_bytes());
    icns.extend(b"ic08");
    icns.extend((png.len() as u32 + 8).to_be_bytes());
    icns.extend(png);
    icns
}

/// What a shortcut starts. All paths are absolute.
struct Target<'a> {
    name: &'a str,
    emulator: &'a str,
    /// The emulator looks for its files here.
    directory: &'a str,
    app: &'a str,
    icon: &'a str,
}

/// <https://specifications.freedesktop.org/desktop-entry-spec/latest/>
fn desktop_entry(target: &Target) -> String {
    let string = |value: &str| {
        value
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    };
    // Arguments are quoted first, then the rules for strings apply as well.
    let argument = |value: &str| {
        let mut quoted = String::from("\"");
        for c in value.chars() {
            match c {
                '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        quoted.push('"');
        string(&quoted)
    };
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={} {} {}\nPath={}\nIcon={}\n\
         Categories=Game;Emulator;\nTerminal=false\n",
        string(target.name),
        argument(target.emulator),
        ARGUMENT,
        argument(target.app),
        string(target.directory),
        string(target.icon),
    )
}

/// A Windows shortcut, with a link to the emulator by its path. See
/// <https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-shllink/>
fn shell_link(target: &Target) -> Vec<u8> {
    const HAS_LINK_INFO: u32 = 1 << 1;
    const HAS_NAME: u32 = 1 << 2;
    const HAS_WORKING_DIR: u32 = 1 << 4;
    const HAS_ARGUMENTS: u32 = 1 << 5;
    const HAS_ICON_LOCATION: u32 = 1 << 6;
    const IS_UNICODE: u32 = 1 << 7;
    let flags =
        HAS_LINK_INFO | HAS_NAME | HAS_WORKING_DIR | HAS_ARGUMENTS | HAS_ICON_LOCATION | IS_UNICODE;

    let mut link = Vec::new();
    let put = |link: &mut Vec<u8>, values: &[u32]| {
        link.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    };
    // ShellLinkHeader
    put(&mut link, &[0x4c]);
    link.extend([
        0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
    ]);
    put(&mut link, &[flags, /* FILE_ATTRIBUTE_NORMAL */ 0x80]);
    // No times, size and icon index
    put(&mut link, &[0; 8]);
    put(&mut link, &[/* SW_SHOWNORMAL */ 1]);
    // No hot key
    put(&mut link, &[0; 3]);
    assert!(link.len() == 0x4c);

    // LinkInfo: a header, a VolumeID, and the path as ANSI and Unicode strings
    let ansi: Vec<u8> = target
        .emulator
        .chars()
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .collect();
    let volume = 0x24;
    let ansi_path = volume + 0x11;
    let ansi_suffix = ansi_path + ansi.len() + 1;
    let path = (ansi_suffix + 1).next_multiple_of(2);
    let wide: Vec<u16> = target.emulator.encode_utf16().chain([0]).collect();
    let suffix = path + wide.len() * 2;
    let size = suffix + 2;
    let start = link.len();
    let header = [
        size,
        0x24,
        /* VolumeIDAndLocalBasePath */ 1,
        volume,
        ansi_path,
        0,
        ansi_suffix,
        path,
        suffix,
    ];
    put(&mut link, &header.map(|value| value as u32));
    put(&mut link, &[0x11, /* DRIVE_FIXED */ 3, 0, 0x10]);
    link.push(0);
    link.extend(&ansi);
    link.extend([0, 0]);
    link.resize(start + path, 0);
    link.extend(wide.iter().flat_map(|c| c.to_le_bytes()));
    link.extend([0, 0]);
    assert!(link.len() == start + size);

    // StringData. Windows paths can't contain quotation marks.
    let arguments = format!("{ARGUMENT} \"{}\"", target.app);
    for string in [target.name, target.directory, &arguments, target.icon] {
        let string: Vec<u16> = string.encode_utf16().collect();
        link.extend((string.len() as u16).to_le_bytes());
        link.extend(string.iter().flat_map(|c| c.to_le_bytes()));
    }
    // An empty ExtraData section
    put(&mut link, &[0]);
    link
}

/// The parts of an application bundle for macOS: `Info.plist` and a script.
fn mac_bundle(target: &Target) -> (String, String) {
    let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
    let name = target
        .name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>{name}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>start</string>
    <key>CFBundleIconFile</key>
    <string>icon</string>
</dict>
</plist>
"#
    );
    let script = format!(
        "#!/bin/sh\ncd {} && exec {} {} {}\n",
        quote(target.directory),
        quote(target.emulator),
        ARGUMENT,
        quote(target.app)
    );
    (plist, script)
}

/// A name for a file on any of the systems
fn file_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let name = name.trim().trim_matches('.');
    (if name.is_empty() { "App" } else { name }).to_string()
}

/// Find the desktop in `user-dirs.dirs` of `xdg-user-dirs`.
fn xdg_desktop(config: &str, home: &Path) -> Option<PathBuf> {
    let value = config
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_DESKTOP_DIR="))?;
    let value = value.trim_matches('"');
    Some(match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    })
}

#[cfg(windows)]
fn desktop_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath};
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: The function sets `path` to a null-terminated string if it
    // succeeds. This is not called often enough for the memory to matter.
    unsafe {
        let token = std::ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_Desktop, 0, token, &mut path) != 0 {
            return None;
        }
        let length = (0..).take_while(|&i| *path.add(i) != 0).count();
        let path = std::slice::from_raw_parts(path, length);
        Some(std::ffi::OsString::from_wide(path).into())
    }
}

#[cfg(not(windows))]
fn desktop_directory() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let config = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(config) => PathBuf::from(config),
        None => home.join(".config"),
    };
    let xdg = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|config| xdg_desktop(&config, &home));
    Some(xdg.unwrap_or_else(|| home.join("Desktop")))
}

fn make_executable(_path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Create a shortcut on the desktop of a computer.
fn create_on_desktop(app: &Path, name: &str, icon: &Image) -> Result<(), String> {
    let describe = |error: std::io::Error| error.to_string();
    let absolute = |path: &Path| -> Result<String, String> {
        let path = std::path::absolute(path).map_err(describe)?;
        let path = path.into_os_string().into_string();
        path.map_err(|path| path.to_string_lossy().into_owned())
    };
    let data = paths::user_data_base_path();
    let file_name = file_name(name);
    let app_file = app.file_name().unwrap_or_default().to_string_lossy();
    let icons = data.join(paths::SHORTCUT_ICONS_DIR);
    let (extension, icon) = match std::env::consts::OS {
        "windows" => ("ico", ico(&icon_png(icon))),
        "macos" => ("icns", icns(&icon_png(icon))),
        _ => ("png", icon_png(icon)),
    };
    // Several versions of an app can have the same name.
    let icon_path = icons.join(format!("{}.{extension}", self::file_name(&app_file)));
    std::fs::create_dir_all(&icons).map_err(describe)?;
    std::fs::write(&icon_path, &icon).map_err(describe)?;

    // An AppImage is mounted at another place each time.
    let emulator = match std::env::var_os("APPIMAGE") {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().map_err(describe)?,
    };
    let target = Target {
        name,
        emulator: &absolute(&emulator)?,
        directory: &absolute(&std::env::current_dir().map_err(describe)?)?,
        app: &absolute(app)?,
        icon: &absolute(&icon_path)?,
    };

    let desktop = desktop_directory().filter(|desktop| desktop.is_dir());
    let write = |directory: &Path, extension: &str, contents: &[u8]| {
        // Don't replace a shortcut for something else.
        let mut path = directory.join(format!("{file_name}.{extension}"));
        if std::fs::read(&path).is_ok_and(|old| old != contents) {
            path = directory.join(format!(
                "{file_name} ({}).{extension}",
                self::file_name(&app_file)
            ));
        }
        std::fs::write(&path, contents).map(|()| path)
    };
    let no_desktop = || "Desktop".to_string();
    match std::env::consts::OS {
        "windows" => {
            let desktop = desktop.ok_or_else(no_desktop)?;
            write(&desktop, "lnk", &shell_link(&target)).map_err(describe)?;
        }
        "macos" => {
            let desktop = desktop.ok_or_else(no_desktop)?;
            let contents = desktop.join(format!("{file_name}.app")).join("Contents");
            let (plist, script) = mac_bundle(&target);
            let create = || {
                std::fs::create_dir_all(contents.join("MacOS"))?;
                std::fs::create_dir_all(contents.join("Resources"))?;
                std::fs::write(contents.join("Info.plist"), plist)?;
                std::fs::write(contents.join("Resources").join("icon.icns"), &icon)?;
                let start = contents.join("MacOS").join("start");
                std::fs::write(&start, script)?;
                make_executable(&start)
            };
            create().map_err(describe)?;
        }
        _ => {
            let entry = desktop_entry(&target);
            // The menu of games, which exists without a desktop, too
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")));
            let menu = data.map(|data| data.join("applications"));
            for directory in [&menu, &desktop].into_iter().flatten() {
                std::fs::create_dir_all(directory).map_err(describe)?;
                let path = write(directory, "desktop", entry.as_bytes()).map_err(describe)?;
                make_executable(&path).map_err(describe)?;
            }
        }
    }
    Ok(())
}

/// Ask the launcher of an Android device to add a shortcut.
fn create_on_home_screen(app: &Path, name: &str, icon_png: &[u8]) -> Result<(), String> {
    let icons = paths::user_data_base_path().join(paths::SHORTCUT_ICONS_DIR);
    let app_file = app.file_name().unwrap_or_default().to_string_lossy();
    let icon_path = icons.join(format!("{}.png", file_name(&app_file)));
    std::fs::create_dir_all(&icons)
        .and_then(|()| std::fs::write(&icon_path, icon_png))
        .map_err(|error| error.to_string())?;
    let (app, icon) = (app.to_string_lossy(), icon_path.to_string_lossy());
    if crate::android_web_view::add_shortcut(&app, name, &icon) {
        Ok(())
    } else {
        Err("ShortcutManager".to_string())
    }
}

/// Whether the app picker is what is on the screen, so that nothing is lost by
/// starting an app instead.
#[cfg(target_os = "android")]
#[no_mangle]
extern "system" fn Java_org_touchhle_android_MainActivity_isShowingAppPicker(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
) -> bool {
    crate::gles::perf_overlay::is_app_picker()
}

/// Ask whether to create a shortcut for an app, and do it.
pub(super) fn offer_shortcut(
    env: &mut Environment,
    context: &FolderContext,
    app: &AppInfo,
    language: Language,
) {
    if !is_supported() {
        return;
    }
    let android = std::env::consts::OS == "android";
    let message = language.text(if android {
        Text::ShortcutHomeScreen
    } else {
        Text::ShortcutDesktop
    });
    let buttons = [
        language.text(Text::Cancel),
        language.text(Text::AddShortcut),
    ];
    let name = &app.display_name;
    if alert::run_alert(env, context, name, message, &buttons) != 1 {
        return;
    }
    let image = match app.icon_ui_image {
        Some(image) => image,
        None => make_icon_from_text(env, "?", 40.0, 0.0, (0.5, 0.5, 0.5, 1.0)),
    };
    let image: id = msg![env; image CGImage];
    let icon = cg_image::borrow_image(&env.objc, image).clone();
    let result = if android {
        let icon = icon_png(&icon);
        // This uses JNI, so it must happen on the main stack.
        let path = &app.path;
        env.on_parent_stack_in_coroutine(|_, _| create_on_home_screen(path, name, &icon))
    } else {
        create_on_desktop(&app.path, name, &icon)
    };
    let message = match result {
        // The launcher has a dialog of its own.
        Ok(()) if android => return,
        Ok(()) => language.text(Text::ShortcutAdded).to_string(),
        Err(error) => {
            log!("Warning: couldn't create a shortcut: {error}");
            language.format(Text::ShortcutFailed, &[&error])
        }
    };
    alert::run_alert(env, context, name, &message, &[language.text(Text::Ok)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: Target = Target {
        name: "Tom & \"Jerry\"",
        emulator: "/opt/Hyper HLE/$HyperHLE",
        directory: "/home/a b",
        app: "/home/a b/100%.ipa",
        icon: "/home/a b/100%.png",
    };

    #[test]
    fn desktop_entries_quote_arguments() {
        let entry = desktop_entry(&TARGET);
        assert!(entry.contains("\nName=Tom & \"Jerry\"\n"));
        assert!(entry.contains(
            "\nExec=\"/opt/Hyper HLE/\\\\$HyperHLE\" --app-picker-settings \
             \"/home/a b/100%%.ipa\"\n"
        ));
        assert!(entry.contains("\nPath=/home/a b\n"));
        assert!(entry.contains("\nIcon=/home/a b/100%.png\n"));
    }

    #[test]
    fn mac_bundles_quote_arguments() {
        let (plist, script) = mac_bundle(&Target {
            app: "/it's.ipa",
            ..TARGET
        });
        assert!(plist.contains("<string>Tom &amp; \"Jerry\"</string>"));
        assert_eq!(
            script,
            "#!/bin/sh\ncd '/home/a b' && exec '/opt/Hyper HLE/$HyperHLE' \
             --app-picker-settings '/it'\\''s.ipa'\n"
        );
    }

    #[test]
    fn shell_links_have_a_unicode_path() {
        let emulator = "C:\\Spiele\\Überraschung.exe";
        let link = shell_link(&Target { emulator, ..TARGET });
        let u32_at = |at: usize| u32::from_le_bytes(link[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(u32_at(0), 0x4c);
        let info = 0x4c;
        let ansi = &link[info + u32_at(info + 0x10)..];
        assert!(ansi.starts_with(b"C:\\Spiele\\?berraschung.exe\0"));
        let path = info + u32_at(info + 0x1c);
        let units = |at: usize, count: usize| -> String {
            let bytes = link[at..at + count * 2].chunks_exact(2);
            let units: Vec<u16> = bytes.map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&units).unwrap()
        };
        assert_eq!(units(path, emulator.encode_utf16().count()), emulator);
        // The strings follow, each with its length.
        let mut at = info + u32_at(info);
        let mut strings = Vec::new();
        for _ in 0..4 {
            let count = u16::from_le_bytes([link[at], link[at + 1]]) as usize;
            strings.push(units(at + 2, count));
            at += 2 + count * 2;
        }
        assert_eq!(strings[0], TARGET.name);
        assert_eq!(strings[1], TARGET.directory);
        assert_eq!(strings[2], "--app-picker-settings \"/home/a b/100%.ipa\"");
        assert_eq!(strings[3], TARGET.icon);
        assert_eq!(link[at..], [0; 4]);
    }

    #[test]
    fn icons_are_resized() {
        // Premultiplied, half transparent red
        let icon = Image::from_pixel_vec([128, 0, 0, 128].repeat(57 * 57), (57, 57));
        let png = icon_png(&icon);
        let resized = Image::from_bytes(&png).unwrap();
        assert_eq!(resized.dimensions(), (ICON_SIDE, ICON_SIDE));
        assert!(resized.pixels()[..4] == [128, 0, 0, 128]);
        assert_eq!(ico(&png).len(), png.len() + 22);
        let icns = icns(&png);
        assert_eq!(icns[4..8], (icns.len() as u32).to_be_bytes());
    }

    #[test]
    fn file_names_are_valid() {
        assert_eq!(file_name("a/b: c?"), "a_b_ c_");
        assert_eq!(file_name(".."), "App");
    }

    #[test]
    fn desktop_is_read_from_user_dirs() {
        let find = |config| xdg_desktop(config, Path::new("/home/me"));
        assert_eq!(
            find("# x\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\n"),
            Some(PathBuf::from("/home/me/Schreibtisch"))
        );
        assert_eq!(
            find("XDG_DESKTOP_DIR=\"/desk\""),
            Some(PathBuf::from("/desk"))
        );
        assert_eq!(find(""), None);
    }
}
