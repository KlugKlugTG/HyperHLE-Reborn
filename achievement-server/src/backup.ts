/** Daily backups, in a private repository at GitHub that has nothing to do
 * with the rest: it still exists if this server or its account doesn't.
 *
 * Everything in it is encrypted with a key that GitHub doesn't have. The free
 * plan allows little computing time at once, so a backup is made in small
 * steps, one every few minutes. What didn't change isn't sent again.
 *
 * scripts/restore.mjs makes a usual SQLite file and pictures from it. */

import type { Context, Env } from "./context";
import { fromBase64, seal, toBase64, toHex } from "./crypto";
import { Database, type Row, now } from "./db";
import { Refused, route } from "./http";
import { getImage } from "./images";
import { update } from "./metadata";
import { tellAdministrators } from "./usage";

const DAY = 24 * 3600;
/** For one step. */
const MAX_FILES = 6;
const MAX_IMAGES = 4;
const MAX_BYTES = 400_000;
const PAGE_ROWS = 1000;
const PAGE_BYTES = 1_000_000;
/** What is only needed for a moment, and what is about the backup itself. */
const SKIPPED = `sessions used_refresh_tokens github_codes rate_limits errors usage cache
    owner_change backups backup_files backup_images d1_migrations`.split(/\s+/);

/** Where the backups are. The default branch has the workflow that asks for
 * them, which the token of a workflow can't write. */
const BRANCH = "backup";

export const isConfigured = (env: Env) => !!(env.BACKUP_REPOSITORY && env.BACKUP_KEY);

async function github(env: Env, method: string, path: string, body?: unknown): Promise<Row> {
    const answer = await ask(env, method, path, body);
    if (!answer.ok) throw new Error(`GitHub: ${answer.status} for ${method} ${path || "/"}`);
    return answer.json();
}
function ask(env: Env, method: string, path: string, body?: unknown): Promise<Response> {
    return fetch(`https://api.github.com/repos/${env.BACKUP_REPOSITORY}${path}`, {
        method,
        headers: {
            Authorization: `Bearer ${env.BACKUP_TOKEN}`,
            Accept: "application/vnd.github+json",
            "User-Agent": "hyperhle-achievement",
            "X-GitHub-Api-Version": "2022-11-28",
        },
        body: body ? JSON.stringify(body) : undefined,
    });
}

/** The name that git has for this content. */
async function gitSha(data: Uint8Array): Promise<string> {
    const header = new TextEncoder().encode(`blob ${data.length}\0`);
    return toHex(await crypto.subtle.digest("SHA-1", Buffer.concat([header, data])));
}

/** Returns its name. `old` is the one that is already there. */
async function upload(env: Env, path: string, data: Uint8Array, old?: string): Promise<string> {
    const sealed = await seal(fromBase64(env.BACKUP_KEY!), path.replace(/\.enc$/, ""), data);
    const sha = await gitSha(sealed);
    if (sha === old) return sha;
    const body = { content: toBase64(sealed), encoding: "base64" };
    const blob = await github(env, "POST", "/git/blobs", body);
    if (blob.sha !== sha) throw new Error(`${path} didn't arrive correctly`);
    return sha;
}

async function tables(db: Database): Promise<string[]> {
    const rows = await db.all(
        `SELECT name FROM sqlite_schema WHERE type = 'table'
         AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT LIKE '\\_cf\\_%' ESCAPE '\\'
         ORDER BY rootpage`,
    );
    return rows.map((row) => row.name).filter((name) => !SKIPPED.includes(name));
}

const quoted = (name: string) => `"${name.replaceAll('"', '""')}"`;

/** The next rows of a table as SQL. The database writes it, which doesn't
 * cost computing time here. */
