//! API-compatible stand-in for the parts of `ureq` that HyperHLE uses.
//!
//! On native hosts this delegates to the real `ureq` (feature `tls`). On
//! emscripten the TLS stack (ring) has no `SecureRandom` implementation, so
//! `ureq` cannot be built; there every request fails with a transport error,
//! which callers surface as ordinary network failures.

#[cfg(feature = "tls")]
pub use ureq_impl::*;

#[cfg(feature = "tls")]
#[path = "ureq_impl.rs"]
mod ureq_impl;

#[cfg(not(feature = "tls"))]
pub use stub_impl::*;

#[cfg(not(feature = "tls"))]
#[path = "stub_impl.rs"]
mod stub_impl;
