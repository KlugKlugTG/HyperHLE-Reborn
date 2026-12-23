/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Linux ARM EABI syscall interface for ports that embed Android libraries.
//! https://github.com/torvalds/linux/blob/master/arch/arm/tools/syscall.tbl
//! https://github.com/aosp-mirror/platform_bionic/blob/main/libc/arch-arm/bionic/syscall.S

use crate::abi::DotDotDot;
use crate::dyld::HostFunction;
use crate::environment::ThreadBlock;
use crate::export_c_func;
use crate::libc::errno::{set_errno, EFAULT, EINTR, EINVAL, ESRCH};
use crate::mem::{ConstPtr, GuestUSize, MutPtr};
use crate::Environment;
use std::cell::Cell;
use std::collections::{hash_map::Entry, HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

// These errno values differ from Darwin's. The other errors used here have
// the same values in both ABIs.
const EAGAIN: i32 = 11;
const ENOSYS: i32 = 38;
const ETIMEDOUT: i32 = 110;

const SYS_FUTEX: i32 = 240;
const SYS_SCHED_GETAFFINITY: i32 = 242;
const FUTEX_WAIT: i32 = 0;
const FUTEX_WAKE: i32 = 1;
const FUTEX_PRIVATE_FLAG: i32 = 128;

#[derive(Default)]
pub(super) struct State {
    waiters: HashMap<u32, VecDeque<Rc<FutexWaiter>>>,
}

#[derive(Debug, PartialEq)]
pub struct FutexWaiter {
    pub(crate) deadline: Option<Instant>,
    result: Cell<Option<Result<(), i32>>>,
}

impl FutexWaiter {
    pub(crate) fn is_ready(&self, now: Instant, interrupted: bool) -> bool {
        if self.result.get().is_none() {
            if self.deadline.is_some_and(|due| due <= now) {
                self.result.set(Some(Err(ETIMEDOUT)));
            } else if interrupted {
                self.result.set(Some(Err(EINTR)));
            }
        }
        self.result.get().is_some()
    }
}

impl State {
    fn remove_waiter(&mut self, addr: u32, waiter: &Rc<FutexWaiter>) {
        if let Entry::Occupied(mut entry) = self.waiters.entry(addr) {
            entry.get_mut().retain(|other| !Rc::ptr_eq(other, waiter));
            if entry.get().is_empty() {
                entry.remove();
            }
        }
    }

    fn wake(&mut self, addr: u32, limit: i32, now: Instant) -> i32 {
        let Entry::Occupied(mut entry) = self.waiters.entry(addr) else {
            return 0;
        };
        // Legacy FUTEX_WAKE checks its count after dequeuing a waiter.
        // https://github.com/torvalds/linux/blob/master/kernel/futex/waitwake.c
        let limit = limit.max(1);
        let mut woken = 0;
        entry.get_mut().retain(|waiter| {
            if waiter.is_ready(now, false) {
                return false;
            }
            if woken == limit {
                return true;
            }
            waiter.result.set(Some(Ok(())));
            woken += 1;
            false
        });
        if entry.get().is_empty() {
            entry.remove();
        }
        woken
    }
}

fn is_mapped(env: &Environment, addr: u32, size: GuestUSize) -> bool {
    addr >= env.mem.null_segment_size().max(1)
        && addr.checked_add(size - 1).is_some()
        && !env.mem.is_range_free(addr, size)
}

// The old Linux ARM futex syscall takes a pair of signed 32-bit fields.
fn futex_timeout(env: &Environment, ptr: ConstPtr<i32>) -> Result<Option<Instant>, i32> {
    if ptr.is_null() {
        return Ok(None);
    }
    if !is_mapped(env, ptr.to_bits(), 8) {
        return Err(EFAULT);
    }
    let seconds = env.mem.read(ptr);
    let nanos = env.mem.read(ptr + 1);
    if seconds < 0 || !(0..1_000_000_000).contains(&nanos) {
        return Err(EINVAL);
    }
    let duration = Duration::new(seconds as u64, nanos as u32);
    env.guest_clock
        .now()
        .checked_add(duration)
        .map(Some)
        .ok_or(EINVAL)
}

fn futex(env: &mut Environment, args: DotDotDot) -> Result<i32, i32> {
    let mut args = args.start();
    let word: ConstPtr<u32> = args.next(env);
    let op: i32 = args.next(env);
    let value: u32 = args.next(env);
    let op = op & !FUTEX_PRIVATE_FLAG;
    if !matches!(op, FUTEX_WAIT | FUTEX_WAKE) {
        return Err(ENOSYS);
    }
    let addr = word.to_bits();
    if !addr.is_multiple_of(4) {
        return Err(EINVAL);
    }
    if !is_mapped(env, addr, 4) {
        return Err(EFAULT);
    }
    if op == FUTEX_WAKE {
        let now = env.guest_clock.now();
        return Ok(env.libc_state.linux_arm.wake(addr, value as i32, now));
    }
    let timeout: ConstPtr<i32> = args.next(env);
    let deadline = futex_timeout(env, timeout)?;
    if env.mem.read(word) != value {
        return Err(EAGAIN);
    }
    let waiter = Rc::new(FutexWaiter {
        deadline,
        result: Cell::new(None),
    });
    // Guest threads only switch at a yield, so the value check and queue
    // insertion are atomic with respect to the other guest threads.
    env.libc_state
        .linux_arm
        .waiters
        .entry(addr)
        .or_default()
        .push_back(waiter.clone());
    env.yield_thread(ThreadBlock::LinuxFutex(waiter.clone()));
    env.libc_state.linux_arm.remove_waiter(addr, &waiter);
    waiter.result.get().unwrap_or(Err(EINTR)).map(|()| 0)
}

fn sched_getaffinity(env: &mut Environment, args: DotDotDot) -> Result<i32, i32> {
    let mut args = args.start();
    let tid: i32 = args.next(env);
    let size: GuestUSize = args.next(env);
    let mask: MutPtr<u32> = args.next(env);
    if size == 0 || !size.is_multiple_of(4) {
        return Err(EINVAL);
    }
    if tid != 0
        && (tid < 0
            || !env
                .threads
                .get((tid - 1) as usize)
                .is_some_and(|t| t.active))
    {
        return Err(ESRCH);
    }
    if !is_mapped(env, mask.to_bits(), 4) {
        return Err(EFAULT);
    }
    // The emulated process sees one logical CPU, as it does via sysctl.
    // The raw Linux syscall returns the number of bytes it copied.
    env.mem.write(mask, 1);
    Ok(4)
}

fn linux_arm_syscall(env: &mut Environment, number: i32, args: DotDotDot) -> i32 {
    let result = match number {
        SYS_FUTEX => futex(env, args),
        SYS_SCHED_GETAFFINITY => sched_getaffinity(env, args),
        _ => Err(ENOSYS),
    };
    result.unwrap_or_else(|errno| {
        set_errno(env, errno);
        -1
    })
}

pub(super) const SYSCALL: (&str, HostFunction) = export_c_func!(linux_arm_syscall(_, _));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn futex_wake_counts_live_waiters_for_one_address() {
        let now = Instant::now();
        let waiter = |deadline| {
            Rc::new(FutexWaiter {
                deadline,
                result: Cell::new(None),
            })
        };
        let expired = waiter(Some(now));
        let first = waiter(None);
        let second = waiter(None);
        let different_word = waiter(None);
        let mut state = State::default();
        state.waiters.insert(
            0x1000,
            [expired.clone(), first.clone(), second.clone()].into(),
        );
        state
            .waiters
            .insert(0x1004, [different_word.clone()].into());

        assert_eq!(state.wake(0x1000, 1, now), 1);
        assert_eq!(expired.result.get(), Some(Err(ETIMEDOUT)));
        assert_eq!(first.result.get(), Some(Ok(())));
        assert_eq!(second.result.get(), None);
        assert_eq!(different_word.result.get(), None);
        assert_eq!(state.wake(0x1000, i32::MAX, now), 1);
        assert!(!state.waiters.contains_key(&0x1000));
        assert_eq!(second.result.get(), Some(Ok(())));
    }
}
