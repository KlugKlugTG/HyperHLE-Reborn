/** Posts with votes and nested comments, and following their authors. */

import { type Context, type Player, RANKS } from "./context";
import { type Row, now } from "./db";
import {
    GAME,
    ID,
    badRequest,
    integer,
    matching,
    maybe,
    notFound,
    number,
    route,
    text,
} from "./http";
import { removeImages } from "./images";
import { are, cards, findUser, withCards } from "./people";
import { SIZE, notify, refuseDisabled } from "./social";
import { since } from "./time";

/** Answers can only go so deep. Those to the deepest go next to it. */
const DEPTH = 8;

// The rankings of Reddit, from the source code that it published:
// https://github.com/reddit-archive/reddit/blob/master/r2/r2/lib/db/_sorts.pyx

/** Ten times the votes are worth 12.5 hours. */
export function hot(score: number, at: number): number {
    const order = Math.log10(Math.max(Math.abs(score), 1));
    return Math.sign(score) * order + (at - 1134028003) / 45000;
}
/** How good a comment surely is: the lower end of the Wilson interval, so that
 * few votes count less than many with the same share. */
export function confidence(ups: number, downs: number): number {
    const n = ups + downs;
    if (!n) return 0;
    const z = 1.281551565545;
    const p = ups / n;
    const left = p + (z * z) / (2 * n);
    const right = z * Math.sqrt((p * (1 - p)) / n + (z * z) / (4 * n * n));
    return (left - right) / (1 + (z * z) / n);
}

// Following

route("GET", "/v1/following", async (c) => {
    const me = await c.me();
    const lists = {
        following: "SELECT followed AS id FROM follows WHERE follower = ? ORDER BY at DESC",
        followers: "SELECT follower AS id FROM follows WHERE followed = ? ORDER BY at DESC",
        blocked: "SELECT blocked AS id FROM blocks WHERE blocker = ?",
    };
    const results = await c.db.batch(
        Object.values(lists).map((query) => c.db.query(query, me.id)),
    );
    const rows = results.map((result) => result.results.map((row) => row.id));
    const found = await cards(c, me, rows.flat());
    return Object.fromEntries(
        Object.keys(lists).map((name, index) => [name, rows[index]!.map((id) => found.get(id))]),
    );
});
route("PUT", "/v1/following/:", async (c, who) => {
    const me = await c.me();
    await c.refuseIf(me.id, "social");
    await c.limit("follow", me.id, 100, 24 * 3600);
    const user = await findUser(c, me, who!);
    if (user.id === me.id) throw badRequest("You can't follow yourself");
    const query = "INSERT OR IGNORE INTO follows VALUES (?, ?, ?)";
    if (await c.db.run(query, me.id, user.id, now())) {
        await c.db.batch([notify(c, user.id, "follower", me)]);
    }
});
route("DELETE", "/v1/following/:", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    await c.db.run("DELETE FROM follows WHERE follower = ? AND followed = ?", me.id, user.id);
});

route("PUT", "/v1/blocked/:", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, null, who!);
    if (user.id === me.id) throw badRequest("You can't block yourself");
    await c.db.batch([
        c.db.query("INSERT OR IGNORE INTO blocks VALUES (?, ?)", me.id, user.id),
        c.db.query(
            `DELETE FROM follows WHERE (follower = ?1 AND followed = ?2)
             OR (follower = ?2 AND followed = ?1)`,
            me.id,
            user.id,
        ),
    ]);
});
route("DELETE", "/v1/blocked/:", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, null, who!);
    await c.db.run("DELETE FROM blocks WHERE blocker = ? AND blocked = ?", me.id, user.id);
});

// Posts

/** Without those whose author blocked the player (?1), or was blocked. */
const POSTS = `
    SELECT p.id, p.user_id, p.title, p.text, p.at, p.edited_at, p.ups - p.downs AS score,
           p.game, g.name AS game_name, p.image, i.width, i.height,
           coalesce((SELECT value FROM post_votes WHERE post = p.id AND user_id = ?1), 0) AS vote,
           (SELECT count(*) FROM comments
            WHERE post = p.id AND NOT removed AND NOT deleted) AS comments
    FROM posts p LEFT JOIN games g ON g.id = p.game LEFT JOIN images i ON i.id = p.image
    WHERE NOT p.removed AND NOT EXISTS (
        SELECT 1 FROM blocks WHERE (blocker = ?1 AND blocked = p.user_id)
            OR (blocker = p.user_id AND blocked = ?1))`;

