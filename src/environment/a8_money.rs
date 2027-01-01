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
// 1.7.2 calls the credit getter from a shared purchase affordability check.
const SPEND_SITE_172: u32 = 0x0008_5c98;
const SPEND_ENTRY_172: [u8; 10] = [0xf0, 0xb5, 0x03, 0xaf, 0x2d, 0xe9, 0x00, 0x0d, 0x83, 0x46];
const CASH_CHECK_172: u32 = 0x0003_4208;
const CASH_CALL_172: [u8; 8] = [0x54, 0xf0, 0x74, 0xf9, 0x40, 0xec, 0x10, 0x0b];
// mvn.w r0, #0x80000000
const MAX_CREDITS: [u8; 4] = [0x6f, 0xf0, 0x00, 0x40];

// The 2.0.0 checkout uses separate credit debit call sites for cars and upgrades.
const ZERO_DEBIT: [u8; 4] = [0x4f, 0xf0, 0x00, 0x01]; // mov.w r1, #0
const CHECKOUT_200: [(u32, [u8; 8], [u8; 4]); 3] = [
    (
        0x005f_14ba,
        [0x46, 0xf4, 0xe3, 0xfb, 0x40, 0xec, 0x10, 0x0b],
        MAX_CREDITS,
    ),
    (
        0x005f_1992,
        [0x18, 0xee, 0x10, 0x1a, 0x06, 0x46, 0x43, 0xf4],
        ZERO_DEBIT,
    ),
    (
        0x005f_1c0a,
        [0x10, 0xee, 0x10, 0x1a, 0x43, 0xf4, 0x19, 0xfe],
        ZERO_DEBIT,
    ),
];

const THUMB_SVC: u32 = 0xa8;
const HOOK_INSTRUCTION: [u8; 2] = [THUMB_SVC as u8, 0xdf];

#[derive(Clone, Copy)]
pub(super) struct Hooks {
    spend: u32,
    build: Build,
}

#[derive(Clone, Copy)]
enum Build {
    Classic { credit: u32 },
    Version172,
}

impl Hooks {
    pub(super) fn install(
        bundle: &Bundle,
        executable: &MachO,
        mem: &mut Mem,
    ) -> Result<Option<Self>, &'static str> {
        if !bundle
            .bundle_identifier()
            .eq_ignore_ascii_case("com.gameloft.asphalt8")
        {
            return Err("this option requires Asphalt 8");
        }

        let (spend, build) = if let (Some(spend), Some(credit)) = (
            Self::find_site(executable, mem, SPEND_SITE, &SPEND_ENTRY),
            Self::find_site(executable, mem, CREDIT_SITE, &CREDIT_ENTRY),
        ) {
            mem.bytes_at_mut(MutPtr::from_bits(credit), 2)
                .copy_from_slice(&HOOK_INSTRUCTION);
            (spend, Build::Classic { credit })
        } else if let (Some(spend), Some(cash_check)) = (
            Self::find_site(executable, mem, SPEND_SITE_172, &SPEND_ENTRY_172),
            Self::find_site(executable, mem, CASH_CHECK_172, &CASH_CALL_172),
        ) {
            mem.bytes_at_mut(MutPtr::from_bits(cash_check), 4)
                .copy_from_slice(&MAX_CREDITS);
            (spend, Build::Version172)
        } else {
            Self::patch_checkout_200(executable, mem)?;
            return Ok(None);
        };
        mem.bytes_at_mut(MutPtr::from_bits(spend), 2)
            .copy_from_slice(&HOOK_INSTRUCTION);
        Ok(Some(Self { spend, build }))
    }

    fn patch_checkout_200(executable: &MachO, mem: &mut Mem) -> Result<(), &'static str> {
        let mut sites = [0; CHECKOUT_200.len()];
        for (site, (address, expected, _)) in sites.iter_mut().zip(CHECKOUT_200) {
            *site = Self::find_site(executable, mem, address, &expected)
                .ok_or("the ARMv7 executable does not match the supported builds")?;
        }

        for (site, (_, _, replacement)) in sites.into_iter().zip(CHECKOUT_200) {
            mem.bytes_at_mut(MutPtr::from_bits(site), 4)
                .copy_from_slice(&replacement);
        }
        Ok(())
    }

    fn find_site(
        executable: &MachO,
        mem: &Mem,
        preferred_address: u32,
        expected: &[u8],
    ) -> Option<u32> {
        let address = preferred_address.checked_add(executable.slide)?;
        let size = expected.len() as u32;
        let end = address.checked_add(size)?;
        let in_code = executable.sections.iter().any(|section| {
            section.segment_name == "__TEXT"
                && section.name == "__text"
                && address >= section.addr
                && end <= section.next_section_addr()
        });
        (in_code && mem.bytes_at(ConstPtr::from_bits(address), size) == expected)
            .then_some(address)
    }

    pub(super) fn handle_svc(self, svc: u32, cpu: &mut Cpu, mem: &mut Mem) -> bool {
        if svc != THUMB_SVC || cpu.cpsr() & Cpu::CPSR_THUMB == 0 {
            return false;
        }
        // Dynarmic leaves Thumb PC after the 16-bit SVC.
        let pc = cpu.regs()[Cpu::PC].wrapping_sub(2);
        if let Build::Classic { credit } = self.build {
            if pc == credit {
                let lr = cpu.regs()[Cpu::LR];
                cpu.regs_mut()[0] = i32::MAX as u32;
                cpu.branch(GuestFunction::from_addr_with_thumb_bit(lr));
                return true;
            }
        }
        if pc != self.spend {
            return false;
        }

        // Recreate the register save displaced by the SVC. In 1.7.2 the
        // third argument selects the expense category (car or upgrade).
        let regs = cpu.regs_mut();
        let (saved, waive): (&[usize], bool) = match self.build {
            Build::Classic { .. } => (&[4, 7, Cpu::LR], true),
            Build::Version172 => (&[4, 5, 6, 7, Cpu::LR], matches!(regs[2], 0 | 1)),
        };
        let sp = regs[Cpu::SP].wrapping_sub(saved.len() as u32 * 4);
        for (index, &register) in saved.iter().enumerate() {
            let address = sp.wrapping_add(index as u32 * 4);
            mem.write(MutPtr::from_bits(address), regs[register]);
        }
        regs[Cpu::SP] = sp;
        if waive {
            regs[1] = 0;
        }
        true
    }
}
