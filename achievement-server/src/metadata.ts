/** The achievement database: what the achievements of a game are called.
 *
 * The files are in `achievement-database/` of the repository of HyperHLE, and
 * this server takes over what changes there. Contributors can also suggest
 * one here; an administrator then accepts or refuses it. */

import schema from "../../achievement-database/schema.json";
import type { Env } from "./context";
import { RANKS } from "./context";
import { Database, type Row, now } from "./db";
import {
    Refused,
    anyObject,
    badRequest,
    choice,
    flag,
    integer,
    list,
    maybe,
    notFound,
    number,
    route,
    shape,
    text,
} from "./http";
import { checkMetadata } from "./schema";
import { PROVIDERS } from "./sync";
import { recount, updateTotals } from "./totals";

const REPOSITORY = "KlugKlugTG/HyperHLE-Reborn";
const DIRECTORY = "achievement-database/games";

export function check(data: unknown): Row {
    const problem = checkMetadata(data, schema);
    if (problem) throw badRequest(problem);
    return data as Row;
}

/** Puts a checked file into the tables. */
export async function install(
    db: Database,
    data: Row,
    source = "",
    ...more: D1PreparedStatement[]
): Promise<void> {
    const entries = (kind: string) =>
        Object.entries<Row>(data.services).flatMap(([provider, service]) =>
            (service[kind] ?? []).map((entry: Row, position: number) => ({
                provider,
                position,
                entry,
            })),
        );
    await db.batch([
        db.query(
            `INSERT INTO games (id, name, known, source) VALUES (?, ?, 1, ?)
             ON CONFLICT DO UPDATE SET name = excluded.name, known = 1, source = excluded.source`,
            data.game,
            data.name,
            source,
        ),
        // What isn't in the file anymore stays, because players may have it.
        db.query("UPDATE definitions SET known = 0 WHERE game = ?", data.game),
        db.query("UPDATE leaderboards SET known = 0 WHERE game = ?", data.game),
        db.query(
            `INSERT INTO definitions (game, provider, id, position, title, locked_text,
                 unlocked_text, points, hidden, category, data, known, min_seconds)
             SELECT ?1, value ->> 'provider', e ->> 'id', value ->> 'position', e ->> 'title',
                    coalesce(e ->> 'locked_text', ''), coalesce(e ->> 'unlocked_text', ''),
                    coalesce(e ->> 'points', 0), coalesce(e ->> 'hidden', 0),
                    coalesce(e ->> 'category', ''), e, 1, e ->> '$.rules.min_seconds'
             FROM (SELECT value, value -> 'entry' AS e FROM json_each(?2)) WHERE true
             ON CONFLICT DO UPDATE SET position = excluded.position, title = excluded.title,
                 locked_text = excluded.locked_text, unlocked_text = excluded.unlocked_text,
                 points = excluded.points, hidden = excluded.hidden, category = excluded.category,
                 data = excluded.data, known = 1, min_seconds = excluded.min_seconds`,
            data.game,
            entries("achievements"),
        ),
        db.query(
            `INSERT INTO leaderboards (game, provider, id, position, title, lowest_first, format,
                 min_value, max_value, known)
             SELECT ?1, value ->> 'provider', e ->> 'id', value ->> 'position', e ->> 'title',
                    coalesce(e ->> 'lowest_first', 0), coalesce(e ->> 'format', 'number'),
                    e ->> '$.rules.min_value', e ->> '$.rules.max_value', 1
             FROM (SELECT value, value -> 'entry' AS e FROM json_each(?2)) WHERE true
             ON CONFLICT DO UPDATE SET position = excluded.position, title = excluded.title,
                 lowest_first = excluded.lowest_first, format = excluded.format,
                 min_value = excluded.min_value, max_value = excluded.max_value, known = 1`,
            data.game,
            entries("leaderboards"),
        ),
        ...recount(db, [data.game]),
        ...more,
    ]);
    // Points may have changed.
    const query = "SELECT DISTINCT user_id FROM progress WHERE game = ?";
    for (const row of await db.all(query, data.game)) await updateTotals(db, row.user_id);
}

