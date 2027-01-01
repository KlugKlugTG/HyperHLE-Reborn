/** Sums for profiles, rankings and rarity, so that those don't add up
 * everything at each request. */

import type { Database } from "./db";

/** What counts for rankings. */
export const COUNTS =
    "NOT p.assisted AND NOT p.removed AND p.suspicion = '' AND p.unlocked_at IS NOT NULL";

/** With fewer players, everything would look rare. */
export const ENOUGH_PLAYERS = 5;
/** For queries where "g" is the game and "d" the definition. */
export const RARE = `g.players >= ${ENOUGH_PLAYERS} AND d.unlocked <= g.players * 0.2`;
export const RARITY = "CASE WHEN g.players > 0 THEN CAST(d.unlocked AS REAL) / g.players END";

/** Counts again how many play these games, and have their achievements. Both
 * only write what has changed. `played` are the games that may have other
 * players than before: counting them reads much for popular ones. */
export function recount(
    db: Database,
    games: string[],
    played: string[] = games,
): D1PreparedStatement[] {
    const players = db.query(
        `WITH n AS (
             SELECT g.id, (SELECT count(*) FROM (
                 SELECT user_id FROM progress WHERE game = g.id
                 UNION SELECT user_id FROM plays WHERE game = g.id)) AS n
             FROM games g WHERE g.id IN (SELECT value FROM json_each(?)))
         UPDATE games SET players = n.n FROM n
         WHERE games.id = n.id AND games.players <> n.n`,
        played,
    );
    const counts = [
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
    return [...(played.length ? [players] : []), ...(games.length ? counts : [])];
}

/** After a session, when nothing was unlocked. */
export async function updatePlayTime(db: Database, user: string): Promise<void> {
    await db.run(
        `UPDATE users SET seconds = (SELECT coalesce(sum(seconds), 0) FROM plays
                                     WHERE user_id = ?1) WHERE id = ?1`,
        user,
    );
}

export async function updateTotals(db: Database, user: string): Promise<void> {
    const games = await db.all(
        // A game is complete with all achievements of one service: it may have
        // changed from one to another.
        `SELECT DISTINCT d.game FROM definitions d
         LEFT JOIN progress p ON p.user_id = ?1 AND p.game = d.game
             AND p.provider = d.provider AND p.achievement = d.id AND ${COUNTS}
         WHERE d.known AND d.game IN (SELECT game FROM progress WHERE user_id = ?1)
         GROUP BY d.game, d.provider HAVING count(*) = count(p.achievement)`,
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
        // What others answered stays, below a gap.
        db.query("UPDATE comments SET text = '', deleted = 1 WHERE author = ?", user),
        db.query("DELETE FROM users WHERE id = ?", user),
        ...recount(
            db,
            games.map((row) => row.game),
        ),
    ]);
}
