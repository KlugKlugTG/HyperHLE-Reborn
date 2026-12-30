/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <exception>
#include <optional>

#include "dynarmic/frontend/A32/a32_ir_emitter.h"
#include "dynarmic/interface/A32/a32.h"
#include "dynarmic/interface/A32/config.h"
#include "dynarmic/interface/A32/coprocessor.h"
#include "dynarmic/interface/exclusive_monitor.h"
#include "dynarmic/ir/basic_block.h"

#if defined(_MSC_VER) && !defined(__clang__)
#include <intrin.h>
#define TOUCHHLE_HAS_HOST_CAS 1
#elif defined(__GNUC__) || defined(__clang__)
#define TOUCHHLE_HAS_HOST_CAS 1
#endif

namespace touchHLE::cpu {

using VAddr = std::uint32_t;

// Types and functions defined in Rust
extern "C" {
struct touchHLE_Mem;
std::uint8_t touchHLE_cpu_read_u8(touchHLE_Mem *mem, VAddr addr, bool *error);
std::uint16_t touchHLE_cpu_read_u16(touchHLE_Mem *mem, VAddr addr, bool *error);
std::uint32_t touchHLE_cpu_read_u32(touchHLE_Mem *mem, VAddr addr, bool *error);
std::uint64_t touchHLE_cpu_read_u64(touchHLE_Mem *mem, VAddr addr, bool *error);
bool touchHLE_cpu_write_u8(touchHLE_Mem *mem, VAddr addr, std::uint8_t value);
bool touchHLE_cpu_write_u16(touchHLE_Mem *mem, VAddr addr, std::uint16_t value);
bool touchHLE_cpu_write_u32(touchHLE_Mem *mem, VAddr addr, std::uint32_t value);
bool touchHLE_cpu_write_u64(touchHLE_Mem *mem, VAddr addr, std::uint64_t value);
// Try to serve a host call without leaving the JIT. Returns false if the call
// needs the general path. The guest registers may be read and written.
bool touchHLE_cpu_try_leaf_call(void *host_env, std::uint32_t svc);
struct touchHLE_DynarmicContext {
  std::array<std::uint32_t, 16> regs;
  std::array<std::uint32_t, 64> extregs;
  std::uint32_t cpsr;
  std::uint32_t fpscr;
};
}

const auto HaltReasonSvc = Dynarmic::HaltReason::UserDefined1;
const auto HaltReasonUndefinedInstruction = Dynarmic::HaltReason::UserDefined2;
const auto HaltReasonBreakpoint = Dynarmic::HaltReason::UserDefined3;

class Environment final : public Dynarmic::A32::UserCallbacks {
public:
  Dynarmic::A32::Jit *cpu = nullptr;
  touchHLE_Mem *mem = nullptr;
  std::uint64_t ticks_remaining;
  uint32_t halting_svc;
  // Passed to touchHLE_cpu_try_leaf_call(). Null when that is disabled.
  void *host_env = nullptr;
  // The dynarmic page table, when direct memory access is in use. Every
  // non-null entry holds the base of the contiguous guest address space
  // (absolute_offset_page_table is always enabled by the wrapper); null
  // entries mark the guarded null segment. This lets the callbacks below
  // service memory accesses directly from C++ instead of crossing the FFI
  // boundary into Rust on every access.
  const std::array<std::uint8_t *, Dynarmic::A32::UserConfig::NUM_PAGE_TABLE_ENTRIES>
      *page_table = nullptr;

