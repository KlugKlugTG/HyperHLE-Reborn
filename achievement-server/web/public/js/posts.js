// Posts with votes, and the comments below them.

import * as api from "./api.js";
import * as images from "./images.js";
import { reload } from "./main.js";
import { reportThis } from "./social.js";
import {
    ago, avatar, button, confirm, empty, field, form, group, guard, h, icon, link, list, plural, segments, select, sheet, submit,
} from "./ui.js";

const PAGE = 30;

/** Addresses in texts can be tapped. Everything stays text. */
function linked(text) {
    return text.split(/(https?:\/\/[^\s<>"]+[^\s<>".,;:!?)\]}'])/).map((part, index) =>
        index % 2 ? h("a", { href: part, target: "_blank", rel: "noopener noreferrer nofollow ugc" }, part) : part,
    );
}

function photo({ id, width, height }) {
    const image = h("img", { class: "photo", alt: "Photo", width, height });
    api.picture(id).then(
        (address) => (image.src = address),
        () => image.replaceWith(empty("This photo isn't there anymore.")),
    );
    return image;
}

/** `thing` is a post or a comment, with "score" and "vote". */
function votes(thing, path) {
    const number = h("b", {}, thing.score.toLocaleString());
    const set = async (value) => {
        Object.assign(thing, await api.put(`${path}/vote`, { value: thing.vote === value ? 0 : value }));
        number.textContent = thing.score.toLocaleString();
        up.setAttribute("aria-pressed", String(thing.vote === 1));
        down.setAttribute("aria-pressed", String(thing.vote === -1));
    };
    const arrow = (value, label) =>
        h(
            "button",
            { type: "button", class: label, "aria-label": label === "up" ? "Vote up" : "Vote down", "aria-pressed": String(thing.vote === value), onclick: guard(() => set(value)) },
            icon("arrow"),
        );
    const [up, down] = [arrow(1, "up"), arrow(-1, "down")];
    return h("span", { class: "votes" }, up, number, down);
}

function drawPost(post, single) {
    const { player } = post;
    const mine = player?.id === api.user.id;
    const path = `/posts/${post.id}`;
    const follow = async () => {
        if (player.following) await api.remove(`/following/${player.id}`);
        else await api.put(`/following/${player.id}`);
        await reload();
    };
    const actions = () =>
        sheet(
            null,
            mine
                ? [
                      ["Change the Text", () => write(null, post)],
                      [
                          "Delete",
                          async () => {
                              if (!(await confirm("Delete this post?", "The comments go with it.", "Delete"))) return;
                              await api.remove(path);
                              if (single) location.hash = link("posts");
                              else box.remove();
                          },
                          "red",
                      ],
                  ]
                : [
                      player && [`${player.following ? "Unfollow" : "Follow"} ${player.username}`, follow],
                      ["Report", () => reportThis("post", post.id)],
                  ].filter(Boolean),
        );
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
                h("small", {}, post.game && [h("a", { href: link("game", post.game.id) }, post.game.name), " · "], ago(post.at), post.edited_at && " · changed"),
            ),
            h("button", { class: "dots", type: "button", "aria-label": "More", onclick: guard(actions) }, "•••"),
        ),
        h("h3", {}, single ? post.title : h("a", { href: link("post", post.id) }, post.title)),
        post.image && photo(post.image),
        post.text && h("p", { class: single ? "" : "short" }, linked(post.text)),
        h(
            "footer",
            {},
            votes(post, path),
            h("a", { href: link("post", post.id) }, icon("messages"), plural(post.comments, "comment")),
        ),
    );
    return box;
}
export const drawPosts = (posts) => posts.map((post) => drawPost(post, false));

/** Posts, and a button for the next ones. */
function pages(first, query) {
    const box = h("div", {}, drawPosts(first));
    if (first.length < PAGE) return box;
    let page = 1;
    const more = button("More Posts", async () => {
        const next = await api.get(`/posts?${query}&page=${page++}`);
        box.append(...drawPosts(next));
        if (next.length < PAGE) more.remove();
    });
    return [box, more];
}

const state = { feed: "all", sort: "hot", period: "week" };
export async function posts() {
    const set = (changes) => {
        Object.assign(state, changes);
        return reload();
    };
    const query = new URLSearchParams({ sort: state.sort });
    if (state.feed === "following") query.set("following", "1");
    if (state.sort === "top") query.set("period", state.period);
    const first = await api.get(`/posts?${query}`);
    return {
        title: "Posts",
        root: true,
        right: button("Write", () => write(), "bar-button"),
        body: [
            segments([["all", "All"], ["following", "Following"]], state.feed, (feed) => set({ feed })),
            segments([["hot", "Hot"], ["new", "New"], ["top", "Top"]], state.sort, (sort) => set({ sort })),
            state.sort === "top" &&
                segments([["day", "Today"], ["week", "Week"], ["month", "Month"], ["all", "All Time"]], state.period, (period) => set({ period })),
            first.length
                ? pages(first, query)
                : empty(state.feed === "following" ? "Nothing yet. Follow an author: tap ••• on a post." : "Nothing yet. Write the first post!"),
        ],
    };
}
export async function byAuthor(who) {
    const query = new URLSearchParams({ sort: "new", author: who });
    const first = await api.get(`/posts?${query}`);
    return { title: "Posts", body: first.length ? pages(first, query) : empty("None yet") };
}

