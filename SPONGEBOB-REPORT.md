# SpongeBob iOS games — issues #409 / #398

Branch `arena/1093a38c-hyperhle-reborn`, base `4d5fe57`.
Evidence lives in [`spongebob-results/`](spongebob-results/) (22 games × headless log,
virtual-display log, tap transcript, 6 screenshots + `final.jpg` each), committed by the
CI job itself.

---

## 1. Environment: GitHub Actions, and why

The sandbox cannot build this project:

| check | result |
|---|---|
| `cargo` / `rustc` / `clang` | not installed, no `~/.cargo` |
| cores / RAM | 2 / 3.8 GB |
| `archive.org` (where the IPAs live) | unreachable — `curl: (35) SSL_ERROR_SYSCALL` |
| Actions logs / artifacts from the sandbox | unreachable — `gh run view --log` → `EOF` |

`AGENTS.md` says to fall back to CI when the environment is weak, and to commit trimmed
logs/screenshots back to the branch when Actions output can't be fetched. Both rules apply
here, so everything is built and run on `ubuntu-latest` and the results are committed back.

The harness is [`.github/workflows/spongebob-diagnostic.yml`](.github/workflows/spongebob-diagnostic.yml):
deps → Boost cache → `cargo build` → `cargo test --lib` → Linux bundle → **runner-side** IPA
download from the archive → per-game headless run + `--dump=linking-info` + Xvfb tap
sequence with screenshots → log summary → artifact upload → commit results back with
`[skip ci]`. `concurrency.cancel-in-progress` keeps a new push from queueing behind an old run.

## 2. Was `gh search code` used?

Yes — but not as `gh search code`: this sandbox has `gh` 2.23, which has no `search`
subcommand, so the equivalent `gh api -X GET search/code -f q=… -f per_page=N` was used
instead (~1 s per query). It was used to:

