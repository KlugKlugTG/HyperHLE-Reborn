import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { after, before, test } from "node:test";
import { DAY, FIRST, GAME, SECRET, event, gameFile, now, start } from "./harness.mjs";

let server, admin;
before(async () => {
    server = await start();
    await server.open();
    admin = await server.staff("administrator");
    await admin.put("/admin/metadata", { data: gameFile() });
});
after(() => server.stop());
const everyoneIsOld = () => server.sql("UPDATE users SET created_at = ?", now() - 900 * DAY);

test("two devices", async () => {
    const alice = await server.person();
    const time = now();
    // JSON.stringify would lose the last digit.
    const large = event("score", { subject: "s" });
    const first = [event("progress", { value: 30, at: time - 50 }), large, event("session", { value: 9 })];
    const text = JSON.stringify({ cursor: 0, events: first });
    const at = text.indexOf('"value":10');
    const body = `${text.slice(0, at)}"value":9007199254740993${text.slice(at + 10)}`;
    const answer = await alice.post("/sync", body);
    assert.deepEqual(answer.accepted, first.map((e) => e.uuid));
    assert.deepEqual(answer.events, []);
    // The answer got lost: nothing counts twice.
    assert.deepEqual((await alice.post("/sync", body)).accepted, answer.accepted);
    const second = JSON.stringify({
        cursor: 0,
        events: [event("progress", { at: time - 20 }), event("score", { subject: "f", value: 59.25 })],
    });
    const whole = event("score", { subject: "f", value: 1 });
    const headers = { authorization: `Bearer ${alice.token}` };
    const raw = await server.raw("POST", "/v1/sync", {
        body: second.replace("]}", `,${JSON.stringify(whole).replace('"value":1,', '"value":60.0,')}]}`),
        headers,
    });
    // Integers stay exact, and fractions stay fractions.
    const received = await raw.text();
    assert.match(received, /"value":9007199254740993,/);
    const events = JSON.parse(received).events;
    assert.deepEqual(events.map((e) => e.uuid), first.map((e) => e.uuid));
    assert.deepEqual(events[0], first[0]);
    const everything = await server.raw("POST", "/v1/sync", {
        body: { cursor: 0, events: [] },
        headers,
    });
    assert.match(await everything.text(), /"value":59.25,.*"value":60.0,/);
    const { cursor } = JSON.parse(received);
    const rest = await alice.sync([], cursor);
    assert.deepEqual([rest.events, rest.more], [[], false]);
    // Other members don't get them.
    assert.deepEqual((await (await server.person()).sync()).events, []);
    const shown = (await alice.achievements()).get(FIRST);
    assert.deepEqual([shown.percent, shown.unlocked_at], [100, time - 20]);
});

test("titles and points from the files of a game", async () => {
    const [alice, bob] = [await server.person(), await server.person()];
    const game = "com.example.catalogue";
    const path = `/games/${game}/catalogue`;
    const catalogue = (title, points) => ({
        name: title,
        achievements: [
            {
                provider: "game_center",
                id: "one",
                title,
                locked_text: "",
                unlocked_text: "",
                points,
                hidden: false,
            },
        ],
        leaderboards: [{ provider: "game_center", id: "best", title, lowest_first: false }],
    });
    await alice.sync([event("progress", { game, subject: "one", value: 100 })]);
    const shown = async () => {
        const data = await alice.get(`/games/${game}`);
        return [data.name, data.achievements.map((one) => [one.id, one.title, one.points])];
    };
    // Not someone who doesn't have the game.
    assert.deepEqual(await bob.post(path, catalogue("Wrong", 5)), { accepted: false });
    await alice.post(path, catalogue("Many", 1001), { status: 400 });
    assert.deepEqual(await alice.post(path, catalogue("First", 50)), { accepted: true });
    assert.deepEqual(await shown(), ["First", [["one", "First", 50]]]);
    // What is there stays.
    await alice.post(path, catalogue("Other", 900));
    assert.deepEqual(await shown(), ["First", [["one", "First", 50]]]);
});

