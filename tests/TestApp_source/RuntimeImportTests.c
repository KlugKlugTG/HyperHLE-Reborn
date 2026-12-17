/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>

extern int digittoint(int);
extern char *strnstr(const char *, const char *, size_t);

// Resolve imports by their public names so the iPhone OS 3 SDK can also
// exercise functions introduced in later versions of libSystem.
static int test_system_imports(void) {
  const char *names[] = {
      "thread_switch", "mach_port_type", "malloc_zone_pressure_relief",
      "posix_madvise", "mincore", "posix_spawn", "CAST_ecb_encrypt", "execvp",
      "_Unwind_GetRegionStart", "_Unwind_DeleteException",
      "_Unwind_GetIP", "_Unwind_SetIP", "_Unwind_SetGR",
      "_Unwind_GetLanguageSpecificData",
  };
  for (size_t i = 0; i < sizeof(names) / sizeof(*names); ++i) {
    if (!dlsym(RTLD_DEFAULT, names[i]))
      return -10 - (int)i;
  }

  // A missing executable reports a guest failure rather than success.
  int (*guest_execvp)(const char *, char *const *) = dlsym(RTLD_DEFAULT, "execvp");
  char *const args[] = { NULL };
  errno = 0;
  if (guest_execvp("", args) != -1 || errno != ENOENT)
    return -70;

  // TestApp may load libgcc, whose opaque context is different from the
  // host SjLj context. A Rust test exercises the host accessors directly.

  // The compiler builtins return C complex values in registers on Darwin
  // ARM. Exercise both the guest libgcc and the libSystem implementation.
  // https://github.com/llvm/llvm-project/blob/main/compiler-rt/lib/builtins/muldc3.c
  typedef double _Complex (*Binary)(double, double, double, double);
  void *system = dlopen("/usr/lib/libSystem.B.dylib", RTLD_LAZY);
  if (!system)
    return -24;
  void *handles[] = {RTLD_DEFAULT, system};
  for (size_t i = 0; i < sizeof(handles) / sizeof(*handles); ++i) {
    Binary mul = dlsym(handles[i], "__muldc3");
    Binary div_complex = dlsym(handles[i], "__divdc3");
    if (!mul || !div_complex)
      return -22;
    double _Complex x = mul(3, 4, 1, -2);
    double _Complex y = div_complex(3, 4, 1, -2);
    if (__real__ x != 11 || __imag__ x != -2 ||
        __real__ y != -1 || __imag__ y != 2)
      return -23;
  }
  dlclose(system);
  return 0;
}

// https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.3
static int test_file_imports(void) {
  void *(*alloc_state)(void) = dlsym(RTLD_DEFAULT, "copyfile_state_alloc");
  int (*free_state)(void *) = dlsym(RTLD_DEFAULT, "copyfile_state_free");
  int (*copy)(int, int, void *, unsigned) = dlsym(RTLD_DEFAULT, "fcopyfile");
  int (*set_times)(int, const struct timeval *) = dlsym(RTLD_DEFAULT, "futimes");
  int (*set_owner)(int, uid_t, gid_t) = dlsym(RTLD_DEFAULT, "fchown");
  if (!alloc_state || !free_state || !copy || !set_times || !set_owner)
    return -30;
  const char *tmp = getenv("TMPDIR");
  char src[1024], dst[1024], data[8] = {0};
  if (!tmp || snprintf(src, sizeof src, "%s/copy-src-%d", tmp, getpid()) >= (int)sizeof src ||
      snprintf(dst, sizeof dst, "%s/copy-dst-%d", tmp, getpid()) >= (int)sizeof dst)
    return -31;
  void *state = alloc_state();
  int a = open(src, O_CREAT | O_TRUNC | O_RDWR, 0600);
  int b = open(dst, O_CREAT | O_TRUNC | O_RDWR, 0600);
  struct timeval times[2] = {{1200000000, 0}, {1300000000, 0}};
  struct stat st;
  int result = 0;
  if (!state || a < 0 || b < 0 || write(a, "abcdef", 6) != 6 ||
      write(b, "1234567", 7) != 7 || lseek(a, 2, SEEK_SET) != 2 ||
      lseek(b, 0, SEEK_SET) != 0)
    result = -32;
  else if (set_owner(a, geteuid(), getegid()) || set_times(a, times) ||
           copy(a, b, state, 15) || fstat(b, &st) || st.st_size != 4 ||
           st.st_mtime != 1300000000)
    result = -33;
  else if (lseek(b, 0, SEEK_SET) != 0 || read(b, data, sizeof data) != 4 ||
           memcmp(data, "cdef", 4))
    result = -34;
  if (state && free_state(state))
    result = -35;
  if (a >= 0)
    close(a);
  if (b >= 0)
    close(b);
  unlink(src);
  unlink(dst);
  return result;
}

