/** Signing in with GitHub. HyperHLE shows a code, which the player enters at
 * github.com, so there is no website of our own and no secret for it.
 *
 * The account number that GitHub itself tells this server decides about
 * configured roles, never a name.
 * https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#device-flow */

import { audit } from "./audit";
import { checkInvitation, confirmPassword, createUser, device, startSession } from "./auth";
import { type Context, type Env, RANKS } from "./context";
import { digest, newToken } from "./crypto";
import { type Row, now } from "./db";
import { Refused, matching, maybe, route, text } from "./http";

const failed = () => new Refused(502, "github_failed", "GitHub doesn't answer. Please try again.");

async function askGithub(path: string, values: Record<string, string>): Promise<Row> {
    const answer = await fetch(`https://github.com/login/${path}`, {
        method: "POST",
        headers: { Accept: "application/json", "User-Agent": "hyperhle-achievement" },
        body: new URLSearchParams(values),
    });
    if (!answer.ok) throw failed();
    return answer.json<Row>();
}

/** `user` is set to connect an account that exists. */
async function begin(
    c: Context,
    user: string | null,
    { id, name }: { id: string; name: string },
    invitation: string | null,
) {
    if (!c.env.GITHUB_CLIENT_ID) {
        throw new Refused(503, "no_github", "This server doesn't offer GitHub");
    }
    await c.limit("github", c.address, 20, 900);
    const asked = await askGithub("device/code", { client_id: c.env.GITHUB_CLIENT_ID });
    if (typeof asked.device_code !== "string" || typeof asked.user_code !== "string") throw failed();
    const code = newToken();
    const interval = Math.min(Math.max(Number(asked.interval) || 5, 5), 60);
    const lifetime = Math.min(Number(asked.expires_in) || 900, 900);
    // GitHub's code stays here: whoever has it can finish the sign-in.
    const secret = await c.secret.encrypt(new TextEncoder().encode(asked.device_code));
    await c.db.run(
        "INSERT INTO github_codes VALUES (?, ?, ?, ?, ?, ?, ?)",
        await digest(code),
        secret,
        id,
        name,
        user,
        invitation,
        now() + lifetime,
    );
    return {
        device_code: code,
        user_code: asked.user_code,
        verification_uri: "https://github.com/login/device",
        expires_in: lifetime,
        interval,
    };
}

route("POST", "/v1/auth/github", async (c) => {
    const body = await c.body({ device, invitation: maybe(text(1, 40)) });
    return begin(c, null, body.device, body.invitation ?? null);
});

/** Connects GitHub to the account. */
route("POST", "/v1/account/github", async (c) => {
    const me = await c.me();
    const body = await c.body({ key: maybe(matching(/^[0-9a-f]{64}$/, "is wrong")), device });
    await confirmPassword(c, me, body.key);
    return begin(c, me.id, body.device, null);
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
async function whoIs(env: Env, code: string) {
    const answer = await askGithub("oauth/access_token", {
        client_id: env.GITHUB_CLIENT_ID!,
        device_code: code,
        grant_type: "urn:ietf:params:oauth:grant-type:device_code",
    });
    if (!answer.access_token) {
        if (["authorization_pending", "slow_down"].includes(answer.error)) {
            throw new Refused(400, answer.error, "Waiting for the code to be entered");
        }
        if (answer.error === "access_denied") {
            throw new Refused(400, "access_denied", "The request was refused");
        }
        if (["expired_token", "token_expired"].includes(answer.error)) {
            throw new Refused(400, "expired_token", "The code has expired");
        }
        throw failed();
    }
    const user = await fetch("https://api.github.com/user", {
        headers: {
            Authorization: `Bearer ${answer.access_token}`,
            "User-Agent": "hyperhle-achievement",
        },
    });
    if (!user.ok) throw failed();
    const data = await user.json<Row>();
    if (!Number.isSafeInteger(data.id) || typeof data.login !== "string") throw failed();
    // The token isn't kept: nothing else is needed from GitHub.
    return { id: data.id as number, login: data.login };
}

/** The role that the configuration of the server gives to a GitHub account. */
function configuredRole(env: Env, github: number): string | null {
    if (String(github) === env.OWNER_GITHUB_ID?.trim()) return "owner";
    const admins = (env.ADMIN_GITHUB_IDS ?? "").split(/[\s,]+/);
    return admins.includes(String(github)) ? "administrator" : null;
}

/** HyperHLE asks this until the player has entered the code. */
route("POST", "/v1/auth/github/token", async (c) => {
    const body = await c.body({ device_code: text(1, 100) });
    await c.limit("github-token", c.address, 400, 900);
    const hash = await digest(body.device_code);
    const expired = new Refused(400, "expired_token", "The code has expired");
    const query = "SELECT * FROM github_codes WHERE hash = ? AND expires > ?";
    const row = await c.db.one(query, hash, now());
    if (!row) throw expired;
    const code = new TextDecoder().decode(await c.secret.decrypt(row.code));
    const github = await whoIs(c.env, code);
    if (!(await c.db.run("DELETE FROM github_codes WHERE hash = ?", hash))) throw expired;
    const owner = await c.db.value("SELECT id FROM users WHERE github_id = ?", github.id);
    if (row.user_id && owner && owner !== row.user_id) {
        throw new Refused(409, "github_taken", "Another account has this GitHub account");
    }
    let user = row.user_id ?? owner;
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
    await c.db.run(
        "UPDATE users SET github_id = ?, github_login = ? WHERE id = ?",
        github.id,
        github.login,
        user,
    );
    if (row.user_id) await c.securityEvent("github_linked", user, { github: github.id });
    await applyRole(c, user);
    // An account with a second factor needs it here, too: /v1/auth/mfa.
    return startSession(c, user, row.device_id, row.device_name, false);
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
