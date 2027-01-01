# HyperHLE-Reborn

<p align="center"><img src="./Picsart_26-10-20_10-43-04-335.jpg" alt="Senses" width="700"></p>
HyperHLE-Reborn is a community-maintained fork of [HyperHLE](https://github.com/HyperHLE/HyperHLE), itself based on [touchHLE](https://github.com/touchHLE/touchHLE). The user-facing name of this project is
HyperHLE

HyperHLE is a high-level emulator for early iPhone OS apps. It reimplements selected iOS frameworks on the host, allowing compatible apps to run without booting iOS. This fork focuses on Android/mobile usability, fullscreen and orientation handling, graphics compatibility, and app-specific fixes. It is not an official Apple product.

The repository does not distribute commercial apps or iOS firmware. Put an app bundle (`.app`) or IPA (`.ipa`) that you are entitled to use in `HyperHLE_apps/`; it will appear in the app picker.

In the app picker, hold an icon until the icons jiggle. Then:

- drag it to another place or, at the edge of the screen, to another page;
- hold it on another app to make a folder. Tap the folder to open it, change its name or drag apps out of it;
- tap it to add a shortcut to the app to your desktop, or to the home screen of an Android device.

## Platforms and features

- Builds for Android, iOS, Windows, macOS, and Linux. The iOS app comes from [Applesauce](https://github.com/johnny901901901/Applesauce); see [`platform/ios`](platform/ios/README.md).
- Virtual iPhone and iPad device profiles.
- Android touch input and fullscreen/orientation handling.
- [Keyboard and mouse controls](#desktop-controls) with an in-game editor on Windows, Linux, and macOS.
- SharpEmu-style performance display: full counters with a 128-frame graph, minimal panel, or title-bar summary. **F1** toggles it; **F2** cycles panel corners. Mobile builds expose Full/Minimal modes in the app picker; `titlebar` falls back to Minimal where the OS has no title bar.
- The GLES backend reports `Q DIRECT` and tracked `GLALLOC` storage instead of inventing Vulkan queue/allocation counts. Android GPU load uses readable vendor counters; kernels that hide them can still show `GPU N/A`. `GC 0/0/0` is expected because HyperHLE is written in Rust and has no garbage collector.
- Achievements, leaderboards and play time for games with Game Center, OpenFeint, Gameloft LIVE, Crystal, GREE and Heyzap, although most of these services are gone. They are stored on your device; open them with **Achievements** in the settings of the launcher, in the in-game quick menu, or with the game's own buttons. A server for a group of players is optional: see [`achievement-server`](achievement-server/README.md) and [what works](achievement-server/docs/status.md).
- Ongoing GLES, EAGL, Core Animation, audio, and iOS framework compatibility work.
- Download build artifacts from the [HyperHLE GitHub Actions workflow](https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/workflows/HyperHLE_release.yml).

## Newly tested and working games

The titles below have been tested with HyperHLE-Reborn and are known to run. Compatibility may still vary with the app version, virtual device profile, host GPU/driver, and settings; this list does not guarantee that every feature or a full playthrough works. Also any update can break these games in list, report if it doesn't work

- N.O.V.A. 3 (Playable)
- N.O.V.A. 2 (Playable)
- Gangstar Vegas (Ingame)
- Geometry Dash (Playable)
- Modern Combat 3 (Playable)
- Turbo Dismount (Playable)
- Zombie Safari (Playable)
- Real Racing 1 (Playable)
- Real Racing 3 (Playable)
- Silent Ops (Ingame)
- Need For Speed: Most Wanted (Playable)
- Minecraft 0.16.2+ (Playable-Ingame)
- Oceanhorn (Playable)
- Asphalt 7 (Playable)
- Asphalt 8 1.0.0-1.7.2 (Playable)
- Asphalt 9 (Starts, needs internet)
- GTA 3 (Ingame)
- GTA VC (Ingame, not tested)
- GTA SA 1.07.7 (Ingame, not tested)
- Granny (Ingame)
- BioShock (Ingame)
- Talking Tom Hero Dash (Playable)
- My Talking Hank (Playable)
- Subway Surfers 1.118.0 (Playable)
- Minion Rush 6.3.0 (Ingame)
- Infinity Blade (Playable)
- Earn To Die (Playable)
- Standoff 2 (Playable, also offline mod)
- Drive Ahead! 1.19 (Playable, not tested)
- Shadow Fight 2 (Playable, not tested)
- Fruit Ninja 1.3 (Playable)
- Rip Off 1.0.4 (Playable)
- Castle Frenzy 1.0.8 (Playable)
- And more more games

## Desktop controls

Click to tap or drag to swipe. Hold **WASD** to move a virtual joystick and
use the **arrow keys** or a **right-button drag** to tilt. Press **F8** to
capture the mouse for camera swipes. Press **F8** again or **Esc** to release
it. **F7** switches mappings off and back on, useful for clicking through
menus when the left button has a binding.

Press **F6** during a game to line up the controls with its touchscreen UI.
Click an empty spot, then press the key or mouse button you want to hold there.
Drag the stick and camera box into place and pull their **+** handles to resize
them. Press **F6** to save for this game or **Esc** to discard edits.

See [the controls guide](OPTIONS_HELP.txt) for rebinding, sensitivity and
profile details.

## Build and documentation

Build and run a desktop version with Cargo:

```sh
cargo run --release -- path/to/app.app
```

For iOS build steps and the unsigned IPAs, see [`platform/ios`](platform/ios/README.md). For Android build steps, see the `android/` directory and the [CI workflow](https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/workflows/HyperHLE_release.yml). Command-line options are documented in [`OPTIONS_HELP.txt`](OPTIONS_HELP.txt); notable compatibility changes are tracked in [`CHANGELOG.md`](CHANGELOG.md).

## Community

Join the [HyperHLE Discord server](https://discord.gg/ZpEkAV47H9) to discuss the project and contribute.

## Credits and license

Thanks to everyone who got BioShock this far in HyperHLE:

- **Tog991 (goodvids56)**, developer of [HyperHLE](https://github.com/HyperHLE/HyperHLE), fixed the game's launch itself.
- **uxazu**, creator of Aemulator, fixed the game up to the menu and half-implemented the video player.
- The [PomeHLE](https://github.com/shawnw67/PomeHLE) fork got it through its level loads and in-game.

HyperHLE-Reborn carries forward work from HyperHLE and touchHLE contributors and uses open-source libraries. It is licensed under the [Mozilla Public License 2.0](LICENSE); see the individual projects for their respective notices and licenses. The sound of achievements, `res/achievement.mp3`, belongs to Valve and isn't covered by that license.
