/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Trophies of Gameloft LIVE, whose servers are gone.
//!
//! The library is C++ code inside of each game. It isn't documented, but games
//! that weren't stripped still have the names of its functions, and all of them
//! report a trophy with a `NotifyTrophy(int)`: `CGLLive::NotifyTrophy(int)` in
//! Castle Frenzy, Real Soccer 2010 and Earthworm Jim, and
//! `GLLiveStateGLLIVE::NotifyTrophy(int)` in UNO and Six-Guns. In the older
//! ones it is a static function, so the number is the first argument; in the
//! newer ones it follows `this`. Both ignore numbers above 0x400.
//!
//! The functions still run after the trophy has been written down here, since
//! they keep the list that the game itself shows.
//!
//! The points came from the server, and so did the titles, although some games
//! also have them for a list of their own. The metadata database can have them.

use super::store::{Definition, Provider, Source};
use crate::abi::{CallFromGuest, GuestFunction};
use crate::cpu::Cpu;
use crate::dyld::Dyld;
use crate::mach_o::MachO;
use crate::mem::{Mem, MutPtr};
use crate::Environment;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HIGHEST_TROPHY: u32 = 0x400;

/// The registers saved by the instruction that was at each hooked address.
static HOOKS: Mutex<Option<HashMap<u32, u16>>> = Mutex::new(None);
/// When each trophy was reported last.
static REPORTED: Mutex<Option<HashMap<u32, Instant>>> = Mutex::new(None);

/// Whether this is a `NotifyTrophy(int)` of the library, or the one that games
/// have to call it. That one does nothing until the player has opened the
/// library's screen, so it isn't enough to listen to the library.
fn is_notify_trophy(symbol: &str) -> bool {
    let symbol = symbol.trim_start_matches('_');
    symbol == "Z12NotifyTrophyi"
        || is_of_library(symbol) && symbol.to_ascii_lowercase().ends_with("notifytrophyei")
}

fn is_of_library(symbol: &str) -> bool {
    symbol.trim_start_matches('_').starts_with("ZN")
        && symbol.to_ascii_lowercase().contains("gllive")
}

/// Registers in `push {...}`, if that is what a function starts with.
fn pushed_registers(instruction: u32, is_thumb: bool) -> Option<u16> {
    let registers = if is_thumb {
        let instruction = instruction as u16;
        if instruction & 0xfe00 != 0xb400 {
            return None;
        }
        (instruction & 0xff) | ((instruction & 0x100) << 6)
    } else {
        if instruction & 0xffff_0000 != 0xe92d_0000 {
            return None;
        }
        instruction as u16
    };
    // Pushing the stack pointer or the program counter needs more care, and
    // compilers don't do it.
    (registers != 0 && registers & 0xa000 == 0).then_some(registers)
}

/// Does what the replaced `push` would have done.
fn push(cpu: &mut Cpu, mem: &mut Mem, registers: u16) {
    let mut values = Vec::new();
    for register in 0..16 {
        if registers & (1 << register) != 0 {
            values.push(cpu.regs()[register]);
        }
    }
    let sp = cpu.regs()[Cpu::SP].wrapping_sub(4 * values.len() as u32);
    for (index, &value) in values.iter().enumerate() {
        mem.write(MutPtr::from_bits(sp + 4 * index as u32), value);
    }
    cpu.regs_mut()[Cpu::SP] = sp;
}

/// Which trophy a `NotifyTrophy(int)` that may be a method is about.
fn trophy_number(first: u32, second: u32) -> Option<u32> {
    // No object can be at such a low address.
    let number = if first < 0x1000 { first } else { second };
    (number <= HIGHEST_TROPHY).then_some(number)
}

/// Some games report everything that the player has, again and again: Castle
/// Frenzy does in `Application::UpdateGLLive()`.
const PAUSE: Duration = Duration::from_secs(5);

/// Whether this trophy has to be reported, or just was.
fn is_due(reported: &mut HashMap<u32, Instant>, number: u32, now: Instant) -> bool {
    match reported.get(&number) {
        Some(&last) if now.saturating_duration_since(last) < PAUSE => false,
        _ => {
            reported.insert(number, now);
            true
        }
    }
}

struct Hook;

impl CallFromGuest for Hook {
    fn call_from_guest(&self, env: &mut Environment) {
        let after = env.cpu.regs()[Cpu::PC];
        let is_thumb = env.cpu.cpsr() & Cpu::CPSR_THUMB != 0;
        let entry = after - if is_thumb { 2 } else { 4 };
        let registers = HOOKS
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|hooks| hooks.get(&entry).copied())
            .expect("Only hooked functions have this SVC");

        let regs = env.cpu.regs();
        if let Some(number) = trophy_number(regs[0], regs[1]) {
            let is_due = is_due(
                REPORTED.lock().unwrap().get_or_insert_with(HashMap::new),
                number,
                Instant::now(),
            );
            if is_due {
                let id = number.to_string();
                let definition = Definition::new(&id, &format!("Trophy {id}"), Source::Reported);
                super::report_progress(Provider::GameloftLive, &id, 100.0, Some(&definition));
            }
        }

