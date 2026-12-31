/** Notifications, reports and challenges. */

import type { Context, Player } from "./context";
import { type Row, now, parsed } from "./db";
import {
    GAME,
    Refused,
    badRequest,
    choice,
    integer,
    matching,
    maybe,
    notFound,
    number,
    route,
    text,
} from "./http";
import { withCards } from "./people";
import { refuseUnseenPost } from "./posts";

export const SIZE = 30;
const LAST = Number.MAX_SAFE_INTEGER;

/** Administrators can turn these off, for example during a wave of spam. */
export async function refuseDisabled(c: Context, feature: string): Promise<void> {
    if (!(await c.setting(feature, true))) {
        throw new Refused(503, "disabled", "This is turned off at the moment");
    }
}

/** For a batch. Nothing from those who are blocked, or from oneself. */
export function notify(
    c: Context,
    user: string,
    kind: string,
    sender: Player | null,
    data: Row = {},
): D1PreparedStatement {
    if (sender) data.player = { id: sender.id, username: sender.row.username };
    return c.db.query(
        `INSERT INTO notifications (user_id, kind, data, at)
         SELECT ?1, ?2, ?3, ?4 WHERE ?5 IS NULL OR (?5 <> ?1 AND NOT EXISTS (
             SELECT 1 FROM blocks WHERE (blocker = ?1 AND blocked = ?5)
                 OR (blocker = ?5 AND blocked = ?1)))`,
        user,
        kind,
        data,
        now(),
        sender?.id,
    );
}

export async function unread(c: Context, user: string): Promise<Row> {
    const query = "SELECT count(*) FROM notifications WHERE user_id = ? AND NOT read";
    return { notifications: await c.db.value(query, user) };
}

// Notifications

route("GET", "/v1/notifications", async (c) => {
    const me = await c.me();
    const rows = await c.db.all(
        `SELECT id, kind, data, at, read FROM notifications
         WHERE user_id = ? AND id < ? ORDER BY id DESC LIMIT ${SIZE}`,
        me.id,
        c.whole("before", LAST),
    );
    return {
        unread: await unread(c, me.id),
        notifications: rows.map((row) => ({ ...parsed(row, "data"), read: !!row.read })),
    };
});
route("POST", "/v1/notifications/read", async (c) => {
    const me = await c.me();
    const body = await c.body({ until: integer(0, LAST) });
    await c.db.run(
        "UPDATE notifications SET read = 1 WHERE user_id = ? AND id <= ? AND NOT read",
        me.id,
        body.until,
    );
});

// Reports

const TARGETS = {
    user: "SELECT id, id AS owner, username, bio, avatar AS image FROM users WHERE id = ?",
    post: "SELECT id, user_id AS owner, title, text, image FROM posts WHERE id = ?",
    comment: `SELECT id, author AS owner, text, post FROM comments
              WHERE id = ? AND NOT removed AND NOT deleted`,
};
route("POST", "/v1/reports", async (c) => {
    const me = await c.me();
    const body = await c.body({
        kind: choice("user", "post", "comment"),
        target: text(1, 40),
        reason: choice(
            "spam",
            "harassment",
            "cheating",
            "inappropriate",
            "impersonation",
            "other",
        ),
        text: maybe(text(0, 1000)),
    });
    await c.limit("report", me.id, 20, 24 * 3600);
    const target = await c.db.one(TARGETS[body.kind], body.target);
    if (!target) throw notFound(body.kind);
    // Nobody finds out about what they can't see with this.
    if (body.kind === "post") await refuseUnseenPost(c, me, body.target);
    if (body.kind === "comment") await refuseUnseenPost(c, me, String(target.post));
    const id = await c.db.value(
        `INSERT INTO reports (reporter, target_kind, target, owner, reason, text, snapshot, at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id`,
        me.id,
        body.kind,
        body.target,
        target.owner,
        body.reason,
        body.text ?? "",
        target,
        now(),
    );
    return { id };
});

// Challenges

