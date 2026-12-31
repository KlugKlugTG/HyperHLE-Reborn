/** Accounts: signing up and in, sessions and second factors.
 *
 * Passwords never reach this server. The free plan gives a request 10 ms of
 * computing time, and a password needs far more than that to be hashed well.
 * So the member's device does it, with Argon2id and a salt from here, and
 * sends the result. The server keeps an HMAC of that, with a key that isn't in
 * the database: who steals the database can neither sign in with it nor try
 * out passwords. */

import type { Context, Player } from "./context";
import { RANKS } from "./context";
import {
    checkTotp,
    cleanCode,
    digest,
    isSame,
    newCode,
    newToken,
    random,
    toBase32,

} from "./crypto";
import { type Row, now, parsed } from "./db";
import { removeImagesOf } from "./images";
import { deleteUser } from "./totals";
import {
    GAME,
    ID,
    Refused,
    badRequest,
    choice,
    flag,
    list,
    matching,
    maybe,
    notFound,
    number,
    route,
    shape,
    text,
} from "./http";

const ACCESS_TIME = 30 * 60;
const REFRESH_TIME = 180 * 24 * 3600;
/** A client that didn't get the answer may use the old token again. */
const GRACE = 60;
const COOKIE = "__Host-hyperhle";
/** A page of another site can't add this without permission. */
const COOKIE_HEADER = "x-hyperhle";
/** https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html */
export const KDF = { name: "argon2id", memory: 19456, passes: 2, lanes: 1, length: 32 };

const RESERVED = ["admin", "administrator", "moderator", "owner", "hyperhle", "support", "system"];
export const DEFAULT_PRIVACY: Record<string, string> = {
    profile: "public",
    presence: "public",
    achievements: "public",
    statistics: "public",
    friends: "public",
    activity: "public",
    comments: "public",
    messages: "public",
};

const device = shape({ id: text(1, 64), name: text(1, 100) });
const salt = matching(/^[0-9a-f]{32}$/, "must be 32 hexadecimal digits");
const key = matching(/^[0-9a-f]{64}$/, "must be 64 hexadecimal digits");
const code = text(1, 40);

// Rules

export function checkUsername(username: string): string {
    if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{1,22}[A-Za-z0-9]$/.test(username)) {
        throw badRequest(
            "A name has 3 to 24 letters, digits, dots, dashes and underscores, " +
                "and begins and ends with a letter or digit",
        );
    }
    if (RESERVED.includes(username.toLowerCase())) throw badRequest("This name is reserved");
    return username;
}
async function refuseTaken(c: Context, username: string): Promise<void> {
    if (await c.db.one("SELECT 1 FROM users WHERE username = ?", username)) {
        throw new Refused(409, "name_taken", "This name is taken");
    }
}
const passwordCheck = (c: Context, saltHex: string, keyHex: string) =>
    c.secret.mac("password", `${saltHex}:${keyHex}`);

/** Until the owner decides otherwise, new members need an invitation. */
export async function checkInvitation(c: Context, invitation?: string): Promise<string | null> {
    const mode = await c.setting("registration", "invitation");
    if (mode === "open") return null;
    if (mode === "closed") throw new Refused(403, "closed", "This server doesn't accept new accounts");
    const hash = invitation ? await digest(cleanCode(invitation)) : "";
    if (
        !(await c.db.one(
            "SELECT 1 FROM invitations WHERE hash = ? AND used_by IS NULL AND expires > ?",
            hash,
            now(),
        ))
    ) {
        throw new Refused(403, "invitation_required", "You need a valid invitation");
    }
    return hash;
}

