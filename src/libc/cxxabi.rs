/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `cxxabi.h` and the SjLj exception unwinder.
//!
//! Resources:
//! - [Itanium C++ ABI specification](https://itanium-cxx-abi.github.io/cxx-abi/abi.html)
//! - [SjLj-style exception unwinding overview](https://gcc.gnu.org/wiki/SjLjEH)

use crate::abi::{CallFromHost, GuestFunction, FRAME_POINTER};
use crate::cpu::Cpu;
use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{ConstPtr, ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::sync::Mutex;

// === atexit / finalize ===

#[derive(Default)]
pub struct State {
    atexit_handlers: Vec<ExitHandler>,
}

struct ExitHandler {
    function: GuestFunction,
    argument: Option<MutVoidPtr>,
    dso: MutVoidPtr,
}

pub(super) fn register_atexit(env: &mut Environment, function: GuestFunction) {
    env.libc_state.cxxabi.atexit_handlers.push(ExitHandler {
        function,
        argument: None,
        dso: MutVoidPtr::null(),
    });
}

fn __cxa_atexit(env: &mut Environment, function: GuestFunction, arg: MutVoidPtr, dso: MutVoidPtr) -> i32 {
    env.libc_state.cxxabi.atexit_handlers.push(ExitHandler {
        function,
        argument: Some(arg),
        dso,
    });
    0
}

pub(super) fn __cxa_finalize(env: &mut Environment, dso: MutVoidPtr) {
    // Remove each entry before calling guest code. A callback can register
    // another callback or recursively finalize the same DSO.
    while let Some(index) = env
        .libc_state
        .cxxabi
        .atexit_handlers
        .iter()
        .rposition(|handler| dso.is_null() || handler.dso == dso)
    {
        let handler = env.libc_state.cxxabi.atexit_handlers.remove(index);
        if let Some(argument) = handler.argument {
            let _: () = handler.function.call_from_host(env, (argument,));
        } else {
            let _: () = handler.function.call_from_host(env, ());
        }
        if env.is_guest_termination_requested() {
            return;
        }
    }
}

// === C++ Itanium ABI: guard variables for static initialisation ===
//
// `__cxa_guard_acquire(guard*)` returns 1 if the guarded static still
// needs to be initialised, 0 if it's already initialised. After a
// successful initialisation the caller invokes `__cxa_guard_release`.
//
// On 32-bit ARM the guard is a 64-bit object whose first byte is the
// "initialised" flag. touchHLE is single-threaded for static init so
// we don't need locking. We pre-mark it 1 so a re-entrant call sees
// "already done".

fn __cxa_guard_acquire(env: &mut Environment, guard: MutPtr<u8>) -> i32 {
    let initialized = env.mem.read(guard);
    if initialized != 0 {
        0
    } else {
        env.mem.write(guard, 1);
        1
    }
}

fn __cxa_guard_release(env: &mut Environment, guard: MutPtr<u8>) {
    env.mem.write(guard, 1);
}

fn __cxa_guard_abort(env: &mut Environment, guard: MutPtr<u8>) {
    env.mem.write(guard, 0);
}

// === Best-effort frame-pointer recovery ===
//
// touchHLE has no real C++ unwinder. Implementing one means parsing
// .gcc_except_table LSDAs, walking the SjLj jmpbuf chain and dispatching
// to the right `catch` clause. That's a multi-week project.
//
// A number of guest termination paths can still be made survivable by
// pretending that the current function returned an error. We find its saved
// return address through the ARM frame-pointer chain, restore the caller's
// SP/FP/LR, clear R0 and branch to that address. This deliberately skips
// destructors and may leave local state inconsistent, but is preferable to
// letting an expected guest-side failure terminate the host emulator.
//
// This helper is shared with `stdlib`'s `abort`/`exit` handling. Keep it
// conservative: every frame record must be in the current thread's recorded
// stack, the chain must move toward older frames, the continuation must be in
// the main executable, and we must not cross a host-call/thread-exit
// trampoline.

const MAX_FRAME_POINTER_UNWIND: usize = 64;

/// Return the post-return SP for a readable ARM frame record at `fp`.
///
/// A normal ARM EABI frame record has the previous FP at `[fp]` and the saved
/// LR at `[fp + 4]`. `fp + 8` is the caller's SP. The caller's SP may be one
/// byte past a secondary stack's inclusive upper bound, so it is checked
/// separately from the two readable words.
///
/// Also used by the guest-trap recovery in `Environment::debug_cpu_error`.
pub(crate) fn frame_record_caller_sp(
    stack_range: &std::ops::RangeInclusive<u32>,
    fp: u32,
) -> Option<u32> {
    if fp == 0 || !fp.is_multiple_of(4) {
        return None;
    }

    let saved_lr = fp.checked_add(4)?;
    let caller_sp = fp.checked_add(8)?;
    if !stack_range.contains(&fp) || !stack_range.contains(&saved_lr) {
        return None;
    }
    if stack_range
        .end()
        .checked_add(1)
        .is_some_and(|stack_end_after| caller_sp > stack_end_after)
    {
        return None;
    }
    Some(caller_sp)
}

#[cfg(test)]
mod frame_record_tests {
    use super::frame_record_caller_sp;

    #[test]
    fn accepts_a_complete_record_and_a_caller_sp_at_stack_end() {
        let stack = 0x1000u32..=0x10ff;
        assert_eq!(frame_record_caller_sp(&stack, 0x1000), Some(0x1008));
        assert_eq!(frame_record_caller_sp(&stack, 0x10f8), Some(0x1100));
    }

    #[test]
    fn rejects_incomplete_misaligned_and_overflowing_records() {
        let stack = 0x1000u32..=0x10ff;
        assert_eq!(frame_record_caller_sp(&stack, 0x0ffc), None);
        assert_eq!(frame_record_caller_sp(&stack, 0x1002), None);
        assert_eq!(frame_record_caller_sp(&stack, 0x10fc), None);

        let top_of_address_space = 0xfff0_0000u32..=u32::MAX;
        assert_eq!(
            frame_record_caller_sp(&top_of_address_space, 0xffff_fffc),
            None
        );
    }
}

/// Best-effort non-local return to an app frame.
///
/// On success this updates the guest CPU state and returns the selected app
/// continuation. Returning `None` leaves the CPU untouched. Callers can then
/// use their normal, controlled guest-failure path instead of terminating the
/// host process.
pub(crate) fn unwind_to_app_frame(env: &mut Environment) -> Option<GuestFunction> {
    let Some(stack_range) = env
        .threads
        .get(env.current_thread)
        .and_then(|thread| thread.stack.clone())
    else {
        log!(
            "Warning: cannot recover guest control flow on thread {}: no stack range.",
            env.current_thread
        );
        return None;
    };

    let return_to_host = env.dyld.return_to_host_routine().addr_with_thumb_bit();
    let thread_exit = env.dyld.thread_exit_routine().addr_with_thumb_bit();
    let mut fp = env.cpu.regs()[FRAME_POINTER];

    for _ in 0..MAX_FRAME_POINTER_UNWIND {
        // `GuestFunction::call_from_host` makes a diagnostic frame on the
        // guest stack. Its saved LR is the interrupted guest LR rather than
        // the return-to-host sentinel, so track it explicitly instead of
        // accidentally resuming across a suspended host callback.
        if env.is_host_to_guest_stack_frame(fp) {
            break;
        }
        let Some(caller_sp) = frame_record_caller_sp(&stack_range, fp) else {
            break;
        };
        let previous_fp: u32 = env.mem.read(ConstPtr::<u32>::from_bits(fp));
        let saved_lr: u32 = env.mem.read(ConstPtr::<u32>::from_bits(fp + 4));

        // These sentinels are the boundary of a host-to-guest call or a guest
        // thread. Do not inspect older frames once one is reached: doing so
        // could resume a host callback with an unrelated guest stack.
        if saved_lr == return_to_host || saved_lr == thread_exit {
            break;
        }

        // ARM's descending stack makes older frame records higher in memory.
        // Check the next record before trusting it as the caller's FP; this
        // prevents cycles, backwards chains and arbitrary memory reads.
        let previous_frame_is_valid = previous_fp == 0
            || (previous_fp > fp
                && !env.is_host_to_guest_stack_frame(previous_fp)
                && frame_record_caller_sp(&stack_range, previous_fp).is_some());
        if !previous_frame_is_valid {
            break;
        }

        if let Some(image) = env
            .bins
            .first()
            .filter(|image| image.is_code_address(saved_lr))
        {
            // A noreturn call can end a function immediately. Its saved LR
            // then lands in a different function whose arguments and frame
            // were never set up.
            if image
                .function_starts
                .binary_search(&(saved_lr & !1))
                .is_ok()
            {
                log!("Cannot unwind guest termination to function entry {saved_lr:#010x}.");
                return None;
            }
            // Returning from the selected frame later needs the selected
            // caller's LR, not the LR left behind by the host-function stub.
            // If that value cannot be validated, use thread-exit as the safe
            // terminal continuation rather than branching back into the
            // aborted frame.
            let caller_lr = if previous_fp == 0 {
                thread_exit
            } else {
                let candidate: u32 = env.mem.read(ConstPtr::<u32>::from_bits(previous_fp + 4));
                if candidate == return_to_host
                    || candidate == thread_exit
                    || env
                        .bins
                        .iter()
                        .any(|image| image.is_code_address(candidate))
                {
                    candidate
                } else {
                    thread_exit
                }
            };

            let continuation = GuestFunction::from_addr_with_thumb_bit(saved_lr);
            let regs = env.cpu.regs_mut();
            regs[FRAME_POINTER] = previous_fp;
            regs[Cpu::SP] = caller_sp;
            regs[Cpu::LR] = caller_lr;
            regs[0] = 0;
            env.cpu.branch(continuation);
            env.note_guest_control_flow_redirect();
            return Some(continuation);
        }

        if previous_fp == 0 {
            break;
        }
        fp = previous_fp;
    }

    None
}

// === Exception-loop detection (shared) ===
//
// touchHLE's exception "bypass" can return control to a caller that
// immediately re-throws (classic example: `operator new` in a loop that
// keeps getting NULL from a refused huge `malloc`, throwing `bad_alloc`
// every iteration — see P. Harvest, which spins on malloc(0x4420000c)).
// Both the Itanium (`__cxa_throw`) and the SjLj (`_Unwind_SjLj_*`) entry
// points funnel through here so neither can hang the emulator forever.
//
// Returns the number of consecutive throws that share the same `key`.

const THROW_LOOP_LIMIT: u32 = 512;

/// Hand a C++ ABI call back to the app's own bundled runtime.
///
/// When the app ships a complete SjLj runtime (libgcc_s + libc++abi or
/// libstdc++), that runtime can unwind `throw`/`catch` for real: it walks the
/// SjLj jmpbuf chain and runs the personality routine. touchHLE's own
/// implementation can only fake a non-local return, which skips the guest's
/// catch block and makes the throwing code run again every time (seen as an
/// endless `Il2CppExceptionWrapper` loop in Unity/IL2CPP games).
///
/// A host entry point can still be reached through a stale or `dlsym`-created
/// host stub, so forward the call to the guest implementation as a tail call.
/// The guest function returns to our caller's LR, exactly as a real
/// implementation of the intercepted function would.
fn forward_to_guest_cxxabi(env: &mut Environment, name: &str, args: &[u32]) -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    static FORWARD_LOGS: AtomicU32 = AtomicU32::new(0);

    let Some(addr) = env.dyld.guest_cxxabi_export(name) else {
        return false;
    };
    let target = GuestFunction::from_addr_with_thumb_bit(addr);
    {
        let regs = env.cpu.regs_mut();
        for (i, &value) in args.iter().enumerate().take(4) {
            regs[i] = value;
        }
    }
    env.cpu.branch(target);
    env.note_guest_control_flow_redirect();

    if FORWARD_LOGS.fetch_add(1, Ordering::Relaxed) < 8 {
        log!(
            "Forwarded {} to the guest C++ runtime at {:#010x} (real SjLj unwinding).",
            name,
            target.addr_with_thumb_bit()
        );
    }
    true
}


