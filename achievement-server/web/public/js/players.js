// Home, profiles, achievements and the search.

import * as api from "./api.js";
import { reload } from "./main.js";
import { news } from "./notifications.js";
import { drawPosts, reportThis } from "./social.js";
import { bars } from "./chart.js";
import {
    PROVIDERS, ago, avatar, button, confirm, date, duration, empty, group, h, icon, link, list, medal, percent, plural,
    progress, row, score, sheet,
} from "./ui.js";

export async function home() {
    const [me, posts, announcements, friends] = await Promise.all([
        api.get(`/players/${api.user.id}`),
        api.get("/activity?all=1"),
        api.get("/announcements"),
        api.get("/friends"),
    ]);
    const online = friends.friends.filter((row) => row.player.online);
    const count = (image, number, text, href) =>
        h("a", { class: "tile", href }, icon(image), h("b", {}, number.toLocaleString()), h("span", {}, text));
    return {
        title: "HyperHLE",
        root: true,
        look: "felt",
        right: h("a", { class: "bar-button", href: link("search"), "aria-label": "Search" }, icon("search")),
        body: [
            h(
                "a",
                { class: "plate", href: link("me") },
                avatar(me, "huge"),
                h("span", {}, h("b", {}, me.username), h("small", {}, me.bio || "Welcome back")),
            ),
            h(
                "div",
                { class: "tiles" },
                count("trophy", me.achievements.unlocked, "Achievements", link("achievements")),
                count("ranking", me.points, "Points", link("leaderboards")),
                count("friends", online.length, "Friends online", link("friends")),
                count("messages", news.unread.messages, "New messages", link("messages")),
            ),
            announcements.length > 0 &&
                group(
                    "News",
                    announcements.slice(0, 3).map(({ title, text, at }) =>
                        h("div", { class: "row text" }, h("b", {}, title), h("small", {}, date(at)), h("p", {}, text)),
                    ),
                ),
            online.length > 0 && group("Online", online.slice(0, 5).map((entry) => playerRow(entry.player))),
            h("h2", { class: "over" }, "What everybody does"),
            posts.length ? drawPosts(posts) : empty("Nothing yet. Play something with HyperHLE, or write a post."),
        ],
    };
}

/** One member in a list. */
export function playerRow(player, more = {}) {
    if (!player) return row({ title: "Deleted account", ...more });
    const where = player.game ? `Plays ${player.game.name}` : player.online ? "Online" : player.last_seen ? `Seen ${ago(player.last_seen)}` : "";
    return row({
        title: player.username,
        text: where,
        value: player.points === undefined ? undefined : `${player.points.toLocaleString()} P`,
        left: avatar(player),
        href: link("player", player.id),
        ...more,
    });
}

export const me = () => profile(api.user.id);

