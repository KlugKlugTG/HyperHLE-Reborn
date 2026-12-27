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

// Preferred Thumb addresses and prologues identified in A8Port ARM64 Beta 1.
const SPEND_SITE: u32 = 0x0029_2fb4;
const SPEND_ENTRY: [u8; 4] = [0x90, 0xb5, 0x04, 0x46]; // push {r4,r7,lr}; mov r4,r0
const CREDIT_SITE: u32 = 0x0029_3090;
// movw r1, #0x8fb8; movt r1, #0x66
const CREDIT_ENTRY: [u8; 8] = [0x48, 0xf6, 0xb8, 0x71, 0xc0, 0xf2, 0x66, 0x01];
const THUMB_SVC: u32 = 0xa8;
const HOOK_INSTRUCTION: [u8; 2] = [THUMB_SVC as u8, 0xdf];

#[derive(Clone, Copy)]
pub(super) struct Hooks {
    spend: u32,
    credit: u32,
}

impl Hooks {
    pub(super) fn install(
        bundle: &Bundle,
        executable: &MachO,
        mem: &mut Mem,
    ) -> Result<Self, &'static str> {
        if !bundle
            .bundle_identifier()
            .eq_ignore_ascii_case("com.gameloft.asphalt8")
            || bundle.short_version() != "1.0.0"
        {
            return Err("this option requires Asphalt 8 1.0.0");
        }

        let spend = Self::find_site(executable, mem, SPEND_SITE, &SPEND_ENTRY)?;
        let credit = Self::find_site(executable, mem, CREDIT_SITE, &CREDIT_ENTRY)?;
        // Validate both entries before touching any guest code.
        for address in [spend, credit] {
            mem.bytes_at_mut(MutPtr::from_bits(address), 2)
                .copy_from_slice(&HOOK_INSTRUCTION);
        }
        Ok(Self { spend, credit })
    }

    fn find_site(
        executable: &MachO,
        mem: &Mem,
        preferred_address: u32,
        expected: &[u8],
    ) -> Result<u32, &'static str> {
        let address = preferred_address + executable.slide;
        let size = expected.len() as u32;
        let in_code = executable.sections.iter().any(|section| {
            section.segment_name == "__TEXT"
                && section.name == "__text"
                && address >= section.addr
                && address + size <= section.next_section_addr()
        });
        if !in_code || mem.bytes_at(ConstPtr::from_bits(address), size) != expected {
            return Err("the ARMv7 executable does not match the supported build");
        }
        Ok(address)
    }

    pub(super) fn handle_svc(self, svc: u32, cpu: &mut Cpu, mem: &mut Mem) -> bool {
        if svc != THUMB_SVC || cpu.cpsr() & Cpu::CPSR_THUMB == 0 {
            return false;
        }
        // Dynarmic leaves Thumb PC after the 16-bit SVC.
        let pc = cpu.regs()[Cpu::PC].wrapping_sub(2);
        if pc == self.credit {
            let lr = cpu.regs()[Cpu::LR];
            cpu.regs_mut()[0] = i32::MAX as u32;
            cpu.branch(GuestFunction::from_addr_with_thumb_bit(lr));
        } else if pc == self.spend {
            // Zero the debit and execute the push displaced by the SVC.
            let regs = cpu.regs_mut();
            let sp = regs[Cpu::SP].wrapping_sub(12);
            mem.write(MutPtr::from_bits(sp), regs[4]);
            mem.write(MutPtr::from_bits(sp.wrapping_add(4)), regs[7]);
            mem.write(MutPtr::from_bits(sp.wrapping_add(8)), regs[Cpu::LR]);
            regs[Cpu::SP] = sp;
            regs[1] = 0;
        } else {
            return false;
        }
        true
    }
}
