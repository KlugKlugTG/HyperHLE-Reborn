# What is done, and what isn't

Nothing of this is online by itself: somebody has to [publish it](deployment.md)
with accounts of their own.

## Services

How games report achievements to HyperHLE, and what was tried:

| Service | How | Tried with |
|---|---|---|
| Game Center | GameKit is part of the emulator: achievements, leaderboards, their screens, the default leaderboard | TestApp (automatic), SpongeBob Doodle Jump, Air Penguin |
| OpenFeint | the library in the game, its screens open ours, `openfeint_offline_config.xml` | Fruit Ninja 1.3 (scores, screen), Rip Off 1.0.4 (44 achievements, screens) |
| Gameloft LIVE | the function `NotifyTrophy(int)` in the game | Castle Frenzy 1.0.8 (its own function, called by a debugger); UNO, Earthworm Jim and Real Soccer 2010 start with it |
| Crystal | the library in the game | unit tests only |
| GREE | the library in the game | unit tests only |
| Heyzap | the library in the game | unit tests only |

Not supported, because there is no public description to base it on: Scoreloop,
AGON Online, Plus+, Mobage and Swarm. Games with them play as before.

Known limits:

- **Gameloft LIVE** needs the names of functions in the game. They were removed
  from later games, such as Asphalt 8. Titles are only known for games in the
  achievement database, others are shown as "Trophy 5". Points aren't known at
  all. The game's own LIVE screen still asks for an account on a server that is
  gone; the list is in HyperHLE's own screen.
- The titles of achievements that a game only got from a server are unknown
  until somebody adds them to the
  [achievement database](../../achievement-database/README.md).
- Turn-based matches, matchmaking and voice chat of Game Center don't connect
  to other players.

## In the emulator

- [x] Stored on the device first, works without a network and an account
- [x] Several profiles, with their own progress and account
- [x] Progress, hidden achievements, points, languages
- [x] Leaderboards with periods, play time, statistics
- [x] Notifications over the game, with sound, duration and place to choose
- [x] A screen in the style of iOS, from the settings, the quick menu, and the
      game's own buttons
- [x] Signing in with a name and a password, without a website; synchronizing in the background
- [x] Cheats and changed speed are marked
- [x] A backup of the database each day
- [ ] The quick menu is in English only, like the rest of it

## Server, and its pages in HyperHLE

- [x] Accounts with a password (the server also knows GitHub, for versions of HyperHLE that offered it), two-factor authentication, recovery
      codes, devices, export and deletion
- [x] Profiles with privacy settings, avatars, badges, comparing
- [x] Posts with votes, comments and photos; following; notifications
- [x] Leaderboards, rankings, statistics, challenges
- [x] Reports, sanctions, appeals, suspicious results, an audit log, roles
- [x] The achievement database with checks for pull requests
- [x] Limits of the free plan are watched, with an economy mode
- [x] Warnings about attacks and errors, and a bot that asks from outside
- [x] Daily backups to a separate private repository, restoring, moving
- [x] All pages in the 12 languages of HyperHLE, except for administration and the
      achievement database, which are in English
- [ ] No e-mail: a forgotten password needs a recovery code or an administrator

Friends and private messages were left out on purpose. There is following
instead.

## Tests

| What | Where |
|---|---|
| engine, synchronizing, screens | `cargo test --lib achievements` |
| GameKit, as an app sees it | `tests/TestApp_source/AchievementTests.m` |
| server, against the real runtime | `npm test` |
| achievement database | `node scripts/check-database.mjs` |
