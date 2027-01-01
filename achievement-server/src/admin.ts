/** Moderation and administration. Every change is written to the audit log,
 * and nobody can act on someone with the same or a higher role. */

import { audit } from "./audit";
import * as backup from "./backup";
import { ACTIVE, type Context, ONLINE, type Player, RANKS } from "./context";
import { digest, newCode } from "./crypto";
import { type Row, now, parsed, pattern } from "./db";
import {
    GAME,
    ID,
    Refused,
    anyObject,
    badRequest,
    choice,
    flag,
    integer,
    matching,
    maybe,
    notFound,
    number,
    route,
    text,
} from "./http";
import { removeAvatar, removeImagesOf } from "./images";
import { check, install } from "./metadata";
import { notify } from "./social";
import { deleteUser, recount, updateTotals } from "./totals";
import { LIMITS, record, shares } from "./usage";

const SIZE = 50;
const reason = text(3, 1000);
const page = (c: Context) => c.whole("page", 0) * SIZE;

/** A user that this administrator may act on. */
async function target(c: Context, me: Player, who: string): Promise<Row> {
    const user = await c.db.one("SELECT * FROM users WHERE id = ?", who);
    if (!user) throw notFound("player");
    if (RANKS[user.role]! >= me.rank) {
        throw new Refused(403, "forbidden", "You can't do this to someone with this role");
    }
    return user;
}
function confirm(user: Row, typed: string): void {
    if (typed !== user.username) throw badRequest("Enter the name of the player to confirm");
}
const onlyFor = (role: string) => new Refused(403, "forbidden", `Only the ${role} can do this`);

// Users

route("GET", "/v1/admin/users", async (c) => {
    await c.require("moderator");
    const q = c.parameter("q");
    const rows = await c.db.all(
        `SELECT id, username, role, verified, github_login, created_at, last_seen, points,
                (SELECT json_group_array(kind) FROM sanctions
                 WHERE user_id = users.id AND ${ACTIVE}) AS sanctions
         FROM users WHERE username LIKE ?1 ESCAPE '\\' OR github_login LIKE ?1 ESCAPE '\\' OR id = ?2
         ORDER BY created_at DESC LIMIT ${SIZE} OFFSET ?3`,
        pattern(q),
        q.trim(),
        page(c),
    );
    return rows.map((row) => parsed(row, "sanctions"));
});

route("GET", "/v1/admin/users/:", async (c, who) => {
    const me = await c.require("moderator");
    const user = await c.db.one(
        `SELECT id, username, role, verified, bio, avatar, github_id, github_login, totp_enabled,
                created_at, last_seen, achievements, points,
                (SELECT count(*) FROM progress WHERE user_id = users.id AND suspicion <> '')
                + (SELECT count(*) FROM scores WHERE user_id = users.id AND suspicion <> '')
                    AS suspicious
         FROM users WHERE id = ?`,
        who,
    );
    if (!user) throw notFound("player");
    user.sanctions = await c.db.all(
        `SELECT s.*, a.username AS actor_name FROM sanctions s
         LEFT JOIN users a ON a.id = s.actor WHERE s.user_id = ? ORDER BY s.id DESC`,
        who,
    );
    user.reports = await c.db.all(
        `SELECT id, target_kind, reason, text, at, status FROM reports
         WHERE owner = ? ORDER BY id DESC LIMIT 50`,
        who,
    );
    user.badges = await c.db.all("SELECT badge FROM user_badges WHERE user_id = ?", who);
    if (me.rank >= RANKS.administrator!) {
        // Addresses are nobody else's business.
        user.sessions = await c.db.all(
            `SELECT id, device_name, created_at, last_used FROM sessions
             WHERE user_id = ? ORDER BY last_used DESC`,
            who,
        );
        user.security_events = await c.db.all(
            `SELECT kind, address, at, detail FROM security_events
             WHERE user_id = ? ORDER BY id DESC LIMIT 50`,
            who,
        );
    }
    return user;
});

