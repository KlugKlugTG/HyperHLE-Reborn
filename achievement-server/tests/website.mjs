// The website in a real browser, with the real server behind it.
//   npm run test:website
// Needs Playwright with Chromium: npm i --no-save playwright && npx playwright
// install chromium. SHOTS=directory also takes pictures of the pages.

import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { extname } from "node:path";
import { Readable } from "node:stream";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { DAY, GAME, SECRET, event, now, start } from "./harness.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const files = fileURLToPath(new URL("../web/public", import.meta.url));
const shots = process.env.SHOTS;
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".wasm": "application/wasm" };
// The same rules as at Cloudflare Pages.
const RULES = readFileSync(`${files}/_headers`, "utf8")
    .split("\n\n")[0]
    .split("\n")
    .slice(1)
    .filter(Boolean)
    .map((line) => line.trim().split(/: (.*)/));

let server, site, browser, address, ada, bob, mod;
const problems = [];

before(async () => {
    site = createServer(async (request, response) => {
        const path = new URL(request.url, "http://x").pathname;
        if (path.startsWith("/v1/")) {
            const { host, connection, ...headers } = request.headers;
            const answer = await server.mf.dispatchFetch(`${address}${request.url}`, {
                method: request.method,
                headers: { ...headers, "cf-connecting-ip": "192.0.2.1" },
                body: ["GET", "HEAD"].includes(request.method) ? undefined : Readable.toWeb(request),
                duplex: "half",
                redirect: "manual",
            });
            response.writeHead(answer.status, [...answer.headers].flat());
            return response.end(Buffer.from(await answer.arrayBuffer()));
        }
        try {
            const name = path === "/" ? "/index.html" : path;
            const data = readFileSync(files + name);
            for (const [key, value] of RULES) response.setHeader(key, value);
            response.setHeader("Content-Type", TYPES[extname(name)] ?? "text/plain");
            response.end(data);
        } catch {
            response.writeHead(404).end();
        }
    });
    await new Promise((resolve) => site.listen(0, resolve));
    address = `http://localhost:${site.address().port}`;
    server = await start({ vars: { PUBLIC_URL: address } });
    await server.open();
    [ada, bob] = [await server.person("Ada"), await server.person("Bob")];
    await ada.put(`/following/${bob.id}`);
    await bob.put(`/following/${ada.id}`);
    mod = await server.staff("administrator");
    await mod.put("/admin/metadata", { data: gameData() });
    for (const [person, value] of [[ada, 1200], [bob, 900], [mod, 77]]) {
        await person.sync([
            event("session", { value: 5400, at: now() - 2 * DAY }),
            event("session", { value: 1800, at: now() - DAY }),
            event("progress", { value: person === mod ? 40 : 100 }),
            event("score", { value }),
        ]);
    }
    await ada.sync([event("progress", { subject: SECRET })]);
    browser = await chromium.launch();
});
after(async () => {
    await browser?.close();
    await server?.stop();
    site?.closeAllConnections();
    site?.close();
});
const gameData = () =>
    JSON.parse(readFileSync(new URL(`../../achievement-database/games/${GAME}.json`, import.meta.url)));

async function open(options = {}) {
    const context = await browser.newContext({ viewport: { width: 1180, height: 820 }, ...options });
    const page = await context.newPage();
    page.on("pageerror", (error) => problems.push(`${error.stack}`));
    page.on("console", (message) => {
        // A wrong password and a missing session are answers, not errors.
        if (message.type() === "error" && !/status of 40[019]/.test(message.text())) problems.push(message.text());
    });
    return page;
}
const settled = async (page) => {
    await page.waitForFunction(() => !document.querySelector(".waiting") && document.querySelector(".page"));
    await page.waitForTimeout(350);
};
async function go(page, path) {
    await page.evaluate((path) => void (location.hash = `#/${path}`), path);
    await page.waitForTimeout(60);
    await settled(page);
}
async function shoot(page, name) {
    if (!shots) return;
    mkdirSync(shots, { recursive: true });
    await page.screenshot({ path: `${shots}/${name}.png` });
}
const title = (page) => page.textContent(".page > header h1");
async function signIn(page, name, password) {
    await page.goto(address);
    await page.fill("[name=username]", name);
    await page.fill("[name=password]", password);
    await page.click("form .button");
}

