import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { DAY, Person, hash, keyOf, now, start, totp, webp } from "./harness.mjs";

// What GitHub says about each code: an account, or an error.
const github = new Map();
let codes = 0;
/** How many of the next requests GitHub refuses. */
let hiccups = 0;
let refusesNames = false;
/** The code whose token was given already. */
let tokenOnly = null;
const outside = async (request) => {
    if (hiccups > 0) {
        hiccups--;
        return new Response("Unicorn!", { status: 503 });
    }
    const url = new URL(request.url);
    if (url.hostname === "api.github.com") {
        if (refusesNames) return new Response("Wait", { status: 429 });
        return Response.json(github.get(request.headers.get("authorization").split(" ")[1]));
    }
    const asked = Object.fromEntries(new URLSearchParams(await request.text()));
    assert.equal(asked.client_id, "client");
    if (url.pathname === "/login/device/code") {
        const device_code = `code${++codes}`;
        github.set(device_code, "authorization_pending");
        return Response.json({ device_code, user_code: `AB-${codes}`, expires_in: 900, interval: 5 });
    }
    if (asked.device_code === tokenOnly) return Response.json({ error: "incorrect_device_code" });
    const answer = github.get(asked.device_code);
    return Response.json(typeof answer === "string" ? { error: answer } : { access_token: asked.device_code });
};
let server;
before(async () => {
    server = await start({
        outside,
        vars: {
            GITHUB_CLIENT_ID: "client",
            OWNER_GITHUB_ID: "1000",
            ADMIN_GITHUB_IDS: "2000,3000",
            ADMIN_ACCOUNT_IDS: "00000000-0000-4000-8000-000000000001, Mallory",
        },
    });
    await server.open();
});
after(() => server.stop());

const device = { id: "d", name: "Test" };
const login = (person, more = {}, options) =>
    server.call("POST", "/auth/login", { username: person.name, key: person.key, device, ...more }, options);

test("signing up and in", async () => {
    const alice = await server.person("Alice");
    assert.equal(alice.answer.recovery_codes.length, 10);
    assert.equal(alice.answer.user.role, "user");
    // The names differ only in capital letters.
    await assert.rejects(server.person("aLICE"), /409/);
    const { salt, kdf } = await server.call("POST", "/auth/salt", { username: "alice" });
    assert.equal(salt, alice.salt);
    assert.equal(kdf.name, "argon2id");
    assert.equal((await login(alice)).user.id, alice.id);
    await login(alice, { key: hash("wrong") }, { status: 401 });
    const account = await alice.get("/account");
    assert.equal(account.username, "Alice");
    assert.ok(!JSON.stringify(account).includes(alice.salt));
    await server.call("GET", "/account", undefined, { status: 401 });
});

test("nobody finds out which names exist", async () => {
    const ask = (username) => server.call("POST", "/auth/salt", { username });
    const [one, two] = [await ask("Nobody"), await ask("nobody")];
    assert.match(one.salt, /^[0-9a-f]{32}$/);
    assert.deepEqual(one, two);
    const error = async (username) => {
        const body = { username, key: hash("x"), device };
        return (await server.call("POST", "/auth/login", body, { status: 401 })).message;
    };
    const eve = await server.person();
    assert.equal(await error("Nobody"), await error(eve.name));
});

test("the database has no password, key or token", async () => {
    const person = await server.person();
    const { results } = await server.db.prepare("SELECT * FROM users, sessions").all();
    const all = JSON.stringify(results);
    for (const secret of [person.password, person.key, person.token, person.refresh]) {
        assert.ok(!all.includes(secret));
    }
});

test("bad names", async () => {
    for (const name of ["ab", "-abc", "a b c", "x".repeat(25), "Admin", "ab\u0000c", "жжжж"]) {
        await assert.rejects(server.person(name), /: 400/, name);
    }
});