  // Returns a host pointer for direct access to [vaddr, vaddr + size) when
  // that is safe, or nullptr when the access must go through the normal
  // Rust-side memory path. Direct access is safe when a page table is
  // installed, the guest page is not part of the guarded null segment, and
  // the access stays within a single 4 KiB page. If `alignment` is non-zero,
  // the guest address must additionally be naturally aligned; this is
  // required for host compare-and-swap instructions on AArch64 (unaligned
  // exclusive accesses are UNPREDICTABLE on real ARMv7 hardware, so no
  // well-behaved guest ever hits that case, but we do not want a buggy guest
  // to turn into a host SIGBUS either).
  //
  // This mirrors what the Rust-side Mem::read/Mem::write do for non-null
  // pages: a plain unaligned load/store on the flat guest mapping. On every
  // supported platform (Linux, Android, macOS, iOS, Windows with lazy
  // commit) the whole guest mapping is host-accessible by the time the CPU
  // runs, so no additional protection check is needed.
  std::uint8_t *direct_ptr(VAddr vaddr, size_t size, size_t alignment = 0) {
    if (page_table == nullptr) {
      return nullptr;
    }
    const size_t offset_in_page = vaddr & 0xFFF;
    if (offset_in_page > 0x1000 - size) {
      // Straddles a page boundary: the two halves may be mapped
      // differently, so let the normal path handle it.
      return nullptr;
    }
    if (alignment != 0 && (vaddr & (alignment - 1)) != 0) {
      return nullptr;
    }
    std::uint8_t *entry = (*page_table)[vaddr >> 12];
    if (entry == nullptr) {
      return nullptr;
    }
    return entry + vaddr;
  }
  // Start address of the instruction that most recently raised an
  // UndefinedInstruction/Breakpoint exception. Dynarmic's RaiseException()
  // leaves the guest PC pointing *after* the faulting instruction (start +
  // 2 or + 4 depending on whether it was a 16-bit or 32-bit Thumb
  // encoding), so the Rust side cannot reliably recover the fault address or
  // the instruction length from the register file alone. See
  // `touchHLE_DynarmicWrapper_last_exception_pc`.
  std::uint32_t last_exception_pc = 0;

private:
  std::uint8_t MemoryRead8(VAddr vaddr) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 1)) {
      return *ptr;
    }
    bool error;
    auto value = touchHLE_cpu_read_u8(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint16_t MemoryRead16(VAddr vaddr) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 2)) {
      std::uint16_t value;
      std::memcpy(&value, ptr, 2);
      return value;
    }
    bool error;
    auto value = touchHLE_cpu_read_u16(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint32_t MemoryRead32(VAddr vaddr) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 4)) {
      std::uint32_t value;
      std::memcpy(&value, ptr, 4);
      return value;
    }
    bool error;
    auto value = touchHLE_cpu_read_u32(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint64_t MemoryRead64(VAddr vaddr) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 8)) {
      std::uint64_t value;
      std::memcpy(&value, ptr, 8);
      return value;
    }
    bool error;
    auto value = touchHLE_cpu_read_u64(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }

  bool PreCodeReadHook(bool thumb, VAddr pc,
                       Dynarmic::A32::IREmitter &ir) override {
    // Dynarmic normally translates up to the next control transfer. A run of
    // zero halfwords is valid Thumb (LSLS r0, r0, #0) and can span megabytes.
    // End the block at an instruction boundary so IR memory and the latency
    // of checking the emulated thread's tick budget stay bounded.
    if (ir.block.CycleCount() >= 256) {
      ir.SetTerm(Dynarmic::IR::Term::LinkBlock{ir.current_location});
      return false;
    }
    if (thumb) {
      return true;
    }

    // Dynarmic delegates privileged A32 instructions to an interpreter.
    // Its arm64 backend asserts while compiling that terminal, before any
    // interpreter callback. Implement their user-mode behaviour here.
    // https://github.com/KlugKlugTG/dynarmic/blob/03aaaecf7f90789fe2418ac34444e623bfa4f5c2/src/dynarmic/frontend/A32/decoder/arm.inc
    // https://github.com/qemu/qemu/blob/master/target/arm/tcg/translate.c
    const auto instruction = MemoryReadCode(pc);
    if (!instruction) {
      return true; // Let Dynarmic raise the normal instruction fetch fault.
    }
    const auto op = *instruction;
    const bool cps = (op & 0xfff1fe20) == 0xf1000000;
    const bool rfe = (op & 0xfe50ffff) == 0xf8100a00;
    // Block transfers with the S bit set include LDM/STM of the user
    // register bank, exception return and SRS (unconditional encoding).
    const bool privileged_transfer = (op & 0x0e400000) == 0x08400000;
    if (!cps && !rfe && !privileged_transfer) {
      return true;
    }

    // Start a fresh block so a preceding instruction's predicate cannot
    // apply to this one, or vice versa.
    if (ir.block.CycleCount() != 0) {
      ir.SetTerm(Dynarmic::IR::Term::LinkBlock{ir.current_location});
      return false;
    }
    const auto next = ir.current_location.AdvancePC(4);
    ir.block.CycleCount() = 1;
    if (cps) {
      // CPS has no effect in user mode.
      ir.SetTerm(Dynarmic::IR::Term::LinkBlock{next});
    } else {
      const auto cond = op >> 28;
      if (cond < 0xe) {
        ir.block.SetCondition(static_cast<Dynarmic::IR::Cond>(cond));
        ir.block.SetConditionFailedLocation(next);
        ir.block.ConditionFailedCycleCount() = 1;
      }
      ir.UpdateUpperLocationDescriptor();
      ir.BranchWritePC(ir.Imm32(next.PC()));
      ir.ExceptionRaised(Dynarmic::A32::Exception::UndefinedInstruction);
      ir.SetTerm(Dynarmic::IR::Term::CheckHalt{
          Dynarmic::IR::Term::ReturnToDispatch{}});
    }
    ir.current_location = next;
    return false;
  }

  std::optional<std::uint32_t> MemoryReadCode(VAddr vaddr) override {
    // Code reads are always 4-byte aligned per the UserCallbacks contract,
    // and they are by far the most frequent callback during block
    // compilation, so they benefit the most from the direct path.
    if (std::uint8_t *ptr = direct_ptr(vaddr, 4, 4)) {
      std::uint32_t value;
      std::memcpy(&value, ptr, 4);
      return value;
    }
    bool error;
    auto value = touchHLE_cpu_read_u32(mem, vaddr, &error);
    if (error) {
      return std::nullopt;
    } else {
      return value;
    }
  }

  void MemoryWrite8(VAddr vaddr, std::uint8_t value) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 1)) {
      *ptr = value;
      return;
    }
    if (touchHLE_cpu_write_u8(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite16(VAddr vaddr, std::uint16_t value) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 2)) {
      std::memcpy(ptr, &value, 2);
      return;
    }
    if (touchHLE_cpu_write_u16(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite32(VAddr vaddr, std::uint32_t value) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 4)) {
      std::memcpy(ptr, &value, 4);
      return;
    }
    if (touchHLE_cpu_write_u32(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite64(VAddr vaddr, std::uint64_t value) override {
    if (std::uint8_t *ptr = direct_ptr(vaddr, 8)) {
      std::memcpy(ptr, &value, 8);
      return;
    }
    if (touchHLE_cpu_write_u64(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }

  // Exclusive (LDREX/STREX) accesses are the most expensive callback traffic
  // on the AArch64 backend: dynarmic has no fastmem support for them there,
  // so every guest atomic (ObjC retain/release, pthread mutexes, atomic
  // refcounts in general) paid two FFI crossings into Rust, each wrapped in a
  // panic guard. When the address is directly mapped we perform the load and
  // the compare-and-swap in host code instead. This is strictly stronger than
  // the previous read-then-write implementation (which had no atomicity at
  // all) and does not change the exclusive-grant logic, which stays in
  // dynarmic's ExclusiveMonitor.
  bool MemoryWriteExclusive8(VAddr addr, std::uint8_t value,
                             std::uint8_t expected) override {
    if (std::uint8_t *ptr = direct_ptr(addr, 1, 1)) {
      std::uint8_t old = expected;
#if defined(_MSC_VER) && !defined(__clang__)
      return _InterlockedCompareExchange8(
                 reinterpret_cast<volatile char *>(ptr),
                 static_cast<char>(value),
                 static_cast<char>(expected)) == static_cast<char>(expected);
#else
      return __atomic_compare_exchange_n(ptr, &old, value, false,
                                         __ATOMIC_RELAXED, __ATOMIC_RELAXED);
#endif
    }
    if (MemoryRead8(addr) != expected) {
      return false;
    }
    MemoryWrite8(addr, value);
    return true;
  }
  bool MemoryWriteExclusive16(VAddr addr, std::uint16_t value,
                              std::uint16_t expected) override {
    if (std::uint8_t *ptr = direct_ptr(addr, 2, 2)) {
      std::uint16_t old = expected;
#if defined(_MSC_VER) && !defined(__clang__)
      return _InterlockedCompareExchange16(
                 reinterpret_cast<volatile short *>(ptr),
                 static_cast<short>(value),
                 static_cast<short>(expected)) == static_cast<short>(expected);
#else
      return __atomic_compare_exchange_n(
          reinterpret_cast<std::uint16_t *>(ptr), &old, value, false,
          __ATOMIC_RELAXED, __ATOMIC_RELAXED);
#endif
    }
    if (MemoryRead16(addr) != expected) {
      return false;
    }
    MemoryWrite16(addr, value);
    return true;
  }
  bool MemoryWriteExclusive32(VAddr addr, std::uint32_t value,
                              std::uint32_t expected) override {
    if (std::uint8_t *ptr = direct_ptr(addr, 4, 4)) {
      std::uint32_t old = expected;
#if defined(_MSC_VER) && !defined(__clang__)
      return _InterlockedCompareExchange(
                 reinterpret_cast<volatile long *>(ptr), static_cast<long>(value),
                 static_cast<long>(expected)) == static_cast<long>(expected);
#else
      return __atomic_compare_exchange_n(
          reinterpret_cast<std::uint32_t *>(ptr), &old, value, false,
          __ATOMIC_RELAXED, __ATOMIC_RELAXED);
#endif
    }
    if (MemoryRead32(addr) != expected) {
      return false;
    }
    MemoryWrite32(addr, value);
    return true;
  }
  bool MemoryWriteExclusive64(VAddr addr, std::uint64_t value,
                              std::uint64_t expected) override {
    if (std::uint8_t *ptr = direct_ptr(addr, 8, 8)) {
      std::uint64_t old = expected;
#if defined(_MSC_VER) && !defined(__clang__)
      return _InterlockedCompareExchange64(
                 reinterpret_cast<volatile __int64 *>(ptr),
                 static_cast<__int64>(value), static_cast<__int64>(expected)) ==
             static_cast<__int64>(expected);
#else
      return __atomic_compare_exchange_n(
          reinterpret_cast<std::uint64_t *>(ptr), &old, value, false,
          __ATOMIC_RELAXED, __ATOMIC_RELAXED);
#endif
    }
    if (MemoryRead64(addr) != expected) {
      return false;
    }
    MemoryWrite64(addr, value);
    return true;
  }

  void InterpreterFallback(std::uint32_t pc, size_t) override {
    // Backends with an interpreter callback stop at the unhandled opcode.
    // Match Dynarmic's normal exception PC convention for the debugger.
    const bool thumb16 = (cpu->Cpsr() & 0x20) && MemoryRead16(pc) < 0xe800;
    cpu->Regs()[15] = pc + (thumb16 ? 2 : 4);
    ExceptionRaised(pc, Dynarmic::A32::Exception::UndefinedInstruction);
  }
  bool try_leaf_call(std::uint32_t svc) {
#if defined(__aarch64__) && (defined(__GNUC__) || defined(__clang__))
    // The arm64 backend runs callbacks with the guest's FPCR. Host code
    // expects the default rounding and denormal modes (x86-64 already
    // switches MXCSR around callbacks).
    std::uint64_t fpcr;
    __asm__ volatile("mrs %0, fpcr" : "=r"(fpcr));
    if (fpcr != 0) {
      __asm__ volatile("msr fpcr, %0" : : "r"(std::uint64_t{0}));
    }
    const bool done = touchHLE_cpu_try_leaf_call(host_env, svc);
    if (fpcr != 0) {
      __asm__ volatile("msr fpcr, %0" : : "r"(fpcr));
    }
    return done;
#else
    return touchHLE_cpu_try_leaf_call(host_env, svc);
#endif
  }
  void CallSVC(std::uint32_t svc) override {
    // The registers and PC have been written back to the JIT state at this
    // point, and the code after an SVC reloads them, so returning without a
    // halt continues at whatever state the call left behind.
    if (host_env != nullptr && try_leaf_call(svc)) {
      return;
    }
    halting_svc = svc;
    cpu->HaltExecution(HaltReasonSvc);
  }
  void ExceptionRaised(VAddr pc, Dynarmic::A32::Exception exception) override {
    // MemoryReadCode returned nullopt
    if (exception == Dynarmic::A32::Exception::NoExecuteFault) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    } else if (exception == Dynarmic::A32::Exception::UndefinedInstruction) {
      last_exception_pc = pc;
      cpu->HaltExecution(HaltReasonUndefinedInstruction);
    } else if (exception == Dynarmic::A32::Exception::Breakpoint) {
      last_exception_pc = pc;
      cpu->HaltExecution(HaltReasonBreakpoint);
    } else if (exception == Dynarmic::A32::Exception::Yield ||
               exception == Dynarmic::A32::Exception::WaitForEvent ||
               exception == Dynarmic::A32::Exception::WaitForInterrupt ||
               exception == Dynarmic::A32::Exception::SendEvent ||
               exception == Dynarmic::A32::Exception::SendEventLocal ||
               exception == Dynarmic::A32::Exception::PreloadData ||
               exception == Dynarmic::A32::Exception::PreloadDataWithIntentToWrite ||
               exception == Dynarmic::A32::Exception::PreloadInstruction ||
               exception == Dynarmic::A32::Exception::UnpredictableInstruction ||
               exception == Dynarmic::A32::Exception::DecodeError) {
      // Hint instructions (WFE/WFI/YIELD/SEV/PLD): on real hardware these
      // are no-ops or low-power hints, and dynarmic has already advanced the
      // PC past the instruction, so just continue execution without halting.
      // Aborting here (as we used to) killed apps like N.O.V.A. 3 with an
      // unexplained SIGABRT when guest code ran these hints in a spin loop.
    } else {
      // UnpredictableInstruction / DecodeError / anything else: treat exactly
      // like an undefined instruction so the Rust-side graceful bypass
      // (fake return to LR / skip instruction) can handle it instead of
      // aborting the whole host process.
      std::fprintf(stderr, "ExceptionRaised: unexpected exception %u at %x\n",
                   unsigned(exception), pc);
      last_exception_pc = pc;
      cpu->HaltExecution(HaltReasonUndefinedInstruction);
    }
  }
  void AddTicks(std::uint64_t ticks) override {
    if (ticks > ticks_remaining) {
      ticks_remaining = 0;
      return;
    }
    ticks_remaining -= ticks;
  }
  std::uint64_t GetTicksRemaining() override { return ticks_remaining; }
};

// Implements the Dynarmic A32 coprocessor interface by ignoring every
// operation (reads return 0, writes are discarded). Registered for all 16
// coprocessor numbers: any MRC/MCR/LDC/STC the decoders route to a
// coprocessor must get an answer. Without a registration, the AArch64
// emitter hits its `ASSERT_FALSE("Should raise coproc exception here")`
// during block compilation and terminates the whole host process
// (SIGABRT seen in Asphalt 8 1.2.0 on a Samsung Galaxy S25).
class ArmDynarmicIgnoredCoprocessor : public Dynarmic::A32::Coprocessor {
  static std::uint64_t Ignore(void *, std::uint32_t, std::uint32_t) {
    return 0;
  }

  static Callback CallbackForIgnoredOperation() {
    return Callback{&Ignore, std::nullopt};
  }

public:
  using CoprocReg = Dynarmic::A32::CoprocReg;

  CallbackOrAccessOneWord CompileSendOneWord(bool, unsigned, CoprocReg,
                                             CoprocReg, unsigned) override {
    return CallbackForIgnoredOperation();
  }

  std::optional<Callback> CompileInternalOperation(bool, unsigned, CoprocReg,
                                                   CoprocReg, CoprocReg,
                                                   unsigned) override {
    return CallbackForIgnoredOperation();
  }

  CallbackOrAccessTwoWords CompileSendTwoWords(bool, unsigned, CoprocReg) override {
    return CallbackForIgnoredOperation();
  }

  CallbackOrAccessOneWord CompileGetOneWord(bool, unsigned, CoprocReg,
                                            CoprocReg, unsigned) override {
    return CallbackForIgnoredOperation();
  }

  CallbackOrAccessTwoWords CompileGetTwoWords(bool, unsigned, CoprocReg) override {
    return CallbackForIgnoredOperation();
  }

  std::optional<Callback> CompileLoadWords(bool, bool, CoprocReg,
                                           std::optional<std::uint8_t>) override {
    return CallbackForIgnoredOperation();
  }

  std::optional<Callback> CompileStoreWords(bool, bool, CoprocReg,
                                            std::optional<std::uint8_t>) override {
    return CallbackForIgnoredOperation();
  }
};

// CP15 is the system control coprocessor. On iPhone OS, the only CP15 register
// user-mode code reads is c13/c0/3 (TPIDRURO, the read-only thread ID
// register): libSystem keeps the current thread's thread-specific data array
// there, and code built against it (Unity's IL2CPP runtime, for one) inlines
// `pthread_getspecific` as `mrc p15, 0, rX, c13, c0, 3` plus a load. Reading it
// from a host-owned word that is updated on every guest thread switch gives
// each thread its own TSD array, as on a real device. Everything else is
// ignored like on the other coprocessors.
class ArmDynarmicCP15 final : public ArmDynarmicIgnoredCoprocessor {
  std::uint32_t *tpidruro;

public:
  explicit ArmDynarmicCP15(std::uint32_t *tpidruro) : tpidruro(tpidruro) {}

  CallbackOrAccessOneWord CompileGetOneWord(bool two, unsigned opc1,
                                            CoprocReg CRn, CoprocReg CRm,
                                            unsigned opc2) override {
    if (!two && opc1 == 0 && CRn == CoprocReg::C13 && CRm == CoprocReg::C0 &&
        opc2 == 3) {
      return tpidruro;
    }
    return ArmDynarmicIgnoredCoprocessor::CompileGetOneWord(two, opc1, CRn, CRm,
                                                            opc2);
  }
};

class DynarmicWrapper {
  Environment env;
  // Value of the CP15 TPIDRURO register, see ArmDynarmicCP15. Compiled guest
  // code reads it through a pointer, so it must stay at a fixed address.
  std::uint32_t tpidruro = 0;
  std::unique_ptr<Dynarmic::A32::Jit> cpu;
  std::unique_ptr<Dynarmic::ExclusiveMonitor> mon;
  std::array<std::uint8_t *, Dynarmic::A32::UserConfig::NUM_PAGE_TABLE_ENTRIES>
      page_table;

public:
  DynarmicWrapper(void *direct_memory_access_ptr, size_t null_page_count,
                  bool fastmem_enabled) {
    Dynarmic::A32::UserConfig user_config;
    user_config.callbacks = &env;
    for (size_t cp = 0; cp < 16; ++cp) {
      user_config.coprocessors[cp] =
          std::make_shared<ArmDynarmicIgnoredCoprocessor>();
    }
    user_config.coprocessors[15] = std::make_shared<ArmDynarmicCP15>(&tpidruro);
    mon = std::make_unique<Dynarmic::ExclusiveMonitor>(1);
    user_config.global_monitor = mon.get();
    // PERF: opt into dynarmic's "unsafe" optimizations. Only the
    // floating-point / codegen ones are enabled: the worst they can do is
    // produce slightly different FP edge-case results (NaN payloads, rounding
    // of FRECPE/FRSQRTE estimates, NEON rounding-mode changes being ignored),
    // which no real iPhone OS game depends on. In return the emitted guest
    // code drops per-instruction FPCR/NaN bookkeeping, which is a significant
    // speedup for VFP/NEON-heavy game code on both x86-64 and AArch64 hosts.
    //
    // Unsafe_IgnoreGlobalMonitor is deliberately NOT enabled: guest
    // applications use LDREX/STREX-based atomics across threads, and ignoring
    // the exclusive monitor would risk subtle synchronization breakage.
    user_config.unsafe_optimizations = true;
    user_config.optimizations =
        user_config.optimizations |
        Dynarmic::OptimizationFlag::Unsafe_UnfuseFMA |
        Dynarmic::OptimizationFlag::Unsafe_ReducedErrorFP |
        Dynarmic::OptimizationFlag::Unsafe_InaccurateNaN |
        Dynarmic::OptimizationFlag::Unsafe_IgnoreStandardFPCRValue;
#ifndef NDEBUG
    user_config.check_halt_on_memory_access = true;
#endif
    user_config.always_little_endian = true;
    // The E bit of the guest CPSR can only be set by SETEND, which the
    // CPUs that ran iOS 7+ (Apple A7 and later, where touchHLE apps run) do
    // not implement; guest code can therefore never switch to big-endian
    // accesses. Asserting little-endian statically lets dynarmic skip the
    // runtime endianness handling on the memory paths.
    if (direct_memory_access_ptr) {
      // Allow fast accesses to all pages other than the null page, which will
      // fall back to a memory callback, which will then abort execution.
      // TODO: Eventually we should use dynarmic's true fastmem mode, but that
      // requires using mmap/mprotect/etc on the host OS so we can still catch
      // null pointer accesses.
      page_table.fill((std::uint8_t *)direct_memory_access_ptr);
      // Note that the null page size is also defined in src/mem.rs.
      static_assert(1 << Dynarmic::A32::UserConfig::PAGE_BITS == 0x1000);

      if (null_page_count > page_table.size()) {
        printf("Too many null pages, %zu requested but maximum is %zu.",
               null_page_count, page_table.size());
        abort();
      }
      for (size_t i = 0; i < null_page_count; i++) {
        page_table[i] = nullptr;
      }
      user_config.page_table = &page_table;
      user_config.absolute_offset_page_table = true;
      // Enable the C++-side fast paths in the callbacks above.
      env.page_table = &page_table;
      if (fastmem_enabled) {
        user_config.fastmem_pointer =
            reinterpret_cast<std::uintptr_t>(direct_memory_access_ptr);
        // LDREX/STREX compiled inline against the fastmem mapping (host
        // cmpxchg on x64, accurate because the inline path still goes through
        // the exclusive monitor's address/value tracking). The arm64 backend
        // ignores this flag, so it is harmless to set unconditionally.
        user_config.fastmem_exclusive_access = true;
      }
    }
    cpu = std::make_unique<Dynarmic::A32::Jit>(user_config);
    env.cpu = cpu.get();
  }

  const std::uint32_t *regs() const { return &cpu->Regs().front(); }
  std::uint32_t *regs() { return &cpu->Regs().front(); }
  const std::uint32_t *extregs() const { return &cpu->ExtRegs().front(); }
  std::uint32_t *extregs() { return &cpu->ExtRegs().front(); }

  std::uint32_t cpsr() const { return cpu->Cpsr(); }
  void set_cpsr(std::uint32_t cpsr) { cpu->SetCpsr(cpsr); }
  std::uint32_t fpscr() const { return cpu->Fpscr(); }
  void set_fpscr(std::uint32_t fpscr) { cpu->SetFpscr(fpscr); }
  void set_tpidruro(std::uint32_t value) { tpidruro = value; }


  std::uint32_t last_exception_pc() const { return env.last_exception_pc; }

  void invalidate_cache_range(VAddr start, std::uint32_t size) {
    cpu->InvalidateCacheRange(start, size);
  }

  void swap_context(touchHLE_DynarmicContext *context) {
    // All guest threads share one emulated core. XNU clears its local
    // exclusive monitor when switching threads (CLREX), so an interrupted
    // LDREX/STREX sequence cannot commit on behalf of a different thread.
    cpu->ClearExclusiveState();
    touchHLE_DynarmicContext tmp = {cpu->Regs(), cpu->ExtRegs(), cpu->Cpsr(),
                                    cpu->Fpscr()};
    cpu->Regs() = context->regs;
    cpu->ExtRegs() = context->extregs;
    cpu->SetCpsr(context->cpsr);
    cpu->SetFpscr(context->fpscr);
    *context = tmp;
  }

  std::int32_t run_or_step(touchHLE_Mem *mem, std::uint64_t *ticks,
                           void *host_env) {
    env.mem = mem;
    env.host_env = host_env;
    Dynarmic::HaltReason hr;
    if (ticks) {
      env.ticks_remaining = *ticks;
      hr = cpu->Run();
    } else {
      hr = cpu->Step();
    }
    std::int32_t res;
    if ((!hr && ticks) || (hr == Dynarmic::HaltReason::Step && !ticks)) {
      res = -1;
    } else if (Dynarmic::Has(hr, Dynarmic::HaltReason::MemoryAbort)) {
      res = -2;
    } else if (Dynarmic::Has(hr, HaltReasonUndefinedInstruction)) {
      res = -3;
    } else if (Dynarmic::Has(hr, HaltReasonBreakpoint)) {
      res = -4;
    } else if (Dynarmic::Has(hr, HaltReasonSvc)) {
      res = std::int32_t(env.halting_svc);
    } else {
      printf("unhandled halt reason %u\n", unsigned(hr));
      abort();
    }
    env.mem = nullptr;
    if (ticks) {
      *ticks = env.ticks_remaining;
    }
    return res;
  }
};

extern "C" {

DynarmicWrapper *touchHLE_DynarmicWrapper_new(void *direct_memory_access_ptr,
                                              size_t null_page_count,
                                              bool fastmem_enabled) {
  return new DynarmicWrapper(direct_memory_access_ptr, null_page_count,
                             fastmem_enabled);
}
void touchHLE_DynarmicWrapper_delete(DynarmicWrapper *cpu) { delete cpu; }

const std::uint32_t *
touchHLE_DynarmicWrapper_regs_const(const DynarmicWrapper *cpu) {
  return cpu->regs();
}
std::uint32_t *touchHLE_DynarmicWrapper_regs_mut(DynarmicWrapper *cpu) {
  return cpu->regs();
}
const std::uint32_t *
touchHLE_DynarmicWrapper_extregs_const(const DynarmicWrapper *cpu) {
  return cpu->extregs();
}
std::uint32_t *touchHLE_DynarmicWrapper_extregs_mut(DynarmicWrapper *cpu) {
  return cpu->extregs();
}

std::uint32_t touchHLE_DynarmicWrapper_cpsr(const DynarmicWrapper *cpu) {
  return cpu->cpsr();
}
void touchHLE_DynarmicWrapper_set_cpsr(DynarmicWrapper *cpu,
                                       std::uint32_t cpsr) {
  cpu->set_cpsr(cpsr);
}
std::uint32_t touchHLE_DynarmicWrapper_fpscr(const DynarmicWrapper *cpu) {
  return cpu->fpscr();
}
void touchHLE_DynarmicWrapper_set_fpscr(DynarmicWrapper *cpu,
                                        std::uint32_t fpscr) {
  cpu->set_fpscr(fpscr);
}
void touchHLE_DynarmicWrapper_set_tpidruro(DynarmicWrapper *cpu,
                                           std::uint32_t value) {
  cpu->set_tpidruro(value);
}



std::uint32_t
touchHLE_DynarmicWrapper_last_exception_pc(const DynarmicWrapper *cpu) {
  return cpu->last_exception_pc();
}

void touchHLE_DynarmicWrapper_swap_context(DynarmicWrapper *cpu,
                                           touchHLE_DynarmicContext *context) {
  cpu->swap_context(context);
}

void touchHLE_DynarmicWrapper_invalidate_cache_range(DynarmicWrapper *cpu,
                                                     VAddr start,
                                                     std::uint32_t size) {
  cpu->invalidate_cache_range(start, size);
}

std::int32_t touchHLE_DynarmicWrapper_run_or_step(DynarmicWrapper *cpu,
                                                  touchHLE_Mem *mem,
                                                  std::uint64_t *ticks,
                                                  void *host_env) {
  // The guest can steer the emulated PC into data, and Dynarmic reports
  // anything it cannot compile by failing an assertion (see
  // externals/mcl/src/assert.cpp in the vendored copy, which throws instead of
  // calling std::terminate()). Catching it here keeps a bogus guest jump from
  // killing the host process: the emulator sees an UndefinedInstruction and
  // runs its usual trap diagnostics and recovery, which is also what produces
  // an actionable log line naming the fault.
  static std::atomic_bool reported = false;
  try {
    return cpu->run_or_step(mem, ticks, host_env);
  } catch (const std::exception &e) {
    if (!reported.exchange(true)) {
      std::fprintf(stderr,
                   "touchHLE: dynarmic raised while compiling guest code: %s\n",
                   e.what());
      std::fflush(stderr);
    }
    return -3; // UndefinedInstruction
  } catch (...) {
    if (!reported.exchange(true)) {
      std::fprintf(stderr,
                   "touchHLE: dynarmic raised an unknown exception while "
                   "compiling guest code\n");
      std::fflush(stderr);
    }
    return -3; // UndefinedInstruction
  }
}
}

} // namespace touchHLE::cpu
