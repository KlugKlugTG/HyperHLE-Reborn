import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { after, before, test } from "node:test";
import { DAY, GAME, event, gameFile, now, start, webp } from "./harness.mjs";

let server, owner;
before(async () => {
    server = await start();
    await server.open();
    owner = await server.staff("owner");
});
after(() => server.stop());
const reason = "For a test";
const RANKS = { moderator: 3, administrator: 4, owner: 5 };

test("every path needs a role", async () => {
    // From the sources, so that new ones are in it, too.
    const directory = new URL("../src/", import.meta.url);
    const source = readdirSync(directory)
        .map((name) => readFileSync(new URL(name, directory), "utf8"))
        .join("\n");
    const paths = [...source.matchAll(/route\("(\w+)", "(\/v1\/admin\/[^"]+)"/g)];
    assert.ok(paths.length > 35, String(paths.length));
    const alice = await server.person();
    const contributor = await server.staff("contributor");
    for (const [, method, path] of paths) {
        const real = path.replace("/v1", "").replaceAll(":", "1");
        const body = method === "GET" ? undefined : {};
        await alice.request(method, real, body, { status: 403 });
        await contributor.request(method, real, body, { status: 403 });
        await server.call(method, real, body, { status: 401 });
    }
});

test("nobody acts on their equals", async () => {
    const actors = {
        moderator: await server.staff("moderator"),
        administrator: await server.staff("administrator"),
        owner,
    };
    const others = {
        moderator: await server.staff("moderator"),
        administrator: await server.staff("administrator"),
        owner,
    };
    for (const [role, actor] of Object.entries(actors)) {
        for (const [other, target] of Object.entries(others)) {
            const status = RANKS[role] > RANKS[other] ? 200 : 403;
            const body = { kind: "warning", reason };
            await actor.post(`/admin/users/${target.id}/sanctions`, body, { status });
        }
    }
    const admin = actors.administrator;
    const confirm = owner.name;
    for (const [path, body] of [
        ["role", { role: "user", confirm, reason }],
        ["delete", { confirm, reason }],
        ["sign-out", { reason }],
        ["recovery-code", { reason }],
        ["reset-mfa", { confirm, reason }],
        ["clean", { what: "username", reason }],
    ]) {
        await admin.post(`/admin/users/${owner.id}/${path}`, body, { status: 403 });
    }
    const leave = { username: owner.name, key: owner.key, code: owner.codes[0] };
    await owner.post("/account/delete", leave, { status: 403 });
});

test("the database protects the owner and the log", async () => {
    for (const query of [
        "DELETE FROM users WHERE id = ?",
        "UPDATE users SET role = 'user' WHERE id = ?",
        "UPDATE users SET role = 'owner' WHERE id <> ?",
    ]) {
        await assert.rejects(server.sql(query, owner.id), /can't be|UNIQUE/, query);
    }
    await assert.rejects(server.sql("DELETE FROM audit_log"), /only grow/);
    await assert.rejects(server.sql("UPDATE audit_log SET reason = ''"), /only grow/);
});

test("roles", async () => {
    const admin = await server.staff("administrator");
    const alice = await server.person();
    const set = (actor, role, status, confirm = alice.name) =>
        actor.post(`/admin/users/${alice.id}/role`, { role, confirm, reason }, { status });
    await set(admin, "moderator", 403);
    await set(admin, "contributor");
    // Power needs a second factor first, and only the configuration of the
    // server makes owners.
    await set(owner, "administrator", 400);
    await set(owner, "owner", 400);
    await alice.secondFactor();
    await set(owner, "administrator", 400, "someone");
    await set(owner, "administrator");
    await alice.get("/admin/security");
    const off = { key: alice.key, code: alice.codes[0] };
    await alice.post("/account/totp/disable", off, { status: 403 });
    await set(admin, "user", 403);
    await set(owner, "user");
    await alice.get("/admin/security", { status: 403 });
    const [entry] = await owner.get("/admin/audit");
    assert.deepEqual([entry.action, entry.target_name], ["role", alice.name]);
    assert.deepEqual(JSON.parse(entry.detail), { old: "administrator", role: "user" });
    // The others see only what they did themselves.
    const actors = new Set((await admin.get("/admin/audit")).map((row) => row.actor_name));
    assert.deepEqual([...actors], [admin.name]);
});

test("sanctions and appeals", async () => {
    const moderator = await server.staff("moderator");
    const other = await server.staff("moderator");
    const alice = await server.person();
    const punish = (body, status) =>
        moderator.post(`/admin/users/${alice.id}/sanctions`, { reason, ...body }, { status });
    await punish({ kind: "mute", reason: "" }, 400);
    await punish({ kind: "mute", hours: 2 });
    const refused = await alice.post("/posts", { title: "Hi" }, { status: 403 });
    assert.equal(refused.error, "restricted");
    const headers = { "content-type": "image/webp" };
    await alice.post("/images", webp(), { headers, status: 403 });
    await alice.sync([event()]);
    await punish({ kind: "ban" }, 403);
    await punish({ kind: "suspension" }, 400);
    const { id: sanction } = await punish({ kind: "suspension", hours: 24 });
    await alice.sync([event()], 0, { status: 403 });
    // They can still find out why, appeal, and take their data along.
    assert.equal((await alice.get("/account")).sanctions[0].reason, reason);
    await alice.get("/account/export");
    await alice.post(`/account/sanctions/${sanction}/appeal`, { text: "It wasn't me" });
    const appeals = await moderator.get("/admin/appeals");
    const { id } = appeals.find((row) => row.user_id === alice.id);
    const body = { granted: true, reason };
    await moderator.post(`/admin/appeals/${id}`, body, { status: 403 });
    await other.post(`/admin/appeals/${id}`, body);
    await alice.get("/following");
    // The other one is still there.
    await alice.post("/posts", { title: "Hi" }, { status: 403 });
});

test("bans", async () => {
    const admin = await server.staff("administrator");
    const [alice, bob] = [await server.person(), await server.person()];
    await alice.sync([event("score", { subject: "ban-board", value: 5 })]);
    const total = async () =>
        (await bob.get(`/games/${GAME}/leaderboards/game_center/ban-board`)).total;
    assert.equal(await total(), 1);
    const { id } = await admin.post(`/admin/users/${alice.id}/sanctions`, { kind: "ban", reason });
    await alice.get("/following", { status: 403 });
    assert.equal(await total(), 0);
    await admin.post(`/admin/sanctions/${id}/lift`, { reason });
    await alice.get("/following");
    assert.equal(await total(), 1);
});

test("reports", async () => {
    const moderator = await server.staff("moderator");
    const [alice, bob] = [await server.person(), await server.person()];
    const headers = { "content-type": "image/webp" };
    const { id: image } = await alice.post("/images", webp(), { headers });
    const { id: post } = await alice.post("/posts", { title: "Something bad", image });
    const body = { kind: "post", target: String(post), reason: "harassment" };
    const { id } = await bob.post("/reports", body);
    const row = (await moderator.get("/admin/reports")).find((row) => row.id === id);
    assert.equal(row.owner_name, alice.name);
    assert.match(row.snapshot.title, /Something bad/);
    assert.equal((await moderator.get(`/admin/users/${alice.id}`)).reports[0].id, id);
    const content = `/admin/content/post/${post}`;
    await moderator.post(content, { removed: true, reason });
    await bob.get(`/posts/${post}`, { status: 404 });
    const see = (person, status) =>
        server.raw("GET", `/v1/images/${image}`, {
            headers: { authorization: `Bearer ${person.token}` },
            status,
        });
    await see(bob, 404);
    await see(moderator);
    await moderator.post(content, { removed: false, reason });
    await bob.get(`/posts/${post}`);
    await moderator.post(`/admin/reports/${id}`, { status: "resolved", reason });
    await moderator.post(`/admin/reports/${id}`, { status: "resolved", reason }, { status: 404 });
    assert.equal((await bob.get("/notifications")).notifications[0].kind, "report");
    await moderator.post("/admin/content/constructor/1", { removed: true, reason }, { status: 404 });
});

test("cleaning and deleting", async () => {
    const admin = await server.staff("administrator");
    const alice = await server.person();
    await alice.patch("/account", { bio: "bad" });
    for (const what of ["bio", "avatar", "username"]) {
        await admin.post(`/admin/users/${alice.id}/clean`, { what, reason });
    }
    const account = await alice.get("/account");
    assert.equal(account.bio, "");
    assert.match(account.username, /^player-/);
    const old = (await admin.get("/admin/audit")).map((row) => JSON.parse(row.detail).old);
    assert.ok(old.includes(alice.name));
    const remove = (confirm, status) =>
        admin.post(`/admin/users/${alice.id}/delete`, { confirm, reason }, { status });
    await remove(alice.name, 400);
    await remove(account.username);
    await alice.get("/account", { status: 401 });
});

test("judging", async () => {
    const moderator = await server.staff("moderator");
    const alice = await server.person();
    const many = Array.from({ length: 31 }, (_, n) => event("progress", { subject: `n${n}` }));
    await alice.sync(many);
    const list = async () =>
        (await moderator.get("/admin/suspicious")).filter((row) => row.user_id === alice.id);
    const odd = await list();
    assert.deepEqual([odd.length, odd[0].suspicion], [6, "burst"]);
    const unlocked = async () => (await alice.get(`/players/${alice.id}`)).achievements.unlocked;
    const judge = async ({ user_id, game, provider, subject, score }, verdict) => {
        const body = { user_id, game, provider, subject, score, verdict, reason };
        await moderator.post("/admin/judge", body);
        return unlocked();
    };
    assert.equal(await judge(odd[0], "accept"), 26);
    assert.equal(await judge(odd[0], "remove"), 25);
    // Neither a new report nor a reset brings it back.
    const again = event("progress", { subject: odd[0].subject });
    await alice.sync([again]);
    assert.equal(await unlocked(), 25);
    await server.sql("UPDATE events SET at = at - 100 WHERE user_id = ?", alice.id);
    await alice.sync([event("reset", { at: again.at - 50 }), event("progress", { subject: odd[0].subject })]);
    assert.equal(await unlocked(), 0);
    assert.equal(await judge(odd[0], "restore"), 1);
    // A score is only judged as one of its own player and board.
    await alice.sync([event("score", { subject: "judged", value: 1 })]);
    const [{ id }] = await server.sql("SELECT id FROM scores WHERE leaderboard = 'judged'");
    const entry = { user_id: alice.id, game: GAME, provider: "game_center", subject: "judged", score: id };
    await judge(entry, "remove");
    const wrong = { ...entry, subject: "other", verdict: "remove", reason };
    await moderator.post("/admin/judge", wrong, { status: 404 });
});

test("contributions", async () => {
    const contributor = await server.staff("contributor");
    const admin = await server.staff("administrator");
    const data = { ...gameFile(), game: "org.example.contributed", name: "Contributed" };
    await contributor.post("/contributions", { data: { schema: 1 } }, { status: 400 });
    await (await server.person()).post("/contributions", { data }, { status: 403 });
    const { id } = await contributor.post("/contributions", { data, comment: "From the game" });
    await contributor.get(`/metadata/${data.game}`, { status: 404 });
    assert.deepEqual((await admin.get("/admin/contributions")).at(-1).data, data);
    await admin.post(`/admin/contributions/${id}`, { accept: true, reason });
    assert.equal((await contributor.get(`/metadata/${data.game}`)).name, "Contributed");
    assert.equal((await contributor.get("/contributions"))[0].status, "accepted");
    await admin.patch(`/admin/games/${data.game}`, { hidden: true, reason });
    await contributor.get(`/games/${data.game}`, { status: 404 });
});

test("the platform", async () => {
    const admin = await server.staff("administrator");
    const alice = await server.person();
    const { id } = await admin.post("/admin/announcements", { title: "News", text: "Hello" });
    assert.equal((await alice.get("/announcements"))[0].title, "News");
    await admin.delete(`/admin/announcements/${id}`);
    assert.deepEqual(await alice.get("/announcements"), []);
    const set = (actor, key, value, status) =>
        actor.put(`/admin/settings/${key}`, { value, reason }, { status });
    await set(admin, "registration", "closed", 403);
    await set(admin, "maintenance", "yes", 400);
    await set(admin, "unknown", true, 404);
    await set(admin, "toString", true, 404);
    await set(owner, "registration", "closed");
    await assert.rejects(server.person(), /closed/);
    await set(admin, "maintenance", true);
    await alice.sync([event()], 0, { status: 503 });
    const { maintenance, registration } = await server.call("GET", "/server");
    assert.deepEqual([maintenance, registration], [true, "closed"]);
    assert.equal((await admin.get("/admin/settings")).registration, "closed");
    await set(admin, "maintenance", false);
    await set(owner, "registration", "open");
    await admin.put("/admin/badges/beta", { title: "Beta tester" });
    await admin.put(`/admin/users/${alice.id}/badges/beta`);
    assert.equal((await alice.get(`/players/${alice.id}`)).badges[0].title, "Beta tester");
    const overview = await admin.get("/admin/overview");
    assert.ok(overview.statistics.players > 0);
    assert.ok(overview.usage.shares.requests > 0 && overview.usage.shares.database > 0);
    assert.equal(overview.backups.configured, false);
    await admin.post("/admin/backup", {}, { status: 503 });
    for (const path of ["users?q=player", "errors", "security", "badges", `users/${alice.id}`]) {
        await admin.get(`/admin/${path}`);
    }
});

test("what doesn't exist, and errors", async () => {
    await server.call("GET", "/nothing", undefined, { status: 404 });
    await server.call("DELETE", "/server", undefined, { status: 405 });
    await server.call("GET", "/players/%ff", undefined, { status: 404 });
    await server.call("GET", "/players/a%00b", undefined, { status: 404 });
    const alice = await server.person();
    const headers = { "content-type": "application/json" };
    await alice.tooLarge("POST", "/posts", { declared: 700_000, headers });
    await alice.tooLarge("POST", "/posts", { size: 700_000, headers });
    const answer = await server.raw("GET", "/v1/server");
    assert.equal(answer.headers.get("cache-control"), "no-store");
    assert.equal(answer.headers.get("x-content-type-options"), "nosniff");
    await server.sql("ALTER TABLE announcements RENAME TO gone");
    const failure = await alice.get("/announcements", { status: 500 });
    await server.sql("ALTER TABLE gone RENAME TO announcements");
    // Members see a number, administrators find the rest with it.
    assert.match(failure.message, /^Something went wrong here \([0-9a-f]{8}\)$/);
    const [entry] = await owner.get("/admin/errors");
    assert.match(entry.trace, /announcements/);
    assert.ok(failure.message.includes(entry.request.split(" ")[0]));
});

test("a guard tells the administrators about an attack", async () => {
    const warnings = async () =>
        (await owner.get("/notifications")).notifications
            .map((row) => row.kind)
            .filter((kind) => /in an hour|have changed/.test(kind));
    await server.cron(1);
    assert.deepEqual(await warnings(), []);
    const attempts = (count, at) =>
        server.sql(
            `WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?)
             INSERT INTO security_events (at, kind) SELECT ?, 'failed_login' FROM n`,
            count,
            at,
        );
    // Some mistakes, and many from yesterday, are usual.
    await attempts(10, now());
    await attempts(500, now() - DAY);
    await server.cron(1);
    assert.deepEqual(await warnings(), []);
    await attempts(70, now());
    await server.cron(1);
    await server.cron(1);
    const [warning, ...others] = await warnings();
    assert.match(warning, /^Many failed sign-ins: \d+ in an hour$/);
    assert.deepEqual(others, []);
    // Somebody got more rights without the knowledge of the others.
    await server.staff("administrator");
    await server.cron(1);
    assert.equal((await warnings()).filter((kind) => /have changed/.test(kind)).length, 1);
});

test("scores that are too high for the play time are held back", async () => {
    const board = { subject: "fast" };
    const play = async (value, seconds, more = {}) => {
        const person = await server.person();
        await person.sync([
            event("session", { value: seconds, at: now() - seconds - 5 }),
            event("score", { ...board, value, ...more }),
        ]);
        return person;
    };
    const held = async () =>
        (await server.sql(
            "SELECT user_id, CAST(value AS TEXT) AS value, suspicion FROM scores WHERE leaderboard = 'fast' AND suspicion <> '' ORDER BY id",
        )).map((row) => [row.user_id, row.value, row.suspicion]);
    // The first one: there is nobody to compare it with yet.
    const first = await play(1_000_000, 300);
    await play(1_800, 2_000);
    await play(33_000, 1_200);
    assert.deepEqual(await held(), []);
    // Good players, and short visits, are no problem.
    await play(200_000, 2_200);
    await play(8_000, 30);
    await server.cron(1);
    assert.deepEqual(await held(), [[first.id, "1000000", "too_fast"]]);
    const warnings = (await owner.get("/notifications")).notifications.map((row) => row.kind);
    assert.ok(warnings.some((kind) => /^Odd results wait .*: \d+$/.test(kind)));
    // Now it is seen at once, and not on the leaderboard.
    const second = await play(1_655_255, 800);
    assert.deepEqual((await held()).at(-1), [second.id, "1655255", "too_fast"]);
    const ranking = await owner.get(`/games/${GAME}/leaderboards/game_center/fast`);
    assert.equal(ranking.scores[0].value, "200000");
    // The same in many hours is possible.
    await play(1_500_000, 50_000);
    assert.equal((await held()).length, 2);
    // What a moderator accepts stays, also at the next look.
    const [entry] = (await owner.get("/admin/suspicious")).filter((row) => row.user_id === second.id);
    const { user_id, game, provider, subject, score } = entry;
    const reason = "It was a tournament";
    await owner.post("/admin/judge", { user_id, game, provider, subject, score, verdict: "accept", reason });
    await server.cron(1);
    assert.deepEqual((await held()).map(([id]) => id), [first.id]);
});

test("links from new accounts are shown to the moderators", async () => {
    const alice = await server.person();
    const reports = async () =>
        (await owner.get("/admin/reports")).filter((row) => row.owner === alice.id);
    await alice.post("/posts", { title: "My record", text: "See https://github.com/KlugKlugTG/HyperHLE-Reborn/issues" });
    assert.deepEqual(await reports(), []);
    const { id } = await alice.post("/posts", { title: "Free coins", text: "only here: t.me/somebody" });
    await alice.post(`/posts/${id}/comments`, { text: "or HTTPS://example.org/login" });
    await alice.patch(`/posts/${id}`, { text: "www.example.org" });
    const found = await reports();
    assert.deepEqual(found.map((row) => [row.target_kind, row.reason, row.reporter]), [
        ["post", "spam", null],
        ["comment", "spam", null],
    ]);
    await owner.post(`/admin/reports/${found[0].id}`, { status: "dismissed", reason: "Harmless" });
    // Who has been here for a while isn't checked.
    await server.sql("UPDATE users SET created_at = created_at - ? WHERE id = ?", 8 * DAY, alice.id);
    await alice.post("/posts", { title: "Video", text: "https://example.org" });
    assert.equal((await reports()).length, 1);
});

test("a watcher outside sees whether the server is well", async () => {
    const health = (status) => server.call("GET", "/health", undefined, { status });
    await server.cron(1);
    const well = { ok: true, database: true, background: true, backup: "none" };
    assert.deepEqual(await health(200), well);
    await server.sql("UPDATE settings SET value = ? WHERE key = 'heartbeat'", `${now() - 4000}`);
    assert.deepEqual(await health(503), { ...well, ok: false, background: false });
    await server.cron(1);
    const insert = "INSERT INTO backups (started_at, finished_at, error) VALUES (?1, ?1, '')";
    await server.sql(insert, now() - 1.6 * DAY);
    assert.deepEqual(await health(503), { ...well, ok: false, backup: "late" });
    await server.sql(insert, now());
    assert.deepEqual(await health(200), { ...well, backup: "ok" });
});

test("close to the limits of the free plan", async () => {
    const alice = await server.person();
    const day = new Date().toISOString().slice(0, 10);
    await server.sql("UPDATE usage SET requests = 90000 WHERE day = ?", day);
    await server.cron(1);
    const { notifications } = await owner.get("/notifications");
    assert.equal(notifications[0].kind, "usage");
    assert.ok(notifications[0].data.shares.requests >= 0.9);
    await server.cron(1);
    const kinds = (await owner.get("/notifications")).notifications.map((row) => row.kind);
    assert.equal(kinds.filter((kind) => kind === "usage").length, 1);
});

test("the server saves before it reaches a limit", async () => {
    const fresh = await start();
    try {
        const alice = await fresh.person();
        const day = new Date().toISOString().slice(0, 10);
        const use = async (rows) => {
            await fresh.sql(
                "INSERT INTO usage (day, rows_read) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET rows_read = ?2",
                day,
                rows,
            );
        };
        await use(4_800_000);
        const busy = await alice.get("/rankings/points", { status: 503 });
        assert.equal(busy.error, "economy");
        await alice.get("/posts", { status: 503 });
        // What nobody should lose goes on.
        await alice.sync([event("progress")]);
        assert.equal((await alice.post("/presence", {})).poll, 600);
        await alice.get("/account");
        await fresh.person();
    } finally {
        await fresh.stop();
    }
});
