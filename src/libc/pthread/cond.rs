/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Conditional variables.

use super::mutex::pthread_mutex_t;
use crate::dyld::FunctionExports;
use crate::libc::errno::{EBUSY, EINVAL, ETIMEDOUT};
use crate::libc::pthread::mutex::pthread_mutex_unlock;
use crate::mem::{ConstPtr, MutPtr, Ptr, SafeRead};
use crate::{export_c_func, Environment};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, SystemTime};

use crate::environment::{MutexId, ThreadBlock, ThreadId};
use crate::libc::time::timespec;

#[repr(C, packed)]
pub struct pthread_condattr_t {
    _pad: [u8; 4], // Apple's pthread_condattr_t = 4 bytes
}
unsafe impl SafeRead for pthread_condattr_t {}

/// Arbitrarily-chosen magic number for `pthread_cond_t` (not Apple's).
const MAGIC_COND: u32 = u32::from_be_bytes(*b"COND");
/// Magic number used by `PTHREAD_COND_INITIALIZER`. This is part of the ABI!
const MAGIC_COND_STATIC: u32 = 0x3CB0B1BB;

/// Apple's implementation is a 4-byte magic number followed by an 24-byte
/// opaque region. We only have to match the size theirs has.
#[repr(C, packed)]
pub struct pthread_cond_t {
    /// Magic number (must be [MAGIC_COND])
    magic: u32,
    _unused: [u32; 6],
}
unsafe impl SafeRead for pthread_cond_t {}

#[derive(Default)]
pub struct State {
    pub condition_variables: HashMap<MutPtr<pthread_cond_t>, CondHostObject>,
}
impl State {
    fn get(env: &Environment) -> &Self {
        &env.libc_state.pthread.cond
    }
    fn get_mut(env: &mut Environment) -> &mut Self {
        &mut env.libc_state.pthread.cond
    }
}

pub struct CondHostObject {
    pub(crate) waiting: VecDeque<ThreadId>,
    pub(crate) waking: VecDeque<ThreadId>,
    pub(crate) curr_mutex: Option<MutexId>,
    pub(crate) timed_out: HashSet<ThreadId>,
}

impl CondHostObject {
    fn is_in_use(&self) -> bool {
        !self.waiting.is_empty() || !self.waking.is_empty()
    }
}

pub fn pthread_cond_init(
    env: &mut Environment,
    cond: MutPtr<pthread_cond_t>,
    attr: ConstPtr<pthread_condattr_t>,
) -> i32 {
    // Игнорируем атрибуты, используем дефолтные значения
    // MCPE передаёт ненулевой attr, но нам он не нужен
    let _ = attr;

    let opaque = pthread_cond_t {
        magic: MAGIC_COND,
        _unused: [0; 6],
    };
    env.mem.write(cond, opaque);

    // ЧЕСТНЫЙ ФИКС: Убираем жесткий
    // assert!(!State::get(env).condition_variables.contains_key(&cond));
    // Если игра (например, Minecraft PE) переиспользует память без вызова
    // pthread_cond_destroy,
    // мы не крашим эмулятор, а просто логируем предупреждение и штатно заменяем
    // объект,
    // как это сделала бы настоящая iOS.
    if State::get(env).condition_variables.contains_key(&cond) {
        log_dbg!(
            "Warning: pthread_cond_init called on already initialized condition variable {:?}",
            cond
        );
    }

    State::get_mut(env).condition_variables.insert(
        cond,
        CondHostObject {
            waiting: VecDeque::new(),
            waking: VecDeque::new(),
            curr_mutex: None,
            timed_out: Default::default(),
        },
    );
    0 // success
}

fn check_or_register_cond(env: &mut Environment, cond: MutPtr<pthread_cond_t>) -> Result<(), i32> {
    let magic: u32 = env.mem.read(cond.cast());
    // This is a statically-initialized cond, we need to register it, and
    // change the magic number in the process.
    if magic == MAGIC_COND_STATIC {
        log_dbg!(
            "Detected statically-initialized cond at {:?}, registering.",
            cond
        );
        pthread_cond_init(env, cond, Ptr::null());
        Ok(())
    } else if magic == MAGIC_COND && State::get(env).condition_variables.contains_key(&cond) {
        Ok(())
    } else {
        // Never initialized, or already destroyed.
        Err(EINVAL)
    }
}

/// Debug: log distinct (thread, op, cond, lr) tuples.
fn cond_trace(env: &Environment, op: &str, cond: MutPtr<pthread_cond_t>) {
    if !crate::env_flag_cached!("TOUCHHLE_TRACE_COND") {
        return;
    }
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashSet<(usize, String, u32, u32)>>> = Mutex::new(None);
    let lr = env.cpu.regs()[14];
    let key = (env.current_thread, op.to_string(), cond.to_bits(), lr);
    let mut g = SEEN.lock().unwrap();
    if g.get_or_insert_with(HashSet::new).insert(key) {
        log!("CONDTRACE thread={} {} cond={:?} lr={:#x}", env.current_thread, op, cond, lr);
    }
}

