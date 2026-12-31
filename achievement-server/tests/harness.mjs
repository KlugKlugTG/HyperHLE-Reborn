// A real server for the tests: the runtime of Cloudflare, on this computer.

import assert from "node:assert/strict";
import { createHash, createHmac, randomBytes, randomUUID } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { request } from "node:http";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { Miniflare, convertV4MiniflareOptions } from "miniflare";
import { unstable_splitSqlQuery as split } from "wrangler";

const root = new URL("../", import.meta.url);
export const GAME = "com.yourcompany.TestApp";
export const FIRST = "org.touchhle.testapp.first";
export const SECRET = "org.touchhle.testapp.secret";
export const gameFile = () =>
    JSON.parse(readFileSync(new URL(`../achievement-database/games/${GAME}.json`, root)));

export const DAY = 24 * 3600;
export const now = () => Math.floor(Date.now() / 1000);

/** `outside` answers what the server asks from other servers. */
export async function start({ vars = {}, outside, migrate = true } = {}) {
    const bundle = await build({
        entryPoints: [fileURLToPath(new URL("src/index.ts", root))],
        bundle: true,
        format: "esm",
        write: false,
        external: ["node:*", "cloudflare:*"],
        logLevel: "silent",
    });
    const mf = new Miniflare(convertV4MiniflareOptions({
        modules: true,
        script: bundle.outputFiles[0].text,
        compatibilityDate: "2026-09-01",
        compatibilityFlags: ["nodejs_compat"],
        d1Databases: ["DB", "IMAGES_DB"],
        bindings: {
            PUBLIC_URL: "https://example.test",
            SECRET_KEY: randomBytes(32).toString("base64"),
            ...vars,
        },
        outboundService: outside ?? (() => new Response("No", { status: 500 })),
    }));
    const db = await mf.getD1Database("DB");
    const images = await mf.getD1Database("IMAGES_DB");
    if (migrate) {
        await apply(db, "migrations");
        await apply(images, "image-migrations");
    }
    return new Server(mf, db, images);
}

async function apply(db, directory) {
    await db
        .prepare("CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY, name TEXT UNIQUE)")
        .run();
    for (const file of readdirSync(new URL(`${directory}/`, root)).sort()) {
        const text = readFileSync(new URL(`${directory}/${file}`, root), "utf8");
        await db.batch(split(text).map((query) => db.prepare(query)));
        await db.prepare("INSERT INTO d1_migrations (name) VALUES (?)").bind(file).run();
    }
}

export const hash = (text) => createHash("sha256").update(text).digest("hex");
/** What a device sends in place of the password. The tests don't need a slow
 * function for it. */
export const keyOf = (password, salt) => hash(`${salt}:${password}`);

export function totp(secret, step = Math.floor(Date.now() / 30000)) {
    const bits = [...secret]
        .map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0"))
        .join("");
    const key = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)));
    const counter = Buffer.alloc(8);
    counter.writeBigUInt64BE(BigInt(step));
    const mac = createHmac("sha1", key).update(counter).digest();
    const value = mac.readUInt32BE(mac[19] & 15) & 0x7fffffff;
    return String(value % 1000000).padStart(6, "0");
}

let people = 0;

class Server {
    constructor(mf, db, images) {
        Object.assign(this, { mf, db, images });
    }
    stop() {
        return this.mf.dispose();
    }
    async sql(query, ...values) {
        return (await this.db.prepare(query).bind(...values).all()).results;
    }

    /** Fails if the status isn't the expected one. */
    async raw(method, path, { body, headers = {}, status = 200, address } = {}) {
        const isJson = body !== undefined && !(body instanceof Uint8Array);
        const answer = await this.mf.dispatchFetch(`https://example.test${path}`, {
            method,
            redirect: "manual",
            headers: {
                // Everyone comes from somewhere else, if not said otherwise.
                "cf-connecting-ip": address ?? [...randomBytes(4)].join("."),
                ...(isJson ? { "content-type": "application/json" } : {}),
                ...headers,
            },
            body: isJson && typeof body !== "string" ? JSON.stringify(body) : body,
        });
        if (![status, status === 200 ? 204 : 0].includes(answer.status)) {
            assert.fail(`${method} ${path}: ${answer.status} ${await answer.text()}`);
        }
        return answer;
    }
    /** The server refuses what is too large without reading the rest, and the
     * runtime closes the connection then. The others must not use it any more,
     * so this has one of its own. `declared` is the size that it promises,
     * otherwise `size` bytes are sent without saying how many there will be. */
    async tooLarge(method, path, { declared, size = 0, headers = {} }) {
        const url = new URL(`/v1${path}`, await this.mf.ready);
        const { status, text } = await new Promise((resolve, reject) => {
            const length = declared === undefined ? {} : { "content-length": declared };
            const sent = request(url, { method, agent: false, headers: { ...headers, ...length } });
            sent.setTimeout(20_000, () => sent.destroy(new Error("no answer")));
            sent.on("error", reject);
            sent.on("response", async (answer) => {
                try {
                    let text = "";
                    for await (const part of answer) text += part;
                    resolve({ status: answer.statusCode, text });
                } catch (error) {
                    reject(error);
                } finally {
                    sent.destroy();
                }
            });
            // It never ends: the server has to answer before.
            if (size) sent.write(Buffer.alloc(size, 32));
            else sent.flushHeaders();
        });
        assert.equal(status, 413, text);
        assert.equal(JSON.parse(text).error, "too_large");
    }
    async call(method, path, body, options = {}) {
        const answer = await this.raw(method, `/v1${path}`, { body, ...options });
        return answer.status === 204 ? undefined : answer.json();
    }

