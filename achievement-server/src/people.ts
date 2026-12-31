/** Who may see what of whom. Every answer about a member goes through this. */

import { DEFAULT_PRIVACY } from "./auth";
import { type Context, ONLINE, type Player, RANKS } from "./context";
import { type Row, now } from "./db";
import { ID, Refused, notFound } from "./http";

const RELATIONS = {
    friends: "SELECT 1 FROM friendships WHERE user_id = ?1 AND friend_id = ?2",
    // In any direction.
    blocked: `SELECT 1 FROM blocks WHERE (blocker = ?1 AND blocked = ?2)
              OR (blocker = ?2 AND blocked = ?1)`,
};
export async function are(
    c: Context,
    relation: keyof typeof RELATIONS,
    a: string,
    b: string,
): Promise<boolean> {
    return !!(await c.db.one(RELATIONS[relation], a, b));
}

/** Whether the viewer may see this section of a user, or, for "messages" and
 * "comments", write there. */
export async function may(c: Context, me: Player, user: Row, section: string): Promise<boolean> {
    if (me.id === user.id) return true;
    const level = JSON.parse(user.privacy)[section] ?? DEFAULT_PRIVACY[section];
    return level === "public" || (level === "friends" && (await are(c, "friends", me.id, user.id)));
}
export async function refuseHidden(
    c: Context,
    me: Player,
    user: Row,
    ...sections: string[]
): Promise<void> {
    for (const section of ["profile", ...sections]) {
        if (!(await may(c, me, user, section))) {
            throw new Refused(403, "private", "This player doesn't show this");
        }
    }
}

/** By the number of the account or by the name. Members who blocked each other
 * don't exist for each other. */
export async function findUser(c: Context, me: Player | null, who: string): Promise<Row> {
    const column = ID.test(who) ? "id" : "username";
    const user = await c.db.one(`SELECT * FROM users WHERE ${column} = ?`, who);
    if (!user || (me && me.id !== user.id && (await are(c, "blocked", me.id, user.id)))) {
        throw notFound("player");
    }
    return user;
}

/** What lists show of members, by their number. */
export async function cards(c: Context, me: Player, users: string[]): Promise<Map<string, Row>> {
    const ids = [...new Set(users)];
    if (!ids.length) return new Map();
    const rows = await c.db.all(
        `SELECT u.id, u.username, u.avatar, u.verified, u.role, u.points, u.invisible,
                u.privacy ->> 'presence' AS presence, u.privacy ->> 'achievements' AS achievements,
                EXISTS (SELECT 1 FROM friendships f
                        WHERE f.user_id = ?1 AND f.friend_id = u.id) AS friend,
                max(s.seen_at, u.last_seen) AS last_seen, g.id AS game, g.name AS game_name
         FROM users u
         LEFT JOIN sessions s ON s.id = (
             SELECT id FROM sessions WHERE user_id = u.id AND seen_at > ?2
             ORDER BY game IS NULL, seen_at DESC LIMIT 1)
         LEFT JOIN games g ON g.id = s.game
         WHERE u.id IN (SELECT value FROM json_each(?3))`,
        me.id,
        now() - ONLINE,
        ids,
    );
    const shows = (row: Row, section: string) => {
        const level = row[section] ?? DEFAULT_PRIVACY[section];
        return row.id === me.id || level === "public" || (level === "friends" && !!row.friend);
    };
    return new Map(
        rows.map((row) => {
            const card: Row = {
                id: row.id,
                username: row.username,
                avatar: row.avatar,
                verified: !!row.verified,
                friend: !!row.friend,
                staff: RANKS[row.role]! >= RANKS.moderator!,
            };
            if (shows(row, "achievements")) card.points = row.points;
            if (shows(row, "presence") && (row.id === me.id || !row.invisible)) {
                card.online = row.last_seen > now() - ONLINE;
                card.last_seen = row.last_seen;
                card.game = card.online && row.game ? { id: row.game, name: row.game_name } : null;
            }
            return [row.id, card];
        }),
    );
}

/** Replaces the number of a member with their card, and leaves out those who
 * blocked the viewer or were blocked. */
export async function withCards(
    c: Context,
    me: Player,
    rows: Row[],
    column = "user_id",
): Promise<Row[]> {
    if (!rows.length) return [];
    const blocked = await c.db.all(
        `SELECT blocked AS id FROM blocks WHERE blocker = ?1
         UNION SELECT blocker FROM blocks WHERE blocked = ?1`,
        me.id,
    );
    const hidden = new Set(blocked.map((row) => row.id));
    const ids = rows.map((row) => row[column]).filter(Boolean);
    const found = await cards(c, me, ids);
    return rows
        .filter((row) => !hidden.has(row[column]))
        .map(({ [column]: user, ...row }) => ({ ...row, player: found.get(user) ?? null }));
}
