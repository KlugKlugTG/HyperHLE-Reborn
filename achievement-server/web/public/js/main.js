// Finds the page for the address, shows it, and asks now and then for news.

import * as api from "./api.js";
import { avatar, banner, button, h, icon } from "./ui.js";
import * as account from "./account.js";
import * as admin from "./admin.js";
import * as games from "./games.js";
import * as players from "./players.js";
import * as social from "./social.js";
import { news, notificationText } from "./notifications.js";

/** Address: [page, section, whether it is for everybody] */
const PAGES = [
    ["", players.home, "home"],
    ["login", account.login, "login", true],
    ["register", account.register, "login", true],
    ["register/:", account.register, "login", true],
    ["recover", account.recover, "login", true],
    ["status", account.status, "login", true],
    ["error/:", account.failed, "login", true],
    ["link", account.link, "settings"],
    ["me", players.me, "me"],
    ["player/:", players.profile, "friends"],
    ["player/:/games", players.library, "friends"],
    ["player/:/game/:", players.playerGame, "friends"],
    ["player/:/compare", players.compare, "friends"],
    ["player/:/scores", players.scores, "friends"],
    ["player/:/comments", social.profileComments, "friends"],
    ["games", games.games, "games"],
    ["game/:", games.game, "games"],
    ["game/:/board/:/:", games.board, "leaderboards"],
    ["achievements", players.achievements, "achievements"],
    ["leaderboards", games.rankings, "leaderboards"],
    ["challenges", social.challenges, "leaderboards"],
    ["challenge/:", social.challenge, "leaderboards"],
    ["friends", social.friends, "friends"],
    ["activity", social.activity, "activity"],
    ["post/:", social.post, "activity"],
    ["messages", social.conversations, "messages"],
    ["messages/:", social.conversation, "messages"],
    ["notifications", social.notifications, "notifications"],
    ["statistics", games.statistics, "statistics"],
    ["search", players.search, "search"],
    ["settings", account.settings, "settings"],
    ["settings/:", account.settingsPage, "settings"],
    ["admin", admin.overview, "admin"],
    ["admin/:", admin.page, "admin"],
    ["admin/user/:", admin.user, "admin"],
    ["more", more, "more"],
].map(([path, page, section, open]) => ({
    expression: new RegExp(`^${path.replace(/:/g, "([^/]+)")}$`),
    page,
    section,
    open,
}));

const SECTIONS = [
    ["home", "Home", "home", "#/"],
    ["me", "My Profile", "me"],
    ["games", "Games", "games"],
    ["achievements", "Achievements", "trophy"],
    ["leaderboards", "Leaderboards", "ranking"],
    ["friends", "Friends", "friends"],
    ["activity", "Activity", "activity"],
    ["messages", "Messages", "messages"],
    ["notifications", "Notifications", "bell"],
    ["statistics", "Statistics", "statistics"],
    ["search", "Search", "search"],
    ["settings", "Settings", "settings"],
    ["admin", "Administration", "admin"],
].map(([id, title, image, href]) => ({ id, title, image, href: href ?? `#/${id}` }));
const TABS = ["home", "games", "friends", "messages"];
const STAFF = ["moderator", "administrator", "owner"];
const sections = () => SECTIONS.filter(({ id }) => id !== "admin" || STAFF.includes(api.user?.role));

const app = document.getElementById("app");
const view = h("main", { id: "view" });
const sidebar = h("nav", { id: "sidebar", "aria-label": "Sections" });
const tabs = h("nav", { id: "tabs", "aria-label": "Sections" });
const badgeOf = { friends: "requests", messages: "messages", notifications: "notifications" };

function drawSections(current) {
    const signedIn = !!api.user;
    app.classList.toggle("outside", !signedIn);
    const count = (id) => news.unread[badgeOf[id]] || 0;
    const badge = (n) => (n ? h("span", { class: "badge" }, String(n)) : null);
    const entry = ({ id, title, image, href }, n) =>
        h("a", { href, "aria-current": id === current ? "page" : null }, icon(image), h("span", {}, title), badge(n));
    sidebar.replaceChildren(
        ...(signedIn
            ? [
                  h("a", { class: "whoami", href: "#/me" }, avatar(api.user), h("b", {}, api.user.username)),
                  ...sections().map((section) => entry(section, count(section.id))),
              ]
            : []),
    );
    const others = sections().filter(({ id }) => !TABS.includes(id));
    const rest = others.reduce((sum, { id }) => sum + count(id), 0);
    const inMore = others.some(({ id }) => id === current) || current === "more";
    tabs.replaceChildren(
        ...(signedIn
            ? [
                  ...TABS.map((id) => entry(SECTIONS.find((section) => section.id === id), count(id))),
                  entry({ id: inMore ? current : "more", title: "More", image: "more", href: "#/more" }, rest),
              ]
            : []),
    );
}