/** Makes the account, and uses the invitation in the same moment. */
export async function createUser(
    c: Context,
    user: { username: string; salt?: string; check?: string; github?: { id: number; login: string } },
    invitation: string | null,
): Promise<string> {
    const id = crypto.randomUUID();
    const time = now();
    const results = await c.db.batch([
        // Two people can't use one invitation at the same time.
        c.db.query(
            `INSERT OR IGNORE INTO users (id, username, password_salt, password_check, github_id,
                 github_login, created_at, last_seen)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7 WHERE ?8 IS NULL OR EXISTS (
                 SELECT 1 FROM invitations WHERE hash = ?8 AND used_by IS NULL)`,
            id,
            user.username,
            user.salt,
            user.check,
            user.github?.id,
            user.github?.login,
            time,
            invitation,
        ),
        c.db.query(
            `UPDATE invitations SET used_by = ?1 WHERE hash = ?2 AND used_by IS NULL
             AND EXISTS (SELECT 1 FROM users WHERE id = ?1)`,
            id,
            invitation,
        ),
    ]);
    if (!results[0]!.meta.changes) {
        throw new Refused(409, "name_taken", "This name or invitation was just taken");
    }
    await c.securityEvent("registered", id, { github: user.github?.id });
    return id;
}

// Sessions

export async function startSession(
    c: Context,
    user: string,
    deviceId: string,
    deviceName: string,
    mfa: boolean,
    cookie: boolean,
): Promise<Row> {
    const [access, refresh] = [newToken(), newToken()];
    const time = now();
    await c.db.run(
        `INSERT INTO sessions (id, user_id, access_hash, access_expires, refresh_hash,
             refresh_expires, device_id, device_name, mfa, created_at, last_used)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)`,
        crypto.randomUUID(),
        user,
        await digest(access),
        time + ACCESS_TIME,
        await digest(refresh),
        time + REFRESH_TIME,
        deviceId,
        deviceName,
        mfa,
        time,
    );
    return deliver(c, user, access, refresh, cookie);
}

async function deliver(c: Context, user: string, access: string, refresh: string, cookie: boolean) {
    const row = await c.db.one("SELECT id, username, role FROM users WHERE id = ?", user);
    const tokens: Row = { access_token: access, expires_in: ACCESS_TIME, user: row };
    if (cookie) setCookie(c, refresh, REFRESH_TIME);
    else tokens.refresh_token = refresh;
    return tokens;
}

/** For the website: its scripts can't read the token. */
function setCookie(c: Context, value: string, seconds: number): void {
    c.answerHeaders.append(
        "Set-Cookie",
        `${COOKIE}=${value}; Max-Age=${seconds}; Path=/; HttpOnly; Secure; SameSite=Strict`,
    );
}
export function getCookie(c: Context, name: string): string | undefined {
    const cookies = (c.request.headers.get("cookie") ?? "").split(/;\s*/);
    return cookies.find((cookie) => cookie.startsWith(`${name}=`))?.slice(name.length + 1);
}

/** Whether the second factor was proven. Accounts without one don't need it.
 * A recovery code works in place of a code. */
export async function checkSecondFactor(c: Context, user: Row, given?: string): Promise<boolean> {
    if (!user.totp_enabled) return false;
    if (!given) {
        throw new Refused(401, "code_required", "Enter the code from your authenticator app");
    }
    await c.limit("code", user.id, 10, 900);
    const step = await checkTotp(await c.secret.decrypt(user.totp_secret), given, user.totp_step);
    if (step !== null) {
        // Two requests at the same time can't both use it.
        const query = "UPDATE users SET totp_step = ?1 WHERE id = ?2 AND totp_step < ?1";
        if (await c.db.run(query, step, user.id)) return true;
    } else if (await useRecoveryCode(c, user.id, given)) {
        await c.securityEvent("recovery_code", user.id);
        return true;
    }
    throw new Refused(401, "bad_code", "This code is wrong or was used already");
}

async function useRecoveryCode(c: Context, user: string, given: string): Promise<boolean> {
    const query = `DELETE FROM recovery_codes
                   WHERE user_id = ? AND hash = ? AND (expires IS NULL OR expires > ?)`;
    return (await c.db.run(query, user, await digest(cleanCode(given)), now())) === 1;
}