export async function profile(who) {
    const player = await api.get(`/players/${encodeURIComponent(who === "me" ? api.user.id : who)}`);
    const { achievements, statistics, friends, relation } = player;
    const path = (part) => link("player", player.id, part);
    const act = (change) => async () => {
        await change();
        await reload();
    };
    const friendship = () => {
        if (player.friend) return ["Remove Friend", act(async () => (await confirm("Remove friend?", player.username, "Remove")) && api.remove(`/friends/${player.id}`)), "red"];
        if (relation.asks) return ["Accept Friend Request", act(() => api.put(`/friends/${player.id}`)), "blue"];
        if (relation.asked) return ["Take Back Friend Request", act(() => api.remove(`/friends/${player.id}`))];
        return ["Add Friend", act(() => api.put(`/friends/${player.id}`)), "blue"];
    };
    const talk = async () => {
        const { id } = await api.post("/conversations", { players: [player.id] });
        location.hash = link("messages", id);
    };
    const block = act(async () => {
        const text = "You then don't see each other anymore, and can't write to each other.";
        if (!(await confirm(`Block ${player.username}?`, text, "Block"))) return;
        await api.put(`/blocked/${player.id}`);
        location.hash = link("friends");
    });
    const actions = () =>
        sheet(player.username, [
            friendship(),
            player.may_message && ["Send Message", talk],
            relation.following
                ? ["Unfollow", act(() => api.remove(`/following/${player.id}`))]
                : ["Follow", act(() => api.put(`/following/${player.id}`))],
            ["Report", () => reportThis("user", player.id)],
            ["Block", block, "red"],
        ].filter(Boolean));
    return {
        title: player.is_me ? "My Profile" : player.username,
        root: who === api.user.id,
        look: "felt",
        right: player.is_me
            ? h("a", { class: "bar-button", href: link("settings", "profile") }, "Edit")
            : button("More", actions, "bar-button"),
        body: [
            h(
                "div",
                { class: "plate" },
                avatar(player, "huge"),
                h(
                    "span",
                    {},
                    h("b", {}, player.username, player.verified && h("i", { class: "verified", title: "Verified" }, "✓")),
                    h("small", {}, player.game ? `Plays ${player.game.name}` : player.online ? "Online" : player.last_seen ? `Seen ${ago(player.last_seen)}` : `Member since ${date(player.created_at)}`),
                    player.staff && h("small", { class: "staff" }, "Team"),
                    player.bio && h("p", {}, player.bio),
                ),
            ),
            player.badges.length > 0 &&
                h("div", { class: "badges" }, player.badges.map(({ title, text, color }) => h("span", { class: `ribbon ${color}`, title: text }, title))),
            !player.is_me && !player.friend && button(friendship()[0], friendship()[1], friendship()[2]),
            player.private && empty("This profile is private."),
            achievements &&
                h(
                    "div",
                    { class: "tiles" },
                    [
                        ["trophy", achievements.unlocked, "Achievements"],
                        ["ranking", achievements.points, "Points"],
                        ["games", achievements.completed_games, "Completed games"],
                        ["statistics", achievements.rank ? `#${achievements.rank}` : "–", "Rank"],
                    ].map(([image, number, text]) => h("div", { class: "tile" }, icon(image), h("b", {}, number.toLocaleString()), h("span", {}, text))),
                ),
            !player.private &&
                group(null, [
                    achievements && row({ title: "Games", href: path("games"), left: icon("games") }),
                    achievements && !player.is_me && row({ title: "Compare with me", href: path("compare"), left: icon("ranking") }),
                    statistics && row({ title: "Best scores", href: path("scores"), left: icon("trophy") }),
                    row({ title: "Comments", href: path("comments"), left: icon("messages") }),
                ]),
            player.favorite_games?.length > 0 &&
                group("Favorite games", player.favorite_games.map(({ id, name }) => row({ title: name, href: link("game", id), left: icon("games") }))),
            achievements?.recent.length > 0 && group("Newest achievements", achievements.recent.slice(0, 5).map(achievementRow)),
            achievements?.rarest.length > 0 && group("Rarest achievements", achievements.rarest.map(achievementRow)),
            statistics && [
                group("Play time", [
                    row({ title: "Altogether", value: duration(statistics.seconds) }),
                    row({ title: "Games", value: statistics.games }),
                    row({ title: "Times started", value: statistics.launches }),
                    statistics.average_seconds && row({ title: "For each time", value: duration(statistics.average_seconds) }),
                ]),
                statistics.days.length > 0 && bars("Last 30 days", statistics.days),
            ],
            friends && list(`Friends (${friends.length})`, friends.slice(0, 12).map((entry) => playerRow(entry.player)), "None yet"),
            player.activity?.length > 0 && [h("h2", { class: "over" }, "Activity"), drawPosts(player.activity)],
        ],
    };
}

function achievementRow(entry) {
    return row({
        title: entry.secret ? "A secret achievement" : entry.title || entry.id,
        text: `${entry.game_name} · ${date(entry.unlocked_at)}${entry.rarity === null ? "" : ` · ${percent(entry.rarity)} have it`}`,
        value: entry.points ? `${entry.points} P` : undefined,
        left: medal(true),
        href: link("game", entry.game),
    });
}

/** The achievements of a game, for one player. */
export function achievementRows(entries) {
    const about = {
        imported: "from before the account",
        offline: "sent later",
        synchronized: "",
        validated: "seen by the server",
        reviewed: "checked by a person",
    };
    return entries.map((entry) => {
        const done = entry.unlocked_at !== null;
        const text = entry.secret ? "Play on to find out what this is." : done ? entry.unlocked_text || entry.locked_text : entry.locked_text;
        const small = [
            done && ago(entry.unlocked_at),
            done && about[entry.status],
            entry.assisted ? "with a cheat or changed speed" : null,
            entry.suspicious ? "looks odd, waits for a check" : null,
            entry.rarity !== null && `${percent(entry.rarity)} have it`,
        ].filter(Boolean);
        const partly = !done && entry.percent > 0;
        return h(
            "div",
            { class: `row achievement ${done ? "done" : ""}` },
            medal(done),
            h(
                "span",
                { class: "row-main" },
                h("span", { class: "row-title" }, entry.secret ? "Secret" : entry.title || entry.id),
                text && h("span", { class: "row-text wrap" }, text),
                partly && progress(entry.percent),
                small.length > 0 && h("small", {}, small.join(" · ")),
            ),
            entry.points > 0 && h("span", { class: "row-value" }, `${entry.points} P`),
        );
    });
}
export function achievementGroups(entries) {
    const providers = [...new Set(entries.map((entry) => entry.provider))];
    return providers.map((provider) => {
        const rows = entries.filter((entry) => entry.provider === provider);
        const done = rows.filter((entry) => entry.unlocked_at !== null).length;
        return group(`${PROVIDERS[provider] ?? provider}: ${done} of ${rows.length}`, achievementRows(rows));
    });
}