fn note_exception_throw(key: &str) -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static LAST_THROW_KEY: Mutex<String> = Mutex::new(String::new());
    static SAME_KEY_COUNT: AtomicU32 = AtomicU32::new(0);

    let mut last = LAST_THROW_KEY.lock().unwrap();
    if *last == key {
        SAME_KEY_COUNT.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        *last = key.to_owned();
        SAME_KEY_COUNT.store(1, Ordering::Relaxed);
        1
    }
}

// === C++ Itanium ABI: exception machinery ===
//
// We allocate the requested storage prefixed by a fake __cxa_exception
// header, so that pointer arithmetic in the app's exception-handling
// code (ABI offsets, exception_class field, etc.) lands inside live
// memory. We never actually free the storage — exceptions are extremely
// rare and the leak is bounded.

const CXA_EXCEPTION_HEADER_SIZE: GuestUSize = 0x60;

fn __cxa_allocate_exception(env: &mut Environment, thrown_size: GuestUSize) -> MutVoidPtr {
    let block: MutVoidPtr = env.mem.alloc(CXA_EXCEPTION_HEADER_SIZE + thrown_size);
    Ptr::from_bits(block.to_bits() + CXA_EXCEPTION_HEADER_SIZE)
}

fn __cxa_free_exception(_env: &mut Environment, _thrown: MutVoidPtr) {
    // Leak — see comment above.
}

