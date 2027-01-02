/** Profiles, games, leaderboards and statistics. */

import { ACTIVE, type Context, ONLINE, type Player } from "./context";
import { type Row, now, pattern, remember } from "./db";
import { badRequest, notFound, route } from "./http";
import { cards, findUser, may, refuseHidden, withCards } from "./people";
import { SIZE } from "./social";
import { since } from "./time";
import { COUNTS, ENOUGH_PLAYERS, RARE, RARITY } from "./totals";

/** Who takes part in rankings, for the viewer (?1). */
const RANKED = `
    (u.id = ?1 OR coalesce(u.privacy ->> 'achievements', 'public') = 'public')
    AND NOT EXISTS (SELECT 1 FROM sanctions WHERE user_id = u.id
        AND kind IN ('leaderboards', 'suspension', 'ban') AND ${ACTIVE})
    AND NOT EXISTS (SELECT 1 FROM blocks x WHERE (x.blocker = u.id AND x.blocked = ?1)
        OR (x.blocked = u.id AND x.blocker = ?1))`;
const FOLLOWED = ` AND (u.id = ?1 OR EXISTS (
        SELECT 1 FROM follows f WHERE f.follower = ?1 AND f.followed = u.id))`;
const ranked = (c: Context) => RANKED + (c.parameter("following") === "1" ? FOLLOWED : "");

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
        private: !may(me, user, "profile"),
        badges: await c.db.all(
            `SELECT b.*, x.at FROM user_badges x JOIN badges b ON b.id = x.badge
             WHERE x.user_id = ? ORDER BY x.at`,
            user.id,
        ),
    };
    if (result.private) {
        delete result.points;
        return result;
    }
    result.bio = user.bio;
    result.favorite_games = await c.db.all(
        `SELECT id, name FROM games
         WHERE id IN (SELECT value FROM json_each(?)) AND NOT hidden`,
        user.favorite_games,
    );
    const sums = await c.db.one(
        `SELECT (SELECT count(*) FROM follows WHERE followed = ?1) AS followers,
             (SELECT count(*) FROM posts WHERE user_id = ?1 AND NOT removed) AS posts,
             (SELECT coalesce(sum(ups - downs - 1), 0) FROM posts
              WHERE user_id = ?1 AND NOT removed)
             + (SELECT coalesce(sum(ups - downs - 1), 0) FROM comments
                WHERE author = ?1 AND NOT removed AND NOT deleted) AS karma`,
        user.id,
    );
    Object.assign(result, sums);
    if (may(me, user, "achievements")) {
        result.achievements = await achievementSummary(c, me, user);
    }
    if (may(me, user, "statistics")) result.statistics = await playSummary(c, user);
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
    // These numbers change whenever something is played or unlocked.
    const { id, seconds, achievements, points } = user;
    const key = `library ${id} ${seconds} ${achievements} ${points}`;
    return remember(c.db, key, 600, () => findLibrary(c, user));
}

async function findLibrary(c: Context, user: Row): Promise<Row[]> {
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
    refuseHidden(me, user, "achievements");
    const rows = await library(c, user);
    if (may(me, user, "statistics")) return rows;
    return rows.map(({ launches: _a, seconds: _b, first_at: _c, last_at: _d, ...row }) => row);
});

