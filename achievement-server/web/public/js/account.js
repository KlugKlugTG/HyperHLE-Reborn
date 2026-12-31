// Signing in, and the settings of the account.

import * as api from "./api.js";
import * as images from "./images.js";
import { reload, signedIn } from "./main.js";
import { sanctionName } from "./notifications.js";
import {
    PROVIDERS, ago, alert, ask, avatar, button, confirm, date, dateTime, field, form, group, guard, h, icon, link as to,
    list, row, select, sheet, submit, toggle,
} from "./ui.js";

/** Where to go after signing in. */
export const wanted = { path: "" };

const root = true;
const logo = () =>
    h("div", { class: "logo" }, h("img", { src: "/icon.svg", alt: "", width: 72 }), h("b", {}, "HyperHLE"), h("span", {}, "Achievement"));
const password = (label, name, autocomplete) =>
    field({ label, name, type: "password", autocomplete, required: true, minlength: autocomplete === "new-password" ? 10 : null });

export async function login() {
    const server = await api.open("GET", "/server");
    const send = async ({ username, password }) => {
        let code;
        for (;;) {
            try {
                await api.login(username, password, code);
                break;
            } catch (error) {
                if (error.code !== "code_required") throw error;
                const answer = await ask("Two-factor authentication", "Enter the code from your authenticator app, or a recovery code.", [
                    { label: "Code", name: "code", inputmode: "numeric", autocomplete: "one-time-code", required: true },
                ]);
                if (!answer) return;
                ({ code } = answer);
            }
        }
        signedIn();
    };
    return {
        title: "Sign In",
        look: "felt",
        root,
        body: [
            logo(),
            server.maintenance && h("p", { class: "note" }, "The server is being maintained. Some things don't work now."),
            form(
                send,
                group(null, [
                    field({ label: "Name", name: "username", autocomplete: "username", autocapitalize: "none", required: true }),
                    password("Password", "password", "current-password"),
                ]),
                submit("Sign In"),
            ),
            server.github && h("a", { class: "button dark", href: "/v1/auth/github" }, "Sign In with GitHub"),
            group(null, [
                server.registration !== "closed" && row({ title: "New account", href: to("register") }),
                row({ title: "I can't sign in", href: to("recover") }),
                row({ title: "Server status", href: to("status") }),
            ]),
        ],
    };
}

/** Shown once: the server has only their digests. */
export async function showCodes(codes) {
    const text = codes.join("\n");
    const save = () => {
        const file = new Blob([`Recovery codes for HyperHLE Achievement\n\n${text}\n`], { type: "text/plain" });
        const address = URL.createObjectURL(file);
        h("a", { href: address, download: "hyperhle-recovery-codes.txt" }).click();
        setTimeout(() => URL.revokeObjectURL(address), 10_000);
    };
    for (;;) {
        const choice = await alert(
            "Your recovery codes",
            `If you forget your password, one of these is the way back. Each works once. They are shown only now.\n\n${text}`,
            [
                ["Save as a file", "save"],
                ["I have them", "done"],
            ],
        );
        if (choice === "save") save();
        if (choice === "done") return;
    }
}

export async function register(invitation = "") {
    const server = await api.open("GET", "/server");
    if (server.registration === "closed") throw new Error("This server doesn't accept new accounts.");
    const send = async (values) => {
        if (values.password !== values.again) throw new Error("The passwords are not the same");
        const codes = await api.register(values.username, values.password, values.invitation);
        await showCodes(codes);
        signedIn();
    };
    const needed = server.registration === "invitation";
    return {
        title: "New Account",
        look: "felt",
        body: [
            form(
                send,
                group(
                    null,
                    [
                        needed && field({ label: "Invitation", name: "invitation", value: invitation, required: true, placeholder: "XXXX-XXXX-XXXX-XXXX", autocomplete: "off" }),
                        field({ label: "Name", name: "username", autocomplete: "username", autocapitalize: "none", required: true, placeholder: "3 to 24 letters or digits" }),
                        password("Password", "password", "new-password"),
                        password("Again", "again", "new-password"),
                    ],
                    "At least 10 characters. Your password never leaves this device, only something made from it.",
                ),
                submit("Create Account"),
            ),
            server.github &&
                form(
                    ({ code }) => void (location.href = `/v1/auth/github?${new URLSearchParams({ invitation: code ?? "" })}`),
                    needed && h("input", { type: "hidden", name: "code", value: invitation }),
                    submit("Continue with GitHub", "dark"),
                ),
            server.rules && group("Rules", [h("div", { class: "row text" }, server.rules)]),
        ],
    };
}