async function newRecoveryCodes(c: Context, user: string): Promise<string[]> {
    const codes = Array.from({ length: 10 }, () => newCode(4));
    const hashes = await Promise.all(codes.map(digest));
    await c.db.batch([
        c.db.query("DELETE FROM recovery_codes WHERE user_id = ?", user),
        c.db.query(
            "INSERT INTO recovery_codes (user_id, hash) SELECT ?, value FROM json_each(?)",
            user,
            hashes,
        ),
    ]);
    return codes;
}

/** What a device needs to compute the key. For names that don't exist, too, so
 * that this doesn't tell which exist. */
route("POST", "/v1/auth/salt", async (c) => {
    const body = await c.body({ username: text(1, 100) });
    await c.limit("salt", c.address, 60, 900);
    const known = await c.db.value(
        "SELECT password_salt FROM users WHERE username = ?",
        body.username,
    );
    const invented = await c.secret.mac("salt", body.username.toLowerCase());
    return { salt: known ?? invented.slice(0, 32), kdf: KDF };
});

route("POST", "/v1/auth/register", async (c) => {
    const body = await c.body({
        username: text(1, 100),
        salt,
        key,
        invitation: maybe(text(1, 40)),
        device,
        cookie: maybe(flag),
    });
    await c.limit("register", c.address, 10, 3600);
    const invitation = await checkInvitation(c, body.invitation);
    checkUsername(body.username);
    await refuseTaken(c, body.username);
    const check = await passwordCheck(c, body.salt, body.key);
    const user = await createUser(c, { username: body.username, salt: body.salt, check }, invitation);
    const tokens = await startSession(
        c,
        user,
        body.device.id,
        body.device.name,
        false,
        !!body.cookie,
    );
    // There is no mail server, so these are the way back in.
    return { ...tokens, recovery_codes: await newRecoveryCodes(c, user) };
});

route("POST", "/v1/auth/login", async (c) => {
    const body = await c.body({
        username: text(1, 100),
        key,
        code: maybe(code),
        device,
        cookie: maybe(flag),
    });
    await c.limit("login", c.address, 30, 900);
    // Also for one account from many addresses.
    await c.limit("account", body.username.toLowerCase(), 20, 900);
    const user = await c.db.one("SELECT * FROM users WHERE username = ?", body.username);
    const check = await passwordCheck(c, user?.password_salt ?? "", body.key);
    if (!user || !isSame(user.password_check ?? "", check)) {
        await c.securityEvent("failed_login", user?.id ?? null, { username: body.username });
        throw new Refused(401, "bad_credentials", "The name or the password is wrong");
    }
    const mfa = await checkSecondFactor(c, user, body.code);
    return startSession(c, user.id, body.device.id, body.device.name, mfa, !!body.cookie);
});

async function refreshToken(c: Context): Promise<[string, boolean]> {
    const body = await c.body({ refresh_token: maybe(text(1, 100)) });
    if (body.refresh_token) return [body.refresh_token, false];
    const token = getCookie(c, COOKIE);
    if (!token || c.request.headers.get(COOKIE_HEADER) !== "1") {
        throw new Refused(401, "signed_out", "Please sign in");
    }
    return [token, true];
}

route("POST", "/v1/auth/refresh", async (c) => {
    const [token, cookie] = await refreshToken(c);
    const hash = await digest(token);
    const ended = new Refused(401, "signed_out", "The session has ended");
    const time = now();
    let session = await c.db.one(
        "SELECT * FROM sessions WHERE refresh_hash = ? AND refresh_expires > ?",
        hash,
        time,
    );
    if (!session) {
        session = await c.db.one(
            `SELECT s.*, u.used_at FROM used_refresh_tokens u
             JOIN sessions s ON s.id = u.session_id WHERE u.hash = ?`,
            hash,
        );
        if (!session) throw ended;
        if (time - session.used_at > GRACE) {
            // Either the member or a thief has the newer one.
            await c.db.run("DELETE FROM sessions WHERE id = ?", session.id);
            await c.securityEvent("refresh_reuse", session.user_id);
            throw ended;
        }
    }
    const [access, refresh] = [newToken(), newToken()];
    const results = await c.db.batch([
        c.db.query(
            "INSERT OR IGNORE INTO used_refresh_tokens VALUES (?, ?, ?)",
            session.refresh_hash,
            session.id,
            time,
        ),
        c.db.query(
            `UPDATE sessions SET access_hash = ?, access_expires = ?, refresh_hash = ?,
                 refresh_expires = ?, last_used = ?
             WHERE id = ? AND refresh_hash = ?`,
            await digest(access),
            time + ACCESS_TIME,
            await digest(refresh),
            time + REFRESH_TIME,
            time,
            session.id,
            session.refresh_hash,
        ),
    ]);
    // Another request was faster. The client tries again with its old token.
    if (!results[1]!.meta.changes) throw new Refused(409, "busy", "Please try again");
    return deliver(c, session.user_id, access, refresh, cookie);
});