test("names from the players' devices", async () => {
    const [alice, bob] = [await server.person(), await server.person()];
    const game = "com.example.unknown";
    const path = `/games/${game}/names`;
    const entry = { provider: "game_center", id: "one", locked_text: "", unlocked_text: "Did it" };
    const names = (title, name) => ({
        name,
        achievements: [{ ...entry, title, hidden: false }, { ...entry, id: "two", title, hidden: false }],
        leaderboards: [],
    });
    await alice.sync([event("progress", { game, subject: "one", value: 100 })]);
    const shown = async () => {
        const data = await alice.get(`/games/${game}`);
        return [data.name, data.achievements.map((one) => [one.id, one.title])];
    };
    assert.deepEqual(await shown(), [game, [["one", ""]]]);
    // Not someone who doesn't have the game.
    assert.deepEqual(await bob.post(path, names("Wrong", "Wrong")), { accepted: false });
    assert.deepEqual(await alice.post(path, names("First", "The Game")), { accepted: true });
    assert.deepEqual(await shown(), ["The Game", [["one", "First"]]]);
    // What is there stays.
    await alice.post(path, names("Other", "Other"));
    assert.deepEqual(await shown(), ["The Game", [["one", "First"]]]);
    await alice.post(path, names("x".repeat(201), "Other"), { status: 400 });
    // Known games get their name from the list.
    const known = "com.imangi.templerun";
    await alice.sync([event("session", { game: known, subject: "", value: 60 })]);
    await server.cron(1);
    assert.equal((await alice.get(`/games/${known}`)).name, "Temple Run");
});

test("pages", async () => {
    const alice = await server.person();
    const events = Array.from({ length: 201 }, (_, n) => event("session", { value: n }));
    await alice.sync(events, 0, { status: 400 });
    await alice.sync(events.slice(0, 200));
    await alice.sync(events.slice(200));
    const answer = await alice.sync();
    assert.equal(answer.events.length, 200);
    assert.ok(answer.more);
    const rest = await alice.sync([], answer.cursor);
    assert.deepEqual(rest.events.map((e) => e.value), [200]);
    assert.ok(!rest.more);
});

test("impossible events are refused", async () => {
    const alice = await server.person();
    const bad = [
        event("progress", { value: 100.5 }),
        event("progress", { value: -1 }),
        event("progress", { value: null }),
        event("progress", { at: now() + 3600 }),
        event("progress", { at: 0 }),
        event("score", { value: 2 ** 63 }),
        event("score", { value: null }),
        event("score", { value: 1.5e300 }),
        event("session", { value: 10 ** 9 }),
        event("progress", { subject: "" }),
    ];
    const answer = await alice.sync([...bad, event()]);
    assert.equal(answer.accepted.length, 1);
    assert.deepEqual(answer.rejected.map((e) => e.uuid), bad.map((e) => e.uuid));
    for (const wrong of [
        { kind: "gift" },
        { provider: "steam" },
        { game: "a/b" },
        { game: "a\0b" },
        { uuid: "1" },
        { value: "100" },
        { value: [1] },
        { more: 1 },
        { subject: "x".repeat(201) },
        { subject: "a\0b" },
        { assisted: 1 },
    ]) {
        await alice.sync([event("progress", wrong)], 0, { status: 400 });
    }
    for (const text of ['{"cursor":0,"events":[NaN]}', "", "[]", "null", '{"cursor":-1,"events":[]}']) {
        await alice.post("/sync", text, { status: 400 });
    }
    // Too large for a number: JavaScript makes "Infinity" of it.
    const text = JSON.stringify({ cursor: 0, events: [event()] }).replace('"value":100', '"value":1e999');
    await alice.post("/sync", text, { status: 400 });
});