function gameRow(entry, href) {
    const texts = [
        entry.unlocked > 0 && plural(entry.unlocked, "achievement"),
        entry.seconds > 0 && duration(entry.seconds),
        entry.last_at && ago(entry.last_at),
    ].filter(Boolean);
    return row({
        title: entry.name,
        text: texts.join(" · "),
        left: icon("games"),
        value: entry.percent === null || entry.percent === undefined ? undefined : `${Math.floor(entry.percent)}%`,
        right: entry.percent === null || entry.percent === undefined ? null : progress(entry.percent),
        href,
    });
}
export async function library(who) {
    const games = await api.get(`/players/${who}/games`);
    return {
        title: "Games",
        body: list(null, games.map((game) => gameRow(game, link("player", who, "game", game.id))), "None yet"),
    };
}
export async function playerGame(who, game) {
    const entries = await api.get(`/players/${who}/achievements?game=${encodeURIComponent(game)}`);
    return {
        title: "Achievements",
        right: h("a", { class: "bar-button", href: link("game", game) }, "Game"),
        body: entries.length ? achievementGroups(entries) : empty("No achievements in this game."),
    };
}
export async function achievements() {
    const games = await api.get(`/players/${api.user.id}/games`);
    const having = games.filter((game) => game.unlocked > 0 || game.total);
    return {
        title: "Achievements",
        root: true,
        look: "felt",
        body: list(
            null,
            having.map((game) => gameRow(game, link("player", api.user.id, "game", game.id))),
            "None yet. Connect HyperHLE in Settings, and play a game with achievements.",
        ),
    };
}
export async function scores(who) {
    const rows = await api.get(`/players/${who}/scores`);
    return {
        title: "Best Scores",
        body: list(
            null,
            rows.map((entry) =>
                row({
                    title: entry.title || entry.leaderboard,
                    text: `${entry.game_name} · ${plural(entry.times, "time")} · ${ago(entry.last_at)}`,
                    value: score(entry.value, entry.format),
                    left: icon("ranking"),
                    href: link("game", entry.game, "board", entry.provider, entry.leaderboard),
                }),
            ),
            "None yet",
        ),
    };
}
export async function compare(who) {
    const { player, games } = await api.get(`/players/${who}/compare`);
    const cell = (part) =>
        part
            ? [h("b", {}, part.unlocked.toLocaleString()), h("small", {}, part.percent === null ? `${part.points} P` : `${Math.floor(part.percent)}%`)]
            : h("small", {}, "–");
    return {
        title: "Compare",
        body: [
            h("div", { class: "versus" }, avatar(api.user, "large"), h("b", {}, api.user.username), h("i", {}, "vs."), h("b", {}, player.username), avatar(player, "large")),
            list(
                "Achievements",
                games.map((game) =>
                    h(
                        "a",
                        { class: "row compare", href: link("game", game.id) },
                        h("span", { class: "side" }, cell(game.mine)),
                        h("span", { class: "row-main" }, h("span", { class: "row-title" }, game.name), game.total && h("span", { class: "row-text" }, `${game.total} altogether`)),
                        h("span", { class: "side" }, cell(game.theirs)),
                    ),
                ),
                "Neither of you has played yet",
            ),
        ],
    };
}

export async function search() {
    const results = h("div");
    const input = h("input", { type: "search", placeholder: "Search", "aria-label": "Search", maxlength: 60 });
    let turn = 0;
    const find = async () => {
        const mine = ++turn;
        const q = encodeURIComponent(input.value);
        const [players, games] = await Promise.all([api.get(`/players?q=${q}`), api.get(`/games?q=${q}`)]);
        // The letters came faster than the answers.
        if (mine !== turn) return;
        results.replaceChildren(
            list("Players", players.map((entry) => playerRow(entry.player)), "Nobody"),
            list("Games", games.map((game) => row({ title: game.name, text: plural(game.players, "player"), left: icon("games"), href: link("game", game.id) })), "None"),
        );
    };
    let timer;
    input.addEventListener("input", () => {
        clearTimeout(timer);
        timer = setTimeout(() => find().catch((error) => results.replaceChildren(empty(error.message))), 350);
    });
    await find();
    return { title: "Search", root: true, body: [h("div", { class: "search" }, input), results], shown: () => input.focus() };
}