/** Looks for changes in the repository. A few files at a time, because of the
 * limits of the free plan: the rest follows later. Returns how many are left. */
export async function update(env: Env, token = ""): Promise<number> {
    const db = new Database(env.DB);
    const headers: Record<string, string> = { "User-Agent": "hyperhle-achievement" };
    const list = await fetch(
        `https://api.github.com/repos/${REPOSITORY}/contents/${DIRECTORY}`,
        { headers: token ? { ...headers, Authorization: `Bearer ${token}` } : headers },
    );
    if (!list.ok) throw new Error(`The achievement database can't be read: ${list.status}`);
    const files = (await list.json<Row[]>()).filter((file) => file.name.endsWith(".json"));
    const have = await db.all("SELECT source FROM games WHERE source <> ''");
    const old = new Set(have.map((row) => row.source));
    const refused = new Set(
        JSON.parse((await db.value("SELECT value FROM settings WHERE key = 'bad_files'")) ?? "[]"),
    );
    const fresh = files.filter((file) => !old.has(file.sha) && !refused.has(file.sha));
    for (const file of fresh.slice(0, 5)) {
        const url = `https://raw.githubusercontent.com/${REPOSITORY}/HEAD/${DIRECTORY}/${file.name}`;
        const answer = await fetch(url, { headers });
        if (!answer.ok) throw new Error(`${file.name}: ${answer.status}`);
        try {
            await install(db, check(await answer.json()), file.sha);
        } catch (error) {
            if (!(error instanceof Refused || error instanceof SyntaxError)) throw error;
            // One with a mistake doesn't keep the others out.
            refused.add(file.sha);
            await db.batch([
                db.query(
                    "INSERT INTO settings VALUES ('bad_files', ?1) ON CONFLICT DO UPDATE SET value = ?1",
                    [...refused].slice(-50),
                ),
                db.query(
                    "INSERT INTO errors (at, request, trace) VALUES (?, ?, ?)",
                    now(),
                    `achievement database: ${file.name}`,
                    error.message,
                ),
            ]);
        }
    }
    return Math.max(0, fresh.length - 5);
}

/** What the achievements of one game in one service are worth at most. Apple
 * allows 1000 points, and OpenFeint did, too. Some games got more later. */
const MOST_POINTS = 2000;

const checkCatalogue = shape({
    name: text(0, 200),
    achievements: list(
        shape({
            provider: choice(...PROVIDERS),
            id: text(1, 200, false),
            title: text(0, 200),
            locked_text: text(0, 1000),
            unlocked_text: text(0, 1000),
            points: integer(0, 1000),
            hidden: flag,
        }),
        0,
        500,
    ),
    leaderboards: list(
        shape({
            provider: choice(...PROVIDERS),
            id: text(1, 200, false),
            title: text(0, 200),
            lowest_first: flag,
        }),
        0,
        500,
    ),
});

/** The emulator finds titles and points in the files of many games. The
 * achievement database is worth more, and otherwise what came first: nobody
 * can change what others already see. */
