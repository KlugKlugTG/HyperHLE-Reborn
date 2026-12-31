/** Profiles, games, leaderboards and statistics. */

import { ACTIVE, type Context, ONLINE, type Player } from "./context";
import { type Row, now, pattern } from "./db";
import { badRequest, notFound, route } from "./http";
import { cards, findUser, may, refuseHidden, withCards } from "./people";
import { SIZE, postsAsJson } from "./social";
import { COUNTS, ENOUGH_PLAYERS, RARE, RARITY } from "./totals";

/** Who takes part in rankings, for the viewer (?1). */
const RANKED = `
    (u.id = ?1 OR coalesce(u.privacy ->> 'achievements', 'public') = 'public'
     OR (u.privacy ->> 'achievements' = 'friends' AND EXISTS (
         SELECT 1 FROM friendships f WHERE f.user_id = ?1 AND f.friend_id = u.id)))
    AND NOT EXISTS (SELECT 1 FROM sanctions WHERE user_id = u.id
        AND kind IN ('leaderboards', 'suspension', 'ban') AND ${ACTIVE})
    AND NOT EXISTS (SELECT 1 FROM blocks x WHERE (x.blocker = u.id AND x.blocked = ?1)
        OR (x.blocked = u.id AND x.blocker = ?1))`;
const FRIENDS = ` AND (u.id = ?1 OR EXISTS (
        SELECT 1 FROM friendships f WHERE f.user_id = ?1 AND f.friend_id = u.id))`;
const ranked = (c: Context) => RANKED + (c.parameter("friends") === "1" ? FRIENDS : "");

/** The beginning of the present day, week, month or quarter, in UTC. */
export function since(period: string, date = new Date()): number {
    const [year, month, day] = [date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate()];
    const starts: Record<string, number> = {
        all: 0,
        day: Date.UTC(year, month, day),
        // Monday is the first day.
        week: Date.UTC(year, month, day - ((date.getUTCDay() + 6) % 7)),
        month: Date.UTC(year, month),
        season: Date.UTC(year, month - (month % 3)),
    };
    const start = starts[period];
    if (start === undefined) throw badRequest("There is no such period");
    return start / 1000;
}
const period = (c: Context) => c.parameter("period") || "all";

// Players

route("GET", "/v1/players", async (c) => {
    const me = await c.me();
    await c.limit("search", me.id, 120, 60);
    // Without a text, all members: it's a small network.
    const rows = await c.db.all(
        `SELECT id AS user_id FROM users WHERE username LIKE ? ESCAPE '\\'
         ORDER BY username <> ?, points DESC, username LIMIT ${SIZE} OFFSET ?`,
        pattern(c.parameter("q")),
        c.parameter("q").trim(),
        c.whole("page", 0) * SIZE,
    );
    return withCards(c, me, rows);
});

route("GET", "/v1/players/:", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    const isMe = me.id === user.id;
    const card = (await cards(c, me, [user.id])).get(user.id)!;
    const result: Row = {
        ...card,
        created_at: user.created_at,
        is_me: isMe,
        private: !(await may(c, me, user, "profile")),
        badges: await c.db.all(
            `SELECT b.*, x.at FROM user_badges x JOIN badges b ON b.id = x.badge
             WHERE x.user_id = ? ORDER BY x.at`,
            user.id,
        ),
    };
    if (!isMe) {
        result.relation = await c.db.one(
            `SELECT
                 EXISTS (SELECT 1 FROM friend_requests WHERE sender = ?1 AND receiver = ?2) AS asked,
                 EXISTS (SELECT 1 FROM friend_requests WHERE sender = ?2 AND receiver = ?1) AS asks,
                 EXISTS (SELECT 1 FROM follows WHERE follower = ?1 AND followed = ?2) AS following`,
            me.id,
            user.id,
        );
    }
    if (result.private) {
        delete result.points;
        return result;
    }
    result.bio = user.bio;
    result.may_comment = await may(c, me, user, "comments");
    result.may_message = await may(c, me, user, "messages");
    result.favorite_games = await c.db.all(
        `SELECT id, name FROM games
         WHERE id IN (SELECT value FROM json_each(?)) AND NOT hidden`,
        user.favorite_games,
    );
    result.followers = await c.db.value("SELECT count(*) FROM follows WHERE followed = ?", user.id);
    if (await may(c, me, user, "achievements")) {
        result.achievements = await achievementSummary(c, me, user);
    }
    if (await may(c, me, user, "statistics")) result.statistics = await playSummary(c, user);
    if (await may(c, me, user, "friends")) {
        const query = "SELECT friend_id AS user_id FROM friendships WHERE user_id = ?";
        result.friends = await withCards(c, me, await c.db.all(query, user.id));
    }
    if (await may(c, me, user, "activity")) {
        const query =
            "SELECT * FROM posts WHERE user_id = ? AND NOT removed ORDER BY id DESC LIMIT 10";
        result.activity = await postsAsJson(c, me, await c.db.all(query, user.id));
    }
    return result;
});

