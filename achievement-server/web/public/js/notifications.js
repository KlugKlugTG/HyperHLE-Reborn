// What notifications say.

import { avatar, icon, link } from "./ui.js";

/** What the server told last. */
export const news = {
    last: null,
    unread: { notifications: 0, requests: 0, messages: 0 },
    poll: 20,
};

const SANCTIONS = {
    warning: "a warning",
    mute: "You can't write for now",
    social: "Social features are off for you",
    leaderboards: "You are not in leaderboards",
    suspension: "Your account is suspended",
    ban: "Your account is banned",
};
export const sanctionName = (kind) =>
    ({ warning: "Warning", mute: "Muted", social: "No social features", leaderboards: "Not in leaderboards", suspension: "Suspended", ban: "Banned" })[kind] ?? kind;

/** {title, text, href, left} */
export function notificationText({ kind, data }) {
    const name = data.player?.username;
    const from = (title, text, href) => ({ title, text, href, left: avatar(data.player) });
    const system = (title, text, href, image = "bell") => ({ title, text, href, left: icon(image) });
    const post = data.post && link("post", data.post);
    switch (kind) {
        case "friend_request":
            return from("Friend request", name, link("friends"));
        case "friend_accepted":
            return from("New friend", `${name} is your friend now`, link("player", data.player.id));
        case "follower":
            return from("New follower", name, link("player", data.player.id));
        case "reaction":
            return from("Reaction", `${name} reacted to your post`, post);
        case "comment":
            return from(`${name} wrote`, data.text, post ?? link("player", "me", "comments"));
        case "sanction":
            return system(data.what === "warning" ? "You got a warning" : SANCTIONS[data.what], data.reason, link("settings", "appeal"), "admin");
        case "sanction_lifted":
            return system("Good news", `No longer: ${sanctionName(data.what)}`, null, "admin");
        case "appeal":
            return system(data.granted ? "Your appeal was granted" : "Your appeal was refused", data.answer, link("settings", "appeal"), "admin");
        case "cleaned":
            return system(`Your ${{ avatar: "picture", bio: "text", username: "name" }[data.what]} was removed`, data.reason, null, "admin");
        case "removed":
            return system("A result was removed", data.reason, link("game", data.game), "admin");
        case "report":
            return system("Your report", data.status === "resolved" ? "Thank you. We did something about it." : "We looked at it and found nothing wrong.", null, "admin");
        case "role":
            return system("Your role", `You are ${data.role === "user" ? "a member" : `${/^[aeiou]/.test(data.role) ? "an" : "a"} ${data.role}`} now`, null, "admin");
        case "badge":
            return system("New badge", data.title ?? data.badge, link("me"), "trophy");
        case "contribution":
            return system("Your contribution", `${data.game}: ${data.accept ? "accepted, thank you" : "not accepted"}`, link("settings", "contribute"), "trophy");
        case "recovery_code":
            return system("Security", "An administrator made a recovery code for your account", null, "admin");
        case "usage":
            return system("Close to a limit", Object.entries(data.shares).map(([key, share]) => `${key} ${Math.round(share * 100)}%`).join(", "), link("admin"), "admin");
        case "backup_failed":
        case "backup_late":
            return system("The weekly backup didn't work", data.error ?? "The last one is more than a week old", link("admin"), "admin");
    }
    return system("Notification", kind);
}
