/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>

extern void sys_icache_invalidate(void *start, size_t len);

// The common-3.0 SDK lacks generated Mach MIG declarations.
extern uint32_t mach_task_self_;
extern int vm_allocate(uint32_t task, uint32_t *address, uint32_t size,
                       int flags);
extern int vm_deallocate(uint32_t task, uint32_t address, uint32_t size);
extern int mach_make_memory_entry_64(uint32_t task, uint64_t *size,
                                     uint64_t offset, int permission,
                                     uint32_t *entry, uint32_t parent);
extern int mach_port_deallocate(uint32_t task, uint32_t name);
extern int mach_port_type(uint32_t task, uint32_t name, uint32_t *type);
extern int vm_map(uint32_t task, uint32_t *address, uint32_t size,
                  uint32_t mask, int flags, uint32_t entry, uint32_t offset,
                  int copy, int protection, int max_protection,
                  int inheritance);
extern const void *_dyld_get_image_header(uint32_t index);
extern int vm_remap(uint32_t task, uint32_t *address, uint32_t size,
                    uint32_t mask, int flags, uint32_t source_task,
                    uint32_t source, int copy, int *protection,
                    int *max_protection, int inheritance);

// Apple requires this after writing instructions and before executing them:
// https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/sys_icache_invalidate.3.html
int test_sys_icache_invalidate(void) {
  const size_t page = 4096;
  uint32_t *code = mmap(NULL, page, PROT_READ | PROT_WRITE | PROT_EXEC,
                        MAP_PRIVATE | MAP_ANON, -1, 0);
  if (code == MAP_FAILED)
    return -1;
  // ARM (not Thumb): MOV r0, #1; BX lr.
  code[0] = 0xe3a00001;
  code[1] = 0xe12fff1e;
  sys_icache_invalidate(code, 2 * sizeof(*code));
  int (*function)(void) = (int (*)(void))code;
  int result = 0;
  if (function() != 1) {
    result = -2;
    goto cleanup;
  }
  code[0] = 0xe3a00002;
  sys_icache_invalidate(code, 2 * sizeof(*code));
  if (function() != 2)
    result = -3;
cleanup:
  if (munmap(code, page) && result == 0)
    result = -4;
  return result;
}

// Mono uses fixed vm_remap to keep code and data one page apart. Executing
// this position-independent code also verifies that allocating more memory
// cannot overwrite the remapped page or its neighboring data.
// https://github.com/apple-oss-distributions/xnu/blob/xnu-2050.18.24/osfmk/vm/vm_user.c
// https://github.com/mono/mono/blob/mono-3.4.0/mono/mini/aot-runtime.c
int test_vm_remap_fixed_code_page(void) {
  const uint32_t page = 4096;
  uint32_t template = 0, pair = 0, scratch = 0;
  int result = 0;
  if (vm_allocate(mach_task_self_, &template, page, 1))
    return -1;
  if (vm_allocate(mach_task_self_, &pair, 2 * page, 1)) {
    result = -2;
    goto cleanup;
  }
  uint32_t *instructions = (uint32_t *)template;
  instructions[0] = 0xe1a0000f; // MOV r0, pc.
  instructions[1] = 0xe2400a01; // SUB r0, r0, #4096.
  instructions[2] = 0xe5900038; // LDR r0, [r0, #56].
  instructions[3] = 0xe12fff1e; // BX lr.
  sys_icache_invalidate(instructions, 4 * sizeof(*instructions));
  ((uint32_t *)pair)[16] = 42;
  uint32_t target = pair + page;
  if (vm_deallocate(mach_task_self_, target, page)) {
    result = -3;
    goto cleanup;
  }
  int protection = 0, max_protection = 0;
  if (vm_remap(mach_task_self_, &target, page, 0, 0, mach_task_self_, template,
               0, &protection, &max_protection, 0)) {
    result = -4;
    goto cleanup;
  }
  if (target != pair + page) {
    vm_deallocate(mach_task_self_, target, page);
    result = -5;
    goto cleanup;
  }
  if (vm_allocate(mach_task_self_, &scratch, 2 * page, 1)) {
    result = -6;
    goto cleanup;
  }
  for (uint32_t i = 0; i < 2 * page / sizeof(uint32_t); i++)
    ((uint32_t *)scratch)[i] = 0;
  int (*function)(void) = (int (*)(void))target;
  if (function() != 42) {
    result = -7;
    goto cleanup;
  }
  ((uint32_t *)pair)[16] = 73;
  if (function() != 73) {
    result = -8;
    goto cleanup;
  }
  uint32_t collision = pair;
  if (vm_remap(mach_task_self_, &collision, page, 0, 0, mach_task_self_,
               template, 0, &protection, &max_protection, 0) != 3 ||
      collision != pair || function() != 73)
    result = -9;
cleanup:
  if (scratch)
    vm_deallocate(mach_task_self_, scratch, 2 * page);
  if (pair) {
    vm_deallocate(mach_task_self_, pair + page, page);
    vm_deallocate(mach_task_self_, pair, page);
  }
  vm_deallocate(mach_task_self_, template, page);
  return result;
}

