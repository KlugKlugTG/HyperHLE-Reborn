// Publishes everything in the right order: first the database, then the
// server, then the website. If something fails, it stops there, and what was
// there before goes on working.
//   npm run deploy

import { execFileSync } from "node:child_process";
import { root } from "./lib.mjs";

const run = (title, command, cwd = root) => {
    console.log(`\n== ${title}`);
    execFileSync(command[0], command.slice(1), { cwd, stdio: "inherit" });
};
const wrangler = (...parts) => ["npx", "wrangler", ...parts];

run("Configuration", ["node", "scripts/check-config.mjs", "--remote"]);
run("Migrations", ["node", "scripts/check-migrations.mjs"]);
run("Types", ["npx", "tsc"]);
run("Libraries of the website", ["node", "scripts/build-web.mjs"]);
// The way back, if a migration does something wrong: it is valid for 7 days.
run("Remember this moment of the database", wrangler("d1", "time-travel", "info", "DB"));
run("Database", wrangler("d1", "migrations", "apply", "DB", "--remote"));
run("Database for photos", wrangler("d1", "migrations", "apply", "IMAGES_DB", "--remote"));
run("Server", wrangler("deploy"));
run("Website", wrangler("pages", "deploy", "--branch", "main"), new URL("web/", root));
console.log("\nPublished. Open the website to see whether everything works.");
