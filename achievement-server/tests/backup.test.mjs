import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { unstable_splitSqlQuery as split } from "wrangler";
import { GAME, Person, event, gameFile, now, start, webp } from "./harness.mjs";

const TOKEN = "ghs_the.token_of-a-workflow";

/** GitHub, as far as the server uses it. */
class GitHub {
    blobs = new Map();
    trees = new Map();
    commits = new Map();
    /** The branch of the backups. The first one makes it. */
    head = null;
    private = true;
    fail = false;
    files = [];
    asked = [];

    answer = async (request) => {
        const url = new URL(request.url);
        const path = `${request.method} ${url.pathname}`;
        this.asked.push(path);
        if (this.fail) return new Response("Down", { status: 502 });
        if (path === "GET /repos/KlugKlugTG/HyperHLE-Reborn/contents/achievement-database/games") {
            return Response.json(this.files.map(({ name, sha }) => ({ name, sha })));
        }
        if (url.hostname === "raw.githubusercontent.com") {
            const file = this.files.find((file) => url.pathname.endsWith(`/${file.name}`));
            return new Response(file.text);
        }
        if (request.headers.get("authorization") !== `Bearer ${TOKEN}`) {
            return new Response("Who?", { status: 404 });
        }
        const body = request.method === "GET" ? null : await request.json();
        const name = path.replace("/repos/someone/backup", "");
        const id = (value) => createHash("sha1").update(JSON.stringify(value)).digest("hex");
        switch (name) {
            case "GET ":
                return Response.json({ private: this.private, default_branch: "main" });
            case "POST /git/blobs": {
                const data = Buffer.from(body.content, "base64");
                const sha = createHash("sha1").update(`blob ${data.length}\0`).update(data).digest("hex");
                this.blobs.set(sha, data);
                return Response.json({ sha }, { status: 201 });
            }
            case "POST /git/trees":
                for (const file of body.tree) assert.ok(file.content || this.blobs.has(file.sha));
                this.trees.set(id(body), body.tree);
                return Response.json({ sha: id(body) }, { status: 201 });
            case "GET /git/ref/heads/backup":
                if (!this.head) return new Response("None", { status: 404 });
                return Response.json({ object: { sha: this.head } });
            case "POST /git/commits":
                assert.deepEqual(body.parents, this.head ? [this.head] : []);
                this.commits.set(id(body), body);
                return Response.json({ sha: id(body) }, { status: 201 });
            case "POST /git/refs":
                assert.deepEqual([this.head, body.ref], [null, "refs/heads/backup"]);
                this.head = body.sha;
                return Response.json({}, { status: 201 });
            case "PATCH /git/refs/heads/backup":
                this.head = body.sha;
                return Response.json({});
        }
        return new Response("Not found", { status: 404 });
    };

    /** What "git clone" would do. */
    checkOut(directory) {
        for (const file of this.trees.get(this.commits.get(this.head).tree)) {
            const path = join(directory, file.path);
            mkdirSync(dirname(path), { recursive: true });
            writeFileSync(path, file.content ?? this.blobs.get(file.sha));
        }
    }
}

const github = new GitHub();
const key = randomBytes(32).toString("base64");
const secret = randomBytes(32).toString("base64");
let server, directory;
before(async () => {
    directory = mkdtempSync(join(tmpdir(), "hyperhle-backup-"));
    server = await start({
        outside: github.answer,
        vars: {
            SECRET_KEY: secret,
            BACKUP_REPOSITORY: "someone/backup",
            BACKUP_TOKEN: TOKEN,
            BACKUP_KEY: key,
        },
    });
    await server.open();
});
after(async () => {
    await server.stop();
    rmSync(directory, { recursive: true });
});

async function runBackup() {
    for (let n = 0; n < 60; n++) {
        await server.cron(3);
        const [backup] = await server.sql("SELECT * FROM backups ORDER BY id DESC LIMIT 1");
        if (backup.finished_at) return backup;
    }
    assert.fail("The backup doesn't end");
}
const restore = (from, to, backupKey = key) =>
    execFileSync(process.execPath, [fileURLToPath(new URL("../scripts/restore.mjs", import.meta.url)), from, to], {
        env: { ...process.env, BACKUP_KEY: backupKey, NODE_NO_WARNINGS: "1" },
        encoding: "utf8",
        stdio: "pipe",
    });