    async open() {
        await this.sql(
            `INSERT INTO settings VALUES ('registration', '"open"')
             ON CONFLICT DO UPDATE SET value = excluded.value`,
        );
    }
    async person(name = `player${++people}`, password = "correct horse battery") {
        const salt = randomBytes(16).toString("hex");
        const device = { id: "d", name: "Test" };
        const answer = await this.call("POST", "/auth/register", {
            username: name,
            salt,
            key: keyOf(password, salt),
            device,
        });
        return new Person(this, answer, password, salt);
    }
    /** Someone with a role and the second factor. */
    async staff(role) {
        const person = await this.person();
        await person.secondFactor();
        await this.sql("UPDATE users SET role = ? WHERE id = ?", role, person.id);
        return person;
    }
    async cron(turn, time = Date.now()) {
        const slot = Math.floor(time / 3_600_000) * 3_600_000 + turn * 600_000;
        const worker = await this.mf.getWorker();
        const result = await worker.scheduled({ scheduledTime: new Date(slot) });
        assert.equal(result.outcome, "ok");
    }
}

export class Person {
    constructor(server, answer, password, salt) {
        Object.assign(this, { server, password, salt, answer, id: answer.user.id });
        this.name = answer.user.username;
        this.token = answer.access_token;
        this.refresh = answer.refresh_token;
    }
    request(method, path, body, options = {}) {
        const headers = { authorization: `Bearer ${this.token}`, ...options.headers };
        return this.server.call(method, path, body, { ...options, headers });
    }
    get = (path, options) => this.request("GET", path, undefined, options);
    delete = (path, options) => this.request("DELETE", path, undefined, options);
    post = (path, body = {}, options = {}) => this.request("POST", path, body, options);
    put = (path, body = {}, options = {}) => this.request("PUT", path, body, options);
    patch = (path, body = {}, options = {}) => this.request("PATCH", path, body, options);

    tooLarge(method, path, options) {
        const headers = { authorization: `Bearer ${this.token}`, ...options.headers };
        return this.server.tooLarge(method, path, { ...options, headers });
    }

    get key() {
        return keyOf(this.password, this.salt);
    }
    async secondFactor() {
        const { secret } = await this.post("/account/totp", { key: this.key });
        this.totp = secret;
        // The next code is still free then.
        const code = totp(secret, Math.floor(Date.now() / 30000) - 1);
        this.codes = (await this.post("/account/totp/enable", { code })).recovery_codes;
    }
    sync(events = [], cursor = 0, options) {
        return this.post("/sync", { cursor, events }, options);
    }
    async achievements(who = this.id, game = GAME) {
        const rows = await this.get(`/players/${who}/achievements?game=${game}`);
        return new Map(rows.map((row) => [row.id, row]));
    }
}

export function event(kind = "progress", more = {}) {
    return {
        uuid: randomUUID(),
        kind,
        game: GAME,
        version: "1.0",
        provider: kind === "session" ? "" : "game_center",
        subject: { progress: FIRST, score: "board" }[kind] ?? "",
        value: { progress: 100, score: 10, session: 60 }[kind] ?? null,
        at: now(),
        assisted: false,
        ...more,
    };
}

/** A picture with this size, as far as the server looks at it. */
export function webp(width = 8, height = 8, padding = 20, chunks = []) {
    const chunk = (name, data) => {
        const head = Buffer.alloc(8);
        head.write(name, "latin1");
        head.writeUInt32LE(data.length, 4);
        return Buffer.concat([head, data, Buffer.alloc(data.length % 2)]);
    };
    const data = Buffer.alloc(10 + padding, randomBytes(1)[0]);
    data.set([0, 0, 0, 0x9d, 0x01, 0x2a]);
    data.writeUInt16LE(width, 6);
    data.writeUInt16LE(height, 8);
    const body = Buffer.concat([
        Buffer.from("WEBP"),
        chunk("VP8 ", data),
        ...chunks.map((name) => chunk(name, Buffer.alloc(4))),
    ]);
    const head = Buffer.alloc(8);
    head.write("RIFF");
    head.writeUInt32LE(body.length, 4);
    return new Uint8Array(Buffer.concat([head, body]));
}
