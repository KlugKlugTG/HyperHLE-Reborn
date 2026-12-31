# How it works

```
game ─► GameKit, OpenFeint, …  ─► engine ─► SQLite on the device
        (src/frameworks/game_kit,   │
         src/achievements/)         ├─► banner, achievements screen
                                    └─► a thread of its own ─► POST /v1/sync
                                                                   │
browser ─► website (Cloudflare Pages) ─► Worker ─► D1, and R2 if switched on
                                           └─► GitHub: weekly backup
```

## In the emulator

Everything is in [`src/achievements/`](../../src/achievements.rs):

- `store.rs`: the engine. It is one SQLite file for all games and profiles.
  What happens is added as an event with a random number of its own (a UUID),
  and progress follows from the events. It never needs the network.
- `sdk.rs` and `gameloft.rs`: they listen to the libraries inside of games.
  GameKit is part of iOS, so it is in `src/frameworks/game_kit/`.
- `metadata.rs`: titles and points, from the files of a game or from the
  achievement database.
- `sync.rs`: sends events and gets those of the player's other devices, on a
  thread of its own. The emulated game never waits for it.
- `banner.rs`, `dashboard.rs`: what is drawn over a game.

## Synchronizing

Every device sends the events that the server hasn't confirmed, and asks for
those after its `cursor`. The number of an event makes it safe to send it
again: it counts once. Progress is the highest value that any device reported
after the last reset, so the order in which devices come online doesn't matter
and there are no conflicts to solve.

## The server

One Worker answers everything under `/v1/`; [the API](api.md) has the list. The
website only has files, and passes `/v1/` on to the Worker, so that cookies
work and no other website can use the API.

Every ten minutes a scheduled task removes what has expired, takes over changes
of the achievement database, looks at the limits of the free plan, and makes a
part of the weekly backup when it is due.

The tables are in `migrations/`. A change of them is always a new file there:
see [Updating it](updating.md).

## Trust

HyperHLE is open source and runs on the player's own device. Whoever wants to
can send anything, and no check changes that. The server therefore never says
that an achievement is authentic. It shows how it came there:

| Status | Meaning |
|---|---|
| imported | It happened before the account existed. |
| offline | It was sent later than it happened. |
| synchronized | It was sent when it happened. |
| validated | It was also in a game that the server saw running, is known from the achievement database, and breaks none of the rules. |
| reviewed | A moderator looked at it. |

- What can't be true is refused: a time in the future or before the App Store
  existed, progress above 100 %, a score that is no number.
- What is odd is kept, but doesn't count for rankings until a moderator has
  looked at it: scores outside of the limits in the achievement database or far
  above everybody else's, an achievement after less play time than it needs,
  and very many at the same moment.
- What was done with cheats or a changed speed is marked as assisted, and
  doesn't count for rankings either.

`src/validation.ts` has the rules.

## Accounts and access

- A password never reaches the server. The device derives a key from it
  (Argon2id), and the server stores a keyed hash of that key. Somebody with the
  whole database can't even try out passwords without `SECRET_KEY`.
- Tokens are random and only stored as hashes. In a browser, the one that lasts
  is in a cookie that scripts can't read. An access token is valid for a short
  time.
- An emulator is linked with a code that the player enters on the website, so
  it never sees the password.
- Every request is checked on the server: who it is, the role, sanctions, who
  blocked whom, and what is private.
- All queries have parameters, all input is checked for its type and size, the
  website has a strict Content Security Policy and never inserts text as HTML.