test("invitations", async () => {
    await server.sql("UPDATE settings SET value = '\"invitation\"' WHERE key = 'registration'");
    try {
        await assert.rejects(server.person(), /invitation_required/);
        const admin = await (async () => {
            await server.open();
            const staff = await server.staff("administrator");
            await server.sql("UPDATE settings SET value = '\"invitation\"' WHERE key = 'registration'");
            return staff;
        })();
        const { code } = await admin.post("/admin/invitations", { note: "Bob", days: 7 });
        const register = (username, status) => {
            const body = { username, salt: "0".repeat(32), key: hash("x"), device, invitation: code };
            return server.call("POST", "/auth/register", body, { status });
        };
        // Two at the same time: only one gets in.
        const both = await Promise.allSettled([register("bob-one", 200), register("bob-two", 200)]);
        assert.equal(both.filter((result) => result.status === "fulfilled").length, 1);
        const [row] = await admin.get("/admin/invitations");
        assert.match(row.used_by, /^bob-/);
        await register("bob-three", 403);
    } finally {
        await server.open();
    }
});

test("tokens rotate, and a stolen one ends the session", async () => {
    const alice = await server.person();
    const refresh = (token, status) =>
        server.call("POST", "/auth/refresh", { refresh_token: token }, { status });
    const second = await refresh(alice.refresh);
    await alice.get("/account", { status: 401 });
    // The answer got lost: the old one works again for a moment.
    const third = await refresh(alice.refresh);
    await server.sql("UPDATE used_refresh_tokens SET used_at = used_at - 100");
    alice.token = third.access_token;
    await alice.get("/account");
    await refresh(second.refresh_token, 401);
    await alice.get("/account", { status: 401 });
    await refresh(third.refresh_token, 401);
    const [event] = await server.sql(
        "SELECT kind FROM security_events WHERE user_id = ? ORDER BY id DESC",
        alice.id,
    );
    assert.equal(event.kind, "refresh_reuse");
});

test("access ends", async () => {
    const alice = await server.person();
    await server.sql("UPDATE sessions SET access_expires = ? WHERE user_id = ?", now() - 1, alice.id);
    await alice.get("/account", { status: 401 });
    const fresh = await server.call("POST", "/auth/refresh", { refresh_token: alice.refresh });
    alice.token = fresh.access_token;
    await alice.get("/account");
});

test("guessing is limited", async () => {
    const alice = await server.person();
    // From many addresses.
    for (let n = 0; n < 20; n++) await login(alice, { key: hash(`${n}`) }, { status: 401 });
    await login(alice, {}, { status: 429 });
    const address = "192.0.2.7";
    for (let n = 0; n < 30; n++) {
        const body = { username: `nobody${n}`, key: hash("x"), device };
        await server.call("POST", "/auth/login", body, { status: 401, address });
    }
    const bob = await server.person();
    await login(bob, {}, { status: 429, address });
    await login(bob);
    // One customer has a whole network of IPv6.
    for (let n = 0; n < 60; n++) {
        await server.call("POST", "/auth/salt", { username: "x" }, { address: `2001:db8:1:2::${n}` });
    }
    const options = { address: "2001:db8:1:2:3::9", status: 429 };
    await server.call("POST", "/auth/salt", { username: "x" }, options);
});

test("the second factor", async () => {
    const alice = await server.person();
    await alice.post("/account/totp", {}, { status: 403 });
    await alice.secondFactor();
    assert.equal(alice.codes.length, 10);
    assert.equal((await login(alice, {}, { status: 401 })).error, "code_required");
    await login(alice, { code: "000000" }, { status: 401 });
    const code = totp(alice.totp);
    const answer = await login(alice, { code });
    // A code works once, a recovery code too.
    await login(alice, { code }, { status: 401 });
    await login(alice, { code: alice.codes[0].toLowerCase().replaceAll("-", " ") });
    await login(alice, { code: alice.codes[0] }, { status: 401 });
    const again = new Person(server, answer, alice.password, alice.salt);
    assert.equal((await again.get("/account")).mfa, true);
    const [{ totp_secret }] = await server.sql("SELECT totp_secret FROM users WHERE id = ?", alice.id);
    assert.ok(!totp_secret.includes(alice.totp));
    await again.post("/account/totp/disable", { key: alice.key, code: "1" }, { status: 401 });
    await again.post("/account/totp/disable", { key: alice.key, code: alice.codes[1] });
    await login(alice);
});

