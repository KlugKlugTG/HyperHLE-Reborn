// Moderation and administration. The server decides what is allowed: hiding
// something here is only for order.

import * as api from "./api.js";
import { reload } from "./main.js";
import { sanctionName } from "./notifications.js";
import {
    PROVIDERS, ago, alert, ask, avatar, button, confirm, date, dateTime, field, form, group, guard, h, icon, link, list,
    progress, row, segments, select, sheet, submit, toggle,
} from "./ui.js";

const RANKS = { user: 1, contributor: 2, moderator: 3, administrator: 4, owner: 5 };
const rank = () => RANKS[api.user.role];
const isAdmin = () => rank() >= RANKS.administrator;
const reason = { label: "Reason", name: "reason", required: true, minlength: 3, maxlength: 1000 };
const megabytes = (bytes) => `${(bytes / 1024 / 1024).toFixed(1)} MB`;

/** Asks for the second factor if this session hasn't proven it yet. */
async function load(action) {
    for (;;) {
        try {
            return await action();
        } catch (error) {
            if (error.code === "mfa_setup") {
                location.hash = "#/settings/security";
                throw new Error("This part needs two-factor authentication. Please turn it on first.");
            }
            if (error.code !== "mfa_required") throw error;
            const answer = await ask("Administration", "Enter the code from your authenticator app.", [
                { label: "Code", name: "code", inputmode: "numeric", autocomplete: "one-time-code", required: true },
            ]);
            if (!answer) throw new Error("This part needs a code.");
            await api.post("/auth/mfa", answer);
        }
    }
}
/** Asks for a reason, does it, and shows the new state. */
async function decide(title, text, path, body = {}, fields = []) {
    const answer = await ask(title, text, [...fields, reason], "OK");
    if (!answer) return false;
    await api.post(path, { ...body, ...answer });
    await reload();
    return true;
}

export async function overview() {
    const data = await load(() => api.get("/admin/overview"));
    const { waiting, statistics, usage, backups } = data;
    const page = (title, name, badge, image) => row({ title, href: link("admin", name), badge, left: icon(image) });
    const limits = {
        requests: "Requests today",
        rows_read: "Database: read today",
        rows_written: "Database: written today",
        writes: "Photos in R2: changes this month",
        reads: "Photos in R2: read this month",
        database: "Size of the database",
    };
    const [last] = backups.list;
    const backupNow = async () => {
        await api.post("/admin/backup");
        await alert("The backup begins", "It is made in small steps and takes some hours.");
        await reload();
    };
    return {
        title: "Administration",
        root: true,
        body: [
            group("Waiting", [
                page("Reports", "reports", waiting.reports, "bell"),
                page("Appeals", "appeals", waiting.appeals, "messages"),
                page("Odd results", "suspicious", waiting.suspicious, "ranking"),
                isAdmin() && page("Contributions", "contributions", waiting.contributions, "trophy"),
            ]),
            group("Members", [
                page("Users", "users", 0, "friends"),
                isAdmin() && page("Invitations", "invitations", 0, "me"),
                page("Badges", "badges", 0, "trophy"),
            ]),
            isAdmin() && group("Platform", [page("Announcements", "announcements", 0, "activity"), page("Settings", "settings", 0, "settings"), page("Games", "games", 0, "games")]),
            group("Records", [page("Audit log", "audit", 0, "activity"), isAdmin() && page("Security", "security", 0, "admin"), isAdmin() && page("Errors", "errors", statistics.errors, "statistics")]),
            group(
                "Free plan",
                Object.entries(limits).map(([name, title]) => {
                    const share = usage.shares[name];
                    return h("div", { class: `row limit ${share >= 0.85 ? "danger" : share >= 0.7 ? "careful" : ""}` }, h("span", { class: "row-main" }, h("span", { class: "row-title" }, title), progress(share * 100)), h("span", { class: "row-value" }, `${(share * 100).toFixed(1)}%`));
                }),
                "From 70% on, administrators get a notification. From 85% on, there are no new photos and clients ask less often. Nothing here can cost money.",
            ),
            group("Backup", [
                row({ title: "State", value: !backups.configured ? "Not set up" : !last ? "Soon" : last.error ? "Failed" : last.finished_at ? "Works" : "Running", right: h("i", { class: `light ${last?.finished_at && !last.error ? "green" : backups.configured && !last?.error ? "yellow" : "red"}` }) }),
                last && row({ title: "Last one", value: dateTime(last.finished_at ?? last.started_at), text: last.error }),
                backups.configured && isAdmin() && row({ title: "Back up now", press: backupNow }),
            ], backups.configured ? "Once a week, encrypted, in a private repository." : "Without backups, data can be lost. See docs/backups.md."),
            group("Now", [
                row({ title: "Members", value: statistics.players }),
                row({ title: "New today", value: statistics.new_players }),
                row({ title: "Online", value: statistics.online }),
                row({ title: "Photos", value: `${statistics.images} · ${megabytes(statistics.image_bytes)}` }),
            ]),
        ],
    };
}