        push(&mut env.cpu, &mut env.mem, registers);
        env.cpu
            .branch(GuestFunction::from_addr_and_thumb_flag(after, is_thumb));
        env.note_guest_control_flow_redirect();
    }
}

/// Hooks the functions of the games that have them. Has to be called before
/// other host functions are linked, as a Thumb `svc` only has 8 bits for the
/// number, and before the CPU has run anything.
pub fn install(dyld: &mut Dyld, bins: &[MachO], mem: &mut Mem) {
    let mut hooks = HashMap::new();
    let mut svc = None;
    let symbols = bins
        .iter()
        .filter(|bin| bin.exported_symbols.keys().any(|name| is_of_library(name)))
        .flat_map(|bin| &bin.exported_symbols);
    for (name, &address) in symbols {
        if !is_notify_trophy(name) {
            continue;
        }
        let function = GuestFunction::from_addr_with_thumb_bit(address);
        let (entry, is_thumb) = (function.addr_without_thumb_bit(), function.is_thumb());
        if hooks.contains_key(&entry) {
            continue;
        }
        let instruction = if is_thumb {
            mem.read(MutPtr::<u16>::from_bits(entry)).into()
        } else {
            mem.read(MutPtr::<u32>::from_bits(entry))
        };
        let Some(registers) = pushed_registers(instruction, is_thumb) else {
            log!("Achievements: can't listen to {name}, it starts with {instruction:#x}.");
            continue;
        };
        let svc = *svc.get_or_insert_with(|| {
            dyld.register_host_function("Gameloft LIVE NotifyTrophy", &Hook)
        });
        if is_thumb {
            let Ok(svc) = u8::try_from(svc) else {
                log!("Achievements: can't listen to {name}, no SVC is left.");
                continue;
            };
            mem.write(MutPtr::from_bits(entry), 0xdf00 | u16::from(svc));
        } else {
            mem.write(MutPtr::from_bits(entry), 0xef00_0000 | svc);
        }
        log_dbg!("Achievements: listening to {name}.");
        hooks.insert(entry, registers);
    }
    if !hooks.is_empty() {
        log!("Achievements: listening to the trophies of Gameloft LIVE.");
    }
    *REPORTED.lock().unwrap() = None;
    *HOOKS.lock().unwrap() = Some(hooks);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_functions_of_the_library() {
        for name in [
            "__ZN7CGLLive12NotifyTrophyEi",
            "_ZN17GLLiveStateGLLIVE12NotifyTrophyEi",
            "_ZN17GLLiveGLSocialLib12notifyTrophyEi",
            "_Z12NotifyTrophyi",
        ] {
            assert!(is_notify_trophy(name), "{name}");
        }
        for name in [
            "_ZN7CGLLive17BindTrophyAccountEi",
            "_ZN4Game12NotifyTrophyEi",
        ] {
            assert!(!is_notify_trophy(name), "{name}");
        }
    }

    #[test]
    fn finds_the_number_with_and_without_an_object() {
        assert_eq!(trophy_number(7, 0x2000_0000), Some(7));
        assert_eq!(trophy_number(0x2000_0000, 7), Some(7));
        assert_eq!(trophy_number(0x2000_0000, u32::MAX), None);
        assert_eq!(trophy_number(0x401, 7), None);
    }

    #[test]
    fn repeated_reports_have_a_pause() {
        let mut reported = HashMap::new();
        let now = Instant::now();
        assert!(is_due(&mut reported, 3, now));
        assert!(!is_due(&mut reported, 3, now + PAUSE / 2));
        assert!(is_due(&mut reported, 4, now + PAUSE / 2));
        assert!(is_due(&mut reported, 3, now + PAUSE));
    }

    #[test]
    fn understands_the_first_instruction() {
        // push {r4, r5, r6, r7, lr}
        assert_eq!(pushed_registers(0xe92d_40f0, false), Some(0x40f0));
        assert_eq!(pushed_registers(0xb5f0, true), Some(0x40f0));
        // push {r7}
        assert_eq!(pushed_registers(0xb480, true), Some(0x80));
        // mov r0, r1; bx lr; push {pc}
        assert_eq!(pushed_registers(0xe1a0_0001, false), None);
        assert_eq!(pushed_registers(0x4770, true), None);
        assert_eq!(pushed_registers(0xe92d_8000, false), None);
    }

    #[test]
    fn pushes_like_the_replaced_instruction() {
        let mut mem = Mem::new();
        let mut cpu = Cpu::new(None);
        let stack: MutPtr<u32> = mem.alloc(64).cast();
        let top = stack.to_bits() + 64;
        for (index, register) in cpu.regs_mut().iter_mut().take(15).enumerate() {
            *register = 100 + index as u32;
        }
        cpu.regs_mut()[Cpu::SP] = top;
        push(&mut cpu, &mut mem, 0x40f0);
        assert_eq!(cpu.regs()[Cpu::SP], top - 20);
        let saved: Vec<u32> = (0..5)
            .map(|index| mem.read(MutPtr::<u32>::from_bits(top - 20 + 4 * index)))
            .collect();
        assert_eq!(saved, [104, 105, 106, 107, 114]);
    }
}
