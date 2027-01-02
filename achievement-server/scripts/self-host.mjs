// The server on a computer of your own, without an account at Cloudflare. It
// is the same program in the same runtime. Everything is in one folder.
//   DATA=/var/lib/hyperhle PORT=8787 node scripts/self-host.mjs
// It only listens to this computer: a web server with HTTPS has to be in front
// of it. See docs/self-hosting.md.

import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";
import { Miniflare, convertV4MiniflareOptions } from "miniflare";
import { unstable_splitSqlQuery as split } from "wrangler";
import { root } from "./lib.mjs";

const TURN = 600_000;
const KEPT = 7;

/** Only what isn't there yet, each file completely or not at all. */
async function migrate(db, directory) {
    await db
        .prepare("CREATE TABLE IF NOT EXISTS d1_migrations (id INTEGER PRIMARY KEY, name TEXT UNIQUE)")
        .run();
    const { results } = await db.prepare("SELECT name FROM d1_migrations").all();
    const done = new Set(results.map((row) => row.name));
    for (const file of readdirSync(new URL(`${directory}/`, root)).sort()) {
        if (done.has(file)) continue;
        const text = readFileSync(new URL(`${directory}/${file}`, root), "utf8");
        await db.batch([
            ...split(text).map((query) => db.prepare(query)),
            db.prepare("INSERT INTO d1_migrations (name) VALUES (?)").bind(file),
        ]);
        console.log(`Database: ${directory}/${file}`);
    }
}

/** Passwords can't be checked without it, so it is made only once. */
function secretKey(data) {
    const file = join(data, "secret-key");
    if (!existsSync(file)) {
        writeFileSync(file, randomBytes(32).toString("base64"), { mode: 0o600, flag: "wx" });
    }
    return readFileSync(file, "utf8").trim();
}

/** A copy of the databases for each day, next to them. This helps against
 * mistakes, and not if the disk breaks. */
export function copyDatabases(data, day = new Date().toISOString().slice(0, 10)) {
    const copies = join(data, "copies");
    const target = join(copies, day);
    if (existsSync(join(target, "complete"))) return false;
    rmSync(target, { recursive: true, force: true });
    mkdirSync(target, { recursive: true, mode: 0o700 });
    const files = readdirSync(join(data, "storage"), { recursive: true })
        .filter((file) => file.endsWith(".sqlite") && !file.endsWith("metadata.sqlite"));
    for (const [n, file] of files.entries()) {
        const db = new DatabaseSync(join(data, "storage", file), { readOnly: true });
        try {
            db.prepare("VACUUM INTO ?").run(join(target, `${n}.sqlite`));
        } finally {
            db.close();
        }
    }
    writeFileSync(join(target, "complete"), "");
    const days = readdirSync(copies).filter((name) => /^\d{4}-\d\d-\d\d$/.test(name)).sort();
    for (const old of days.slice(0, -KEPT)) rmSync(join(copies, old), { recursive: true });
    return true;
}

export async function start({ data, port, vars = {} }) {
    mkdirSync(data, { recursive: true, mode: 0o700 });
    const bundle = await build({
        entryPoints: [fileURLToPath(new URL("src/index.ts", root))],
        bundle: true,
        format: "esm",
        write: false,
        external: ["node:*", "cloudflare:*"],
        logLevel: "silent",
    });
    const mf = new Miniflare(convertV4MiniflareOptions({
        modules: true,
        script: bundle.outputFiles[0].text,
        compatibilityDate: "2026-09-01",
        compatibilityFlags: ["nodejs_compat"],
        host: "127.0.0.1",
        port,
        d1Databases: ["DB", "IMAGES_DB"],
        resourcePersistencePath: join(data, "storage"),
        bindings: { ...vars, SECRET_KEY: secretKey(data), SELF_HOSTED: "1" },
    }));
    await migrate(await mf.getD1Database("DB"), "migrations");
    await migrate(await mf.getD1Database("IMAGES_DB"), "image-migrations");
    const turn = async () => {
        const worker = await mf.getWorker();
        await worker.scheduled({ cron: "*/10 * * * *", scheduledTime: new Date() });
    };
    return { mf, turn };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    const data = process.env.DATA ?? fileURLToPath(new URL("self-hosted-data", root));
    const port = Number(process.env.PORT ?? 8787);
    const names = ["OWNER_GITHUB_ID", "ADMIN_GITHUB_IDS", "ADMIN_ACCOUNT_IDS", "GITHUB_CLIENT_ID"];
    const vars = Object.fromEntries(
        names.filter((name) => process.env[name]).map((name) => [name, process.env[name]]),
    );
    const { mf, turn } = await start({ data, port, vars });
    console.log(`Ready: http://127.0.0.1:${port} with the data in ${data}`);
    const work = async () => {
        try {
            await turn();
            if (copyDatabases(data)) console.log("Made the copy of the day");
        } catch (error) {
            console.error("Background work:", error);
        }
    };
    await work();
    const timer = setInterval(work, TURN);
    for (const signal of ["SIGINT", "SIGTERM"]) {
        process.once(signal, async () => {
            clearInterval(timer);
            await mf.dispose();
            process.exit(0);
        });
    }
}
