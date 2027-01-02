/** Exchanges what players did with their devices. See docs/api.md. */

import type { Context, Player } from "./context";
import { type Row, now, parsed } from "./db";
import {
    Fraction,
    GAME,
    ID,
    Refused,
    badRequest,
    choice,
    flag,
    integer,
    list,
    matching,
    maybe,
    route,
    shape,
    text,
} from "./http";
import { unread } from "./social";
import { recount, updateTotals } from "./totals";
import { stage } from "./usage";
import { BURST, PACE_TIME, type Event, oddScore, refusal, status } from "./validation";

const PAGE = 200;
export const PROVIDERS = ["game_center", "openfeint", "crystal", "gree", "heyzap", "gameloft_live"] as const;

const checkBody = shape({
    // The profile on the device. Only there to understand problems.
    profile: maybe(text(0, 200)),
    cursor: integer(0, Number.MAX_SAFE_INTEGER),
    events: list(
        shape({
            uuid: matching(ID, "must be a UUID"),
            kind: choice("progress", "score", "reset", "session"),
            game: matching(GAME, "isn't a bundle identifier"),
            version: text(0, 200, false),
            provider: choice("", ...PROVIDERS),
            subject: text(0, 200, false),
            value: (value: unknown): { value: string | null; integer: boolean } => {
                if (value === null) return { value: null, integer: true };
                if (typeof value === "bigint") return { value: String(value), integer: true };
                const number = value instanceof Fraction ? value.value : value;
                if (typeof number !== "number" || !Number.isFinite(number)) {
                    throw badRequest("value must be a number");
                }
                return { value: String(number), integer: Number.isInteger(value) };
            },
            at: integer(0, 1e12),
            assisted: flag,
        }),
        0,
        PAGE,
    ),
});

// Whole numbers and fractions stay what they are, and exact.
const EXACT = `CASE typeof(value) WHEN 'integer' THEN CAST(value AS TEXT)
    WHEN 'real' THEN format('%!.17g', value) END`;
const rawJson = (value: string | null): unknown =>
    value === null ? null : (JSON as unknown as { rawJSON(text: string): unknown }).rawJSON(value);

/** Rows of a query, from a list of objects in JSON. */
const from = (...names: string[]) =>
    `SELECT ${names.map((name) => `value ->> '${name}' AS ${name}`).join(", ")} FROM json_each(?1)`;

route("POST", "/v1/sync", async (c) => {
    const me = await c.me();
    const body = checkBody(await c.json(), "body");
    await c.limit("sync", me.id, 240, 3600, 5);
    if (await c.setting("maintenance", false)) {
        throw new Refused(503, "maintenance", "The server is being maintained");
    }
    const time = now();
    const rejected: Row[] = [];
    const events: Event[] = [];
    for (const { value, ...rest } of body.events) {
        const event: Event = { ...rest, ...value, status: "", suspicion: "" };
        const reason = refusal(event, time);
        if (reason) rejected.push({ uuid: event.uuid, reason });
        else events.push(event);
    }
    if (events.length) {
        // It has to be finished, even if nobody waits for the answer anymore.
        const work = store(c, me, events, time);
        c.execution.waitUntil(work.catch(() => {}));
        await work;
    }
    const rows = await c.db.all(
        `SELECT seq, uuid, kind, game, version, provider, subject, ${EXACT} AS value, at, assisted
         FROM events WHERE user_id = ? AND seq > ? ORDER BY seq LIMIT ?`,
        me.id,
        body.cursor,
        PAGE,
    );
    const sent = new Set(body.events.map((event) => event.uuid));
    return {
        accepted: events.map((event) => event.uuid),
        rejected,
        events: rows
            .filter((row) => !sent.has(row.uuid))
            .map(({ seq: _, ...row }) => ({
                ...row,
                value: rawJson(row.value),
                assisted: !!row.assisted,
            })),
        cursor: rows.at(-1)?.seq ?? body.cursor,
        more: rows.length === PAGE,
    };
});

/** The events of this request (?1), as they are in the database. In this order,
 * SQLite doesn't read all others of the player (?2), too. */
const SENT = `json_each(?1) j CROSS JOIN events e
    ON e.user_id = ?2 AND e.uuid = j.value ->> 'uuid'`;

const subjectOf = (row: Row) => `${row.game}\0${row.provider}\0${row.subject ?? row.id}`;

/** Some games report 41%, 42%, 43% and so on. When a later event in the same
 * request has at least as much, the earlier ones say nothing anymore, also not
 * after a reset. What unlocks something or was made with cheats is kept. */
