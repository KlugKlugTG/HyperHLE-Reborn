/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use crate::bundle::Bundle;
use crate::mach_o::MachO;
use crate::mem::{Mem, MutPtr};

// Fruit Ninja 1.0, ARMv6. Sites were identified in the supplied executable
// using its C++ symbols, then checked by executing its Thumb gameplay paths.
// Both gameplay sites must match before either replacement is written.
const PATCHES: [(u32, [u8; 12], &[u8]); 2] = [
    // Bomb::CollisionResponse: mark a gameplay bomb for entity cleanup and
    // jump to the normal return. The menu callback branches around this.
    // Returning only from HitBomb leaves the bomb's explosion flag set,
    // so Bomb::Update can still spawn the full-screen blast next frame.
    (
        0x0002_e204,
        [0x00, 0x9a, 0x0e, 0xa8, 0xd3, 0x68, 0x0e, 0x93, 0x13, 0x69, 0x0f, 0x93],
        // Preserve entity flags while setting the normal deletion bit.
        // strb r3,[r2,#8]; b 0x2e224
        &[0x00, 0x9a, 0x13, 0x7a, 0x10, 0x21, 0x0b, 0x43, 0x13, 0x72, 0x09, 0xe0],
    ),
    // Fruit::KillFruit: fall through to normal entity cleanup instead of
    // creating a miss indicator, incrementing misses and ending at three.
    (
        0x0003_0850,
        [0x2b, 0xd0, 0x08, 0x9c, 0xdc, 0x23, 0xe3, 0x58, 0x00, 0x2b, 0x14, 0xd1],
        &[0xc0, 0x46], // mov r8, r8 (ARMv6-compatible Thumb NOP)
    ),
];

const MISMATCH: &str = "the executable does not match the supported Fruit Ninja 1.0 ARMv6 build";

/// Returns false for other apps, since the picker saves global overrides.
pub(super) fn install(
    bundle: &Bundle,
    executable: &MachO,
    mem: &mut Mem,
) -> Result<bool, &'static str> {
    if bundle.bundle_identifier() != "com.Halfbrick.Fruit" {
        return Ok(false);
    }
    if bundle.short_version() != "1.0" {
        return Err("this option requires Fruit Ninja 1.0");
    }
    let text = executable
        .sections
        .iter()
        .find(|section| section.segment_name == "__TEXT" && section.name == "__text")
        .ok_or(MISMATCH)?;
    let preferred = text.addr.checked_sub(executable.slide).ok_or(MISMATCH)?;
    patch_text(mem.bytes_at_mut(MutPtr::from_bits(text.addr), text.size), preferred)?;
    Ok(true)
}

fn patch_text(text: &mut [u8], preferred: u32) -> Result<(), &'static str> {
    let mut offsets = [0; PATCHES.len()];
    // Validate every site before making any change. An unsupported build
    // must not be left with only one of its two protections installed.
    for (offset, (address, expected, _)) in offsets.iter_mut().zip(PATCHES) {
        let start = address.checked_sub(preferred).ok_or(MISMATCH)? as usize;
        let end = start.checked_add(expected.len()).ok_or(MISMATCH)?;
        if text.get(start..end) != Some(expected.as_slice()) {
            return Err(MISMATCH);
        }
        *offset = start;
    }
    for (offset, (_, _, replacement)) in offsets.into_iter().zip(PATCHES) {
        text[offset..offset + replacement.len()].copy_from_slice(replacement);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: u32 = 0x0002_0000;

    fn fixture() -> Vec<u8> {
        let mut bytes = vec![0xa5; 0x12000];
        for (address, expected, _) in PATCHES {
            let start = (address - TEXT) as usize;
            bytes[start..start + expected.len()].copy_from_slice(&expected);
        }
        bytes
    }

    #[test]
    fn matching_text_changes_only_the_two_sites() {
        let original = fixture();
        let mut expected = original.clone();
        for (address, _, replacement) in PATCHES {
            let start = (address - TEXT) as usize;
            expected[start..start + replacement.len()].copy_from_slice(replacement);
        }
        let mut bytes = original;
        assert_eq!(patch_text(&mut bytes, TEXT), Ok(()));
        assert_eq!(bytes, expected);
    }

    #[test]
    fn any_signature_mismatch_leaves_every_byte_unchanged() {
        for (address, signature, _) in PATCHES {
            for i in 0..signature.len() {
                let mut bytes = fixture();
                bytes[(address - TEXT) as usize + i] ^= 0x80;
                let before = bytes.clone();
                assert_eq!(patch_text(&mut bytes, TEXT), Err(MISMATCH));
                assert_eq!(bytes, before);
            }
        }
    }

    #[test]
    fn invalid_section_bounds_leave_the_text_unchanged() {
        for preferred in [TEXT + 2, 0x0004_0000, u32::MAX] {
            let mut bytes = fixture();
            let before = bytes.clone();
            assert_eq!(patch_text(&mut bytes, preferred), Err(MISMATCH));
            assert_eq!(bytes, before);
        }
        let mut bytes = fixture();
        let (last, signature, _) = PATCHES.iter().max_by_key(|patch| patch.0).unwrap();
        bytes.truncate((last - TEXT) as usize + signature.len() - 1);
        let before = bytes.clone();
        assert_eq!(patch_text(&mut bytes, TEXT), Err(MISMATCH));
        assert_eq!(bytes, before);
    }
}
