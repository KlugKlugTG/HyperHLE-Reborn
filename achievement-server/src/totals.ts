/** Sums for profiles, rankings and rarity, so that those don't add up
 * everything at each request. */

import type { Database, Row } from "./db";

/** What counts for rankings. */
export const COUNTS =
    "NOT p.assisted AND NOT p.removed AND p.suspicion = '' AND p.unlocked_at IS NOT NULL";

/** With fewer players, everything would look rare. */
export const ENOUGH_PLAYERS = 5;
/** For queries where "g" is the game and "d" the definition. */
export const RARE = `g.players >= ${ENOUGH_PLAYERS} AND d.unlocked <= g.players * 0.2`;
export const RARITY = "CASE WHEN g.players > 0 THEN CAST(d.unlocked AS REAL) / g.players END";

/** Counts again how many play these games, and have their achievements. */
export function recount(db: Database, games: string[]): D1PreparedStatement[] {
    return [
        db.query(
            `UPDATE games SET players = (SELECT count(*) FROM (
                 SELECT user_id FROM progress WHERE game = games.id
                 UNION SELECT user_id FROM plays WHERE game = games.id))
             WHERE id IN (SELECT value FROM json_each(?))`,
            games,
        ),
        // Only writes what has changed.
        db.query(
            `WITH n AS (
                 SELECT d.game, d.provider, d.id, count(p.user_id) AS n FROM definitions d
                 LEFT JOIN progress p ON p.game = d.game AND p.provider = d.provider
                     AND p.achievement = d.id AND ${COUNTS}
                 WHERE d.game IN (SELECT value FROM json_each(?)) GROUP BY d.game, d.provider, d.id)
             UPDATE definitions SET unlocked = n.n FROM n
             WHERE definitions.game = n.game AND definitions.provider = n.provider
                 AND definitions.id = n.id AND definitions.unlocked <> n.n`,
            games,
        ),
    ];
}

/** Returns the games that the player has completed now. */
export async function updateTotals(db: Database, user: string): Promise<Row[]> {
    const before = await db.value("SELECT completed_games FROM users WHERE id = ?", user);
    const games = await db.all(
        // A game is complete with all achievements of one service: it may have
        // changed from one to another.
        `SELECT id, min(at) AS at FROM (
             SELECT d.game AS id, max(p.unlocked_at) AS at FROM definitions d
             LEFT JOIN progress p ON p.user_id = ?1 AND p.game = d.game
                 AND p.provider = d.provider AND p.achievement = d.id AND ${COUNTS}
             WHERE d.known AND d.game IN (SELECT game FROM progress WHERE user_id = ?1)
             GROUP BY d.game, d.provider HAVING count(*) = count(p.achievement))
         GROUP BY id ORDER BY at DESC`,
        user,
    );
    await db.run(
        `UPDATE users SET
             (achievements, points) = (
                 SELECT count(*), coalesce(sum(d.points), 0) FROM progress p
                 JOIN definitions d ON d.game = p.game AND d.provider = p.provider
                     AND d.id = p.achievement
                 WHERE p.user_id = ?1 AND ${COUNTS}),
             completed_games = ?2,
             seconds = (SELECT coalesce(sum(seconds), 0) FROM plays WHERE user_id = ?1)
         WHERE id = ?1`,
        user,
        games.length,
    );
    return games.slice(0, Math.max(0, games.length - before));
}

/** Photos have to be removed before: see src/images.ts. */
export async function deleteUser(
    db: Database,
    user: string,
    ...more: D1PreparedStatement[]
): Promise<void> {
    const games = await db.all(
        `SELECT game FROM progress WHERE user_id = ?1
         UNION SELECT game FROM plays WHERE user_id = ?1`,
        user,
    );
    await db.batch([
        ...more,
        db.query("DELETE FROM users WHERE id = ?", user),
        ...recount(
            db,
            games.map((row) => row.game),
        ),
    ]);
}
