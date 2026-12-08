/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
// Allow the crate to have a non-snake-case name (touchHLE).
// This also allows items in the crate to have non-snake-case names.
#![allow(non_snake_case)]
// std's main wrapper catches panics with a WebAssembly exception handler,
// which Asyncify (used to yield to the browser) can't unwind through.
#![cfg_attr(target_os = "emscripten", no_main)]

#[cfg(not(target_os = "emscripten"))]
fn main() -> std::process::ExitCode {
    match touchHLE::main(std::env::args()) {
        Ok(termination) => {
            std::process::ExitCode::from(termination.map_or(0, |result| result.exit_code()) as u8)
        }
        Err(error) => {
            eprintln!("HyperHLE failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "emscripten")]
#[no_mangle]
pub extern "C" fn main(
    argc: std::ffi::c_int,
    argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    // A panic that crosses the wasm boundary reaches JavaScript as an opaque
    // WebAssembly.Exception, so put the message and location in the console
    // first: that is the only trace a browser user or a test run would get.
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            *s
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.as_str()
        } else {
            "(non-string payload)"
        };
        match info.location() {
            Some(location) => eprintln!("Panic at {location}: {payload}"),
            None => eprintln!("Panic: {payload}"),
        }
    }));
    let args = (0..argc as usize).map(|i| unsafe {
        std::ffi::CStr::from_ptr(*argv.add(i))
            .to_string_lossy()
            .into_owned()
    });
    match touchHLE::main(args) {
        Ok(termination) => termination.map_or(0, |result| result.exit_code()) as i32,
        Err(error) => {
            eprintln!("HyperHLE failed: {error}");
            1
        }
    }
}