test("a reset, whatever comes first", async () => {
    const time = now();
    const events = [
        event("progress", { at: time - 500 }),
        event("progress", { value: 30, at: time - 300 }),
        event("progress", { at: time - 100 }),
        event("progress", { subject: SECRET, at: time - 500 }),
        event("reset", { at: time - 400 }),
    ];
    for (const order of [
        [0, 1, 2, 3, 4],
        [4, 3, 2, 1, 0],
        [2, 0, 4, 1, 3],
    ]) {
        const alice = await server.person();
        for (const index of order) await alice.sync([{ ...events[index], uuid: randomUUID() }]);
        const rows = [...(await alice.achievements()).values()].filter((row) => row.percent);
        assert.deepEqual(rows.map((row) => [row.id, row.unlocked_at]), [[FIRST, time - 100]]);
        // All at once.
        const bob = await server.person();
        await bob.sync(order.map((index) => ({ ...events[index], uuid: randomUUID() })));
        const unlocked = [...(await bob.achievements()).values()].filter((row) => row.percent);
        assert.deepEqual(unlocked.map((row) => [row.id, row.unlocked_at]), [[FIRST, time - 100]]);
    }
});

test("how much is trusted", async () => {
    const status = async (person, id) => (await person.achievements()).get(id).status;
    const alice = await server.person();
    await alice.sync([event("progress", { at: now() - DAY })]);
    assert.equal(await status(alice, FIRST), "imported");
    await server.sql("UPDATE users SET created_at = ? WHERE id = ?", now() - 9 * DAY, alice.id);
    await alice.sync([event("progress", { subject: SECRET, at: now() - DAY })]);
    assert.equal(await status(alice, SECRET), "offline");
    const bob = await server.person();
    await bob.sync([event()]);
    assert.equal(await status(bob, FIRST), "synchronized");
    await bob.post("/presence", { game: GAME });
    await bob.sync([
        event("progress", { subject: SECRET }),
        event("progress", { subject: "unknown" }),
    ]);
    assert.equal(await status(bob, SECRET), "validated");
    assert.equal(await status(bob, "unknown"), "synchronized");
    assert.equal(await status(bob, FIRST), "synchronized");
    const carol = await server.person();
    await carol.post("/presence", { game: GAME });
    await carol.sync([event("progress", { assisted: true })]);
    assert.equal(await status(carol, FIRST), "synchronized");
    assert.equal((await carol.get(`/players/${carol.id}`)).points, 0);
});

test("points and completion", async () => {
    const alice = await server.person();
    await alice.sync([event(), event("session", { value: 600 })]);
    let page = await alice.get(`/players/${alice.id}`);
    assert.deepEqual([page.points, page.achievements.average_percent], [10, 50]);
    await alice.sync([
        event("progress", { subject: SECRET }),
        event("progress", { subject: "not in the database" }),
    ]);
    page = await alice.get(`/players/${alice.id}`);
    const summary = page.achievements;
    assert.deepEqual([page.points, summary.unlocked, summary.completed_games], [35, 3, 1]);
    assert.equal(summary.average_percent, 100);
    assert.equal(page.statistics.seconds, 600);
    // The database has more points for it now.
    const data = gameFile();
    data.services.game_center.achievements[0].points = 20;
    await admin.put("/admin/metadata", { data });
    assert.equal((await alice.get(`/players/${alice.id}`)).points, 45);
    await admin.put("/admin/metadata", { data: gameFile() });
});

test("many at once", async () => {
    const alice = await server.person();
    const many = Array.from({ length: 40 }, (_, n) => event("progress", { subject: `a${n}` }));
    await alice.sync(many);
    assert.equal((await alice.get(`/players/${alice.id}`)).achievements.unlocked, 25);
});

