/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Per-context cache of host OpenGL entry points.
//!
//! The generated bindings keep their function pointers in process-wide tables,
//! so the tables have to be filled again whenever a different host context
//! becomes current. Apps with several `EAGLContext`s (Unity and most engines
//! with a loader thread) switch several times per frame. Asking the driver for
//! hundreds of symbols by name each time is a string lookup per symbol, which
//! is particularly slow in Android's `eglGetProcAddress`.
//!
//! The answers cannot change while a context exists, so ask only once. They
//! are kept per context, not per process, because WGL allows a different
//! address in each context:
//! <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-wglgetprocaddress>

use std::ffi::c_void;

#[derive(Default)]
pub struct ProcAddresses {
    /// Results in the order the bindings request them. That order is fixed, so
    /// replaying needs no search.
    resolved: Vec<(&'static str, *const c_void)>,
}

impl ProcAddresses {
    /// Returns a loader for one complete pass over the binding tables. The
    /// first pass asks `resolve`, later passes repeat its answers.
    pub fn loader<'a>(
        &'a mut self,
        mut resolve: impl FnMut(&'static str) -> *const c_void + 'a,
    ) -> impl FnMut(&'static str) -> *const c_void + 'a {
        let mut next = 0;
        move |symbol| {
            let index = next;
            next += 1;
            if let Some(&(cached_symbol, address)) = self.resolved.get(index) {
                if cached_symbol == symbol {
                    return address;
                }
                // The caller loads its tables in another order than before.
                self.resolved.truncate(index);
            }
            let address = resolve(symbol);
            self.resolved.push((symbol, address));
            address
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ProcAddresses;
    use std::cell::RefCell;
    use std::ffi::c_void;

    fn address(symbol: &str) -> *const c_void {
        match symbol {
            "glMissing" => std::ptr::null(),
            _ => symbol.len() as *const c_void,
        }
    }

    #[test]
    fn later_passes_do_not_ask_the_driver_again() {
        let asked = RefCell::new(Vec::new());
        let resolve = |symbol| {
            asked.borrow_mut().push(symbol);
            address(symbol)
        };
        let symbols = ["glClear", "glMissing", "glDrawArrays"];
        let mut addresses = ProcAddresses::default();
        for _ in 0..3 {
            let mut load = addresses.loader(resolve);
            for symbol in symbols {
                assert_eq!(load(symbol), address(symbol));
            }
        }
        assert_eq!(*asked.borrow(), symbols);
    }

    #[test]
    fn a_different_order_never_returns_the_wrong_function() {
        let mut addresses = ProcAddresses::default();
        for order in [
            ["glClear", "glMissing", "glDrawArrays"],
            ["glClear", "glDrawArrays", "glMissing"],
            ["glMissing", "glClear", "glDrawArrays"],
        ] {
            let mut load = addresses.loader(address);
            for symbol in order {
                assert_eq!(load(symbol), address(symbol));
            }
        }
    }
}