route("POST", "/v1/admin/users/:/sanctions", async (c, who) => {
    const me = await c.require("moderator");
    const body = await c.body({
        kind: choice("warning", "mute", "social", "leaderboards", "suspension", "ban"),
        // Without them, it has no end.
        hours: maybe(integer(1, 24 * 365)),
        reason,
    });
    const user = await target(c, me, who!);
    if (body.kind === "ban" && me.rank < RANKS.administrator!) throw onlyFor("administrator");
    if (body.kind === "suspension" && !body.hours) {
        throw badRequest("A suspension needs an end. Without one, it's a ban.");
    }
    const { kind } = body;
    const until = body.hours ? now() + body.hours * 3600 : null;
    const [result] = await c.db.batch([
        c.db.query(
            `INSERT INTO sanctions (user_id, kind, reason, actor, at, until)
             VALUES (?, ?, ?, ?, ?, ?) RETURNING id`,
            user.id,
            kind,
            body.reason,
            me.id,
            now(),
            until,
        ),
        audit(c, me, kind, user, body.reason, { hours: body.hours }),
        notify(c, user.id, "sanction", null, { what: kind, reason: body.reason, until }),
        ...(["suspension", "ban"].includes(kind)
            ? [c.db.query("UPDATE sessions SET game = NULL, seen_at = 0 WHERE user_id = ?", user.id)]
            : []),
    ]);
    return { id: result!.results[0]!.id };
});

async function lift(
    c: Context,
    me: Player,
    id: number,
    why: string,
): Promise<D1PreparedStatement[]> {
    const query = "SELECT * FROM sanctions WHERE id = ? AND lifted_at IS NULL";
    const row = await c.db.one(query, id);
    if (!row) throw notFound("sanction");
    if (row.kind === "ban" && me.rank < RANKS.administrator!) throw onlyFor("administrator");
    const user = await target(c, me, row.user_id);
    return [
        c.db.query("UPDATE sanctions SET lifted_at = ? WHERE id = ?", now(), id),
        audit(c, me, "lift", user, why, { kind: row.kind }),
        notify(c, user.id, "sanction_lifted", null, { what: row.kind }),
    ];
}
route("POST", "/v1/admin/sanctions/:/lift", async (c, part) => {
    const me = await c.require("moderator");
    const body = await c.body({ reason });
    await c.db.batch(await lift(c, me, number(part!), body.reason));
});

/** Removes a picture, text or name that breaks the rules. */
route("POST", "/v1/admin/users/:/clean", async (c, who) => {
    const me = await c.require("moderator");
    const body = await c.body({ what: choice("avatar", "bio", "username"), reason });
    const user = await target(c, me, who!);
    const name = `player-${newCode(2).toLowerCase().replace("-", "")}`;
    const changes = {
        avatar: () => removeAvatar(c, user.id),
        bio: () => [c.db.query("UPDATE users SET bio = '' WHERE id = ?", user.id)],
        username: () => [c.db.query("UPDATE users SET username = ? WHERE id = ?", name, user.id)],
    };
    const { what } = body;
    await c.db.batch([
        ...(await changes[what]()),
        // So that an appeal can be judged.
        audit(c, me, `clean_${what}`, user, body.reason, {
            old: what === "avatar" ? "" : user[what],
        }),
        notify(c, user.id, "cleaned", null, { what, reason: body.reason }),
    ]);
});

route("POST", "/v1/admin/users/:/sign-out", async (c, who) => {
    const me = await c.require("administrator");
    const body = await c.body({ reason });
    const user = await target(c, me, who!);
    await c.db.batch([
        c.db.query("DELETE FROM sessions WHERE user_id = ?", user.id),
        audit(c, me, "sign_out", user, body.reason),
    ]);
});

/** For someone who lost the password and all codes. The administrator has to
 * know from elsewhere that it is them. */
route("POST", "/v1/admin/users/:/recovery-code", async (c, who) => {
    const me = await c.require("administrator");
    const body = await c.body({ reason });
    const user = await target(c, me, who!);
    const code = newCode(4);
    await c.db.batch([
        c.db.query("DELETE FROM recovery_codes WHERE user_id = ? AND expires IS NOT NULL", user.id),
        c.db.query(
            "INSERT INTO recovery_codes VALUES (?, ?, ?)",
            user.id,
            await digest(code),
            now() + 24 * 3600,
        ),
        audit(c, me, "recovery_code", user, body.reason),
        notify(c, user.id, "recovery_code", null),
    ]);
    return { code };
});