// Map a Mach-O header and its load commands into a reserved range. A zero
// command size would prevent an image scanner from advancing to the next one.
// https://github.com/apple-oss-distributions/xnu/blob/xnu-2050.18.24/osfmk/mach/vm_map.defs
// https://github.com/microsoft/plcrashreporter/blob/master/Source/PLCrashAsyncMObject.c
int test_vm_map_memory_entry(void) {
  const uint32_t page = 4096, task = mach_task_self_;
  const int overwrite = 0x4000, readOnly = 1, inheritCopy = 1;
  uint32_t source = 0, target = 0, entry = 0;
  uint64_t size = 2 * page;
  int result = 0;
  const void *image = _dyld_get_image_header(0);
  if (!image || vm_allocate(task, &source, 2 * page, 1))
    return -1;
  memcpy((void *)source, image, page);
  *(uint32_t *)(source + page) = 42;
  if (vm_allocate(task, &target, 2 * page, 1) ||
      mach_make_memory_entry_64(task, &size, source, readOnly, &entry, 0) ||
      size != 2 * page || !entry) {
    result = -2;
    goto cleanup;
  }
  uint32_t type = 0;
  if (mach_port_type(task, entry, &type) || type != (1u << 16)) {
    result = -7; // MACH_PORT_TYPE_SEND
    goto cleanup;
  }
  // The entry keeps the second page alive after its original mapping goes
  // away. A new entry at the same address must fail until we map it again.
  uint64_t length = page;
  uint32_t hole = source + page, invalid = 0;
  if (vm_deallocate(task, hole, 1) ||
      !mach_make_memory_entry_64(task, &length, hole, readOnly, &invalid, 0) ||
      vm_allocate(task, &hole, page, 0) || hole != source + page) {
    result = -8;
    goto cleanup;
  }
  *(uint32_t *)hole = 123;
  // Neither a request beyond the end nor a protection upgrade can replace
  // any part of the reservation.
  uint32_t address = target;
  *(uint32_t *)target = 99;
  if (vm_map(task, &address, page, 0, overwrite, entry, size, 1, readOnly,
             readOnly, inheritCopy) != 4 ||
      vm_map(task, &address, page, 0, overwrite, entry, 0, 1, readOnly, 3,
             inheritCopy) != 17 ||
      address != target || *(uint32_t *)target != 99) {
    result = -9;
    goto cleanup;
  }
  for (uint32_t offset = 0; offset < size; offset += page) {
    uint32_t address = target + offset;
    if (vm_map(task, &address, page, 0, overwrite, entry, offset, 1, readOnly,
               readOnly, inheritCopy) ||
        address != target + offset) {
      result = -3;
      goto cleanup;
    }
  }
  if (mach_port_deallocate(task, entry)) {
    result = -4;
    goto cleanup;
  }
  // Releasing the last send right invalidates the name, but both copies
  // survive and remain independent of further writes to the original.
  address = target;
  if (!vm_map(task, &address, page, 0, overwrite, entry, 0, 1, readOnly,
              readOnly, inheritCopy))
    result = -5;
  entry = 0;
  memset((void *)source, 0, 2 * page);
  if (memcmp((void *)target, image, page) || *(uint32_t *)(target + page) != 42)
    result = -6;
cleanup:
  if (entry)
    mach_port_deallocate(task, entry);
  if (target)
    vm_deallocate(task, target, 2 * page);
  vm_deallocate(task, source, 2 * page);
  return result;
}

extern int task_threads(uint32_t task, uint32_t **list, uint32_t *count);
extern uint32_t mach_thread_self(void);

// VM_FLAGS_ANYWHERE ignores the old address. task_threads also returns its
// list through an output-only slot, which can contain arbitrary stack data.
// https://github.com/apple-oss-distributions/xnu/blob/xnu-2422.115.4/osfmk/vm/vm_user.c
// https://github.com/apple-oss-distributions/xnu/blob/main/tests/ipc/ipc_thread_ports_race.c
int test_mach_thread_list(void) {
  uint32_t task = mach_task_self_, address = UINT32_MAX;
  if (vm_allocate(task, &address, 0, 1) || address != 0)
    return -1;
  address = UINT32_MAX;
  if (vm_allocate(task, &address, 4, 1) || !address || (address & 4095))
    return -2;
  if (vm_deallocate(task, address, 4))
    return -3;
  uint32_t *list = (uint32_t *)UINT32_MAX, count = 0;
  if (task_threads(task, &list, &count) || !count || !list)
    return -4;
  uint32_t current = mach_thread_self(), found = 0;
  int result = 0;
  for (uint32_t i = 0; i < count; i++) {
    uint32_t rights = 0;
    if (list[i] == current)
      found++;
    if (mach_port_type(task, list[i], &rights) || rights != (1u << 16) ||
        mach_port_deallocate(task, list[i]))
      result = -5;
  }
  if (vm_deallocate(task, (uint32_t)list, count * sizeof(*list)) ||
      mach_port_deallocate(task, current) || found != 1)
    return -6;
  return result;
}
