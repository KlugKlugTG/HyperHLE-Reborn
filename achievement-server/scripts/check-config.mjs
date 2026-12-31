// Looks for mistakes in wrangler.jsonc before something is published.
//   node scripts/check-config.mjs [--remote]
// With --remote, it also asks Cloudflare which secrets are set.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { unstable_readConfig as readConfig } from "wrangler";
import { root } from "./lib.mjs";

const config = readConfig({ config: fileURLToPath(new URL("wrangler.jsonc", root)) });
const web = readConfig({ config: fileURLToPath(new URL("web/wrangler.jsonc", root)) });
const { vars } = config;
const problems = [];
const notes = [];
const need = (fine, text) => fine || problems.push(text);

for (const database of config.d1_databases) {
    need(
        !/^0{8}-/.test(database.database_id ?? "00000000-"),
        `${database.binding}: enter the database_id from "npx wrangler d1 create ${database.database_name}"`,
    );
}
need(/^https:\/\/[^/]+$/.test(vars.PUBLIC_URL), 'PUBLIC_URL: "https://…" without "/" at the end');
need(/^\d*$/.test(vars.OWNER_GITHUB_ID), "OWNER_GITHUB_ID: only the number, not the name");
need(/^[\d,\s]*$/.test(vars.ADMIN_GITHUB_IDS), "ADMIN_GITHUB_IDS: only numbers and commas");
need(
    !vars.BACKUP_REPOSITORY || /^[\w.-]+\/[\w.-]+$/.test(vars.BACKUP_REPOSITORY),
    "BACKUP_REPOSITORY: name/repository",
);
need(web.services[0].service === config.name, "web/wrangler.jsonc: the service has another name");
need(!config.workers_dev, "workers_dev must be false: only the website may reach the server");
if (!vars.OWNER_GITHUB_ID) notes.push("OWNER_GITHUB_ID is empty: nobody can be the owner yet.");
if (!vars.GITHUB_CLIENT_ID) {
    notes.push("GITHUB_CLIENT_ID is empty: without it, nobody gets the role of the owner.");
}
if (!vars.BACKUP_REPOSITORY) notes.push("BACKUP_REPOSITORY is empty: there are no backups.");
if (config.r2_buckets?.length) {
    notes.push("R2 is on. Cloudflare charges for what goes beyond its free part.");
}

// Secrets don't belong into files that are published.
for (const file of ["wrangler.jsonc", "web/wrangler.jsonc"]) {
    const text = readFileSync(new URL(file, root), "utf8");
    need(!/github_pat_|gh[pousr]_\w{20}|_KEY"|_TOKEN"|_SECRET"/.test(text), `${file} has a secret`);
}

if (process.argv.includes("--remote")) {
    const output = execFileSync("npx", ["wrangler", "secret", "list", "--format", "json"], {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "inherit"],
    });
    const set = new Set(JSON.parse(output).map((secret) => secret.name));
    need(set.has("SECRET_KEY"), 'SECRET_KEY: "npx wrangler secret put SECRET_KEY"');
    if (vars.GITHUB_CLIENT_ID) need(set.has("GITHUB_CLIENT_SECRET"), "GITHUB_CLIENT_SECRET isn't set");
    if (vars.BACKUP_REPOSITORY) {
        for (const name of ["BACKUP_KEY", "BACKUP_TOKEN"]) need(set.has(name), `${name} isn't set`);
    }
}
for (const note of notes) console.log(`Note: ${note}`);
for (const problem of problems) console.error(`Problem: ${problem}`);
if (problems.length) process.exit(1);
console.log("The configuration looks fine.");
