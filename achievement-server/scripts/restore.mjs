// Opens a backup: makes a usual SQLite file, the photos, and SQL files for a
// new server out of a copy of the backup repository.
//
//   BACKUP_KEY=… node scripts/restore.mjs COPY-OF-THE-REPOSITORY NEW-DIRECTORY
//
// It changes nothing on any server. docs/backups.md has the next steps.

import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { newDatabase, removeOrphans, statements, unseal } from "./lib.mjs";

const [from, to] = process.argv.slice(2);
if (!from || !to || !process.env.BACKUP_KEY) {
    console.error("BACKUP_KEY=… node scripts/restore.mjs COPY-OF-THE-REPOSITORY NEW-DIRECTORY");
    process.exit(2);
}
if (existsSync(to)) {
    console.error(`${to} exists already. Choose a new directory.`);
    process.exit(2);
}
const key = Buffer.from(process.env.BACKUP_KEY, "base64");
const manifest = JSON.parse(readFileSync(join(from, "manifest.json"), "utf8"));
if (manifest.format !== 1) throw new Error("This backup needs a newer version of this script");
const read = (name) => unseal(key, name.replace(/\.enc$/, ""), readFileSync(join(from, name)));

// Everything is read before anything is written.
const parts = manifest.tables.map((table) => {
    const directory = join(from, "data", table);
    const names = existsSync(directory) ? readdirSync(directory).sort() : [];
    return names.map((name) => read(`data/${table}/${name}`).toString("utf8"));
});
const imageDirectory = join(from, "images");
const images = existsSync(imageDirectory) ? readdirSync(imageDirectory).sort() : [];
const photos = images.map((name) => [basename(name, ".webp.enc"), read(`images/${name}`)]);
const count = parts.flat().length + photos.length;
if (count !== manifest.files) {
    throw new Error(`The backup has ${manifest.files} files, but ${count} are here`);
}

mkdirSync(join(to, "images"), { recursive: true });
const db = newDatabase(join(to, "database.sqlite"), "migrations", manifest.migrations.at(-1));
db.exec("BEGIN");
for (const text of parts.flat()) db.exec(text);
const orphans = removeOrphans(db);

// The photos are in the second database on the new server, wherever they
// were before.
const imageDb = newDatabase(":memory:", "image-migrations");
const known = new Set(db.prepare("SELECT id FROM images").all().map((row) => row.id));
let used = 0;
for (const [id, data] of photos) {
    if (!known.delete(id)) continue;
    used++;
    writeFileSync(join(to, "images", `${id}.webp`), data);
    imageDb.prepare("INSERT INTO image_data VALUES (?, ?)").run(id, data.toString("base64"));
}
// Without its picture, an entry is of no use.
for (const id of known) {
    db.prepare("DELETE FROM images WHERE id = ?").run(id);
    db.prepare("UPDATE users SET avatar = NULL WHERE avatar = ?").run(id);
    db.prepare("UPDATE posts SET image = NULL WHERE image = ?").run(id);
}
db.exec("UPDATE images SET store = 'd1'");
db.exec("COMMIT");
const check = db.prepare("PRAGMA integrity_check").get().integrity_check;
if (check !== "ok") throw new Error(`The database is damaged: ${check}`);

const write = (name, source, tables) => {
    const lines = ["PRAGMA defer_foreign_keys = true;"];
    for (const table of tables) lines.push(...statements(source, table));
    writeFileSync(join(to, name), `${lines.join("\n")}\n`);
};
write("database.sql", db, manifest.tables);
write("images.sql", imageDb, ["image_data"]);

console.log(`The backup of ${manifest.created} is complete and can be read.`);
for (const table of ["users", "events", "posts", "comments"]) {
    console.log(`  ${table}: ${db.prepare(`SELECT count(*) AS n FROM ${table}`).get().n}`);
}
console.log(`  photos: ${used}`);
if (orphans) console.log(`  ${orphans} entries referred to something deleted and were left out`);
if (known.size) console.log(`  ${known.size} photos are missing`);
console.log(`It is in ${to}`);
