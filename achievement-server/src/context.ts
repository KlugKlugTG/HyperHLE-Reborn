/** What every request needs: who asks, and what they may do. */

import { Secret, digest, fromBase64 } from "./crypto";
import { Database, type Row, now } from "./db";
import { Fraction, Refused, parseJson, shape } from "./http";

export interface Env {
    DB: D1Database;
    /** Photos, without R2. */
    IMAGES_DB?: D1Database;
    /** Photos, with R2. Needs a payment method at Cloudflare. */
    IMAGES?: R2Bucket;
    OWNER_GITHUB_ID?: string;
    ADMIN_GITHUB_IDS?: string;
    ADMIN_ACCOUNT_IDS?: string;
    GITHUB_CLIENT_ID?: string;
    BACKUP_REPOSITORY?: string;
    // Secrets: "wrangler secret put", never in a file.
    SECRET_KEY: string;
    BACKUP_KEY?: string;
    BACKUP_TOKEN?: string;
}

export const RANKS: Record<string, number> = {
    user: 1,
    contributor: 2,
    moderator: 3,
    administrator: 4,
    owner: 5,
};
/** Three missed signs of life. */
export const ONLINE = 200;
/** A sanction is over when it is lifted or its time has come. */
export const ACTIVE = "lifted_at IS NULL AND (until IS NULL OR until > unixepoch())";
const MAX_BODY = 600 * 1024;

export interface Player {
    row: Row;
    id: string;
    rank: number;
    session: string;
    mfa: boolean;
}

/** Requests that aren't written down yet: see "limit". */
const pending = new Map<string, number>();

export class Context {
    readonly db: Database;
    readonly url: URL;
    readonly answerHeaders = new Headers();
    private player?: Player;

    constructor(
        readonly request: Request,
        readonly env: Env,
        readonly execution: Pick<ExecutionContext, "waitUntil">,
    ) {
        this.db = new Database(env.DB);
        this.url = new URL(request.url);
    }

    get secret(): Secret {
        return new Secret(fromBase64(this.env.SECRET_KEY ?? ""));
    }

    /** Set by Cloudflare: clients can't. One customer usually has a whole /64
     * of IPv6. */
    get address(): string {
        const address = this.request.headers.get("cf-connecting-ip") ?? "unknown";
        return address.includes(":") ? address.split(":").slice(0, 4).join(":") + "::" : address;
    }

    async bytes(maximum: number): Promise<Uint8Array> {
        const tooLarge = new Refused(413, "too_large", "This is too large");
        if (Number(this.request.headers.get("content-length") ?? 0) > maximum) throw tooLarge;
        const reader = this.request.body?.getReader();
        const parts: Uint8Array[] = [];
        let size = 0;
        while (reader) {
            const { done, value } = await reader.read();
            if (done) break;
            size += value.length;
            if (size > maximum) throw tooLarge;
            parts.push(value);
        }
        return Buffer.concat(parts);
    }

