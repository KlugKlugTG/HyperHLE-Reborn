/** How much of the free plan is used, and what happens before it ends.
 *
 * Every process counts for itself and writes it down now and then, so these
 * numbers can miss a little. Cloudflare's dashboard has the exact ones. */

import type { Context, Env } from "./context";
import { Database, type Row, now, used } from "./db";
import { Refused } from "./http";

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
const DAILY = ["requests", "rows_read", "rows_written"];
const WARN = 0.7;
const ECONOMY = 0.85;
/** From which part of a daily limit on the server saves:
 * 1  Clients ask less often.
 * 2  Even less often, and there are no new photos.
 * 3  Only what is important: playing, unlocking, signing in and the
 *    administration. The rest is for members to look at, and has to wait.
 * So the limit itself, where nothing works anymore, stays far away. */
const STAGES = [0.6, ECONOMY, 0.93];
/** So much more than the part of the day that is over is too fast. */
const AHEAD = 0.15;

/** On a computer of one's own, nobody counts. */
let unlimited = false;
export function setUp(env: Env): void {
    unlimited = !!env.SELF_HOSTED;
}

/** What the last look at the database showed. */
let state = { stage: 0, economy: false, until: 0 };

export const today = () => new Date().toISOString().slice(0, 10);

/** Only one of so many requests writes the numbers down, and counts for all
 * of them: writing them all would be a large use of its own. Waiting until
 * there are more doesn't work, because processes end after a few requests. */
const SAMPLE = 10;

export async function record(env: Env, always = false): Promise<void> {
    const counts = always ? 1 : SAMPLE;
    if (!always && Math.random() * SAMPLE >= 1) {
        for (const name of Object.keys(used) as (keyof typeof used)[]) used[name] = 0;
        return;
    }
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
        part.requests * counts,
        part.rows_read * counts,
        part.rows_written * counts,
        part.writes * counts,
        part.reads * counts,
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

async function refresh(db: Database): Promise<typeof state> {
    if (unlimited || now() < state.until) return state;
    const parts = (await shares(db)) as Record<string, number>;
    const highest = Math.max(...DAILY.map((name) => parts[name]!));
    const day = (now() % 86400) / 86400;
    const isFast = highest > 0.3 && highest > day + AHEAD;
    const stage = STAGES.filter((share) => highest >= share).length;
    state = {
        stage: Math.max(stage, Number(isFast)),
        economy: Object.values(parts).some((part) => part >= ECONOMY),
        until: now() + 120,
    };
    return state;
}

export const stage = async (db: Database): Promise<number> => (await refresh(db)).stage;
/** Whether little is left of anything. Then there are no new photos. */
export const economy = async (c: Context): Promise<boolean> => (await refresh(c.db)).economy;

/** What works until the end, see STAGES. */
const IMPORTANT = /^\/v1\/(server|health|backup|refresh|sync|presence|(auth|account|admin)(\/|$))/;

export async function refuseUnimportant(c: Context): Promise<void> {
    if (IMPORTANT.test(c.url.pathname) || (await stage(c.db)) < 3) return;
    const message =
        "The server has nearly reached its free limit for today. Achievements and scores are " +
        "still saved. This page is back at 0:00 UTC.";
    throw new Refused(503, "economy", message);
}

/** Tells the administrators once a day. Called every few minutes. */
export async function warn(env: Env): Promise<void> {
    await record(env, true);
    if (unlimited) return;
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
