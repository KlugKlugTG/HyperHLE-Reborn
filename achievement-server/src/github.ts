/** Signing in with GitHub. The account number that GitHub itself tells this
 * server decides about configured roles, never a name.
 * https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps */

import { audit } from "./audit";
import {
    checkInvitation,
    confirmPassword,
    createUser,
    getCookie,
    startSession,
} from "./auth";
import { type Context, type Env, RANKS } from "./context";
import { digest, newToken } from "./crypto";
import { type Row, now } from "./db";
import { Refused, matching, maybe, route } from "./http";

const STATE_COOKIE = "__Host-hyperhle-github";
const REDIRECT = "/v1/auth/github/callback";

async function begin(c: Context, user: string | null, invitation: string | null): Promise<string> {
    if (!c.env.GITHUB_CLIENT_ID) {
        throw new Refused(503, "no_github", "This server doesn't offer GitHub");
    }
    const [state, verifier] = [newToken(), newToken()];
    await c.db.run(
        "INSERT INTO oauth_states VALUES (?, ?, ?, ?, ?)",
        await digest(state),
        verifier,
        user,
        invitation,
        now() + 600,
    );
    // The state must come back in the browser that it began in.
    c.answerHeaders.append(
        "Set-Cookie",
        `${STATE_COOKIE}=${state}; Max-Age=600; Path=/; HttpOnly; Secure; SameSite=Lax`,
    );
    const challenge = Buffer.from(await digest(verifier), "hex").toString("base64url");
    return `https://github.com/login/oauth/authorize?${new URLSearchParams({
        client_id: c.env.GITHUB_CLIENT_ID,
        redirect_uri: c.env.PUBLIC_URL + REDIRECT,
        state,
        code_challenge: challenge,
        code_challenge_method: "S256",
    })}`;
}

function go(c: Context, location: string): Response {
    const headers = new Headers(c.answerHeaders);
    headers.set("Location", location);
    return new Response(null, { status: 303, headers });
}

route("GET", "/v1/auth/github", async (c) => {
    await c.limit("github", c.address, 30, 900);
    return go(c, await begin(c, null, c.parameter("invitation", 40) || null));
});

/** Connects GitHub to the account. The browser continues at the address. */
route("POST", "/v1/account/github", async (c) => {
    const me = await c.me();
    const body = await c.body({ key: maybe(matching(/^[0-9a-f]{64}$/, "is wrong")) });
    await confirmPassword(c, me, body.key);
    return { location: await begin(c, me.id, null) };
});
route("DELETE", "/v1/account/github", async (c) => {
    const me = await c.me();
    if (me.row.password_check === null) {
        throw new Refused(409, "no_password", "Set a password first, or you can't sign in anymore");
    }
    if (me.rank > RANKS.contributor!) {
        throw new Refused(403, "forbidden", "Your role needs the connection to GitHub");
    }
    await c.db.run("UPDATE users SET github_id = NULL, github_login = NULL WHERE id = ?", me.id);
});

/** Returns the number and the name of the account. */
async function askGithub(env: Env, code: string, verifier: string) {
    const failed = new Refused(502, "github_failed", "GitHub doesn't answer. Please try again.");
    const answer = await fetch("https://github.com/login/oauth/access_token", {
        method: "POST",
        headers: { Accept: "application/json" },
        body: new URLSearchParams({
            client_id: env.GITHUB_CLIENT_ID!,
            client_secret: env.GITHUB_CLIENT_SECRET ?? "",
            code,
            code_verifier: verifier,
            redirect_uri: env.PUBLIC_URL + REDIRECT,
        }),
    });
    if (!answer.ok) throw failed;
    const token = (await answer.json<Row>()).access_token;
    if (!token) throw new Refused(401, "github_refused", "GitHub refused the sign-in");
    const user = await fetch("https://api.github.com/user", {
        headers: { Authorization: `Bearer ${token}`, "User-Agent": "hyperhle-achievement" },
    });
    if (!user.ok) throw failed;
    const data = await user.json<Row>();
    if (!Number.isSafeInteger(data.id) || typeof data.login !== "string") throw failed;
    // The token isn't kept: nothing else is needed from GitHub.
    return { id: data.id as number, login: data.login };
}