    async json(): Promise<unknown> {
        const bytes = await this.bytes(MAX_BODY);
        try {
            return parseJson(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
        } catch {
            throw new Refused(400, "bad_request", "This isn't JSON");
        }
    }

    async body<S extends Parameters<typeof shape>[0]>(checks: S) {
        // Only scores need the difference to a fraction.
        const value = JSON.parse(
            JSON.stringify((await this.json()) ?? null, (_key, item) =>
                item instanceof Fraction ? item.value : typeof item === "bigint" ? Number(item) : item,
            ),
        );
        return shape(checks)(value, "body");
    }

    parameter(name: string, maximum = 100): string {
        const value = this.url.searchParams.get(name) ?? "";
        if (value.length > maximum || value.includes("\0")) {
            throw new Refused(400, "bad_request", `${name} is too long`);
        }
        return value;
    }
    whole(name: string, otherwise: number): number {
        const value = this.url.searchParams.get(name);
        return value !== null && /^\d{1,15}$/.test(value) ? Number(value) : otherwise;
    }

    /** Allows something only so often. */
    /** With "step", only each time after so many it is written down. That is
     * for frequent and harmless requests, and less exact. */
    async limit(
        name: string,
        who: string,
        count: number,
        seconds: number,
        step = 1,
    ): Promise<void> {
        const time = now();
        const key = `${name}:${who}`;
        const waiting = (pending.get(key) ?? 0) + 1;
        if (waiting < step) {
            if (pending.size > 10_000) pending.clear();
            pending.set(key, waiting);
            return;
        }
        pending.delete(key);
        const used = await this.db.value(
            `INSERT INTO rate_limits VALUES (?1, ?4, ?2)
             ON CONFLICT (key) DO UPDATE SET
                 count = CASE WHEN expires <= ?3 THEN ?4 ELSE count + ?4 END,
                 expires = CASE WHEN expires <= ?3 THEN excluded.expires ELSE expires END
             RETURNING count`,
            key,
            time + seconds,
            time,
            step,
        );
        // Once is enough for the log.
        if (used > count && used <= count + step) await this.securityEvent("rate_limit", null, { limit: name });
        if (used > count) {
            throw new Refused(429, "too_many_requests", "Too many attempts. Please try again later.");
        }
    }

    async securityEvent(kind: string, user: string | null, detail: Row = {}): Promise<void> {
        await this.db.run(
            "INSERT INTO security_events (at, kind, user_id, address, detail) VALUES (?, ?, ?, ?, ?)",
            now(),
            kind,
            user,
            this.address,
            detail,
        );
    }

    /** The one who sends this request. Suspended players may appeal and leave,
     * nothing else. */
    async me(allowSuspended = false): Promise<Player> {
        if (!this.player) {
            const [kind, token] = (this.request.headers.get("authorization") ?? "").split(" ");
            const row =
                kind?.toLowerCase() === "bearer" && token
                    ? await this.db.one(
                          `SELECT u.*, s.id AS session, s.mfa, s.last_used FROM sessions s
                           JOIN users u ON u.id = s.user_id
                           WHERE s.access_hash = ? AND s.access_expires > ?`,
                          await digest(token),
                          now(),
                      )
                    : null;
            if (!row) throw new Refused(401, "signed_out", "Please sign in");
            const { session, mfa, last_used } = row;
            // Writing at every request would be a waste.
            if (now() - last_used > 3600) {
                await this.db.run("UPDATE sessions SET last_used = ? WHERE id = ?", now(), session);
            }
            this.player = { row, id: row.id, rank: RANKS[row.role]!, session, mfa: !!mfa };
        }
        if (!allowSuspended) await this.refuseIf(this.player.id, "ban", "suspension");
        return this.player;
    }

    /** Only for players with this role or a higher one, who proved the second
     * factor in this session. */
    async require(role: string): Promise<Player> {
        const me = await this.me();
        if (me.rank < RANKS[role]!) {
            throw new Refused(403, "forbidden", "You are not allowed to do this");
        }
        if (!me.row.totp_enabled) {
            throw new Refused(403, "mfa_setup", "Set up two-factor authentication first");
        }
        if (!me.mfa) throw new Refused(403, "mfa_required", "Enter a code first");
        return me;
    }

    async refuseIf(user: string, ...kinds: string[]): Promise<void> {
        const row = await this.db.one(
            `SELECT * FROM sanctions WHERE user_id = ? AND ${ACTIVE}
             AND kind IN (SELECT value FROM json_each(?)) LIMIT 1`,
            user,
            kinds,
        );
        if (!row) return;
        const suspended = row.kind === "ban" || row.kind === "suspension";
        throw new Refused(
            403,
            suspended ? "suspended" : "restricted",
            suspended
                ? `This account is suspended: ${row.reason}`
                : `You can't do this at the moment: ${row.reason}`,
            { sanction: row.id, until: row.until },
        );
    }

    async setting(key: string, otherwise: any): Promise<any> {
        const value = await this.db.value("SELECT value FROM settings WHERE key = ?", key);
        return value === null ? otherwise : JSON.parse(value);
    }
}
