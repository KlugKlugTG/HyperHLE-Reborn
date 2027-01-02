/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use crate::abi::GuestFunction;
use crate::bundle::Bundle;
use crate::cpu::Cpu;
use crate::mach_o::MachO;
use crate::mem::{ConstPtr, Mem, MutPtr};

const SITE: u32 = 0x0026_1b1c;
const SUBTRACT: u32 = 0x0036_7894;
const SVC: u32 = 0xa9;
// The hit-health function reads the fighter data through r5. Its Player
// flag is the same byte used by the game's "bot" / "player" diagnostics.
const WINDOWS: [(u32, &[u8]); 3] = [
    (
        SITE,
        &[0x5c, 0x17, 0x04, 0xeb, 0x00, 0x10, 0xa0, 0xe3,
          0x00, 0x60, 0xa0, 0xe1, 0xff, 0x18, 0x04, 0xeb],
    ),
    (SUBTRACT, &[0x02, 0x11, 0x21, 0xe2, 0x80, 0x20, 0xb0, 0xe1]),
    (
        0x002a_bb08,
        &[0xe0, 0x20, 0x94, 0xe5, 0x1c, 0x10, 0xd2, 0xe5,
          0x6c, 0x30, 0x9f, 0xe5, 0x00, 0x00, 0x51, 0xe3],
    ),
];

#[derive(Clone, Copy)]
pub(super) struct Hooks {
    site: u32,
    subtract: u32,
}

impl Hooks {
    pub(super) fn install(
        bundle: &Bundle,
        executable: &MachO,
        mem: &mut Mem,
    ) -> Result<Option<Self>, &'static str> {
        if bundle.bundle_identifier() != "com.nekki.shadowfight" {
            return Ok(None);
        }
        if bundle.short_version() != "1.0.0" {
            return Err("this option requires Shadow Fight 2 1.0.0");
        }
        let mismatch = "the executable does not match Shadow Fight 2 1.0.0 ARMv7";
        // Marmalade stores this ARM code in __symbolstub1, not __text.
        let code = executable.sections.iter().find(|section| {
            section.segment_name == "__TEXT" && section.name == "__symbolstub1"
        }).ok_or(mismatch)?;
        for (preferred, expected) in WINDOWS {
            let address = preferred.checked_add(executable.slide).ok_or(mismatch)?;
            let end = address.checked_add(expected.len() as u32).ok_or(mismatch)?;
            if address < code.addr || end > code.next_section_addr()
                || mem.bytes_at(ConstPtr::from_bits(address), expected.len() as u32) != expected
            {
                return Err(mismatch);
            }
        }
        let site = SITE.checked_add(executable.slide).ok_or(mismatch)?;
        let subtract = SUBTRACT.checked_add(executable.slide).ok_or(mismatch)?;
        mem.write(MutPtr::from_bits(site), 0xef00_0000u32 | SVC);
        Ok(Some(Self { site, subtract }))
    }

    pub(super) fn handle_svc(self, svc: u32, cpu: &mut Cpu, mem: &mut Mem) -> bool {
        if svc != SVC || cpu.cpsr() & Cpu::CPSR_THUMB != 0
            || cpu.regs()[Cpu::PC].wrapping_sub(4) != self.site
        {
            return false;
        }
        let data = cpu.regs()[5];
        let player: u8 = mem.read(ConstPtr::from_bits(data.wrapping_add(0x1c)));
        // Recreate the BL's link register in both cases. For the player r0
        // already holds current HP, so the original clamp and UI update run
        // with that value. Enemy hits execute the original float subtraction.
        cpu.regs_mut()[Cpu::LR] = self.site + 4;
        if player == 0 {
            cpu.branch(GuestFunction::from_addr_with_thumb_bit(self.subtract));
        }
        true
    }
}
