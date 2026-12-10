/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! AArch64 (arm64) CPU front-end for dynarmic.
//!
//! The 32-bit front-end lives in `lib.cpp`. This file is deliberately kept
//! separate so that an AArch64-only build can be produced without the A32
//! front-end (and vice versa), and so that the arm64 backend can evolve
//! without risk to the well-tested iPhone OS 2/3 (ARMv6, A32) path.
//!
//! Scope of this file: the parts of an AArch64 CPU that are generic to any
//! "run some code, trap on SVC" emulator. Everything that is guest-OS
//! specific (threads, the Darwin syscall surface, Mach-O loading) lives in
//! Rust.
//!
//! Differences from the A32 front-end that matter:
//!
//!  * The address space is 64-bit. Guest pointers are 64-bit values.
//!  * There is no Thumb bit. `PC` is always a real code address.
//!  * AAPCS64 passes the first eight integer arguments in x0-x7 and the
//!    first eight floating point arguments in v0-v7; the A32 front-end only
//!    ever needed r0-r3, so the register file here is 31 GPRs plus SP/PC and
//!    the full 32-register vector file.
//!  * Exclusive accesses (LDXR/STXR) are a normal part of code compiled for
//!    iOS 7+, because arm64 code uses them for atomics. Only a single core
//!    is emulated, so a single-entry exclusive monitor suffices.

#include <array>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <optional>

#include "dynarmic/interface/A64/a64.h"
#include "dynarmic/interface/A64/config.h"
#include "dynarmic/interface/exclusive_monitor.h"
#include "dynarmic/interface/halt_reason.h"

namespace touchHLE::a64 {

using VAddr = std::uint64_t;
using Vector = std::array<std::uint64_t, 2>;

// These are exported from `a64.rs` in the wrapper package. Like the A32
// front-end, memory access goes back to Rust so that the Rust `Mem`
// implementation (page allocation, null-page diagnostics, panic containment)
// remains the single source of truth for guest memory.
extern "C" {
struct touchHLE_Mem;

std::uint8_t touchHLE_a64_read_u8(touchHLE_Mem *mem, VAddr addr, bool *error);
std::uint16_t touchHLE_a64_read_u16(touchHLE_Mem *mem, VAddr addr, bool *error);
std::uint32_t touchHLE_a64_read_u32(touchHLE_Mem *mem, VAddr addr, bool *error);
std::uint64_t touchHLE_a64_read_u64(touchHLE_Mem *mem, VAddr addr, bool *error);
void touchHLE_a64_read_u128(touchHLE_Mem *mem, VAddr addr, std::uint64_t *lo,
                            std::uint64_t *hi, bool *error);
bool touchHLE_a64_write_u8(touchHLE_Mem *mem, VAddr addr, std::uint8_t value);
bool touchHLE_a64_write_u16(touchHLE_Mem *mem, VAddr addr, std::uint16_t value);
bool touchHLE_a64_write_u32(touchHLE_Mem *mem, VAddr addr, std::uint32_t value);
bool touchHLE_a64_write_u64(touchHLE_Mem *mem, VAddr addr, std::uint64_t value);
bool touchHLE_a64_write_u128(touchHLE_Mem *mem, VAddr addr, std::uint64_t lo,
                             std::uint64_t hi);
bool touchHLE_a64_is_read_only_memory(touchHLE_Mem *mem, VAddr addr);

/// The full guest CPU state, in the layout used by `CpuContext` in
/// `a64.rs`. Register 31 is not stored here: `x[31]` is either SP or XZR
/// depending on the instruction, so SP has its own field.
struct touchHLE_A64Context {
  std::array<std::uint64_t, 31> x;
  std::uint64_t sp;
  std::uint64_t pc;
  std::uint32_t pstate;
  std::uint32_t fpsr;
  std::uint32_t fpcr;
  std::uint32_t padding;
  std::array<Vector, 32> v;
};
}

// Halting reason bits, see `halt_reason.h`. Dynarmic reserves the last few
// bits for the front-end, so the front-end's own reasons live here.
// dynarmic's HaltReason has no `None` member: a run that halted for one of
// the reasons we define below is detected by testing the bits, and a run that
// halted for one of dynarmic's own reasons (Step, MemoryAbort, ...) leaves
// those bits clear. `HaltReasonNone` is the zero value they are compared to.
constexpr Dynarmic::HaltReason HaltReasonNone =
    static_cast<Dynarmic::HaltReason>(0);

constexpr Dynarmic::HaltReason HaltReasonSvc =
    Dynarmic::HaltReason::UserDefined1;
constexpr Dynarmic::HaltReason HaltReasonUndefinedInstruction =
    Dynarmic::HaltReason::UserDefined2;
constexpr Dynarmic::HaltReason HaltReasonBreakpoint =
    Dynarmic::HaltReason::UserDefined3;
constexpr Dynarmic::HaltReason HaltReasonInterpreterFallback =
    Dynarmic::HaltReason::UserDefined4;
constexpr Dynarmic::HaltReason HaltReasonInstructionCacheOperation =
    Dynarmic::HaltReason::UserDefined5;

/// Counter-timer frequency advertised to the guest. Real iOS arm64 kernels
/// expose a 24MHz counter on this generation of hardware; the exact value is
/// unobservable to almost all apps, but keeping it plausible avoids apps
/// computing absurd time deltas.
constexpr std::uint64_t CounterTimerFrequency = 24000000;

class Environment final : public Dynarmic::A64::UserCallbacks {
 public:
  Dynarmic::A64::Jit *cpu = nullptr;
  touchHLE_Mem *mem = nullptr;
  std::uint64_t ticks_remaining = 0;
  std::uint32_t halting_svc = 0;
  VAddr last_exception_pc = 0;
  std::uint64_t counter_timer = 0;
  // When `false`, execution halts on data cache maintenance and instruction
  // cache invalidate instructions so the Rust side can decide what to do
  // (currently: flush generated code only when it matters).
  // Guest memory is host memory, so cache maintenance instructions need no
  // emulation: dynarmic already implements DC ZVA as a write of zeroes and
  // ignores the rest. Hooking them (and halting execution on each one) would
  // make every `__clear_cache` in the guest cost a round trip to Rust for no
  // benefit. Only enable this when debugging a cache-related bug.
  bool hook_cache_operations = false;

