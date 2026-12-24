/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Local Mach port namespace. Receive rights and send user references are
//! tracked per Environment; port sets and send-once rights are not yet supported.

use std::collections::{HashMap, VecDeque};

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::mach::init::MACH_TASK_SELF;
use crate::libc::mach::thread_info::{
    kern_return_t, KERN_INVALID_ARGUMENT, KERN_NO_SPACE, KERN_SUCCESS,
};
use crate::libc::mach::vm_map::MemoryEntry;
use crate::mem::MutPtr;
use crate::Environment;

const KERN_INVALID_NAME: i32 = 15;
pub(super) const KERN_INVALID_RIGHT: i32 = 17;
const KERN_UREFS_OVERFLOW: i32 = 19;

#[derive(Default)]
pub(super) struct Port {
    pub send_refs: u32,
    /// A memory object is a kernel port. Only its send right is local.
    pub memory_entry: Option<Box<MemoryEntry>>,
    pub messages: VecDeque<Vec<u8>>,
}

pub(crate) struct State {
    next_name: u32,
    // pthread_mach_thread_np borrows a live thread's port. The references
    // returned by mach_thread_self and task_threads can be released even
    // after the thread has exited.
    thread_refs: HashMap<u32, u32>,
    pub(super) ports: HashMap<u32, Port>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            // Reserve low names for one-based thread IDs. Thread records
            // outlive their workers, so even short-lived threads add up.
            next_name: 0x4000_0000,
            thread_refs: HashMap::new(),
            ports: HashMap::new(),
        }
    }
}

impl State {
    pub(super) fn copy_thread_port(&mut self, id: usize) -> u32 {
        // Match pthread_mach_thread_np, including the main thread at 1.
        let name = (id + 1) as u32;
        let refs = self.thread_refs.entry(name).or_default();
        *refs = refs.saturating_add(1);
        name
    }

    pub(crate) fn allocate(&mut self) -> Option<u32> {
        let name = self.next_name;
        self.next_name = name.checked_add(4)?;
        self.ports.insert(name, Port::default());
        Some(name)
    }
}

// https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/port.h
const MACH_PORT_TYPE_SEND: u32 = 1 << 16;
const MACH_PORT_TYPE_RECEIVE: u32 = 1 << 17;
const MACH_PORT_TYPE_DEAD_NAME: u32 = 1 << 20;

impl Port {
    fn rights(&self) -> u32 {
        if self.memory_entry.is_some() {
            MACH_PORT_TYPE_SEND
        } else if self.send_refs == 0 {
            MACH_PORT_TYPE_RECEIVE
        } else {
            MACH_PORT_TYPE_RECEIVE | MACH_PORT_TYPE_SEND
        }
    }
}

fn mach_port_type(
    env: &mut Environment,
    task: u32,
    name: u32,
    result: MutPtr<u32>,
) -> kern_return_t {
    if task != MACH_TASK_SELF || result.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let rights = if let Some(port) = env.libc_state.mach_ports.ports.get(&name) {
        port.rights()
    } else if name == MACH_TASK_SELF
        || super::host::is_host_port(name)
        || super::thread_info::live_thread_id(env, name).is_some()
    {
        MACH_PORT_TYPE_SEND
    } else if env.libc_state.mach_ports.thread_refs.contains_key(&name) {
        MACH_PORT_TYPE_DEAD_NAME
    } else {
        return KERN_INVALID_NAME;
    };
    env.mem.write(result, rights);
    KERN_SUCCESS
}