test("recovery", async () => {
    const alice = await server.person();
    const salt = "ab".repeat(16);
    const body = { username: alice.name, code: alice.answer.recovery_codes[3], salt };
    const recover = (more, status) =>
        server.call("POST", "/auth/recover", { ...body, key: keyOf("new", salt), ...more }, { status });
    await recover({ code: "AAAA-AAAA-AAAA-AAAA" }, 401);
    await recover({ username: "nobody" }, 401);
    await recover({});
    await recover({}, 401);
    await alice.get("/account", { status: 401 });
    await login(alice, {}, { status: 401 });
    await login(alice, { key: keyOf("new", salt) });
});

test("an administrator helps someone who lost everything", async () => {
    const admin = await server.staff("administrator");
    const alice = await server.person();
    const { code } = await admin.post(`/admin/users/${alice.id}/recovery-code`, { reason: "Phone call" });
    const salt = "cd".repeat(16);
    const body = { username: alice.name, code, salt, key: keyOf("new", salt) };
    await server.sql("UPDATE recovery_codes SET expires = 5 WHERE expires IS NOT NULL");
    await server.call("POST", "/auth/recover", body, { status: 401 });
    await server.sql("UPDATE recovery_codes SET expires = ? WHERE expires IS NOT NULL", now() + 50);
    await server.call("POST", "/auth/recover", body);
});

test("the devices of an account", async () => {
    const alice = await server.person();
    const phone = await login(alice, { device: { id: "phone", name: "My phone" } });
    const sessions = await alice.get("/account/sessions");
    assert.deepEqual(sessions.map((row) => row.device_name).sort(), ["My phone", "Test"]);
    const { id } = sessions.find((row) => !row.current);
    const bob = await server.person();
    await bob.delete(`/account/sessions/${id}`);
    await new Person(server, phone).get("/account");
    await alice.delete(`/account/sessions/${id}`);
    await new Person(server, phone).get("/account", { status: 401 });
});

test("changes", async () => {
    const alice = await server.person();
    const other = new Person(server, await login(alice));
    const changed = await alice.patch("/account", {
        username: "New-Name",
        bio: "Hi <b>there</b>",
        privacy: { statistics: "private" },
        invisible: true,
        favorite_games: ["com.example.one"],
    });
    assert.equal(changed.username, "New-Name");
    assert.equal(changed.bio, "Hi <b>there</b>");
    assert.equal(changed.privacy.statistics, "private");
    assert.equal(changed.privacy.profile, "public");
    assert.deepEqual(changed.favorite_games, ["com.example.one"]);
    await alice.patch("/account", { role: "owner" }, { status: 400 });
    await alice.patch("/account", { privacy: { everything: "public" } }, { status: 400 });
    const salt = "ef".repeat(16);
    const body = { new_salt: salt, new_key: keyOf("other", salt) };
    await alice.post("/account/password", { ...body, key: hash("x") }, { status: 403 });
    await alice.post("/account/password", { ...body, key: alice.key });
    await alice.get("/account");
    // The other devices are signed out.
    await other.get("/account", { status: 401 });
});