/** The role that the configuration of the server gives to a GitHub account. */
function configuredRole(env: Env, github: number): string | null {
    if (String(github) === env.OWNER_GITHUB_ID?.trim()) return "owner";
    const admins = (env.ADMIN_GITHUB_IDS ?? "").split(/[\s,]+/);
    return admins.includes(String(github)) ? "administrator" : null;
}

route("GET", REDIRECT, async (c) => {
    await c.limit("github", c.address, 30, 900);
    const state = c.parameter("state");
    const hash = await digest(state);
    const row = await c.db.one("SELECT * FROM oauth_states WHERE hash = ? AND expires > ?", hash, now());
    if (
        !row ||
        getCookie(c, STATE_COOKIE) !== state ||
        !(await c.db.run("DELETE FROM oauth_states WHERE hash = ?", hash))
    ) {
        throw new Refused(400, "bad_state", "Please begin the sign-in again");
    }
    const code = c.parameter("code");
    if (!code) return go(c, "/#/");
    const github = await askGithub(c.env, code, row.verifier);
    const owner = await c.db.value("SELECT id FROM users WHERE github_id = ?", github.id);
    if (row.user_id) {
        if (owner && owner !== row.user_id) {
            throw new Refused(409, "github_taken", "Another account has this GitHub account");
        }
        await c.db.run(
            "UPDATE users SET github_id = ?, github_login = ? WHERE id = ?",
            github.id,
            github.login,
            row.user_id,
        );
        await c.securityEvent("github_linked", row.user_id, { github: github.id });
        await applyRole(c, row.user_id);
        return go(c, "/#/settings");
    }
    let user = owner;
    if (!user) {
        // Those that the configuration names don't need an invitation: who
        // else could invite the first one?
        const invitation = configuredRole(c.env, github.id)
            ? null
            : await checkInvitation(c, row.invitation ?? undefined);
        user = await createUser(
            c,
            { username: await freeName(c, github.login), github },
            invitation,
        );
    }
    await c.db.run("UPDATE users SET github_login = ? WHERE id = ?", github.login, user);
    await applyRole(c, user);
    // An account with a second factor needs it here, too: /v1/auth/mfa.
    await startSession(c, user, "web", "Website (GitHub)", false, true);
    return go(c, "/");
});

async function freeName(c: Context, login: string): Promise<string> {
    const base = `${login.replace(/[^A-Za-z0-9-]/g, "").slice(0, 18)}`.replace(/^-+|-+$/g, "");
    const name = base.length < 3 || base.toLowerCase() in RANKS ? `player-${base || "x"}` : base;
    const taken = await c.db.all(
        "SELECT username FROM users WHERE username = ?1 OR username LIKE ?1 || '-%'",
        name,
    );
    const names = new Set(taken.map((row) => row.username.toLowerCase()));
    if (!names.has(name.toLowerCase())) return name;
    let index = 2;
    while (names.has(`${name}-${index}`.toLowerCase())) index++;
    return `${name}-${index}`;
}

/** Gives the role of the configuration, after GitHub has confirmed who this
 * is. */
export async function applyRole(c: Context, id: string): Promise<void> {
    const user = await c.db.one("SELECT * FROM users WHERE id = ?", id);
    if (!user?.github_id) return;
    const role = configuredRole(c.env, user.github_id);
    if (!role || RANKS[role]! <= RANKS[user.role]!) return;
    if (
        role === "administrator" &&
        (await c.db.one("SELECT 1 FROM revoked_admins WHERE github_id = ?", user.github_id))
    ) {
        return;
    }
    await c.db.batch([
        ...(role === "owner"
            ? [
                  c.db.query("INSERT OR IGNORE INTO owner_change VALUES (1)"),
                  c.db.query("UPDATE users SET role = 'administrator' WHERE role = 'owner'"),
              ]
            : []),
        c.db.query("UPDATE users SET role = ? WHERE id = ?", role, id),
        c.db.query("DELETE FROM owner_change"),
        // Sessions from before, maybe of a password that was easy to guess,
        // don't get the new power.
        c.db.query("DELETE FROM sessions WHERE user_id = ?", id),
        audit(c, null, "role", user, "From the configuration of the server", { role }),
    ]);
}