fn __cxa_decrement_exception_refcount(_env: &mut Environment, _exception: MutVoidPtr) {}

fn __cxa_increment_exception_refcount(_env: &mut Environment, _exception: MutVoidPtr) {
    // The exception object is intentionally retained by the emulator.
}

fn __cxa_throw(env: &mut Environment, exception: MutVoidPtr, tinfo: ConstVoidPtr, dtor: GuestFunction) {
    if forward_to_guest_cxxabi(
        env,
        "___cxa_throw",
        &[
            exception.to_bits(),
            tinfo.to_bits(),
            dtor.addr_with_thumb_bit(),
        ],
    ) {
        return;
    }

    // Itanium type_info layout (32-bit):
    //   +0  vptr
    //   +4  const char *name
    let type_name = if !tinfo.is_null() {
        let name_field: ConstPtr<ConstPtr<u8>> = tinfo.cast();
        let name_ptr: ConstPtr<u8> = env.mem.read(name_field + 1);
        if !name_ptr.is_null() {
            env.mem
                .cstr_at_utf8(name_ptr)
                .unwrap_or("(non-utf8)")
                .to_owned()
        } else {
            "(unknown)".to_owned()
        }
    } else {
        "(null type_info)".to_owned()
    };

    // Throw-rate limiter: if the app enters an exception loop (e.g. because
    // our SjLj bypass returns it to a `while (true) new X;` path that throws
    // again the next iteration), we'll silently burn CPU forever. Track the
    // rate of throws of the same type and abort after a reasonable ceiling so
    // the emulator stays responsive.
    let count = note_exception_throw(&type_name);

    if count <= 3 || count.is_multiple_of(64) {
        log!(
            "Guest threw a C++ exception of type {:?} (consecutive #{}): \
             touchHLE has no real unwinder, so we unwind to the nearest \
             app-level frame via the frame-pointer chain.",
            type_name,
            count
        );
    }
    if count >= THROW_LOOP_LIMIT {
        log!(
            "Warning: Exception loop detected: {} threw {} times in a row. \
             touchHLE's SjLj bypass is returning into a caller that re-throws \
             every iteration. Stopping the guest instead of spinning forever.",
            type_name,
            count
        );
        // Returning to the caller just re-enters the same throw site. With no
        // catch block reached, the only truthful outcome is termination.
        // This is a forced failure, not a successful exit. Keep the existing
        // immediate stop without running guest handlers or exit callbacks.
        env.request_guest_termination(crate::environment::GuestTermination::Signal(
            crate::libc::signal::SIGABRT,
        ));
        return;
    }

    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: Could not unwind past C++ exception ({}); no app-level \
             frame on the stack. Returning to caller; guest will likely abort.",
            type_name
        );
    }
}