function withoutSmallSteps(events: Event[]): Event[] {
    const last = new Map<string, Event>();
    for (const event of events) {
        if (event.kind !== "progress") continue;
        const other = last.get(subjectOf(event));
        if (!other || event.at >= other.at) last.set(subjectOf(event), event);
    }
    return events.filter((event) => {
        if (event.kind !== "progress" || event.assisted || Number(event.value) >= 100) return true;
        const later = last.get(subjectOf(event))!;
        return later === event || Number(later.value) < Number(event.value);
    });
}

/** Computes progress from all events (of the subjects in ?1), so their order
 * doesn't matter: devices that were offline send old ones after new ones. */
const FROM_HISTORY = `INSERT INTO progress
         WITH s AS (${from("game", "provider", "subject", "kind")}),
              -- Two parts, because each can use the index then.
              found AS (
                  SELECT x.* FROM (SELECT DISTINCT game, provider, subject FROM s
                                   WHERE kind = 'progress') s
                  CROSS JOIN events x ON x.user_id = ?2 AND x.game = s.game
                      AND x.provider = s.provider AND x.subject = s.subject
                  UNION
                  SELECT x.* FROM (SELECT DISTINCT game, provider FROM s
                                   WHERE kind = 'reset') s
                  CROSS JOIN events x ON x.user_id = ?2 AND x.game = s.game
                      AND x.provider = s.provider),
              e AS (SELECT * FROM found WHERE kind = 'progress'
                    AND at > coalesce((SELECT at FROM resets r WHERE r.user_id = found.user_id
                        AND r.game = found.game AND r.provider = found.provider), 0)),
              -- The event that unlocked it, or else the first one.
              f AS (SELECT *, row_number() OVER (PARTITION BY game, provider, subject
                        ORDER BY value >= 100 DESC, at, seq) AS place FROM e)
         SELECT ?2, game, provider, subject, max(value), min(CASE WHEN value >= 100 THEN at END),
                max(at), max(assisted), max(CASE place WHEN 1 THEN status END),
                max(CASE place WHEN 1 THEN suspicion END), 0
         FROM f WHERE true GROUP BY game, provider, subject
         ON CONFLICT DO UPDATE SET percent = excluded.percent,
             unlocked_at = excluded.unlocked_at, updated_at = excluded.updated_at,
             assisted = excluded.assisted,
             suspicion = CASE status WHEN 'reviewed' THEN suspicion ELSE excluded.suspicion END,
             status = CASE status WHEN 'reviewed' THEN status ELSE excluded.status END`;

/** Writes what `nextSteps` has computed, if nothing has changed since then.
 * As an UPDATE ... FROM, the database compares each step with all progress of
 * the player. This finds each one by its key. */
const NEXT_STEP = `INSERT INTO progress
    SELECT ?2, s.value ->> 'game', s.value ->> 'provider', s.value ->> 'subject',
           s.value ->> 'percent', s.value ->> 'unlocked_at', s.value ->> 'updated_at',
           s.value ->> 'assisted', s.value ->> 'status', s.value ->> 'suspicion', 0
    FROM json_each(?1) s CROSS JOIN progress p
    WHERE p.user_id = ?2 AND p.game = s.value ->> 'game'
        AND p.provider = s.value ->> 'provider' AND p.achievement = s.value ->> 'subject'
        AND p.updated_at = s.value ->> 'old' AND p.percent = s.value ->> 'was'
    ON CONFLICT DO UPDATE SET percent = excluded.percent, unlocked_at = excluded.unlocked_at,
        updated_at = excluded.updated_at, assisted = excluded.assisted,
        status = excluded.status, suspicion = excluded.suspicion`;

/** Some games report each small step. Reading the whole history every time
 * would be a waste: what is later than all before only has to be added to it.
 * It gives the same as FROM_HISTORY. The rest is "slow". */