const asJson = async (c: Context, me: Player, rows: Row[]) =>
    withCards(
        c,
        me,
        rows.map(({ game_name, width, height, ...row }) => ({
            ...row,
            game: row.game && { id: row.game, name: game_name ?? row.game },
            image: row.image && { id: row.image, width, height },
        })),
    );

const ORDER: Record<string, string> = {
    hot: "p.hot DESC",
    new: "p.id DESC",
    top: "p.ups - p.downs DESC, p.id DESC",
};
route("GET", "/v1/posts", async (c) => {
    const me = await c.me();
    const sort = c.parameter("sort") || "hot";
    if (!Object.hasOwn(ORDER, sort)) throw badRequest("There is no such order");
    const author = c.parameter("author");
    const rows = await c.db.all(
        `${POSTS} AND p.at >= ?2 AND (?3 = '' OR p.user_id = ?3) AND (?4 = '' OR p.game = ?4)
             AND (NOT ?5 OR p.user_id = ?1 OR EXISTS (
                 SELECT 1 FROM follows WHERE follower = ?1 AND followed = p.user_id))
         ORDER BY ${ORDER[sort]} LIMIT ${SIZE} OFFSET ?6`,
        me.id,
        since(c.parameter("period") || "all"),
        author && (await findUser(c, me, author)).id,
        c.parameter("game", 155),
        c.parameter("following") === "1",
        c.whole("page", 0) * SIZE,
    );
    return asJson(c, me, rows);
});

async function findPost(c: Context, me: Player, part: string): Promise<Row> {
    const row = await c.db.one(`${POSTS} AND p.id = ?2`, me.id, number(part));
    if (!row) throw notFound("post");
    return row;
}
/** What was reported has to be visible for this. */
export const refuseUnseenPost = async (c: Context, me: Player, part: string) =>
    void (await findPost(c, me, part));

/** A title, and maybe a text, a photo (POST /v1/images first) and the game
 * that it is about. */
route("POST", "/v1/posts", async (c) => {
    const me = await c.me();
    const body = await c.body({
        title: text(1, 200),
        text: maybe(text(0, 10_000)),
        image: maybe(matching(ID, "isn't a picture")),
        game: maybe(matching(GAME, "isn't a game")),
    });
    await c.refuseIf(me.id, "mute", "social");
    await refuseDisabled(c, "posts");
    await c.limit("post", me.id, 20, 3600);
    if (body.image) {
        const free = await c.db.one(
            `SELECT 1 FROM images WHERE id = ?1 AND user_id = ?2 AND kind = 'photo'
             AND NOT EXISTS (SELECT 1 FROM posts WHERE image = ?1)`,
            body.image,
            me.id,
        );
        if (!free) throw notFound("picture");
    }
    if (body.game && !(await c.db.one("SELECT 1 FROM games WHERE id = ? AND NOT hidden", body.game))) {
        throw notFound("game");
    }
    const time = now();
    const id: number = await c.db.value(
        `INSERT INTO posts (user_id, title, text, game, image, at, ups, hot)
         VALUES (?, ?, ?, ?, ?, ?, 1, ?) RETURNING id`,
        me.id,
        body.title,
        body.text ?? "",
        body.game,
        body.image,
        time,
        hot(1, time),
    );
    const data = { post: id, title: body.title, player: { id: me.id, username: me.row.username } };
    await c.db.batch([
        // Whoever writes something likes it.
        c.db.query("INSERT INTO post_votes VALUES (?, ?, 1)", id, me.id),
        c.db.query(
            `INSERT INTO notifications (user_id, kind, data, at)
             SELECT follower, 'post', ?, ? FROM follows WHERE followed = ?`,
            data,
            time,
            me.id,
        ),
    ]);
    await checkLinks(c, me, "post", id, `${body.title}\n${body.text ?? ""}`);
    return { id };
});

