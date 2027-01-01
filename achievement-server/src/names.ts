/** What games, achievements and leaderboards are called, if the achievement
 * database doesn't say it. Apple and the other services told this only to the
 * game itself, so it has to come from the players' devices. */

import known from "../../achievement-database/names.json";
import type { Env } from "./context";
import { Database } from "./db";
import { choice, flag, list, route, shape, text } from "./http";
import { PROVIDERS } from "./sync";

/** Games that are only known by their bundle identifier get a name. */
export async function apply(env: Env): Promise<void> {
    await new Database(env.DB).run(
        `UPDATE games SET name = n.value FROM json_each(?) n
         WHERE games.id = n.key AND NOT games.known AND games.name <> n.value`,
        known,
    );
}

const entries = <T extends Parameters<typeof shape>[0]>(more: T) =>
    list(
        shape({
            provider: choice(...PROVIDERS),
            id: text(1, 200, false),
            title: text(1, 200),
            ...more,
        }),
        0,
        500,
    );
const check = shape({
    name: text(0, 200),
    achievements: entries({
        locked_text: text(0, 1000),
        unlocked_text: text(0, 1000),
        hidden: flag,
    }),
    leaderboards: entries({}),
});

/** These only fill gaps: the achievement database is worth more, and nobody
 * can change what others already see. */
route("POST", "/v1/games/:/names", async (c, game) => {
    const me = await c.me();
    await c.refuseIf(me.id, "mute", "social");
    const data = check(await c.json(), "body");
    await c.limit("names", me.id, 200, 3600);
    // Only for a game that this player has, and only what is there already.
    const played = await c.db.one(
        `SELECT 1 FROM games WHERE id = ?1 AND NOT known AND (
             EXISTS (SELECT 1 FROM plays WHERE user_id = ?2 AND game = ?1)
             OR EXISTS (SELECT 1 FROM progress WHERE user_id = ?2 AND game = ?1)
             OR EXISTS (SELECT 1 FROM scores WHERE user_id = ?2 AND game = ?1))`,
        game,
        me.id,
    );
    if (!played) return { accepted: false };
    await c.db.batch([
        c.db.query("UPDATE games SET name = ?2 WHERE id = ?1 AND name = id AND ?2 <> ''", game, data.name),
        c.db.query(
            `UPDATE definitions SET title = v.value ->> 'title',
                 locked_text = v.value ->> 'locked_text',
                 unlocked_text = v.value ->> 'unlocked_text', hidden = v.value ->> 'hidden'
             FROM json_each(?2) v
             WHERE definitions.game = ?1 AND definitions.provider = v.value ->> 'provider'
                 AND definitions.id = v.value ->> 'id' AND NOT known AND title = ''`,
            game,
            data.achievements,
        ),
        c.db.query(
            `UPDATE leaderboards SET title = v.value ->> 'title' FROM json_each(?2) v
             WHERE leaderboards.game = ?1 AND leaderboards.provider = v.value ->> 'provider'
                 AND leaderboards.id = v.value ->> 'id' AND NOT known AND title = ''`,
            game,
            data.leaderboards,
        ),
    ]);
    return { accepted: true };
});
