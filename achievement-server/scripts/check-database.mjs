// Checks the files of the community's database, achievement-database/games/,
// in the same way as the server does before it uses them.
//   node scripts/check-database.mjs [directory]
// This needs no "npm install", so that contributors can run it quickly.

import { readFileSync, readdirSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { checkMetadata } from "../src/schema.ts";

const database = new URL("../../achievement-database/", import.meta.url);
const directory = process.argv[2] ? pathToFileURL(`${process.argv[2]}/`) : new URL("games/", database);
const schema = JSON.parse(readFileSync(new URL("schema.json", database), "utf8"));

/** JSON.parse() takes the last of two entries with the same name, silently. */
function repeated(text) {
    const names = [];
    const parts = /"((?:[^"\\]|\\.)*)"(\s*:)?|[{}]/g;
    for (const [part, name, colon] of text.matchAll(parts)) {
        if (part === "{") names.push(new Set());
        else if (part === "}") names.pop();
        else if (colon && names.at(-1).has(name)) return name;
        else if (colon) names.at(-1).add(name);
    }
    return null;
}

function check(file) {
    const text = readFileSync(new URL(encodeURIComponent(file), directory), "utf8");
    if (!file.endsWith(".json")) return "only .json files belong here";
    let data;
    try {
        data = JSON.parse(text);
    } catch (error) {
        return error.message;
    }
    const problem = checkMetadata(data, schema);
    if (problem) return problem;
    const twice = repeated(text);
    if (twice) return `"${twice}" is there twice`;
    if (file !== `${data.game}.json`) return `the name must be ${data.game}.json`;
    if (text.length > 500_000) return "it is too large for the server";
    return null;
}

const files = readdirSync(directory);
let problems = 0;
for (const file of files) {
    const problem = check(file);
    if (!problem) continue;
    problems++;
    // This form makes GitHub show it next to the file.
    const isAction = process.env.GITHUB_ACTIONS && !process.argv[2];
    if (isAction) console.log(`::error file=achievement-database/games/${file}::${problem}`);
    console.error(`${file}: ${problem}`);
}
if (new Set(files.map((file) => file.toLowerCase())).size !== files.length) {
    console.error("Two files only differ in upper and lower case");
    problems++;
}
if (problems) process.exit(1);
console.log(`${files.length} games are fine.`);