fn __cxa_rethrow(env: &mut Environment) {
    if forward_to_guest_cxxabi(env, "___cxa_rethrow", &[]) {
        return;
    }
    log!("__cxa_rethrow — bypassing");
    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: Could not unwind past __cxa_rethrow; no app-level frame. \
             Returning to caller; guest will likely abort."
        );
    }
}

fn __cxa_begin_catch(_env: &mut Environment, exception_obj: MutVoidPtr) -> MutVoidPtr {
    // Return the exception object unchanged. Combined with the unwind
    // bypass above, no frame ever actually reaches __cxa_begin_catch
    // unless someone called it manually; in that case keep the value
    // sane.
    exception_obj
}

fn __cxa_end_catch(_env: &mut Environment) {}

fn __cxa_pure_virtual(env: &mut Environment) {
    log!("Pure virtual function called — vtable slot was NULL. Bypassing.");
    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: Pure virtual function called and no recoverable frame; \
             returning to caller. Guest will likely abort."
        );
    }
}

/// `__cxa_uncaught_exception` (Itanium C++ ABI; also re-exported by
/// libc++abi). Returns whether an exception is currently in flight
/// ("thrown but not yet caught"). touchHLE's exception bypass never
/// leaves an exception in flight after `__cxa_throw` returns control to
/// an app frame, so the truthful answer is `false`. libstdc++/libc++
/// use this in `std::uncaught_exception()` and in stream/destructor
/// guards.
fn __cxa_uncaught_exception(_env: &mut Environment) -> bool {
    false
}

fn __cxa_call_unexpected(env: &mut Environment, _exc: MutVoidPtr) {
    log!("__cxa_call_unexpected — bypassing");
    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: __cxa_call_unexpected with no recoverable frame; \
             returning to caller. Guest will likely abort."
        );
    }
}

/// Itanium ABI `__dynamic_cast`:
///
/// ```c
/// void *__dynamic_cast(const void *src,
///                      const __class_type_info *src_type,
///                      const __class_type_info *dst_type,
///                      ptrdiff_t src2dst_offset);
/// ```
///
/// Returns the casted pointer on success, or NULL on failure (the cast
/// does not apply / a `dynamic_cast<T*>` should evaluate to nullptr).
///
/// The guest libstdc++ implementation dispatches through Itanium `type_info`
/// vtables, which may be stubbed by the linker. This host implementation
/// reads the guest RTTI records and uses vtable-kind metadata registered by
/// dyld so casts can succeed without calling those vtable methods.
const MAX_RTTI_SUBOBJECTS: usize = 4096;
const MAX_RTTI_BASES: u32 = 512;
const MAX_RTTI_DEPTH: u8 = 64;

#[derive(Clone, Copy)]
struct RttiSubobject {
    type_info: u32,
    object: u32,
    parent: Option<usize>,
    public_from_parent: bool,
    public_from_root: bool,
    depth: u8,
}

fn read_guest_u32(env: &Environment, address: u32) -> Option<u32> {
    if address < env.mem.null_segment_size() || address & 3 != 0 {
        return None;
    }
    let bytes = env
        .mem
        .get_bytes_fallible(ConstVoidPtr::from_bits(address), 4)?;
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn guest_add_signed(base: u32, offset: i32) -> Option<u32> {
    let address = i64::from(base).checked_add(i64::from(offset))?;
    (0..=i64::from(u32::MAX))
        .contains(&address)
        .then_some(address as u32)
}

fn rtti_type_name(env: &Environment, type_info: u32) -> Option<&str> {
    let name_ptr = read_guest_u32(env, type_info.checked_add(4)?)?;
    if name_ptr < env.mem.null_segment_size() {
        return None;
    }
    let bytes = env
        .mem
        .get_bytes_fallible(ConstVoidPtr::from_bits(name_ptr), 256)?;
    let length = bytes.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&bytes[..length]).ok()
}

fn rtti_types_equal(env: &Environment, left: u32, right: u32) -> bool {
    left == right
        || matches!(
            (rtti_type_name(env, left), rtti_type_name(env, right)),
            (Some(left), Some(right)) if left == right
        )
}