route("POST", "/v1/auth/logout", async (c) => {
    const [token, cookie] = await refreshToken(c);
    await c.db.run("DELETE FROM sessions WHERE refresh_hash = ?", await digest(token));
    if (cookie) setCookie(c, "", 0);
});

/** Adds the second factor to a session that began without it. */
route("POST", "/v1/auth/mfa", async (c) => {
    const me = await c.me();
    const body = await c.body({ code });
    if (!(await checkSecondFactor(c, me.row, body.code))) {
        throw new Refused(400, "mfa_setup", "Set up two-factor authentication first");
    }
    await c.db.run("UPDATE sessions SET mfa = 1 WHERE id = ?", me.session);
});

// Signing in on a device through the website: the emulator does it like this,
// so nobody types a password there.

route("POST", "/v1/auth/device", async (c) => {
    const body = await c.body({ id: text(1, 64), name: text(1, 100) });
    await c.limit("device", c.address, 20, 900);
    const [deviceCode, userCode] = [newToken(), newCode(2)];
    await c.db.run(
        `INSERT INTO device_codes (device_hash, user_code, device_id, device_name, expires)
         VALUES (?, ?, ?, ?, ?)`,
        await digest(deviceCode),
        userCode,
        body.id,
        body.name,
        now() + 900,
    );
    return {
        device_code: deviceCode,
        user_code: userCode,
        verification_uri: `${c.env.PUBLIC_URL}/#/link`,
        expires_in: 900,
        interval: 5,
    };
});

route("POST", "/v1/auth/device/token", async (c) => {
    const body = await c.body({ device_code: text(1, 100) });
    await c.limit("device-token", c.address, 400, 900);
    const hash = await digest(body.device_code);
    const row = await c.db.one(
        "SELECT * FROM device_codes WHERE device_hash = ? AND expires > ?",
        hash,
        now(),
    );
    if (!row) throw new Refused(400, "expired_token", "The code has expired");
    if (row.denied) throw new Refused(400, "access_denied", "The request was refused");
    if (!row.user_id) {
        throw new Refused(400, "authorization_pending", "Waiting for the code to be entered");
    }
    if (!(await c.db.run("DELETE FROM device_codes WHERE device_hash = ?", hash))) {
        throw new Refused(400, "expired_token", "The code has expired");
    }
    // The one who approved it proved the second factor, not this device.
    return startSession(c, row.user_id, row.device_id, row.device_name, false, false);
});

/** Without an answer, this tells which device asks. */
route("POST", "/v1/account/device", async (c) => {
    const me = await c.me();
    const body = await c.body({ user_code: code, allow: maybe(flag) });
    await c.limit("device-code", me.id, 20, 900);
    const userCode = cleanCode(body.user_code);
    const row = await c.db.one(
        `SELECT * FROM device_codes
         WHERE user_code = ? AND expires > ? AND user_id IS NULL AND NOT denied`,
        userCode,
        now(),
    );
    if (!row) throw new Refused(404, "not_found", "This code is wrong or has expired");
    if (body.allow) {
        await c.db.run(
            "UPDATE device_codes SET user_id = ? WHERE user_code = ? AND user_id IS NULL",
            me.id,
            userCode,
        );
        await c.securityEvent("device_added", me.id, { device: row.device_name });
    } else if (body.allow === false) {
        await c.db.run("UPDATE device_codes SET denied = 1 WHERE user_code = ?", userCode);
    }
    return { device_name: row.device_name };
});

