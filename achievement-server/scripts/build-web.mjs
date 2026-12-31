// Puts the two libraries of the website into web/public/vendor/. Everything
// else there is used as it is.

import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { root } from "./lib.mjs";

const path = (name) => fileURLToPath(new URL(name, root));
mkdirSync(path("web/public/vendor"), { recursive: true });
await build({
    entryPoints: [path("web/src/kdf.js"), path("web/src/webp.js")],
    outdir: path("web/public/vendor"),
    bundle: true,
    format: "esm",
    minify: true,
    target: "es2022",
    legalComments: "eof",
    external: ["module", "fs", "path", "url"],
    logLevel: "warning",
});
copyFileSync(
    path("node_modules/@jsquash/webp/codec/enc/webp_enc.wasm"),
    path("web/public/vendor/webp.wasm"),
);
const license = (name) => readFileSync(path(`node_modules/${name}/LICENSE`), "utf8");
writeFileSync(
    path("web/public/vendor/LICENSES.txt"),
    `kdf.js contains @noble/hashes:

${license("@noble/hashes")}

webp.js and webp.wasm are from @jsquash/webp, which is made from Squoosh and
libwebp by Google:

${license("@jsquash/webp")}`,
);