fn rtti_typeinfo_kind(
    env: &Environment,
    type_info: u32,
    trace: bool,
) -> Option<crate::dyld::CxxAbiTypeInfoKind> {
    let Some(vtable) = read_guest_u32(env, type_info) else {
        if trace {
            log!(
                "__dynamic_cast RTTI node has unreadable vtable: type_info={type_info:#010x} name={:?}",
                rtti_type_name(env, type_info)
            );
        }
        return None;
    };
    let kind = env.dyld.cxxabi_typeinfo_kind(vtable);
    if trace {
        log!(
            "RTTI node type_info={type_info:#010x} name={:?} vtable={vtable:#010x} kind={kind:?}",
            rtti_type_name(env, type_info)
        );
    }
    kind
}

fn rtti_base_object_address(env: &Environment, derived: u32, offset_flags: u32) -> Option<u32> {
    let flags = offset_flags & 0xff;
    let offset = (offset_flags as i32) >> 8;
    if flags & 1 == 0 {
        return guest_add_signed(derived, offset);
    }
    let vtable = read_guest_u32(env, derived)?;
    let virtual_offset_address = guest_add_signed(vtable, offset)?;
    let virtual_offset = read_guest_u32(env, virtual_offset_address)? as i32;
    guest_add_signed(derived, virtual_offset)
}

fn push_rtti_subobject(
    nodes: &mut Vec<RttiSubobject>,
    type_info: u32,
    object: u32,
    parent: usize,
    is_public: bool,
) -> Option<()> {
    if nodes.len() >= MAX_RTTI_SUBOBJECTS {
        return None;
    }
    let parent_node = nodes.get(parent)?;
    if parent_node.depth >= MAX_RTTI_DEPTH {
        return None;
    }
    let public_from_root = parent_node.public_from_root && is_public;
    let depth = parent_node.depth + 1;
    nodes.push(RttiSubobject {
        type_info,
        object,
        parent: Some(parent),
        public_from_parent: is_public,
        public_from_root,
        depth,
    });
    Some(())
}

fn rtti_subobjects(
    env: &Environment,
    dynamic_type: u32,
    dynamic_object: u32,
    trace: bool,
) -> Option<Vec<RttiSubobject>> {
    use crate::dyld::CxxAbiTypeInfoKind;

    let mut nodes = vec![RttiSubobject {
        type_info: dynamic_type,
        object: dynamic_object,
        parent: None,
        public_from_parent: true,
        public_from_root: true,
        depth: 0,
    }];
    let mut index = 0;
    while index < nodes.len() {
        let node = nodes[index];
        match rtti_typeinfo_kind(env, node.type_info, trace)? {
            CxxAbiTypeInfoKind::Class => {}
            CxxAbiTypeInfoKind::SingleInheritance => {
                let base_type = read_guest_u32(env, node.type_info.checked_add(8)?)?;
                push_rtti_subobject(&mut nodes, base_type, node.object, index, true)?;
            }
            CxxAbiTypeInfoKind::MultipleInheritance => {
                let base_count = read_guest_u32(env, node.type_info.checked_add(12)?)?;
                if base_count > MAX_RTTI_BASES {
                    return None;
                }
                for base_index in 0..base_count {
                    let entry = node
                        .type_info
                        .checked_add(16)?
                        .checked_add(base_index.checked_mul(8)?)?;
                    let base_type = read_guest_u32(env, entry)?;
                    let offset_flags = read_guest_u32(env, entry.checked_add(4)?)?;
                    let base_object =
                        rtti_base_object_address(env, node.object, offset_flags)?;
                    push_rtti_subobject(
                        &mut nodes,
                        base_type,
                        base_object,
                        index,
                        offset_flags & 2 != 0,
                    )?;
                }
            }
        }
        index += 1;
    }
    Some(nodes)
}

fn rtti_path_is_public(nodes: &[RttiSubobject], source: usize, target: usize) -> bool {
    let mut current = target;
    while current != source {
        let Some(node) = nodes.get(current) else {
            return false;
        };
        if !node.public_from_parent {
            return false;
        }
        let Some(parent) = node.parent else {
            return false;
        };
        current = parent;
    }
    true
}

fn rtti_cast_from_subobjects<F>(
    nodes: &[RttiSubobject],
    src_type: u32,
    src_object: u32,
    dst_type: u32,
    same_type: F,
) -> Option<u32>
where
    F: Fn(u32, u32) -> bool,
{
    let sources: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            (node.object == src_object && same_type(node.type_info, src_type)).then_some(index)
        })
        .collect();
    if sources.is_empty() {
        return None;
    }
    let targets: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| same_type(node.type_info, dst_type).then_some(index))
        .collect();

    let mut downcast_targets = Vec::new();
    for &target in &targets {
        if sources
            .iter()
            .any(|&source| rtti_path_is_public(nodes, target, source))
        {
            let address = nodes[target].object;
            if !downcast_targets.contains(&address) {
                downcast_targets.push(address);
            }
        }
    }
    if !downcast_targets.is_empty() {
        return (downcast_targets.len() == 1).then_some(downcast_targets[0]);
    }

    let source_is_public = sources.iter().any(|&source| nodes[source].public_from_root);
    if !source_is_public {
        return None;
    }
    let mut public_targets = Vec::new();
    for target in targets {
        if nodes[target].public_from_root {
            let address = nodes[target].object;
            if !public_targets.contains(&address) {
                public_targets.push(address);
            }
        }
    }
    if public_targets.len() == 1 {
        Some(public_targets[0])
    } else {
        None
    }
}