  std::uint8_t MemoryRead8(VAddr vaddr) override {
    bool error;
    std::uint8_t value = touchHLE_a64_read_u8(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint16_t MemoryRead16(VAddr vaddr) override {
    bool error;
    std::uint16_t value = touchHLE_a64_read_u16(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint32_t MemoryRead32(VAddr vaddr) override {
    bool error;
    std::uint32_t value = touchHLE_a64_read_u32(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint64_t MemoryRead64(VAddr vaddr) override {
    bool error;
    std::uint64_t value = touchHLE_a64_read_u64(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  Vector MemoryRead128(VAddr vaddr) override {
    bool error;
    std::uint64_t lo = 0, hi = 0;
    touchHLE_a64_read_u128(mem, vaddr, &lo, &hi, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return {lo, hi};
  }

  void MemoryWrite8(VAddr vaddr, std::uint8_t value) override {
    if (touchHLE_a64_write_u8(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite16(VAddr vaddr, std::uint16_t value) override {
    if (touchHLE_a64_write_u16(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite32(VAddr vaddr, std::uint32_t value) override {
    if (touchHLE_a64_write_u32(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite64(VAddr vaddr, std::uint64_t value) override {
    if (touchHLE_a64_write_u64(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite128(VAddr vaddr, Vector value) override {
    if (touchHLE_a64_write_u128(mem, vaddr, value[0], value[1])) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }

  bool IsReadOnlyMemory(VAddr vaddr) override {
    return touchHLE_a64_is_read_only_memory(mem, vaddr);
  }

  void InterpreterFallback(VAddr pc, size_t num_instructions) override {
    (void)num_instructions;
    // Happens if dynarmic refuses to translate an instruction (for example
    // an unimplemented instruction on the host). Surface it to the guest as
    // an undefined instruction so the Rust side can log it with full state.
    last_exception_pc = pc;
    cpu->HaltExecution(HaltReasonInterpreterFallback);
  }

  void CallSVC(std::uint32_t swi) override {
    halting_svc = swi;
    cpu->HaltExecution(HaltReasonSvc);
  }

  void ExceptionRaised(VAddr pc, Dynarmic::A64::Exception exception) override {
    switch (exception) {
      case Dynarmic::A64::Exception::Breakpoint:
        last_exception_pc = pc;
        cpu->HaltExecution(HaltReasonBreakpoint);
        return;
      case Dynarmic::A64::Exception::NoExecuteFault:
        // Executing from a page that is not executable. On iOS this would be
        // a SIGBUS with a meaningful fault address; treat it as a memory
        // error so the Rust side reports it the same way as a data abort.
        last_exception_pc = pc;
        cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
        return;
      case Dynarmic::A64::Exception::WaitForInterrupt:
      case Dynarmic::A64::Exception::WaitForEvent:
      case Dynarmic::A64::Exception::SendEvent:
      case Dynarmic::A64::Exception::SendEventLocal:
        // Single-core emulation: WFI/WFE are effectively no-ops. Returning
        // without halting lets dynarmic continue, which is what we want.
        return;
      case Dynarmic::A64::Exception::Yield:
        return;
      case Dynarmic::A64::Exception::UnallocatedEncoding:
      case Dynarmic::A64::Exception::UnpredictableInstruction:
      case Dynarmic::A64::Exception::ReservedValue:
      default:
        last_exception_pc = pc;
        cpu->HaltExecution(HaltReasonUndefinedInstruction);
        return;
    }
  }

  void DataCacheOperationRaised(Dynarmic::A64::DataCacheOperation operation,
                                VAddr value) override {
    (void)operation;
    (void)value;
    // Data cache maintenance has no meaning for an emulator: guest memory is
    // host memory and cache coherency is the host's job. If the Rust side is
    // in a debugging mode it may still want to see these, but by default we
    // simply ignore them without halting.
  }

  void InstructionCacheOperationRaised(
      Dynarmic::A64::InstructionCacheOperation operation, VAddr value) override {
    if (!hook_cache_operations) {
      return;
    }
    (void)operation;
    last_exception_pc = value;
    cpu->HaltExecution(HaltReasonInstructionCacheOperation);
  }

  void InstructionSynchronizationBarrierRaised() override {}

  void AddTicks(std::uint64_t ticks) override {
    counter_timer += ticks;
    if (ticks > ticks_remaining) {
      ticks_remaining = 0;
    } else {
      ticks_remaining -= ticks;
    }
  }

  std::uint64_t GetTicksRemaining() override { return ticks_remaining; }

  std::uint64_t GetCNTPCT() override { return counter_timer; }
};

class DynarmicWrapper {
  Environment env;
  std::unique_ptr<Dynarmic::A64::Jit> cpu;
  std::unique_ptr<Dynarmic::ExclusiveMonitor> monitor;
  // Thread-local storage pointers. Dynarmic caches the address of these and
  // reads them directly when the guest reads TPIDR_EL0/TPIDRRO_EL0, so they
  // must outlive the JIT.
  std::uint64_t tpidr_el0 = 0;
  std::uint64_t tpidrro_el0 = 0;
  // Direct memory access (a.k.a. fastmem) is not wired up for AArch64 yet.
  // These are accepted and stored so that the Rust side can use the same
  // constructor shape as the A32 wrapper, and so that enabling fastmem later
  // is a local change here rather than an API change.
  std::uint8_t *fastmem_ptr = nullptr;
  std::size_t null_page_count = 0;
  bool rwx_pages = false;

 public:
  DynarmicWrapper(std::uint8_t *fastmem_ptr, std::size_t null_page_count,
                  bool rwx_pages)
      : fastmem_ptr(fastmem_ptr), null_page_count(null_page_count),
        rwx_pages(rwx_pages) {
    Dynarmic::A64::UserConfig user_config;
    user_config.callbacks = &env;
    // Only one core is emulated, so a single-entry monitor is enough. It is
    // still required: arm64 code uses LDXR/STXR pairs for every atomic
    // operation, including the ones in libdispatch and libc++.
    monitor = std::make_unique<Dynarmic::ExclusiveMonitor>(1);
    user_config.global_monitor = monitor.get();
    user_config.processor_id = 0;
    user_config.unsafe_optimizations = true;
    user_config.check_halt_on_memory_access = true;
    user_config.enable_cycle_counting = true;
    user_config.cntfrq_el0 = CounterTimerFrequency;
    user_config.tpidr_el0 = &tpidr_el0;
    user_config.tpidrro_el0 = &tpidrro_el0;
    user_config.hook_data_cache_operations = false;
    user_config.hook_isb = false;
    cpu = std::make_unique<Dynarmic::A64::Jit>(user_config);
    env.cpu = cpu.get();
  }

  void swap_context(touchHLE_A64Context *context) {
    cpu->ClearExclusiveState();
    touchHLE_A64Context tmp{};
    tmp.x = cpu->GetRegisters();
    tmp.sp = cpu->GetSP();
    tmp.pc = cpu->GetPC();
    tmp.pstate = cpu->GetPstate();
    tmp.fpsr = cpu->GetFpsr();
    tmp.fpcr = cpu->GetFpcr();
    tmp.v = cpu->GetVectors();
    cpu->SetRegisters(context->x);
    cpu->SetSP(context->sp);
    cpu->SetPC(context->pc);
    cpu->SetPstate(context->pstate);
    cpu->SetFpsr(context->fpsr);
    cpu->SetFpcr(context->fpcr);
    cpu->SetVectors(context->v);
    *context = tmp;
  }

  // TPIDR_EL0 is the thread pointer the guest reads with MRS. Emulator code
  // keeps it in sync on every thread switch, because dynarmic reads it
  // directly from this object's memory (see the UserConfig above).
  // Darwin's thread pointer is TPIDRRO_EL0 (clang reads it for `%tp`).
  // TPIDR_EL0 is left alone: on Apple platforms it is not the TLS base.
  void set_tpidr(std::uint64_t tpidr) { tpidrro_el0 = tpidr; }

  std::int32_t run_or_step(touchHLE_Mem *mem, std::uint64_t *ticks) {
    env.mem = mem;
    Dynarmic::HaltReason hr;
    if (ticks) {
      env.ticks_remaining = *ticks;
      hr = cpu->Run();
      // Like the A32 wrapper, report the ticks that were actually spent so
      // the scheduler's notion of remaining time stays accurate.
      *ticks = env.ticks_remaining;
    } else {
      hr = cpu->Step();
    }

    if ((hr & HaltReasonSvc) != HaltReasonNone) {
      // SVC numbers are reported as `1 + number`, because SVC #0 is a valid
      // (and on Darwin, meaningful) supervisor call and must not be confused
      // with `0`, which means "ran out of ticks".
      return 1 + static_cast<std::int32_t>(env.halting_svc);
    }
    if ((hr & Dynarmic::HaltReason::MemoryAbort) != HaltReasonNone) {
      return -1;
    }
    if ((hr & HaltReasonUndefinedInstruction) != HaltReasonNone) {
      return -2;
    }
    if ((hr & HaltReasonBreakpoint) != HaltReasonNone) {
      return -3;
    }
    if ((hr & HaltReasonInterpreterFallback) != HaltReasonNone) {
      return -4;
    }
    if ((hr & HaltReasonInstructionCacheOperation) !=
        HaltReasonNone) {
      return -5;
    }
    return 0;
  }

  void invalidate_cache_range(VAddr start, std::uint64_t size) {
    cpu->InvalidateCacheRange(start, size);
  }
  void clear_cache() { cpu->ClearCache(); }

  std::uint64_t last_exception_pc() const { return env.last_exception_pc; }
  std::uint64_t counter_timer() const { return env.counter_timer; }

  std::uint64_t reg(std::size_t index) const {
    return cpu->GetRegister(index);
  }
  void set_reg(std::size_t index, std::uint64_t value) {
    cpu->SetRegister(index, value);
  }
  std::uint64_t sp() const { return cpu->GetSP(); }
  void set_sp(std::uint64_t value) { cpu->SetSP(value); }
  std::uint64_t pc() const { return cpu->GetPC(); }
  void set_pc(std::uint64_t value) { cpu->SetPC(value); }
  std::uint32_t pstate() const { return cpu->GetPstate(); }
  void set_pstate(std::uint32_t value) { cpu->SetPstate(value); }
  std::uint32_t fpsr() const { return cpu->GetFpsr(); }
  void set_fpsr(std::uint32_t value) { cpu->SetFpsr(value); }
  std::uint32_t fpcr() const { return cpu->GetFpcr(); }
  void set_fpcr(std::uint32_t value) { cpu->SetFpcr(value); }
  Vector vector(std::size_t index) const {
    auto vectors = cpu->GetVectors();
    return vectors[index];
  }
  void set_vector(std::size_t index, Vector value) {
    auto vectors = cpu->GetVectors();
    vectors[index] = value;
    cpu->SetVectors(vectors);
  }
  std::uint64_t tpidr() const { return tpidrro_el0; }
  std::uint64_t tpidrro() const { return tpidrro_el0; }
};

}  // namespace touchHLE::a64

// C API used by `a64.rs`. Names and signatures must match the extern
// declarations there; the Rust side is the single source of truth.

using touchHLE_A64Wrapper = touchHLE::a64::DynarmicWrapper;
// The opaque guest-memory handle, declared inside the namespace above but
// used by name in the C ABI functions below.
using touchHLE_Mem = touchHLE::a64::touchHLE_Mem;
using touchHLE_A64Context = touchHLE::a64::touchHLE_A64Context;

extern "C" {

touchHLE_A64Wrapper *touchHLE_A64Wrapper_new(std::uint8_t *fastmem_ptr,
                                            std::size_t null_page_count,
                                            bool rwx_pages) {
  return new touchHLE_A64Wrapper(fastmem_ptr, null_page_count, rwx_pages);
}

void touchHLE_A64Wrapper_delete(touchHLE_A64Wrapper *cpu) { delete cpu; }

std::uint64_t touchHLE_A64Wrapper_reg(const touchHLE_A64Wrapper *cpu,
                                      std::size_t index) {
  return cpu->reg(index);
}
void touchHLE_A64Wrapper_set_reg(touchHLE_A64Wrapper *cpu, std::size_t index,
                                 std::uint64_t value) {
  cpu->set_reg(index, value);
}

std::uint64_t touchHLE_A64Wrapper_sp(const touchHLE_A64Wrapper *cpu) {
  return cpu->sp();
}
void touchHLE_A64Wrapper_set_sp(touchHLE_A64Wrapper *cpu, std::uint64_t value) {
  cpu->set_sp(value);
}

std::uint64_t touchHLE_A64Wrapper_pc(const touchHLE_A64Wrapper *cpu) {
  return cpu->pc();
}
void touchHLE_A64Wrapper_set_pc(touchHLE_A64Wrapper *cpu, std::uint64_t value) {
  cpu->set_pc(value);
}

std::uint32_t touchHLE_A64Wrapper_pstate(const touchHLE_A64Wrapper *cpu) {
  return cpu->pstate();
}
void touchHLE_A64Wrapper_set_pstate(touchHLE_A64Wrapper *cpu,
                                    std::uint32_t value) {
  cpu->set_pstate(value);
}

std::uint32_t touchHLE_A64Wrapper_fpsr(const touchHLE_A64Wrapper *cpu) {
  return cpu->fpsr();
}
void touchHLE_A64Wrapper_set_fpsr(touchHLE_A64Wrapper *cpu,
                                  std::uint32_t value) {
  cpu->set_fpsr(value);
}

std::uint32_t touchHLE_A64Wrapper_fpcr(const touchHLE_A64Wrapper *cpu) {
  return cpu->fpcr();
}
void touchHLE_A64Wrapper_set_fpcr(touchHLE_A64Wrapper *cpu,
                                  std::uint32_t value) {
  cpu->set_fpcr(value);
}

void touchHLE_A64Wrapper_vreg(const touchHLE_A64Wrapper *cpu, std::size_t index,
                              std::uint64_t *lo, std::uint64_t *hi) {
  const auto value = cpu->vector(index);
  *lo = value[0];
  *hi = value[1];
}
void touchHLE_A64Wrapper_set_vreg(touchHLE_A64Wrapper *cpu, std::size_t index,
                                  std::uint64_t lo, std::uint64_t hi) {
  cpu->set_vector(index, {lo, hi});
}

void touchHLE_A64Wrapper_set_tpidr(touchHLE_A64Wrapper *cpu,
                                   std::uint64_t tpidr) {
  cpu->set_tpidr(tpidr);
}
std::uint64_t touchHLE_A64Wrapper_tpidr(const touchHLE_A64Wrapper *cpu) {
  return cpu->tpidr();
}

void touchHLE_A64Wrapper_swap_context(touchHLE_A64Wrapper *cpu,
                                      touchHLE_A64Context *context) {
  cpu->swap_context(context);
}

void touchHLE_A64Wrapper_invalidate_cache_range(touchHLE_A64Wrapper *cpu,
                                                std::uint64_t start,
                                                std::uint64_t size) {
  cpu->invalidate_cache_range(start, size);
}

std::int32_t touchHLE_A64Wrapper_run_or_step(touchHLE_A64Wrapper *cpu,
                                             touchHLE_Mem *mem,
                                             std::uint64_t *ticks) {
  return cpu->run_or_step(mem, ticks);
}

std::uint64_t touchHLE_A64Wrapper_last_exception_pc(
    const touchHLE_A64Wrapper *cpu) {
  return cpu->last_exception_pc();
}

std::uint64_t touchHLE_A64Wrapper_cntpct(const touchHLE_A64Wrapper *cpu) {
  return cpu->counter_timer();
}

}  // extern "C"