async function dump(db: Database, table: string, after: string) {
    const columns = await db.all("SELECT name, pk FROM pragma_table_info(?) ORDER BY cid", table);
    const names = columns.map((column) => quoted(column.name));
    const keys = columns
        .filter((column) => column.pk)
        .sort((a, b) => a.pk - b.pk)
        .map((column) => quoted(column.name));
    const last = after ? JSON.parse(after) : [];
    const marks = keys.map((_, index) => `?${index + 1}`).join(", ");
    const row = (await db.one(
        `WITH lines AS (
             SELECT ${keys.join(", ")}, 'INSERT INTO ${table} (${names.join(", ")}) VALUES ('
                 || ${names.map((name) => `quote(${name})`).join(" || ',' || ")} || ');' AS line
             FROM ${quoted(table)} ${after ? `WHERE (${keys.join(", ")}) > (${marks})` : ""}
             ORDER BY ${keys.join(", ")} LIMIT ${PAGE_ROWS}),
         sizes AS (SELECT *, row_number() OVER w AS n, sum(octet_length(line)) OVER w AS size
             FROM lines WINDOW w AS (ORDER BY ${keys.join(", ")} ROWS UNBOUNDED PRECEDING)),
         page AS (SELECT * FROM sizes WHERE n = 1 OR size <= ${PAGE_BYTES} ORDER BY n)
         SELECT count(*) AS count, group_concat(line, char(10)) AS text,
             (SELECT json_array(${keys.join(", ")}) FROM page ORDER BY n DESC LIMIT 1) AS last,
             (SELECT count(*) FROM lines) AS total
         FROM page`,
        ...last,
    ))!;
    return {
        count: row.count as number,
        text: `${row.text ?? ""}\n`,
        last: row.last as string,
        done: row.count === row.total && row.total < PAGE_ROWS,
    };
}

export async function begin(db: Database): Promise<void> {
    await db.run(
        `INSERT INTO backups (started_at) SELECT ?
         WHERE NOT EXISTS (SELECT 1 FROM backups WHERE finished_at IS NULL)`,
        now(),
    );
}

/** Called every few minutes, if there is a token that always works, and else by
 * the route below. Returns whether there was something to do. */
export async function step(env: Env, pause = DAY - 3600, retry = pause): Promise<boolean> {
    if (!isConfigured(env) || !env.BACKUP_TOKEN) return false;
    const db = new Database(env.DB);
    let backup = await db.one("SELECT * FROM backups WHERE finished_at IS NULL ORDER BY id LIMIT 1");
    if (!backup) {
        const last = await db.one("SELECT * FROM backups ORDER BY id DESC LIMIT 1");
        // The first one begins at once: then mistakes in the configuration
        // are seen early.
        if (last && now() - last.started_at < (last.error ? retry : pause)) return false;
        await begin(db);
        backup = (await db.one("SELECT * FROM backups WHERE finished_at IS NULL"))!;
    }
    try {
        await advance(env, db, backup);
        if (backup.failures) await db.run("UPDATE backups SET failures = 0 WHERE id = ?", backup.id);
    } catch (error) {
        const failures = backup.failures + 1;
        const message = (error as Error).message.slice(0, 500);
        const query = "UPDATE backups SET failures = ?, error = ?, finished_at = ? WHERE id = ?";
        await db.run(query, failures, message, failures >= 5 ? now() : null, backup.id);
        if (failures === 5) await tellAdministrators(db, "backup_failed", { error: message });
    }
    return true;
}

async function advance(env: Env, db: Database, backup: Row): Promise<void> {
    if (!backup.step && !backup.after) {
        // It would be a mistake that can't be undone.
        const repository = await github(env, "GET", "");
        if (repository.private !== true) throw new Error("The backup repository isn't private");
    }
    const old = new Map(
        (
            await db.all(
                `SELECT path, sha FROM backup_files WHERE backup = (
                     SELECT max(id) FROM backups WHERE finished_at IS NOT NULL AND error = '')`,
            )
        ).map((row) => [row.path, row.sha]),
    );
    const names = await tables(db);
    let { step: index, after } = backup as { step: number; after: string };
    let bytes = 0;
    for (let files = 0; files < MAX_FILES && bytes < MAX_BYTES && index < names.length; ) {
        const table = names[index]!;
        const page = await dump(db, table, after);
        const changes: D1PreparedStatement[] = [];
        if (page.count) {
            const query = "SELECT count(*) FROM backup_files WHERE backup = ? AND path GLOB ?";
            const part = await db.value(query, backup.id, `data/${table}/*`);
            const path = `data/${table}/${String(part + 1).padStart(5, "0")}.sql.enc`;
            const data = new TextEncoder().encode(page.text);
            const sha = await upload(env, path, data, old.get(path));
            changes.push(db.query("INSERT INTO backup_files VALUES (?, ?, ?)", backup.id, path, sha));
            files++;
            bytes += data.length;
        }
        after = page.done ? "" : page.last;
        if (page.done) index++;
        changes.push(
            db.query("UPDATE backups SET step = ?, after = ? WHERE id = ?", index, after, backup.id),
        );
        await db.batch(changes);
    }
    if (index < names.length) return;

    const waiting = await db.all(
        `SELECT id, store FROM images WHERE id NOT IN (SELECT image FROM backup_images)
         ORDER BY at LIMIT ${MAX_IMAGES + 1}`,
    );
    if (waiting.length) {
        if (bytes) return;
        for (const image of waiting.slice(0, MAX_IMAGES)) {
            const data = await getImage(env, image);
            // It was removed in this moment.
            if (!data) continue;
            const sha = await upload(env, `images/${image.id}.webp.enc`, data);
            await db.run("INSERT OR IGNORE INTO backup_images VALUES (?, ?)", image.id, sha);
        }
        return;
    }
    await finish(env, db, backup);
}

