# AGENTS.md

## Owner's rules (highest priority)

These rules come from the repo owner. They apply to every agent and every environment, and they override anything below that conflicts with them.

1. **Choose where to build and test based on your environment.** First check what you have: CPU cores, RAM, free disk, network speed, and whether the toolchain is installed (for example `nproc`, `free -h`, `df -h`). If the local environment is strong and the connection is good, you may build and test locally for fast iteration. If it is weak, missing, slow, or has a poor connection, build and test in GitHub CI (GitHub Actions) instead: push the branch, let the workflow run, then read the results and logs on GitHub. You may also combine both: quick local checks for small changes, CI for full builds, TestApp and GPU runs. The owner's own setup is weak (slow container, about 500 kbit/s internet), so when in doubt, or when a local build would take very long, use CI. Whatever you choose, the final verification must be a green CI run.
2. **Adapt downloads to your connection.** Before downloading anything large (repositories, packages, toolchains, SDKs, games such as `.ipa` files, assets), check the connection speed and the size. If the connection is slow or limited, do not download it locally: read code with `gh`, and let the CI runner download games, SDKs and tools. If the connection is good and the environment has space, local downloads are fine. When a task gives a link to a game (for example in an issue), prefer having the CI runner download it unless local download is clearly fine.
3. **Every fix must improve the emulator as a whole.** The goal is for more games to work, not for one game to work. Prefer general fixes (missing or wrong frameworks, APIs, syscalls, graphics calls) over anything specific to a single game. Never add hacks or special cases for one game. When you fix a bug, also check nearby code for the same kind of problem (related functions, other code paths) and fix those too. A game that hits many bugs at once is a good chance to improve many things: fix all of the root causes, not only the first one that stops the game.
4. **Use `gh search code` actively and often.** Before and while implementing anything, search GitHub for real implementations (touchHLE and other emulators or reference projects) to implement things correctly and to understand how the emulation works. Base your work on what you find, not on guesses.
5. **Use the project's game tool.** `dev-scripts/ai-tap-sequence.py` launches games, manages them and sends taps. Use it to reproduce bugs (for example a crash after tapping a certain screen element) and to check each fix. Take screenshots at each step instead of relying on fixed tap coordinates.
6. **Run and test games in CI, and locally when it makes sense.** CI can run the game itself, not only build it. Where the CI runner has a GPU (the owner's container has none), use it to test rendering and performance. If your own environment has a GPU or a display and is strong enough, you may also test locally. Save logs, screenshots, startup time and FPS/frame-time numbers (as workflow artifacts in CI), and compare them before and after each fix.
7. **Read logs smartly.** Never read a large log in full. Look at the end first (crash signal, address, stack trace, last guest calls, last GL/audio/file calls). Then use `grep`, `sort | uniq -c | sort -rn | head` to find the most frequent errors, warnings and unimplemented or unsupported calls. Use timestamps to see where time is spent. Go through errors one by one and find the root cause of each.
8. **Performance work must find real bottlenecks.** For lag, freezes and slow startup, profile first. Typical causes: host/guest transitions, interpreter or JIT overhead, JIT cache flushes, redundant buffer or texture copies, per-frame allocations, GL state thrashing, frame synchronization, locks, busy-waiting, wrong sleep durations, slow file or audio calls on the main thread, slow loading (IPA parsing, Mach-O loading, symbol lookup, asset loading). Use the available hardware properly (multiple CPU cores, GPU). Fix the causes; do not paper over the symptoms.
9. **When working from an issue or an earlier PR,** read it fully first. Fix every problem it lists. If a previous PR already fixed part of the problem, continue from its branch and do not redo its work.

## Rules for emulator changes

These rules come from bugs that reached trunk. They apply to every agent and environment.

1. **Run the full test suite.** Run it in CI, or locally if your environment is strong enough (see the owner's rules above). TestApp needs LLVM 12 in `tests/llvm` and the common-3.0 SDK in `tests/common-3.0.sdk`; the macOS job in `.github/workflows/HyperHLE_release.yml` shows where to get them. Run `cargo test` with `test_app` and check the result before you consider a PR done (CI is the final check). If CI cannot run TestApp, write "TestApp not run" in the PR. Never delete, skip or weaken a failing test or CI step to get a green run: fix the cause, or leave it failing and report it.
2. **Do not change shared behavior for one game.** A change that affects every app must match real iOS. If one game needs different behavior, add a general option in `src/options.rs` and enable it for that bundle ID in `HyperHLE_default_options.txt`. Do not add new `bundle_identifier()` checks in code.
3. **When a game crashes, find and fix the root cause first.**
   - Investigate the last emulated API calls, loader, CPU, memory, audio or graphics state against Apple's documentation before considering any fallback.
   - If the emulator is wrong, fix the underlying API or subsystem and add a regression test (`TestApp` where possible, otherwise a Rust unit test).
   - Keep `--headless` (and `TestApp`) strict: headless runs must never mask guest `exit`, `abort`, uncaught exceptions or fatal signals, so automated tests always surface regressions immediately.
   - GUI compatibility fallbacks (such as surviving legacy DRM/anti-tamper `exit()`/`abort()` checks or ignoring unhandled `SIGPIPE` from old ad SDKs) must remain scoped to non-headless sessions and must never replace fixing an actual HLE bug.
4. **Match iOS and cite the source.** Before you implement or change an API, check Apple's documentation (old references are on web.archive.org) and touchHLE. Link the source in the commit message or the test.
5. **Expose new user-facing options in the emulator settings.** When adding
   a user-facing option, wire it into the built-in graphical settings, localize
   its label, persist the selection, and verify it after reopening settings.
   Keep related in-game controls in sync. Preserve per-app defaults when the
   user has not chosen an override. Explain where to find it in the interface.
6. **Search before adding.** Before you add a class, method, function or constant, search for an existing one. The `no_duplicate_*` tests fail on duplicates.

## Agent working notes (from past sessions)

Practical knowledge for agents starting work on the emulator, learned the
hard way. These do not override the owner's rules above.

1. **Restricted sandbox means CI-only.** If your sandbox has no Rust
   toolchain, few cores/RAM, or can only reach a few hosts, do not try to
   build locally: push the branch and do everything (build, `cargo test`,
   game runs, screenshots) in GitHub Actions. Poll with
   `gh run view <id> --json status,conclusion,jobs`; a full diagnostic run
   takes roughly 10–20 minutes.
2. **Fetching CI results from a restricted sandbox.** `gh run download` and
   `gh run view --log` fail (EOF) when the Actions artifact/log hosts are
   unreachable from your network. Workaround: add a *temporary* step to the
   diagnostic workflow that commits trimmed logs/screenshots back to the
   branch with a `[skip ci]` message (which prevents a retrigger loop), then
   `git pull`. That step needs `contents: write`. Revert the step and the
   permission, and delete the scratch directories (`*-results/`,
   `*-shots/`), before the PR is merged — scratch must never reach trunk.
3. **Per-game diagnostic workflows are the convention.** See the existing
   `*-diagnostic.yml` files in `.github/workflows/`: build the emulator,
   download the game on the runner, run it (headless + virtual display),
   run unit tests, run the full `cargo test` incl. TestApp, and upload
   logs/screenshots with `upload-artifact`. Note their
   `concurrency.cancel-in-progress`: pushing again cancels the run you are
   waiting for, so do not stack pushes.
4. **Code search specifics.** Old `gh` versions (e.g. 2.23) have no
   `gh search code` subcommand; use `gh api 'search/code?q=...'` instead.
   Upstream touchHLE for code search is `repo:touchHLE/touchHLE` — the
   `hikari-no-yume/touchHLE` path returns zero hits.
5. **Mobile launches go through their own workflows.** `android-emulator-launch.yml`
   builds an x86_64 APK and drives it with `adb` in an Android emulator;
   `ios-launch.yml` builds the simulator app, installs it in a booted simulator
   and launches it. Both put a game in the app library and set
   `HyperHLE_auto_launch.txt` (or `HYPERHLE_AUTO_LAUNCH`), which makes the picker
   start that game without a tap. The Android APK is a device build, so it can
   only run in an emulator, never on the host; `HYPERHLE_ANDROID_ABIS=x86_64`
   *replaces* the ABI list, so that build does not also need the arm64 target.
6. **Screenshots are the proof of progress.** Drive the game with
   `dev-scripts/ai-tap-sequence.py --step "WAIT:X,Y"` (X/Y are fractions of
   the window; `-` takes a screenshot without tapping) and read the
   `step*.png`/`final.png` frames. FPS lines and "still alive" timeouts only
   prove the emulator runs — they never prove the game reached its menu or
   gameplay. Screenshots belong in workflow artifacts, not in the repo.
7. **Style gates.** `//` comment lines wrap at 80 columns (lines containing
   URLs are exempt), code at rustfmt's default 100.
   `dev-scripts/lint.sh` enforces the comment check plus
   `cargo clippy -- --deny warnings` and `cargo doc`.

## Cursor Cloud specific instructions

The build, lint and test commands in this section are what CI runs. Run them locally only if your environment is strong enough and has a good connection (see the owner's rules above); otherwise run them through GitHub CI.

### Overview

This repo contains two products:
1. **touchHLE emulator** (Rust) — an HLE iPhone OS app emulator
2. **AppDB** (Python/FastAPI) — a compatibility report web app at `appdb/`

### Building the Rust emulator

- **Git submodules must be initialized** before building: `git submodule update --init`
- The build requires `libboost-dev`, `libstdc++-14-dev`, `libsndio-dev`, and X11 development headers (`libxext-dev`, `libx11-dev`, etc.) on Linux.
- On an x86_64 Linux machine with clang, `RUSTFLAGS="-C link-arg=-latomic"` must be set for linking to succeed. OpenAL Soft's static build uses `std::atomic` operations that require `libatomic`, but the build scripts don't link it automatically.
- Build: `RUSTFLAGS="-C link-arg=-latomic" cargo build`
- The emulator binary requires a display/window system (SDL2) to run graphically. In headless environments, use `--help`, `--copyright`, or `--info` flags to verify the binary works.

### Linting and testing

- Lint: `dev-scripts/lint.sh` (runs comment-length check + `cargo clippy -- --deny warnings` + `cargo doc`). Note: the `t` branch has pre-existing long comment lines and clippy warnings with Rust 1.95+, so the full lint script will fail. Running `cargo clippy` alone (without `--deny warnings`) confirms no hard errors.
- Tests: `RUSTFLAGS="-C link-arg=-latomic" cargo test -- --skip test_app` (the `test_app` integration tests require a custom LLVM/SDK toolchain not available on the Linux VM). This is not a full check: say in the PR that TestApp was not run. CI runs it on macOS.
- Format: `dev-scripts/format.sh` (requires `clang-format` for C/C++ files).

### Running the AppDB

- Setup: `cd appdb && python3 -m venv .venv && source .venv/bin/activate && pip install -e .`
- Run: `cd appdb && source .venv/bin/activate && uvicorn app.main:app --host 0.0.0.0 --port 8000 --reload`
- The SQLite DB is auto-created and seeded with demo data on first startup.
- Submitting reports requires GitHub OAuth (`GITHUB_OAUTH_CLIENT_ID` / `GITHUB_OAUTH_CLIENT_SECRET` env vars); without these, the app works in read-only mode.
- The triage JSON API requires `APPDB_TRIAGE_TOKEN` env var.
