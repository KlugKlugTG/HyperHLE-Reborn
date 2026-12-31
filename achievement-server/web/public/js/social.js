// Friends, activity, messages, challenges and notifications.

import * as api from "./api.js";
import * as images from "./images.js";
import { reload } from "./main.js";
import { news, notificationText } from "./notifications.js";
import { playerRow } from "./players.js";
import {
    ago, alert, ask, avatar, button, confirm, dateTime, empty, field, form, group, guard, h, icon, link, list, plural, row,
    score, segments, sheet, submit,
} from "./ui.js";

export async function reportThis(kind, target) {
    const answer = await ask("Report", "What is wrong? The moderators will look at it.", [
        {
            label: "Reason",
            name: "reason",
            options: [["spam", "Spam"], ["harassment", "Harassment"], ["cheating", "Cheating"], ["inappropriate", "Inappropriate"], ["impersonation", "Pretends to be someone else"], ["other", "Something else"]],
        },
        { label: "More about it (optional)", name: "text", maxlength: 1000 },
    ], "Report");
    if (!answer) return;
    await api.post("/reports", { kind, target: String(target), ...answer });
    await alert("Thank you", "We will look at it.");
}

export async function friends() {
    const data = await api.get("/friends");
    const act = (change) => async () => {
        await change();
        await reload();
    };
    const accept = ({ player }) =>
        h(
            "div",
            { class: "row" },
            avatar(player),
            h("a", { class: "row-main", href: link("player", player.id) }, h("span", { class: "row-title" }, player.username)),
            button("Accept", act(() => api.put(`/friends/${player.id}`)), "small blue"),
            button("No", act(() => api.remove(`/friends/${player.id}`)), "small"),
        );
    const add = async () => {
        const answer = await ask("Add a friend", "Enter the name of the player.", [{ label: "Name", name: "name", required: true, maxlength: 24 }], "Add");
        if (!answer) return;
        await api.put(`/friends/${encodeURIComponent(answer.name.trim())}`);
        await reload();
    };
    return {
        title: "Friends",
        root: true,
        look: "felt",
        right: button("+", add, "bar-button"),
        body: [
            data.received.length > 0 && group("Friend requests", data.received.map(accept)),
            list(null, data.friends.map(({ player }) => playerRow(player)), "None yet. Tap + to add someone, or look at all members under Statistics."),
            data.sent.length > 0 && group("Not answered yet", data.sent.map(({ player }) => playerRow(player))),
            data.following.length > 0 && group("You follow", data.following.map(({ player }) => playerRow(player))),
            data.followers.length > 0 && group("They follow you", data.followers.map(({ player }) => playerRow(player))),
            data.blocked.length > 0 &&
                group("Blocked", data.blocked.map((player) => row({ title: player.username, left: avatar(player), value: "Unblock", press: act(() => api.remove(`/blocked/${player.id}`)) }))),
        ],
    };
}

// Activity

const REACTIONS = { like: "👍", trophy: "🏆", wow: "😮", laugh: "😄" };

