# HyperHLE Achievement: the server

The optional online part of HyperHLE's achievements: accounts, a copy of
everybody's progress, leaderboards and posts, for a small group of players. It
runs on the free plan of Cloudflare.

HyperHLE works completely without it. Achievements, scores and play time are
always stored on the player's own device first.

There is no website: accounts, posts, rankings and administration are pages
inside of HyperHLE, under "Achievements".

| Where | What |
|---|---|
| `src/` | the server, a Cloudflare Worker in TypeScript |
| `migrations/`, `image-migrations/` | the two databases (Cloudflare D1) |
| `scripts/` | publishing, checking, restoring a backup |
| `tests/` | tests, which run against the real runtime of Cloudflare |
| [`../achievement-database/`](../achievement-database/README.md) | titles and points of the achievements in games, made by the community |
| [`../src/achievements/`](../src/achievements.rs) | the part in the emulator, with all of the pages |

Guides:

- [Publishing it, step by step](docs/deployment.md)
- [What it costs, and the limits of the free plan](docs/costs.md)
- [Updating it](docs/updating.md)
- [Backups, restoring, and moving to another host](docs/backups.md)
- [Running it: roles, moderation, security, problems](docs/administration.md)
- [How it works](docs/architecture.md)
- [The API](docs/api.md)
- [What is done, and what isn't](docs/status.md)

## On your own computer

This needs Node.js 22.18 or newer.

```
npm ci
npm run dev      # http://localhost:8788, nothing leaves your computer
npm run check    # types and migrations
npm test         # tests of the server
```

To use it, start HyperHLE with
`--achievement-server=http://localhost:8788`. Signing in with GitHub needs the
`GITHUB_CLIENT_ID` of an OAuth app; accounts with a password work without it.
