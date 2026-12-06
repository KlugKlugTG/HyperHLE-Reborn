# HTC Desire C compatibility status

This is an engineering status sheet for the HTC Desire C target, not a claim
that the current Android APK runs on it. The repository currently targets
Android API 21 and the Android Rust/C++ build assumes AArch64 or x86_64. The
Desire C is a 32-bit ARMv7-A device and its stock Android 4.0.x image is below
API 21, so the existing APK cannot be installed there as-is.

## What is in the rendering path today

- Games call the emulated EAGL/OpenGL ES entry points. `src/frameworks/opengles`
  adapts these to HyperHLE's GLES wrappers in `src/gles`; Android's SDL window
  context is created through EGL and the host GL entry points resolve to the
  selected host driver.
- On Android, the default path can load the packaged ANGLE EGL/GLES libraries
  (`android/app/jniLibs/arm64-v8a/libEGL_angle.so` and companion libraries).
  The CI ANGLE build explicitly enables its Vulkan renderer in
  `dev-scripts/build-native-angle-ci.sh` (`angle_enable_vulkan = true`). There
  is no wgpu renderer in the runtime path. Linux diagnostic workflows also
  select ANGLE/Vulkan and Mesa lavapipe for tests; those are test-host settings,
  not an Android-device dependency.
- `--gles-native` already tells SDL to use Android's system EGL/GLES driver.
  The EAGL shim remains in place; this does not make guest calls bypass HLE.
  PVRTC decoding support and GLES 1.x-on-GLES2 implementations already exist
  in `src/image` and `src/gles`; this patch does not claim that every GLES
  extension or shader is compatible with Adreno 200.

For Adreno 2xx, the Android host now probes the native EGL/GLES driver before
loading ANGLE and uses the system GLES driver instead. If the probe cannot run,
the existing post-context ANGLE validation remains the fallback. Thus an
Adreno 200 host does not enter the bundled ANGLE/Vulkan path when identified.
The `--host-profile=htc-desire-c` preset also requests native GLES, disables
GLES 3 advertisement, chooses an iPhone 3GS-era virtual device, uses 1x UI and
render scale, limits to 30 FPS, and caps the emulated app heap at 128 MiB.
Those are conservative defaults and later command-line options may override
them. GLES 3-only games remain unsupported on this profile; they are not
silently translated to GLES 2.

## Build blockers and CPU status

- Android Gradle config sets `minSdkVersion 21`, NDK `APP_PLATFORM=android-21`,
  and the Dynarmic CMake system version to 21. Android 4.x is API 14–19, so
  this is an explicit install-time blocker (and is higher than the Desire C's
  stock Android 4.0/API 15). The Rust target's API floor is not the only
  constraint: the app, NDK C/C++ libraries and Java code must all support the
  older API before lowering `minSdkVersion` is safe.
- Android ABI selection ships `arm64-v8a` by default. The Gradle project and
  Cargo/NDK mapping now accepts `armeabi-v7a` for an experimental CI build, but
  Dynarmic's CMake source selection has only ARM64 and x86_64 JIT backends; it
  has no ARM32 host backend. Wiring an ABI name is not the same as a runnable
  32-bit emulator. The `android_armv7_probe` workflow-dispatch input was run
  repeatedly and has not produced an APK. An early failure was the SDL build
  script copying its shared library before Cargo's target `deps` directory
  existed; creating that directory advanced the build into Dynarmic compilation.
  The latest failure is at compile time in Dynarmic's IR emitter: it bit-casts
  64-bit values to function pointers, which are only 32 bits on ARMv7. The
  target-gated patches also corrected an FP helper width and pointer formatting,
  but those do not supply the missing ARM32 JIT backend. Probe dispatch skips
  unrelated platform builds and publishes the failure log while this experiment
  remains active.
- Guest ARM code is currently run by Dynarmic; there is no native ARMv7 guest
  execution mode, no import-stub/trampoline HLE ABI, and no validated fixed
  guest-address `mmap(MAP_FIXED)` layout. Running iOS guest code as Android
  process code would also require reconciling Mach-O/iOS ABI, signals, thread
  state, dyld stubs and HLE transitions—not merely selecting the same
  instruction set. This patch intentionally does not add a fake native mode.

## Staged work and evidence

1. **Build/runtime path audit and GLES selection:** implemented the Adreno 2xx
   pre-load ANGLE exclusion, added a host preset and unit coverage for the GPU
   classifier/preset. The standard Android AArch64 build passed in CI. The
   opt-in ARMv7 build experiment has been run multiple times but remains
   unsuccessful; its latest blocker is Dynarmic's 64-bit-only JIT assumptions
   (see above). No Desire C device or legal test game is attached, so no
   game-launch result is claimed.
2. **Simple 2D title on the old CPU plus native GLES:** blocked until the APK
   can target an API supported by the phone and an ARMv7 Android build can
   compile and run. The GLES selection change alone does not solve these
   blockers.
3. **Native CPU execution:** not started; first requires a design/prototype
   validated on a 32-bit ARM Android device and a safe Dynarmic fallback.

Do not lower the Android API floor or claim ARMv7 support until a complete APK
build, install, launch, and regression run succeeds on an API 15–19 ARMv7
runtime. Do not remove Vulkan from all Android builds: newer Android GPUs may
still need the existing ANGLE path. The Adreno 2xx-specific exclusion is the
safe scoped behavior in this change.