test("pictures", async () => {
    const alice = await server.person();
    const send = (data, status) =>
        alice.put("/account/avatar", data, { status, headers: { "content-type": "image/webp" } });
    const picture = webp(256, 256, 5000);
    const { avatar } = await send(picture);
    const bob = await server.person();
    const headers = { authorization: `Bearer ${bob.token}` };
    const answer = await server.raw("GET", `/v1/images/${avatar}`, { headers });
    assert.deepEqual(new Uint8Array(await answer.arrayBuffer()), picture);
    assert.equal(answer.headers.get("content-type"), "image/webp");
    assert.match(answer.headers.get("cache-control"), /private.*immutable/);
    await server.raw("GET", `/v1/images/${avatar}`, { status: 401 });
    const next = (await send(webp())).avatar;
    // The old one is gone, with its bytes.
    await server.raw("GET", `/v1/images/${avatar}`, { headers, status: 404 });
    const rows = await server.images.prepare("SELECT id FROM image_data").all();
    assert.deepEqual(rows.results, [{ id: next }]);
    const jpeg = new Uint8Array(Buffer.from("ffd8ffe000104a46494600010100000100010000", "hex"));
    const extra = Buffer.concat([webp(), Buffer.from("<script>")]);
    for (const bad of [
        jpeg,
        new Uint8Array(extra),
        webp().slice(0, -4),
        webp(4000, 10),
        webp(0, 10),
        // It can tell where the photo was taken.
        webp(8, 8, 20, ["EXIF"]),
    ]) {
        await send(bad, 400);
    }
    const type = { "content-type": "image/webp" };
    const maximum = 300 * 1024;
    await alice.tooLarge("PUT", "/account/avatar", { declared: maximum + 1, headers: type });
    await alice.tooLarge("PUT", "/account/avatar", { size: maximum + 1, headers: type });
    await alice.delete("/account/avatar");
    assert.equal((await alice.get("/account")).avatar, null);
});

test("export and leaving", async () => {
    const alice = await server.person();
    const bob = await server.person();
    await alice.put(`/following/${bob.id}`);
    await alice.put("/account/avatar", webp(), { headers: { "content-type": "image/webp" } });
    const data = await alice.get("/account/export");
    assert.equal(data.account[0].username, alice.name);
    assert.equal(data.following[0].username, bob.name);
    assert.ok(!/check|salt|hash|secret/.test(JSON.stringify(Object.keys(data.account[0]))));
    const leave = (body, status) =>
        alice.post("/account/delete", { key: alice.key, username: alice.name, ...body }, { status });
    await leave({ key: hash("x") }, 403);
    await leave({ username: "x" }, 400);
    await leave({});
    await alice.get("/account", { status: 401 });
    await bob.get(`/players/${alice.id}`, { status: 404 });
    assert.deepEqual((await bob.get("/following")).followers, []);
    assert.deepEqual((await server.images.prepare("SELECT id FROM image_data").all()).results, []);
});

/** Returns the answer to the browser at the end. */
const beginGithub = (options) => server.call("POST", "/auth/github", { device }, options);
const askGithub = (device_code, status) =>
    server.call("POST", "/auth/github/token", { device_code }, { status });
/** The player enters the code at github.com. */
const enter = (begin, answer) => github.set(begin.user_code.replace("AB-", "code"), answer);
async function githubPerson(id, login) {
    const begin = await beginGithub();
    enter(begin, { id, login });
    return new Person(server, await askGithub(begin.device_code));
}

test("GitHub", async () => {
    const octo = await githubPerson(5, "octo.cat");
    assert.equal(octo.name, "octocat");
    assert.equal((await githubPerson(5, "renamed")).id, octo.id);
    // Another one takes the free name.
    const other = await githubPerson(6, "octocat");
    assert.equal(other.name, "octocat-2");
    // Without a password, the connection must stay.
    await octo.delete("/account/github", { status: 409 });
    const salt = "aa".repeat(16);
    await octo.post("/account/password", { new_salt: salt, new_key: keyOf("p", salt) });
    await octo.delete("/account/github");
    const alice = await server.person();
    await alice.post("/account/github", { device }, { status: 403 });
    const connect = async (person, id) => {
        const begin = await person.post("/account/github", { key: person.key, device });
        enter(begin, { id, login: "octocat" });
        return askGithub(begin.device_code, id === 6 ? 409 : 200);
    };
    assert.equal((await connect(alice, 6)).error, "github_taken");
    assert.equal((await connect(alice, 5)).user.id, alice.id);
    assert.equal((await alice.get("/account")).github_login, "octocat");
});

