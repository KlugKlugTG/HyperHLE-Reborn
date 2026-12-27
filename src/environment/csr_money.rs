/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use crate::bundle::Bundle;
use crate::mach_o::MachO;
use crate::mem::{ConstPtr, Mem, MutPtr};

// Each address is the middle instruction of an ARM instruction signature.
const PATCHES: [(u32, [u32; 3], u32); 5] = [
    // CanBuyCar: continue past the cash comparison.
    (
        0x001d_acb4,
        [0xe150_0006, 0xaa00_0004, 0xe59b_0008],
        0xea00_0004,
    ),
    // CanBuyUpgrade: continue to the separate gold check.
    (
        0x001d_b190,
        [0xe150_0001, 0xaa00_0001, 0xe3a0_0000],
        0xea00_0001,
    ),
    // OrderCar and OrderUpgrade: pass zero cash to SpendCash.
    (
        0x001d_ae34,
        [0xe1a0_0005, 0xe1a0_1004, 0xebff_fb30],
        0xe3a0_1000,
    ),
    (
        0x001d_b234,
        [0xeb0b_2116, 0xe1a0_1000, 0xe1a0_0005],
        0xe3a0_1000,
    ),
    // OrderUpgrade: record zero in MoneySpentOnUpgrades.
    (
        0x001d_b260,
        [0xeb0b_210b, 0xe1a0_2000, 0xe59b_0010],
        0xe3a0_2000,
    ),
];

pub(super) fn install(
    bundle: &Bundle,
    executable: &MachO,
    mem: &mut Mem,
) -> Result<(), &'static str> {
    if bundle.bundle_identifier() != "com.naturalmotion.csr4c3" || bundle.bundle_version() != "1.0.2"
    {
        return Err("this option requires CSR Racing 1.0.2");
    }

    let mismatch = "the ARMv7 executable does not match the supported CSR Racing build";
    let text = executable
        .sections
        .iter()
        .find(|section| section.segment_name == "__TEXT" && section.name == "__text")
        .ok_or(mismatch)?;

    // Check every site before writing any instructions.
    for &(address, signature, _) in &PATCHES {
        let start = (address - 4).checked_add(executable.slide).ok_or(mismatch)?;
        let end = start.checked_add(12).ok_or(mismatch)?;
        if start < text.addr || end > text.next_section_addr() {
            return Err(mismatch);
        }
        let bytes = mem.bytes_at(ConstPtr::from_bits(start), 12);
        if !bytes
            .chunks_exact(4)
            .zip(signature)
            .all(|(instruction, expected)| instruction == expected.to_le_bytes())
        {
            return Err(mismatch);
        }
    }

    for &(address, _, replacement) in &PATCHES {
        let address = address + executable.slide;
        mem.bytes_at_mut(MutPtr::from_bits(address), 4)
            .copy_from_slice(&replacement.to_le_bytes());
    }
    Ok(())
}
