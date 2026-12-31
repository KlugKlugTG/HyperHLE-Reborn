// Followers, reports, challenges and notifications.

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

export async function following() {
    const data = await api.get("/following");
    const unblock = (player) => async () => {
        await api.remove(`/blocked/${player.id}`);
        await reload();
    };
    return {
        title: "Following",
        look: "felt",
        body: [
            list("You follow", data.following.map((player) => playerRow(player)), "Nobody yet. Tap “Follow” on the profile of an author."),
            list("They follow you", data.followers.map((player) => playerRow(player)), "Nobody yet"),
            data.blocked.length > 0 &&
                group("Blocked", data.blocked.map((player) => row({ title: player.username, left: avatar(player), value: "Unblock", press: unblock(player) }))),
        ],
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
