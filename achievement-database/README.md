# Achievement database

What the achievements and leaderboards of games are called, how many points
they have, and where that is known from. There is one file for each game, and
everybody can add one with a pull request. There is nothing about players here.

HyperHLE doesn't need a file to count achievements: it stores what a game
reports, with the texts that the game itself has. This database adds what a
game only got from a server that is gone now.

## Adding a game

1. Play it in HyperHLE. Everything it reports is under "Achievements", with the
   identifiers that you need.
2. Make a file `games/<bundle identifier>.json`. The example is
   [TestApp's](games/com.yourcompany.TestApp.json), and
   [`schema.json`](schema.json) describes every field.
3. Check it. This needs Node.js 22.18 or newer, and nothing else:

   ```
   cd achievement-server
   node scripts/check-database.mjs
   ```

4. Open a pull request. The same check runs there. After it is merged, servers
   take it over by themselves.

If only the name of a game is known, a line in [`names.json`](names.json) is
enough. HyperHLE and the servers use it instead of the bundle identifier.

## Where it is from

Every entry has to say so:

| `status` | Meaning |
|---|---|
| `verified` | from the service itself, or a file in the game |
| `reconstructed` | from videos, guides, screenshots, or from playing |
| `inferred` | a guess, for example from the identifier |

`source` says where exactly, so that others can look it up. Don't invent
anything: an entry that isn't there is better than a wrong one. Leave out
points that nobody knows.

Write descriptions in your own words if you have them from a guide. Don't add
images or other files of a game.

## Services

`game_center`, `openfeint`, `crystal`, `gree`, `heyzap` and `gameloft_live`.
For Gameloft LIVE, the identifier is the number of the trophy as the game
reports it.

Games with OpenFeint often have the file `openfeint_offline_config.xml`.
HyperHLE reads it by itself, so there is no need for an entry here.