function photo({ id, width, height }) {
    const image = h("img", { class: "photo", alt: "Photo", width, height });
    api.picture(id).then(
        (address) => (image.src = address),
        () => image.replaceWith(empty("This photo isn't there anymore.")),
    );
    return image;
}
function what(post) {
    const { data } = post;
    switch (post.kind) {
        case "unlock": {
            const names = data.achievements.map((entry) => (entry.secret ? "a secret achievement" : `“${entry.title || entry.id}”`));
            const rest = data.count - Math.min(3, names.length);
            return `unlocked ${names.slice(0, 3).join(", ")}${rest > 0 ? ` and ${rest} more` : ""}`;
        }
        case "completed":
            return "has all achievements of this game";
        case "friend":
            return `and ${data.player.username} are friends now`;
        default:
            return "";
    }
}
function drawPost(post, single) {
    const { player } = post;
    const mine = player?.id === api.user.id;
    const react = async (kind) => {
        if (post.mine === kind) await api.remove(`/activity/${post.id}/reaction`);
        else await api.put(`/activity/${post.id}/reaction`, { kind });
        post.reactions[post.mine] -= 1;
        post.mine = post.mine === kind ? null : kind;
        if (post.mine) post.reactions[kind] = (post.reactions[kind] ?? 0) + 1;
        box.replaceWith(drawPost(post, single));
    };
    const more = () =>
        sheet(null, [
            mine
                ? [
                      "Delete",
                      async () => {
                          if (!(await confirm("Delete this post?", "", "Delete"))) return;
                          await api.remove(`/activity/${post.id}`);
                          if (single) history.back();
                          else box.remove();
                      },
                      "red",
                  ]
                : ["Report", () => reportThis("post", post.id)],
        ]);
    const box = h(
        "article",
        { class: "post" },
        h(
            "header",
            {},
            avatar(player),
            h(
                "span",
                {},
                h("a", { href: link("player", player?.id ?? "") }, player?.username ?? "Deleted account"),
                " ",
                what(post),
                post.game && h("a", { class: "game", href: link("game", post.game.id) }, post.game.name),
                h("small", {}, ago(post.at)),
            ),
            h("button", { class: "dots", type: "button", "aria-label": "More", onclick: guard(more) }, "•••"),
        ),
        post.data.text && h("p", {}, post.data.text),
        post.image && photo(post.image),
        h(
            "footer",
            {},
            Object.entries(REACTIONS).map(([kind, sign]) =>
                h(
                    "button",
                    { type: "button", "aria-pressed": String(post.mine === kind), "aria-label": kind, onclick: guard(() => react(kind)) },
                    sign,
                    post.reactions[kind] > 0 && h("b", {}, String(post.reactions[kind])),
                ),
            ),
            !single && h("a", { href: link("post", post.id) }, plural(post.comments, "comment")),
        ),
    );
    return box;
}
export const drawPosts = (posts) => posts.map((post) => drawPost(post, false));

const activityState = { all: false };
export async function activity() {
    const { all } = activityState;
    const path = (before) => `/activity?${new URLSearchParams({ ...(all ? { all: 1 } : {}), ...(before ? { before } : {}) })}`;
    const posts = await api.get(path());
    const box = h("div", {}, drawPosts(posts));
    const more = button("Older", async () => {
        const next = await api.get(path(posts.at(-1).id));
        posts.push(...next);
        box.append(...drawPosts(next));
        if (next.length < 20) more.remove();
    });
    return {
        title: "Activity",
        root: true,
        right: button("Write", write, "bar-button"),
        body: [
            segments([["friends", "Friends"], ["all", "Everybody"]], all ? "all" : "friends", (value) => {
                activityState.all = value === "all";
                return reload();
            }),
            posts.length ? box : empty("Nothing yet."),
            posts.length >= 20 && more,
        ],
    };
}

/** A text, a photo or both. */
async function write() {
    let file;
    const box = h("dialog", { class: "modal" });
    const preview = h("div", { class: "preview" });
    const area = h("textarea", { name: "text", rows: 5, maxlength: 500, placeholder: "What's new?", "aria-label": "Text" });
    const add = async () => {
        const chosen = await images.choose();
        if (!chosen) return;
        file = await images.shrink(chosen, 1600);
        const address = URL.createObjectURL(file);
        preview.replaceChildren(h("img", { src: address, alt: "The photo" }), h("small", {}, `${Math.ceil(file.size / 1024)} KB`));
    };
    const close = () => {
        box.close();
        box.remove();
    };
    const send = async ({ text }) => {
        const body = { text };
        if (file) body.image = (await api.post("/images", file)).id;
        await api.post("/activity", body);
        close();
        await reload();
    };
    box.append(
        form(
            send,
            h("header", {}, button("Cancel", close, "bar-button"), h("h1", {}, "New Post"), h("button", { class: "bar-button done button" }, "Send")),
            area,
            preview,
            button("Add a Photo", add),
        ),
    );
    document.body.append(box);
    box.showModal();
    area.focus();
}

function commentRows(comments, mayDelete) {
    return comments.map((comment) => {
        const mine = comment.player?.id === api.user.id;
        const actions = () =>
            sheet(null, [
                mine || mayDelete
                    ? ["Delete", async () => {
                          await api.remove(`/comments/${comment.id}`);
                          await reload();
                      }, "red"]
                    : ["Report", () => reportThis("comment", comment.id)],
            ]);
        return h(
            "div",
            { class: "row comment" },
            avatar(comment.player),
            h("span", { class: "row-main" }, h("a", { href: link("player", comment.player?.id ?? "") }, comment.player?.username), h("span", { class: "row-text wrap" }, comment.text), h("small", {}, ago(comment.at))),
            h("button", { class: "dots", type: "button", "aria-label": "More", onclick: guard(actions) }, "•••"),
        );
    });
}
const commentForm = (path) =>
    form(
        async ({ text }) => {
            await api.post(path, { text });
            await reload();
        },
        group(null, [field({ label: "Comment", name: "text", required: true, maxlength: 500, autocomplete: "off" })]),
        submit("Send"),
    );

