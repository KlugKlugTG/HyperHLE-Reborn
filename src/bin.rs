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

/// Print a panic without allocating and without touching Rust's stdio. During
/// a panic the allocator may already be exhausted and the stderr lock may be
/// held; a second panic there is what turned a clear message into a bare
/// `WebAssembly.Exception` in the browser.
fn report_panic_line(prefix: &str, text: &str) {
    let mut buf = [0u8; 640];
    let mut n = 0usize;
    for &b in prefix.as_bytes().iter().chain(text.as_bytes()) {
        if n + 2 >= buf.len() {
            break;
        }
        buf[n] = b;
        n += 1;
    }
    buf[n] = 0;
    emit_panic_line(&buf[..=n]);
}

/// `file.rs:123: message` — the line number is formatted by hand so that no
/// allocation happens inside the hook.
fn report_panic_where(file: &str, line: u32, text: &str) {
    let mut buf = [0u8; 640];
    let mut n = 0usize;
    put(&mut buf, &mut n, b"[panic] ");
    put(&mut buf, &mut n, file.as_bytes());
    put(&mut buf, &mut n, b":");
    let mut digits = [0u8; 10];
    let mut count = 0usize;
    let mut value = line;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for i in (0..count).rev() {
        put(&mut buf, &mut n, &[digits[i]]);
    }
    put(&mut buf, &mut n, b": ");
    put(&mut buf, &mut n, text.as_bytes());
    buf[n] = 0;
    emit_panic_line(&buf[..=n]);
}

fn put(buf: &mut [u8], n: &mut usize, bytes: &[u8]) {
    for &b in bytes {
        if *n + 2 >= buf.len() {
            return;
        }
        buf[*n] = b;
        *n += 1;
    }
}

fn emit_panic_line(line: &[u8]) {
    #[cfg(target_os = "emscripten")]
    unsafe {
        extern "C" {
            fn emscripten_log(flags: std::ffi::c_int, format: *const std::ffi::c_char, ...);
        }
        const EM_LOG_ERROR: std::ffi::c_int = 1 << 1;
        const EM_LOG_CONSOLE: std::ffi::c_int = 1 << 3;
        emscripten_log(
            EM_LOG_ERROR | EM_LOG_CONSOLE,
            b"%s\n\0".as_ptr() as *const std::ffi::c_char,
            line.as_ptr() as *const std::ffi::c_char,
        );
    }
    #[cfg(not(target_os = "emscripten"))]
    {
        let text = String::from_utf8_lossy(&line[..line.len() - 1]);
        eprintln!("{text}");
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
            Some(location) => report_panic_where(location.file(), location.line(), payload),
            None => report_panic_line("[panic] ", payload),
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