route("GET", "/v1/posts/:", async (c, part) => {
    const me = await c.me();
    const post = await findPost(c, me, part!);
    const newest = c.parameter("sort") === "new";
    const rows = await c.db.all(
        `SELECT m.id, m.parent, m.author AS user_id, m.text, m.at, m.edited_at, m.ups, m.downs,
                m.removed OR m.deleted AS gone,
                coalesce((SELECT value FROM comment_votes
                          WHERE comment = m.id AND user_id = ?), 0) AS vote
         FROM comments m WHERE m.post = ? ORDER BY m.id LIMIT 500`,
        me.id,
        post.id,
    );
    if (newest) rows.reverse();
    else rows.sort((a, b) => confidence(b.ups, b.downs) - confidence(a.ups, a.downs) || a.id - b.id);
    const blocked = new Set(
        (
            await c.db.all(
                `SELECT blocked AS id FROM blocks WHERE blocker = ?1
                 UNION SELECT blocker FROM blocks WHERE blocked = ?1`,
                me.id,
            )
        ).map((row) => row.id),
    );
    // What others answered stays where it is, below a gap.
    for (const row of rows) {
        row.gone = !!row.gone || blocked.has(row.user_id);
        row.score = row.ups - row.downs;
        delete row.ups;
        delete row.downs;
        if (row.gone) Object.assign(row, { user_id: null, text: "", score: 0, vote: 0 });
    }
    const [shown] = await asJson(c, me, [post]);
    return { post: shown, comments: await withCards(c, me, rows) };
});

route("PATCH", "/v1/posts/:", async (c, part) => {
    const me = await c.me();
    const body = await c.body({ text: text(0, 10_000) });
    await c.refuseIf(me.id, "mute", "social");
    await c.limit("edit", me.id, 60, 3600);
    // The title stays: others voted because of it.
    const query = "UPDATE posts SET text = ?, edited_at = ? WHERE id = ? AND user_id = ? AND NOT removed";
    if (!(await c.db.run(query, body.text, now(), number(part!), me.id))) throw notFound("post");
    await checkLinks(c, me, "post", number(part!), body.text);
});
route("DELETE", "/v1/posts/:", async (c, part) => {
    const me = await c.me();
    const post = number(part!);
    const images = await c.db.all(
        `SELECT i.id, i.store FROM posts p JOIN images i ON i.id = p.image
         WHERE p.id = ? AND p.user_id = ?`,
        post,
        me.id,
    );
    await c.db.run("DELETE FROM posts WHERE id = ? AND user_id = ?", post, me.id);
    await removeImages(c, images);
});

// Votes

const vote = { value: integer(-1, 1) };

async function setVote(
    c: Context,
    me: Player,
    kind: "post" | "comment",
    id: number,
    value: number,
): Promise<Row> {
    await c.refuseIf(me.id, "social");
    await c.limit("vote", me.id, 600, 3600);
    const votes = `${kind}_votes`;
    const results = await c.db.batch([
        value
            ? c.db.query(
                  `INSERT INTO ${votes} VALUES (?, ?, ?)
                   ON CONFLICT DO UPDATE SET value = excluded.value`,
                  id,
                  me.id,
                  value,
              )
            : c.db.query(`DELETE FROM ${votes} WHERE ${kind} = ? AND user_id = ?`, id, me.id),
        // Counted again, so that it can't drift away.
        c.db.query(
            `UPDATE ${kind}s SET
                 ups = (SELECT count(*) FROM ${votes} WHERE ${kind} = ?1 AND value = 1),
                 downs = (SELECT count(*) FROM ${votes} WHERE ${kind} = ?1 AND value = -1)
             WHERE id = ?1 RETURNING ups - downs AS score, at`,
            id,
        ),
    ]);
    const { score, at } = results[1]!.results[0]!;
    if (kind === "post") {
        await c.db.run("UPDATE posts SET hot = ? WHERE id = ?", hot(score, at), id);
    }
    return { score, vote: value };
}
route("PUT", "/v1/posts/:/vote", async (c, part) => {
    const me = await c.me();
    const { value } = await c.body(vote);
    const post = await findPost(c, me, part!);
    return setVote(c, me, "post", post.id, value);
});

// Comments