pub fn pthread_cond_timedwait(
    env: &mut Environment,
    cond: MutPtr<pthread_cond_t>,
    mutex: MutPtr<pthread_mutex_t>,
    abs_time: ConstPtr<timespec>,
) -> i32 {
    let time = env.mem.read(abs_time);
    // Per POSIX, tv_sec and tv_nsec are signed but negative values are invalid.
    // Real iOS clamps them to 0 rather than crashing. Some games (e.g. Unity
    // engine with uninitialized timespec) pass garbage values here.
    let secs: u64 = time.tv_sec.max(0) as u64;
    let nanos: u64 = time.tv_nsec.max(0) as u64;
    let deadline = Duration::from_secs(secs) + Duration::from_nanos(nanos);

    wait_until(env, cond, mutex, Some(deadline))
}

/// Shared implementation of the condition variable waits. `deadline` is the
/// guest wall clock time (since the Unix epoch) to give up at, if any.
fn wait_until(
    env: &mut Environment,
    cond: MutPtr<pthread_cond_t>,
    mutex: MutPtr<pthread_mutex_t>,
    deadline: Option<Duration>,
) -> i32 {
    if let Err(e) = check_or_register_cond(env, cond) {
        return e;
    }

    // The threads that wait for a condition variable must all use the same
    // mutex. Apple's libpthread returns EINVAL if they don't.
    // <https://github.com/apple-oss-distributions/libpthread/blob/libpthread-301.50.1/src/pthread_cond.c>
    let mutex_id = env.mem.read(mutex).mutex_id;
    let host_object = &State::get(env).condition_variables[&cond];
    if host_object.curr_mutex != Some(mutex_id) && host_object.is_in_use() {
        return EINVAL;
    }

    let res = pthread_mutex_unlock(env, mutex);
    // ЧЕСТНЫЙ ФИКС: Если мьютекс не был заблокирован этим потоком (возвращен
    // EPERM = 1),
    // мы не паникуем, а возвращаем ошибку обратно в игру, как делает реальная
    // ОС.
    if res != 0 {
        log_dbg!("Warning: pthread_cond_(timed)wait called with unlocked/invalid mutex, returning error {}", res);
        return res;
    }

    log_dbg!(
        "Thread {} is blocking on condition variable {:?} with deadline {:?}",
        env.current_thread,
        cond,
        deadline
    );

    let current_thread = env.current_thread;
    let host_object = State::get_mut(env)
        .condition_variables
        .get_mut(&cond)
        .unwrap();

    host_object.curr_mutex = Some(mutex_id);
    host_object.waiting.push_back(current_thread);

    env.yield_thread(ThreadBlock::Condition(cond, deadline));

    // Another thread may have destroyed it already.
    let host_object = State::get_mut(env).condition_variables.get_mut(&cond);
    if host_object.is_some_and(|cond| cond.timed_out.remove(&current_thread)) {
        ETIMEDOUT
    } else {
        0 // success
    }
}

pub fn pthread_cond_wait(
    env: &mut Environment,
    cond: MutPtr<pthread_cond_t>,
    mutex: MutPtr<pthread_mutex_t>,
) -> i32 {
    cond_trace(env, "wait", cond);
    wait_until(env, cond, mutex, None)
}

pub fn pthread_cond_signal(env: &mut Environment, cond: MutPtr<pthread_cond_t>) -> i32 {
    if let Err(e) = check_or_register_cond(env, cond) {
        return e;
    }
    cond_trace(env, "signal", cond);
    let host_object = State::get_mut(env)
        .condition_variables
        .get_mut(&cond)
        .unwrap();

    if let Some(tid) = host_object.waiting.pop_front() {
        host_object.waking.push_back(tid);
        log_dbg!(
            "Thread {} unblocks one thread ({}) waiting on condition variable {:?}",
            env.current_thread,
            tid,
            cond
        );
    } else {
        log_dbg!(
            "Thread {} signals condition variable {:?}, no waiters",
            env.current_thread,
            cond
        );
    }
    0 // success
}

pub fn pthread_cond_broadcast(env: &mut Environment, cond: MutPtr<pthread_cond_t>) -> i32 {
    if let Err(e) = check_or_register_cond(env, cond) {
        return e;
    }
    cond_trace(env, "broadcast", cond);
    log_dbg!(
        "Thread {} unblocks all threads waiting on condition variable {:?}",
        env.current_thread,
        cond
    );
    let host_object = State::get_mut(env)
        .condition_variables
        .get_mut(&cond)
        .unwrap();
    host_object.waking.extend(host_object.waiting.drain(..));
    0 // success
}