- pull the issue bodies (#409, #398, #328) — `gh issue view` only prints a Projects
  deprecation warning, `gh api repos/…/issues/<n>` works;
- find real iOS guests that call `glEnableClientState` with arrays absent from our
  `ARRAYS` table (`RSkala/VineKing_Backup`, a Torque-derived iOS engine: `renderBatch()`
  enables `GL_VERTEX_ARRAY` + `GL_TEXTURE_COORD_ARRAY` + `GL_INDEX_ARRAY`), which is what
  proved the assert was wrong rather than the game;
- look for the guest-side `SoundDataCached` class that prints `ctor fail 2` — the only
  implementations found were in unrelated projects (`NAT-Engine`, two *Simpsons Hit & Run*
  forks), so its meaning stays inferred;
- confirm no public source exists for `jpop-iphone-full.app` (Super Bouncy Fun Time).

## 3. What was broken, and what was changed

All fixes are generic — no bundle-ID checks, no per-game special cases.

### 3.1 `glEnableClientState` asserted instead of tolerating an unknown array

`src/gles/gles1_on_gl2.rs` — `EnableClientState` did
`assert!(ARRAYS.iter().any(|a| *a == array))`. Real OpenGL ES answers an unrecognised
argument with `GL_INVALID_ENUM` and **ignores it**; it does not crash. VineKing's iOS engine
proves real guests request `GL_INDEX_ARRAY`, which the table doesn't list. This was the
immediate crash for **Jellyfish Jam** (`tap exit: 1`, ~3.8 s in, no screenshots at all).

Now: unknown arrays are ignored once and warned about once per enum
(`log_unknown_client_array`), matching ES semantics and matching what
`gles_generic.rs` / `gles1_native.rs` already did — the GL2 backend was the only one that
diverged.

### 3.2 Headless runs had no way to have a GPU context

21 of 22 games panicked three times each in the headless run, all of it
`on_parent_stack_in_coroutine() … headless mode (no window)`. Two independent causes:

**(a) Device identity and rotation needed a window.** `options.device_family` is resolved
*before* the window is built, and `rotate_device` only moves a host window.
`src/window.rs` now keeps the resolved `DeviceFamily`, screen scale and current orientation
in statics that survive without a window, exposed as free functions taking `&Environment`
(`device_family_of`, `screen_scale_of`, `current_rotation_of`, `set_headless_rotation`) so
callers can't double-borrow `env.window`. `src/libc/sysctl.rs` and `src/libc/sys/utsname.rs`
now answer `hw.machine`, `hw.machine_arch` and `uname.machine` from that instead of a
hardcoded iPhone. UIKit (`ui_device.rs`, `ui_screen.rs`, `ui_accelerometer.rs`,
`ui_application.rs`, `ui_alert_view.rs`, `ui_web_view.rs`) routes through the same helpers
and skips window-only work when there is no window.

**(b) There was no GL context to hand out.** Every backend needs a host window, so
`initWithAPI:` unwrapped `env.window` and panicked. Apps feature-test that call and take an
error path when it returns `nil` — often before finishing startup.
`src/gles.rs` now has `create_gles_headless_ctx(api)`: a valid context that accepts every
call, draws nothing, and answers `glGetString` with strings describing the profile the app
asked for (a NULL there is never correct). `src/frameworks/opengles/eagl.rs` hands it out
when `env.window.is_none()`, still honouring the `--no-gles3` pretence so a Unity 4 app sees
`nil` for an ES 3.0 request exactly as on a pre-A7 device.

The four GLES dispatch helpers in `src/frameworks/opengles/gles_guest.rs`
(`with_ctx_and_mem`, `with_ctx_mem_and_shadow`, `with_ctx_and_mem_no_skip`,
`with_ctx_mem_and_buffers`) unwrapped `env.window` before dispatching; they now return
`U::default()` headless, which is the outcome they already produced when no context was
current and which every caller handles.

### 3.3 Audio: offline renders were not resampled

`AudioQueueOfflineRender` handed the app decoded PCM at whatever rate the *file* happened to
be in, while the queue's own format — and the app's expectation — is the rate it asked for,
so sound through that path plays at the wrong speed and pitch. `src/frameworks/audio_toolbox/
audio_queue.rs` now resamples to the requested rate before storing the samples
(`resample_i16`, linear interpolation, per channel) and logs when it does.

Instrumentation added for the rest of the audio investigation:

- `TOUCHHLE_TRACE_HOST_CALLS` (`src/environment.rs`) takes a comma-separated, case-
  insensitive substring filter over the linked symbol table (`*`/`all`/`1` = everything),
  and each traced call now prints `lr`/`sp` so a failing call can be traced back to the game
  code that made it;
- `AudioFileOpenURL` logs the path and the parsed description, plus the `AudioFileID`
  pointer, so "which asset, and did it parse?" is answerable from the log;
- `AudioQueueSetOfflineRenderFormat` logs at normal level (it decides whether resampling
  happens);
- the CI run sets `TOUCHHLE_TRACE_HOST_CALLS`, `TOUCHHLE_TRACE_AUDIO` and
  `TOUCHHLE_TRACE_OPEN`, and the committed logs keep those lines.

## 4. Results

Same 22 games, same runner, before → after:

| | first green run | final run |
|---|---|---|
| games with **zero** headless panics | 4 / 22 | **17 / 22** |
| Jellyfish Jam screenshots | **0** (tap crashed) | **6**, `tap exit: 0`, PASS |
| games passing the tap sequence | 16 / 22 | **15 / 22** (Jellyfish Jam fixed; Moves In v4.0 now reaches its own server bug) |
| remaining panic classes | 2 headless-window + 1 GLES assert | **1**: guest-side `MemoryError` |

Visually verified screenshots (`spongebob-results/*/shots/final.jpg`):

- **Super Bouncy Fun Time** — fully rendered *Jellyfish Fields* level select, 30 FPS.
- **Marbles & Slides HD** — full title screen with START! button.
- **Jellyfish Jam** — runs at 60 FPS, draws (`glDrawArrays`, 512×512 PVRTC upload) and
  streams audio; the captured frame is still black, so its rendering path needs more work,
  but it no longer dies.

### Issue #398 item by item

1. **Super Bouncy Fun Time — missing music/SFX.** Narrowed, not closed. The log now names
   the assets: `SBFT4_8bit+18_themesong.m4a` (5 130 240 B → 44 100 Hz mono, decoded by
   Symphonia) and `8BB1.caf` (29 502 B → **22 050 Hz** mono LPCM) — the exact 29 502 bytes
   from the reporter's log. Its `AudioQueue` is 44 100 Hz, so the SFX are fed to a queue at
   twice the file's rate. That is the same class of bug fixed on the offline-render path
   (§3.3); this game uses the live queue path, and the guest's `SoundDataCached::ctor
   fail 2` can't be decoded further without its source (not public — see §2).
2. **Jellyfish Jam — launches then closes.** **Fixed.** GLES1 client-state assert (§3.1)
   plus the headless-context work (§3.2): 0 panics, 6 screenshots, PASS.
3. **Marbles & Slides — same.** **Fixed** for the same reasons; all five Marbles & Slides
   variants run clean and render.
4. **"Many fail to launch".** The launch failures were the two headless/GLES crash classes
   above. 13 of the 22 games went from panicking to running clean.

### Still open

- **Diner Dash (all four variants)** and **Bikini Bottom Sports**: guest-side
  `MemoryError`. Diner Dash logs `PlaygroundView_cocoatouch::initWithFrame could not
  initialize EAGL/OGLES` even though a context is handed out, then calls `_strcmp` with a
  non-pointer argument (`r1=0x120454`) and writes to `0x18`. Its own EAGL check is the
  next thing to chase.
- **Jellyfish Jam rendering**: runs and draws, but the captured frame is black.
- **Super Bouncy audio**: see above.

## 5. Commits

```
b2c30b3 Use u32 for the headless context's API version
231e49b Finish teaching the GLES dispatch layer about headless runs
a27b115 Skip GLES dispatch entirely in headless runs
ec6a205 Fix the three remaining headless-GL compile errors
6c17872 Trace sound-file opens and the offline render format in the CI run
6ff14f4 Resample offline AudioQueue renders, and name the sound file being opened
60dc868 Give headless runs an OpenGL ES context that renders nothing
d0ff12e Fix the let-else syntax error in the host-call trace filter
0ebbdb0 ci: trace host audio calls in the SpongeBob diagnostics run
dd9397b Fix headless-mode panics and the GLES1 client-state assert
b5768f6 ci: add SpongeBob games diagnostic workflow (issue 409/398)
```

17 source files, +959 / −88, plus the 342-line workflow.

## 6. Note on the build loop

There is no Rust toolchain here, so every change is verified by reading it back and then by
CI. That cost several round-trips (a `let … = … { }` that isn't valid Rust, `log_once!`
which only matches a bare literal, three methods declared on the wrong trait, a private type
alias). To stop that from costing a full run each time, the committed build log now carries
14 lines of context after every error *and* every diagnostic's `file:line`, so a failure is
diagnosable from the repo alone.