test("a backup, and a new server from it", async () => {
    const [alice, bob] = [await server.person("Alice"), await server.person("Bob")];
    await alice.put(`/following/${bob.id}`);
    const headers = { "content-type": "image/webp" };
    const pictures = [];
    for (let n = 0; n < 6; n++) {
        const picture = webp(100 + n, 50, 60_000 + n);
        const { id: image } = await alice.post("/images", picture, { headers });
        await alice.post("/posts", { title: `It's "photo" ${n}`, text: "a;\nПривет 👋 '); --", image });
        pictures.push([image, picture]);
    }
    // More than one page of a table, exact numbers and long texts.
    for (let page = 0; page < 6; page++) {
        await bob.sync(Array.from({ length: 200 }, (_, n) => event("score", { value: n + 0.1 * page })));
    }
    const large = JSON.stringify({ cursor: 0, events: [event("score", { value: 7 })] });
    await bob.post("/sync", large.replace('"value":7', '"value":9007199254740993'));
    await server.sql("UPDATE users SET role = 'administrator' WHERE id = ?", alice.id);
    await alice.secondFactor();
    const long = { ...gameFile(), game: "org.example.long" };
    const [achievement] = long.services.game_center.achievements;
    achievement.localized = Object.fromEntries(
        [..."abcdefghijklmnopqrstuvwxyz"].flatMap((a) =>
            [..."abcdefgh"].map((b) => [a + b, { title: "ß", locked_text: "'é👋".repeat(100) }]),
        ),
    );
    await alice.put("/admin/metadata", { data: long });

    const backup = await runBackup();
    assert.equal(backup.error, "");
    assert.equal(github.head, backup.result);
    // Nobody can read it there.
    for (const data of github.blobs.values()) {
        assert.equal(data.subarray(0, 4).toString(), "HLE1");
        assert.ok(!data.includes("Alice") && !data.includes("RIFF") && !data.includes("INSERT"));
    }
    const copy = join(directory, "copy");
    github.checkOut(copy);
    const output = restore(copy, join(directory, "restored"));
    assert.match(output, /users: 2\n.*events: 1201\n.*posts: \d+\n.*comments: 0\n.*photos: 6/);
    assert.throws(() => restore(copy, join(directory, "restored")), /exists already/);
    const wrong = randomBytes(32).toString("base64");
    assert.throws(() => restore(copy, join(directory, "wrong"), wrong), /key is wrong/);
    for (const [id, data] of pictures) {
        const file = readFileSync(join(directory, "restored", "images", `${id}.webp`));
        assert.deepEqual(new Uint8Array(file), data);
    }
    const plain = new DatabaseSync(join(directory, "restored", "database.sqlite"));
    assert.equal(plain.prepare("SELECT count(*) AS n FROM users").get().n, 2);

    // Everything works on another server with the same SECRET_KEY.
    const second = await start({ vars: { SECRET_KEY: secret } });
    try {
        for (const [db, name] of [
            [second.db, "database.sql"],
            [second.images, "images.sql"],
        ]) {
            const text = readFileSync(join(directory, "restored", name), "utf8");
            const queries = split(text);
            for (const query of queries) assert.ok(Buffer.byteLength(query) < 100_000);
            for (let at = 0; at < queries.length; at += 200) {
                const part = queries.slice(at, at + 200);
                await db.batch(["PRAGMA defer_foreign_keys = true", ...part].map((q) => db.prepare(q)));
            }
        }
        const body = { username: "bob", key: bob.key, device: { id: "n", name: "New" } };
        const again = new Person(second, await second.call("POST", "/auth/login", body));
        const activity = await again.get("/posts");
        assert.ok(activity.some((post) => post.text === "a;\nПривет 👋 '); --"));
        const [[id, data]] = pictures;
        const answer = await second.raw("GET", `/v1/images/${id}`, {
            headers: { authorization: `Bearer ${again.token}` },
        });
        assert.deepEqual(new Uint8Array(await answer.arrayBuffer()), data);
        assert.deepEqual(
            await second.call("GET", "/metadata/org.example.long"),
            await server.call("GET", "/metadata/org.example.long"),
        );
        const board = `/games/${GAME}/leaderboards/game_center/board`;
        assert.equal((await again.get(board)).mine.value, "9007199254740993");
        const query = "SELECT * FROM events ORDER BY seq";
        assert.deepEqual(await second.sql(query), await server.sql(query));
    } finally {
        await second.stop();
    }
});

test("the next day, only changes are sent", async () => {
    // Not before a day is over.
    await server.cron(3);
    assert.equal((await server.sql("SELECT count(*) AS n FROM backups"))[0].n, 1);
    await server.sql("UPDATE backups SET started_at = started_at - 100000");
    github.asked.length = 0;
    const [{ id }] = await server.sql("SELECT id FROM images LIMIT 1");
    await server.sql("UPDATE posts SET image = NULL WHERE image = ?", id);
    await server.sql("DELETE FROM images WHERE id = ?", id);
    await runBackup();
    const blobs = github.asked.filter((path) => path.endsWith("/git/blobs")).length;
    assert.ok(blobs >= 2 && blobs <= 4, String(blobs));
    const names = github.trees.get(github.commits.get(github.head).tree).map((file) => file.path);
    // What was deleted isn't in the new one.
    assert.ok(!names.some((name) => name.includes(id)));
    assert.equal(names.filter((name) => name.startsWith("images/")).length, 5);
});