function nextSteps(events: Event[], reached: Map<string, Row>): { steps: Row[]; slow: Event[] } {
    const resets = new Set(
        events.filter(({ kind }) => kind === "reset").map((event) => `${event.game}\0${event.provider}`),
    );
    const steps = new Map<string, Row>();
    const left = new Set<string>();
    for (const event of events) {
        if (event.kind !== "progress") continue;
        const key = subjectOf(event);
        const before = reached.get(key);
        const row = steps.get(key) ?? { ...before, old: before?.updated_at, was: before?.percent };
        if (!before || event.at < row.updated_at || resets.has(`${event.game}\0${event.provider}`)) {
            left.add(key);
            continue;
        }
        const value = Number(event.value);
        if (value >= 100 && row.unlocked_at === null) {
            row.unlocked_at = event.at;
            // The event that unlocked it says how much it is trusted.
            if (row.status !== "reviewed") {
                row.status = event.status;
                row.suspicion = event.suspicion;
            }
        }
        row.percent = Math.max(row.percent, value);
        row.updated_at = event.at;
        row.assisted = Math.max(row.assisted, Number(event.assisted));
        steps.set(key, row);
    }
    for (const key of left) steps.delete(key);
    const slow = events.filter(
        (event) => event.kind === "reset" || (event.kind === "progress" && left.has(subjectOf(event))),
    );
    return { steps: [...steps.values()], slow };
}

