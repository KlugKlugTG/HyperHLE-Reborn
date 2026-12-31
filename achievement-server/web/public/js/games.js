// Games, leaderboards and the statistics of everybody.

import * as api from "./api.js";
import { reload } from "./main.js";
import { achievementGroups, playerRow } from "./players.js";
import { drawPosts, write } from "./posts.js";
import {
    PROVIDERS, alert, ask, avatar, button, duration, empty, group, h, icon, link, list, medal, percent, plural, row, score,
    segments, toggle,
} from "./ui.js";

export async function games() {
    const rows = h("div");
    let page = 0;
    let all = [];
    const more = async () => {
        const next = await api.get(`/games?page=${page++}`);
        all = [...all, ...next];
        rows.replaceChildren(
            list(
                null,
                all.map((game) =>
                    row({
                        title: game.name,
                        text: [plural(game.players, "player"), game.achievements && plural(game.achievements, "achievement"), game.leaderboards && plural(game.leaderboards, "leaderboard")].filter(Boolean).join(" · "),
                        left: icon("games"),
                        value: game.known ? "★" : undefined,
                        href: link("game", game.id),
                    }),
                ),
                "Nobody has played yet.",
                "★ The achievements are in the database, with names and points.",
            ),
            next.length === 30 ? button("More Games", more) : "",
        );
    };
    await more();
    return { title: "Games", root: true, right: h("a", { class: "bar-button", href: link("search") }, icon("search")), body: rows };
}

export async function game(id) {
    const [data, account, posts] = await Promise.all([
        api.get(`/games/${encodeURIComponent(id)}`),
        api.get("/account"),
        api.get(`/posts?game=${encodeURIComponent(id)}`),
    ]);
    const favorite = account.favorite_games.includes(id);
    const change = async (value) => {
        const others = account.favorite_games.filter((other) => other !== id);
        await api.patch("/account", { favorite_games: value ? [...others, id] : others });
        await reload();
    };
    return {
        title: data.name,
        body: [
            group(null, [
                row({ title: "Players", value: data.players.toLocaleString() }),
                row({ title: "Playing now", value: data.online.toLocaleString() }),
                row({ title: "Play time", value: duration(data.statistics.seconds) }),
                toggle({ label: "Favorite", value: favorite, onchange: change }),
            ], data.known ? id : `${id}. This game isn't in the achievement database yet, so names and points are missing.`),
            data.leaderboards.length > 0 &&
                group("Leaderboards", data.leaderboards.map((board) => row({ title: board.title || board.id, text: PROVIDERS[board.provider], left: icon("ranking"), href: link("game", id, "board", board.provider, board.id) }))),
            achievementGroups(data.achievements),
            posts.length > 0 && [h("h2", { class: "over" }, "Posts"), drawPosts(posts)],
            button("Write a Post", () => write({ id, name: data.name }), "blue"),
            button("New Challenge", () => newChallenge(data)),
        ],
    };
}

async function newChallenge(data) {
    const options = [
        ...data.leaderboards.map((board) => [JSON.stringify([board.provider, "leaderboard", board.id]), `Best score: ${board.title || board.id}`]),
        ...data.achievements.filter((entry) => !entry.secret).map((entry) => [JSON.stringify([entry.provider, "achievement", entry.id]), `First to get: ${entry.title || entry.id}`]),
    ];
    if (!options.length) return alert("Not possible", "This game has no leaderboards or achievements yet.");
    const answer = await ask("New challenge", "Everybody can take part. Only results from now on count.", [
        { label: "Title", name: "title", required: true, minlength: 3, maxlength: 80 },
        { label: "What it is about", name: "goal", options },
        { label: "Time", name: "days", options: [["1", "One day"], ["7", "One week"], ["30", "30 days"]] },
    ]);
    if (!answer) return;
    const [provider, kind, id] = JSON.parse(answer.goal);
    const body = { title: answer.title, game: data.id, provider, [kind]: id, days: Number(answer.days) };
    location.hash = link("challenge", (await api.post("/challenges", body)).id);
}

const PERIODS = [["all", "All Time"], ["season", "Season"], ["month", "Month"], ["week", "Week"], ["day", "Today"]];
const place = (rank) => (rank <= 3 ? h("span", { class: `place p${rank}` }, medal(true), h("b", {}, String(rank))) : h("span", { class: "place" }, String(rank)));