const JOINED = `progress p JOIN games g ON g.id = p.game
    JOIN definitions d ON d.game = p.game AND d.provider = p.provider AND d.id = p.achievement`;
/** A secret of a game stays one until the viewer (?1) has found it out. */
const SECRET = `(d.hidden AND NOT EXISTS (SELECT 1 FROM progress v WHERE v.user_id = ?1
    AND v.game = d.game AND v.provider = d.provider AND v.achievement = d.id
    AND v.unlocked_at IS NOT NULL))`;
const UNLOCKED = `SELECT p.game, g.name AS game_name, p.provider, p.achievement AS id,
        CASE WHEN ${SECRET} THEN '' ELSE d.title END AS title, ${SECRET} AS secret, d.points,
        p.unlocked_at, p.status, p.assisted, p.suspicion <> '' AS suspicious, ${RARITY} AS rarity
    FROM ${JOINED}
    WHERE p.user_id = ?2 AND NOT p.removed AND p.unlocked_at IS NOT NULL AND NOT g.hidden`;

async function achievementSummary(c: Context, me: Player, user: Row): Promise<Row> {
    const percents = (await library(c, user))
        .map((game) => game.percent)
        .filter((percent) => percent !== null);
    const results = await c.db.batch([
        c.db.query(`${UNLOCKED} ORDER BY p.unlocked_at DESC LIMIT 10`, me.id, user.id),
        c.db.query(
            `${UNLOCKED} AND g.players >= ${ENOUGH_PLAYERS} AND p.suspicion = '' AND NOT p.assisted
             ORDER BY rarity, p.unlocked_at LIMIT 5`,
            me.id,
            user.id,
        ),
        c.db.query(
            `SELECT count(*) AS n FROM ${JOINED} WHERE p.user_id = ? AND ${COUNTS} AND ${RARE}`,
            user.id,
        ),
        c.db.query("SELECT 1 + count(*) AS n FROM users WHERE points > ?", user.points),
    ]);
    const [recent, rarest, rare, rank] = results.map((result) => result.results);
    return {
        unlocked: user.achievements,
        points: user.points,
        completed_games: user.completed_games,
        average_percent: percents.length
            ? percents.reduce((a, b) => a + b) / percents.length
            : null,
        rare: rare![0]!.n,
        rank: user.points ? rank![0]!.n : null,
        recent,
        rarest,
    };
}

async function playSummary(c: Context, user: Row): Promise<Row> {
    const results = await c.db.batch([
        c.db.query(
            `SELECT count(DISTINCT game) AS games, count(*) AS launches,
                    coalesce(sum(seconds), 0) AS seconds, avg(seconds) AS average_seconds,
                    min(at) AS first_at, max(at) AS last_at
             FROM plays WHERE user_id = ?`,
            user.id,
        ),
        c.db.query(
            `SELECT date(at, 'unixepoch') AS day, sum(seconds) AS seconds
             FROM plays WHERE user_id = ? AND at > ? GROUP BY day ORDER BY day`,
            user.id,
            now() - 30 * 24 * 3600,
        ),
    ]);
    return { ...results[0]!.results[0], days: results[1]!.results };
}

/** The games of a player. Without the full list of achievements from the
 * database, there is no percentage: it would be a guess. */
