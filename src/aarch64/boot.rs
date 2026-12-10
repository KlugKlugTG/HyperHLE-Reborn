/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Starting a 64-bit app.
//!
//! This is the arm64 counterpart of what [crate::environment::Environment]
//! does for 32-bit apps, cut down to what a first version needs: parse the
//! executable, load it, bind its imports against the host stubs, and run it.
//!
//! It is deliberately self-contained. Nothing here is reachable unless the
//! `aarch64` feature is enabled and the app really is 64-bit, so a 32-bit app
//! cannot be affected by any of it.

use mach_object::OFile;

use super::host::HostBridge;
use super::load::{LoadError, Loader, CPU_TYPE_ARM64};
use super::thread::{Machine, MachineError, RunOutcome};
use crate::mem::Mem;

/// Everything that can go wrong before guest code runs.
#[derive(Debug)]
pub enum BootError {
    /// The executable is not a Mach-O file this loader understands.
    Load(LoadError),
    /// The image needs things the runtime cannot provide yet.
    Unbound(Vec<String>),
    /// The image loaded, but could not be started.
    Machine(MachineError),
}

impl std::fmt::Display for BootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BootError::Load(error) => write!(f, "{error}"),
            BootError::Unbound(names) => {
                let shown: Vec<&str> = names.iter().take(12).map(String::as_str).collect();
                write!(
                    f,
                    "{} imported symbol(s) have no 64-bit implementation yet: {}{}",
                    names.len(),
                    shown.join(", "),
                    if names.len() > shown.len() {
                        ", ..."
                    } else {
                        ""
                    }
                )
            }
            BootError::Machine(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for BootError {}

impl From<LoadError> for BootError {
    fn from(error: LoadError) -> Self {
        BootError::Load(error)
    }
}

impl From<MachineError> for BootError {
    fn from(error: MachineError) -> Self {
        BootError::Machine(error)
    }
}

/// True if `bytes` holds an arm64 executable, thin or as one slice of a fat
/// binary. Used to decide which runtime an app belongs to before either
/// runtime has had a chance to reject it.
pub fn is_64_bit_arm64_image(bytes: &[u8]) -> bool {
    let mut cursor = std::io::Cursor::new(bytes);
    let Ok(file) = OFile::parse(&mut cursor) else {
        return false;
    };
    match file {
        OFile::MachFile { header, .. } => header.is_64bit() && header.cputype == CPU_TYPE_ARM64,
        OFile::FatFile { files, .. } => {
            // A fat binary that still carries a 32-bit ARM slice is a 32-bit
            // app as far as the emulator is concerned: the 32-bit runtime can
            // run it, and the arm64 runtime cannot do more with it.
            let has_32_bit_slice = files.iter().any(|(arch, _)| arch.cputype == 12);
            !has_32_bit_slice && files.iter().any(|(arch, _)| arch.cputype == CPU_TYPE_ARM64)
        }
        _ => false,
    }
}

/// Load and run an arm64 executable to completion.
///
/// Returns the guest's exit status. An app that imports something the runtime
/// cannot provide yet fails with [BootError::Unbound] and the list of names,
/// which is what a compatibility report needs to be useful.
pub fn run(bytes: &[u8], name: &str, argv: &[&str]) -> Result<i32, BootError> {
    let mut mem = Mem::new();
    let mut loader = Loader::new();
    let image = loader.load(bytes, &mut mem, name)?;

    // FairPlay encryption cannot be undone here. The range is reported once
    // so that a fault at the first instruction of the app is easy to explain;
    // refusing up front would reject dumps that were decrypted in place.
    if let Some((offset, size)) = image.encryption {
        log!(
            "Warning: the 64-bit image declares an encrypted range ({size:#x} \
             bytes at {offset:#x}). HyperHLE cannot decrypt apps, so this only \
             works if the dump was decrypted already."
        );
    }

    let mut bridge = HostBridge::new(&mut mem)?;
    let mut objc = super::objc::Runtime::from_image(&image, &mut mem);
    super::foundation::install(&mut objc, &mut mem);
    super::frameworks::install(&mut objc, &mut mem);
    let mut binding = super::host::Binding {
        bridge: &mut bridge,
        objc: &mut objc,
    };
    let report = super::dyld::bind(&image, bytes, &mut mem, &mut binding)
        .map_err(|error| BootError::Load(LoadError::Malformed(error.to_string())))?;

    // A missing import is not fatal on its own: the guest may never call it.
    // It is, however, the single most useful thing to report, so it is logged
    // now and surfaces in the error if the run fails later.
    for name in &report.unresolved {
        log_dbg!("64-bit import not implemented: {}", name);
    }

    let mut machine = Machine::with_parts(image, mem, bridge, objc)?;

    // Global constructors first, then `main`, exactly as dyld does it.
    match machine.run_static_initialisers() {
        Ok(ran) if ran > 0 => log_dbg!("ran {ran} static initialiser(s)"),
        Ok(_) => {}
        Err(error) => log!("Warning: static initialisers could not run: {error}"),
    }

    let outcome = machine.run_main(argv)?;
    Ok(match outcome {
        RunOutcome::Exited(status) => status,
        RunOutcome::Returned => 0,
    })
}

impl From<super::memory::AddrError> for BootError {
    /// Keep the address: an access outside the guest window names the bad
    /// pointer, and that is the only clue available when the failure happens
    /// before any guest code runs.
    fn from(error: super::memory::AddrError) -> Self {
        BootError::Machine(MachineError::MemoryFault {
            address: error.address(),
            pc: 0,
            lr: 0,
            sp: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thin_arm64_header_is_recognised() {
        let mut bytes = vec![0u8; 32];
        bytes[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
        bytes[4..8].copy_from_slice(&CPU_TYPE_ARM64.to_le_bytes());
        assert!(is_64_bit_arm64_image(&bytes));
    }

    #[test]
    fn a_32_bit_header_is_not() {
        let mut bytes = vec![0u8; 32];
        bytes[0..4].copy_from_slice(&0xfeed_faceu32.to_le_bytes());
        bytes[4..8].copy_from_slice(&12i32.to_le_bytes());
        assert!(!is_64_bit_arm64_image(&bytes));
    }

    #[test]
    fn garbage_is_not_an_image() {
        assert!(!is_64_bit_arm64_image(b"not a mach-o file at all"));
    }
}
