/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `<syslog.h>` — the BSD syslog client API.
//!
//! iOS keeps a syslog facility for the system itself, but a guest app has no
//! way to reach it (and no way to see its output), so the messages are routed
//! to the emulator's own log. The formatting is shared with `printf`, which
//! keeps `%s`, `%@`-free format strings and numeric conversions working.

use crate::abi::{DotDotDot, VaList};
use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::stdio::printf::printf_inner;
use crate::mem::ConstPtr;
use crate::Environment;

fn format_and_log(env: &mut Environment, priority: i32, format: ConstPtr<u8>, args: VaList) {
    if format.is_null() {
        return;
    }
    let formatted = printf_inner::<false, _>(env, |mem, idx| mem.read(format + idx), args);
    log!(
        "syslog[{}]: {}",
        priority,
        String::from_utf8_lossy(&formatted)
    );
}

/// `void syslog(int priority, const char *message, ...)`
fn syslog(env: &mut Environment, priority: i32, format: ConstPtr<u8>, args: DotDotDot) {
    format_and_log(env, priority, format, args.start());
}

/// `void vsyslog(int priority, const char *message, va_list args)`
fn vsyslog(env: &mut Environment, priority: i32, format: ConstPtr<u8>, args: VaList) {
    format_and_log(env, priority, format, args);
}

/// `void openlog(const char *ident, int option, int facility)` — there is no
/// syslog socket to open, so the identity/options are accepted and ignored.
fn openlog(_env: &mut Environment, _ident: ConstPtr<u8>, _option: i32, _facility: i32) {}

/// `void closelog(void)` — pairs with `openlog()`, nothing to close.
fn closelog(_env: &mut Environment) {}

/// `int setlogmask(int mask)` — returns the previous mask. HyperHLE logs
/// every message regardless of the mask, so the mask is accepted but unused.
fn setlogmask(_env: &mut Environment, mask: i32) -> i32 {
    mask
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(syslog(_, _, _)),
    export_c_func!(vsyslog(_, _, _)),
    export_c_func!(openlog(_, _, _)),
    export_c_func!(closelog()),
    export_c_func!(setlogmask(_)),
];