async function library(c: Context, user: Row): Promise<Row[]> {
    return c.db.all(
        `WITH s AS (SELECT game, count(*) AS launches, sum(seconds) AS seconds, min(at) AS first_at,
                           max(at) AS last_at FROM plays WHERE user_id = ?1 GROUP BY game),
              a AS (SELECT p.game, count(*) AS unlocked, sum(d.points) AS points,
                           sum(d.known) AS known
                    FROM progress p JOIN definitions d ON d.game = p.game
                        AND d.provider = p.provider AND d.id = p.achievement
                    WHERE p.user_id = ?1 AND NOT p.removed AND p.unlocked_at IS NOT NULL
                    GROUP BY p.game),
              mine AS (SELECT game FROM s UNION SELECT game FROM a),
              k AS (SELECT game, count(*) AS total FROM definitions
                    WHERE known AND game IN (SELECT game FROM mine) GROUP BY game)
         SELECT g.id, g.name, coalesce(s.launches, 0) AS launches,
                coalesce(s.seconds, 0) AS seconds, s.first_at, s.last_at,
                coalesce(a.unlocked, 0) AS unlocked, coalesce(a.points, 0) AS points, k.total,
                100.0 * coalesce(a.known, 0) / k.total AS percent
         FROM mine JOIN games g ON g.id = mine.game LEFT JOIN s ON s.game = g.id
         LEFT JOIN a ON a.game = g.id LEFT JOIN k ON k.game = g.id
         WHERE NOT g.hidden ORDER BY s.last_at DESC NULLS LAST, g.name`,
        user.id,
    );
}

route("GET", "/v1/players/:/games", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    await refuseHidden(c, me, user, "achievements");
    const rows = await library(c, user);
    if (await may(c, me, user, "statistics")) return rows;
    return rows.map(({ launches: _a, seconds: _b, first_at: _c, last_at: _d, ...row }) => row);
});

/** The achievements of a game, with this player's progress. */
route("GET", "/v1/players/:/achievements", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    await refuseHidden(c, me, user, "achievements");
    return achievementsOf(c, me, user.id, c.parameter("game", 155));
});

async function achievementsOf(
    c: Context,
    me: Player,
    user: string,
    game: string,
): Promise<Row[]> {
    const rows = await c.db.all(
        `SELECT d.provider, d.id, d.title, d.locked_text, d.unlocked_text, d.points, d.hidden,
                d.category, d.known, p.percent, p.unlocked_at, p.status, p.assisted,
                p.suspicion <> '' AS suspicious, ${RARITY} AS rarity, ${SECRET} AS secret
         FROM definitions d JOIN games g ON g.id = d.game
         LEFT JOIN progress p ON p.user_id = ?2 AND p.game = d.game
             AND p.provider = d.provider AND p.achievement = d.id AND NOT p.removed
         WHERE d.game = ?3 AND NOT g.hidden ORDER BY d.provider, d.position, d.id`,
        me.id,
        user,
        game,
    );
    return rows.map((row) => ({
        ...row,
        ...(row.secret ? { title: "", locked_text: "", unlocked_text: "", category: "" } : {}),
        ...(row.unlocked_at === null ? { unlocked_text: "" } : {}),
    }));
}

/** The games of two players, side by side. */
route("GET", "/v1/players/:/compare", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    await refuseHidden(c, me, user, "achievements");
    const [mine, theirs] = [await library(c, me.row), await library(c, user)].map(
        (rows) => new Map(rows.map((row) => [row.id, row])),
    );
    const part = (row?: Row) =>
        row ? { unlocked: row.unlocked, points: row.points, percent: row.percent } : null;
    return {
        player: (await cards(c, me, [user.id])).get(user.id),
        games: [...new Map([...theirs!, ...mine!]).values()]
            .sort((a, b) => a.name.localeCompare(b.name))
            .map(({ id, name, total }) => ({
                id,
                name,
                total,
                mine: part(mine!.get(id)),
                theirs: part(theirs!.get(id)),
            })),
    };
});

route("GET", "/v1/players/:/scores", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    await refuseHidden(c, me, user, "statistics");
    return c.db.all(
        `SELECT s.game, g.name AS game_name, s.provider, s.leaderboard, b.title, b.format,
                CAST(CASE WHEN b.lowest_first THEN min(s.value) ELSE max(s.value) END AS TEXT)
                    AS value, count(*) AS times, max(s.at) AS last_at
         FROM scores s JOIN games g ON g.id = s.game
         JOIN leaderboards b ON b.game = s.game AND b.provider = s.provider AND b.id = s.leaderboard
         WHERE s.user_id = ? AND NOT s.removed AND NOT g.hidden
         GROUP BY s.game, s.provider, s.leaderboard ORDER BY last_at DESC LIMIT 200`,
        user.id,
    );
});

// Games

