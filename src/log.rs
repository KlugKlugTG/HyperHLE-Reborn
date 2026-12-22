/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Logging and terminal output macros.

use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex};

/// Filter for the shared HyperHLE_log.txt, independent of Debug log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LogFilter {
    #[default]
    Default,
    Unimplemented,
    UndefinedInstruction,
    Audio,
    Graphics,
    Errors,
}

impl LogFilter {
    pub const ALL: [Self; 6] = [
        Self::Default, Self::Unimplemented, Self::UndefinedInstruction,
        Self::Audio, Self::Graphics, Self::Errors,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Unimplemented => "unimplemented",
            Self::UndefinedInstruction => "undefined-instruction",
            Self::Audio => "audio",
            Self::Graphics => "graphics",
            Self::Errors => "errors",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Unimplemented => "Unimplemented",
            Self::UndefinedInstruction => "UndefinedInstruction",
            Self::Audio => "Audio",
            Self::Graphics => "Graphics",
            Self::Errors => "Errors",
        }
    }

    fn accepts(self, message: &str) -> bool {
        if self == Self::Default {
            return true;
        }
        let line = message.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| line.contains(*word));
        match self {
            Self::Default => true,
            Self::Unimplemented => has(&[
                "unimplemented", "not implemented", "does not respond to selector",
                "unhandled external relocation", "unhandled non-lazy", "unimplemented or missing",
            ]),
            Self::UndefinedInstruction => has(&["undefinedinstruction", "undefined instruction",
                "udf-regs"]),
            Self::Audio => has(&["audio", "openal", "avfoundation", "soundbank", "midi",
                "sound effect", "alcopen", "albuffer", "alsource"]),
            Self::Graphics => has(&["gles", "opengl", "eagl", "coregraphics", "shader", "glkit"]),
            Self::Errors => has(&["error", "panic", "fatal", "exception", "failed", "crash",
                "undefinedinstruction", "memoryerror"]),
        }
    }
}

static LOG_FILTER: AtomicU8 = AtomicU8::new(LogFilter::Default as u8);

pub(crate) fn log_filter() -> LogFilter {
    LogFilter::ALL[LOG_FILTER.load(Ordering::Relaxed) as usize]
}

/// Start a fresh filtered file before opening the selected game. The Default
/// mode retains the traditional append behavior unless leaving a filter.
pub(crate) fn start_log_filter(mode: LogFilter) {
    use std::io::{Seek, SeekFrom};
    let previous = log_filter();
    if mode != LogFilter::Default || previous != mode {
        if let Ok(mut file) = get_log_file().lock() {
            let _ = file.set_len(0);
            let _ = file.seek(SeekFrom::Start(0));
        }
    }
    LOG_FILTER.store(mode as u8, Ordering::Relaxed);
}

pub(crate) fn file_log_accepts(message: &str) -> bool {
    log_filter().accepts(message)
}

/// Get a handle to the log file. This is only for use by logging macros!
///
/// All the logging macros print to stderr or (on Android) logcat, but this
/// is not convenient for users who aren't accustomed to command-line tools or
/// who don't have access to ADB, so we also write to a log file.
pub fn get_log_file() -> &'static Mutex<File> {
    static LOG_FILE: LazyLock<Mutex<File>> = LazyLock::new(|| {
        let file =
            File::create(crate::paths::user_data_base_path().join(crate::paths::LOG_FILE)).unwrap();
        #[cfg(unix)]
        crate::crash_handler::set_log_fd(std::os::fd::AsRawFd::as_raw_fd(&file));
        Mutex::new(file)
    });

    &LOG_FILE
}

/// The module prefix for log lines: the crate's historical `touchHLE` name
/// (used by `module_path!()`) swapped for the project's current brand.
macro_rules! display_module_path {
    () => {
        // The crate is still named touchHLE internally, but the project is
        // HyperHLE; swap the prefix out in the log output.
        module_path!().replacen("touchHLE", "HyperHLE", 1)
    };
}

/// Prints a log message unconditionally. Use this for errors or warnings.
///
/// The message is prefixed with the module path, so it is clear where it comes
/// from.
macro_rules! log {
    ($($arg:tt)+) => {
        echo!("{}: {}", display_module_path!(), format_args!($($arg)+))
    }
}

/// Same as [log], but silently fails on panic instead of
/// panicking.
macro_rules! log_no_panic {
    ($($arg:tt)+) => {
        echo_no_panic!("{}: {}", display_module_path!(), format_args!($($arg)+));
    }
}

// Global runtime switch. Logging can happen on host worker threads, so
// publish the setting atomically without depending on an Environment.
static DEBUG_LOG_ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_debug_log_enabled(enabled: bool) {
    DEBUG_LOG_ENABLED.store(enabled, Ordering::Relaxed);
}

#[inline]
pub(crate) fn debug_log_enabled(module: &str) -> bool {
    DEBUG_LOG_ENABLED.load(Ordering::Relaxed) || ENABLED_MODULES.contains(&module)
}

/// Like [log], but prints only when global debug logging or debugging for
/// the current module is enabled. Arguments are not evaluated otherwise.
macro_rules! log_dbg {
    ($($arg:tt)+) => {
        if $crate::log::debug_log_enabled(module_path!()) {
            log!($($arg)*);
        }
    }
}