export async function recover() {
    const send = async (values) => {
        if (values.password !== values.again) throw new Error("The passwords are not the same");
        const body = { username: values.username, code: values.code, ...(await api.newKey(values.password)) };
        await api.open("POST", "/auth/recover", body);
        await alert("Done", "You can sign in with the new password now.");
        location.hash = "#/login";
    };
    return {
        title: "New Password",
        look: "felt",
        body: form(
            send,
            group(
                null,
                [
                    field({ label: "Name", name: "username", autocomplete: "username", required: true }),
                    field({ label: "Code", name: "code", autocomplete: "off", required: true, placeholder: "XXXX-XXXX-XXXX-XXXX" }),
                    password("New password", "password", "new-password"),
                    password("Again", "again", "new-password"),
                ],
                "The code is one of your recovery codes. Without them, ask an administrator for one, or sign in with GitHub if your account is connected to it.",
            ),
            submit("Set Password"),
        ),
    };
}

export async function status() {
    const time = performance.now();
    let server;
    try {
        server = await api.open("GET", "/server");
    } catch (error) {
        return { title: "Server Status", body: list("Server", [], error.message) };
    }
    const fine = !server.maintenance;
    return {
        title: "Server Status",
        body: [
            group("Server", [
                row({ title: "State", value: fine ? "Works" : "Maintenance", right: h("i", { class: `light ${fine ? "green" : "yellow"}` }) }),
                row({ title: "Answers in", value: `${Math.round(performance.now() - time)} ms` }),
                row({ title: "New accounts", value: { open: "Everybody", invitation: "With an invitation", closed: "No" }[server.registration] }),
                row({ title: "GitHub", value: server.github ? "Yes" : "No" }),
            ]),
            server.rules && group("Rules", [h("div", { class: "row text" }, server.rules)]),
        ],
    };
}
export async function failed(text) {
    return { title: "Sign In", root, body: h("div", { class: "problem" }, h("p", {}, text), h("a", { class: "button", href: "#/login" }, "OK")) };
}

/** The code that HyperHLE shows on another device. */
export async function link() {
    const send = async ({ code }) => {
        const body = { user_code: code };
        const { device_name } = await api.post("/account/device", body);
        const yes = await confirm("Connect this device?", `“${device_name}” can then use your account. Only do this if you see this code on your own device right now.`, "Connect");
        await api.post("/account/device", { ...body, allow: !!yes });
        await alert(yes ? "Connected" : "Refused", yes ? "HyperHLE continues in a few seconds." : "The device wasn't connected.");
        location.hash = "#/settings/devices";
    };
    return {
        title: "Connect HyperHLE",
        body: form(
            send,
            group(
                null,
                [field({ label: "Code", name: "code", autocomplete: "off", autocapitalize: "characters", required: true, placeholder: "XXXX-XXXX" })],
                "In HyperHLE, open Settings → Achievements → Sign in. It shows a code. Enter it here.",
            ),
            submit("Continue"),
        ),
    };
}

// Settings

const PAGES = { profile, privacy, security, devices, appeal, contribute, leave };
export const settingsPage = (name) => {
    if (!Object.hasOwn(PAGES, name)) throw new Error("There is no such page");
    return PAGES[name]();
};

export async function settings() {
    const me = await api.get("/account");
    api.changeUser({ username: me.username, role: me.role, avatar: me.avatar });
    const open = me.sanctions.filter(({ lifted_at, until }) => !lifted_at && (!until || until * 1000 > Date.now()));
    const page = (title, name, more) => row({ title, href: to("settings", name), ...more });
    return {
        title: "Settings",
        root,
        body: [
            open.length > 0 && group(null, [page("Decisions about your account", "appeal", { badge: open.length })]),
            group(null, [
                row({ title: me.username, text: me.role === "user" ? "Member" : me.role, left: avatar(me, "large"), href: to("settings", "profile") }),
            ]),
            group(null, [page("Privacy", "privacy"), page("Password and Security", "security", { value: me.totp_enabled ? "Two factors" : "" }), page("Devices", "devices")]),
            group(null, [row({ title: "Connect HyperHLE", href: to("link") })], "Then your achievements are on all your devices."),
            group(null, [page("Achievement Database", "contribute"), row({ title: "Server Status", href: to("status") })]),
            group(null, [row({ title: "Take your data along", press: exportData }), page("Delete Account", "leave")]),
            button("Sign Out", api.logout, "red"),
        ],
    };
}

async function exportData() {
    const data = await api.get("/account/export");
    const file = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
    const address = URL.createObjectURL(file);
    h("a", { href: address, download: "hyperhle-account.json" }).click();
    setTimeout(() => URL.revokeObjectURL(address), 10_000);
}