/** Sets a new password with a recovery code: an own one, or one that an
 * administrator made. */
route("POST", "/v1/auth/recover", async (c) => {
    const body = await c.body({ username: text(1, 100), code, salt, key });
    await c.limit("recover", c.address, 10, 3600);
    await c.limit("recover-account", body.username.toLowerCase(), 10, 3600);
    const user = await c.db.one("SELECT id FROM users WHERE username = ?", body.username);
    if (!user || !(await useRecoveryCode(c, user.id, body.code))) {
        throw new Refused(401, "bad_code", "The name or the code is wrong");
    }
    const check = await passwordCheck(c, body.salt, body.key);
    await c.db.batch([
        c.db.query(
            "UPDATE users SET password_salt = ?, password_check = ? WHERE id = ?",
            body.salt,
            check,
            user.id,
        ),
        // Whoever knew the old one is signed out.
        c.db.query("DELETE FROM sessions WHERE user_id = ?", user.id),
    ]);
    await c.securityEvent("password_reset", user.id);
});

// The own account

async function account(c: Context, me: Player): Promise<Row> {
    const row = (await c.db.one("SELECT * FROM users WHERE id = ?", me.id))!;
    parsed(row, "privacy", "favorite_games");
    const names = ["id", "username", "role", "bio", "avatar", "github_login", "favorite_games"];
    return {
        ...Object.fromEntries([...names, "created_at"].map((name) => [name, row[name]])),
        verified: !!row.verified,
        invisible: !!row.invisible,
        has_password: row.password_check !== null,
        totp_enabled: !!row.totp_enabled,
        mfa: me.mfa,
        privacy: { ...DEFAULT_PRIVACY, ...row.privacy },
        recovery_codes: await c.db.value(
            "SELECT count(*) FROM recovery_codes WHERE user_id = ?",
            me.id,
        ),
        sanctions: await c.db.all(
            `SELECT s.id, s.kind, s.reason, s.at, s.until, s.lifted_at, a.status AS appeal, a.answer
             FROM sanctions s LEFT JOIN appeals a ON a.sanction = s.id
             WHERE s.user_id = ? ORDER BY s.id DESC`,
            me.id,
        ),
    };
}
route("GET", "/v1/account", async (c) => account(c, await c.me(true)));

const visibility = maybe(choice("public", "friends", "private"));
const privacy = shape(
    Object.fromEntries(Object.keys(DEFAULT_PRIVACY).map((name) => [name, visibility])),
);

route("PATCH", "/v1/account", async (c) => {
    const me = await c.me();
    const body = await c.body({
        username: maybe(text(1, 100)),
        bio: maybe(text(0, 500)),
        privacy: maybe(privacy),
        invisible: maybe(flag),
        favorite_games: maybe(list(matching(GAME, "isn't a game"), 0, 12)),
    });
    await c.limit("change-account", me.id, 60, 3600);
    if (body.username !== undefined) {
        checkUsername(body.username);
        if (body.username.toLowerCase() !== me.row.username.toLowerCase()) {
            await refuseTaken(c, body.username);
            await c.limit("rename", me.id, 3, 30 * 24 * 3600);
        }
    }
    await c.db.run(
        `UPDATE users SET username = coalesce(?, username), bio = coalesce(?, bio),
             privacy = json_patch(privacy, ?), invisible = coalesce(?, invisible),
             favorite_games = coalesce(?, favorite_games) WHERE id = ?`,
        body.username,
        body.bio,
        body.privacy ?? {},
        body.invisible,
        body.favorite_games,
        me.id,
    );
    return account(c, me);
});

