# Running HyperHLE Achievement

## Roles

| Role | Can do |
|---|---|
| member | play, post, comment, vote, follow, report |
| contributor | also: propose changes to the achievement database in HyperHLE |
| moderator | also: handle reports and appeals, remove and restore posts and comments, warn, restrict and suspend members, judge suspicious scores, read the audit log |
| administrator | also: invitations, make contributors, badges, announcements, settings, the achievement database, deleting accounts, backups, errors |
| owner | also: make moderators and administrators, reset a second factor, decide who can register |

- Nobody can act on somebody with the same or a higher role. The owner can't be
  suspended, deleted or demoted by anybody. The database itself refuses it,
  too.
- The roles of the owner and the first administrators come from the
  configuration of the server (`OWNER_GITHUB_ID`, `ADMIN_GITHUB_IDS`) after
  GitHub has confirmed the number of the account.
- HyperHLE itself no longer signs in with GitHub. For accounts with a password,
  `ADMIN_ACCOUNT_IDS` takes their permanent numbers on this server ("Number" of a
  member in "Administration"). Names don't work there on purpose: names can be
  changed and taken.
- Everything in "Administration" needs two-factor authentication, needs a
  reason, and is in the audit log. Deleting an account and changing a role need
  the name of the account as a confirmation.
- If the owner loses the GitHub account: enter another number as
  `OWNER_GITHUB_ID` and publish. An account that it doesn't name any more is a
  normal player again some minutes later. Whoever can publish decides about this, so
  protect the Cloudflare account with a second factor.

## Moderating

1. "Reports" has what members have reported. Look at the post and at what is
   around it.
2. Remove it if it breaks the rules. It stays in the database and can be
   restored. Replies to it stay visible.
3. If necessary: warning, mute (no posts and comments), no part in
   leaderboards, suspension (with an end) or ban. The member sees the reason
   and can appeal. Somebody else than the first moderator should decide about
   the appeal.

"Suspicious" has scores and achievements that can't be true, or are very odd.
They don't count for rankings until somebody decides. HyperHLE runs on the
player's own device, so **a server can never be sure that a score is genuine**.
Every entry shows how it came here: see [architecture.md](architecture.md#trust).

## Security

- Passwords are hashed on the device with Argon2id and a random salt, and once
  more on the server with the `SECRET_KEY`. The server never sees them.
- A stolen refresh token that is used twice ends the session.
- Second factors are encrypted in the database.
- Private things never go into this public repository. There is a check for it
  in `scripts/check-config.mjs`.
- If a secret became known: `BACKUP_TOKEN` can be
  replaced at any time (make a new one, `npx wrangler secret put …`, delete the
  old one). With a new `BACKUP_KEY`, older backups still need the old one. A
  new `SECRET_KEY` makes all passwords and second factors invalid.
- Once an hour, the server looks for signs of an attack: many failed sign-ins,
  new accounts, password resets, errors or requests over a limit, and a change
  of who is administrator or moderator (`src/guard.ts`). The administrators get
  a notification. It never locks out anybody itself.
- A bot at GitHub asks the server every 15 minutes whether it is well
  (`.github/workflows/achievement-watch.yml`). If not, it opens an issue, and
  closes it when the server works again. GitHub sends an e-mail about it to
  those who watch the repository.
- GitHub removes a token that wasn't used for a year. The daily backup uses
  it, so this only happens if backups have stopped for that long.

Report security problems of the software privately to the administrators, not in
a public issue.

## Problems

| What you see | What to do |
|---|---|
| "The server has reached its limit for today" | It continues at 0:00 UTC. "Administration" shows which limit it was. |
| "Something went wrong here (1a2b3c4d)" | "Administration", "Errors" has the details under this number. |
| Signing in with GitHub fails | "Enable Device Flow" must be on in the OAuth app at GitHub, and `GITHUB_CLIENT_ID` must be the one of this app. |
| A backup failed | The reason is in "Administration". `401` or `403`: the token is wrong or has ended. `404`: the name of the repository is wrong, or the token isn't for it. |
| Everything answers with an error after publishing | `npx wrangler tail` shows what happens. `npx wrangler rollback` returns to the version before. |
| HyperHLE says that it can't reach the server | Open the address with `/v1/server` at the end in a browser. In HyperHLE, "Achievements", "More", "Account" shows the address that it uses. |
| A new game from the database is missing | The server looks once an hour. Files with a mistake are in "Errors". |
