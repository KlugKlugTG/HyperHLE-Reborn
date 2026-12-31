// The server and the website on this computer, at http://localhost:8788.
// What it stores is in .wrangler/ and has nothing to do with the real server.
//   npm run dev

import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { root } from "./lib.mjs";

const cwd = fileURLToPath(root);
execFileSync("node", ["scripts/build-web.mjs"], { cwd, stdio: "inherit" });
const secrets = new URL(".dev.vars", root);
if (!existsSync(secrets)) {
    writeFileSync(secrets, `SECRET_KEY=${randomBytes(32).toString("base64")}\n`, { mode: 0o600 });
    console.log("Made a .dev.vars with a random key.");
}
for (const name of ["DB", "IMAGES_DB"]) {
    execFileSync("npx", ["wrangler", "d1", "migrations", "apply", name, "--local"], {
        cwd,
        stdio: "inherit",
    });
}
const state = ["--persist-to", fileURLToPath(new URL(".wrangler/state", root))];
const children = [
    spawn("npx", ["wrangler", "dev", "--port", "8787", "--var", "PUBLIC_URL:http://localhost:8788", ...state], {
        cwd,
        stdio: "inherit",
    }),
    spawn("npx", ["wrangler", "pages", "dev", "--port", "8788"], {
        cwd: fileURLToPath(new URL("web/", root)),
        stdio: "inherit",
    }),
];
const stop = () => children.forEach((child) => child.kill());
for (const child of children) child.on("exit", stop);
process.on("SIGINT", stop);