async function profile() {
    const me = await api.get("/account");
    const picture = () =>
        sheet("Picture", [
            [
                "Choose a Picture",
                async () => {
                    const file = await images.choose();
                    if (!file) return;
                    const small = await images.shrink(file, 256, true);
                    api.changeUser(await api.put("/account/avatar", small));
                    await reload();
                },
            ],
            me.avatar && [
                "Remove Picture",
                async () => {
                    await api.remove("/account/avatar");
                    api.changeUser({ avatar: null });
                    await reload();
                },
                "red",
            ],
        ].filter(Boolean));
    const send = async ({ username, bio }) => {
        const saved = await api.patch("/account", { username, bio });
        api.changeUser({ username: saved.username });
        await reload();
        await alert("Saved");
    };
    return {
        title: "Profile",
        body: [
            group(null, [row({ title: "Picture", left: avatar(me, "large"), press: picture })]),
            form(
                send,
                group(null, [
                    field({ label: "Name", name: "username", value: me.username, required: true, maxlength: 24 }),
                    field({ label: "About you", name: "bio", type: "area", value: me.bio, maxlength: 500 }),
                ], "You can change your name three times a month. Your friends and results stay."),
                submit("Save"),
            ),
            group(null, [
                toggle({ label: "Appear offline", value: me.invisible, onchange: (invisible) => api.patch("/account", { invisible }) }),
            ]),
        ],
    };
}

async function privacy() {
    const me = await api.get("/account");
    const names = {
        profile: "Profile",
        presence: "Online and current game",
        achievements: "Achievements and rankings",
        statistics: "Play time and scores",
        friends: "Friends",
        activity: "Activity and photos",
        comments: "Who can comment",
        messages: "Who can write to me",
    };
    return {
        title: "Privacy",
        body: group(
            null,
            Object.entries(names).map(([name, label]) =>
                select({
                    label,
                    name,
                    value: me.privacy[name],
                    options: [
                        ["public", "Members"],
                        ["friends", "Friends"],
                        ["private", "Only me"],
                    ],
                    onchange: guard((value) => api.patch("/account", { privacy: { [name]: value } })),
                }),
            ),
            "Nothing is ever shown to people without an account here.",
        ),
    };
}

/** Asks again for what proves who this is. */
async function prove(me, title, text) {
    const fields = [
        me.has_password && { label: "Password", name: "password", type: "password", autocomplete: "current-password", required: true },
        me.totp_enabled && { label: "Code", name: "code", autocomplete: "one-time-code", required: true },
    ].filter(Boolean);
    if (!fields.length) return (await confirm(title, text)) ? {} : null;
    const answer = await ask(title, text, fields);
    if (!answer) return null;
    const body = {};
    if (answer.password) body.key = await api.keyFor(me.username, answer.password);
    if (answer.code) body.code = answer.code;
    return body;
}

async function security() {
    const me = await api.get("/account");
    const change = async (values) => {
        if (values.password !== values.again) throw new Error("The passwords are not the same");
        const { salt, key } = await api.newKey(values.password);
        const body = { new_salt: salt, new_key: key };
        if (me.has_password) body.key = await api.keyFor(me.username, values.old);
        await api.post("/account/password", body);
        await alert("Saved", "All your other devices were signed out.");
        await reload();
    };
    const begin = async () => {
        const body = await prove(me, "Two-factor authentication", "Enter your password to begin.");
        if (!body) return;
        const { secret } = await api.post("/account/totp", body);
        const answer = await ask(
            "Two-factor authentication",
            `Add this key to an authenticator app:\n\n${secret.match(/.{4}/g).join(" ")}\n\nThen enter the code that it shows.`,
            [{ label: "Code", name: "code", inputmode: "numeric", required: true }],
        );
        if (!answer) return;
        await showCodes((await api.post("/account/totp/enable", answer)).recovery_codes);
        await reload();
    };
    const end = async () => {
        const body = await prove(me, "Turn off?", "Your account is less safe without it.");
        if (body) await api.post("/account/totp/disable", body);
        await reload();
    };
    const codes = async () => {
        const body = await prove(me, "New recovery codes", "The old ones don't work anymore then.");
        if (body) await showCodes((await api.post("/account/recovery-codes", body)).recovery_codes);
        await reload();
    };
    const github = async () => {
        if (!me.github_login) {
            const body = await prove({ ...me, totp_enabled: false }, "Connect GitHub", "Enter your password to begin.");
            if (body) location.href = (await api.post("/account/github", body)).location;
        } else if (await confirm("Disconnect GitHub?", "You then sign in with your password only.")) {
            await api.remove("/account/github");
            await reload();
        }
    };
    return {
        title: "Security",
        body: [
            group(
                "Two-factor authentication",
                [
                    row({ title: me.totp_enabled ? "Turn Off" : "Turn On", press: me.totp_enabled ? end : begin }),
                    row({ title: "New recovery codes", value: `${me.recovery_codes} left`, press: codes }),
                ],
                "With it, nobody gets in with your password alone.",
            ),
            group(null, [row({ title: "GitHub", value: me.github_login ?? "Not connected", press: github })]),
            form(
                change,
                group(me.has_password ? "New password" : "Set a password", [
                    me.has_password && password("Old password", "old", "current-password"),
                    password("New password", "password", "new-password"),
                    password("Again", "again", "new-password"),
                ]),
                submit("Change Password"),
            ),
        ],
    };
}