test("secrets stay secret", async () => {
    const alice = await server.person();
    const bob = await server.person();
    await alice.sync([event("progress", { subject: SECRET })]);
    assert.equal((await alice.achievements()).get(SECRET).title, "Well Hidden");
    const shown = (await bob.achievements(alice.id)).get(SECRET);
    assert.ok(shown.secret);
    for (const path of [`/games/${GAME}`, `/players/${alice.id}`, `/players/${alice.id}/achievements?game=${GAME}`]) {
        assert.ok(!JSON.stringify(await bob.get(path)).includes("Well Hidden"), path);
    }
});

test("leaderboards", async () => {
    const board = `board/${randomUUID()}`;
    const people = [];
    for (let n = 0; n < 4; n++) people.push(await server.person());
    await everyoneIsOld();
    const score = (value, more) => event("score", { subject: board, value, ...more });
    await people[0].sync([5, 9, 7].map((value) => score(value, { at: now() - 60 })));
    await people[1].sync([score(9)]);
    await people[2].sync([score(11)]);
    await people[3].sync([score(12.5)]);
    const [alice, bob] = people;
    const path = `/games/${GAME}/leaderboards/game_center/${board}`;
    const page = await alice.get(path);
    assert.deepEqual(
        page.scores.map((row) => [row.rank, row.player.username, row.value]),
        [
            [1, people[3].name, "12.5"],
            [2, people[2].name, "11"],
            [3, alice.name, "9"],
            [3, bob.name, "9"],
        ],
    );
    assert.deepEqual([page.mine.rank, page.total], [3, 4]);
    await alice.put(`/following/${bob.id}`);
    assert.equal((await alice.get(`${path}?following=1`)).total, 2);
    // From long ago, and one that a cheat helped with.
    await bob.sync([score(100, { at: now() - 400 * DAY }), score(150, { assisted: true })]);
    assert.equal((await alice.get(`${path}?following=1`)).scores[0].value, "100");
    assert.equal((await alice.get(`${path}?following=1&period=season`)).scores[0].value, "9");
    for (const wrong of ["century", "constructor"]) {
        await alice.get(`${path}?period=${wrong}`, { status: 400 });
        await alice.get(`/rankings/${wrong}`, { status: 404 });
    }
    // Nobody saw these games running.
    assert.equal((await alice.get(`${path}?verified=1`)).total, 0);
    await server.sql("UPDATE leaderboards SET known = 1, lowest_first = 1 WHERE id = ?", board);
    await alice.post("/presence", { game: GAME });
    await alice.sync([score(3)]);
    const verified = (await alice.get(`${path}?verified=1`)).scores;
    assert.deepEqual(verified.map((row) => [row.value, row.status]), [["3", "validated"]]);
    await alice.get(`${path}x`, { status: 404 });
    // Blocked members and private ones aren't there.
    await people[2].put(`/blocked/${alice.id}`);
    await people[3].patch("/account", { privacy: { achievements: "private" } });
    const names = (await alice.get(path)).scores.map((row) => row.player.username);
    assert.deepEqual(names.sort(), [alice.name, bob.name].sort());
});

test("odd scores wait for a person", async () => {
    const board = randomUUID();
    const path = `/games/${GAME}/leaderboards/game_center/${board}`;
    const score = (value) => event("score", { subject: board, value });
    for (let n = 0; n < 4; n++) await (await server.person()).sync([score(100 + n)]);
    const cheater = await server.person();
    await cheater.sync([score(10 ** 9), score(105)]);
    assert.equal((await cheater.get(path)).mine.value, "105");
    await server.sql("UPDATE leaderboards SET max_value = 1000 WHERE id = ?", board);
    await cheater.sync([score(1001)]);
    assert.equal((await cheater.get(path)).mine.value, "105");
});