test("an account made in the browser works again after a restart", async () => {
    const page = await open();
    await page.goto(`${address}/#/register`);
    await page.fill("[name=username]", "Grace");
    await page.fill("[name=password]", "a very good password");
    await page.fill("[name=again]", "a very good password");
    await page.click("form .button");
    await page.waitForSelector(".alert");
    assert.match(await page.textContent(".alert"), /recovery codes/);
    await shoot(page, "codes");
    await page.click("text=I have them");
    await page.waitForSelector(".tiles");
    // The password never left the browser, and nothing is in its storage.
    assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0);
    assert.equal(await page.evaluate(() => document.cookie), "");
    await page.reload();
    await page.waitForSelector(".tiles");
    // A second tab, at the same time.
    const other = await page.context().newPage();
    await other.goto(address);
    await other.waitForSelector(".tiles");
    await Promise.all([page.reload(), other.reload()]);
    await Promise.all([page.waitForSelector(".tiles"), other.waitForSelector(".tiles")]);
    await go(page, "settings");
    await page.click("text=Sign Out");
    await page.waitForSelector("[name=password]");
    await other.waitForSelector("[name=password]");
    await page.fill("[name=username]", "Grace");
    await page.fill("[name=password]", "something else");
    await page.click("form .button");
    await page.waitForSelector(".alert");
    await page.click(".alert button");
    await page.waitForTimeout(250);
    await page.fill("[name=password]", "a very good password");
    await page.click("form .button");
    await page.waitForSelector(".tiles");
    await page.context().close();
});

const PAGES = [
    ["", "HyperHLE"], ["me", "My Profile"], ["games", "Games"], [`game/${GAME}`, null], [`game/${GAME}/board/game_center/board`, null],
    ["achievements", "Achievements"], ["leaderboards", "Leaderboards"], ["challenges", "Challenges"], ["posts", "Posts"], ["following", "Following"],
    ["notifications", "Notifications"], ["statistics", "Statistics"],
    ["search", "Search"], ["settings", "Settings"], ["settings/profile", "Profile"], ["settings/privacy", "Privacy"],
    ["settings/security", "Security"], ["settings/devices", "Devices"], ["settings/appeal", "Decisions"],
    ["settings/contribute", "Achievement Database"], ["settings/leave", "Delete Account"], ["link", "Connect HyperHLE"],
    ["status", "Server Status"], ["more", "More"],
];
const ADMIN = {
    users: "Users", reports: "Reports", appeals: "Appeals", suspicious: "Odd Results", contributions: "Contributions",
    invitations: "Invitations", badges: "Badges", announcements: "Announcements", settings: "Settings", games: "Games",
    audit: "Audit Log", security: "Security", errors: "Errors",
};

/** Signs in with a key that the harness made: it uses another function for
 * it, so the browser gets the session directly. */