/** The achievements of a game, with this player's progress. */
route("GET", "/v1/players/:/achievements", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    refuseHidden(me, user, "achievements");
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
    refuseHidden(me, user, "achievements");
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
    refuseHidden(me, user, "statistics");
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
    const wanted = pattern(c.parameter("q"));
    const page = c.whole("page", 0);
    const find = () =>
        c.db.all(
            `SELECT g.*, (SELECT count(*) FROM definitions WHERE game = g.id) AS achievements,
                    (SELECT count(*) FROM leaderboards WHERE game = g.id) AS leaderboards
             FROM (SELECT id, name, players, known FROM games WHERE NOT hidden
                       AND (name LIKE ?1 ESCAPE '\\' OR id LIKE ?1 ESCAPE '\\')
                   ORDER BY players DESC, name LIMIT ${SIZE} OFFSET ?2) g
             ORDER BY g.players DESC, g.name`,
            wanted,
            page * SIZE,
        );
    return remember(c.db, `games ${page} ${wanted}`, 900, find);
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
    if (!Object.hasOwn(TOTALS, kind!)) throw notFound("ranking");
    const [all, sum] = TOTALS[kind!]!;
    let who = ranked(c);
    if (kind === "playtime") {
        who += " AND (u.id = ?1 OR coalesce(u.privacy ->> 'statistics', 'public') = 'public')";
    }
    let source: string;
    if (period(c) === "all" && all) {
        source = `SELECT u.id AS user_id, ${all} AS value FROM users u WHERE ${all} > 0 AND ? = 0`;
    } else if (kind === "playtime") {
        source = `SELECT user_id, sum(seconds) AS value FROM plays WHERE at >= ? GROUP BY user_id`;
    } else if (sum) {
        // What was imported wasn't done in this week or month.
        source = `SELECT p.user_id, ${sum} AS value FROM ${JOINED}
                  WHERE ${COUNTS} AND (?1 = 0 OR p.status <> 'imported')
                      AND p.unlocked_at >= ?1 GROUP BY p.user_id HAVING ${sum} > 0`;
    } else {
        throw badRequest("There is only one ranking of completed games");
    }
    // Adding up is the same for everybody. Who sees whom isn't.
    const begin = since(period(c));
    const sums = await remember(c.db, `ranking ${kind} ${period(c)}`, 300, () =>
        c.db.all(source, begin),
    );
    const page = c.whole("page", 0) * SIZE;
    const rows = await c.db.all(
        `WITH sums AS (
                 SELECT u.id AS user_id, s.value ->> 'value' AS value
                 FROM json_each(?2) s JOIN users u ON u.id = s.value ->> 'user_id' WHERE ${who}),
             places AS (SELECT *, rank() OVER (ORDER BY value DESC) AS rank,
                            row_number() OVER (ORDER BY value DESC, user_id) AS place FROM sums)
         SELECT * FROM places WHERE user_id = ?1 OR (place > ?3 AND place <= ?3 + ${SIZE})
         ORDER BY place`,
        me.id,
        sums,
        page,
    );
    const mine = rows.find((row) => row.user_id === me.id);
    const listed = rows
        .filter((row) => row.place > page && row.place <= page + SIZE)
        .map(({ place: _, ...row }) => row);
    return {
        mine: mine ? { value: mine.value, rank: mine.rank } : null,
        players: await withCards(c, me, listed),
    };
});

// Everybody together

/** Only sums: nothing here is about one player. */
route("GET", "/v1/statistics", async (c) => {
    await c.me();
    const sums = await remember(c.db, "statistics", 600, () => statistics(c));
    // These read every session of the month, and change slowly.
    return { ...sums, ...(await remember(c.db, "statistics games", 3600, () => topGames(c))) };
});

async function statistics(c: Context): Promise<Row> {
    const time = now();
    // Whoever has sent a session was there, so "last_seen" is enough.
    const active = (parameter: string) =>
        `(SELECT count(*) FROM users WHERE last_seen > ${parameter})`;
    const day = 24 * 3600;
    return (await c.db.one(
        `SELECT (SELECT count(*) FROM users) AS players,
             (SELECT count(DISTINCT user_id) FROM sessions WHERE seen_at > ?1) AS online,
             ${active("?2")} AS active_day, ${active("?3")} AS active_week,
             ${active("?4")} AS active_month,
             (SELECT count(*) FROM games WHERE NOT hidden) AS games,
             (SELECT coalesce(sum(achievements), 0) FROM users) AS unlocks,
             (SELECT coalesce(sum(seconds), 0) FROM users) AS seconds`,
        time - ONLINE,
        time - day,
        time - 7 * day,
        time - 30 * day,
    ))!;
}

async function topGames(c: Context): Promise<Row> {
    const results = await c.db.batch([
        c.db.query(
            `SELECT g.id, g.name, sum(p.seconds) AS seconds, count(DISTINCT p.user_id) AS players
             FROM plays p JOIN games g ON g.id = p.game
             WHERE NOT g.hidden AND p.at > ? GROUP BY g.id ORDER BY seconds DESC LIMIT 10`,
            now() - 30 * 24 * 3600,
        ),
        c.db.query(
            `SELECT d.game, g.name AS game_name, d.provider, d.id, d.title, ${RARITY} AS rarity
             FROM games g JOIN definitions d ON d.game = g.id
             WHERE g.players >= ${ENOUGH_PLAYERS} AND d.unlocked > 0 AND d.title <> ''
                 AND NOT d.hidden AND NOT g.hidden ORDER BY rarity LIMIT 10`,
        ),
    ]);
    const [most_played, rarest] = results.map((result) => result.results);
    return { most_played, rarest };
}

route("GET", "/v1/announcements", async (c) => {
    await c.me();
    return c.db.all(
        "SELECT id, title, text, at FROM announcements WHERE NOT removed ORDER BY id DESC LIMIT 20",
    );
});
