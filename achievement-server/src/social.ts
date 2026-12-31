/** Friends, activity, comments, messages, challenges and notifications. */

import type { Context, Player } from "./context";
import { type Row, now, parsed } from "./db";
import {
    GAME,
    ID,
    Refused,
    badRequest,
    choice,
    integer,
    list,
    matching,
    maybe,
    notFound,
    number,
    route,
    text,
} from "./http";
import { removeImages } from "./images";
import { are, cards, findUser, may, refuseHidden, withCards } from "./people";

export const SIZE = 30;
const LAST = Number.MAX_SAFE_INTEGER;

/** Administrators can turn these off, for example during a wave of spam. */
async function refuseDisabled(c: Context, feature: string): Promise<void> {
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
    return (await c.db.one(
        `SELECT
             (SELECT count(*) FROM notifications WHERE user_id = ?1 AND NOT read) AS notifications,
             (SELECT count(*) FROM friend_requests WHERE receiver = ?1) AS requests,
             (SELECT count(*) FROM members m JOIN messages t ON t.conversation = m.conversation
                  AND t.id > m.seen
              WHERE m.user_id = ?1 AND NOT t.removed AND t.author IS NOT ?1) AS messages`,
        user,
    ))!;
}

function newPost(
    c: Context,
    me: Player,
    kind: string,
    data: Row,
    game: string | null = null,
    image?: string,
): D1PreparedStatement {
    return c.db.query(
        `INSERT INTO posts (user_id, kind, game, image, data, at)
         VALUES (?, ?, ?, ?, ?, ?) RETURNING id`,
        me.id,
        kind,
        game,
        image,
        data,
        now(),
    );
}

/** Tells friends and followers about new achievements. Many at once are one
 * post. */
export async function announce(
    c: Context,
    me: Player,
    unlocks: Map<string, Row[]>,
    completed: Row[],
): Promise<void> {
    const posts = [...unlocks].map(([game, all]) =>
        newPost(c, me, "unlock", { count: all.length, achievements: all.slice(0, 10) }, game),
    );
    for (const { id } of completed) {
        if (unlocks.has(id)) posts.push(newPost(c, me, "completed", {}, id));
    }
    await c.db.batch(posts);
}

// Friends

route("GET", "/v1/friends", async (c) => {
    const me = await c.me();
    const lists = {
        friends: "SELECT friend_id AS user_id, since FROM friendships WHERE user_id = ?",
        received: "SELECT sender AS user_id, at FROM friend_requests WHERE receiver = ?",
        sent: "SELECT receiver AS user_id, at FROM friend_requests WHERE sender = ?",
        following: "SELECT followed AS user_id FROM follows WHERE follower = ?",
        followers: "SELECT follower AS user_id FROM follows WHERE followed = ?",
        blocked: "SELECT blocked AS user_id FROM blocks WHERE blocker = ?",
    };
    const names = Object.keys(lists) as (keyof typeof lists)[];
    const results = await c.db.batch(names.map((name) => c.db.query(lists[name], me.id)));
    const rows = results.map((result) => result.results);
    const found = await cards(c, me, rows.flat().map((row) => row.user_id));
    const answer = Object.fromEntries(
        names.map((name, index) => [
            name,
            rows[index]!.map(({ user_id, ...row }) => ({ ...row, player: found.get(user_id)! })),
        ]),
    ) as unknown as Record<keyof typeof lists, Row[]>;
    answer.friends.sort(
        (a, b) =>
            Number(!!b.player.online) - Number(!!a.player.online) ||
            a.player.username.localeCompare(b.player.username),
    );
    return { ...answer, blocked: answer.blocked.map((row) => row.player) };
});