/** A new post, about a game if there is one, or another text for an old one. */
export async function write(game, old) {
    let file;
    const games = old ? [] : await api.get(`/players/${api.user.id}/games`);
    if (game && !games.some(({ id }) => id === game.id)) games.unshift(game);
    const box = h("dialog", { class: "modal" });
    const preview = h("div", { class: "preview" });
    const add = async () => {
        const chosen = await images.choose();
        if (!chosen) return;
        file = await images.shrink(chosen, 1600);
        preview.replaceChildren(
            h("img", { src: URL.createObjectURL(file), alt: "The photo" }),
            h("small", {}, `${Math.ceil(file.size / 1024)} KB`),
        );
    };
    const close = () => {
        box.close();
        box.remove();
    };
    const send = async ({ title, text, about }) => {
        if (old) {
            await api.patch(`/posts/${old.id}`, { text });
            close();
            return reload();
        }
        const body = { title, text };
        if (about) body.game = about;
        if (file) body.image = (await api.post("/images", file)).id;
        const { id } = await api.post("/posts", body);
        close();
        location.hash = link("post", id);
    };
    const title = h("input", { name: "title", required: true, maxlength: 200, placeholder: "Title", "aria-label": "Title", autocomplete: "off" });
    const area = h("textarea", { name: "text", rows: 7, maxlength: 10_000, placeholder: "Text (optional)", "aria-label": "Text", value: old?.text ?? "" });
    box.append(
        form(
            send,
            h("header", {}, button("Cancel", close, "bar-button"), h("h1", {}, old ? "Change Post" : "New Post"), h("button", { class: "bar-button done button" }, old ? "Save" : "Post")),
            !old && title,
            area,
            preview,
            !old && games.length > 0 &&
                group(null, [select({ label: "About", name: "about", value: game?.id ?? "", options: [["", "No game"], ...games.map(({ id, name }) => [id, name])] })]),
            !old && button("Add a Photo", add),
        ),
    );
    document.body.append(box);
    box.showModal();
    (old ? area : title).focus();
}

// Comments

const order = { sort: "best" };

function answerForm(path, parent, done) {
    return form(
        async ({ text }) => {
            await api.post(path, parent ? { text, parent } : { text });
            await reload();
        },
        group(null, [field({ label: parent ? "Answer" : "Comment", name: "text", type: "area", rows: 2, required: true, maxlength: 5000 })]),
        h("div", { class: "buttons-row" }, done && button("Cancel", done, "small"), submit("Send", "small blue")),
    );
}

function drawComment(entry, children, path) {
    const mine = entry.player?.id === api.user.id;
    const below = h("div", { class: "answer" });
    const answer = () => {
        const close = () => below.replaceChildren();
        below.replaceChildren(answerForm(path, entry.id, close));
        below.querySelector("textarea").focus();
    };
    const change = () => {
        const edit = form(
            async ({ text }) => {
                await api.patch(`/comments/${entry.id}`, { text });
                await reload();
            },
            group(null, [field({ label: "Comment", name: "text", type: "area", required: true, maxlength: 5000, value: entry.text })]),
            h("div", { class: "buttons-row" }, button("Cancel", () => below.replaceChildren(), "small"), submit("Save", "small blue")),
        );
        below.replaceChildren(edit);
    };
    const actions = () =>
        sheet(
            null,
            mine
                ? [
                      ["Change", change],
                      [
                          "Delete",
                          async () => {
                              await api.remove(`/comments/${entry.id}`);
                              await reload();
                          },
                          "red",
                      ],
                  ]
                : [["Report", () => reportThis("comment", entry.id)]],
        );
    // Tapping the line folds everything below it.
    return h(
        "details",
        { class: "comment", open: true },
        h(
            "summary",
            {},
            entry.gone ? h("em", {}, "Deleted") : [avatar(entry.player, "tiny"), h("a", { href: link("player", entry.player?.id ?? "") }, entry.player?.username ?? "Deleted account")],
            h("small", {}, ago(entry.at), entry.edited_at && " · changed"),
        ),
        !entry.gone && h("p", {}, linked(entry.text)),
        !entry.gone &&
            h(
                "footer",
                {},
                votes(entry, `/comments/${entry.id}`),
                h("button", { type: "button", class: "plain", onclick: answer }, "Answer"),
                h("button", { class: "dots", type: "button", "aria-label": "More", onclick: guard(actions) }, "•••"),
            ),
        below,
        children.length > 0 && h("div", { class: "answers" }, children),
    );
}

export async function post(id) {
    const { post, comments } = await api.get(`/posts/${id}?sort=${order.sort}`);
    const path = `/posts/${id}/comments`;
    const below = new Map();
    for (const entry of comments) below.set(entry.parent, [...(below.get(entry.parent) ?? []), entry]);
    const draw = (parent) =>
        (below.get(parent) ?? [])
            .map((entry) => [entry, draw(entry.id)])
            // A gap without answers is of no use.
            .filter(([entry, children]) => !entry.gone || children.length)
            .map(([entry, children]) => drawComment(entry, children, path));
    const tree = draw(null);
    return {
        title: "Post",
        body: [
            drawPost(post, true),
            answerForm(path),
            tree.length
                ? [
                      segments([["best", "Best"], ["new", "New"]], order.sort, (sort) => {
                          order.sort = sort;
                          return reload();
                      }),
                      h("div", { class: "comments" }, tree),
                  ]
                : list("Comments", [], "None yet"),
        ],
    };
}