async function findComment(c: Context, me: Player, id: number): Promise<Row> {
    const row = await c.db.one(
        `SELECT m.* FROM comments m JOIN posts p ON p.id = m.post
         WHERE m.id = ? AND NOT m.removed AND NOT m.deleted AND NOT p.removed`,
        id,
    );
    if (!row || (await are(c, "blocked", me.id, row.author))) throw notFound("comment");
    return row;
}

/** What those who spread scams need. Addresses of this project are fine. */
const LINK = /\bhttps?:\/\/|\bwww\.|\bt\.me\/|\bdiscord\.gg\//i;
const OWN = /\bhttps?:\/\/github\.com\/KlugKlugTG\/HyperHLE-Reborn\b/gi;
const NEW = 7 * 24 * 3600;

/** Reports links from new accounts to the moderators. It hides nothing: most
 * links are harmless. */
async function checkLinks(
    c: Context,
    me: Player,
    kind: "post" | "comment",
    id: number,
    content: string,
): Promise<void> {
    if (me.rank > RANKS.user! || me.row.verified || now() - me.row.created_at > NEW) return;
    if (!LINK.test(content.replace(OWN, ""))) return;
    await c.db.run(
        `INSERT INTO reports (reporter, target_kind, target, owner, reason, text, snapshot, at)
         SELECT NULL, ?1, ?2, ?3, 'spam', ?4, ?5, ?6 WHERE NOT EXISTS (
             SELECT 1 FROM reports WHERE target_kind = ?1 AND target = ?2 AND reporter IS NULL
                 AND status = 'open')`,
        kind,
        String(id),
        me.id,
        "Automatic: a link from a new account. Look whether it's a scam.",
        { text: content },
        now(),
    );
}

/** To the post, or, with "parent", an answer to a comment. */
route("POST", "/v1/posts/:/comments", async (c, part) => {
    const me = await c.me();
    const body = await c.body({ text: text(1, 5000), parent: maybe(integer(1, 1e15)) });
    await c.refuseIf(me.id, "mute", "social");
    await refuseDisabled(c, "posts");
    await c.limit("comment", me.id, 60, 3600);
    const post = await findPost(c, me, part!);
    let parent: Row | null = null;
    if (body.parent !== undefined) {
        parent = await findComment(c, me, body.parent);
        if (parent.post !== post.id) throw notFound("comment");
    }
    const deep = parent && parent.depth >= DEPTH;
    const id: number = await c.db.value(
        `INSERT INTO comments (post, parent, depth, author, text, at, ups)
         VALUES (?, ?, ?, ?, ?, ?, 1) RETURNING id`,
        post.id,
        deep ? parent!.parent : (parent?.id ?? null),
        deep ? parent!.depth : parent ? parent.depth + 1 : 0,
        me.id,
        body.text,
        now(),
    );
    await c.db.batch([
        c.db.query("INSERT INTO comment_votes VALUES (?, ?, 1)", id, me.id),
        notify(c, parent?.author ?? post.user_id, parent ? "answer" : "comment", me, {
            post: post.id,
            text: body.text.slice(0, 100),
        }),
    ]);
    await checkLinks(c, me, "comment", id, body.text);
    return { id };
});
route("PUT", "/v1/comments/:/vote", async (c, part) => {
    const me = await c.me();
    const { value } = await c.body(vote);
    const comment = await findComment(c, me, number(part!));
    return setVote(c, me, "comment", comment.id, value);
});
route("PATCH", "/v1/comments/:", async (c, part) => {
    const me = await c.me();
    const body = await c.body({ text: text(1, 5000) });
    await c.refuseIf(me.id, "mute", "social");
    await c.limit("edit", me.id, 60, 3600);
    const query = `UPDATE comments SET text = ?, edited_at = ?
        WHERE id = ? AND author = ? AND NOT removed AND NOT deleted`;
    if (!(await c.db.run(query, body.text, now(), number(part!), me.id))) throw notFound("comment");
    await checkLinks(c, me, "comment", number(part!), body.text);
});
/** Only a gap remains, for the answers below it. */
route("DELETE", "/v1/comments/:", async (c, part) => {
    const me = await c.me();
    const query = "UPDATE comments SET text = '', deleted = 1 WHERE id = ? AND author = ?";
    await c.db.run(query, number(part!), me.id);
});
