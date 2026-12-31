import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { DAY, GAME, event, now, start, webp } from "./harness.mjs";

let server;
before(async () => {
    server = await start();
    await server.open();
});
after(() => server.stop());

const names = (rows) => rows.map((row) => row.player.username);
async function friends() {
    const [alice, bob] = [await server.person(), await server.person()];
    await alice.befriend(bob);
    return [alice, bob];
}
const has = (page, sections) => sections.filter((name) => name in page);

test("friends", async () => {
    const [alice, bob] = [await server.person(), await server.person()];
    await alice.put(`/friends/${bob.name}`);
    await alice.put(`/friends/${bob.name}`);
    assert.deepEqual(names((await alice.get("/friends")).sent), [bob.name]);
    const lists = await bob.get("/friends");
    assert.deepEqual([names(lists.received), lists.friends], [[alice.name], []]);
    assert.equal((await bob.get("/notifications")).unread.requests, 1);
    await bob.put(`/friends/${alice.name}`);
    assert.deepEqual(names((await alice.get("/friends")).friends), [bob.name]);
    assert.deepEqual(names((await bob.get("/friends")).friends), [alice.name]);
    assert.equal((await alice.get("/notifications")).notifications[0].kind, "friend_accepted");
    await alice.delete(`/friends/${bob.name}`);
    assert.deepEqual((await bob.get("/friends")).friends, []);
    await alice.put(`/friends/${alice.name}`, {}, { status: 400 });
    // A refused request is gone.
    await alice.put(`/friends/${bob.name}`);
    await bob.delete(`/friends/${alice.name}`);
    assert.deepEqual((await alice.get("/friends")).sent, []);
});

test("who sees what", async () => {
    const [alice, bob] = await friends();
    const stranger = await server.person();
    await alice.sync([event(), event("session")]);
    const path = `/players/${alice.name}`;
    const sections = ["achievements", "statistics", "friends", "activity"];
    const set = (level, list = sections) =>
        alice.patch("/account", { privacy: Object.fromEntries(list.map((name) => [name, level])) });
    // Nothing without signing in, whatever the settings are.
    await server.call("GET", path, undefined, { status: 401 });
    assert.deepEqual(has(await stranger.get(path), sections), sections);
    await alice.post("/presence", { game: GAME });
    assert.equal((await stranger.get(path)).game.id, GAME);
    await set("friends", ["presence"]);
    assert.equal((await bob.get(path)).game.id, GAME);
    assert.ok(!("online" in (await stranger.get(path))));
    await alice.patch("/account", { invisible: true });
    assert.ok(!("online" in (await bob.get(path))));
    await alice.patch("/account", { invisible: false });
    await set("friends");
    assert.deepEqual(has(await bob.get(path), sections), sections);
    assert.deepEqual(has(await stranger.get(path), [...sections, "points"]), []);
    for (const part of ["/games", `/achievements?game=${GAME}`, "/scores", "/compare"]) {
        await bob.get(path + part);
        await stranger.get(path + part, { status: 403 });
    }
    await set("private");
    assert.deepEqual(has(await bob.get(path), sections), []);
    assert.ok(!names(await bob.get("/activity")).includes(alice.name));
    assert.deepEqual(has(await alice.get(path), sections), sections);
    await set("private", ["profile"]);
    const page = await bob.get(path);
    assert.ok(page.private);
    assert.deepEqual(has(page, ["bio", "points", "friends", "achievements"]), []);
    await bob.get(`${path}/comments`, { status: 403 });
    await bob.get(`${path}/games`, { status: 403 });
    await bob.post(`${path}/comments`, { text: "Hi" }, { status: 403 });
});

test("blocking", async () => {
    const [alice, bob] = await friends();
    const { id: chat } = await alice.post("/conversations", { players: [bob.name] });
    const { id: post } = await alice.post("/activity", { text: "Hello" });
    await alice.put(`/blocked/${bob.name}`);
    assert.deepEqual((await bob.get("/friends")).friends, []);
    const hidden = { status: 404 };
    await bob.get(`/players/${alice.name}`, hidden);
    await bob.get(`/players/${alice.id}/games`, hidden);
    await bob.put(`/friends/${alice.name}`, {}, hidden);
    await bob.put(`/following/${alice.name}`, {}, hidden);
    await bob.get(`/activity/${post}`, hidden);
    await bob.post(`/conversations/${chat}/messages`, { text: "Why?" }, { status: 403 });
    await alice.post(`/conversations/${chat}/messages`, { text: "So" }, { status: 403 });
    assert.deepEqual(await bob.get(`/players?q=${alice.name}`), []);
    const { blocked } = await alice.get("/friends");
    assert.deepEqual(blocked.map((row) => row.username), [bob.name]);
    await alice.delete(`/blocked/${bob.name}`);
    await bob.get(`/players/${alice.name}`);
});