route("GET", "/v1/games", async (c) => {
    await c.me();
    return c.db.all(
        `SELECT g.id, g.name, g.players, g.known,
                (SELECT count(*) FROM definitions WHERE game = g.id) AS achievements,
                (SELECT count(*) FROM leaderboards WHERE game = g.id) AS leaderboards
         FROM games g WHERE NOT g.hidden AND (g.name LIKE ?1 ESCAPE '\\' OR g.id LIKE ?1 ESCAPE '\\')
         ORDER BY g.players DESC, g.name LIMIT ${SIZE} OFFSET ?2`,
        pattern(c.parameter("q")),
        c.whole("page", 0) * SIZE,
    );
});
route("GET", "/v1/games/:", async (c, game) => {
    const me = await c.me();
    const query = "SELECT id, name, players, known FROM games WHERE id = ? AND NOT hidden";
    const row = await c.db.one(query, game);
    if (!row) throw notFound("game");
    const [statistics, online, leaderboards] = await c.db.batch([
        c.db.query(
            `SELECT count(*) AS launches, coalesce(sum(seconds), 0) AS seconds,
                    avg(seconds) AS average_seconds FROM plays WHERE game = ?`,
            game,
        ),
        c.db.query(
            "SELECT count(DISTINCT user_id) AS n FROM sessions WHERE game = ? AND seen_at > ?",
            game,
            now() - ONLINE,
        ),
        c.db.query(
            `SELECT provider, id, title, format, lowest_first, known FROM leaderboards
             WHERE game = ? ORDER BY provider, position, id`,
            game,
        ),
    ]);
    return {
        ...row,
        statistics: statistics!.results[0],
        online: online!.results[0]!.n,
        achievements: await achievementsOf(c, me, me.id, game!),
        leaderboards: leaderboards!.results,
    };
});

/** The best score of each player. "verified" leaves out what was sent later,
 * or from a game that the server didn't see running. */
route("GET", "/v1/games/:/leaderboards/:/*", async (c, game, provider, board) => {
    const me = await c.me();
    const definition = await c.db.one(
        `SELECT b.provider, b.id, b.title, b.format, b.lowest_first, b.known, g.name AS game_name
         FROM leaderboards b JOIN games g ON g.id = b.game
         WHERE b.game = ? AND b.provider = ? AND b.id = ? AND NOT g.hidden`,
        game,
        provider,
        board,
    );
    if (!definition) throw notFound("leaderboard");
    const order = definition.lowest_first ? "ASC" : "DESC";
    const trusted =
        c.parameter("verified") === "1" ? "AND s.status IN ('validated', 'reviewed')" : "";
    const places = `
        WITH all_scores AS (
            SELECT s.user_id, s.value, s.at, s.status, row_number() OVER (
                PARTITION BY s.user_id ORDER BY s.value ${order}, s.at) AS place
            FROM scores s JOIN users u ON u.id = s.user_id
            WHERE s.game = ?2 AND s.provider = ?3 AND s.leaderboard = ?4 AND s.at >= ?5
              AND NOT s.removed AND NOT s.assisted AND s.suspicion = '' ${trusted}
              AND ${ranked(c)}),
        places AS (SELECT user_id, CAST(value AS TEXT) AS value, at, status,
                          rank() OVER (ORDER BY value ${order}) AS rank, count(*) OVER () AS total
                   FROM all_scores WHERE place = 1)
        SELECT * FROM places`;
    const values = [me.id, game, provider, board, since(period(c))];
    const page = c.whole("page", 0) * SIZE;
    const results = await c.db.batch([
        c.db.query(`${places} ORDER BY rank, at LIMIT ${SIZE} OFFSET ?6`, ...values, page),
        c.db.query(`${places} WHERE user_id = ?1`, ...values),
    ]);
    const rows = results[0]!.results;
    const mine = results[1]!.results[0];
    return {
        ...definition,
        total: rows[0]?.total ?? 0,
        mine: mine ? { value: mine.value, at: mine.at, status: mine.status, rank: mine.rank } : null,
        scores: await withCards(
            c,
            me,
            rows.map(({ total: _total, ...row }) => row),
        ),
    };
});