async function finish(env: Env, db: Database, backup: Row): Promise<void> {
    await db.run("DELETE FROM backup_images WHERE image NOT IN (SELECT id FROM images)");
    const files = await db.all(
        `SELECT path, sha FROM backup_files WHERE backup = ?
         UNION ALL SELECT 'images/' || image || '.webp.enc', sha FROM backup_images`,
        backup.id,
    );
    const date = new Date(backup.started_at * 1000).toISOString();
    const manifest = {
        format: 1,
        created: date,
        migrations: (await db.all("SELECT name FROM d1_migrations ORDER BY id")).map(
            (row) => row.name,
        ),
        tables: await tables(db),
        files: files.length,
    };
    const entry = (path: string) => ({ path, mode: "100644", type: "blob" });
    const tree = await github(env, "POST", "/git/trees", {
        tree: [
            ...files.map((file) => ({ ...entry(file.path), sha: file.sha })),
            { ...entry("manifest.json"), content: `${JSON.stringify(manifest, null, 2)}\n` },
            { ...entry("README.md"), content: README },
        ],
    });
    const head = await ask(env, "GET", `/git/ref/heads/${BRANCH}`);
    if (!head.ok && head.status !== 404) throw new Error(`GitHub: ${head.status} for the branch`);
    const parent = head.ok ? ((await head.json()) as Row).object.sha : null;
    const commit = await github(env, "POST", "/git/commits", {
        message: `Backup of ${date.slice(0, 10)}`,
        tree: tree.sha,
        parents: parent ? [parent] : [],
    });
    if (parent) await github(env, "PATCH", `/git/refs/heads/${BRANCH}`, { sha: commit.sha });
    else await github(env, "POST", "/git/refs", { ref: `refs/heads/${BRANCH}`, sha: commit.sha });
    await db.batch([
        db.query(
            "UPDATE backups SET finished_at = ?, result = ?, error = '' WHERE id = ?",
            now(),
            commit.sha,
            backup.id,
        ),
        // Only the last ones are needed to compare.
        db.query("DELETE FROM backups WHERE id < ?", backup.id - 20),
        db.query("DELETE FROM backup_files WHERE backup < ?", backup.id),
    ]);
}

/** A workflow in the private repository calls with the token that GitHub gives
 * it, which ends with its run. So nobody has to make, keep and renew one. The
 * token is the proof: only those of the repository from the configuration can
 * see that one. Returns it. */
async function workflow(c: Context): Promise<string> {
    await c.limit("backup", c.address, 400, 3600);
    const token = /^Bearer ([\w.-]{20,2000})$/.exec(c.request.headers.get("Authorization") ?? "")?.[1];
    if (!token || !isConfigured(c.env)) throw new Refused(403, "forbidden", "This isn't allowed");
    const env = { ...c.env, BACKUP_TOKEN: token };
    const repository = await ask(env, "GET", "");
    if (!repository.ok || ((await repository.json()) as Row).private !== true) {
        throw new Refused(403, "forbidden", "This isn't allowed");
    }
    return token;
}

/** Makes the next part of a backup. It only goes to the repository from the
 * configuration, and only with a token that can write there. See
 * docs/backups.md. */
route("POST", "/v1/backup", async (c) => {
    const env = { ...c.env, BACKUP_TOKEN: await workflow(c) };
    // Workflows don't begin on time, and can be started again after a failure.
    await step(env, DAY - 6 * 3600, 600);
    const last = await c.db.one("SELECT * FROM backups ORDER BY id DESC LIMIT 1");
    return { done: !!last?.finished_at, error: last?.error ?? "", commit: last?.result ?? "" };
});

/** Looks for changes in the achievement database. GitHub only allows a few
 * requests without a token, for all servers at Cloudflare together, so the
 * server alone is refused nearly always. */
route("POST", "/v1/refresh", async (c) => {
    return { left: await update(c.env, await workflow(c)) };
});

const README = `# Backups of HyperHLE Achievement

The server writes here once a day. Everything is encrypted with the
BACKUP_KEY of the server: without it, nobody can read this, also not GitHub.

To get the data back, see "Restoring" in achievement-server/docs/backups.md of
the HyperHLE repository. Each commit is a complete backup.
`;