test("search", async () => {
    await server.person("find_me_x");
    const bob = await server.person("findXmeXx");
    const search = async (q) => names(await bob.get(`/players?q=${encodeURIComponent(q)}`));
    assert.deepEqual(await search("find_me"), ["find_me_x"]);
    assert.deepEqual((await search("FIND")).sort(), ["findXmeXx", "find_me_x"]);
    assert.deepEqual(await search("%%%"), []);
    // D1 doesn't take long patterns.
    assert.deepEqual(await search("ж".repeat(90)), []);
    await search("");
});

test("activity", async () => {
    const [alice, bob] = await friends();
    const stranger = await server.person();
    await stranger.put(`/following/${alice.name}`);
    const unlock = (subject, more) => event("progress", { subject, ...more });
    // What was before the account is no news.
    await alice.sync([unlock("one"), unlock("two"), unlock("old", { at: now() - 9 * DAY })]);
    let post;
    for (const reader of [bob, stranger]) {
        post = (await reader.get("/activity")).find((row) => row.kind === "unlock");
        assert.deepEqual(post.data.achievements.map((row) => row.id).sort(), ["one", "two"]);
        assert.equal(post.game.id, GAME);
    }
    const path = `/activity/${post.id}`;
    await bob.put(`${path}/reaction`, { kind: "like" });
    await bob.put(`${path}/reaction`, { kind: "wow" });
    await bob.put(`${path}/reaction`, { kind: "<b>" }, { status: 400 });
    await bob.post(`${path}/comments`, { text: "Well done" });
    await alice.patch("/account", { privacy: { comments: "friends" } });
    await stranger.post(`${path}/comments`, { text: "Buy this" }, { status: 403 });
    const page = await alice.get(path);
    assert.deepEqual(page.post.reactions, { wow: 1 });
    assert.equal(page.comments[0].text, "Well done");
    const kinds = (await alice.get("/notifications")).notifications.map((row) => row.kind);
    assert.deepEqual(kinds.slice(0, 2), ["comment", "reaction"]);
    // Only the author, or the one it was written to, can delete it.
    const comment = `/comments/${page.comments[0].id}`;
    await stranger.delete(comment);
    assert.equal((await alice.get(path)).comments.length, 1);
    await alice.delete(comment);
    assert.equal((await alice.get(path)).comments.length, 0);
    await bob.delete(path);
    await alice.delete(path);
    await alice.get(path, { status: 404 });
    // Everyone's, for a small network.
    const { id } = await stranger.post("/activity", { text: "To all" });
    assert.ok(!(await bob.get("/activity")).some((row) => row.id === id));
    assert.ok((await bob.get("/activity?all=1")).some((row) => row.id === id));
});

test("photos in posts", async () => {
    const [alice, bob] = await friends();
    const headers = { "content-type": "image/webp" };
    const { id: image } = await alice.post("/images", webp(640, 480, 900), { headers });
    await bob.post("/activity", { text: "Mine", image }, { status: 404 });
    await alice.post("/activity", { text: "" }, { status: 400 });
    const { id } = await alice.post("/activity", { text: "", image });
    await alice.post("/activity", { text: "Again", image }, { status: 404 });
    const { post } = await bob.get(`/activity/${id}`);
    assert.deepEqual(post.image, { id: image, width: 640, height: 480 });
    const see = (person, status) =>
        server.raw("GET", `/v1/images/${image}`, {
            headers: { authorization: `Bearer ${person.token}` },
            status,
        });
    const stranger = await server.person();
    await see(bob);
    await see(stranger);
    await alice.patch("/account", { privacy: { activity: "friends" } });
    await see(bob);
    await see(stranger, 404);
    await alice.delete(`/activity/${id}`);
    await see(alice, 404);
});