async function more() {
    const { group, row } = await import("./ui.js");
    const rows = sections()
        .filter(({ id }) => !TABS.includes(id))
        .map(({ id, title, image, href }) =>
            row({ title, href, left: icon(image), badge: news.unread[badgeOf[id]] }),
        );
    return { title: "More", body: group(null, rows) };
}

const trail = [];
let current = null;
let showing = 0;

/** Draws the page of the address again, for example after a change. */
export async function reload() {
    await show(true);
}

async function show(same = false) {
    const turn = ++showing;
    const path = location.hash.replace(/^#\/?/, "");
    const entry = PAGES.find(({ expression }) => expression.test(path));
    if (!entry) return location.replace("#/");
    if (!entry.open && !api.user) {
        account.wanted.path = path;
        return location.replace("#/login");
    }
    if (entry.section === "login" && api.user && path.startsWith("login")) return location.replace("#/");
    const back = trail.at(-2)?.path === path;
    if (!same) {
        if (back) trail.pop();
        else if (trail.at(-1)?.path !== path) trail.push({ path, title: "" });
        view.classList.add("waiting");
    }
    let page;
    try {
        const parts = entry.expression.exec(path).slice(1).map(decodeURIComponent);
        page = await entry.page(...parts);
    } catch (error) {
        // What the server refuses isn't an error of this website.
        if (!error.status) console.error(error);
        if (error.code === "signed_out") return;
        page = {
            title: "Error",
            body: h("div", { class: "problem" }, h("p", {}, error.message), button("Try again", reload)),
        };
    }
    // Something else was tapped meanwhile.
    if (turn !== showing) return page.leave?.();
    current?.leave?.();
    current = page;
    trail.at(-1).title = page.title;
    const before = trail.at(-2);
    const old = view.querySelector(".page");
    const top = same ? old?.querySelector(".content").scrollTop : 0;
    const next = h(
        "div",
        { class: `page ${page.look ?? ""}` },
        h(
            "header",
            {},
            before && !page.root
                ? h("a", { class: "bar-button back", href: `#/${before.path}` }, h("span", {}, before.title || "Back"))
                : h("i"),
            h("h1", {}, page.title),
            page.right ?? h("i"),
        ),
        h("div", { class: "content" }, h("div", { class: "column" }, page.body)),
        page.footer,
    );
    document.title = `${page.title} – HyperHLE Achievement`;
    drawSections(entry.section);
    if (!same && old) next.classList.add(back ? "from-left" : "from-right");
    view.classList.remove("waiting");
    view.replaceChildren(next);
    next.querySelector(".content").scrollTop = page.bottom ? 1e9 : top;
    page.shown?.();
}

// News. Only while somebody looks, to save requests.

let timer;
async function ask() {
    clearTimeout(timer);
    if (!api.user || document.hidden) return;
    try {
        const answer = await api.post("/presence", news.last === null ? {} : { notification: news.last });
        const changed = JSON.stringify(answer.unread) !== JSON.stringify(news.unread);
        news.last = answer.notification;
        news.unread = answer.unread;
        news.poll = answer.poll;
        for (const entry of answer.notifications.slice(-3)) {
            banner({ ...notificationText(entry), href: notificationText(entry).href ?? "#/notifications" });
        }
        if (changed) {
            const path = location.hash.replace(/^#\/?/, "");
            drawSections(PAGES.find(({ expression }) => expression.test(path))?.section);
        }
    } catch (error) {
        if (error.code === "suspended" && !location.hash.startsWith("#/settings")) location.hash = "#/settings/appeal";
    }
    clearTimeout(timer);
    timer = setTimeout(ask, news.poll * 1000);
}

document.addEventListener("visibilitychange", ask);
api.on("out", () => {
    clearTimeout(timer);
    trail.length = 0;
    location.hash = "#/login";
    show();
});
export function signedIn() {
    trail.length = 0;
    location.replace(`#/${account.wanted.path}`);
    account.wanted.path = "";
    show();
    ask();
}
window.addEventListener("hashchange", () => show());

app.append(sidebar, view, tabs);
const start = async () => {
    try {
        await api.resume();
    } catch (error) {
        view.replaceChildren(
            h("div", { class: "problem" }, h("p", {}, error.message), button("Try again", start)),
        );
        return;
    }
    await show();
    ask();
};
start();