export async function post(id) {
    const data = await api.get(`/activity/${id}`);
    return {
        title: "Post",
        body: [
            drawPost(data.post, true),
            list("Comments", commentRows(data.comments, data.post.player?.id === api.user.id), "None yet"),
            commentForm(`/activity/${id}/comments`),
        ],
    };
}
export async function profileComments(given) {
    const who = given === "me" ? api.user.id : given;
    const comments = await api.get(`/players/${who}/comments`);
    return {
        title: "Comments",
        body: [commentForm(`/players/${who}/comments`), list(null, commentRows(comments, who === api.user.id), "None yet")],
    };
}

// Messages

const others = (chat) => chat.title || chat.players.map((player) => player.username).join(", ") || "Nobody else";

export async function conversations() {
    const chats = await api.get("/conversations");
    const start = async () => {
        const { friends } = await api.get("/friends");
        const answer = await ask("New message", friends.length ? "To several players, with commas: a group." : "Enter the name of a player.", [
            { label: "Names", name: "names", required: true, value: "" },
            { label: "Title of the group (optional)", name: "title", maxlength: 60 },
        ]);
        if (!answer) return;
        const players = answer.names.split(",").map((name) => name.trim()).filter(Boolean);
        const { id } = await api.post("/conversations", { players, title: answer.title });
        location.hash = link("messages", id);
    };
    return {
        title: "Messages",
        root: true,
        right: button("New", start, "bar-button"),
        body: list(
            null,
            chats.map((chat) =>
                row({
                    title: others(chat),
                    text: chat.last_text ?? "No messages yet",
                    value: ago(chat.updated_at),
                    badge: chat.unread,
                    left: chat.players.length > 1 ? icon("friends") : avatar(chat.players[0]),
                    href: link("messages", chat.id),
                }),
            ),
            "None yet",
        ),
    };
}

export async function conversation(id) {
    const data = await api.get(`/conversations/${id}/messages`);
    const names = new Map(data.players.map((player) => [player.id, player]));
    const rest = data.players.filter((player) => player.id !== api.user.id);
    let last = 0;
    const box = h("div", { class: "bubbles", role: "log" });
    const bubble = (message) => {
        const mine = message.author === api.user.id;
        const press = () =>
            sheet(null, [
                mine
                    ? ["Delete", async () => {
                          await api.remove(`/messages/${message.id}`);
                          element.remove();
                      }, "red"]
                    : ["Report", () => reportThis("message", message.id)],
            ]);
        const element = h(
            "div",
            { class: `bubble ${mine ? "mine" : ""}` },
            !mine && rest.length > 1 && h("small", {}, names.get(message.author)?.username ?? "Deleted account"),
            h("button", { type: "button", title: dateTime(message.at), onclick: guard(press) }, message.text),
            message.game && h("a", { class: "button small", href: link("game", message.game) }, `🎮 ${message.game_name}`),
        );
        return element;
    };
    const add = (messages) => {
        const content = box.closest(".content");
        const below = content && content.scrollHeight - content.scrollTop - content.clientHeight < 80;
        for (const message of messages) {
            if (message.id <= last) continue;
            box.append(bubble(message));
            last = message.id;
        }
        if (below) content.scrollTop = content.scrollHeight;
    };
    add(data.messages);
    // Only what is new, and only while somebody looks.
    let timer;
    let gone = false;
    const look = async () => {
        clearTimeout(timer);
        if (!document.hidden) {
            const next = await api.get(`/conversations/${id}/messages?after=${last}`).catch(() => null);
            if (next && !gone) add(next.messages);
        }
        if (!gone) timer = setTimeout(look, news.poll > 60 ? 45_000 : 7000);
    };
    const input = h("textarea", { name: "text", rows: 1, required: true, maxlength: 2000, placeholder: "Message", "aria-label": "Message" });
    input.addEventListener("keydown", (event) => {
        if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
        event.preventDefault();
        event.target.form.requestSubmit();
    });
    const invite = async () => {
        const games = await api.get(`/players/${api.user.id}/games`);
        if (!games.length) return alert("Not possible", "You haven't played a game yet.");
        const answer = await ask("Invite to a game", "", [{ label: "Game", name: "game", options: games.map((game) => [game.id, game.name]) }], "Invite");
        if (!answer) return;
        await api.post(`/conversations/${id}/messages`, { text: "Let's play this!", game: answer.game });
        await look();
    };
    const more = () =>
        sheet(others({ title: data.title, players: rest }), [
            ...rest.slice(0, 5).map((player) => [`Profile of ${player.username}`, () => void (location.hash = link("player", player.id))]),
            ["Invite to a Game", invite],
            [
                "Leave",
                async () => {
                    if (!(await confirm("Leave this conversation?", "You then can't read it anymore.", "Leave"))) return;
                    await api.remove(`/conversations/${id}`);
                    location.hash = link("messages");
                },
                "red",
            ],
        ]);
    return {
        title: others({ title: data.title, players: rest }),
        look: "chat",
        right: button("More", more, "bar-button"),
        body: box,
        bottom: true,
        footer: form(
            async ({ text }) => {
                await api.post(`/conversations/${id}/messages`, { text });
                input.value = "";
                await look();
                const content = box.closest(".content");
                if (content) content.scrollTop = content.scrollHeight;
            },
            h("div", { class: "writer" }, input, h("button", { class: "button small blue" }, "Send")),
        ),
        shown: () => (timer = setTimeout(look, 7000)),
        leave: () => {
            gone = true;
            clearTimeout(timer);
        },
    };
}

