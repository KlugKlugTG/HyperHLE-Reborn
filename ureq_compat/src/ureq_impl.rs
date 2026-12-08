//! Real-HTTP implementation on top of `ureq` 2.x.

use std::io::Read;
use std::time::Duration;

pub use ureq::{Agent, AgentBuilder, Error, Request, Response};

/// Keep ureq's own behavior; the API surface used by touchHLE matches
/// directly, so no shims are needed here.
pub type Transport = ureq::Transport;