const PAGES = { users, reports, appeals, suspicious, contributions, invitations, badges, announcements, settings, games, audit, security, errors };
export function page(name) {
    if (!Object.hasOwn(PAGES, name)) throw new Error("There is no such page");
    return load(() => PAGES[name]());
}

async function users() {
    const results = h("div");
    const find = async (q = "") => {
        const rows = await api.get(`/admin/users?q=${encodeURIComponent(q)}`);
        results.replaceChildren(
            list(null, rows.map((entry) =>
                row({
                    title: entry.username,
                    text: [entry.role, entry.github_login && `GitHub: ${entry.github_login}`, ...entry.sanctions.map(sanctionName)].filter(Boolean).join(" · "),
                    value: ago(entry.last_seen),
                    left: avatar(entry),
                    href: link("admin", "user", entry.id),
                }),
            ), "Nobody"),
        );
    };
    await find();
    const input = h("input", { type: "search", placeholder: "Name, GitHub or number", "aria-label": "Search", onchange: guard(() => find(input.value)) });
    return { title: "Users", body: [h("div", { class: "search" }, input), results] };
}

export const user = (id) =>
    load(async () => {
        const [data, badges] = await Promise.all([api.get(`/admin/users/${id}`), api.get("/admin/badges")]);
        const path = `/admin/users/${id}`;
        const above = rank() > RANKS[data.role];
        const punish = async () => {
            const answer = await ask("Sanction", `For ${data.username}. They see the reason.`, [
                { label: "Kind", name: "kind", options: ["warning", "mute", "social", "leaderboards", "suspension", ...(isAdmin() ? ["ban"] : [])].map((kind) => [kind, sanctionName(kind)]) },
                { label: "Time", name: "hours", options: [["1", "One hour"], ["24", "One day"], ["168", "One week"], ["720", "30 days"], ["", "Without an end"]] },
                reason,
            ]);
            if (!answer) return;
            const { hours, ...body } = answer;
            await api.post(`${path}/sanctions`, hours ? { ...body, hours: Number(hours) } : body);
            await reload();
        };
        const typed = { label: `Type “${data.username}”`, name: "confirm", required: true };
        const setRole = async () => {
            const roles = api.user.role === "owner" ? ["user", "contributor", "moderator", "administrator"] : ["user", "contributor"];
            await decide("Role", "Moderators and administrators need two-factor authentication.", `${path}/role`, {}, [{ label: "Role", name: "role", options: roles.map((role) => [role, role]) }, typed]);
        };
        const recovery = async () => {
            const answer = await ask("Recovery code", "Only if you know that it is really them who asks: call them, or meet them.", [reason]);
            if (!answer) return;
            const { code } = await api.post(`${path}/recovery-code`, answer);
            await alert("Recovery code", `${code}\n\nIt works once, for 24 hours, under “I can't sign in”.`);
        };
        const giveBadge = async () => {
            if (!badges.length) return alert("There are no badges yet", "Make one under Badges.");
            const answer = await ask("Badge", "", [{ label: "Badge", name: "badge", options: badges.map((badge) => [badge.id, badge.title]) }]);
            if (!answer) return;
            await api.put(`${path}/badges/${answer.badge}`);
            await reload();
        };
        const remove = async () => {
            const answer = await ask("Delete this account?", "Everything of this member is deleted. This can't be undone.", [typed, reason], "Delete");
            if (!answer) return;
            await api.post(`${path}/delete`, answer);
            location.hash = link("admin", "users");
        };
        return {
            title: data.username,
            body: [
                group(null, [
                    row({ title: data.username, text: data.role, left: avatar(data, "large"), href: link("player", id) }),
                    row({ title: "Member since", value: date(data.created_at) }),
                    row({ title: "Seen", value: ago(data.last_seen) }),
                    row({ title: "GitHub", value: data.github_login ? `${data.github_login} (${data.github_id})` : "–" }),
                    row({ title: "Two factors", value: data.totp_enabled ? "On" : "Off" }),
                    row({ title: "Odd results", value: data.suspicious }),
                ]),
                above &&
                    group("Moderation", [
                        row({ title: "Sanction", press: punish }),
                        data.avatar && row({ title: "Remove picture", press: () => decide("Remove picture", "", `${path}/clean`, { what: "avatar" }) }),
                        data.bio && row({ title: "Remove text", text: data.bio, press: () => decide("Remove text", data.bio, `${path}/clean`, { what: "bio" }) }),
                        row({ title: "Replace name", press: () => decide("Replace name", "", `${path}/clean`, { what: "username" }) }),
                    ]),
                above && isAdmin() &&
                    group("Administration", [
                        row({ title: "Role", value: data.role, press: setRole }),
                        row({ title: data.verified ? "Not verified anymore" : "Verify", press: () => decide("Verified", "", `${path}/verified`, { verified: !data.verified }) }),
                        row({ title: "Give a badge", press: giveBadge }),
                        ...data.badges.map(({ badge }) => row({ title: `Take the badge “${badge}”`, press: async () => {
                            await api.remove(`${path}/badges/${badge}`);
                            await reload();
                        } })),
                        row({ title: "Sign out everywhere", press: () => decide("Sign out", "", `${path}/sign-out`) }),
                        row({ title: "Make a recovery code", press: recovery }),
                        api.user.role === "owner" && row({ title: "Reset two factors", press: () => decide("Reset two factors", "Also removes the recovery codes.", `${path}/reset-mfa`, {}, [typed]) }),
                        row({ title: "Delete account", press: remove, more: "red" }),
                    ]),
                list("Sanctions", data.sanctions.map((entry) => {
                    const over = entry.lifted_at || (entry.until && entry.until * 1000 < Date.now());
                    return row({ title: sanctionName(entry.kind), text: `${entry.reason} (${entry.actor_name ?? "deleted account"})`, value: over ? "Over" : entry.until ? `until ${dateTime(entry.until)}` : "No end", press: over || !above ? undefined : () => decide("Lift this sanction?", sanctionName(entry.kind), `/admin/sanctions/${entry.id}/lift`) });
                }), "None"),
                data.reports.length > 0 && group("Reports about them", data.reports.map((entry) => row({ title: entry.reason, text: entry.text, value: entry.status }))),
                data.sessions && group("Devices", data.sessions.map((entry) => row({ title: entry.device_name, value: ago(entry.last_used) }))),
                data.security_events?.length > 0 && group("Security", data.security_events.slice(0, 15).map((entry) => row({ title: entry.kind, text: entry.address, value: ago(entry.at) }))),
            ],
        };
    });