test("rankings and rarity", async () => {
    const game = "org.example.rare";
    const people = [];
    for (let n = 0; n < 10; n++) people.push(await server.person());
    for (const [index, person] of people.entries()) {
        const subjects = index ? ["easy"] : ["easy", "hard"];
        await person.sync(subjects.map((subject) => event("progress", { game, subject })));
    }
    const page = await people[1].get(`/games/${game}`);
    assert.equal(page.players, 10);
    const rarity = Object.fromEntries(page.achievements.map((row) => [row.id, row.rarity]));
    assert.deepEqual(rarity, { easy: 1, hard: 0.1 });
    const [first] = people;
    const { rarest, rare } = (await people[1].get(`/players/${first.id}`)).achievements;
    assert.deepEqual([rarest[0].id, rare], ["hard", 1]);
    assert.equal((await first.get("/rankings/rare")).mine.value, 1);
    assert.equal((await people[1].get("/rankings/rare")).mine, null);
    for (const kind of ["points", "achievements", "completed", "playtime"]) {
        await first.get(`/rankings/${kind}`);
        await first.get(`/rankings/${kind}?following=1`);
    }
    for (const period of ["day", "week", "month", "season"]) {
        const { mine } = await first.get(`/rankings/achievements?period=${period}`);
        assert.equal(mine.value, 2);
        for (const kind of ["playtime", "rare", "points"]) {
            await first.get(`/rankings/${kind}?period=${period}`);
        }
    }
    await first.get("/rankings/completed?period=day", { status: 400 });
    await first.get("/rankings/money", { status: 404 });
    const statistics = await first.get("/statistics");
    assert.ok(statistics.players >= 10 && statistics.active_day >= 10);
    // Someone who leaves doesn't count anymore.
    const [, , last] = people;
    await last.post("/account/delete", { key: last.key, username: last.name });
    assert.equal((await first.get(`/games/${game}`)).players, 9);
});

test("the achievement database", async () => {
    const data = await server.call("GET", `/metadata/${GAME}`);
    const { achievements } = gameFile().services.game_center;
    assert.deepEqual(data.services.game_center.achievements, achievements);
    await server.call("GET", "/metadata/org.example.unknown", undefined, { status: 404 });
    const twice = gameFile();
    twice.services.game_center.achievements.push(achievements[0]);
    for (const wrong of [
        { schema: 2 },
        { game: "../../etc/passwd" },
        { services: {} },
        { services: { steam: {} } },
        { services: { game_center: { achievements: [{ id: "a", title: "A" }] } } },
        { more: 1 },
        twice,
    ]) {
        await admin.put("/admin/metadata", { data: { ...gameFile(), ...wrong } }, { status: 400 });
    }
});

test("signs of life and news", async () => {
    const alice = await server.person();
    const bob = await server.person();
    const first = await alice.post("/presence", {});
    assert.deepEqual([first.notification, first.notifications, first.poll], [0, [], 60]);
    await bob.put(`/following/${alice.id}`);
    const { notification, notifications, unread } = await alice.post("/presence", {
        game: GAME,
        notification: 0,
    });
    assert.equal(notifications[0].kind, "follower");
    assert.equal(notifications[0].data.player.username, bob.name);
    assert.equal(unread.notifications, 1);
    assert.deepEqual((await alice.post("/presence", { notification })).notifications, []);
    // A new device doesn't show the past.
    assert.deepEqual((await alice.post("/presence", {})).notifications, []);
    await alice.post("/presence", { game: "a b" }, { status: 400 });
});

test("counting only what has changed gives the same numbers", async () => {
    const game = "org.example.counted";
    const players = async () =>
        (await server.sql("SELECT players FROM games WHERE id = ?", game))[0].players;
    const one = await server.person();
    const two = await server.person();
    // Each kind of event can be the first one of a player.
    await one.sync([event("score", { game })]);
    assert.equal(await players(), 0);
    await one.sync([event("session", { game, value: 60 })]);
    await two.sync([event("progress", { game, subject: "a" })]);
    assert.equal(await players(), 2);
    await one.sync([event("session", { game, value: 30 }), event("score", { game })]);
    await two.sync([event("session", { game, value: 5 })]);
    assert.equal(await players(), 2);
    const [first] = await server.sql("SELECT seconds FROM users WHERE id = ?", one.id);
    assert.equal(first.seconds, 90);
    const unlocked = "SELECT unlocked FROM definitions WHERE game = ? AND id = 'a'";
    assert.equal((await server.sql(unlocked, game))[0].unlocked, 1);
    await two.sync([event("reset", { game, subject: "", value: null, at: now() + 1 })]);
    assert.equal((await server.sql(unlocked, game))[0].unlocked, 0);
    assert.equal(await players(), 2);
});