route("POST", "/v1/admin/users/:/reset-mfa", async (c, who) => {
    const me = await c.require("owner");
    const body = await c.body({ reason, confirm: text(0, 200) });
    const user = await target(c, me, who!);
    confirm(user, body.confirm);
    await c.db.batch([
        c.db.query("UPDATE users SET totp_enabled = 0, totp_secret = NULL WHERE id = ?", user.id),
        c.db.query("DELETE FROM recovery_codes WHERE user_id = ?", user.id),
        c.db.query("DELETE FROM sessions WHERE user_id = ?", user.id),
        audit(c, me, "reset_mfa", user, body.reason),
    ]);
});

route("POST", "/v1/admin/users/:/delete", async (c, who) => {
    const me = await c.require("administrator");
    const body = await c.body({ reason, confirm: text(0, 200) });
    const user = await target(c, me, who!);
    confirm(user, body.confirm);
    await removeImagesOf(c, user.id);
    const entry = audit(c, me, "delete_user", user, body.reason, { github_id: user.github_id });
    await deleteUser(c.db, user.id, entry);
});

route("POST", "/v1/admin/users/:/verified", async (c, who) => {
    const me = await c.require("administrator");
    const body = await c.body({ verified: flag, reason });
    const user = await target(c, me, who!);
    await c.db.batch([
        c.db.query("UPDATE users SET verified = ? WHERE id = ?", body.verified, user.id),
        audit(c, me, body.verified ? "verify" : "unverify", user, body.reason),
    ]);
});

/** Administrators can make contributors, only the owner the rest. */
route("POST", "/v1/admin/users/:/role", async (c, who) => {
    const me = await c.require("administrator");
    const body = await c.body({
        role: choice("user", "contributor", "moderator", "administrator"),
        reason,
        confirm: text(0, 200),
    });
    const user = await target(c, me, who!);
    confirm(user, body.confirm);
    const highest = Math.max(RANKS[body.role]!, RANKS[user.role]!);
    if (highest > RANKS.contributor! && me.row.role !== "owner") throw onlyFor("owner");
    if (RANKS[body.role]! > RANKS.contributor! && !user.totp_enabled) {
        throw badRequest("This player has to set up two-factor authentication first");
    }
    const changes = [
        c.db.query("UPDATE users SET role = ? WHERE id = ?", body.role, user.id),
        audit(c, me, "role", user, body.reason, { old: user.role, role: body.role }),
        notify(c, user.id, "role", null, { role: body.role }),
    ];
    // Otherwise the configuration would give the role back at the next
    // sign-in.
    if (user.github_id && body.role === "administrator") {
        changes.push(c.db.query("DELETE FROM revoked_admins WHERE github_id = ?", user.github_id));
    } else if (user.github_id && user.role === "administrator") {
        changes.push(c.db.query("INSERT OR IGNORE INTO revoked_admins VALUES (?)", user.github_id));
    }
    if (body.role === "administrator") {
        changes.push(c.db.query("DELETE FROM revoked_accounts WHERE user_id = ?", user.id));
    } else if (user.role === "administrator") {
        changes.push(c.db.query("INSERT OR IGNORE INTO revoked_accounts VALUES (?)", user.id));
    }
    await c.db.batch(changes);
});

// Invitations

route("GET", "/v1/admin/invitations", async (c) => {
    await c.require("administrator");
    return c.db.all(
        `SELECT i.hash AS id, i.note, i.created_at, i.expires, a.username AS created_by,
                u.username AS used_by
         FROM invitations i LEFT JOIN users a ON a.id = i.created_by
         LEFT JOIN users u ON u.id = i.used_by ORDER BY i.created_at DESC LIMIT 100`,
    );
});
route("POST", "/v1/admin/invitations", async (c) => {
    const me = await c.require("administrator");
    const body = await c.body({ note: text(1, 100), days: integer(1, 90) });
    const code = newCode(4);
    const hash = await digest(code);
    await c.db.batch([
        c.db.query(
            "INSERT INTO invitations VALUES (?, ?, ?, ?, ?, NULL)",
            hash,
            me.id,
            body.note,
            now(),
            now() + body.days * 24 * 3600,
        ),
        audit(c, me, "invite", `invitation:${hash.slice(0, 8)}`, "", { note: body.note }),
    ]);
    return { code };
});
route("DELETE", "/v1/admin/invitations/:", async (c, hash) => {
    const me = await c.require("administrator");
    const query = "DELETE FROM invitations WHERE hash = ? AND used_by IS NULL";
    await c.db.batch([
        c.db.query(query, hash),
        audit(c, me, "withdraw_invitation", `invitation:${hash!.slice(0, 8)}`, ""),
    ]);
});

