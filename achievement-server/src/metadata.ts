/** The achievement database: what the achievements of a game are called.
 *
 * The files are in `achievement-database/` of the repository of HyperHLE, and
 * this server takes over what changes there. Contributors can also suggest
 * one here; an administrator then accepts or refuses it. */

import schema from "../../achievement-database/schema.json";
import type { Env } from "./context";
import { RANKS } from "./context";
import { Database, type Row, now } from "./db";
import { Refused, anyObject, badRequest, maybe, notFound, number, route, text } from "./http";
import { checkMetadata } from "./schema";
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
 * limits of the free plan: the rest follows a few minutes later. */
export async function update(env: Env): Promise<void> {
    const db = new Database(env.DB);
    const headers: Record<string, string> = { "User-Agent": "hyperhle-achievement" };
    const list = await fetch(
        `https://api.github.com/repos/${REPOSITORY}/contents/${DIRECTORY}`,
        { headers },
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
}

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