route("POST", "/v1/challenges", async (c) => {
    const me = await c.me();
    const body = await c.body({
        title: text(3, 80),
        text: maybe(text(0, 1000)),
        game: matching(GAME, "isn't a game"),
        provider: text(1, 20),
        leaderboard: maybe(text(1, 200, false)),
        achievement: maybe(text(1, 200, false)),
        days: integer(1, 90),
    });
    await c.refuseIf(me.id, "mute", "social");
    await refuseDisabled(c, "challenges");
    await c.limit("challenge", me.id, 5, 24 * 3600);
    if (!body.leaderboard === !body.achievement) {
        throw badRequest("A challenge is about a leaderboard or an achievement");
    }
    const table = body.leaderboard ? "leaderboards" : "definitions";
    const goal = body.leaderboard ?? body.achievement;
    const query = `SELECT 1 FROM ${table} WHERE game = ? AND provider = ? AND id = ?`;
    if (!(await c.db.one(query, body.game, body.provider, goal))) {
        throw notFound(body.leaderboard ? "leaderboard" : "achievement");
    }
    const time = now();
    const id = await c.db.value(
        `INSERT INTO challenges (author, title, text, game, provider, leaderboard, achievement,
             starts, ends)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id`,
        me.id,
        body.title,
        body.text ?? "",
        body.game,
        body.provider,
        body.leaderboard,
        body.achievement,
        time,
        time + body.days * 24 * 3600,
    );
    await c.db.run("INSERT INTO challenge_members VALUES (?, ?)", id, me.id);
    return { id };
});

const CHALLENGES = `
    SELECT c.id, c.author AS user_id, c.title, c.text, c.game, g.name AS game_name, c.provider,
           c.leaderboard, c.achievement, c.starts, c.ends, b.format, b.lowest_first,
           coalesce(nullif(b.title, ''), CASE WHEN d.hidden THEN 'A secret achievement' END,
               nullif(d.title, ''), c.leaderboard, c.achievement) AS goal,
           (SELECT count(*) FROM challenge_members WHERE challenge = c.id) AS members,
           EXISTS (SELECT 1 FROM challenge_members
                   WHERE challenge = c.id AND user_id = ?1) AS joined
    FROM challenges c JOIN games g ON g.id = c.game
    LEFT JOIN leaderboards b ON b.game = c.game AND b.provider = c.provider AND b.id = c.leaderboard
    LEFT JOIN definitions d ON d.game = c.game AND d.provider = c.provider AND d.id = c.achievement
    WHERE NOT c.removed AND NOT g.hidden`;

route("GET", "/v1/challenges", async (c) => {
    const me = await c.me();
    const past = c.parameter("past") === "1";
    const rows = await c.db.all(
        `${CHALLENGES} AND ${past ? "c.ends <= ?2 ORDER BY c.ends DESC" : "c.ends > ?2 ORDER BY c.ends"}
         LIMIT 100`,
        me.id,
        now(),
    );
    return withCards(c, me, rows);
});
route("GET", "/v1/challenges/:", async (c, part) => {
    const me = await c.me();
    const row = await c.db.one(`${CHALLENGES} AND c.id = ?2`, me.id, number(part!));
    const [shown] = row ? await withCards(c, me, [row]) : [];
    if (!row || !shown) throw notFound("challenge");
    const [best, order] = row.lowest_first ? ["min", "ASC"] : ["max", "DESC"];
    const ranking = await c.db.all(
        row.leaderboard
            ? `SELECT m.user_id, CAST(${best}(s.value) AS TEXT) AS value FROM challenge_members m
               JOIN scores s ON s.user_id = m.user_id
               WHERE m.challenge = ? AND s.game = ? AND s.provider = ? AND s.leaderboard = ?
                 AND s.at BETWEEN ? AND ? AND NOT s.removed AND NOT s.assisted
                 AND s.suspicion = '' AND s.status <> 'imported'
               GROUP BY m.user_id ORDER BY ${best}(s.value) ${order}, min(s.at) LIMIT 100`
            : `SELECT m.user_id, p.unlocked_at AS value FROM challenge_members m
               JOIN progress p ON p.user_id = m.user_id
               WHERE m.challenge = ? AND p.game = ? AND p.provider = ? AND p.achievement = ?
                 AND p.unlocked_at BETWEEN ? AND ? AND NOT p.removed AND NOT p.assisted
                 AND p.suspicion = '' AND p.status <> 'imported'
               ORDER BY p.unlocked_at LIMIT 100`,
        row.id,
        row.game,
        row.provider,
        row.leaderboard ?? row.achievement,
        row.starts,
        row.ends,
    );
    return { ...shown, ranking: await withCards(c, me, ranking) };
});
route("PUT", "/v1/challenges/:/member", async (c, part) => {
    const me = await c.me();
    await c.refuseIf(me.id, "leaderboards", "social");
    const id = number(part!);
    const query = "SELECT 1 FROM challenges WHERE id = ? AND NOT removed AND ends > ?";
    if (!(await c.db.one(query, id, now()))) throw notFound("challenge");
    await c.db.run("INSERT OR IGNORE INTO challenge_members VALUES (?, ?)", id, me.id);
});
route("DELETE", "/v1/challenges/:/member", async (c, part) => {
    const me = await c.me();
    const query = "DELETE FROM challenge_members WHERE challenge = ? AND user_id = ?";
    await c.db.run(query, number(part!), me.id);
});