// Badges

const BADGE = /^[a-z0-9-]{2,40}$/;

route("GET", "/v1/admin/badges", async (c) => {
    await c.require("moderator");
    return c.db.all("SELECT * FROM badges ORDER BY title");
});
route("PUT", "/v1/admin/badges/:", async (c, badge) => {
    const me = await c.require("administrator");
    const body = await c.body({
        title: text(1, 100),
        text: maybe(text(0, 200)),
        color: maybe(choice("gold", "silver", "bronze", "blue", "green", "red", "purple")),
    });
    if (!BADGE.test(badge!)) throw badRequest("The identifier has small letters, digits and dashes");
    await c.db.batch([
        c.db.query(
            `INSERT INTO badges VALUES (?, ?, ?, ?) ON CONFLICT DO UPDATE SET
                 title = excluded.title, text = excluded.text, color = excluded.color`,
            badge,
            body.title,
            body.text ?? "",
            body.color ?? "gold",
        ),
        audit(c, me, "badge", `badge:${badge}`, "", { title: body.title }),
    ]);
});
route("PUT", "/v1/admin/users/:/badges/:", async (c, who, badge) => {
    const me = await c.require("administrator");
    const user = await c.db.one("SELECT * FROM users WHERE id = ?", who);
    const row = await c.db.one("SELECT * FROM badges WHERE id = ?", badge);
    if (!user || !row) throw notFound("player or badge");
    const query = "INSERT OR IGNORE INTO user_badges VALUES (?, ?, ?)";
    if (!(await c.db.run(query, who, badge, now()))) return;
    await c.db.batch([
        audit(c, me, "give_badge", user, "", { badge }),
        notify(c, user.id, "badge", null, { badge, title: row.title }),
    ]);
});
route("DELETE", "/v1/admin/users/:/badges/:", async (c, who, badge) => {
    const me = await c.require("administrator");
    const user = await target(c, me, who!);
    await c.db.batch([
        c.db.query("DELETE FROM user_badges WHERE user_id = ? AND badge = ?", who, badge),
        audit(c, me, "take_badge", user, "", { badge }),
    ]);
});

// Reports, content and appeals

route("GET", "/v1/admin/reports", async (c) => {
    await c.require("moderator");
    const rows = await c.db.all(
        `SELECT r.*, u.username AS reporter_name, o.username AS owner_name FROM reports r
         LEFT JOIN users u ON u.id = r.reporter LEFT JOIN users o ON o.id = r.owner
         WHERE r.status = ? ORDER BY r.id LIMIT ${SIZE} OFFSET ?`,
        c.parameter("status") || "open",
        page(c),
    );
    return rows.map((row) => parsed(row, "snapshot"));
});
route("POST", "/v1/admin/reports/:", async (c, part) => {
    const me = await c.require("moderator");
    const body = await c.body({ status: choice("resolved", "dismissed"), reason });
    const id = number(part!);
    const row = await c.db.one("SELECT reporter FROM reports WHERE id = ? AND status = 'open'", id);
    if (!row) throw notFound("open report");
    await c.db.batch([
        c.db.query(
            "UPDATE reports SET status = ?, answer = ?, handled_by = ? WHERE id = ?",
            body.status,
            body.reason,
            me.id,
            id,
        ),
        audit(c, me, `report_${body.status}`, `report:${id}`, body.reason),
        ...(row.reporter ? [notify(c, row.reporter, "report", null, { status: body.status })] : []),
    ]);
});

