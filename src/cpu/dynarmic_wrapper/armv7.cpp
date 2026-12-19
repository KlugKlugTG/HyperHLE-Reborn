/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include <unicorn/unicorn.h>
#include <array>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <utility>

extern "C" uint8_t *touchHLE_cpu_armv7_region(void *, uint32_t, uint32_t *,
                                            uint32_t *);

struct Context {
    std::array<uint32_t, 16> regs{};
    std::array<uint32_t, 64> extregs{};
    uint32_t cpsr = 0x10;
    uint32_t fpscr = 0;
};

namespace {
constexpr uint32_t thumb = 0x20;
constexpr uint32_t scratch = 0x20000000;
constexpr uint32_t clrex = 0xf57ff01f;
constexpr uint32_t end_address = 0; // PAGEZERO is never executable.

void check(uc_err error) {
    if (error != UC_ERR_OK) {
        std::fprintf(stderr, "ARMv7 CPU backend: %s\n", uc_strerror(error));
        std::abort();
    }
}

struct Cpu {
    uc_engine *uc = nullptr;
    void *attached_mem = nullptr;
    // Keep an identity that cannot be reused while this CPU is alive.
    const uint8_t *backing = nullptr;
    Context state;
    uint32_t tpidruro = 0;
    uint32_t cached_tls = 0;
    uint32_t instruction_pc = 0;
    uint32_t instruction_size = 0;
    uint64_t remaining = 0;
    int32_t result = -1;
    bool clear_exclusive = false;

    Cpu() {
        check(uc_open(UC_ARCH_ARM, UC_MODE_ARM, &uc));
        check(uc_ctl_set_cpu_model(uc, UC_CPU_ARM_CORTEX_A9));
        check(uc_ctl_set_tcg_buffer_size(uc, uint32_t(16 * 1024 * 1024)));
        check(uc_mem_map(uc, scratch, 0x1000, UC_PROT_READ | UC_PROT_EXEC));
        check(uc_mem_write(uc, scratch, &clrex, sizeof(clrex)));
        uint32_t fpexc = 0x40000000;
        check(uc_reg_write(uc, UC_ARM_REG_FPEXC, &fpexc));

        uc_hook hook;
        check(uc_hook_add(uc, &hook, UC_HOOK_CODE,
                          reinterpret_cast<void *>(trace), this, 1, 0));
        check(uc_hook_add(uc, &hook, UC_HOOK_INTR,
                          reinterpret_cast<void *>(interrupt), this, 1, 0));
    }
    ~Cpu() { uc_close(uc); }

    static void trace(uc_engine *, uint64_t pc, uint32_t size, void *data) {
        auto &cpu = *static_cast<Cpu *>(data);
        cpu.instruction_pc = static_cast<uint32_t>(pc);
        cpu.instruction_size = size;
        if (cpu.remaining > 0) {
            --cpu.remaining;
        }
    }

    static void interrupt(uc_engine *uc, uint32_t number, void *data) {
        auto &cpu = *static_cast<Cpu *>(data);
        // ARM exception numbers from Unicorn's qemu/target/arm/cpu.h.
        if (number == 2) { // SVC
            uint32_t opcode = 0;
            check(uc_mem_read(uc, cpu.instruction_pc, &opcode,
                              cpu.instruction_size));
            cpu.result = opcode & (cpu.instruction_size == 2 ? 0xff : 0xffffff);
        } else {
            // BKPT may arrive as EXCP_BKPT or a prefetch abort.
            uint32_t opcode = 0;
            const auto err = uc_mem_read(uc, cpu.instruction_pc, &opcode,
                                         cpu.instruction_size);
            const bool breakpoint = err == UC_ERR_OK &&
                (cpu.instruction_size == 2 ? (opcode & 0xff00) == 0xbe00
                                         : (opcode & 0x0ff000f0) == 0x01200070);
            cpu.result = breakpoint ? -4 : -3;
        }
        check(uc_emu_stop(uc));
    }

    void transfer(bool write) {
        // CPSR selects the bank before restoring SP/LR. Transfer the PC
        // separately via uc_emu_start, which also handles its Thumb bit.
        constexpr int count = 15 + 32 + 2;
        int registers[count] = {UC_ARM_REG_CPSR, UC_ARM_REG_FPSCR};
        void *values[count] = {&state.cpsr, &state.fpscr};
        for (int i = 0; i < 15; ++i) {
            registers[2 + i] = i == 13 ? UC_ARM_REG_SP :
                               i == 14 ? UC_ARM_REG_LR : UC_ARM_REG_R0 + i;
            values[2 + i] = &state.regs[i];
        }
        std::array<uint64_t, 32> d{};
        for (int i = 0; i < 32; ++i) {
            d[i] = state.extregs[i * 2] | (uint64_t(state.extregs[i * 2 + 1]) << 32);
            registers[17 + i] = UC_ARM_REG_D0 + i;
            values[17 + i] = &d[i];
        }
        if (write) {
            check(uc_reg_write_batch(uc, registers, values, count));
        } else {
            check(uc_reg_read_batch(uc, registers, values, count));
            check(uc_reg_read(uc, UC_ARM_REG_PC, &state.regs[15]));
            for (int i = 0; i < 32; ++i) {
                state.extregs[i * 2] = static_cast<uint32_t>(d[i]);
                state.extregs[i * 2 + 1] = static_cast<uint32_t>(d[i] >> 32);
            }
        }
    }

