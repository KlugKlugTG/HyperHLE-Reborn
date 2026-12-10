/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Experimental AArch64 (arm64) guest support.
//!
//! iPhone OS 7 was the first release to ship arm64 devices (iPhone 5s), and
//! from iOS 11 onwards arm64 is the only architecture App Store apps ship.
//! The rest of HyperHLE emulates ARMv6/ARMv7 (A32) apps, which is what iOS 2-9
//! games are built for; this module is the beginning of a second guest
//! architecture, and nothing here is enabled unless the `aarch64` Cargo
//! feature is turned on.
//!
//! # Design
//!
//! An AArch64 guest differs from an A32 one in ways that matter here:
//!
//! * Registers and pointers are 64-bit, and the AAPCS64 calling convention
//!   passes arguments in x0-x7/v0-v7 rather than on the stack.
//! * The address space is 64-bit. HyperHLE's [crate::mem::Mem] is a 32-bit
//!   address space, so arm64 guests are currently loaded into a 32-bit window
//!   (see [memory]). Anything that needs to understand guest pointers has to
//!   go through that adapter, which is the single place where the limitation
//!   is visible; widening [crate::mem::Mem] to 64 bits later is a change to
//!   that adapter plus the pointer types, not to this module's structure.
//! * There is no Thumb bit, no CPSR, and no VFP "extended registers": the
//!   register file is 31 GPRs, SP, PC, PSTATE and 32 128-bit vector registers.
//! * System calls are made with `svc #0x80` (Unix), `svc #0x81` (platform)
//!   and `svc #0x82` (BSD thread) instead of the A32 `swi #0x80`, and their
//!   arguments are passed like any other AAPCS64 call.
//!
//! # Layers
//!
//! The runtime is inert unless it is enabled for the target: by default it
//! builds on 64-bit Android, and anywhere else behind the `aarch64` feature.
//!
//! * [cpu] - the safe Rust wrapper around dynarmic's A64 front-end, including
//!   the memory callbacks that give dynarmic access to [crate::mem::Mem].
//! * [abi] - AAPCS64 argument/return marshalling for calling guest code from
//!   the emulator and host code from the guest.
//! * [load] - loading arm64 Mach-O executables (thin and fat), including
//!   `LC_MAIN` entry points, rebasing and symbol tables.
//! * [thread] - guest thread state, context switching and stack setup.
//! * [syscall] - the Darwin AArch64 system-call surface.

pub mod abi;
pub mod boot;
pub mod cpu;
pub mod cxx;
pub mod dyld;
pub mod files;
pub mod format;
pub mod foundation;
pub mod frameworks;
pub mod host;
pub mod libc;
pub mod load;
pub mod memory;
pub mod net;
pub mod objc;
pub mod pthread;
pub mod syscall;
pub mod thread;