const CONTENT: Record<string, [string, string]> = {
    post: ["posts", "user_id"],
    comment: ["comments", "author"],
};
/** Hides something from everybody, or shows it again. */
route("POST", "/v1/admin/content/:/:", async (c, kind, part) => {
    const me = await c.require("moderator");
    const body = await c.body({ removed: flag, reason });
    if (!Object.hasOwn(CONTENT, kind!)) throw notFound("page");
    const [table, owner] = CONTENT[kind!]!;
    const id = number(part!);
    const row = await c.db.one(`SELECT ${owner} AS owner FROM ${table} WHERE id = ?`, id);
    if (!row) throw notFound(kind!);
    if (row.owner && row.owner !== me.id) await target(c, me, row.owner);
    await c.db.batch([
        c.db.query(`UPDATE ${table} SET removed = ? WHERE id = ?`, body.removed, id),
        audit(c, me, body.removed ? "remove" : "restore", `${kind}:${id}`, body.reason),
    ]);
});

route("GET", "/v1/admin/appeals", async (c) => {
    await c.require("moderator");
    return c.db.all(
        `SELECT a.id, a.text, a.at, s.id AS sanction, s.kind, s.reason, s.until,
                s.at AS sanction_at, u.id AS user_id, u.username, x.username AS actor_name
         FROM appeals a JOIN sanctions s ON s.id = a.sanction JOIN users u ON u.id = s.user_id
         LEFT JOIN users x ON x.id = s.actor
         WHERE a.status = 'open' ORDER BY a.id LIMIT ${SIZE} OFFSET ?`,
        page(c),
    );
});
route("POST", "/v1/admin/appeals/:", async (c, part) => {
    const me = await c.require("moderator");
    const body = await c.body({ granted: flag, reason });
    const id = number(part!);
    const row = await c.db.one(
        `SELECT a.sanction, s.actor, s.lifted_at, s.user_id FROM appeals a
         JOIN sanctions s ON s.id = a.sanction WHERE a.id = ? AND a.status = 'open'`,
        id,
    );
    if (!row) throw notFound("open appeal");
    if (row.actor === me.id && me.rank < RANKS.administrator!) {
        throw new Refused(403, "forbidden", "Someone else has to judge your own decision");
    }
    const user = await target(c, me, row.user_id);
    const { granted } = body;
    await c.db.batch([
        c.db.query(
            "UPDATE appeals SET status = ?, answer = ? WHERE id = ?",
            granted ? "granted" : "refused",
            body.reason,
            id,
        ),
        ...(granted && row.lifted_at === null
            ? await lift(c, me, row.sanction, `Appeal: ${body.reason}`)
            : []),
        audit(c, me, "appeal", user, body.reason, { granted }),
        notify(c, user.id, "appeal", null, { granted, answer: body.reason }),
    ]);
});

// Achievements and scores that look wrong

const SUSPICIOUS = "suspicion <> '' AND NOT removed AND status <> 'reviewed'";

route("GET", "/v1/admin/suspicious", async (c) => {
    await c.require("moderator");
    return c.db.all(
        `SELECT x.*, u.username, g.name AS game_name FROM (
             SELECT 'achievement' AS kind, NULL AS score, user_id, game, provider,
                    achievement AS subject, CAST(percent AS TEXT) AS value, updated_at AS at,
                    status, suspicion
             FROM progress WHERE ${SUSPICIOUS}
             UNION ALL
             SELECT 'score', id, user_id, game, provider, leaderboard, CAST(value AS TEXT), at,
                    status, suspicion
             FROM scores WHERE ${SUSPICIOUS}) x
         JOIN users u ON u.id = x.user_id JOIN games g ON g.id = x.game
         ORDER BY x.at DESC LIMIT ${SIZE} OFFSET ?`,
        page(c),
    );
});
route("POST", "/v1/admin/judge", async (c) => {
    const me = await c.require("moderator");
    const body = await c.body({
        user_id: matching(ID, "isn't a player"),
        game: matching(GAME, "isn't a game"),
        provider: text(1, 20),
        subject: text(1, 200, false),
        // The number of a score. Without it, this is about an achievement.
        score: maybe(integer(1, Number.MAX_SAFE_INTEGER)),
        verdict: choice("accept", "remove", "restore"),
        reason,
    });
    const user = await target(c, me, body.user_id);
    const change = {
        accept: "status = 'reviewed', suspicion = '', removed = 0",
        remove: "removed = 1",
        restore: "removed = 0",
    }[body.verdict];
    const { game, provider, subject, score, verdict } = body;
    const where = [user.id, game, provider, subject];
    const [table, column] = score ? ["scores", "leaderboard"] : ["progress", "achievement"];
    const entry = `FROM ${table} WHERE user_id = ? AND game = ? AND provider = ? AND ${column} = ?
                   ${score ? `AND id = ${score}` : ""}`;
    if (!(await c.db.one(`SELECT 1 ${entry}`, ...where))) throw notFound("entry");
    await c.db.batch([
        c.db.query(`UPDATE ${table} SET ${change} ${entry.replace(`FROM ${table}`, "")}`, ...where),
        audit(c, me, `${verdict}_${score ? "score" : "achievement"}`, user, body.reason, {
            game,
            provider,
            subject,
            score,
        }),
        ...(verdict === "remove"
            ? [notify(c, user.id, "removed", null, { game, reason: body.reason })]
            : []),
        ...recount(c.db, [game]),
    ]);
    await updateTotals(c.db, user.id);
});