test("asking for news reads only the news", async () => {
    const plan = await server.sql(
        "EXPLAIN QUERY PLAN SELECT * FROM events WHERE user_id = 'x' AND seq > 5 ORDER BY seq LIMIT 9",
    );
    assert.match(plan.map((row) => row.detail).join(), /events_user \(user_id=\? AND seq>\?\)/);
    assert.equal(plan.length, 1);
});

test("events are found without reading all others", async () => {
    const plan = await server.sql(
        `EXPLAIN QUERY PLAN SELECT e.seq FROM json_each('[]') j CROSS JOIN events e
             ON e.user_id = 'x' AND e.uuid = j.value ->> 'uuid'`,
    );
    assert.match(plan.map((row) => row.detail).join(), /user_id=\? AND uuid=\?/);
    const odd = await server.sql(
        "EXPLAIN QUERY PLAN SELECT count(*) FROM scores WHERE suspicion <> '' AND NOT removed",
    );
    assert.match(odd[0].detail, /scores_odd/);
});

test("sums stay right when unchanged results are skipped", async () => {
    const game = "org.example.sums";
    const [one, two] = [await server.person(), await server.person()];
    const unlock = (subject, more = {}) => event("progress", { game, subject, ...more });
    await one.sync([unlock("a"), event("session", { game, value: 50 })]);
    await one.sync([unlock("a"), unlock("b", { value: 40 }), event("session", { game, value: 7 })]);
    await two.sync([unlock("a")]);
    // The same with cheats: it doesn't count anymore.
    await two.sync([unlock("a", { assisted: true })]);
    await one.sync([unlock("b")]);
    const sums = () =>
        server.sql(
            `SELECT (SELECT json_group_array(unlocked) FROM (SELECT unlocked FROM definitions
                     WHERE game = ?1 ORDER BY id)) AS unlocked,
                 (SELECT achievements || ' ' || seconds FROM users WHERE id = ?2) AS one,
                 (SELECT achievements || ' ' || seconds FROM users WHERE id = ?3) AS two,
                 (SELECT players FROM games WHERE id = ?1) AS players`,
            game,
            one.id,
            two.id,
        );
    const expected = [{ unlocked: "[1,1]", one: "2 57", two: "0 0", players: 2 }];
    assert.deepEqual(await sums(), expected);
    // Sent twice, it counts once.
    const session = event("session", { game, value: 3 });
    await one.sync([session]);
    await one.sync([session]);
    assert.equal((await sums())[0].one, "2 60");
    await one.sync([event("reset", { game, subject: "", value: null, at: now() + 1 })]);
    assert.deepEqual((await sums())[0], { ...expected[0], unlocked: "[0,0]", one: "0 60" });
});

