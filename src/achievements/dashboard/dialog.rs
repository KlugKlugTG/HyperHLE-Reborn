/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Lets the player choose a photo, with the dialog that the system has.

/// Gets the bytes of the file, or None if there is none.
pub(super) type Then = fn(Option<Vec<u8>>);

/// Whether there is such a dialog. A photo can also be dropped on the window.
pub(super) fn is_available() -> bool {
    !cfg!(target_os = "ios")
}

/// `MainActivity` shows the dialog and sends the picture.
#[cfg(target_os = "android")]
mod android {
    use super::Then;
    use std::ffi::c_void;
    use std::sync::Mutex;

    /// `MSG_CHOOSE_PHOTO` in `MainActivity.java`.
    const CHOOSE_PHOTO: u32 = 0x8002;
    static THEN: Mutex<Option<Then>> = Mutex::new(None);

    extern "C" {
        fn SDL_AndroidSendMessage(command: u32, param: i32) -> i32;
    }

    pub(in super::super) fn choose_photo(then: Then) {
        *THEN.lock().unwrap() = Some(then);
        // Java can't be called on the stack of a guest thread. SDL attaches
        // other threads by itself.
        std::thread::spawn(|| {
            // SAFETY: SDL has been set up long before there is a dashboard.
            if unsafe { SDL_AndroidSendMessage(CHOOSE_PHOTO, 0) } != 0 {
                log!("Achievements: the photos can't be opened");
            }
        });
    }

    /// The places of these functions in
    /// <https://docs.oracle.com/javase/8/docs/technotes/guides/jni/spec/functions.html>.
    const GET_ARRAY_LENGTH: usize = 171;
    const GET_BYTE_ARRAY_REGION: usize = 200;

    #[no_mangle]
    extern "system" fn Java_org_touchhle_android_MainActivity_photoChosen(
        env: *mut c_void,
        _class: *mut c_void,
        array: *mut c_void,
    ) {
        type Length = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
        type Region = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, i32, *mut u8);
        let then = THEN.lock().unwrap().take();
        let bytes = (|| {
            if array.is_null() {
                return None;
            }
            // SAFETY: Java gives this thread's environment, and the types are
            // those of the functions at these places.
            unsafe {
                let length = crate::android_jni::table_fn::<Length>(env, GET_ARRAY_LENGTH)?;
                let region = crate::android_jni::table_fn::<Region>(env, GET_BYTE_ARRAY_REGION)?;
                let length = length(env, array);
                let mut bytes = vec![0; usize::try_from(length).ok()?];
                region(env, array, 0, length, bytes.as_mut_ptr());
                Some(bytes)
            }
        })();
        if let Some(then) = then {
            then(bytes);
        }
    }
}
#[cfg(target_os = "android")]
pub(super) use android::choose_photo;

#[cfg(not(target_os = "android"))]
pub(super) fn choose_photo(then: Then) {
    std::thread::spawn(move || {
        let path = ask();
        then(path.and_then(|path| std::fs::read(path).ok()));
    });
}

/// Each prints the path. All of them are a part of the system, or of its
/// desktop.
#[cfg(target_os = "macos")]
const COMMANDS: &[&[&str]] = &[&[
    "osascript",
    "-e",
    "POSIX path of (choose file of type {\"public.image\"})",
]];
/// <https://learn.microsoft.com/dotnet/api/system.windows.forms.openfiledialog>
#[cfg(windows)]
const COMMANDS: &[&[&str]] = &[&[
    "powershell.exe",
    "-NoProfile",
    "-STA",
    "-Command",
    "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
     Add-Type -AssemblyName System.Windows.Forms; \
     $d = New-Object System.Windows.Forms.OpenFileDialog; \
     $d.Filter = 'Pictures|*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif'; \
     $f = New-Object System.Windows.Forms.Form -Property @{TopMost = $true}; \
     if ($d.ShowDialog($f) -eq 'OK') { [Console]::Write($d.FileName) }",
]];
#[cfg(not(any(target_os = "macos", windows)))]
const COMMANDS: &[&[&str]] = &[
    &[
        "zenity",
        "--file-selection",
        "--file-filter=*.png *.jpg *.jpeg *.webp *.bmp *.gif",
    ],
    &[
        "kdialog",
        "--getopenfilename",
        ".",
        "*.png *.jpg *.jpeg *.webp *.bmp *.gif",
    ],
];

#[cfg(not(target_os = "android"))]
fn ask() -> Option<std::path::PathBuf> {
    for command in COMMANDS {
        let mut process = std::process::Command::new(command[0]);
        process.args(&command[1..]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            process.creation_flags(CREATE_NO_WINDOW);
        }
        match process.output() {
            Ok(output) => {
                let path = String::from_utf8(output.stdout).ok()?;
                let path = path.trim_end_matches(['\r', '\n']);
                return (!path.is_empty()).then(|| path.into());
            }
            Err(error) => log!("Achievements: no {}: {error}", command[0]),
        }
    }
    None
}