route("POST", "/v1/games/:/catalogue", async (c, game) => {
    const me = await c.me();
    const data = checkCatalogue(await c.json(), "body");
    await c.limit("catalogue", me.id, 120, 3600);
    const played = await c.db.one(
        `SELECT 1 FROM games g WHERE id = ?1 AND NOT known AND (
             EXISTS (SELECT 1 FROM plays WHERE user_id = ?2 AND game = ?1)
             OR EXISTS (SELECT 1 FROM progress WHERE user_id = ?2 AND game = ?1)
             OR EXISTS (SELECT 1 FROM scores WHERE user_id = ?2 AND game = ?1))`,
        game,
        me.id,
    );
    if (!played) return { accepted: false };
    const sums = new Map<string, number>();
    for (const { provider, points } of data.achievements) {
        sums.set(provider, (sums.get(provider) ?? 0) + points);
    }
    if (Math.max(0, ...sums.values()) > MOST_POINTS) {
        throw badRequest("The achievements have too many points");
    }
    const numbered = <T>(entries: T[]) => entries.map((entry, position) => ({ ...entry, position }));
    await c.db.batch([
        c.db.query("UPDATE games SET name = ?2 WHERE id = ?1 AND name = id AND ?2 <> ''", game, data.name),
        c.db.query(
            `INSERT INTO definitions (game, provider, id, position, title, locked_text,
                 unlocked_text, points, hidden)
             SELECT ?1, value ->> 'provider', value ->> 'id', value ->> 'position',
                    value ->> 'title', value ->> 'locked_text', value ->> 'unlocked_text',
                    value ->> 'points', value ->> 'hidden'
             FROM json_each(?2) WHERE true
             ON CONFLICT DO UPDATE SET position = excluded.position, title = excluded.title,
                 locked_text = excluded.locked_text, unlocked_text = excluded.unlocked_text,
                 points = excluded.points, hidden = excluded.hidden
             WHERE NOT known AND definitions.title = '' AND definitions.points = 0`,
            game,
            numbered(data.achievements),
        ),
        c.db.query(
            `INSERT INTO leaderboards (game, provider, id, position, title, lowest_first)
             SELECT ?1, value ->> 'provider', value ->> 'id', value ->> 'position',
                    value ->> 'title', value ->> 'lowest_first'
             FROM json_each(?2) WHERE true
             ON CONFLICT DO UPDATE SET position = excluded.position, title = excluded.title,
                 lowest_first = excluded.lowest_first
             WHERE NOT known AND leaderboards.title = ''`,
            game,
            numbered(data.leaderboards),
        ),
        ...recount(c.db, [game!]),
    ]);
    const query = "SELECT DISTINCT user_id FROM progress WHERE game = ?";
    for (const row of await c.db.all(query, game)) await updateTotals(c.db, row.user_id);
    return { accepted: true };
});

/** In the format of the files. Without what players sent themselves. */
route("GET", "/v1/metadata/:", async (c, game) => {
    // The emulator asks without an account, too.
    await c.limit("metadata", c.address, 600, 3600);
    const row = await c.db.one("SELECT * FROM games WHERE id = ? AND known AND NOT hidden", game);
    if (!row) throw notFound("game in the achievement database");
    const services: Record<string, { achievements: Row[]; leaderboards: Row[] }> = {};
    const service = (name: string) => (services[name] ??= { achievements: [], leaderboards: [] });
    for (const entry of await c.db.all(
        "SELECT provider, data FROM definitions WHERE game = ? AND known ORDER BY provider, position",
        game,
    )) {
        service(entry.provider).achievements.push(JSON.parse(entry.data));
    }
    for (const { provider, ...entry } of await c.db.all(
        `SELECT provider, id, title, lowest_first, format FROM leaderboards
         WHERE game = ? AND known ORDER BY provider, position`,
        game,
    )) {
        service(provider).leaderboards.push({ ...entry, lowest_first: !!entry.lowest_first });
    }
    return { schema: 1, game, name: row.name, services };
});

route("POST", "/v1/contributions", async (c) => {
    const me = await c.me();
    if (me.rank < RANKS.contributor!) {
        throw new Refused(403, "forbidden", "Only contributors can do this");
    }
    const body = await c.body({ data: anyObject, comment: maybe(text(0, 1000)) });
    await c.limit("contribute", me.id, 30, 24 * 3600);
    const data = check(body.data);
    const id = await c.db.value(
        `INSERT INTO contributions (user_id, game, data, comment, created_at)
         VALUES (?, ?, ?, ?, ?) RETURNING id`,
        me.id,
        data.game,
        data,
        body.comment ?? "",
        now(),
    );
    return { id };
});
route("GET", "/v1/contributions", async (c) => {
    const me = await c.me();
    return c.db.all(
        `SELECT id, game, comment, status, answer, created_at FROM contributions
         WHERE user_id = ? ORDER BY id DESC LIMIT 100`,
        me.id,
    );
});
route("DELETE", "/v1/contributions/:", async (c, part) => {
    const me = await c.me();
    const query = "DELETE FROM contributions WHERE id = ? AND user_id = ? AND status = 'open'";
    if (!(await c.db.run(query, number(part!), me.id))) {
        throw new Refused(409, "closed", "This was decided already");
    }
});
