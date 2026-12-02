# Issue 505: NIB launch window activation

## Root cause

`UINibVisibleWindowsKey` was handled using `setHidden:NO`, leaving the
application with no key window. Sentinel's `OriginEngine.GetWindow` queries
that window before creating/attaching its EAGL view. Texture uploads and audio
can therefore run while no rendering view exists. The NIB's `UIHidden=true`
and zero subviews during decoding are normal initial state, not defects.

The shared NIB loader now sends `makeKeyAndVisible` after connections and
`awakeFromNib`, as UIKit does. No bundle-ID checks or options were added.

References:
- https://github.com/OdNairy/UINibDecoder/blob/1421faf6cfa6a2f47729e02c5a3d116b529d44d4/TestNib/TestNib/NibDecoder/AANib.m
- https://github.com/ipasimulator/WinObjC/blob/45d57d87212071fdd8405b5ced4ddef1bfb12eda/Frameworks/UIKit/UINib.mm
- https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/LoadingResources/CocoaNibs/CocoaNibs.html

## Verification

Builds, SDK/game downloads and tests ran on GitHub Actions because the local
sandbox has two cores, no Rust toolchain and restricted outbound access.
GitHub code search (`gh api search/code`, equivalent to `gh search code` on
this older CLI) was used to compare upstream touchHLE and reference loaders.

- Baseline screenshots: entirely black after launch.
- Fixed screenshots: title/story, main menu, level selection and first mission
  map/tutorial. Inputs were chosen from the preceding screenshots, not guessed
  in advance. This is not a claim of a complete playthrough.
- Automated screenshot gates: nonblack final image, changed frame, actual EAGL
  presentation and UIKit begin/end delivery for the taps.
- Full `cargo test --locked`, including TestApp, passes. The synthetic
  `LaunchWindows.nib` regression verifies key-window identity, visible and
  hidden windows, and awakening before window activation.
- Game run: Ubuntu 24.04, Xvfb and Mesa llvmpipe; approximately 60 presented
  FPS between asset-loading transitions. This does not measure native GPU or
  Windows performance. Version 1.8.3 was tested; 1.4 was not separately tested.

Evidence runs (screenshots, metrics and logs are workflow artifacts):
- Baseline: https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/runs/46893247294
- Mission tutorial and strict input/image checks: https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/runs/46899298788

The separate headless game diagnostic still fails at a pre-existing
window-only orientation API (`on_parent_stack_in_coroutine`). It is recorded
as a warning with the original failure logs, not presented as a passing game
test. The graphical smoke checks and full TestApp suite are gating. Guest
fatal-error handling was not changed or relaxed.