fn exact_dynamic_type_cast(dynamic_object: u32, offset_to_top: i32, hint: i32) -> Option<u32> {
    if hint < 0 || offset_to_top != hint.checked_neg()? {
        return None;
    }
    Some(dynamic_object)
}

fn __dynamic_cast(
    env: &mut Environment,
    src: ConstVoidPtr,
    src_type: ConstVoidPtr,
    dst_type: ConstVoidPtr,
    src2dst_offset: i32,
) -> ConstVoidPtr {
    static TRACE_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    let trace = std::env::var_os("TOUCHHLE_TRACE_DYNAMIC_CAST").is_some()
        && TRACE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 64;
    if trace {
        log!(
            "__dynamic_cast input: src={:#010x} src_type={:#010x} ({:?}) dst_type={:#010x} ({:?}) hint={}",
            src.to_bits(),
            src_type.to_bits(),
            rtti_type_name(env, src_type.to_bits()),
            dst_type.to_bits(),
            rtti_type_name(env, dst_type.to_bits()),
            src2dst_offset
        );
    }
    if src.is_null() {
        return Ptr::null();
    }
    let src_type = src_type.to_bits();
    let dst_type = dst_type.to_bits();
    if src_type == 0 || dst_type == 0 {
        return Ptr::null();
    }
    if rtti_types_equal(env, src_type, dst_type) {
        return src;
    }

    let Some(vtable) = read_guest_u32(env, src.to_bits()) else {
        return Ptr::null();
    };
    let Some(offset_to_top_address) = vtable.checked_sub(8) else {
        return Ptr::null();
    };
    let Some(type_info_address) = vtable.checked_sub(4) else {
        return Ptr::null();
    };
    let Some(offset_to_top) = read_guest_u32(env, offset_to_top_address).map(|x| x as i32) else {
        return Ptr::null();
    };
    let Some(dynamic_type) = read_guest_u32(env, type_info_address) else {
        return Ptr::null();
    };
    let Some(dynamic_object) = guest_add_signed(src.to_bits(), offset_to_top) else {
        return Ptr::null();
    };
    if trace {
        log!(
            "__dynamic_cast object: vtable={:#010x} dynamic_type={:#010x} ({:?}) dynamic_object={:#010x} offset_to_top={}",
            vtable,
            dynamic_type,
            rtti_type_name(env, dynamic_type),
            dynamic_object,
            offset_to_top
        );
    }

    if rtti_types_equal(env, dynamic_type, dst_type) && src2dst_offset >= 0 {
        return exact_dynamic_type_cast(dynamic_object, offset_to_top, src2dst_offset)
            .map_or(Ptr::null(), ConstVoidPtr::from_bits);
    }

    let Some(nodes) = rtti_subobjects(env, dynamic_type, dynamic_object, trace) else {
        if trace {
            log!("__dynamic_cast hierarchy decode failed for {:#010x}", dynamic_type);
        }
        return Ptr::null();
    };
    let result = rtti_cast_from_subobjects(
        &nodes,
        src_type,
        src.to_bits(),
        dst_type,
        |left, right| rtti_types_equal(env, left, right),
    );
    if trace {
        let hierarchy: Vec<_> = nodes
            .iter()
            .map(|node| {
                (
                    format!("{:#010x}", node.type_info),
                    rtti_type_name(env, node.type_info),
                    format!("{:#010x}", node.object),
                    node.parent,
                    node.public_from_parent,
                    node.public_from_root,
                )
            })
            .collect();
        log!("__dynamic_cast hierarchy={hierarchy:?} result={result:#?}");
    }
    result.map_or(Ptr::null(), ConstVoidPtr::from_bits)
}

// === SjLj unwinder entry points ===
//
// `_Unwind_SjLj_Register/Unregister` push and pop a jmpbuf onto the
// thread-local SjLj exception chain. We never actually consult the
// chain (because __cxa_throw doesn't walk it), so register/unregister
// are no-ops. `_Unwind_SjLj_RaiseException` and `_Unwind_SjLj_Resume`
// fall through to the same frame-pointer bypass as __cxa_throw.

// ARM Darwin uses the SjLj function context. Words 0..7 are the
// previous frame, call site, four landing-pad arguments, personality
// and LSDA. The personality sees the call site plus one as the IP.
// https://github.com/llvm/llvm-project/blob/main/libunwind/src/Unwind-sjlj.c
#[allow(non_snake_case)]
fn _Unwind_GetIP(env: &mut Environment, ctx: ConstPtr<u32>) -> u32 {
    if forward_to_guest_cxxabi(env, "__Unwind_GetIP", &[ctx.to_bits()]) || ctx.is_null() {
        return 0;
    }
    env.mem.read(ctx + 1).wrapping_add(1)
}

#[allow(non_snake_case)]
fn _Unwind_SetIP(env: &mut Environment, ctx: MutPtr<u32>, ip: u32) {
    if !forward_to_guest_cxxabi(env, "__Unwind_SetIP", &[ctx.to_bits(), ip]) && !ctx.is_null() {
        env.mem.write(ctx + 1, ip.wrapping_sub(1));
    }
}

