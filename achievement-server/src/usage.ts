/** How much of the free plan is used, and what happens before it ends.
 *
 * Every process counts for itself and writes it down now and then, so these
 * numbers can miss a little. Cloudflare's dashboard has the exact ones. */

import type { Context, Env } from "./context";
import { Database, type Row, now, used } from "./db";

/** https://developers.cloudflare.com/workers/platform/limits/
 * https://developers.cloudflare.com/d1/platform/limits/
 * https://developers.cloudflare.com/r2/pricing/ */
export const LIMITS = {
    // For each day.
    requests: 100_000,
    rows_read: 5_000_000,
    rows_written: 100_000,
    // For each month.
    writes: 1_000_000,
    reads: 10_000_000,
    // Altogether.
    database: 500 * 1024 * 1024,
};
const WARN = 0.7;
const ECONOMY = 0.85;

let writtenAt = 0;
/** What the last look at the database showed. */
let state = { economy: false, until: 0 };

export const today = () => new Date().toISOString().slice(0, 10);

/** Writes the numbers down, but not at every request: that would be a use of
 * its own. */
export async function record(env: Env, always = false): Promise<void> {
    if (!always && now() - writtenAt < 180 && used.requests < 50 && used.rows_read < 20_000) return;
    writtenAt = now();
    const part = { ...used };
    for (const name of Object.keys(used) as (keyof typeof used)[]) used[name] = 0;
    const db = new Database(env.DB);
    await db.run(
        `INSERT INTO usage (day, requests, rows_read, rows_written, writes, reads)
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (day) DO UPDATE SET
             requests = requests + excluded.requests, rows_read = rows_read + excluded.rows_read,
             rows_written = rows_written + excluded.rows_written,
             writes = writes + excluded.writes, reads = reads + excluded.reads`,
        today(),
        part.requests,
        part.rows_read,
        part.rows_written,
        part.writes,
        part.reads,
    );
}

/** The parts of each limit that are used, from 0 to 1. */
export async function shares(db: Database): Promise<Row> {
    const day = today();
    const results = await db.batch([
        db.query("SELECT requests, rows_read, rows_written FROM usage WHERE day = ?", day),
        db.query(
            "SELECT sum(writes) AS writes, sum(reads) AS reads FROM usage WHERE day >= ?",
            `${day.slice(0, 7)}-01`,
        ),
    ]);
    const numbers: Row = { ...results[0]!.results[0], ...results[1]!.results[0] };
    numbers.database = results[0]!.meta.size_after;
    return Object.fromEntries(
        Object.entries(LIMITS).map(([name, limit]) => [name, (numbers[name] ?? 0) / limit]),
    );
}

/** Whether little is left. Then there are no new photos, and clients ask less
 * often, so that signing in, playing and writing still work. */
export async function economy(c: Context): Promise<boolean> {
    if (now() >= state.until) {
        const values = Object.values(await shares(c.db)) as number[];
        state = { economy: values.some((value) => value >= ECONOMY), until: now() + 120 };
    }
    return state.economy;
}

/** Tells the administrators once a day. Called every few minutes. */
export async function warn(env: Env): Promise<void> {
    await record(env, true);
    const db = new Database(env.DB);
    const high = Object.fromEntries(
        Object.entries(await shares(db)).filter(([, share]) => (share as number) >= WARN),
    );
    if (!Object.keys(high).length) return;
    const query = "UPDATE usage SET warned = 1 WHERE day = ? AND NOT warned";
    if (await db.run(query, today())) await tellAdministrators(db, "usage", { shares: high });
}

export async function tellAdministrators(db: Database, kind: string, data: Row): Promise<void> {
    await db.run(
        `INSERT INTO notifications (user_id, kind, data, at)
         SELECT id, ?, ?, ? FROM users WHERE role IN ('administrator', 'owner')`,
        kind,
        data,
        now(),
    );
}