async function as(person, options) {
    const page = await open(options);
    await page.goto(`${address}/#/login`);
    await page.route("**/vendor/kdf.js", (route) =>
        route.fulfill({ contentType: "text/javascript", body: `onmessage = () => postMessage({ key: "${person.key}" })` }));
    await signIn(page, person.name, "anything at all");
    if (person.totp) {
        await page.waitForSelector(".alert [name=code]");
        await page.fill(".alert [name=code]", person.codes.pop());
        await page.click(".alert .strong");
    }
    await page.waitForSelector(".tiles");
    return page;
}
async function visit(page, paths, name) {
    for (const [path, expected] of paths) {
        await go(page, path);
        const shown = await title(page);
        assert.ok(shown && shown !== "Error" && (!expected || shown === expected), `${path}: ${shown} ${await page.textContent(".column")}`);
        const wide = await page.evaluate(() => document.querySelector(".content").scrollWidth - document.querySelector(".content").clientWidth);
        assert.ok(wide <= 0, `${path} is ${wide} pixels too wide`);
        assert.doesNotMatch(await page.textContent(".page"), /undefined|NaN|\[object|Invalid Date/, path);
        await shoot(page, `${name}-${path.replaceAll("/", "_") || "home"}`);
    }
}

test("every page, on a computer and on a phone", async () => {
    const heading = "<b>Hello</b> & good evening";
    const text = "Look at https://example.org/a?b=1. <script>alert(1)</script>";
    const { id } = await ada.post("/posts", { title: heading, text, game: GAME });
    const say = async (person, text, parent) =>
        (await person.post(`/posts/${id}/comments`, { text, ...(parent ? { parent } : {}) })).id;
    const first = await say(bob, "Nice!");
    const second = await say(ada, "Thank you. ".repeat(20), first);
    await say(mod, "Really", second);
    await say(mod, "Something else");
    const page = await as(ada);
    const paths = (other) => [...PAGES, [`post/${id}`, "Post"], [`player/${other.id}`, other.name], ...["games", "compare", "scores", "posts", `game/${GAME}`].map((part) => [`player/${other.id}/${part}`, null])];
    await visit(page, paths(bob), "computer");
    // Someone's text is text.
    await go(page, "posts");
    assert.match(await page.textContent(".post"), /<b>Hello<\/b>.*<script>/);
    assert.equal(await page.getAttribute(".post p a", "href"), "https://example.org/a?b=1");
    // Nothing of the administration is shown to members, or given to them.
    assert.equal(await page.locator("text=Administration").count(), 0);
    await go(page, "admin");
    assert.equal(await title(page), "Error");
    await page.context().close();
    const phone = await as(bob, { viewport: { width: 320, height: 480 }, hasTouch: true, isMobile: true });
    await visit(phone, paths(ada), "phone");
    await phone.setViewportSize({ width: 480, height: 320 });
    await visit(phone, PAGES.slice(0, 6), "wide");
    await phone.context().close();
});

test("a photo becomes a small WebP, also without the help of the browser", async () => {
    for (const old of [false, true]) {
        const page = await as(ada);
        if (old) {
            // As in Safari: it makes a PNG when asked for WebP.
            await page.evaluate(() => {
                const toBlob = HTMLCanvasElement.prototype.toBlob;
                HTMLCanvasElement.prototype.toBlob = function (then) {
                    toBlob.call(this, then, "image/png");
                };
            });
        }
        // Noise is the worst there is for its size.
        const photo = await page.evaluate(async () => {
            const canvas = Object.assign(document.createElement("canvas"), { width: 2400, height: 1500 });
            const context = canvas.getContext("2d");
            const image = context.createImageData(2400, 1500);
            for (let i = 0; i < image.data.length; i++) image.data[i] = i % 4 === 3 ? 255 : Math.random() * 255;
            context.putImageData(image, 0, 0);
            const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
            const bytes = new Uint8Array(await blob.arrayBuffer());
            let text = "";
            for (let i = 0; i < bytes.length; i += 30000) text += String.fromCharCode(...bytes.subarray(i, i + 30000));
            return btoa(text);
        });
        await go(page, "posts");
        await page.click("text=Write");
        const chooser = page.waitForEvent("filechooser");
        await page.click("text=Add a Photo");
        await (await chooser).setFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from(photo, "base64") });
        await page.waitForSelector(".preview img", { timeout: 60_000 });
        await page.fill(".modal [name=title]", "A photo");
        await shoot(page, "write");
        await page.click(".modal .done");
        await page.waitForURL(/#\/post\//);
        await page.waitForFunction(() => document.querySelector(".photo")?.naturalWidth > 0);
        const [image] = await server.sql("SELECT * FROM images ORDER BY rowid DESC LIMIT 1");
        assert.ok(image.bytes <= 300 * 1024 && image.bytes > 20_000, String(image.bytes));
        assert.ok(image.width <= 1600 && Math.abs(image.width / image.height - 1.6) < 0.02);
        await go(page, "settings/profile");
        const picture = page.waitForEvent("filechooser");
        await page.click("text=Picture");
        await page.click("text=Choose a Picture");
        await (await picture).setFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from(photo, "base64") });
        await page.waitForSelector(".column .avatar img");
        await page.context().close();
    }
});

