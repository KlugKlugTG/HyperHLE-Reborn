// The check for the community's database refuses what the server would refuse.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { GAME, gameFile } from "./harness.mjs";

const script = fileURLToPath(new URL("../scripts/check-database.mjs", import.meta.url));
const directories = [];
after(() => directories.forEach((directory) => rmSync(directory, { recursive: true })));

function check(files) {
    const parts = [script];
    if (files) {
        const directory = mkdtempSync(join(tmpdir(), "hyperhle-"));
        directories.push(directory);
        for (const [name, content] of Object.entries(files)) {
            writeFileSync(join(directory, name), content);
        }
        parts.push(directory);
    }
    const { status, stdout, stderr } = spawnSync("node", parts, { encoding: "utf8" });
    return { status, output: stdout + stderr };
}

test("the files in the repository are fine", () => {
    const { status, output } = check();
    assert.equal(status, 0, output);
});

test("mistakes are found", () => {
    const text = JSON.stringify(gameFile());
    const changed = (change) => {
        const data = gameFile();
        change(data, data.services.game_center.achievements);
        return JSON.stringify(data);
    };
    assert.equal(check({ [`${GAME}.json`]: text }).status, 0);
    for (const [name, content, expected] of [
        [`${GAME}.json`, text.slice(1), "JSON"],
        [`${GAME}.json`, text.replace("{", '{"name":"Other",'), "twice"],
        ["other.json", text, "the name must be"],
        ["readme.txt", text, "only .json"],
        [`${GAME}.json`, changed((data) => (data.extra = 1)), '"extra" isn\'t known'],
        [`${GAME}.json`, changed((_, all) => delete all[0].provenance), 'needs "provenance"'],
        [`${GAME}.json`, changed((_, all) => all.push(all[0])), "the same id"],
        [`${GAME}.json`, changed((_, all) => (all[0].points = -1)), "too small"],
    ]) {
        const { status, output } = check({ [name]: content });
        assert.equal(status, 1, name);
        assert.ok(output.includes(expected), output);
    }
});