/** Asks for a friendship, or accepts the request of the other one. */
route("PUT", "/v1/friends/:", async (c, who) => {
    const me = await c.me();
    await c.refuseIf(me.id, "social");
    const user = await findUser(c, me, who!);
    if (user.id === me.id) throw badRequest("You are your own friend already");
    if (await are(c, "friends", me.id, user.id)) return;
    const request = "SELECT 1 FROM friend_requests WHERE sender = ? AND receiver = ?";
    if (await c.db.one(request, user.id, me.id)) {
        await c.db.batch([
            ...separate(c, me.id, user.id),
            c.db.query(
                "INSERT OR IGNORE INTO friendships VALUES (?1, ?2, ?3), (?2, ?1, ?3)",
                me.id,
                user.id,
                now(),
            ),
            notify(c, user.id, "friend_accepted", me),
            newPost(c, me, "friend", { player: { id: user.id, username: user.username } }),
        ]);
        return;
    }
    await c.limit("friend", me.id, 40, 24 * 3600);
    const query = "INSERT OR IGNORE INTO friend_requests VALUES (?, ?, ?)";
    if (await c.db.run(query, me.id, user.id, now())) {
        await c.db.batch([notify(c, user.id, "friend_request", me)]);
    }
});

function separate(c: Context, a: string, b: string): D1PreparedStatement[] {
    return [
        ["friendships", "user_id", "friend_id"],
        ["friend_requests", "sender", "receiver"],
    ].map(([table, one, other]) =>
        c.db.query(
            `DELETE FROM ${table} WHERE (${one} = ?1 AND ${other} = ?2)
             OR (${one} = ?2 AND ${other} = ?1)`,
            a,
            b,
        ),
    );
}
/** Ends a friendship, or refuses or takes back a request. */
route("DELETE", "/v1/friends/:", async (c, who) => {
    const me = await c.me();
    await c.db.batch(separate(c, me.id, (await findUser(c, me, who!)).id));
});

