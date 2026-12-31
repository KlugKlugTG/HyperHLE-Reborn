import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { DAY, GAME, event, start, webp } from "./harness.mjs";

let server;
before(async () => {
    server = await start();
    await server.open();
});
after(() => server.stop());

const write = async (person, title, more = {}) =>
    (await person.post("/posts", { title, ...more })).id;
const people = (count) => Promise.all(Array.from({ length: count }, () => server.person()));
const names = (rows) => rows.map((row) => row.username);

test("following an author", async () => {
    const [alice, bob, carol] = await people(3);
    await bob.put(`/following/${alice.name}`);
    await bob.put(`/following/${alice.name}`);
    await alice.put(`/following/${alice.name}`, {}, { status: 400 });
    assert.deepEqual(names((await bob.get("/following")).following), [alice.name]);
    assert.deepEqual(names((await alice.get("/following")).followers), [bob.name]);
    assert.deepEqual((await alice.get("/following")).following, []);
    const page = await bob.get(`/players/${alice.name}`);
    assert.deepEqual([page.following, page.followers], [true, 1]);
    const [one, two] = [await write(alice, "From Alice"), await write(carol, "From Carol")];
    const feed = async () => (await bob.get("/posts?following=1")).map((post) => post.id);
    assert.deepEqual(await feed(), [one]);
    assert.ok((await bob.get("/posts")).some((post) => post.id === two));
    const { notifications } = await bob.get("/notifications");
    assert.deepEqual([notifications[0].kind, notifications[0].data.title], ["post", "From Alice"]);
    assert.equal((await alice.get("/notifications")).notifications.length, 1);
    assert.equal((await carol.get("/notifications")).notifications.length, 0);
    await bob.delete(`/following/${alice.name}`);
    assert.deepEqual(await feed(), []);
});

test("votes", async () => {
    const [alice, bob, carol] = await people(3);
    const id = await write(alice, "Vote for me");
    const path = `/posts/${id}`;
    const vote = (person, value, status) => person.put(`${path}/vote`, { value }, { status });
    const state = async (person) => {
        const { post } = await person.get(path);
        return [post.score, post.vote];
    };
    assert.deepEqual(await state(alice), [1, 1]);
    assert.deepEqual(await vote(bob, 1), { score: 2, vote: 1 });
    await vote(bob, 1);
    assert.deepEqual(await state(bob), [2, 1]);
    await vote(bob, -1);
    await vote(carol, -1);
    assert.deepEqual(await state(carol), [-1, -1]);
    await vote(bob, 0);
    assert.deepEqual(await state(bob), [0, 0]);
    for (const wrong of [2, "1", null, 0.5]) await vote(bob, wrong, 400);
    // The own vote isn't karma.
    await vote(carol, 1);
    assert.equal((await bob.get(`/players/${alice.id}`)).karma, 1);
});

test("the order of posts", async () => {
    const [alice, bob, carol] = await people(3);
    const ids = {};
    for (const name of ["old", "liked", "disliked", "fresh"]) ids[name] = await write(alice, name);
    for (const person of [bob, carol]) {
        await person.put(`/posts/${ids.old}/vote`, { value: 1 });
        await person.put(`/posts/${ids.disliked}/vote`, { value: -1 });
    }
    await bob.put(`/posts/${ids.liked}/vote`, { value: 1 });
    // Three days are worth more than one vote.
    await server.sql(
        "UPDATE posts SET at = at - ?1, hot = hot - ?1 / 45000.0 WHERE id = ?2",
        3 * DAY,
        ids.old,
    );
    const order = async (query) =>
        (await bob.get(`/posts?author=${alice.name}&${query}`)).map((post) => post.title);
    assert.deepEqual(await order(""), ["liked", "fresh", "disliked", "old"]);
    assert.deepEqual(await order("sort=new"), ["fresh", "disliked", "liked", "old"]);
    assert.deepEqual(await order("sort=top"), ["old", "liked", "fresh", "disliked"]);
    assert.ok(!(await order("sort=top&period=day")).includes("old"));
    await bob.get("/posts?sort=constructor", { status: 400 });
    assert.deepEqual(await order("page=1"), []);
});