test("adding a step gives the same as the whole history", async () => {
    const game = "org.example.steps";
    const time = now();
    const values = [
        { value: 10.5 }, { value: 30 }, { value: 20 }, { value: 30, assisted: true },
        { value: 100 }, { value: 100 }, { value: 55 }, { value: 100, assisted: true },
    ];
    // Different orders and groups. Later than all before, older, and the same.
    for (let round = 0; round < 12; round++) {
        const person = await server.person();
        const events = values.slice(round % 3).map((value, n) =>
            event("progress", {
                game,
                subject: n % 4 === 3 ? "b" : "a",
                at: time - 400 + ((n * (round + 1)) % 9) * 40,
                ...value,
            }),
        );
        if (round % 4 === 3) events.splice(4, 0, event("reset", { game, at: time - 300 }));
        const size = (round % 3) + 1;
        for (let n = 0; n < events.length; n += size) await person.sync(events.slice(n, n + size));
        const state = () =>
            server.sql(
                `SELECT achievement, percent, unlocked_at, updated_at, assisted, suspicion
                 FROM progress WHERE user_id = ? ORDER BY achievement`,
                person.id,
            );
        const stepwise = await state();
        // An old event without meaning makes the server look at everything.
        await server.sql("DELETE FROM progress WHERE user_id = ?", person.id);
        for (const subject of ["a", "b"]) {
            await person.sync([event("progress", { game, subject, value: 0, at: time - 9000 })]);
        }
        const all = await state();
        const has = new Set(stepwise.map((row) => row.achievement));
        assert.deepEqual(all.filter((row) => has.has(row.achievement)), stepwise, `round ${round}`);
    }
});

test("small steps in one request are kept as one", async () => {
    const game = "org.example.small";
    const [one, two] = [await server.person(), await server.person()];
    const time = now() - 100;
    const step = (value, at, more = {}) =>
        event("progress", { game, subject: "a", value, at: time + at, ...more });
    const sent = [step(10, 0), step(20, 1), step(15, 2), step(30, 3), step(100, 4), step(100, 5)];
    sent.push(step(5, 0, { subject: "b" }), step(4, 1, { subject: "b" }));
    const answer = await one.sync(sent);
    assert.deepEqual(answer.accepted.sort(), sent.map(({ uuid }) => uuid).sort());
    const kept = async (person) =>
        (
            await server.sql(
                "SELECT subject, value FROM events WHERE user_id = ? ORDER BY subject, at",
                person.id,
            )
        ).map((row) => `${row.subject}${Number(row.value)}`);
    assert.deepEqual(await kept(one), ["a100", "a100", "b5", "b4"]);
    const state = (person) =>
        server.sql(
            `SELECT achievement, percent, unlocked_at, updated_at FROM progress
             WHERE user_id = ? ORDER BY achievement`,
            person.id,
        );
    // One by one, and again because an answer got lost: the same result.
    for (const each of sent) await two.sync([{ ...each, uuid: randomUUID() }]);
    assert.deepEqual(await state(one), await state(two));
    await one.sync(sent);
    assert.deepEqual(await state(one), await state(two));
});

test("the remembered list of games follows what is played", async () => {
    const game = "org.example.remembered";
    const person = await server.person();
    const mine = async () =>
        (await person.get(`/players/${person.id}/games`)).find((row) => row.id === game);
    await person.sync([event("session", { game, value: 50 })]);
    assert.deepEqual([(await mine()).seconds, (await mine()).unlocked], [50, 0]);
    await person.sync([event("progress", { game, subject: "a" }), event("session", { game, value: 7 })]);
    assert.deepEqual([(await mine()).seconds, (await mine()).unlocked], [57, 1]);
});

test("a step reads only its own achievement", async () => {
    const game = "org.example.many";
    const person = await server.person();
    const all = (value, at) =>
        Array.from({ length: 40 }, (_, n) =>
            event("progress", { game, subject: `a${n}`, value, at: now() - at }),
        );
    await person.sync(all(10, 90));
    await person.sync(all(20, 60));
    await server.sql(
        "UPDATE progress SET removed = 1, status = 'reviewed' WHERE user_id = ? AND achievement = 'a3'",
        person.id,
    );
    await person.sync(all(100, 30));
    const rows = await server.sql(
        "SELECT achievement, percent, removed, status FROM progress WHERE user_id = ?",
        person.id,
    );
    assert.equal(rows.length, 40);
    assert.ok(rows.every((row) => row.percent === 100));
    // What a moderator decided stays.
    assert.deepEqual(
        rows.filter((row) => row.removed).map((row) => [row.achievement, row.status]),
        [["a3", "reviewed"]],
    );
});
