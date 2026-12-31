# Publishing HyperHLE Achievement

Nothing here is published yet: somebody with a Cloudflare account has to do
these steps once. Plan about an hour. **Everything here is free and needs no
bank card.** If a page asks you for one, stop: you don't need that page. The
only exception, photos in R2, is optional and described in [costs.md](costs.md).

You need a computer with [Node.js](https://nodejs.org) 24 and git, an account
at GitHub, and an account at [Cloudflare](https://dash.cloudflare.com/sign-up)
(the free plan).

## 1. Prepare

```
git clone https://github.com/KlugKlugTG/HyperHLE-Reborn
cd HyperHLE-Reborn/achievement-server
npm ci
npx wrangler login
```

The last command opens Cloudflare in your browser. Allow the access.

## 2. The databases

```
npx wrangler d1 create hyperhle-achievement
npx wrangler d1 create hyperhle-images
```

If you are asked whether wrangler should change your configuration, say no.
Each command prints a `database_id`. Enter both in `wrangler.jsonc`, in place
of the ones that begin with `00000000`: the first at `DB`, the second at
`IMAGES_DB`. They aren't secret.

## 3. Signing in with GitHub

HyperHLE doesn't offer this anymore: players choose a name and a password. The
server still has it for older versions, and for the role of the owner. It can
be left out if `ADMIN_ACCOUNT_IDS` has an administrator, see
[administration](administration.md).

Players press one button in HyperHLE, enter a short code on github.com, and are
signed in. This needs an "OAuth app", which is only a name that GitHub shows
them.

1. Open <https://github.com/settings/applications/new>.
2. Application name: `HyperHLE Achievement`. Homepage URL and authorization
   callback URL: `https://github.com/KlugKlugTG/HyperHLE-Reborn`. The callback
   isn't used.
3. **Switch on "Enable Device Flow"**, and register it.
4. Enter the **Client ID** as `GITHUB_CLIENT_ID` in `wrangler.jsonc`. It isn't
   secret. A client secret isn't needed: don't make one.

Who has which role is in `wrangler.jsonc`, too:

- `OWNER_GITHUB_ID`: **the owner of the project. This is empty and must be
  filled in by the owner.** Open `https://api.github.com/users/YOUR-NAME` in a
  browser and take the number after `"id"`.
- `ADMIN_GITHUB_IDS`: KlugKlugTG (236117407) and TimofeyLednev (132895841) are
  there already. If one of them is the owner, that number belongs in
  `OWNER_GITHUB_ID` instead.

Only the number counts, never a name: names at GitHub can be changed and taken
by somebody else.

## 4. The repository for backups

1. Make a new **private** repository at GitHub, for example
   `hyperhle-backups`, with a README so that it isn't empty. It must not be
   this repository. The server refuses to write into a public one.
2. Enter its name as `BACKUP_REPOSITORY` in `wrangler.jsonc`, for example
   `KlugKlugTG/hyperhle-backups`.
3. Open <https://github.com/settings/personal-access-tokens/new>. Expiration:
   "No expiration". Repository access: "Only select repositories", and only
   the new one. Permissions: "Contents", "Read and write". Generate it, and
   keep the page open for the next step.

An organization can forbid tokens without an expiration. Then use a repository
in your personal account, or the backups stop when it ends. The administrators
get a notification if that happens.

## 5. The secrets

```
npm run new-key
npx wrangler secret put SECRET_KEY
npm run new-key
npx wrangler secret put BACKUP_KEY
npx wrangler secret put BACKUP_TOKEN
```

Each `new-key` prints a random key for the command after it. The first time,
wrangler asks whether it should create the Worker: say yes.

**Write down both keys at a safe place**, such as a password manager:

- Without `SECRET_KEY`, nobody could sign in with a password after a move to
  another server.
- Without `BACKUP_KEY`, nobody can open the backups, including you.

Never put them into a file in this repository, into an issue or into a chat.

## 6. Publish

```
npm run check-config
npm run deploy
```

The first command says what is missing. The second makes the tables, and
publishes the server. It prints the address, such as
`https://hyperhle-achievement.your-name.workers.dev`. The first time, it may
ask you to choose `your-name`.

## 7. Tell HyperHLE

Build HyperHLE with the address, so that nobody has to enter it: in this
repository at GitHub, open "Settings", "Secrets and variables", "Actions",
"Variables", and make one with the name `HYPERHLE_ACHIEVEMENT_SERVER` and the
address. The next builds use it instead of the one in
`.github/workflows/HyperHLE_release.yml`. The address isn't secret.

Players never see or enter it. For tests, the option
`--achievement-server=https://…` takes another one.

## 8. The first sign-in

1. In HyperHLE, open "Achievements" and create an account. Enter its number
   as `ADMIN_ACCOUNT_IDS` and publish again: you are an administrator some
   minutes later.
2. Open "More", "Account", "Security", and turn on two-factor authentication.
   "Administration" needs it. Keep the recovery codes.
3. Everybody can join at first. In "Administration", "Settings", the owner can
   allow only those with an invitation, or nobody.
4. "Administration" shows the last backup. The first one begins by itself
   within half an hour after publishing. Look there the next day, too.

Commit your changes of `wrangler.jsonc` to the repository, so that later
updates use them.

## Publishing from GitHub

Later updates can also be published with a button. GitHub Actions only does the
publishing: nothing runs there afterwards.

1. At Cloudflare, open "Manage account", "Account API tokens", "Create Token".
   Take the template "Edit Cloudflare Workers", and add the permissions
   "Account, D1, Edit". Restrict it to your account.
2. In this repository at GitHub, open "Settings", "Environments", and make one
   with the name `achievement`. Add yourself as a required reviewer, and add
   the secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` (the long
   number in the address of Cloudflare's dashboard).
3. Open "Actions", "Publish HyperHLE Achievement", "Run workflow".