#[allow(non_snake_case)]
fn _Unwind_SetGR(env: &mut Environment, ctx: MutPtr<u32>, index: u32, value: u32) {
    if !forward_to_guest_cxxabi(env, "__Unwind_SetGR", &[ctx.to_bits(), index, value])
        && !ctx.is_null()
        && index < 4
    {
        env.mem.write(ctx + (2 + index), value);
    }
}

#[allow(non_snake_case)]
fn _Unwind_GetLanguageSpecificData(env: &mut Environment, ctx: ConstPtr<u32>) -> u32 {
    if forward_to_guest_cxxabi(env, "__Unwind_GetLanguageSpecificData", &[ctx.to_bits()])
        || ctx.is_null()
    {
        return 0;
    }
    env.mem.read(ctx + 7)
}

#[allow(non_snake_case)]
fn _Unwind_GetRegionStart(env: &mut Environment, ctx: ConstPtr<u32>) -> u32 {
    // SjLj tables use call site indices, with no region base.
    forward_to_guest_cxxabi(env, "__Unwind_GetRegionStart", &[ctx.to_bits()]);
    0
}

#[allow(non_snake_case)]
fn _Unwind_DeleteException(env: &mut Environment, exception: MutPtr<u32>) {
    if forward_to_guest_cxxabi(env, "__Unwind_DeleteException", &[exception.to_bits()])
        || exception.is_null()
    {
        return;
    }
    // The cleanup callback follows the 64-bit exception class. It owns
    // disposal of the object, which need not be a malloc allocation.
    let cleanup = env.mem.read(exception + 2);
    if cleanup != 0 {
        const URC_FOREIGN_EXCEPTION_CAUGHT: i32 = 1;
        let function = GuestFunction::from_addr_with_thumb_bit(cleanup);
        let _: () = function.call_from_host(env, (URC_FOREIGN_EXCEPTION_CAUGHT, exception));
    }
}

#[allow(non_snake_case)]
fn _Unwind_SjLj_Register(env: &mut Environment, jmpbuf: MutVoidPtr) {
    // The guest libgcc registers its SjLj frames itself. A host-side no-op
    // would leave the chain empty and make the guest unwinder miss every
    // catch block, so forward if the app brought its own runtime.
    forward_to_guest_cxxabi(env, "__Unwind_SjLj_Register", &[jmpbuf.to_bits()]);
}

#[allow(non_snake_case)]
fn _Unwind_SjLj_Unregister(env: &mut Environment, jmpbuf: MutVoidPtr) {
    forward_to_guest_cxxabi(env, "__Unwind_SjLj_Unregister", &[jmpbuf.to_bits()]);
}

#[allow(non_snake_case)]
fn _Unwind_SjLj_RaiseException(env: &mut Environment, exc: MutVoidPtr) -> i32 {
    if forward_to_guest_cxxabi(env, "__Unwind_SjLj_RaiseException", &[exc.to_bits()]) {
        return 0;
    }
    // Break runaway exception loops (e.g. `operator new` retrying a refused
    // huge allocation and re-throwing bad_alloc every iteration). Key on the
    // throwing call site (LR) so unrelated throws don't share a counter.
    let site = env.cpu.regs()[Cpu::LR];
    let count = note_exception_throw(&format!("sjlj:{:#x}", site));
    if count <= 3 || count.is_multiple_of(64) {
        log!(
            "_Unwind_SjLj_RaiseException — bypassing (site={:#x}, consecutive #{})",
            site,
            count
        );
    }
    if count >= THROW_LOOP_LIMIT {
        log!(
            "Warning: SjLj exception loop detected (site={:#x} raised {} times \
             in a row). Returning _URC_FATAL_PHASE1_ERROR to break the loop; \
             the guest will likely abort on its own shortly.",
            site,
            count
        );
        // _URC_FATAL_PHASE1_ERROR
        return 3;
    }
    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: _Unwind_SjLj_RaiseException with no recoverable frame; \
             returning _URC_FATAL_PHASE1_ERROR to caller."
        );
        // _URC_FATAL_PHASE1_ERROR
        return 3;
    }
    0
}

#[allow(non_snake_case)]
fn _Unwind_SjLj_Resume(env: &mut Environment, exc: MutVoidPtr) {
    if forward_to_guest_cxxabi(env, "__Unwind_SjLj_Resume", &[exc.to_bits()]) {
        return;
    }
    log!("_Unwind_SjLj_Resume — bypassing");
    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: _Unwind_SjLj_Resume with no recoverable frame; returning \
             to caller. Guest will likely abort."
        );
    }
}