test("administrators without GitHub", async () => {
    const id = "00000000-0000-4000-8000-000000000001";
    const mallory = await server.person("Mallory");
    await server.sql(
        "INSERT INTO users (id, username, created_at, last_seen) VALUES (?, 'Named', 0, 0)",
        id,
    );
    const role = async (user) =>
        (await server.sql("SELECT role FROM users WHERE id = ?", user))[0].role;
    await server.cron(1);
    assert.equal(await role(id), "administrator");
    // A name in the configuration means nothing.
    assert.equal(await role(mallory.id), "user");
    // What the owner takes away stays away.
    const owner = await server.staff("administrator");
    await server.sql("INSERT INTO owner_change VALUES (1)");
    const [old] = await server.sql("SELECT id FROM users WHERE role = 'owner'");
    if (old) await server.sql("UPDATE users SET role = 'administrator' WHERE id = ?", old.id);
    await server.sql("UPDATE users SET role = 'owner' WHERE id = ?", owner.id);
    await server.sql("DELETE FROM owner_change");
    const body = { role: "user", reason: "Test", confirm: "Named" };
    await owner.post(`/admin/users/${id}/role`, body);
    await server.cron(1);
    assert.equal(await role(id), "user");
    await server.sql("INSERT INTO owner_change VALUES (1)");
    await server.sql("UPDATE users SET role = 'user' WHERE id = ?", owner.id);
    if (old) await server.sql("UPDATE users SET role = 'owner' WHERE id = ?", old.id);
    await server.sql("DELETE FROM owner_change");
});

test("codes for GitHub", async () => {
    const begin = await beginGithub();
    assert.equal(begin.verification_uri, "https://github.com/login/device");
    // GitHub's own code stays on the server, and encrypted.
    assert.ok(!JSON.stringify(begin).includes("code" + begin.user_code.slice(3)));
    const rows = await server.sql("SELECT * FROM github_codes");
    assert.ok(!JSON.stringify(rows).includes(begin.device_code));
    assert.ok(!JSON.stringify(rows).includes(begin.user_code.replace("AB-", "code")));
    assert.equal((await askGithub(begin.device_code, 400)).error, "authorization_pending");
    for (const error of ["slow_down", "access_denied", "expired_token"]) {
        enter(begin, error);
        assert.equal((await askGithub(begin.device_code, 400)).error, error);
    }
    enter(begin, "incorrect_client_credentials");
    assert.equal((await askGithub(begin.device_code, 502)).error, "github_failed");
    // It works only for the one who has it.
    enter(begin, { id: 77, login: "once" });
    assert.equal((await askGithub("x", 400)).error, "expired_token");
    const lost = new Person(server, await askGithub(begin.device_code));
    // GitHub answers once. If that didn't arrive, it's repeated, and there is
    // still one session only.
    enter(begin, "incorrect_device_code");
    const found = new Person(server, await askGithub(begin.device_code));
    assert.equal(found.id, lost.id);
    await lost.get("/account", { status: 401 });
    assert.equal((await found.get("/account/sessions")).length, 1);
    // Until the code expires.
    await server.sql("UPDATE github_codes SET expires = 1");
    assert.equal((await askGithub(begin.device_code, 400)).error, "expired_token");
    // Some requests in a row can fail without a player noticing.
    hiccups = 2;
    const late = await beginGithub();
    hiccups = 3;
    assert.equal((await beginGithub({ status: 502 })).error, "github_failed");
    const [{ trace }] = await server.sql("SELECT trace FROM errors ORDER BY id DESC LIMIT 1");
    assert.equal(trace, "Status 503: Unicorn!");
    enter(late, { id: 78, login: "late" });
    // Who has a code only waits longer. Also when GitHub fails between the
    // token, which it gives once, and the name.
    hiccups = 3;
    assert.equal((await askGithub(late.device_code, 400)).error, "authorization_pending");
    refusesNames = true;
    assert.equal((await askGithub(late.device_code, 400)).error, "authorization_pending");
    refusesNames = false;
    const [kept] = await server.sql("SELECT token FROM github_codes WHERE token IS NOT NULL");
    assert.ok(!kept.token.includes("code"));
    tokenOnly = "code" + late.user_code.slice(3);
    assert.equal((await askGithub(late.device_code)).user.username, "late");
    tokenOnly = null;
    assert.deepEqual(await server.sql("SELECT token FROM github_codes WHERE token IS NOT NULL"), []);
    await server.sql("UPDATE github_codes SET expires = 1");
    assert.equal((await askGithub(late.device_code, 400)).error, "expired_token");
});