int test_runtime_import_helpers(void) {
  const char buffer[] = {'a', 'b', 'c', 'd'};
  if (digittoint('0') != 0 || digittoint('9') != 9 ||
      digittoint('F') != 15 || digittoint('a') != 10 ||
      digittoint('g') != 0 || digittoint(-1) != 0)
    return -1;
  if (strnstr(buffer, "bc", 4) != buffer + 1 ||
      strnstr(buffer, "cd", 3) != NULL ||
      strnstr(buffer, "", 0) != buffer ||
      strnstr("ab\0cd", "cd", 5) != NULL)
    return -2;
  if (atoll(" -9223372036854775808") != LLONG_MIN ||
      atoll("9223372036854775807tail") != LLONG_MAX ||
      atoll("+4294967296") != 4294967296LL || atoll("nondigit") != 0)
    return -3;
  errno = 0;
  if (strtoll("9223372036854775808", NULL, 10) != LLONG_MAX || errno != ERANGE)
    return -4;
  int result = test_system_imports();
  return result ? result : test_file_imports();
}

struct HeapCallbacks {
  int version;
  const void *(*retain)(void *, const void *);
  void (*release)(void *, const void *);
  void *description;
  int (*compare)(const void *, const void *, void *);
};
extern void *CFBinaryHeapCreate(void *, int, const struct HeapCallbacks *, void *);
extern void CFBinaryHeapAddValue(void *, const void *);
extern int CFBinaryHeapGetCount(void *);
extern const void *CFBinaryHeapGetMinimum(void *);
extern void CFBinaryHeapGetValues(void *, const void **);
extern void CFBinaryHeapRemoveMinimumValue(void *);
extern int CFBinaryHeapContainsValue(void *, const void *);
extern void CFRelease(void *);

static int heap_retains, heap_releases, heap_compares;
static const void *retain_heap_value(void *allocator, const void *value) {
  heap_retains++;
  return value;
}
static void release_heap_value(void *allocator, const void *value) {
  heap_releases++;
}
static int compare_heap_values(const void *a, const void *b, void *context) {
  heap_compares++;
  return (intptr_t)a > (intptr_t)b ? -1 : (intptr_t)a < (intptr_t)b;
}

int test_binary_heap_callbacks(void) {
  struct HeapCallbacks callbacks = {0, retain_heap_value, release_heap_value,
                                   NULL, compare_heap_values};
  heap_retains = heap_releases = heap_compares = 0;
  void *heap = CFBinaryHeapCreate(NULL, 0, &callbacks, NULL);
  CFBinaryHeapAddValue(heap, (void *)3);
  CFBinaryHeapAddValue(heap, (void *)9);
  CFBinaryHeapAddValue(heap, (void *)1);
  CFBinaryHeapAddValue(heap, (void *)7);
  int result = 0;
  if (CFBinaryHeapGetMinimum(heap) != (void *)9 ||
      CFBinaryHeapGetCount(heap) != 4 || heap_retains != 4 || !heap_compares)
    result = -1;
  const void *values[4];
  CFBinaryHeapGetValues(heap, values);
  if (values[0] != (void *)9 || values[1] != (void *)7 ||
      values[2] != (void *)3 || values[3] != (void *)1)
    result = -2;
  CFBinaryHeapRemoveMinimumValue(heap);
  if (CFBinaryHeapGetMinimum(heap) != (void *)7 || heap_releases != 1 ||
      CFBinaryHeapContainsValue(heap, (void *)9) ||
      !CFBinaryHeapContainsValue(heap, (void *)3))
    result = -3;
  CFRelease(heap);
  if (heap_releases != 4)
    result = -4;
  return result;
}
