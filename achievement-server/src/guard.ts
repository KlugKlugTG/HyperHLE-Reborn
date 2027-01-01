/** Looks for signs of an attack or a defect, and tells the administrators.
 * It changes nothing itself: a wrong alarm mustn't lock out anybody. What
 * stops attackers are the limits in the routes, see `Context.limit`.
 *
 * .github/workflows/achievement-watch.yml asks /v1/health from outside, for
 * when the whole server doesn't answer. */

import { Database, now } from "./db";
import { route } from "./http";
import { tellAdministrators } from "./usage";
import { HOLD_TOO_FAST } from "./validation";

const HOUR = 3600;
/** The same warning isn't repeated before this time. */
const PAUSE = 6 * HOUR;
/** The background work begins every ten minutes. */
const SILENCE = 45 * 60;
/** There is one a day, if GitHub begins its workflows on time. */
export const BACKUP_LATE = 36 * HOUR;

/** How many within an hour are unusual. One address alone can't reach most
 * of them because of the limits for each address. */
const UNUSUAL = {
    failed_login: [60, "Many failed sign-ins"],
    rate_limit: [30, "Many were stopped by a limit"],
    registered: [100, "Very many new accounts"],
    refresh_reuse: [10, "Stolen sign-ins may be in use"],
    password_reset: [15, "Many passwords were reset"],
    errors: [20, "Many errors on the server"],
} as const;

interface Notes {
    /** When each warning was given. */
    warned: Record<string, number>;
    /** Those with more rights than players, as "account role". */
    staff?: string;
    /** The last score and event that were looked at. */
    score?: number;
    event?: number;
}

async function note(db: Database, key: string, value: unknown): Promise<void> {
    await db.run(
        "INSERT INTO settings VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value",
        key,
        JSON.stringify(value),
    );
}

/** Shows from outside that the background work runs. */
export const heartbeat = (db: Database) => note(db, "heartbeat", now());

/** Called once an hour. */
export async function look(db: Database): Promise<void> {
    const since = now() - HOUR;
    const counts = Object.fromEntries(
        (
            await db.all(
                `SELECT kind, count(*) AS n FROM security_events WHERE at > ?1 GROUP BY kind
                 UNION ALL SELECT 'errors', count(*) FROM errors
                     WHERE at > ?1 AND request NOT LIKE 'GitHub:%'`,
                since,
            )
        ).map((row) => [row.kind, row.n as number]),
    );
    const staff = await db.value(
        `SELECT group_concat(id || ' ' || role, ',') FROM (SELECT id, role FROM users
         WHERE role IN ('moderator', 'administrator', 'owner') ORDER BY id)`,
    );
    const row = await db.value("SELECT value FROM settings WHERE key = 'guard'");
    const notes: Notes = row ? JSON.parse(row) : { warned: {} };
    // Notifications show their kind if HyperHLE doesn't know it. So this is
    // also readable in versions from before there was a guard.
    const messages: string[] = [];
    for (const [kind, [limit, title]] of Object.entries(UNUSUAL)) {
        const count = counts[kind] ?? 0;
        if (count < limit || now() - (notes.warned[kind] ?? 0) < PAUSE) continue;
        notes.warned[kind] = now();
        messages.push(`${title}: ${count} in an hour`);
    }
    if (notes.staff !== undefined && notes.staff !== (staff ?? "")) {
        messages.push("The administrators or moderators have changed");
    }
    notes.staff = staff ?? "";
    const held = await db.run(HOLD_TOO_FAST, notes.score ?? 0, now());
    const newest = (await db.one(
        `SELECT (SELECT count(*) FROM events WHERE seq > ? AND suspicion <> '') AS odd,
                (SELECT max(seq) FROM events) AS event, (SELECT max(id) FROM scores) AS score`,
        notes.event ?? 0,
    ))!;
    notes.score = newest.score ?? 0;
    notes.event = newest.event ?? 0;
    const odd = held + newest.odd;
    if (odd) messages.push(`Odd results wait for a decision in Administration: ${odd}`);
    for (const message of messages) await tellAdministrators(db, message, {});
    await note(db, "guard", notes);
}

/** For a watcher outside. It says nothing that helps an attacker. */
route("GET", "/v1/health", async (c) => {
    const row = (await c.db.one(
        `SELECT (SELECT value FROM settings WHERE key = 'heartbeat') AS beat,
                (SELECT max(finished_at) FROM backups WHERE error = '') AS backup`,
    ))!;
    const background = now() - (row.beat ? JSON.parse(row.beat) : 0) < SILENCE;
    const backup = !row.backup ? "none" : now() - row.backup > BACKUP_LATE ? "late" : "ok";
    const ok = background && backup !== "late";
    return Response.json(
        { ok, database: true, background, backup },
        { status: ok ? 200 : 503, headers: c.answerHeaders },
    );
});