test("an invitation also counts for GitHub", async () => {
    await server.sql("UPDATE settings SET value = '\"invitation\"' WHERE key = 'registration'");
    try {
        const begin = await beginGithub();
        enter(begin, { id: 90, login: "guest" });
        assert.equal((await askGithub(begin.device_code, 403)).error, "invitation_required");
        await server.sql(
            "INSERT INTO invitations (hash, note, created_at, expires) VALUES (?, '', 0, ?)",
            hash("ABCD-EFGH"),
            now() + DAY,
        );
        const invited = await server.call("POST", "/auth/github", { device, invitation: "abcd efgh" });
        enter(invited, { id: 90, login: "guest" });
        await askGithub(invited.device_code);
        // The account exists now.
        await githubPerson(90, "guest");
    } finally {
        await server.open();
    }
});

test("roles come from the number that GitHub confirms", async () => {
    const fake = await githubPerson(9, "TheOwner");
    assert.equal((await fake.get("/account")).role, "user");
    // Those who are configured need no invitation: who else could invite?
    await server.sql("UPDATE settings SET value = '\"invitation\"' WHERE key = 'registration'");
    const owner = await githubPerson(1000, "whoever").finally(() => server.open());
    assert.equal((await owner.get("/account")).role, "owner");
    // The role alone isn't enough.
    assert.equal((await owner.get("/admin/overview", { status: 403 })).error, "mfa_setup");
    const admin = await githubPerson(2000, "boss");
    assert.equal((await admin.get("/account")).role, "administrator");
    // The owner takes the role away. It doesn't come back with a sign-in.
    const salt = "aa".repeat(16);
    owner.password = "p";
    owner.salt = salt;
    await owner.post("/account/password", { new_salt: salt, new_key: owner.key });
    await owner.secondFactor();
    const body = { role: "user", reason: "test", confirm: admin.name };
    await owner.post(`/admin/users/${admin.id}/role`, body);
    assert.equal((await (await githubPerson(2000, "boss")).get("/account")).role, "user");
    // A session from before the role doesn't get its power.
    const early = await server.person();
    await server.sql("UPDATE users SET github_id = 3000 WHERE id = ?", early.id);
    await githubPerson(3000, "late");
    await early.get("/account", { status: 401 });
    // The configuration keeps its owner, and ends the role of another one.
    await server.cron(1);
    assert.equal((await owner.get("/account")).role, "owner");
    await server.sql("UPDATE users SET github_id = 1001 WHERE id = ?", owner.id);
    await server.cron(1);
    assert.equal((await owner.get("/account")).role, "user");
    const body2 = { role: "moderator", reason: "test", confirm: early.name };
    await owner.post(`/admin/users/${early.id}/role`, body2, { status: 403 });
});

test("suspended members can appeal, and nothing else", async () => {
    const alice = await server.person();
    await server.sql(
        "INSERT INTO sanctions (user_id, kind, reason, at, until) VALUES (?, 'suspension', 'x', 1, ?)",
        alice.id,
        now() + DAY,
    );
    const refused = await alice.get("/following", { status: 403 });
    assert.equal(refused.error, "suspended");
    const [sanction] = (await alice.get("/account")).sanctions;
    await alice.post(`/account/sanctions/${sanction.id}/appeal`, { text: "It wasn't me" });
    await alice.post(`/account/sanctions/${sanction.id}/appeal`, { text: "Again" }, { status: 409 });
    await server.sql("UPDATE sanctions SET until = 5 WHERE user_id = ?", alice.id);
    await alice.get("/following");
});