export async function notifications() {
    const data = await api.get("/notifications");
    const [first] = data.notifications;
    if (first && data.unread.notifications) {
        await api.post("/notifications/read", { until: first.id });
        news.unread = { ...data.unread, notifications: 0 };
    }
    return {
        title: "Notifications",
        root: true,
        body: list(
            null,
            data.notifications.map((entry) => {
                const { title, text, left, href } = notificationText(entry);
                return row({ title, text, left, href, value: ago(entry.at), more: entry.read ? "" : "new" });
            }),
            "None yet",
        ),
    };
}

// Challenges

const challengeState = { past: false };
export async function challenges() {
    const { past } = challengeState;
    const rows = await api.get(`/challenges${past ? "?past=1" : ""}`);
    return {
        title: "Challenges",
        look: "felt",
        body: [
            segments([["now", "Now"], ["past", "Over"]], past ? "past" : "now", (value) => {
                challengeState.past = value === "past";
                return reload();
            }),
            list(
                null,
                rows.map((entry) => row({ title: entry.title, text: `${entry.game_name} · ${plural(entry.members, "player")}`, value: past ? ago(entry.ends) : `until ${dateTime(entry.ends)}`, left: icon("trophy"), href: link("challenge", entry.id) })),
                "None. You can begin one on the page of a game.",
            ),
        ],
    };
}
export async function challenge(id) {
    const data = await api.get(`/challenges/${id}`);
    const over = data.ends * 1000 < Date.now();
    const change = async () => {
        if (data.joined) await api.remove(`/challenges/${id}/member`);
        else await api.put(`/challenges/${id}/member`);
        await reload();
    };
    const value = (entry) => (data.leaderboard ? score(entry.value, data.format) : dateTime(entry.value));
    return {
        title: "Challenge",
        look: "felt",
        body: [
            group(null, [
                row({ title: data.title, text: `from ${data.player?.username ?? "a deleted account"}`, left: icon("trophy") }),
                data.text && h("div", { class: "row text" }, data.text),
                row({ title: data.leaderboard ? "Best score" : "Who is first", value: data.goal }),
                row({ title: data.game_name, href: link("game", data.game), left: icon("games") }),
                row({ title: over ? "Over since" : "Until", value: dateTime(data.ends) }),
            ]),
            !over && button(data.joined ? "Leave" : "Take Part", change, data.joined ? "" : "blue"),
            list(
                "Results",
                data.ranking.map((entry, index) => playerRow(entry.player, { value: value(entry), left: [h("span", { class: "place" }, String(index + 1)), avatar(entry.player)] })),
                "None yet",
            ),
        ],
    };
}