/** For changes that a borrowed device must not make. */
export async function confirmPassword(c: Context, me: Player, given?: string): Promise<void> {
    if (me.row.password_check === null) return;
    await c.limit("confirm", me.id, 10, 900);
    const check = await passwordCheck(c, me.row.password_salt, given ?? "");
    if (!isSame(me.row.password_check, check)) {
        throw new Refused(403, "bad_credentials", "The password is wrong");
    }
}

route("POST", "/v1/account/password", async (c) => {
    const me = await c.me();
    // Accounts from GitHub have no old one.
    const body = await c.body({ key: maybe(key), new_salt: salt, new_key: key });
    await confirmPassword(c, me, body.key);
    const check = await passwordCheck(c, body.new_salt, body.new_key);
    await c.db.batch([
        c.db.query(
            "UPDATE users SET password_salt = ?, password_check = ? WHERE id = ?",
            body.new_salt,
            check,
            me.id,
        ),
        c.db.query("DELETE FROM sessions WHERE user_id = ? AND id <> ?", me.id, me.session),
    ]);
    await c.securityEvent("password_changed", me.id);
});

route("GET", "/v1/account/sessions", async (c) => {
    const me = await c.me(true);
    return c.db.all(
        `SELECT id, device_name, created_at, last_used, id = ? AS current FROM sessions
         WHERE user_id = ? AND refresh_expires > ? ORDER BY last_used DESC`,
        me.session,
        me.id,
        now(),
    );
});
route("DELETE", "/v1/account/sessions/:", async (c, session) => {
    const me = await c.me(true);
    if (!ID.test(session!)) throw notFound("session");
    await c.db.run("DELETE FROM sessions WHERE id = ? AND user_id = ?", session, me.id);
});
/** All others. */
route("DELETE", "/v1/account/sessions", async (c) => {
    const me = await c.me(true);
    await c.db.run("DELETE FROM sessions WHERE user_id = ? AND id <> ?", me.id, me.session);
});

// The second factor

const confirmation = { key: maybe(key), code: maybe(code) };

route("POST", "/v1/account/totp", async (c) => {
    const me = await c.me();
    await confirmPassword(c, me, (await c.body(confirmation)).key);
    if (me.row.totp_enabled) throw badRequest("Two-factor authentication is on already");
    const secret = random(20);
    await c.db.run(
        "UPDATE users SET totp_secret = ?, totp_step = 0 WHERE id = ? AND NOT totp_enabled",
        await c.secret.encrypt(secret),
        me.id,
    );
    const shown = toBase32(secret);
    const uri = `otpauth://totp/HyperHLE:${me.row.username}?secret=${shown}&issuer=HyperHLE`;
    return { secret: shown, uri };
});
route("POST", "/v1/account/totp/enable", async (c) => {
    const me = await c.me();
    const body = await c.body({ code });
    if (me.row.totp_enabled || !me.row.totp_secret) throw badRequest("Begin with the first step");
    await c.limit("code", me.id, 10, 900);
    const step = await checkTotp(await c.secret.decrypt(me.row.totp_secret), body.code, 0);
    if (step === null) throw new Refused(400, "bad_code", "This code is wrong");
    await c.db.batch([
        c.db.query("UPDATE users SET totp_enabled = 1, totp_step = ? WHERE id = ?", step, me.id),
        c.db.query("UPDATE sessions SET mfa = 1 WHERE id = ?", me.session),
        // Other devices have to sign in again.
        c.db.query("DELETE FROM sessions WHERE user_id = ? AND id <> ?", me.id, me.session),
    ]);
    await c.securityEvent("totp_enabled", me.id);
    return { recovery_codes: await newRecoveryCodes(c, me.id) };
});
route("POST", "/v1/account/totp/disable", async (c) => {
    const me = await c.me();
    const body = await c.body(confirmation);
    await confirmPassword(c, me, body.key);
    if (me.rank > RANKS.contributor!) {
        throw new Refused(403, "forbidden", "Your role needs two-factor authentication");
    }
    await checkSecondFactor(c, me.row, body.code);
    await c.db.run("UPDATE users SET totp_enabled = 0, totp_secret = NULL WHERE id = ?", me.id);
    await c.securityEvent("totp_disabled", me.id);
});
/** New codes. The old ones don't work anymore. */
route("POST", "/v1/account/recovery-codes", async (c) => {
    const me = await c.me();
    const body = await c.body(confirmation);
    await confirmPassword(c, me, body.key);
    await checkSecondFactor(c, me.row, body.code);
    await c.securityEvent("new_recovery_codes", me.id);
    return { recovery_codes: await newRecoveryCodes(c, me.id) };
});