async function store(c: Context, me: Player, all: Event[], time: number): Promise<void> {
    const before = await c.db.batch([
        c.db.query(
            `SELECT uuid FROM events
             WHERE user_id = ? AND uuid IN (SELECT value FROM json_each(?))`,
            me.id,
            all.map((event) => event.uuid),
        ),
        c.db.query(
            `WITH s AS (${from("game", "provider", "subject", "kind")})
             SELECT DISTINCT d.game, d.provider, d.id, d.title, d.points, d.known, d.min_seconds
             FROM s JOIN definitions d ON d.game = s.game AND d.provider = s.provider
                 AND d.id = s.subject WHERE s.kind = 'progress'`,
            all,
        ),
        c.db.query(
            `WITH s AS (SELECT DISTINCT * FROM (${from("game", "provider", "subject", "kind")})
                        WHERE kind = 'score'),
                 bests AS (
                     SELECT s.*, x.user_id, max(x.value) AS best,
                            (SELECT sum(seconds) FROM plays p
                             WHERE p.user_id = x.user_id AND p.game = s.game) AS seconds
                     FROM s JOIN scores x
                         ON x.game = s.game AND x.provider = s.provider
                         AND x.leaderboard = s.subject AND x.user_id <> ?2
                     WHERE x.suspicion = '' AND NOT x.removed AND NOT x.assisted
                     GROUP BY s.game, s.provider, s.subject, x.user_id)
             SELECT b.game, b.provider, b.id, b.known, b.lowest_first, b.min_value, b.max_value,
                    count(o.user_id) AS players, max(o.best) AS best,
                    sum(o.seconds >= ${PACE_TIME}) AS paced,
                    max(CASE WHEN o.seconds >= ${PACE_TIME}
                        THEN CAST(o.best AS REAL) / o.seconds END) AS pace
             FROM s JOIN leaderboards b ON b.game = s.game AND b.provider = s.provider
                 AND b.id = s.subject
             LEFT JOIN bests o ON o.game = s.game AND o.provider = s.provider
                 AND o.subject = s.subject GROUP BY b.game, b.provider, b.id`,
            all,
            me.id,
        ),
        c.db.query(
            `SELECT game, min(game_since) AS since FROM sessions
             WHERE user_id = ? AND game IS NOT NULL AND seen_at > ? GROUP BY game`,
            me.id,
            time - 900,
        ),
        // Only the games that this is about.
        c.db.query(
            `SELECT game, sum(seconds) AS n FROM plays
             WHERE user_id = ? AND game IN (SELECT value ->> 'game' FROM json_each(?)) GROUP BY game`,
            me.id,
            all,
        ),
        c.db.query(
            `SELECT game, unlocked_at, count(*) AS n FROM progress
             WHERE user_id = ? AND game IN (SELECT value ->> 'game' FROM json_each(?))
                 AND unlocked_at IS NOT NULL GROUP BY game, unlocked_at`,
            me.id,
            all,
        ),
        c.db.query(
            `SELECT game, provider, achievement AS subject, percent, updated_at, unlocked_at,
                    assisted, status, suspicion FROM progress
             WHERE user_id = ? AND game IN (SELECT value ->> 'game' FROM json_each(?))`,
            me.id,
            all,
        ),
    ]);
    const [uuids, definitions, boards, running, played, moments, progress] = before.map(
        (result) => result.results,
    ) as Row[][];
    const old = new Set(uuids!.map((row) => row.uuid));
    // The answer to an earlier request got lost: nothing counts twice.
    const index = (rows: Row[]) => new Map(rows.map((row) => [subjectOf(row), row]));
    const reached = index(progress!);
    const fresh = all.filter((event) => !old.has(event.uuid) && old.add(event.uuid));
    const events = withoutSmallSteps(fresh);
    if (!events.length) return;
    const known = { progress: index(definitions!), score: index(boards!) } as Record<
        string,
        Map<string, Row>
    >;
    const since = new Map(running!.map((row) => [row.game, row.since]));
    const seconds = new Map(played!.map((row) => [row.game, row.n]));
    const had = new Set(progress!.filter((row) => row.unlocked_at !== null).map(subjectOf));
    const counts = new Map(moments!.map((row) => [`${row.game}\0${row.unlocked_at}`, row.n]));
    const seen = new Set(had);
    for (const { kind, game, value } of events) {
        if (kind === "session") seconds.set(game, (seconds.get(game) ?? 0) + Number(value));
    }
    const playTime = (game: string) => {
        const start = since.get(game);
        return (seconds.get(game) ?? 0) + (start ? time - start : 0);
    };
    for (const event of events) {
        const definition = known[event.kind]?.get(subjectOf(event));
        if (event.kind === "score") event.suspicion = oddScore(event, definition, playTime(event.game));
        if (event.kind === "progress" && Number(event.value) >= 100 && !seen.has(subjectOf(event))) {
            seen.add(subjectOf(event));
            const moment = `${event.game}\0${event.at}`;
            counts.set(moment, (counts.get(moment) ?? 0) + 1);
            const near = [-1, 0, 1].map((n) => counts.get(`${event.game}\0${event.at + n}`) ?? 0);
            if (near.reduce((a, b) => a + b) > BURST) event.suspicion = "burst";
            else if (definition?.min_seconds > playTime(event.game)) event.suspicion = "too_early";
        }
        event.status = status(
            event,
            time,
            me.row.created_at,
            !!definition?.known,
            since.has(event.game),
        );
    }

    const has = (...kinds: string[]) => events.some(({ kind }) => kinds.includes(kind));
    const { steps, slow } = nextSteps(events, reached);
    const results = await c.db.batch([
        c.db.query(
            `INSERT OR IGNORE INTO games (id, name)
             SELECT DISTINCT game, game FROM (${from("game")})`,
            events,
        ),
        ...[
            ["definitions", "progress"],
            ["leaderboards", "score"],
        ].map(([table, kind]) =>
            c.db.query(
                `INSERT OR IGNORE INTO ${table} (game, provider, id)
                 SELECT DISTINCT game, provider, subject
                 FROM (${from("game", "provider", "subject", "kind")}) WHERE kind = '${kind}'`,
                events,
            ),
        ),
        c.db.query(
            `INSERT OR IGNORE INTO events (user_id, uuid, kind, game, version, provider, subject,
                 value, at, assisted, status, suspicion, received_at)
             SELECT ?2, value ->> 'uuid', value ->> 'kind', value ->> 'game', value ->> 'version',
                    value ->> 'provider', value ->> 'subject',
                    CASE WHEN value ->> 'integer' THEN CAST(value ->> 'value' AS INTEGER)
                         ELSE CAST(value ->> 'value' AS REAL) END,
                    value ->> 'at', value ->> 'assisted', value ->> 'status',
                    value ->> 'suspicion', ?3
             FROM json_each(?1)`,
            events,
            me.id,
            time,
        ),
        c.db.query(
            `INSERT OR IGNORE INTO scores (user_id, uuid, game, provider, leaderboard, value, at,
                 assisted, status, suspicion)
             SELECT user_id, uuid, game, provider, subject, e.value, at, assisted, status, suspicion
             FROM ${SENT} WHERE e.kind = 'score' ORDER BY seq`,
            events,
            me.id,
        ),
        // Together with the sessions: when a game ends, the app is often gone
        // before there is an answer. Only those that aren't there yet count.
        ...(has("session")
            ? [
                  c.db.query(
                      `UPDATE users SET seconds = seconds + (
                           SELECT coalesce(sum(e.value), 0) FROM ${SENT} WHERE e.kind = 'session'
                               AND NOT EXISTS (SELECT 1 FROM plays p
                                   WHERE p.user_id = ?2 AND p.uuid = e.uuid))
                       WHERE id = ?2`,
                      events,
                      me.id,
                  ),
              ]
            : []),
        c.db.query(
            `INSERT OR IGNORE INTO plays (user_id, uuid, game, version, at, seconds)
             SELECT user_id, uuid, game, version, at, e.value FROM ${SENT}
             WHERE e.kind = 'session' ORDER BY seq`,
            events,
            me.id,
        ),
        // Most requests are only about scores and play time.
        ...(has("reset")
            ? [
                c.db.query(
                    `INSERT INTO resets
                     SELECT ?2, game, provider, max(CAST(at AS INTEGER))
                     FROM (${from("game", "provider", "kind", "at")}) WHERE kind = 'reset'
                     GROUP BY game, provider
                     ON CONFLICT DO UPDATE SET at = max(at, excluded.at)`,
                    events,
                    me.id,
                ),
                // What a moderator removed must not come back through a reset.
                c.db.query(
                    `DELETE FROM progress WHERE user_id = ?2 AND NOT removed AND (game, provider) IN (
                         SELECT game, provider FROM (${from("game", "provider", "kind")})
                         WHERE kind = 'reset')`,
                    events,
                    me.id,
                ),
              ]
            : []),
        ...(slow.length ? [c.db.query(FROM_HISTORY, slow, me.id)] : []),
        ...(steps.length ? [c.db.query(NEXT_STEP, steps, me.id)] : []),
    ]);
    // Another device was faster: then only the history has everything.
    if (steps.length && results.at(-1)!.meta.changes < steps.length) {
        const again = events.filter(({ kind }) => kind === "progress");
        await c.db.run(FROM_HISTORY, again, me.id);
    }
    const games = (...kinds: string[]) => [
        ...new Set(events.filter(({ kind }) => kinds.includes(kind)).map(({ game }) => game)),
    ];
    // Small steps, and what is made with cheats, change no sum.
    const isCounted = (row: Row) => row.unlocked_at !== null && !row.assisted && !row.suspicion;
    const changed = [
        ...new Set(
            [
                ...steps.filter((row) => isCounted(row) !== isCounted(reached.get(subjectOf(row))!)),
                ...slow.filter(
                    (event) =>
                        event.kind === "reset" ||
                        Number(event.value) >= 100 ||
                        had.has(subjectOf(event)),
                ),
            ].map(({ game }) => game as string),
        ),
    ];
    // Who has played a game before is counted already.
    const counted = new Set(played!.map((row) => row.game));
    const first = games("progress", "reset", "session").filter((game) => !counted.has(game));
    await c.db.batch(recount(c.db, changed, first));
    if (changed.length) await updateTotals(c.db, me.id);
}