async function devices() {
    const rows = await api.get("/account/sessions");
    const end = async (session) => {
        if (!(await confirm("Sign out?", session.device_name, "Sign Out"))) return;
        await api.remove(`/account/sessions/${session.id}`);
        await reload();
    };
    return {
        title: "Devices",
        body: [
            group(
                null,
                rows.map((session) =>
                    row({
                        title: session.device_name,
                        text: `Since ${date(session.created_at)}`,
                        value: session.current ? "This one" : ago(session.last_used),
                        press: session.current ? undefined : () => end(session),
                    }),
                ),
            ),
            rows.length > 1 &&
                button("Sign Out All Others", async () => {
                    await api.remove("/account/sessions");
                    await reload();
                }, "red"),
        ],
    };
}

async function appeal() {
    const { sanctions } = await api.get("/account");
    const write = async (sanction) => {
        const answer = await ask("Appeal", "Say why this decision is wrong. Someone will read it.", [{ label: "Your reason", name: "text", required: true, maxlength: 2000 }], "Send");
        if (!answer) return;
        await api.post(`/account/sanctions/${sanction.id}/appeal`, answer);
        await reload();
    };
    return {
        title: "Decisions",
        body: sanctions.length
            ? sanctions.map((sanction) =>
                  group(
                      sanctionName(sanction.kind),
                      [
                          h("div", { class: "row text" }, sanction.reason),
                          row({ title: "Since", value: dateTime(sanction.at) }),
                          row({ title: "Until", value: sanction.lifted_at ? "Over" : sanction.until ? dateTime(sanction.until) : "No end" }),
                          sanction.appeal
                              ? row({ title: "Appeal", value: { open: "Not read yet", granted: "Granted", refused: "Refused" }[sanction.appeal], text: sanction.answer })
                              : row({ title: "Appeal", press: () => write(sanction) }),
                      ],
                  ),
              )
            : list(null, [], "There are none. Thank you for being nice."),
    };
}

async function contribute() {
    const rows = await api.get("/contributions");
    const may = api.user.role !== "user";
    const send = async ({ data, comment }) => {
        let parsed;
        try {
            parsed = JSON.parse(data);
        } catch {
            throw new Error("This isn't JSON");
        }
        await api.post("/contributions", { data: parsed, comment });
        await alert("Thank you", "An administrator will look at it.");
        await reload();
    };
    return {
        title: "Achievement Database",
        body: [
            h("p", { class: "note" }, "The names, texts and points of achievements come from a collection that everybody can help with. Services: ", Object.values(PROVIDERS).join(", "), "."),
            may &&
                form(
                    send,
                    group("Suggest a file", [
                        field({ label: "File", name: "data", type: "area", required: true, placeholder: '{"schema": 1, "game": …' }),
                        field({ label: "Comment", name: "comment", maxlength: 1000 }),
                    ], "The format is explained in the documentation of the achievement database."),
                    submit("Send"),
                ),
            list(
                "Your suggestions",
                rows.map((entry) => row({ title: entry.game, text: entry.answer || entry.comment, value: { open: "Not read yet", accepted: "Accepted", refused: "Refused" }[entry.status], left: icon("trophy") })),
                may ? "None yet" : "Ask an administrator to become a contributor.",
            ),
        ],
    };
}

async function leave() {
    const me = await api.get("/account");
    const go = async ({ username }) => {
        const body = await prove(me, "Delete your account?", "This can't be undone.");
        if (!body) return;
        await api.post("/account/delete", { ...body, username });
        await alert("Goodbye", "Your account and everything in it is deleted.");
        await api.logout();
    };
    return {
        title: "Delete Account",
        body: form(
            go,
            group(
                null,
                [field({ label: "Your name", name: "username", required: true, autocomplete: "off", placeholder: me.username })],
                "This deletes your profile, achievements, scores, posts, photos and friendships from this server. Encrypted backups of the past keep them. What HyperHLE stored on your own devices stays there.",
            ),
            submit("Delete Everything", "red"),
        ),
    };
}