    int32_t run(void *mem, uint64_t *ticks) {
        if (ticks && *ticks == 0) {
            return -1;
        }
        uint32_t base, size;
        const auto *identity = touchHLE_cpu_armv7_region(mem, 0, &base, &size);
        if (!attached_mem) {
            for (uint32_t region = 0; region < 3; ++region) {
                auto *ptr = touchHLE_cpu_armv7_region(mem, region, &base, &size);
                check(uc_mem_map_ptr(uc, base, size, UC_PROT_ALL, ptr));
            }
            attached_mem = mem;
            backing = identity;
        } else if (mem != attached_mem || identity != backing) {
            std::abort();
        }
        if (clear_exclusive) {
            check(uc_emu_start(uc, scratch, scratch + sizeof(clrex), 0, 1));
            clear_exclusive = false;
        }
        if (cached_tls != tpidruro) {
            uc_arm_cp_reg tls = {15, 0, 0, 13, 0, 0, 3, tpidruro};
            check(uc_reg_write(uc, UC_ARM_REG_CP_REG, &tls));
            cached_tls = tpidruro;
        }
        state.cpsr = (state.cpsr & ~uint32_t(0x1f)) | 0x10;
        transfer(true);
        result = -1;
        remaining = ticks ? *ticks : 1;
        instruction_pc = state.regs[15];
        const size_t count = remaining > std::numeric_limits<size_t>::max()
            ? std::numeric_limits<size_t>::max() : static_cast<size_t>(remaining);
        const uc_err error = uc_emu_start(
            uc, state.regs[15] | ((state.cpsr & thumb) ? 1 : 0), end_address, 0, count);
        transfer(false);
        if (result >= 0) {
            state.regs[15] = instruction_pc + instruction_size;
        } else if (result == -1) {
            switch (error) {
                case UC_ERR_OK:
                    if (state.regs[15] == end_address) result = -2;
                    break;
                case UC_ERR_INSN_INVALID: result = -3; break;
                default: result = -2; break;
            }
        }
        if (ticks) {
            *ticks = remaining;
        }
        return result;
    }
};
}

extern "C" {
Cpu *touchHLE_DynarmicWrapper_new(void *, size_t, bool) { return new Cpu; }
void touchHLE_DynarmicWrapper_delete(Cpu *cpu) { delete cpu; }
uint32_t *touchHLE_DynarmicWrapper_regs_mut(Cpu *cpu) { return cpu->state.regs.data(); }
uint32_t *touchHLE_DynarmicWrapper_extregs_mut(Cpu *cpu) { return cpu->state.extregs.data(); }
uint32_t touchHLE_DynarmicWrapper_cpsr(const Cpu *cpu) { return cpu->state.cpsr; }
void touchHLE_DynarmicWrapper_set_cpsr(Cpu *cpu, uint32_t value) { cpu->state.cpsr = value; }
uint32_t touchHLE_DynarmicWrapper_fpscr(const Cpu *cpu) { return cpu->state.fpscr; }
void touchHLE_DynarmicWrapper_set_fpscr(Cpu *cpu, uint32_t value) { cpu->state.fpscr = value; }
void touchHLE_DynarmicWrapper_set_tpidruro(Cpu *cpu, uint32_t value) { cpu->tpidruro = value; }
uint32_t touchHLE_DynarmicWrapper_last_exception_pc(const Cpu *cpu) {
    return cpu->instruction_pc;
}
void touchHLE_DynarmicWrapper_swap_context(Cpu *cpu, Context *context) {
    std::swap(cpu->state, *context);
    cpu->clear_exclusive = true;
}
void touchHLE_DynarmicWrapper_invalidate_cache_range(Cpu *cpu, uint32_t start, uint32_t size) {
    if (size != 0) {
        check(uc_ctl_remove_cache(cpu->uc, uint64_t(start), uint64_t(start) + size));
    }
}
int32_t touchHLE_DynarmicWrapper_run_or_step(Cpu *cpu, void *mem, uint64_t *ticks) {
    return cpu->run(mem, ticks);
}
}
