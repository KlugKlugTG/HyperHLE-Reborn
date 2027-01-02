import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { copyDatabases, start } from "../scripts/self-host.mjs";
import { Server, event } from "./harness.mjs";

const data = mkdtempSync(join(tmpdir(), "self-host-"));
after(() => rmSync(data, { recursive: true }));
const open = async () => {
    const { mf, turn } = await start({ data, port: 0 });
    const databases = [await mf.getD1Database("DB"), await mf.getD1Database("IMAGES_DB")];
    return { server: new Server(mf, ...databases), turn };
};

test("everything is still there after a new start", async () => {
    let { server, turn } = await open();
    const person = await server.person();
    await person.sync([event(), event("session", { value: 60 })]);
    await turn();
    await server.sql("INSERT INTO usage (day, rows_read) VALUES (date('now'), 99000000) ON CONFLICT DO UPDATE SET rows_read = 99000000");
    assert.equal(copyDatabases(data, "2027-01-01"), true);
    assert.equal(copyDatabases(data, "2027-01-01"), false);
    await server.stop();
    assert.equal(statSync(join(data, "secret-key")).mode & 0o777, 0o600);
    assert.equal(readdirSync(join(data, "copies", "2027-01-01")).length, 3);

    ({ server } = await open());
    const query = "SELECT achievements, seconds FROM users WHERE id = ?";
    assert.deepEqual(await server.sql(query, person.id), [{ achievements: 1, seconds: 60 }]);
    const health = await (await server.mf.dispatchFetch("https://example.test/v1/health")).json();
    assert.equal(health.ok, true);
    // Far beyond the free plan, but nothing is refused here.
    const answer = await server.mf.dispatchFetch("https://example.test/v1/statistics", {
        headers: { "cf-connecting-ip": "10.0.0.1" },
    });
    assert.equal(answer.status, 401);
    await server.stop();
});

test("only the newest copies are kept", () => {
    for (let day = 10; day < 20; day++) copyDatabases(data, `2027-01-${day}`);
    assert.equal(readdirSync(join(data, "copies")).length, 7);
    assert.equal(readdirSync(join(data, "copies")).sort()[0], "2027-01-13");
});