/// Like [log], but messages only log once.
/// To be used for log messages that are known to spam the log file (like those
/// logged every frame).
macro_rules! log_once {
    ($msg:literal) => {{
        static LOG_ONCE: std::sync::Once = std::sync::Once::new();
        LOG_ONCE.call_once(|| {
            log!("{} [this log will only be shown once]", $msg);
        });
    }};
    ($($arg:tt)+) => {{
        static LOG_ONCE: std::sync::Once = std::sync::Once::new();
        LOG_ONCE.call_once(|| {
            log!(
                "{} [this log will only be shown once]",
                format_args!($($arg)+)
            );
        });
    }};
}

/// Print a message (with implicit newline). This should be used for all
/// HyperHLE output that isn't coming from the app itself.
///
/// Prefer use [log] or [log_dbg] for errors and warnings during emulation.
macro_rules! echo {
    ($($arg:tt)+) => {
        {
            let mut formatted_str = format!($($arg)+);

            #[cfg(target_os = "android")]
            {
                sdl2::log::log(&formatted_str);
            }
            #[cfg(not(target_os = "android"))]
            eprintln!("{}", formatted_str);

            if $crate::log::file_log_accepts(&formatted_str) {
              if let Ok(mut log_file) = $crate::log::get_log_file().lock() {
                // Append the newline into the same buffer so the line reaches
                // the file in a single write syscall (halves per-line I/O; this
                // matters on slow storage such as Android's app sandbox).
                formatted_str.push('\n');
                let _ = std::io::Write::write_all(&mut *log_file, formatted_str.as_bytes());
              }
            }
        }
    };
    () => {
        {
            #[cfg(target_os = "android")]
            {
                sdl2::log::log("");
            }
            #[cfg(not(target_os = "android"))]
            eprintln!("");

            if $crate::log::file_log_accepts("") {
              if let Ok(mut log_file) = $crate::log::get_log_file().lock() {
                let _ = std::io::Write::write_all(&mut *log_file, b"\n");
                let _ = std::io::Write::flush(&mut *log_file);
              }
            }
        }
    }
}

/// Like [echo], but only writes to the in-file log: nothing is sent to
/// logcat/stderr. Intended for opt-in tracing of extremely hot paths (e.g.
/// per-call `--verbose-gles` output), where the logcat round-trip alone is a
/// measurable frame-time cost on Android.
macro_rules! echo_file_only {
    ($($arg:tt)+) => {
        {
            let formatted_str = format!($($arg)+);

            if $crate::log::file_log_accepts(&formatted_str) {
              if let Ok(mut log_file) = $crate::log::get_log_file().lock() {
                let _ = std::io::Write::write_all(&mut *log_file, formatted_str.as_bytes());
                let _ = std::io::Write::write_all(&mut *log_file, b"\n");
              }
            }
        }
    };
}

/// Like [log], but only writes to the in-file log (never logcat/stderr). To
/// be used for per-call traces that can emit thousands of lines per second.
macro_rules! log_file_only {
    ($($arg:tt)+) => {
        echo_file_only!("{}: {}", display_module_path!(), format_args!($($arg)+))
    };
}

/// Same as [echo], but silently fails on panic instead of
/// panicking.
macro_rules! echo_no_panic {
    ($($arg:tt)*) => {
        {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                echo!($($arg)*);
            }));
        }
    }
}

/// Put modules to enable [log_dbg] for here, e.g. "touchHLE::mem" to see when
/// memory is allocated and freed. Keep the default empty to avoid hot-path log
/// traffic in normal builds.
#[cfg(not(target_os = "ios"))]
pub const ENABLED_MODULES: &[&str] = &["touchHLE::frameworks::media_player::movie_player"];
// NOTE: keep this EMPTY for builds that run on an iOS device. Every
// `log_dbg!` does two blocking writes (stderr, which the iOS host redirects to
// a file, and HyperHLE_log.txt). On the main thread that starves UIKit of the
// run-loop time it needs to dispatch touches.
#[cfg(target_os = "ios")]
pub const ENABLED_MODULES: &[&str] = &[];

#[cfg(test)]
mod filter_tests {
    use super::LogFilter;

    #[test]
    fn log_filters_accept_only_matching_messages() {
        assert!(LogFilter::Default.accepts("ordinary startup"));
        assert!(LogFilter::Unimplemented.accepts("Call to unimplemented GLES function"));
        assert!(LogFilter::Unimplemented.accepts("does not respond to selector"));
        assert!(!LogFilter::Unimplemented.accepts("UndefinedInstruction"));
        assert!(LogFilter::UndefinedInstruction.accepts("Guest UndefinedInstruction at 0x1234"));
        assert!(!LogFilter::UndefinedInstruction.accepts("MemoryError"));
        assert!(LogFilter::Audio.accepts("Audio: call to _AudioFileOpenURL is unimplemented"));
        assert!(!LogFilter::Audio.accepts("ordinary startup"));
        assert!(LogFilter::Errors.accepts("FATAL SIGNAL"));
        assert!(LogFilter::Graphics.accepts("GLES: shader compilation"));
        for mode in LogFilter::ALL {
            assert_eq!(LogFilter::from_name(mode.name()), Some(mode));
        }
    }
}