function rankingRows(rows, value) {
    return rows.map((entry) =>
        h(
            "a",
            { class: `row ${entry.player?.id === api.user.id ? "mine" : ""}`, href: link("player", entry.player.id) },
            place(entry.rank),
            avatar(entry.player),
            h("span", { class: "row-main" }, h("span", { class: "row-title" }, entry.player.username), entry.status === "validated" && h("small", {}, "seen by the server")),
            h("span", { class: "row-value strong" }, value(entry)),
        ),
    );
}

const boardState = { period: "all", following: false, verified: false };
export async function board(game, provider, id) {
    const { period, following, verified } = boardState;
    const query = new URLSearchParams({ period, ...(following ? { following: 1 } : {}), ...(verified ? { verified: 1 } : {}) });
    const data = await api.get(`/games/${encodeURIComponent(game)}/leaderboards/${provider}/${encodeURIComponent(id)}?${query}`);
    const set = (changes) => {
        Object.assign(boardState, changes);
        return reload();
    };
    const value = (entry) => score(entry.value, data.format);
    return {
        title: data.title || id,
        look: "felt",
        body: [
            segments(PERIODS, period, (period) => set({ period })),
            data.mine && group(null, [row({ title: `You are #${data.mine.rank} of ${data.total}`, value: value(data.mine), left: avatar(api.user) })]),
            list(data.game_name, rankingRows(data.scores, value), "Nobody yet. Be the first!"),
            group(null, [
                toggle({ label: "Only those I follow", value: following, onchange: (following) => set({ following }) }),
                toggle({ label: "Only seen by the server", value: verified, onchange: (verified) => set({ verified }) }),
            ], "Results with cheats or a changed speed don't count. HyperHLE is open source, so no check can prove a result: “seen by the server” means that the game was running and nothing looked odd."),
        ],
    };
}

const KINDS = { points: "Points", achievements: "Unlocked", rare: "Rare", completed: "Completed", playtime: "Time" };
const rankingState = { kind: "points", period: "all", following: false };
export async function rankings() {
    const { kind, following } = rankingState;
    const period = kind === "completed" ? "all" : rankingState.period;
    const data = await api.get(`/rankings/${kind}?${new URLSearchParams({ period, ...(following ? { following: 1 } : {}) })}`);
    const set = (changes) => {
        Object.assign(rankingState, changes);
        return reload();
    };
    const value = (entry) => (kind === "playtime" ? duration(entry.value) : entry.value.toLocaleString());
    return {
        title: "Leaderboards",
        root: true,
        look: "felt",
        right: h("a", { class: "bar-button", href: link("challenges") }, "Challenges"),
        body: [
            segments(Object.entries(KINDS), kind, (kind) => set({ kind })),
            kind !== "completed" && segments(PERIODS, period, (period) => set({ period })),
            data.mine && group(null, [row({ title: `You are #${data.mine.rank}`, value: value(data.mine), left: avatar(api.user) })]),
            list(null, rankingRows(data.players, value), "Nobody yet"),
            group(null, [toggle({ label: "Only those I follow", value: following, onchange: (following) => set({ following }) })], "The leaderboards of a game are on its page."),
        ],
    };
}

export async function statistics() {
    const data = await api.get("/statistics");
    const players = await api.get("/players");
    const number = (title, value) => row({ title, value: value.toLocaleString() });
    return {
        title: "Statistics",
        root: true,
        body: [
            group("Members", [
                number("Altogether", data.players),
                number("Online now", data.online),
                number("Active today", data.active_day),
                number("Active this week", data.active_week),
                number("Active this month", data.active_month),
            ]),
            group("Playing", [number("Games", data.games), number("Unlocked achievements", data.unlocks), row({ title: "Play time", value: duration(data.seconds) })]),
            list("Most played in 30 days", data.most_played.map((game) => row({ title: game.name, text: plural(game.players, "player"), value: duration(game.seconds), left: icon("games"), href: link("game", game.id) })), "Nothing yet"),
            data.rarest.length > 0 && group("Rarest achievements", data.rarest.map((entry) => row({ title: entry.title, text: entry.game_name, value: percent(entry.rarity), left: medal(true), href: link("game", entry.game) }))),
            players.length ? group("All members", players.map((entry) => playerRow(entry.player))) : empty(""),
        ],
    };
}