test("messages", async () => {
    const [alice, bob] = await friends();
    const stranger = await server.person();
    await alice.patch("/account", { privacy: { messages: "friends" } });
    await stranger.post("/conversations", { players: [alice.name] }, { status: 403 });
    const { id: chat } = await alice.post("/conversations", { players: [bob.name] });
    assert.equal((await bob.post("/conversations", { players: [alice.name] })).id, chat);
    const path = `/conversations/${chat}/messages`;
    const text = "<script>alert('hi')</script> 👋";
    await alice.post(path, { text });
    await alice.post(path, { text: "Play", game: "org.example.unknown" }, { status: 404 });
    await alice.sync([event()]);
    const { id: last } = await alice.post(path, { text: "Play with me", game: GAME });
    const [listed] = await bob.get("/conversations");
    assert.deepEqual([listed.unread, listed.last_text], [2, "Play with me"]);
    assert.equal((await bob.get("/notifications")).unread.messages, 2);
    const { messages } = await bob.get(path);
    assert.deepEqual(messages.map((row) => row.text), [text, "Play with me"]);
    assert.equal((await bob.get("/conversations"))[0].unread, 0);
    // Clients ask only for what is new.
    assert.deepEqual((await bob.get(`${path}?after=${last}`)).messages, []);
    // Nobody else can read, write, or find out that it exists.
    await stranger.get(path, { status: 404 });
    await stranger.post(path, { text: "Hi" }, { status: 404 });
    await stranger.delete(`/conversations/${chat}`, { status: 404 });
    const report = { kind: "message", target: String(messages[0].id), reason: "spam" };
    await stranger.post("/reports", report, { status: 404 });
    await bob.delete(`/messages/${messages[0].id}`);
    assert.equal((await bob.get(path)).messages.length, 2);
    await alice.delete(`/messages/${messages[0].id}`);
    assert.equal((await bob.get(path)).messages.length, 1);
});

test("groups", async () => {
    const [alice, bob] = await friends();
    const carol = await server.person();
    const body = { players: [bob.name, carol.name], title: "We" };
    const { id: chat } = await alice.post("/conversations", body);
    const path = `/conversations/${chat}/messages`;
    await carol.post(path, { text: "Hello" });
    const [listed] = await bob.get("/conversations");
    assert.equal(listed.title, "We");
    const members = listed.players.map((row) => row.username);
    assert.deepEqual(members.sort(), [alice.name, carol.name].sort());
    await carol.delete(`/conversations/${chat}`);
    await carol.get(path, { status: 404 });
    assert.equal((await bob.get(path)).messages[0].text, "Hello");
});

test("challenges", async () => {
    const people = [await server.person(), await server.person(), await server.person()];
    const board = "challenge";
    const score = (value) => event("score", { subject: board, value });
    await people[0].sync([score(1000)]);
    // Scores from before don't count.
    await server.sql("UPDATE scores SET at = at - 100 WHERE leaderboard = ?", board);
    const body = { title: "Best of the week", game: GAME, provider: "game_center", days: 7 };
    await people[0].post("/challenges", body, { status: 400 });
    await people[0].post("/challenges", { ...body, leaderboard: "unknown" }, { status: 404 });
    const { id } = await people[0].post("/challenges", { ...body, leaderboard: board });
    await people[1].put(`/challenges/${id}/member`);
    for (const [index, person] of people.entries()) await person.sync([score([5, 8, 13][index])]);
    const page = await people[2].get(`/challenges/${id}`);
    assert.deepEqual(
        page.ranking.map((row) => [row.player.username, row.value]),
        [
            [people[1].name, "8"],
            [people[0].name, "5"],
        ],
    );
    assert.deepEqual([page.members, page.joined], [2, 0]);
    assert.ok((await people[2].get("/challenges")).some((row) => row.id === id));
    await people[0].post("/challenges", { ...body, achievement: "org.x" }, { status: 404 });
    await people[0].sync([event("progress", { subject: "race" })]);
    const race = await people[0].post("/challenges", { ...body, achievement: "race" });
    await people[0].get(`/challenges/${race.id}`);
    await people[1].delete(`/challenges/${id}/member`);
    assert.equal((await people[2].get(`/challenges/${id}`)).members, 1);
});