test("votes, answers and following", async () => {
    const [one, two] = [await as(ada), await as(bob)];
    await go(two, "posts");
    await two.click("text=Write");
    await two.fill(".modal [name=title]", "My first post");
    await two.fill(".modal textarea", "Hello everybody");
    await two.click(".modal .done");
    await two.waitForSelector("h3:has-text('My first post')");
    // Those who follow the author hear of it.
    await one.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await one.click(".banner");
    await one.waitForSelector("h3:has-text('My first post')");
    await shoot(one, "banner");
    const score = () => one.textContent(".post .votes b");
    assert.equal(await score(), "1");
    await one.click(".post [aria-label='Vote up']");
    await one.waitForSelector(".post .up[aria-pressed=true]");
    assert.equal(await score(), "2");
    await one.fill("form textarea", "Welcome!");
    await one.click("form .button");
    await one.waitForSelector(".comment p:has-text('Welcome!')");
    await two.reload();
    await two.waitForSelector(".comment");
    assert.equal(await two.textContent(".post .votes b"), "2");
    await two.click("text=Answer");
    await two.fill(".answer textarea", "Thanks!");
    await two.click(".answer .blue");
    await two.waitForSelector(".answers .comment p:has-text('Thanks!')");
    await shoot(two, "comments");
    // Votes stay, on every device.
    await one.reload();
    await one.waitForSelector(".post .up[aria-pressed=true]");
    await one.click(".comment .dots >> nth=0");
    await one.click(".sheet >> text=Delete");
    await one.waitForSelector("em:has-text('Deleted')");
    assert.ok(await one.isVisible("text=Thanks!"));
    await go(one, `player/${mod.id}`);
    await one.click("text=Follow");
    await one.waitForSelector("text=Unfollow");
    await one.context().close();
    await two.context().close();
});

test("a device is connected with a code", async () => {
    const device = await server.call("POST", "/auth/device", { id: "phone", name: "HyperHLE on a phone" });
    const page = await as(ada);
    await go(page, "link");
    await page.fill("[name=code]", device.user_code.toLowerCase());
    await page.click("form .button");
    await page.waitForSelector("text=HyperHLE on a phone");
    await shoot(page, "connect");
    await page.click(".alert .strong");
    await page.waitForSelector("text=Connected");
    const answer = await server.call("POST", "/auth/device/token", { device_code: device.device_code });
    assert.equal(answer.user.id, ada.id);
    await page.context().close();
});

test("an administrator sees everything and decides", async () => {
    await bob.post("/reports", { kind: "user", target: ada.id, reason: "spam", text: "Look" });
    await ada.post("/account/totp", { key: ada.key });
    const page = await as(mod);
    await go(page, "admin");
    await visit(page, [["admin", "Administration"], ...Object.entries(ADMIN).map(([name, title]) => [`admin/${name}`, title]), [`admin/user/${bob.id}`, "Bob"]], "admin");
    await page.click("text=Sanction");
    await page.selectOption(".alert [name=kind]", "mute");
    await page.fill(".alert [name=reason]", "A test");
    await page.click(".alert .strong");
    await page.waitForSelector("text=Muted");
    await bob.post("/posts", { title: "No" }, { status: 403 });
    await go(page, "admin/invitations");
    await page.click(".page > header button");
    await page.fill(".alert [name=note]", "Linus");
    await page.click(".alert .strong");
    await page.waitForSelector("text=Send this");
    const text = await page.textContent(".alert p");
    assert.ok(text.includes(`${address}/#/register/`), text);
    await page.context().close();
});

test("the pages had no errors, and nothing broke the security rules", () => {
    const real = problems.filter((text) => !/status of 403/.test(text));
    assert.deepEqual(real, []);
});
