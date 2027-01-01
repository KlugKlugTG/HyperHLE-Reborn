# The API

Requests and answers are JSON, under the address of the Worker. Everything
except `GET /v1/server`, `/v1/health`, `/v1/auth/…` and public images needs the header
`Authorization: Bearer <access token>`.

A refusal has a fitting status and `{"error": "code", "message": "text"}`. The
message is for people, the code is for programs. 429 means too many attempts:
try again later. 503 with `quota` means that the free plan is used up for today.

Times are in seconds since 1970. Numbers can be 64-bit integers, and are
exact: scores need that, so use a parser that keeps them.

## Signing in

| | |
|---|---|
| `GET /v1/server` | the name, who can register, the rules |
| `GET /v1/health` | for a watcher: whether the database, the background work and the backups are well. 503 if not |
| `POST /v1/backup` | makes the next part of a backup, for the workflow in the private repository, with its token |
| `POST /v1/auth/salt` | what is needed to derive the key from a password |
| `POST /v1/auth/register`, `POST /v1/auth/login`, `POST /v1/auth/logout` | |
| `POST /v1/auth/refresh` | a new access token |
| `POST /v1/auth/mfa` | the code of the second factor |
| `POST /v1/auth/recover` | with a recovery code, sets a new password |
| `POST /v1/auth/github`, `POST /v1/auth/github/token` | with GitHub, like [RFC 8628](https://www.rfc-editor.org/rfc/rfc8628) |

## Your account

| | |
|---|---|
| `GET /v1/account`, `PATCH /v1/account` | profile and privacy |
| `POST /v1/account/password` | |
| `GET /v1/account/sessions`, `DELETE /v1/account/sessions`, `DELETE /v1/account/sessions/:` | devices that are signed in |
| `POST /v1/account/totp`, `POST /v1/account/totp/enable`, `POST /v1/account/totp/disable`, `POST /v1/account/recovery-codes` | the second factor |
| `POST /v1/account/github`, `DELETE /v1/account/github` | |
| `PUT /v1/account/avatar`, `DELETE /v1/account/avatar` | |
| `POST /v1/account/sanctions/:/appeal` | |
| `GET /v1/account/export` | everything that is stored about you |
| `POST /v1/account/delete` | |

## Playing

`POST /v1/sync` sends up to 200 events and answers with those of your other
devices:

```json
{
  "profile": "…",
  "cursor": 0,
  "events": [{
    "uuid": "0b6f3f0e-6d0b-4c0e-9d0c-1f2e3d4c5b6a",
    "kind": "progress",
    "game": "com.example.game",
    "version": "1.0",
    "provider": "game_center",
    "subject": "first_win",
    "value": 100.0,
    "at": 1767225600,
    "assisted": false
  }]
}
```

- `kind` is `progress` (`value` is a percentage), `score`, `reset` or `session`
  (seconds played).
- `provider` is `game_center`, `openfeint`, `crystal`, `gree`, `heyzap` or
  `gameloft_live`.

The answer has `accepted` and `rejected` (with a `reason`, don't send those
again), `events`, the new `cursor`, and `more` if there are more to get.

`POST /v1/presence` says which game is running. The answer has what is new, and
in `poll` after how many seconds to ask again.

## Players and games

| | |
|---|---|
| `GET /v1/players` | search |
| `GET /v1/players/:` | a profile |
| `GET /v1/players/:/games`, `GET /v1/players/:/achievements`, `GET /v1/players/:/scores`, `GET /v1/players/:/compare` | |
| `GET /v1/games`, `GET /v1/games/:` | |
| `POST /v1/games/:/names` | what a game that you play, its achievements and its leaderboards are called. It only fills gaps |
| `GET /v1/games/:/leaderboards/:/*` | game, service, leaderboard |
| `POST /v1/games/:/catalogue` | titles and points from the files of a game that you play. They only fill gaps |
| `GET /v1/rankings/:` | of all players |
| `GET /v1/statistics` | |
| `GET /v1/metadata/:` | what the achievement database has about a game |
| `GET /v1/contributions`, `POST /v1/contributions`, `DELETE /v1/contributions/:` | proposals for it, for contributors |

## Posts

| | |
|---|---|
| `GET /v1/posts`, `POST /v1/posts` | `sort`, `period`, `author`, `game`, `following=1`, `page` |
| `GET /v1/posts/:`, `PATCH /v1/posts/:`, `DELETE /v1/posts/:` | one with its comments |
| `PUT /v1/posts/:/vote`, `PUT /v1/comments/:/vote` | |
| `POST /v1/posts/:/comments`, `PATCH /v1/comments/:`, `DELETE /v1/comments/:` | |
| `GET /v1/following`, `PUT /v1/following/:`, `DELETE /v1/following/:` | |
| `PUT /v1/blocked/:`, `DELETE /v1/blocked/:` | |
| `POST /v1/images`, `GET /v1/images/:` | WebP, up to 300 KB |
| `GET /v1/notifications`, `POST /v1/notifications/read` | |
| `GET /v1/announcements` | |
| `POST /v1/reports` | |
| `GET /v1/challenges`, `POST /v1/challenges`, `GET /v1/challenges/:` | |
| `PUT /v1/challenges/:/member`, `DELETE /v1/challenges/:/member` | takes part, leaves |

## Administration

These need the role and the second factor, see
[Administration](administration.md).

| | |
|---|---|
| `GET /v1/admin/overview`, `GET /v1/admin/audit`, `GET /v1/admin/security`, `GET /v1/admin/errors` | |
| `GET /v1/admin/users`, `GET /v1/admin/users/:` | |
| `POST /v1/admin/users/:/sanctions`, `POST /v1/admin/sanctions/:/lift` | |
| `POST /v1/admin/users/:/clean`, `POST /v1/admin/users/:/sign-out`, `POST /v1/admin/users/:/recovery-code`, `POST /v1/admin/users/:/reset-mfa`, `POST /v1/admin/users/:/delete`, `POST /v1/admin/users/:/verified`, `POST /v1/admin/users/:/role` | |
| `GET /v1/admin/invitations`, `POST /v1/admin/invitations`, `DELETE /v1/admin/invitations/:` | |
| `GET /v1/admin/badges`, `PUT /v1/admin/badges/:`, `PUT /v1/admin/users/:/badges/:`, `DELETE /v1/admin/users/:/badges/:` | |
| `GET /v1/admin/reports`, `POST /v1/admin/reports/:`, `POST /v1/admin/content/:/:` | |
| `GET /v1/admin/appeals`, `POST /v1/admin/appeals/:` | |
| `GET /v1/admin/suspicious`, `POST /v1/admin/judge` | |
| `PATCH /v1/admin/games/:`, `PUT /v1/admin/metadata`, `GET /v1/admin/contributions`, `POST /v1/admin/contributions/:` | |
| `POST /v1/admin/announcements`, `DELETE /v1/admin/announcements/:` | |
| `GET /v1/admin/settings`, `PUT /v1/admin/settings/:`, `POST /v1/admin/backup` | |
