# Backups, restoring and moving

Once a day, the server writes a complete backup into your private repository
at GitHub (see [deployment.md](deployment.md#5-the-repository-for-backups)).
It contains the databases and all photos. It's independent of Cloudflare: if
the account there is lost, the backup is still there.

- Everything is encrypted (AES-256-GCM) with the `BACKUP_KEY`. GitHub can't
  read it, and neither can somebody who gets a copy.
- Each commit is a complete backup, so you can return to any day.
- Sessions, sign-in attempts and the like aren't in it. After a restore,
  everybody signs in again.
- It's made in small steps. What didn't change isn't sent again. A workflow in
  the private repository asks for them, once a day.
- "Administration" shows the last ones and has a button for one right now. The
  administrators get a notification if one fails five times in a row, or if
  there was none for three days.

Try once a year whether you can open a backup, with step 1 and 2 below.

## Restoring

1. Get a copy of the repository. For an older backup, use `git checkout` with
   its commit afterwards.

   ```
   git clone --branch backup https://github.com/YOU/hyperhle-backups
   ```

2. Open it. This changes nothing on any server.

   ```
   cd HyperHLE-Reborn/achievement-server
   BACKUP_KEY=… node scripts/restore.mjs ../../hyperhle-backups ../../restored
   ```

   It checks that every file is there and undamaged, and writes:

   - `database.sqlite`: everything, as a usual SQLite file
   - `images/`: the photos as `.webp` files
   - `database.sql` and `images.sql`: the same for a new server

3. Make two **new** databases as in step 2 of
   [deployment.md](deployment.md#2-the-databases), with other names, and enter
   their names and numbers in `wrangler.jsonc`. The old ones stay untouched
   until you are sure.

4. Make the tables, and fill them. If the backup is from an older version, use
   the version of this repository from that time for this step.

   ```
   npx wrangler d1 migrations apply DB --remote
   npx wrangler d1 migrations apply IMAGES_DB --remote
   npx wrangler d1 execute DB --remote --file ../../restored/database.sql
   npx wrangler d1 execute IMAGES_DB --remote --file ../../restored/images.sql
   ```

5. `npm run deploy`

Use the same `SECRET_KEY` as before. With another one, passwords and second
factors don't work anymore, and members need a sign-in with GitHub or a
recovery code from an administrator.

For a mistake from the last 7 days, Time Travel is quicker: see
[updating.md](updating.md).

## Moving to another host

Nothing depends on data that only Cloudflare could read:

- The data is a usual SQLite file and a directory with pictures.
- The server is a program for the open-source runtime
  [workerd](https://github.com/cloudflare/workerd), which runs on any Linux
  computer. The tests here use it that way. It needs a proxy in front of it
  that sets the header `CF-Connecting-IP`, as Cloudflare does, and removes the
  one that clients send.

To stay independent of an address, use a domain of your own from the start
("Custom domains" of the Worker; a domain costs money every year). With the
free `workers.dev` address, a move needs a new build of HyperHLE with the new
address. HyperHLE then sends everything that it has to the new server.

Every member can also save all of their own data: "Achievements", "More",
"Account", "Save My Data".

## What else the private repository does

Its workflow `watch.yml` asks the server every hour whether it is well, and
opens an issue if not. It also calls `POST /v1/refresh` with its token, so that
the server can read new files of the achievement database: without a token,
GitHub refuses most requests from Cloudflare.
