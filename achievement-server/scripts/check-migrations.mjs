// Updates must never remove what members have. This refuses migrations that
// could: they need a person who thinks about it, and a line that says so.
//   -- reviewed: why no data is lost

import { readFileSync, readdirSync } from "node:fs";
import { newDatabase, root } from "./lib.mjs";

let failed = false;
for (const directory of ["migrations", "image-migrations"]) {
    const files = readdirSync(new URL(`${directory}/`, root)).sort();
    for (const [index, file] of files.entries()) {
        const number = String(index + 1).padStart(4, "0");
        const text = readFileSync(new URL(`${directory}/${file}`, root), "utf8");
        // Triggers have statements inside that don't run now.
        const code = text.replace(/--.*$/gm, "").replace(/CREATE TRIGGER[\s\S]*?\bEND;/g, "");
        const dangerous = /\b(DROP\s+(TABLE|COLUMN)|DELETE\s+FROM|TRUNCATE|REPLACE\s+INTO)\b/i;
        if (!file.startsWith(`${number}_`)) {
            console.error(`${directory}/${file}: the next number is ${number}`);
            failed = true;
        }
        if (dangerous.test(code) && !/^-- reviewed: \S+/m.test(text)) {
            console.error(`${directory}/${file}: this can remove data (${code.match(dangerous)[0]})`);
            failed = true;
        }
    }
    newDatabase(":memory:", directory).close();
}
if (failed) process.exit(1);
console.log("The migrations are fine.");
