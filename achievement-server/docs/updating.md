# Updating without losing data

`npm run deploy` publishes a new version. It does this in an order in which
members keep everything:

1. It checks the configuration, the migrations and the types. If something is
   wrong, nothing was changed.
2. It prints a "bookmark" of the database. For **7 days**, the free plan can
   return to it: `npx wrangler d1 time-travel restore DB --bookmark=…`. This
   also undoes everything that members did after it.
3. It applies the new files in `migrations/`. Each is applied once, completely
   or not at all.
4. It publishes the server, then the website.

Data isn't part of a release: publishing never replaces the databases.

Before a larger update, press "Back up now" in "Administration" and wait until
it is finished, which takes about half an hour or more.

## Rules for changes of the database

- Never change a file in `migrations/` that was published. Add a new one with
  the next number.
- Add columns and tables. Don't remove or rename them: the old server still
  runs for a moment with the new database.
- `npm run check` refuses migrations that could remove data, such as `DROP
  TABLE` and `DELETE FROM`. If it's really needed, move the data first and add
  the line `-- reviewed: why no data is lost`.
- `tests/backup.test.mjs` makes sure that every table is in the backups, except
  for those in `SKIPPED` in `src/backup.ts`.

If the new version doesn't work, `npx wrangler rollback` returns to the
previous server. The database stays as it is, which works because of the rules
above.
