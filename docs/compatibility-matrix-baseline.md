# Compatibility matrix: first pass

Runs: [before](https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/runs/46975586177), [after](https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/runs/46980318560). Each game's artifact contains its screenshots, logs and timing data. Both runs used a Linux virtual display and software rendering; they are not GPU performance tests. Each screenshot sequence waited 10 and 25 seconds, then 5 seconds; it did not navigate with taps. A splash, black screen, timeout or moving picture is not proof of a freeze or of gameplay. All gameplay results remain unverified. These observations are not exhaustive: a menu may appear later or after interaction. Screenshots were reviewed manually; the generated CI table intentionally does not infer progress.

| Game | Before | After |
|---|---|---|
| Kumo Lumo | Black screenshot | Black screenshot |
| Wispin | Menu | Menu |
| Floe | Crash opening directory as file | Menu |
| JellyCar | Encrypted executable, cannot load | Same |
| Truckers Delight Episode 1 | Skipped: exact 1.0.3 IPA not found by archive search | Same |
| Plunderland | Skipped: link points inside RAR | Same |
| Enigmo | Encrypted executable, cannot load | Same |
| OtMaAlIn | Play Game screen | Play Game screen |
| FC Rocket | Login/intro screen | Login/intro screen |
| Buccaneer Blitz | Splash | Splash |
| Paper Titans | Black screenshot | Black screenshot |
| Bring Me Sandwiches | Splash | Splash |
| Toy Story 3 | Menu | Menu |
| Bloons Super Monkey | Splash | Splash |
| HAB | Skipped: download failed or was not an IPA | Same |
| Cut the Buttons | Menu | Menu |
| Hello Kitty Parachute Paradise | No screenshot; progress unknown | No screenshot; progress unknown |
| Motorblast | Menu | Menu |
| Mittens | Splash | Splash |
| Pocket God Journey To Uranus | Skipped: link points inside RAR | Same |
| Bridgy Jones | Splash | Splash |
| Catch the Ark | Intro-like scene; gameplay unverified | Intro-like scene; gameplay unverified |
| Topple | Black screenshot | Black screenshot |
| Helsing's Fire | Crash opening directory as file | Black screenshot |

| Screenshot-confirmed progress | Before | After |
|---|---:|---:|
| Menu or Play Game screen | 5 | 6 |
| Gameplay | Not tested | Not tested |

The directory-creation bug caused the same host panic in **2** graphical runs; the general filesystem fix removes it and allows Floe to reach its menu. Helsing's Fire no longer produces that panic, but its final screen is black; the underlying cause remains uninvestigated. **2** IPAs are encrypted; no decryption was attempted. Four links were skipped: the two RAR-contained links, HAB (failed download or invalid IPA), and Truckers (not found in the bounded archive.org search). Three games had black final screenshots before the change and four after, but this is a visual observation, not a proven common cause. Other apparent splash screens, graphics issues, freezes and performance require longer, interactive reproduction and profiling. No causal ranking beyond the two confirmed categories is justified by these short runs.

The separate `--headless` diagnostic does not provide graphical compatibility: many games fail because this emulator's strict headless mode has no window. The virtual-display screenshot run is the relevant visual evidence. CI job success means diagnostics completed, not that each game passed. The full Rust test suite, including TestApp, passed in the after run.

## Framebuffer-query follow-up

The [follow-up matrix](https://github.com/KlugKlugTG/HyperHLE-Reborn/actions/runs/46986185463) fixes the GLES1-on-GL2 read framebuffer binding query to use integer state. The incorrect float query and repeated warning were observed in the Floe and Mittens graphical-run logs. This corrects state handling but does not establish that it caused their visual symptoms. Full TestApp and the matrix completed successfully. The same six menu screens were observed in screenshots; the four black final screens remained black. No gameplay was attempted, so improvement or regression in gameplay remains unverified. CI success indicates the diagnostic jobs ran, not that every game works.