const reportState = { status: "open" };
async function reports() {
    const rows = await api.get(`/admin/reports?status=${reportState.status}`);
    const act = (entry) =>
        sheet(`${entry.target_kind} of ${entry.owner_name ?? "a deleted account"}`, [
            entry.target_kind !== "user" && ["Remove it", () => decide("Remove", "Nobody sees it anymore.", `/admin/content/${entry.target_kind}/${entry.target}`, { removed: true }), "red"],
            entry.target_kind !== "user" && ["Show it again", () => decide("Show again", "", `/admin/content/${entry.target_kind}/${entry.target}`, { removed: false })],
            entry.target_kind === "post" && ["Look at the post", () => void (location.hash = link("post", entry.target))],
            entry.owner && ["Look at the member", () => void (location.hash = link("admin", "user", entry.owner))],
            entry.status === "open" && ["Done: something was wrong", () => decide("Resolved", "", `/admin/reports/${entry.id}`, { status: "resolved" }), "blue"],
            entry.status === "open" && ["Done: nothing was wrong", () => decide("Dismissed", "", `/admin/reports/${entry.id}`, { status: "dismissed" })],
        ].filter(Boolean));
    const shown = ({ snapshot }) => {
        if (snapshot.title) return [snapshot.title, snapshot.text].filter(Boolean).join("\n\n");
        return snapshot.text ?? `${snapshot.username}: ${snapshot.bio}`;
    };
    const image = ({ snapshot }) => {
        if (!snapshot.image) return null;
        const element = h("img", { class: "photo", alt: "Reported picture" });
        api.picture(snapshot.image).then((address) => (element.src = address), () => element.remove());
        return element;
    };
    return {
        title: "Reports",
        body: [
            segments([["open", "Open"], ["resolved", "Resolved"], ["dismissed", "Dismissed"]], reportState.status, (status) => {
                reportState.status = status;
                return reload();
            }),
            rows.length
                ? rows.map((entry) =>
                      group(`${entry.reason} · ${ago(entry.at)}`, [
                          h("div", { class: "row text" }, h("b", {}, `${entry.owner_name ?? "Deleted account"}: `), shown(entry), image(entry)),
                          entry.text && row({ title: `${entry.reporter_name ?? "Someone"} says`, text: entry.text }),
                          entry.answer && row({ title: "Answer", text: entry.answer }),
                          row({ title: "Actions", press: () => act(entry) }),
                      ]),
                  )
                : list(null, [], "None"),
        ],
    };
}
async function appeals() {
    const rows = await api.get("/admin/appeals");
    return {
        title: "Appeals",
        body: rows.length
            ? rows.map((entry) =>
                  group(`${entry.username} · ${sanctionName(entry.kind)}`, [
                      h("div", { class: "row text" }, entry.text),
                      row({ title: "The decision", text: entry.reason, value: entry.actor_name }),
                      row({ title: "Grant", press: () => decide("Grant", "The sanction ends.", `/admin/appeals/${entry.id}`, { granted: true }) }),
                      row({ title: "Refuse", press: () => decide("Refuse", "The sanction stays.", `/admin/appeals/${entry.id}`, { granted: false }) }),
                  ]),
              )
            : list(null, [], "None"),
    };
}
async function suspicious() {
    const rows = await api.get("/admin/suspicious");
    const why = { burst: "Very many at once", too_early: "Too early for the play time", impossible: "Outside of what the game allows", abnormal: "Far better than everybody else" };
    const judge = (entry) => {
        const { user_id, game, provider, subject, score } = entry;
        const body = { user_id, game, provider, subject, ...(score ? { score } : {}) };
        return sheet(`${entry.username}: ${subject}`, [
            ["Accept it", () => decide("Accept", "It counts for rankings then.", "/admin/judge", { ...body, verdict: "accept" }), "blue"],
            ["Remove it", () => decide("Remove", "The member gets a notification.", "/admin/judge", { ...body, verdict: "remove" }), "red"],
            ["Look at the member", () => void (location.hash = link("admin", "user", user_id))],
        ]);
    };
    return {
        title: "Odd Results",
        body: list(null, rows.map((entry) => row({ title: `${entry.username}: ${entry.value}`, text: `${entry.game_name} · ${PROVIDERS[entry.provider]} · ${entry.subject} · ${why[entry.suspicion] ?? entry.suspicion}`, value: ago(entry.at), press: () => judge(entry) })), "None", "They don't count for rankings until someone has looked at them."),
    };
}
async function contributions() {
    const rows = await api.get("/admin/contributions");
    return {
        title: "Contributions",
        body: rows.length
            ? rows.map((entry) =>
                  group(`${entry.data.name} · ${entry.username ?? "deleted account"}`, [
                      row({ title: entry.game, text: entry.comment }),
                      h("div", { class: "row text" }, h("pre", {}, JSON.stringify(entry.data.services, null, 2))),
                      row({ title: "Accept", press: () => decide("Accept", "It replaces what is there for this game.", `/admin/contributions/${entry.id}`, { accept: true }) }),
                      row({ title: "Refuse", press: () => decide("Refuse", "", `/admin/contributions/${entry.id}`, { accept: false }) }),
                  ]),
              )
            : list(null, [], "None"),
    };
}
async function invitations() {
    const rows = await api.get("/admin/invitations");
    const create = async () => {
        const answer = await ask("New invitation", "For one person.", [{ label: "For whom", name: "note", required: true, maxlength: 100 }, { label: "Valid for", name: "days", options: [["7", "One week"], ["30", "30 days"], ["1", "One day"]] }]);
        if (!answer) return;
        const { code, link } = await api.post("/admin/invitations", { note: answer.note, days: Number(answer.days) });
        const copy = await alert("Send this", `${link}\n\nor the code ${code}\n\nIt is shown only now.`, [["Copy", "copy"], ["Done", null]]);
        if (copy) await navigator.clipboard.writeText(link);
        await reload();
    };
    return {
        title: "Invitations",
        right: button("+", create, "bar-button"),
        body: list(null, rows.map((entry) => {
            const state = entry.used_by ?? (entry.expires * 1000 < Date.now() ? "Expired" : "Not used yet");
            const withdraw = async () => {
                if (!(await confirm("Withdraw?", entry.note, "Withdraw"))) return;
                await api.remove(`/admin/invitations/${entry.id}`);
                await reload();
            };
            return row({ title: entry.note, text: `by ${entry.created_by ?? "deleted account"} · until ${date(entry.expires)}`, value: state, press: entry.used_by ? undefined : withdraw });
        }), "None yet. Tap + to invite someone."),
    };
}
async function badges() {
    const rows = await api.get("/admin/badges");
    const edit = async (badge) => {
        const answer = await ask(badge ? "Change badge" : "New badge", "", [
            !badge && { label: "Identifier, such as beta-tester", name: "id", required: true, pattern: "[a-z0-9\\-]{2,40}" },
            { label: "Title", name: "title", required: true, maxlength: 100, value: badge?.title ?? "" },
            { label: "Text", name: "text", maxlength: 200, value: badge?.text ?? "" },
            { label: "Color", name: "color", options: ["gold", "silver", "bronze", "blue", "green", "red", "purple"].map((color) => [color, color]) },
        ].filter(Boolean));
        if (!answer) return;
        const { id = badge?.id, ...body } = answer;
        await api.put(`/admin/badges/${id}`, body);
        await reload();
    };
    return {
        title: "Badges",
        right: isAdmin() ? button("+", () => edit(null), "bar-button") : undefined,
        body: list(null, rows.map((badge) => row({ title: badge.title, text: badge.text, left: h("span", { class: `ribbon ${badge.color}` }, badge.id), press: isAdmin() ? () => edit(badge) : undefined })), "None yet"),
    };
}
async function announcements() {
    const rows = await api.get("/announcements");
    const send = async (values) => {
        await api.post("/admin/announcements", values);
        await reload();
    };
    return {
        title: "Announcements",
        body: [
            form(send, group("New", [field({ label: "Title", name: "title", required: true, minlength: 3, maxlength: 100 }), field({ label: "Text", name: "text", type: "area", required: true, maxlength: 5000 })]), submit("Publish")),
            list(null, rows.map((entry) => row({ title: entry.title, text: entry.text, value: date(entry.at), press: async () => {
                if (!(await confirm("Withdraw?", entry.title, "Withdraw"))) return;
                await api.remove(`/admin/announcements/${entry.id}`);
                await reload();
            } })), "None"),
        ],
    };
}
async function settings() {
    const values = await api.get("/admin/settings");
    const set = async (key, value) => {
        const answer = await ask("Change this setting?", "", [reason]);
        if (answer) await api.put(`/admin/settings/${key}`, { value, ...answer });
        await reload();
    };
    const owner = api.user.role === "owner";
    const names = { open: "Everybody", invitation: "With an invitation", closed: "Nobody" };
    return {
        title: "Settings",
        body: [
            group("New accounts", [
                owner
                    ? select({ label: "Who can join", name: "registration", value: values.registration, options: Object.entries(names), onchange: guard((value) => set("registration", value)) })
                    : row({ title: "Who can join", value: names[values.registration] }),
            ], owner ? null : "Only the owner can change this."),
            group("Features", [
                toggle({ label: "Posts and comments", value: values.posts, onchange: (value) => set("posts", value) }),
                toggle({ label: "Challenges", value: values.challenges, onchange: (value) => set("challenges", value) }),
            ]),
            group(null, [toggle({ label: "Maintenance", value: values.maintenance, onchange: (value) => set("maintenance", value) })], "Devices then keep new results and send them later."),
            form(({ rules }) => set("rules", rules), group("Rules", [field({ label: "Text", name: "rules", type: "area", value: values.rules, maxlength: 20000 })], "Shown to everybody who wants to join."), submit("Save Rules")),
        ],
    };
}
async function games() {
    const rows = await api.get("/games");
    const change = async (game) => {
        const answer = await ask("Change game", game.id, [{ label: "Name", name: "name", value: game.name, required: true, maxlength: 100 }, { label: "Visible", name: "hidden", options: [["", "Visible"], ["1", "Hidden"]] }, reason]);
        if (!answer) return;
        await api.patch(`/admin/games/${encodeURIComponent(game.id)}`, { ...answer, hidden: !!answer.hidden });
        await reload();
    };
    const send = async ({ data }) => {
        let parsed;
        try {
            parsed = JSON.parse(data);
        } catch {
            throw new Error("This isn't JSON");
        }
        await api.put("/admin/metadata", { data: parsed });
        await alert("Done", parsed.name);
        await reload();
    };
    return {
        title: "Games",
        body: [
            list(null, rows.map((game) => row({ title: game.name, text: game.id, press: () => change(game) })), "None yet"),
            form(send, group("Achievement database", [field({ label: "File", name: "data", type: "area", required: true, placeholder: '{"schema": 1, "game": …' })], "Changes in the repository arrive by themselves within some hours. This is for one file at once."), submit("Install")),
        ],
    };
}
const records = (title, rows, draw) => ({ title, body: list(null, rows.map(draw), "None") });
async function audit() {
    return records("Audit Log", await api.get("/admin/audit"), (entry) =>
        row({ title: `${entry.actor_name}: ${entry.action}`, text: [entry.target_name, entry.reason, entry.detail !== "{}" && entry.detail].filter(Boolean).join(" · "), value: ago(entry.at) }),
    );
}
async function security() {
    return records("Security", await api.get("/admin/security"), (entry) =>
        row({ title: entry.kind, text: [entry.username, entry.address, entry.detail !== "{}" && entry.detail].filter(Boolean).join(" · "), value: ago(entry.at) }),
    );
}
async function errors() {
    return records("Errors", await api.get("/admin/errors"), (entry) => h("div", { class: "row text" }, h("b", {}, entry.request), h("small", {}, dateTime(entry.at)), h("pre", {}, entry.trace)));
}