/** The sum of all time, and the one for a period. */
const TOTALS: Record<string, [string, string | null]> = {
    points: ["u.points", "sum(d.points)"],
    achievements: ["u.achievements", "count(*)"],
    rare: ["", `sum(${RARE})`],
    completed: ["u.completed_games", null],
    playtime: ["u.seconds", null],
};
route("GET", "/v1/rankings/:", async (c, kind) => {
    const me = await c.me();
    const total = TOTALS[kind!];
    if (!total) throw notFound("ranking");
    const [all, sum] = total;
    let who = ranked(c);
    if (kind === "playtime") {
        who += " AND (u.id = ?1 OR coalesce(u.privacy ->> 'statistics', 'public') = 'public')";
    }
    let source: string;
    if (period(c) === "all" && all) {
        source = `SELECT u.id AS user_id, ${all} AS value FROM users u
                  WHERE ${all} > 0 AND ?2 = 0 AND ${who}`;
    } else if (kind === "playtime") {
        source = `SELECT u.id AS user_id, sum(s.seconds) AS value
                  FROM plays s JOIN users u ON u.id = s.user_id
                  WHERE s.at >= ?2 AND ${who} GROUP BY u.id`;
    } else if (sum) {
        // What was imported wasn't done in this week or month.
        source = `SELECT u.id AS user_id, ${sum} AS value FROM ${JOINED}
                  JOIN users u ON u.id = p.user_id
                  WHERE ${COUNTS} AND (?2 = 0 OR p.status <> 'imported')
                      AND p.unlocked_at >= ?2 AND ${who}
                  GROUP BY u.id HAVING ${sum} > 0`;
    } else {
        throw badRequest("There is only one ranking of completed games");
    }
    const places = `WITH sums AS (${source}),
        places AS (SELECT *, rank() OVER (ORDER BY value DESC) AS rank FROM sums)
        SELECT * FROM places`;
    const values = [me.id, since(period(c))];
    const page = c.whole("page", 0) * SIZE;
    const results = await c.db.batch([
        c.db.query(`${places} ORDER BY rank, user_id LIMIT ${SIZE} OFFSET ?3`, ...values, page),
        c.db.query(`${places} WHERE user_id = ?1`, ...values),
    ]);
    const mine = results[1]!.results[0];
    return {
        mine: mine ? { value: mine.value, rank: mine.rank } : null,
        players: await withCards(c, me, results[0]!.results),
    };
});

// Everybody together

/** Only sums: nothing here is about one player. */
route("GET", "/v1/statistics", async (c) => {
    await c.me();
    const time = now();
    const active = (parameter: string) => `(SELECT count(*) FROM (
        SELECT user_id FROM plays WHERE at > ${parameter}
        UNION SELECT id FROM users WHERE last_seen > ${parameter}))`;
    const day = 24 * 3600;
    const results = await c.db.batch([
        c.db.query(
            `SELECT (SELECT count(*) FROM users) AS players,
                 (SELECT count(*) FROM users WHERE last_seen > ?1) AS online,
                 ${active("?2")} AS active_day, ${active("?3")} AS active_week,
                 ${active("?4")} AS active_month,
                 (SELECT count(*) FROM games WHERE NOT hidden) AS games,
                 (SELECT coalesce(sum(achievements), 0) FROM users) AS unlocks,
                 (SELECT coalesce(sum(seconds), 0) FROM users) AS seconds`,
            time - ONLINE,
            time - day,
            time - 7 * day,
            time - 30 * day,
        ),
        c.db.query(
            `SELECT g.id, g.name, sum(p.seconds) AS seconds, count(DISTINCT p.user_id) AS players
             FROM plays p JOIN games g ON g.id = p.game
             WHERE NOT g.hidden AND p.at > ? GROUP BY g.id ORDER BY seconds DESC LIMIT 10`,
            time - 30 * day,
        ),
        c.db.query(
            `SELECT d.game, g.name AS game_name, d.provider, d.id, d.title, ${RARITY} AS rarity
             FROM games g JOIN definitions d ON d.game = g.id
             WHERE g.players >= ${ENOUGH_PLAYERS} AND d.unlocked > 0 AND d.title <> ''
                 AND NOT d.hidden AND NOT g.hidden ORDER BY rarity LIMIT 10`,
        ),
    ]);
    const [sums, most_played, rarest] = results.map((result) => result.results);
    return { ...sums![0], most_played, rarest };
});

route("GET", "/v1/announcements", async (c) => {
    await c.me();
    return c.db.all(
        "SELECT id, title, text, at FROM announcements WHERE NOT removed ORDER BY id DESC LIMIT 20",
    );
});