fn mach_port_allocate(
    env: &mut Environment,
    task: u32,
    right: u32,
    name: MutPtr<u32>,
) -> kern_return_t {
    if task != MACH_TASK_SELF || name.is_null() || right != 1 {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(port) = env.libc_state.mach_ports.allocate() else {
        return KERN_NO_SPACE;
    };
    env.mem.write(name, port);
    KERN_SUCCESS
}

fn mach_port_deallocate(env: &mut Environment, task: u32, name: u32) -> kern_return_t {
    // Deallocation releases a send user reference, not the receive right.
    // https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/man/mach_port_deallocate.html
    let right = if env.libc_state.mach_ports.thread_refs.contains_key(&name)
        && super::thread_info::live_thread_id(env, name).is_none()
    {
        4 // MACH_PORT_RIGHT_DEAD_NAME
    } else {
        0 // MACH_PORT_RIGHT_SEND
    };
    mach_port_mod_refs(env, task, name, right, -1)
}

fn mach_port_insert_right(
    env: &mut Environment,
    task: u32,
    name: u32,
    poly: u32,
    disposition: u32,
) -> kern_return_t {
    if task != MACH_TASK_SELF || name != poly {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(port) = env.libc_state.mach_ports.ports.get_mut(&name) else {
        return KERN_INVALID_NAME;
    };
    match disposition {
        20 if port.memory_entry.is_none() => (), // MAKE_SEND
        19 if port.send_refs != 0 => (),         // COPY_SEND
        17 if port.send_refs != 0 => return KERN_SUCCESS, // MOVE_SEND to the same name
        _ => return KERN_INVALID_RIGHT,
    }
    let Some(refs) = port.send_refs.checked_add(1) else {
        return KERN_UREFS_OVERFLOW;
    };
    port.send_refs = refs;
    KERN_SUCCESS
}

fn adjust_refs(refs: &mut u32, delta: i32) -> Result<(), kern_return_t> {
    *refs = refs.checked_add_signed(delta).ok_or(if delta < 0 {
        KERN_INVALID_ARGUMENT
    } else {
        KERN_UREFS_OVERFLOW
    })?;
    Ok(())
}

fn mach_port_mod_refs(
    env: &mut Environment,
    task: u32,
    name: u32,
    right: u32,
    delta: i32,
) -> kern_return_t {
    if task != MACH_TASK_SELF {
        return KERN_INVALID_ARGUMENT;
    }
    let live = super::thread_info::live_thread_id(env, name).is_some();
    if let Some(refs) = env.libc_state.mach_ports.thread_refs.get_mut(&name) {
        if right != (if live { 0 } else { 4 }) {
            return KERN_INVALID_RIGHT;
        }
        if let Err(error) = adjust_refs(refs, delta) {
            return error;
        }
        if *refs == 0 {
            env.libc_state.mach_ports.thread_refs.remove(&name);
        }
        return KERN_SUCCESS;
    }
    let Some(port) = env.libc_state.mach_ports.ports.get_mut(&name) else {
        return KERN_INVALID_NAME;
    };
    match right {
        0 if port.send_refs != 0 => {
            if let Err(error) = adjust_refs(&mut port.send_refs, delta) {
                return error;
            }
            if port.send_refs == 0 && port.memory_entry.is_some() {
                env.libc_state.mach_ports.ports.remove(&name);
            }
        }
        1 if port.memory_entry.is_some() => return KERN_INVALID_RIGHT,
        1 if delta == 0 => (),
        1 if delta == -1 => {
            env.libc_state.mach_ports.ports.remove(&name);
        }
        1 => return KERN_INVALID_ARGUMENT,
        _ => return KERN_INVALID_RIGHT,
    }
    KERN_SUCCESS
}

fn mach_port_destroy(env: &mut Environment, task: u32, name: u32) -> kern_return_t {
    if task != MACH_TASK_SELF {
        return KERN_INVALID_ARGUMENT;
    }
    if env.libc_state.mach_ports.ports.remove(&name).is_none() {
        return KERN_INVALID_NAME;
    }
    KERN_SUCCESS
}

/// `kern_return_t mach_port_move_member(ipc_space_t task,
///     mach_port_name_t member, mach_port_name_t after)` — moves a port into
/// a port set. HyperHLE has no port-set membership, but accepting the move
/// keeps code that assembles a set with a single port working.
/// <https://web.mit.edu/darwin/src/modules/xnu/osfmk/man/mach_port_move_member.html>
fn mach_port_move_member(
    env: &mut Environment,
    task: u32,
    member: u32,
    after: u32,
) -> kern_return_t {
    if task != MACH_TASK_SELF {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(port) = env.libc_state.mach_ports.ports.get(&member) else {
        return KERN_INVALID_NAME;
    };
    if port.memory_entry.is_some() {
        return KERN_INVALID_RIGHT;
    }
    if after != 0 && !env.libc_state.mach_ports.ports.contains_key(&after) {
        return KERN_INVALID_NAME;
    }
    KERN_SUCCESS
}

/// `kern_return_t mach_port_request_notification(ipc_space_t task,
///     mach_port_name_t name, mach_msg_id_t msgid, mach_port_mscount_t zero,
///     mach_port_t notify, mach_msg_type_name_t notifyPoly,
///     mach_port_mscount_t *mscount)` — HyperHLE does not deliver Mach
///     messages, so record no notification and report a zero message count.
fn mach_port_request_notification(
    env: &mut Environment,
    task: u32,
    name: u32,
    _msgid: i32,
    _zero: u32,
    _notify: u32,
    _notify_poly: u32,
    mscount: MutPtr<u32>,
) -> kern_return_t {
    if task != MACH_TASK_SELF {
        return KERN_INVALID_ARGUMENT;
    }
    if !env.libc_state.mach_ports.ports.contains_key(&name) {
        return KERN_INVALID_NAME;
    }
    if !mscount.is_null() {
        env.mem.write(mscount, 0);
    }
    KERN_SUCCESS
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(mach_port_type(_, _, _)),
    export_c_func!(mach_port_allocate(_, _, _)),
    export_c_func!(mach_port_deallocate(_, _)),
    export_c_func!(mach_port_insert_right(_, _, _, _)),
    export_c_func!(mach_port_mod_refs(_, _, _, _)),
    export_c_func!(mach_port_destroy(_, _)),
    export_c_func!(mach_port_move_member(_, _, _)),
    export_c_func!(mach_port_request_notification(_, _, _, _, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_thread_port_copies_have_independent_references() {
        let mut state = State::default();
        let port = state.copy_thread_port(255);
        assert_eq!(port, 0x100);
        assert_ne!(state.allocate(), Some(port));
        assert_eq!(state.copy_thread_port(255), port);
        assert_eq!(state.thread_refs[&port], 2);
    }

    #[test]
    fn port_type_includes_send_right_only_while_referenced() {
        let mut port = Port::default();
        assert_eq!(port.rights(), 0x20000);
        port.send_refs = 2;
        assert_eq!(port.rights(), 0x30000);
        port.send_refs = 0;
        assert_eq!(port.rights(), 0x20000);
    }

    #[test]
    fn namespace_is_environment_local_and_names_are_not_reused() {
        let mut first = State::default();
        let mut second = State::default();
        assert_eq!(first.allocate(), Some(0x4000_0000));
        assert_eq!(second.allocate(), Some(0x4000_0000));
        first.ports.remove(&0x4000_0000);
        assert_eq!(first.allocate(), Some(0x4000_0004));
        assert!(second.ports.contains_key(&0x4000_0000));
    }
}