// Appeals, and leaving

route("POST", "/v1/account/sanctions/:/appeal", async (c, part) => {
    const me = await c.me(true);
    const body = await c.body({ text: text(1, 2000) });
    const sanction = number(part!);
    await c.limit("appeal", me.id, 5, 24 * 3600);
    if (!(await c.db.one("SELECT 1 FROM sanctions WHERE id = ? AND user_id = ?", sanction, me.id))) {
        throw notFound("decision");
    }
    const query = "INSERT OR IGNORE INTO appeals (sanction, text, at) VALUES (?, ?, ?)";
    if (!(await c.db.run(query, sanction, body.text, now()))) {
        throw new Refused(409, "exists", "You have appealed already");
    }
});

/** Everything that the server knows about a member, for that member. */
const EXPORT: Record<string, string> = {
    account: `id, username, github_id, github_login, role, verified, bio, privacy, invisible,
        favorite_games, created_at, last_seen, achievements, points, completed_games, seconds
        FROM users WHERE id`,
    sessions: "device_name, created_at, last_used FROM sessions WHERE user_id",
    events: `uuid, kind, game, version, provider, subject, CAST(value AS TEXT) AS value, at,
        assisted, status, received_at FROM events WHERE user_id`,
    images: "id, kind, bytes, width, height, at FROM images WHERE user_id",
    friends: `u.username, f.since FROM friendships f JOIN users u ON u.id = f.friend_id
        WHERE f.user_id`,
    following: "u.username FROM follows f JOIN users u ON u.id = f.followed WHERE f.follower",
    blocked: "u.username FROM blocks b JOIN users u ON u.id = b.blocked WHERE b.blocker",
    posts: "id, kind, game, image, data, at, removed FROM posts WHERE user_id",
    comments: "text, at, removed FROM comments WHERE author",
    reactions: "post, kind FROM reactions WHERE user_id",
    messages: "conversation, text, game, at, removed FROM messages WHERE author",
    notifications: "kind, data, at FROM notifications WHERE user_id",
    sanctions: "kind, reason, at, until, lifted_at FROM sanctions WHERE user_id",
    reports: "target_kind, reason, text, at, status FROM reports WHERE reporter",
    security_events: "kind, address, at, detail FROM security_events WHERE user_id",
};
route("GET", "/v1/account/export", async (c) => {
    const me = await c.me(true);
    await c.limit("export", me.id, 5, 24 * 3600);
    const names = Object.keys(EXPORT);
    const results = await c.db.batch(
        names.map((name) => c.db.query(`SELECT ${EXPORT[name]} = ?`, me.id)),
    );
    return Object.fromEntries(names.map((name, index) => [name, results[index]!.results]));
});

route("POST", "/v1/account/delete", async (c) => {
    const me = await c.me(true);
    // The name of the account, so that it doesn't happen by accident.
    const body = await c.body({ ...confirmation, username: text(1, 100) });
    if (me.row.role === "owner") {
        throw new Refused(403, "forbidden", "The owner has to give the server to someone else first");
    }
    await confirmPassword(c, me, body.key);
    if (body.username.toLowerCase() !== me.row.username.toLowerCase()) {
        throw badRequest("Enter the name of your account to confirm");
    }
    await checkSecondFactor(c, me.row, body.code);
    await removeImagesOf(c, me.id);
    await deleteUser(c.db, me.id);
    await c.securityEvent("account_deleted", null);
});