pub fn pthread_cond_destroy(env: &mut Environment, cond: MutPtr<pthread_cond_t>) -> i32 {
    if let Err(e) = check_or_register_cond(env, cond) {
        return e;
    }
    let conds = &mut State::get_mut(env).condition_variables;
    if !conds[&cond].waiting.is_empty() {
        // <https://github.com/apple-oss-distributions/libpthread/blob/libpthread-301.50.1/src/pthread_cond.c>
        log!("Warning: pthread_cond_destroy({cond:?}) with waiting threads, returning EBUSY");
        return EBUSY;
    }
    // It may be destroyed as soon as all threads have been signalled, but
    // those that are still waking up need the object.
    if !conds[&cond].is_in_use() {
        conds.remove(&cond);
    }
    0 // success
}

/// Apple extension: like [pthread_cond_timedwait], but the timeout is relative
/// to now. A null timeout waits indefinitely.
///
/// The timeout must keep its sub-second part. Engines park their worker
/// threads here for a few milliseconds at a time, and a deadline rounded down
/// to a whole second is already over: every worker then spins through the
/// scheduler and takes the time of the thread that renders.
/// <https://github.com/apple-oss-distributions/libpthread/blob/libpthread-301.50.1/src/pthread_cond.c>
pub fn pthread_cond_timedwait_relative_np(
    env: &mut Environment,
    cond: MutPtr<pthread_cond_t>,
    mutex: MutPtr<pthread_mutex_t>,
    reltime: ConstPtr<timespec>,
) -> i32 {
    if reltime.is_null() {
        return wait_until(env, cond, mutex, None);
    }
    let timespec { tv_sec, tv_nsec } = env.mem.read(reltime);
    if tv_nsec >= 1_000_000_000 {
        return EINVAL;
    }
    let timeout = Duration::new(tv_sec.max(0) as u64, tv_nsec.max(0) as u32);
    let now = env
        .guest_clock
        .system_time()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    wait_until(env, cond, mutex, Some(now.saturating_add(timeout)))
}

/// pthread_condattr_init — initialise a cond attr object (always default).
pub fn pthread_condattr_init(env: &mut Environment, attr: MutPtr<pthread_condattr_t>) -> i32 {
    if !attr.is_null() {
        env.mem.write(attr, pthread_condattr_t { _pad: [0; 4] });
    }
    0
}

/// pthread_condattr_destroy — destroy a cond attr object (no-op).
pub fn pthread_condattr_destroy(_env: &mut Environment, _attr: MutPtr<pthread_condattr_t>) -> i32 {
    0
}

/// pthread_condattr_setpshared — set process-shared attribute (stub).
pub fn pthread_condattr_setpshared(
    _env: &mut Environment,
    _attr: MutPtr<pthread_condattr_t>,
    _pshared: i32,
) -> i32 {
    0
}

/// pthread_condattr_getpshared — get process-shared attribute (always private).
pub fn pthread_condattr_getpshared(
    env: &mut Environment,
    _attr: ConstPtr<pthread_condattr_t>,
    pshared: MutPtr<i32>,
) -> i32 {
    if !pshared.is_null() {
        env.mem.write(pshared, 0); // PTHREAD_PROCESS_PRIVATE
    }
    0
}

/// pthread_condattr_setclock — set clock attribute (stub, always
//CLOCK_REALTIME).
pub fn pthread_condattr_setclock(
    _env: &mut Environment,
    _attr: MutPtr<pthread_condattr_t>,
    _clock_id: i32,
) -> i32 {
    0
}

/// pthread_condattr_getclock — get clock attribute (always CLOCK_REALTIME = 0).
pub fn pthread_condattr_getclock(
    env: &mut Environment,
    _attr: ConstPtr<pthread_condattr_t>,
    clock_id: MutPtr<i32>,
) -> i32 {
    if !clock_id.is_null() {
        env.mem.write(clock_id, 0); // CLOCK_REALTIME
    }
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(pthread_cond_init(_, _)),
    export_c_func!(pthread_cond_wait(_, _)),
    export_c_func!(pthread_cond_timedwait(_, _, _)),
    export_c_func!(pthread_cond_timedwait_relative_np(_, _, _)),
    export_c_func!(pthread_cond_signal(_)),
    export_c_func!(pthread_cond_broadcast(_)),
    export_c_func!(pthread_cond_destroy(_)),
    export_c_func!(pthread_condattr_init(_)),
    export_c_func!(pthread_condattr_destroy(_)),
    export_c_func!(pthread_condattr_setpshared(_, _)),
    export_c_func!(pthread_condattr_getpshared(_, _)),
    export_c_func!(pthread_condattr_setclock(_, _)),
    export_c_func!(pthread_condattr_getclock(_, _)),
];
