/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Mach thread state for ARM.

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::mach::core_types::integer_t;
use crate::libc::mach::port::mach_port_t;
use crate::libc::mach::thread_info::{
    kern_return_t, live_thread_id, mach_msg_type_number_t, thread_state_flavor_t, thread_state_t,
    KERN_INVALID_ARGUMENT, KERN_SUCCESS,
};
use crate::libc::mach::vm_map::guest_range_is_valid;
use crate::mem::{guest_size_of, MutPtr, SafeRead};
use crate::Environment;

type thread_act_t = mach_port_t;

const ARM_THREAD_STATE: thread_state_flavor_t = 1;
const MACHINE_THREAD_STATE: thread_state_flavor_t = ARM_THREAD_STATE;

#[repr(C, packed)]
struct arm_thread_state {
    r: [u32; 13], // r0-r12
    sp: u32,      // r13
    lr: u32,      // r14
    pc: u32,      // r15
    cpsr: u32,
}
unsafe impl SafeRead for arm_thread_state {}

fn thread_get_state(
    env: &mut Environment,
    target_thread: thread_act_t,
    flavor: thread_state_flavor_t,
    old_state: thread_state_t,
    old_state_count: MutPtr<mach_msg_type_number_t>,
) -> kern_return_t {
    // Mono's GC and signal handling rely on actually reading the suspended
    // thread's CPU registers (especially SP) so that the GC can scan its
    // stack. A stub that returns success without writing the buffer leaves
    // the caller with zeroed registers and causes it to scan starting from
    // address 0 (NULL-PAGE READ), hanging Unity games during startup.
    let Some(thread_id) = live_thread_id(env, target_thread) else {
        return KERN_INVALID_ARGUMENT;
    };
    let size = guest_size_of::<arm_thread_state>();
    let out_size_expected = size / guest_size_of::<integer_t>();
    if flavor != MACHINE_THREAD_STATE
        || !guest_range_is_valid(&env.mem, old_state.to_bits(), size)
        || !guest_range_is_valid(&env.mem, old_state_count.to_bits(), guest_size_of::<integer_t>())
        || env.mem.read(old_state_count) < out_size_expected
    {
        return KERN_INVALID_ARGUMENT;
    }

    let (regs, cpsr) = if thread_id == env.current_thread {
        (*env.cpu.regs(), env.cpu.cpsr())
    } else {
        // Our scheduler saves every non-current thread's registers. An
        // explicit thread_suspend is not needed to take a snapshot.
        let Some(ctx) = env.threads[thread_id].guest_context.as_ref() else {
            return KERN_INVALID_ARGUMENT;
        };
        (ctx.regs, ctx.cpsr)
    };

    let state = arm_thread_state {
        r: regs[..13].try_into().unwrap(),
        sp: regs[crate::cpu::Cpu::SP],
        lr: regs[crate::cpu::Cpu::LR],
        pc: regs[crate::cpu::Cpu::PC],
        cpsr,
    };
    env.mem.write(old_state.cast(), state);
    env.mem.write(old_state_count, out_size_expected);

    KERN_SUCCESS
}

pub const FUNCTIONS: FunctionExports = &[
    // task_threads and task_set_exception_ports are exported from
    // mach::arm::task; not duplicated here.
    // thread_suspend and thread_resume are exported from mach::thread_info
    // (which has a more robust implementation that bounds-checks the port
    // number); not duplicated here to avoid a duplicate-symbol export.
    export_c_func!(thread_get_state(_, _, _, _)),
];