#[allow(non_snake_case)]
fn _Unwind_SjLj_Resume_or_Rethrow(env: &mut Environment, exc: MutVoidPtr) -> i32 {
    if forward_to_guest_cxxabi(
        env,
        "__Unwind_SjLj_Resume_or_Rethrow",
        &[exc.to_bits()],
    ) {
        return 0;
    }
    log!("_Unwind_SjLj_Resume_or_Rethrow — bypassing");
    if unwind_to_app_frame(env).is_none() {
        log!(
            "Warning: _Unwind_SjLj_Resume_or_Rethrow with no recoverable frame; \
             returning _URC_FATAL_PHASE2_ERROR."
        );
        // _URC_FATAL_PHASE2_ERROR
        return 2;
    }
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(_Unwind_GetIP(_)),
    export_c_func!(_Unwind_SetIP(_, _)),
    export_c_func!(_Unwind_SetGR(_, _, _)),
    export_c_func!(_Unwind_GetLanguageSpecificData(_)),
    export_c_func!(_Unwind_GetRegionStart(_)),
    export_c_func!(_Unwind_DeleteException(_)),
    export_c_func!(__cxa_atexit(_, _, _)),
    export_c_func!(__cxa_finalize(_)),
    export_c_func!(__cxa_guard_acquire(_)),
    export_c_func!(__cxa_guard_release(_)),
    export_c_func!(__cxa_guard_abort(_)),
    export_c_func!(__cxa_allocate_exception(_)),
    export_c_func!(__cxa_free_exception(_)),
    export_c_func!(__cxa_decrement_exception_refcount(_)),
    export_c_func!(__cxa_increment_exception_refcount(_)),
    export_c_func!(__cxa_throw(_, _, _)),
    export_c_func!(__cxa_rethrow()),
    export_c_func!(__cxa_begin_catch(_)),
    export_c_func!(__cxa_end_catch()),
    export_c_func!(__cxa_pure_virtual()),
    export_c_func!(__cxa_call_unexpected(_)),
    export_c_func!(__cxa_uncaught_exception()),
    export_c_func!(__dynamic_cast(_, _, _, _)),
    export_c_func!(_Unwind_SjLj_Register(_)),
    export_c_func!(_Unwind_SjLj_Unregister(_)),
    export_c_func!(_Unwind_SjLj_RaiseException(_)),
    export_c_func!(_Unwind_SjLj_Resume(_)),
    export_c_func!(_Unwind_SjLj_Resume_or_Rethrow(_)),
];

#[test]
fn host_sjlj_accessors_use_the_darwin_function_context() {
    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let options = crate::options::Options {
        headless: true,
        popup_errors: false,
        ..Default::default()
    };
    let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
    let mut env = Environment::new_without_app(options, icon).unwrap();
    let ctx = env.mem.calloc(32).cast::<u32>();
    env.mem.write(ctx + 7, 0x1234);

    _Unwind_SetIP(&mut env, ctx, 23);
    _Unwind_SetGR(&mut env, ctx, 1, 42);
    assert_eq!(_Unwind_GetIP(&mut env, ctx.cast_const()), 23);
    assert_eq!(env.mem.read(ctx + 1), 22);
    assert_eq!(env.mem.read(ctx + 3), 42);
    assert_eq!(_Unwind_GetRegionStart(&mut env, ctx.cast_const()), 0);
    assert_eq!(_Unwind_GetLanguageSpecificData(&mut env, ctx.cast_const()), 0x1234);
}

#[cfg(test)]
mod dynamic_cast_tests {
    use super::{rtti_cast_from_subobjects, RttiSubobject};

    fn node(
        type_info: u32,
        object: u32,
        parent: Option<usize>,
        public_from_parent: bool,
        public_from_root: bool,
        depth: u8,
    ) -> RttiSubobject {
        RttiSubobject {
            type_info,
            object,
            parent,
            public_from_parent,
            public_from_root,
            depth,
        }
    }

    #[test]
    fn public_base_downcasts_to_derived() {
        let nodes = vec![
            node(10, 0x1000, None, true, true, 0),
            node(20, 0x1010, Some(0), true, true, 1),
        ];
        assert_eq!(
            rtti_cast_from_subobjects(&nodes, 20, 0x1010, 10, |left, right| left == right),
            Some(0x1000)
        );
    }

    #[test]
    fn private_base_does_not_downcast() {
        let nodes = vec![
            node(10, 0x1000, None, true, true, 0),
            node(20, 0x1010, Some(0), false, false, 1),
        ];
        assert_eq!(
            rtti_cast_from_subobjects(&nodes, 20, 0x1010, 10, |left, right| left == right),
            None
        );
    }

    #[test]
    fn public_sibling_base_crosscasts() {
        let nodes = vec![
            node(30, 0x1000, None, true, true, 0),
            node(10, 0x1010, Some(0), true, true, 1),
            node(20, 0x1020, Some(0), true, true, 1),
        ];
        assert_eq!(
            rtti_cast_from_subobjects(&nodes, 10, 0x1010, 20, |left, right| left == right),
            Some(0x1020)
        );
    }

    #[test]
    fn ambiguous_public_sibling_targets_fail() {
        let nodes = vec![
            node(30, 0x1000, None, true, true, 0),
            node(20, 0x1010, Some(0), true, true, 1),
            node(10, 0x1020, Some(0), true, true, 1),
            node(10, 0x1030, Some(0), true, true, 1),
        ];
        assert_eq!(
            rtti_cast_from_subobjects(&nodes, 20, 0x1010, 10, |left, right| left == right),
            None
        );
    }
}
