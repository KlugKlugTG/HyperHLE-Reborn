# HyperHLE Achievement: server and website

The optional online part of HyperHLE's achievements: accounts, a copy of
everybody's progress, leaderboards and posts, for a small group of players. It
runs on the free plan of Cloudflare.

HyperHLE works completely without it. Achievements, scores and play time are
always stored on the player's own device first.

| Where | What |
|---|---|
| `src/` | the server, a Cloudflare Worker in TypeScript |
| `migrations/`, `image-migrations/` | the two databases (Cloudflare D1) |
| `web/public/` | the website (Cloudflare Pages) |
| `scripts/` | publishing, checking, restoring a backup |
| `tests/` | tests, which run against the real runtime of Cloudflare |
| [`../achievement-database/`](../achievement-database/README.md) | titles and points of the achievements in games, made by the community |
| [`../src/achievements/`](../src/achievements.rs) | the part in the emulator |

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
npm run dev            # http://localhost:8788, nothing leaves your computer
npm run check          # types and migrations
npm test               # tests of the server
npm run test:website   # tests in a browser: see tests/website.mjs
```

With `npm run dev`, nobody can sign up without an invitation at first. Allow it
for your local copy:

```
npx wrangler d1 execute DB --local --command "INSERT INTO settings VALUES ('registration', '\"open\"')"
```