// Games and their achievements

route("PATCH", "/v1/admin/games/:", async (c, game) => {
    const me = await c.require("administrator");
    const body = await c.body({ name: maybe(text(1, 100)), hidden: maybe(flag), reason });
    if (!(await c.db.one("SELECT 1 FROM games WHERE id = ?", game))) throw notFound("game");
    await c.db.batch([
        c.db.query(
            "UPDATE games SET name = coalesce(?, name), hidden = coalesce(?, hidden) WHERE id = ?",
            body.name,
            body.hidden,
            game,
        ),
        audit(c, me, "game", `game:${game}`, body.reason, { name: body.name, hidden: body.hidden }),
    ]);
});
/** A file of the achievement database, put in directly. */
route("PUT", "/v1/admin/metadata", async (c) => {
    const me = await c.require("administrator");
    const { data } = await c.body({ data: anyObject });
    check(data);
    await install(c.db, data, "", audit(c, me, "metadata", `game:${data.game}`, ""));
});
route("GET", "/v1/admin/contributions", async (c) => {
    await c.require("administrator");
    const rows = await c.db.all(
        `SELECT c.*, u.username FROM contributions c LEFT JOIN users u ON u.id = c.user_id
         WHERE c.status = 'open' ORDER BY c.id LIMIT 20`,
    );
    return rows.map((row) => parsed(row, "data"));
});
route("POST", "/v1/admin/contributions/:", async (c, part) => {
    const me = await c.require("administrator");
    const { accept, reason: why } = await c.body({ accept: flag, reason });
    const id = number(part!);
    const row = await c.db.one("SELECT * FROM contributions WHERE id = ? AND status = 'open'", id);
    if (!row) throw notFound("open contribution");
    const changes = [
        c.db.query(
            "UPDATE contributions SET status = ?, answer = ?, reviewed_by = ? WHERE id = ?",
            accept ? "accepted" : "refused",
            why,
            me.id,
            id,
        ),
        audit(c, me, "contribution", `game:${row.game}`, why, { accept }),
        ...(row.user_id
            ? [notify(c, row.user_id, "contribution", null, { game: row.game, accept })]
            : []),
    ];
    if (accept) await install(c.db, check(JSON.parse(row.data)), "", ...changes);
    else await c.db.batch(changes);
});

// The platform

route("POST", "/v1/admin/announcements", async (c) => {
    const me = await c.require("administrator");
    const body = await c.body({ title: text(3, 100), text: text(1, 5000) });
    const [result] = await c.db.batch([
        c.db.query(
            "INSERT INTO announcements (title, text, at) VALUES (?, ?, ?) RETURNING id",
            body.title,
            body.text,
            now(),
        ),
        audit(c, me, "announce", "announcement", "", { title: body.title }),
    ]);
    return { id: result!.results[0]!.id };
});
route("DELETE", "/v1/admin/announcements/:", async (c, part) => {
    const me = await c.require("administrator");
    const id = number(part!);
    await c.db.batch([
        c.db.query("UPDATE announcements SET removed = 1 WHERE id = ?", id),
        audit(c, me, "withdraw_announcement", `announcement:${id}`, ""),
    ]);
});

/** What can be set, and by whom. */
const SETTINGS = {
    maintenance: [flag, "administrator"],
    rules: [text(0, 20_000), "administrator"],
    challenges: [flag, "administrator"],
    posts: [flag, "administrator"],
    registration: [choice("open", "invitation", "closed"), "owner"],
} as const;