/** After how many seconds clients ask again, for each stage of saving. */
const POLL = [60, 120, 300, 600];

/** Tells that the player is there, and what is new for them. Clients ask this
 * now and then: "poll" says after how many seconds. */
route("POST", "/v1/presence", async (c) => {
    const me = await c.me();
    const body = await c.body({
        // None if the player isn't in a game.
        game: maybe(matching(GAME, "isn't a bundle identifier")),
        // The newest notification that the client has.
        notification: maybe(integer(0, Number.MAX_SAFE_INTEGER)),
    });
    await c.limit("presence", me.id, 900, 3600, 20);
    const time = now();
    const session = (await c.db.one("SELECT * FROM sessions WHERE id = ?", me.session))!;
    const game = body.game ?? null;
    const same = session.game === game && time - session.seen_at < 900;
    // Every two minutes is enough to be "online".
    if (!same || time - session.seen_at >= 110) {
        await c.db.batch([
            c.db.query(
                "INSERT INTO games (id, name) SELECT ?1, ?1 WHERE ?1 IS NOT NULL ON CONFLICT DO NOTHING",
                game,
            ),
            c.db.query(
                "UPDATE sessions SET seen_at = ?, game = ?, game_since = ? WHERE id = ?",
                time,
                game,
                same ? session.game_since : time,
                me.session,
            ),
            // Who is online is in the sessions: this is for later.
            ...(time - me.row.last_seen >= 600
                ? [c.db.query("UPDATE users SET last_seen = ? WHERE id = ?", time, me.id)]
                : []),
        ]);
    }
    const latest =
        (await c.db.value("SELECT max(id) FROM notifications WHERE user_id = ?", me.id)) ?? 0;
    // A new device doesn't show everything from the past.
    const news =
        body.notification !== undefined && body.notification < latest
            ? await c.db.all(
                  `SELECT id, kind, data, at FROM notifications
                   WHERE user_id = ? AND id > ? AND NOT read ORDER BY id LIMIT 20`,
                  me.id,
                  body.notification,
              )
            : [];
    return {
        notification: news.at(-1)?.id ?? latest,
        notifications: news.map((row) => parsed(row, "data")),
        unread: await unread(c, me.id),
        poll: POLL[await stage(c.db)],
    };
});