route("PUT", "/v1/following/:", async (c, who) => {
    const me = await c.me();
    await c.refuseIf(me.id, "social");
    await c.limit("follow", me.id, 100, 24 * 3600);
    const user = await findUser(c, me, who!);
    if (user.id === me.id) throw badRequest("You can't follow yourself");
    await refuseHidden(c, me, user);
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
        ...separate(c, me.id, user.id),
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

// Activity

/** Rows of "posts", as clients get them. */
export async function postsAsJson(c: Context, me: Player, rows: Row[]): Promise<Row[]> {
    if (!rows.length) return [];
    const more = await c.db.all(
        `SELECT p.id, g.name AS game_name, i.width, i.height,
             (SELECT json_group_object(kind, n) FROM (
                  SELECT kind, count(*) AS n FROM reactions WHERE post = p.id GROUP BY kind)
             ) AS reactions,
             (SELECT kind FROM reactions WHERE post = p.id AND user_id = ?) AS mine,
             (SELECT count(*) FROM comments WHERE post = p.id AND NOT removed) AS comments
         FROM posts p LEFT JOIN games g ON g.id = p.game LEFT JOIN images i ON i.id = p.image
         WHERE p.id IN (SELECT value FROM json_each(?))`,
        me.id,
        rows.map((row) => row.id),
    );
    const extra = new Map(more.map((row) => [row.id, row]));
    return withCards(
        c,
        me,
        rows.map((row) => {
            const { game_name, width, height, reactions, mine, comments } = extra.get(row.id)!;
            return {
                id: row.id,
                user_id: row.user_id,
                kind: row.kind,
                at: row.at,
                data: JSON.parse(row.data),
                game: row.game && { id: row.game, name: game_name },
                image: row.image && { id: row.image, width, height },
                reactions: JSON.parse(reactions),
                mine,
                comments,
            };
        }),
    );
}

/** What the player, their friends and those they follow did. In "all", also
 * the other members. */
route("GET", "/v1/activity", async (c) => {
    const me = await c.me();
    const rows = await c.db.all(
        `SELECT p.* FROM posts p JOIN users u ON u.id = p.user_id
         WHERE NOT p.removed AND p.id < ?2 AND (
             p.user_id = ?1
             OR (coalesce(u.privacy ->> 'activity', 'public') <> 'private' AND EXISTS (
                 SELECT 1 FROM friendships WHERE user_id = ?1 AND friend_id = p.user_id))
             OR (coalesce(u.privacy ->> 'activity', 'public') = 'public' AND (?3 OR EXISTS (
                 SELECT 1 FROM follows WHERE follower = ?1 AND followed = p.user_id))))
         ORDER BY p.id DESC LIMIT ${SIZE}`,
        me.id,
        c.whole("before", LAST),
        c.parameter("all") === "1",
    );
    return postsAsJson(c, me, rows);
});

/** A text, a photo (POST /v1/images first), or both. */
route("POST", "/v1/activity", async (c) => {
    const me = await c.me();
    const body = await c.body({
        text: text(0, 500),
        image: maybe(matching(ID, "isn't a picture")),
    });
    await c.refuseIf(me.id, "mute", "social");
    if (!body.text && !body.image) throw badRequest("Write something, or add a photo");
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
    const [result] = await c.db.batch([
        newPost(c, me, "text", { text: body.text }, null, body.image),
    ]);
    return { id: result!.results[0]!.id };
});

async function visiblePost(c: Context, me: Player, part: string): Promise<[Row, Row]> {
    const row = await c.db.one("SELECT * FROM posts WHERE id = ? AND NOT removed", number(part));
    if (!row) throw notFound("post");
    const user = await findUser(c, me, row.user_id);
    if (!(await may(c, me, user, "activity"))) throw notFound("post");
    return [row, user];
}

route("GET", "/v1/activity/:", async (c, part) => {
    const me = await c.me();
    const [row] = await visiblePost(c, me, part!);
    const comments = await c.db.all(
        `SELECT id, author AS user_id, text, at FROM comments
         WHERE post = ? AND NOT removed ORDER BY id LIMIT 200`,
        row.id,
    );
    return {
        post: (await postsAsJson(c, me, [row]))[0],
        comments: await withCards(c, me, comments),
    };
});
route("DELETE", "/v1/activity/:", async (c, part) => {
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

route("PUT", "/v1/activity/:/reaction", async (c, part) => {
    const me = await c.me();
    const body = await c.body({ kind: choice("like", "trophy", "wow", "laugh") });
    await c.refuseIf(me.id, "social");
    await c.limit("react", me.id, 300, 3600);
    const [row, user] = await visiblePost(c, me, part!);
    const query = "SELECT 1 FROM reactions WHERE user_id = ? AND post = ?";
    const old = await c.db.one(query, me.id, row.id);
    await c.db.batch([
        c.db.query(
            "INSERT INTO reactions VALUES (?, ?, ?) ON CONFLICT DO UPDATE SET kind = excluded.kind",
            me.id,
            row.id,
            body.kind,
        ),
        ...(old ? [] : [notify(c, user.id, "reaction", me, { post: row.id, reaction: body.kind })]),
    ]);
});
route("DELETE", "/v1/activity/:/reaction", async (c, part) => {
    const me = await c.me();
    await c.db.run("DELETE FROM reactions WHERE user_id = ? AND post = ?", me.id, number(part!));
});

async function comment(
    c: Context,
    me: Player,
    user: Row,
    profile: string | null,
    post: number | null,
): Promise<Row> {
    const body = await c.body({ text: text(1, 500) });
    await refuseHidden(c, me, user, "comments");
    await c.refuseIf(me.id, "mute", "social");
    await c.limit("comment", me.id, 60, 3600);
    const data = { text: body.text.slice(0, 100), ...(post ? { post } : {}) };
    const [result] = await c.db.batch([
        c.db.query(
            `INSERT INTO comments (author, profile, post, text, at)
             VALUES (?, ?, ?, ?, ?) RETURNING id`,
            me.id,
            profile,
            post,
            body.text,
            now(),
        ),
        notify(c, user.id, "comment", me, data),
    ]);
    return { id: result!.results[0]!.id };
}
route("POST", "/v1/activity/:/comments", async (c, part) => {
    const me = await c.me();
    const [row, user] = await visiblePost(c, me, part!);
    return comment(c, me, user, null, row.id);
});
route("POST", "/v1/players/:/comments", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    return comment(c, me, user, user.id, null);
});
route("GET", "/v1/players/:/comments", async (c, who) => {
    const me = await c.me();
    const user = await findUser(c, me, who!);
    await refuseHidden(c, me, user);
    const rows = await c.db.all(
        `SELECT id, author AS user_id, text, at FROM comments
         WHERE profile = ? AND NOT removed AND id < ? ORDER BY id DESC LIMIT ${SIZE}`,
        user.id,
        c.whole("before", LAST),
    );
    return withCards(c, me, rows);
});
/** The own ones, and those on the own profile and posts. */
route("DELETE", "/v1/comments/:", async (c, part) => {
    const me = await c.me();
    await c.db.run(
        `DELETE FROM comments WHERE id = ?1 AND (author = ?2 OR profile = ?2 OR EXISTS (
             SELECT 1 FROM posts WHERE posts.id = comments.post AND posts.user_id = ?2))`,
        number(part!),
        me.id,
    );
});

// Messages

/** The members. Only they can know that the conversation exists. */
async function membersOf(c: Context, me: Player, conversation: string): Promise<string[]> {
    const query = "SELECT user_id FROM members WHERE conversation = ?";
    const members = (await c.db.all(query, conversation)).map((row) => row.user_id);
    if (!members.includes(me.id)) throw notFound("conversation");
    return members;
}

route("GET", "/v1/conversations", async (c) => {
    const me = await c.me();
    const rows = await c.db.all(
        `SELECT c.id, c.title, c.updated_at, l.text AS last_text, l.game AS last_game,
                l.author AS last_author,
                (SELECT count(*) FROM messages t WHERE t.conversation = c.id AND t.id > m.seen
                     AND NOT t.removed AND t.author IS NOT ?1) AS unread,
                (SELECT json_group_array(user_id) FROM members
                 WHERE conversation = c.id AND user_id <> ?1) AS others
         FROM members m JOIN conversations c ON c.id = m.conversation
         LEFT JOIN messages l ON l.id = (SELECT max(id) FROM messages
             WHERE conversation = c.id AND NOT removed)
         WHERE m.user_id = ?1 ORDER BY c.updated_at DESC LIMIT 200`,
        me.id,
    );
    for (const row of rows) parsed(row, "others");
    const found = await cards(c, me, rows.flatMap((row) => row.others));
    return rows.map(({ others, ...row }) => ({
        ...row,
        players: others.map((user: string) => found.get(user)),
    }));
});

/** With one player, this is always the same conversation. */
route("POST", "/v1/conversations", async (c) => {
    const me = await c.me();
    const body = await c.body({
        players: list(text(1, 40), 1, 20),
        title: maybe(text(0, 60)),
    });
    await c.refuseIf(me.id, "mute", "social");
    await refuseDisabled(c, "messages");
    await c.limit("conversation", me.id, 40, 3600);
    const others = new Set<string>();
    for (const who of body.players) {
        const user = await findUser(c, me, who);
        if (user.id === me.id) continue;
        if (!(await may(c, me, user, "messages"))) {
            throw new Refused(403, "private", `${user.username} doesn't accept messages from you`);
        }
        others.add(user.id);
    }
    if (!others.size) throw badRequest("A conversation needs another player");
    const ids = [me.id, ...others];
    const pair = ids.length === 2 ? ids.sort().join(":") : null;
    const id = crypto.randomUUID();
    const results = await c.db.batch([
        c.db.query(
            "INSERT OR IGNORE INTO conversations VALUES (?, ?, ?, ?)",
            id,
            pair ? "" : (body.title ?? ""),
            pair,
            now(),
        ),
        c.db.query(
            `INSERT INTO members (conversation, user_id)
             SELECT c.id, value FROM conversations c, json_each(?2) WHERE c.id = ?1`,
            id,
            ids,
        ),
        c.db.query("SELECT id FROM conversations WHERE id = ? OR pair = ?", id, pair),
    ]);
    return { id: results[2]!.results[0]!.id };
});

route("GET", "/v1/conversations/:/messages", async (c, id) => {
    const me = await c.me();
    const members = await membersOf(c, me, id!);
    const before = c.whole("before", LAST);
    const rows = await c.db.all(
        `SELECT t.id, t.author, t.text, t.at, t.game, g.name AS game_name
         FROM messages t LEFT JOIN games g ON g.id = t.game
         WHERE t.conversation = ? AND NOT t.removed AND t.id < ? AND t.id > ?
         ORDER BY t.id DESC LIMIT 50`,
        id,
        before,
        c.whole("after", 0),
    );
    if (before === LAST && rows.length) {
        await c.db.run(
            "UPDATE members SET seen = ?1 WHERE conversation = ?2 AND user_id = ?3 AND seen < ?1",
            rows[0]!.id,
            id,
            me.id,
        );
    }
    return {
        title: await c.db.value("SELECT title FROM conversations WHERE id = ?", id),
        players: [...(await cards(c, me, members)).values()],
        messages: rows.reverse(),
    };
});

/** With a game, this invites to play it. */
route("POST", "/v1/conversations/:/messages", async (c, id) => {
    const me = await c.me();
    const body = await c.body({
        text: text(1, 2000),
        game: maybe(matching(GAME, "isn't a game")),
    });
    await c.refuseIf(me.id, "mute", "social");
    await refuseDisabled(c, "messages");
    await c.limit("message", me.id, 60, 60);
    const members = await membersOf(c, me, id!);
    if (members.length <= 2) {
        // Both may have changed their minds since the conversation began.
        const other = members.find((user) => user !== me.id);
        const user = other && (await c.db.one("SELECT * FROM users WHERE id = ?", other));
        if (
            !user ||
            (await are(c, "blocked", me.id, user.id)) ||
            !(await may(c, me, user, "messages"))
        ) {
            throw new Refused(403, "private", "This player doesn't accept messages from you");
        }
    }
    if (body.game && !(await c.db.one("SELECT 1 FROM games WHERE id = ? AND NOT hidden", body.game))) {
        throw notFound("game");
    }
    const time = now();
    const [result] = await c.db.batch([
        c.db.query(
            `INSERT INTO messages (conversation, author, text, game, at)
             VALUES (?, ?, ?, ?, ?) RETURNING id, at`,
            id,
            me.id,
            body.text,
            body.game,
            time,
        ),
        c.db.query("UPDATE conversations SET updated_at = ? WHERE id = ?", time, id),
    ]);
    return result!.results[0];
});
route("DELETE", "/v1/messages/:", async (c, part) => {
    const me = await c.me();
    await c.db.run("DELETE FROM messages WHERE id = ? AND author = ?", number(part!), me.id);
});
route("DELETE", "/v1/conversations/:", async (c, id) => {
    const me = await c.me();
    await membersOf(c, me, id!);
    await c.db.batch([
        c.db.query("DELETE FROM members WHERE conversation = ? AND user_id = ?", id, me.id),
        // The other one of two can start a new one, with both in it.
        c.db.query("UPDATE conversations SET pair = NULL WHERE id = ?", id),
        c.db.query(
            `DELETE FROM conversations WHERE id = ?1
             AND NOT EXISTS (SELECT 1 FROM members WHERE conversation = ?1)`,
            id,
        ),
    ]);
});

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
    post: "SELECT id, user_id AS owner, kind, data, image FROM posts WHERE id = ?",
    comment: "SELECT id, author AS owner, text, post, profile FROM comments WHERE id = ?",
    message: "SELECT id, author AS owner, text, conversation FROM messages WHERE id = ?",
};
route("POST", "/v1/reports", async (c) => {
    const me = await c.me();
    const body = await c.body({
        kind: choice("user", "post", "comment", "message"),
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
    if (body.kind === "message") await membersOf(c, me, target.conversation);
    if (body.kind === "post") await visiblePost(c, me, body.target);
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