test("comments and answers", async () => {
    const [alice, bob, carol] = await people(3);
    const id = await write(alice, "Discuss", { text: "<b>Hello</b>" });
    const path = `/posts/${id}`;
    const say = async (person, text, parent) =>
        (await person.post(`${path}/comments`, { text, ...(parent ? { parent } : {}) })).id;
    const first = await say(bob, "First");
    const better = await say(carol, "Better");
    const answer = await say(alice, "Answer", first);
    await alice.put(`/comments/${better}/vote`, { value: 1 });
    await carol.put(`/comments/${first}/vote`, { value: -1 });
    const comments = async (person = alice) => (await person.get(path)).comments;
    let rows = await comments();
    assert.deepEqual(rows.map((row) => row.text), ["Better", "Answer", "First"]);
    assert.deepEqual(rows.map((row) => [row.parent, row.score]), [[null, 2], [first, 1], [null, 0]]);
    assert.equal(rows[0].vote, 1);
    const latest = async (person) => (await person.get("/notifications")).notifications[0].kind;
    assert.deepEqual([await latest(alice), await latest(bob)], ["comment", "answer"]);

    await bob.patch(`/comments/${first}`, { text: "First!" });
    await bob.patch(`/comments/${answer}`, { text: "Not mine" }, { status: 404 });
    await bob.delete(`/comments/${answer}`);
    rows = new Map((await comments()).map((row) => [row.id, row]));
    assert.deepEqual([rows.get(first).text, rows.get(answer).text], ["First!", "Answer"]);
    assert.ok(rows.get(first).edited_at);
    // The answers stay, below a gap.
    await bob.delete(`/comments/${first}`);
    rows = new Map((await comments()).map((row) => [row.id, row]));
    const { gone, text, player } = rows.get(first);
    assert.deepEqual([gone, text, player, rows.size], [true, "", null, 3]);
    assert.equal((await alice.get("/posts?sort=new"))[0].comments, 2);
    await say(bob, "No", 999999).then(assert.fail, () => {});
    // The same when the whole account goes.
    await alice.post("/account/delete", { key: alice.key, username: alice.name }, {});
    await bob.get(path, { status: 404 });
    const other = await write(carol, "Stays");
    const theirs = (await bob.post(`/posts/${other}/comments`, { text: "Private things" })).id;
    await carol.post(`/posts/${other}/comments`, { text: "Yes", parent: theirs });
    await bob.post("/account/delete", { key: bob.key, username: bob.name });
    const left = (await carol.get(`/posts/${other}`)).comments;
    assert.deepEqual(left.map((row) => [row.gone, row.text]).sort(), [[false, "Yes"], [true, ""]]);
    assert.equal((await server.sql("SELECT * FROM comments WHERE text = 'Private things'")).length, 0);
});

test("answers don't go deeper without an end", async () => {
    const alice = await server.person();
    const id = await write(alice, "Deep");
    let parent;
    for (let n = 0; n < 12; n++) {
        const body = { text: `${n}`, ...(parent ? { parent } : {}) };
        parent = (await alice.post(`/posts/${id}/comments`, body)).id;
    }
    const { comments } = await alice.get(`/posts/${id}`);
    const by = new Map(comments.map((row) => [row.id, row]));
    const depth = (row) => (row.parent ? 1 + depth(by.get(row.parent)) : 0);
    assert.equal(Math.max(...comments.map(depth)), 8);
    assert.equal(comments.length, 12);
});

test("the author changes and deletes a post", async () => {
    const [alice, bob] = await people(2);
    await alice.post("/posts", { title: " " }, { status: 400 });
    await alice.post("/posts", { title: "x".repeat(201) }, { status: 400 });
    const id = await write(alice, "Title", { text: "Old" });
    await bob.patch(`/posts/${id}`, { text: "New" }, { status: 404 });
    await alice.patch(`/posts/${id}`, { text: "New" });
    const { post } = await bob.get(`/posts/${id}`);
    assert.deepEqual([post.title, post.text, !!post.edited_at], ["Title", "New", true]);
    await bob.delete(`/posts/${id}`);
    await bob.get(`/posts/${id}`);
    await alice.delete(`/posts/${id}`);
    await alice.get(`/posts/${id}`, { status: 404 });
});

test("photos and games of posts", async () => {
    const [alice, bob] = await people(2);
    await alice.sync([event()]);
    const headers = { "content-type": "image/webp" };
    const { id: image } = await alice.post("/images", webp(640, 480, 900), { headers });
    await bob.post("/posts", { title: "Mine", image }, { status: 404 });
    await bob.post("/posts", { title: "?", game: "org.example.unknown" }, { status: 404 });
    const id = await write(alice, "Look", { image, game: GAME });
    await alice.post("/posts", { title: "Again", image }, { status: 404 });
    const { post } = await bob.get(`/posts/${id}`);
    assert.deepEqual(post.image, { id: image, width: 640, height: 480 });
    assert.equal(post.game.id, GAME);
    assert.deepEqual((await bob.get(`/posts?game=${GAME}`)).map((row) => row.id), [id]);
    const see = (person, status) =>
        server.raw("GET", `/v1/images/${image}`, {
            headers: { authorization: `Bearer ${person.token}` },
            status,
        });
    await see(bob);
    await alice.delete(`/posts/${id}`);
    await see(alice, 404);
});

test("blocking", async () => {
    const [alice, bob, carol] = await people(3);
    await bob.put(`/following/${alice.name}`);
    const id = await write(alice, "Hello");
    const theirs = await write(carol, "Meeting");
    const { id: comment } = await alice.post(`/posts/${theirs}/comments`, { text: "Hi" });
    await alice.put(`/blocked/${bob.name}`);
    const hidden = { status: 404 };
    await bob.get(`/players/${alice.name}`, hidden);
    await bob.get(`/players/${alice.id}/games`, hidden);
    await bob.put(`/following/${alice.name}`, {}, hidden);
    await bob.get(`/posts/${id}`, hidden);
    await bob.put(`/posts/${id}/vote`, { value: -1 }, hidden);
    await bob.post(`/posts/${id}/comments`, { text: "Why?" }, hidden);
    await bob.put(`/comments/${comment}/vote`, { value: -1 }, hidden);
    assert.ok(!(await bob.get("/posts")).some((post) => post.id === id));
    const [row] = (await bob.get(`/posts/${theirs}`)).comments;
    assert.deepEqual([row.gone, row.text, row.player], [true, "", null]);
    assert.deepEqual((await bob.get("/following")).following, []);
    assert.deepEqual(await bob.get(`/players?q=${alice.name}`), []);
    assert.deepEqual(names((await alice.get("/following")).blocked), [bob.name]);
    await alice.delete(`/blocked/${bob.name}`);
    await bob.get(`/players/${alice.name}`);
});
