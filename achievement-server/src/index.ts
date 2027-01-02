/** The server of HyperHLE Achievement, a Cloudflare Worker. See docs/api.md
 * for what it answers, and docs/architecture.md for how it is made. */

import "./admin";
import "./auth";
import { applyRoles } from "./github";
import "./images";
import "./metadata";
import "./players";
import "./posts";
import "./social";
import "./sync";
import * as backup from "./backup";
import { Context, type Env } from "./context";
import { Database, now, used } from "./db";
import * as guard from "./guard";
import { Refused, notFound, route, routes } from "./http";
import { removeImages } from "./images";
import * as metadata from "./metadata";
import * as names from "./names";
import { record, setUp, refuseUnimportant, tellAdministrators, warn } from "./usage";

/** What anybody may know before signing in. */
route("GET", "/v1/server", async (c) => ({
    name: "HyperHLE Achievement",
    registration: await c.setting("registration", "open"),
    github: !!c.env.GITHUB_CLIENT_ID,
    maintenance: await c.setting("maintenance", false),
    rules: await c.setting("rules", ""),
}));

async function answer(c: Context): Promise<Response> {
    const { method } = c.request;
    const matching = routes.filter((entry) => entry.expression.test(c.url.pathname));
    const entry = matching.find((entry) => entry.method === method);
    if (!entry) {
        if (!matching.length) throw notFound("page");
        throw new Refused(405, "method", "This isn't possible here");
    }
    let parts: string[];
    try {
        parts = entry.expression.exec(c.url.pathname)!.slice(1).map(decodeURIComponent);
    } catch {
        throw notFound("page");
    }
    if (parts.some((part) => part.includes("\0"))) throw notFound("page");
    await refuseUnimportant(c);
    const result = await entry.handler(c, ...parts);
    if (result instanceof Response) return result;
    if (result === undefined) return new Response(null, { status: 204, headers: c.answerHeaders });
    return Response.json(result, { headers: c.answerHeaders });
}

async function failure(c: Context, error: unknown): Promise<Response> {
    if (error instanceof Refused) {
        const { error: code, message, more, status } = error;
        const headers = new Headers(c.answerHeaders);
        return Response.json({ error: code, message, ...more }, { status, headers });
    }
    const problem = error as Error;
    // https://developers.cloudflare.com/d1/observability/debug-d1/
    if (/exceeded.*(limit|quota)|daily.*limit/i.test(problem.message)) {
        return Response.json(
            {
                error: "quota",
                message: "The server has reached its limit for today. It continues at 0:00 UTC.",
            },
            { status: 503, headers: { "Retry-After": "3600" } },
        );
    }
    const id = crypto.randomUUID().slice(0, 8);
    // Without what was sent: it could be private.
    const request = `${id} ${c.request.method} ${c.url.pathname}`;
    const trace = (problem.stack ?? String(problem)).slice(0, 4000);
    console.error(request, trace);
    try {
        const query = "INSERT INTO errors (at, request, trace) VALUES (?, ?, ?)";
        await c.db.run(query, now(), request, trace);
    } catch {
        // The database is the problem.
    }
    return Response.json(
        { error: "internal", message: `Something went wrong here (${id})` },
        { status: 500 },
    );
}

/** For what no request asks for. */
const background = (env: Env) =>
    new Context(new Request("https://worker/"), env, { waitUntil: () => {} });

/** What isn't needed anymore. */
async function clean(env: Env): Promise<void> {
    const db = new Database(env.DB);
    const time = now();
    const day = 24 * 3600;
    await db.batch([
        db.query("DELETE FROM rate_limits WHERE expires < ?", time),
        db.query("DELETE FROM cache WHERE until < ?", time),
        db.query("DELETE FROM github_codes WHERE expires < ?", time),
        db.query("DELETE FROM recovery_codes WHERE expires < ?", time),
        db.query("DELETE FROM sessions WHERE refresh_expires < ?", time),
        db.query("DELETE FROM used_refresh_tokens WHERE used_at < ?", time - 30 * day),
        db.query("DELETE FROM notifications WHERE read AND at < ?", time - 180 * day),
        db.query("DELETE FROM security_events WHERE at < ?", time - 180 * day),
        db.query("DELETE FROM errors WHERE at < ?", time - 30 * day),
        db.query("DELETE FROM usage WHERE day < date('now', '-400 days')"),
    ]);
    const c = background(env);
    // Photos that were never used in a post.
    await removeImages(
        c,
        await db.all(
            `SELECT id, store FROM images i WHERE kind = 'photo' AND at < ?
             AND NOT EXISTS (SELECT 1 FROM posts WHERE image = i.id) LIMIT 50`,
            time - day,
        ),
    );
    const late = await db.value("SELECT max(finished_at) FROM backups WHERE error = ''");
    // Once a day, and not only once: it may have been overlooked.
    const over = time - late - guard.BACKUP_LATE;
    if (late && over > 0 && over % day < 3600) {
        const error = "There was none for more than 36 hours";
        await tellAdministrators(db, "backup_late", { last: late, error });
    }
}

export default {
    async fetch(request: Request, env: Env, execution: ExecutionContext): Promise<Response> {
        used.requests++;
        setUp(env);
        const c = new Context(request, env, execution);
        const response = await answer(c).catch((error) => failure(c, error));
        execution.waitUntil(record(env).catch((error) => console.error("usage", error)));
        const headers = new Headers(response.headers);
        if (!headers.has("Cache-Control")) headers.set("Cache-Control", "no-store");
        headers.set("X-Content-Type-Options", "nosniff");
        headers.set("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'");
        headers.set("Referrer-Policy", "no-referrer");
        return new Response(response.body, { status: response.status, headers });
    },

    /** Every ten minutes. Only one thing at a time: the free plan has 10 ms
     * of computing time for each. */
    async scheduled(controller: ScheduledController, env: Env): Promise<void> {
        setUp(env);
        const db = new Database(env.DB);
        await guard.heartbeat(db);
        await applyRoles(background(env));
        await names.apply(env);
        const turn = Math.floor(controller.scheduledTime / 600_000) % 6;
        if (turn === 0) return clean(env);
        if (turn === 1) {
            await guard.look(db);
            return warn(env);
        }
        if (turn === 2) {
            // Otherwise a workflow at GitHub asks for it: see /v1/refresh.
            if (!backup.isConfigured(env)) await metadata.update(env);
            return;
        }
        await backup.step(env);
    },
} satisfies ExportedHandler<Env>;
