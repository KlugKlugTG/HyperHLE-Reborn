import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { GAME, event, start } from "./harness.mjs";

let server;
before(async () => {
    server = await start();
    await server.open();
});
after(() => server.stop());

const names = (rows) => rows.map((row) => row.player.username);

test("who sees what", async () => {
    const [alice, bob] = [await server.person(), await server.person()];
    await alice.sync([event(), event("session")]);
    const path = `/players/${alice.name}`;
    const sections = ["achievements", "statistics"];
    const shown = async (person, list = sections) => {
        const page = await person.get(path);
        return list.filter((name) => name in page);
    };
    const set = (level, ...list) =>
        alice.patch("/account", { privacy: Object.fromEntries(list.map((name) => [name, level])) });
    // Nothing without signing in, whatever the settings are.
    await server.call("GET", path, undefined, { status: 401 });
    assert.deepEqual(await shown(bob), sections);
    await alice.post("/presence", { game: GAME });
    assert.equal((await bob.get(path)).game.id, GAME);
    await alice.patch("/account", { invisible: true });
    assert.deepEqual(await shown(bob, ["online", "game"]), []);
    await alice.patch("/account", { invisible: false });
    await set("private", "presence");
    assert.deepEqual(await shown(bob, ["online", "game"]), []);
    await set("private", ...sections);
    assert.deepEqual(await shown(bob, [...sections, "points"]), []);
    for (const part of ["/games", `/achievements?game=${GAME}`, "/scores", "/compare"]) {
        await alice.get(path + part);
        await bob.get(path + part, { status: 403 });
    }
    assert.deepEqual(await shown(alice), sections);
    await set("private", "profile");
    assert.ok((await bob.get(path)).private);
    assert.deepEqual(await shown(bob, ["bio", "points", "followers", "achievements"]), []);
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