route("GET", "/v1/admin/settings", async (c) => {
    await c.require("administrator");
    const defaults = { maintenance: false, rules: "", challenges: true, posts: true };
    const rows = await c.db.all("SELECT * FROM settings");
    const set = rows
        .filter((row) => Object.hasOwn(SETTINGS, row.key))
        .map((row) => [row.key, JSON.parse(row.value)]);
    return { ...defaults, registration: "open", ...Object.fromEntries(set) };
});
route("PUT", "/v1/admin/settings/:", async (c, key) => {
    const me = await c.require("administrator");
    if (!Object.hasOwn(SETTINGS, key!)) throw notFound("setting");
    const [checkValue, role] = SETTINGS[key as keyof typeof SETTINGS];
    if (me.rank < RANKS[role]!) throw onlyFor("owner");
    const { value, reason: why } = await c.body({ value: checkValue, reason });
    await c.db.batch([
        c.db.query(
            "INSERT INTO settings VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value",
            key,
            JSON.stringify(value),
        ),
        audit(c, me, "setting", `setting:${key}`, why, { value }),
    ]);
});

/** How the server is doing, and what waits for someone. */
route("GET", "/v1/admin/overview", async (c) => {
    await c.require("moderator");
    await record(c.env, true);
    const day = now() - 24 * 3600;
    const results = await c.db.batch([
        c.db.query(
            `SELECT
                 (SELECT count(*) FROM reports WHERE status = 'open') AS reports,
                 (SELECT count(*) FROM appeals WHERE status = 'open') AS appeals,
                 (SELECT count(*) FROM contributions WHERE status = 'open') AS contributions,
                 (SELECT count(*) FROM progress WHERE ${SUSPICIOUS})
                 + (SELECT count(*) FROM scores WHERE ${SUSPICIOUS}) AS suspicious`,
        ),
        c.db.query(
            `SELECT
                 (SELECT count(*) FROM users) AS players,
                 (SELECT count(*) FROM users WHERE created_at > ?1) AS new_players,
                 (SELECT count(DISTINCT user_id) FROM sessions WHERE seen_at > ?2) AS online,
                 (SELECT count(*) FROM errors WHERE at > ?1) AS errors,
                 (SELECT count(*) FROM images) AS images,
                 (SELECT coalesce(sum(bytes), 0) FROM images) AS image_bytes`,
            day,
            now() - ONLINE,
        ),
        c.db.query("SELECT * FROM usage ORDER BY day DESC LIMIT 14"),
        c.db.query("SELECT * FROM backups ORDER BY id DESC LIMIT 5"),
    ]);
    const [waiting, statistics, days, backups] = results.map((result) => result.results);
    return {
        waiting: waiting![0],
        statistics: statistics![0],
        // Which part of each limit is used, from 0 to 1.
        usage: { shares: await shares(c.db), limits: LIMITS, days },
        backups: { configured: backup.isConfigured(c.env), list: backups },
    };
});
route("POST", "/v1/admin/backup", async (c) => {
    const me = await c.require("administrator");
    if (!backup.isConfigured(c.env)) {
        throw new Refused(503, "no_backup", "The backup isn't configured: see docs/backups.md");
    }
    await backup.begin(c.db);
    await c.db.batch([audit(c, me, "backup", "backup", "")]);
});

route("GET", "/v1/admin/errors", async (c) => {
    await c.require("administrator");
    return c.db.all(`SELECT * FROM errors ORDER BY id DESC LIMIT ${SIZE} OFFSET ?`, page(c));
});
route("GET", "/v1/admin/security", async (c) => {
    await c.require("administrator");
    return c.db.all(
        `SELECT e.*, u.username FROM security_events e LEFT JOIN users u ON u.id = e.user_id
         ORDER BY e.id DESC LIMIT ${SIZE} OFFSET ?`,
        page(c),
    );
});
/** The owner sees what everybody did, the others their own actions. */
route("GET", "/v1/admin/audit", async (c) => {
    const me = await c.require("moderator");
    return c.db.all(
        `SELECT * FROM audit_log WHERE ?1 OR actor = ?2 ORDER BY id DESC LIMIT ${SIZE} OFFSET ?3`,
        me.row.role === "owner",
        me.id,
        page(c),
    );
});
