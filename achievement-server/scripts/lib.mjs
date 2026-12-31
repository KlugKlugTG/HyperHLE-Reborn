// What several scripts need. Only Node.js itself, so that a backup can be
// read even if everything else is gone.

import { createDecipheriv, createHmac } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";

export const root = new URL("../", import.meta.url);

/** Opens a file that seal() in src/crypto.ts has closed. */
export function unseal(key, name, data) {
    if (key.length !== 32) throw new Error("The BACKUP_KEY must be 32 bytes in base64");
    if (data.subarray(0, 4).toString() !== "HLE1") throw new Error(`${name} isn't a backup`);
    const secret = createHmac("sha256", key).update("encryption").digest();
    const decipher = createDecipheriv("aes-256-gcm", secret, data.subarray(4, 16));
    decipher.setAAD(Buffer.from(`${name}\0`));
    decipher.setAuthTag(data.subarray(-16));
    try {
        return Buffer.concat([decipher.update(data.subarray(16, -16)), decipher.final()]);
    } catch {
        throw new Error(`${name} can't be opened: the key is wrong or the file is damaged`);
    }
}

/** An empty database, made by the migrations up to `last`. */
export function newDatabase(path, directory, last) {
    const db = new DatabaseSync(path, { enableForeignKeyConstraints: false });
    for (const file of readdirSync(new URL(`${directory}/`, root)).sort()) {
        if (last === undefined || file <= last) {
            db.exec(readFileSync(new URL(`${directory}/${file}`, root), "utf8"));
        }
    }
    return db;
}

const quoted = (name) => `"${name.replaceAll('"', '""')}"`;
const literal = (text) => `'${text.replaceAll("'", "''")}'`;
/** D1 takes statements of up to 100 KB. */
const PART = 40_000;

/** The rows of a table as SQL for D1. Long texts come in parts. */
export function* statements(db, table) {
    const columns = db.prepare("SELECT name, pk FROM pragma_table_info(?)").all(table);
    const names = columns.map((column) => quoted(column.name));
    const keys = columns.filter((column) => column.pk).map((column) => column.name);
    const values = names.map((name) => `quote(${name}) AS ${name}`);
    const lengths = columns.map(({ name }, i) => `length(${quoted(name)}) AS "length ${i}"`);
    const where = keys.map((name) => `${quoted(name)} IS ?`).join(" AND ");
    const text = db.prepare(`SELECT ${names.join(", ")} FROM ${quoted(table)} WHERE ${where}`);
    const raw = db.prepare(`SELECT ${keys.map(quoted).join(", ")} FROM ${quoted(table)}`);
    raw.setReadBigInts(true);
    for (const key of raw.iterate()) {
        const id = keys.map((name) => key[name]);
        const row = db
            .prepare(`SELECT ${[...values, ...lengths].join(", ")} FROM ${quoted(table)} WHERE ${where}`)
            .get(...id);
        const rest = [];
        const first = columns.map(({ name }, i) => {
            if (!(row[`length ${i}`] > PART)) return row[name];
            // By characters, so that none is cut.
            const letters = [...text.get(...id)[name]];
            for (let at = PART / 4; at < letters.length; at += PART / 4) {
                const part = literal(letters.slice(at, at + PART / 4).join(""));
                const place = keys.map((key) => `${quoted(key)} = ${row[key]}`).join(" AND ");
                const column = quoted(name);
                rest.push(`UPDATE ${table} SET ${column} = ${column} || ${part} WHERE ${place};`);
            }
            return literal(letters.slice(0, PART / 4).join(""));
        });
        yield `INSERT INTO ${table} (${names.join(", ")}) VALUES (${first.join(",")});`;
        yield* rest;
    }
}

/** What refers to something that isn't there: a backup takes some hours, and
 * members can delete things meanwhile. */
export function removeOrphans(db) {
    let count = 0;
    for (;;) {
        const rows = db.prepare("PRAGMA foreign_key_check").all();
        if (!rows.length) return count;
        for (const row of rows) {
            if (row.rowid !== null) {
                count += db
                    .prepare(`DELETE FROM ${quoted(row.table)} WHERE rowid = ?`)
                    .run(row.rowid).changes;
                continue;
            }
            // Tables without row numbers: by the reference itself.
            const [reference] = db
                .prepare("SELECT * FROM pragma_foreign_key_list(?) WHERE id = ?")
                .all(row.table, row.fkid);
            const [target] = db
                .prepare("SELECT name FROM pragma_table_info(?) WHERE pk = 1")
                .all(row.parent);
            count += db
                .prepare(
                    `DELETE FROM ${quoted(row.table)} WHERE ${quoted(reference.from)} NOT IN
                     (SELECT ${quoted(reference.to ?? target.name)} FROM ${quoted(row.parent)})`,
                )
                .run().changes;
        }
    }
}