test("problems with the backup are reported", async () => {
    await server.sql("UPDATE users SET role = 'owner' WHERE username = 'Alice'");
    const [{ id: alice }] = await server.sql("SELECT id FROM users WHERE username = 'Alice'");
    const later = () => server.sql("UPDATE backups SET started_at = started_at - 100000");
    await later();
    const head = github.head;
    github.private = false;
    const refused = await runBackup();
    assert.match(refused.error, /isn't private/);
    assert.equal(github.head, head);
    const kinds = await server.sql("SELECT kind FROM notifications WHERE user_id = ?", alice);
    assert.ok(kinds.some((row) => row.kind === "backup_failed"));
    // A short failure in the middle does no harm.
    github.private = true;
    await later();
    await server.cron(3);
    github.fail = true;
    await server.cron(3);
    github.fail = false;
    const backup = await runBackup();
    assert.deepEqual([backup.error, github.head], ["", backup.result]);
});

test("a workflow in the private repository asks for the backup", async () => {
    const before = await server.sql("SELECT max(id) AS id FROM backups");
    await server.sql("UPDATE backups SET started_at = started_at - 100000");
    const ask = (token, status = 200) =>
        server.call("POST", "/backup", undefined, {
            headers: token ? { authorization: `Bearer ${token}` } : {},
            status,
        });
    // Without a token that GitHub accepts for this repository, nothing begins.
    await ask(null, 403);
    await ask("ghs_somebody.else_entirely", 403);
    github.private = false;
    await ask(TOKEN, 403);
    github.private = true;
    assert.deepEqual(await server.sql("SELECT max(id) AS id FROM backups"), before);
    const head = github.head;
    let answer;
    for (let n = 0; n < 60 && !answer?.done; n++) answer = await ask(TOKEN);
    assert.deepEqual(answer, { done: true, error: "", commit: github.head });
    assert.notEqual(github.head, head);
    assert.deepEqual(github.commits.get(github.head).parents, [head]);
    // Once a day is enough.
    assert.equal((await ask(TOKEN)).commit, github.head);
});

test("the achievement database follows its repository", async () => {
    const file = (name, sha, data) => ({ name, sha, text: JSON.stringify(data) });
    const game = (id, name) => ({ ...gameFile(), game: id, name });
    github.files = [
        file("org.example.a.json", "a1", game("org.example.a", "First")),
        file("org.example.bad.json", "b1", { schema: 9 }),
        file("README.md", "r1", {}),
    ];
    const refresh = (token, status = 200) =>
        server.call("POST", "/refresh", undefined, {
            headers: { Authorization: `Bearer ${token}` },
            status,
        });
    // The server leaves it to the workflow, and believes only that.
    await server.cron(2);
    await server.call("GET", "/metadata/org.example.a", undefined, { status: 404 });
    await refresh("somebody-else-with-a-token", 403);
    assert.deepEqual(await refresh(TOKEN), { left: 0 });
    assert.equal((await server.call("GET", "/metadata/org.example.a")).name, "First");
    github.files[0] = file("org.example.a.json", "a2", game("org.example.a", "Second"));
    github.asked.length = 0;
    await refresh(TOKEN);
    assert.equal((await server.call("GET", "/metadata/org.example.a")).name, "Second");
    // Neither the same nor the broken one is loaded again.
    assert.equal(github.asked.length, 3);
    const [error] = await server.sql("SELECT * FROM errors");
    assert.match(error.request, /org\.example\.bad\.json/);
});

test("what isn't needed goes away", async () => {
    const [{ id: alice }] = await server.sql("SELECT id FROM users WHERE username = 'Alice'");
    await server.sql(
        "INSERT INTO images VALUES ('unused', ?, 'photo', 1, 1, 1, 'd1', ?)",
        alice,
        now() - 100_000,
    );
    await server.sql("INSERT INTO rate_limits VALUES ('x', 1, 5)");
    await server.cron(0);
    assert.deepEqual(await server.sql("SELECT * FROM images WHERE id = 'unused'"), []);
    assert.deepEqual(await server.sql("SELECT * FROM rate_limits WHERE key = 'x'"), []);
    assert.equal((await server.sql("SELECT count(*) AS n FROM images"))[0].n, 5);
});

test("a missing backup is noticed", async () => {
    const warnings = async () =>
        (await server.sql("SELECT count(*) AS n FROM notifications WHERE kind = 'backup_late'"))[0].n;
    const last = (hours) =>
        server.sql("UPDATE backups SET finished_at = ? - ? * 3600 WHERE error = ''", now(), hours);
    await last(35);
    await server.cron(0);
    assert.equal(await warnings(), 0);
    for (const hours of [36.5, 48, 60.5]) {
        await last(hours);
        await server.cron(0);
    }
    const [{ n }] = await server.sql(
        "SELECT count(*) AS n FROM users WHERE role IN ('administrator', 'owner')",
    );
    assert.ok(n > 0);
    assert.equal(await warnings(), 2 * n);
});
