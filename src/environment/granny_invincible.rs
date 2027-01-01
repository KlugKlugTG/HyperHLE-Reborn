/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use crate::mach_o::MachO;
use crate::mem::{ConstPtr, Mem, MutPtr};

pub(super) const BUNDLE_ID: &str = "com.dvloper.granny";

// Expected bytes start at each patched instruction and include the next
// instruction. The Thumb jumps follow existing non-attack paths.
const PATCHES: [(u32, [u8; 8], &[u8]); 4] = [
    // EnemyAIGranny.FixedUpdate: continue without setting playerGetCaught.
    (
        0x0007_314c,
        [0x00, 0xf0, 0x87, 0x84, 0x9b, 0xf8, 0xb8, 0x00],
        &[0x00, 0xbf, 0x00, 0xbf],
    ),
    // EnemyAIGranny.FixedUpdate: skip the capture sequence under the bed.
    (
        0x0007_3174,
        [0x00, 0xf0, 0x5c, 0x83, 0x9b, 0xf8, 0xa6, 0x00],
        &[0x5c, 0xe3, 0x00, 0xbf],
    ),
    // AIfollow.Update: take the out-of-range path at both attack checks.
    (
        0x0005_d7b6,
        [0x80, 0xf2, 0xc4, 0x80, 0x00, 0x20, 0x4f, 0xf0],
        &[0xc4, 0xe0, 0x00, 0xbf],
    ),
    (
        0x0005_d800,
        [0x23, 0xda, 0x9a, 0xf8, 0x72, 0x00, 0x00, 0xb3],
        &[0x23, 0xe0],
    ),
];

pub(super) fn install(executable: &MachO, mem: &mut Mem) -> Result<(), &'static str> {
    let mismatch = "the executable does not match the supported Granny 1.0 ARMv7 build";
    let text = executable
        .sections
        .iter()
        .find(|section| section.segment_name == "__TEXT" && section.name == "__text")
        .ok_or(mismatch)?;
    let mut addresses = [0; PATCHES.len()];

    for (site, (preferred, expected, _)) in addresses.iter_mut().zip(PATCHES) {
        let address = preferred.checked_add(executable.slide).ok_or(mismatch)?;
        let size = expected.len() as u32;
        let end = address.checked_add(size).ok_or(mismatch)?;
        if address < text.addr
            || end > text.next_section_addr()
            || mem.bytes_at(ConstPtr::from_bits(address), size) != expected
        {
            return Err(mismatch);
        }
        *site = address;
    }

    for (address, (_, _, replacement)) in addresses.into_iter().zip(PATCHES) {
        mem.bytes_at_mut(MutPtr::from_bits(address), replacement.len() as u32)
            .copy_from_slice(replacement);
    }
    Ok(())
}
