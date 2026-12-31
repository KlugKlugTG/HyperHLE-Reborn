// The parts that pages are made of, in the way of iOS 3 to 6. Texts from
// members always become text, never HTML.

import * as api from "./api.js";

export function h(name, attributes, ...children) {
    const element = document.createElement(name);
    for (const [key, value] of Object.entries(attributes ?? {})) {
        if (value === undefined || value === null || value === false) continue;
        if (key.startsWith("on")) element.addEventListener(key.slice(2), value);
        else if (["value", "checked", "disabled"].includes(key)) element[key] = value;
        else element.setAttribute(key, value === true ? "" : value);
    }
    element.append(...children.flat(9).filter((child) => child !== undefined && child !== null && child !== false));
    return element;
}

export function icon(name, more = "") {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", `icon ${more}`);
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
    use.setAttribute("href", `#i-${name}`);
    svg.append(use);
    return svg;
}
export const medal = (golden) => icon("medal", golden ? "medal gold" : "medal");

/** The picture of a member, or the first letter of the name. */
export function avatar(player, more = "") {
    const box = h("span", { class: `avatar ${more}` }, player?.username?.[0]?.toUpperCase() ?? "?");
    if (player?.avatar) {
        api.picture(player.avatar).then(
            (address) => box.replaceChildren(h("img", { src: address, alt: "" })),
            () => {},
        );
    }
    if (player?.online) box.classList.add("online");
    return box;
}

// Tables

export const group = (title, rows, note) =>
    h(
        "section",
        { class: "group" },
        title && h("h2", {}, title),
        h("div", { class: "rows" }, rows),
        note && h("p", { class: "note" }, note),
    );

/** With "href" or "press" it can be tapped. */
export function row({ title, text, value, left, right, href, press, badge, more = "" }) {
    const inside = [
        left,
        h(
            "span",
            { class: "row-main" },
            h("span", { class: "row-title" }, title),
            text && h("span", { class: "row-text" }, text),
        ),
        value !== undefined && value !== null && h("span", { class: "row-value" }, value),
        badge ? h("span", { class: "badge" }, String(badge)) : null,
        right,
    ];
    if (href) return h("a", { class: `row link ${more}`, href }, inside, h("i", { class: "chevron" }));
    if (press) return h("button", { class: `row link ${more}`, type: "button", onclick: guard(press) }, inside);
    return h("div", { class: `row ${more}` }, inside);
}
export const empty = (text) => h("p", { class: "empty" }, text);
/** Rows, or a text if there are none. */
export const list = (title, rows, none, note) =>
    group(title, rows.length ? rows : [h("div", { class: "row quiet" }, none)], note);

export function field({ label, name, type = "text", value = "", ...more }) {
    const input = h(type === "area" ? "textarea" : "input", {
        name,
        ...(type === "area" ? { rows: 4 } : { type }),
        value,
        ...more,
    });
    return h("label", { class: `row field ${type === "area" ? "area" : ""}` }, h("span", {}, label), input);
}
export function select({ label, name, value, options, onchange }) {
    const box = h(
        "select",
        { name, onchange: onchange && ((event) => onchange(event.target.value)) },
        options.map(([key, text]) => h("option", { value: key, selected: key === value }, text)),
    );
    return h("label", { class: "row field" }, h("span", {}, label), box);
}
export function toggle({ label, name, value, onchange }) {
    const input = h("input", {
        type: "checkbox",
        role: "switch",
        name,
        checked: value,
        onchange: onchange && guard(() => onchange(input.checked)),
    });
    return h("label", { class: "row field" }, h("span", {}, label), h("span", { class: "switch" }, input, h("i")));
}
export const button = (text, press, kind = "") =>
    h("button", { class: `button ${kind}`, type: "button", onclick: guard(press) }, text);

/** `send` gets what was entered. Two taps don't send it twice. */
export function form(send, ...children) {
    return h(
        "form",
        {
            onsubmit: guard(async (event) => {
                event.preventDefault();
                const entries = new FormData(event.target);
                await send(Object.fromEntries(entries), event.target);
            }),
        },
        children,
    );
}
export const submit = (text, kind = "blue") => h("button", { class: `button ${kind}` }, text);

export function segments(options, value, change) {
    return h(
        "div",
        { class: "segments", role: "group" },
        options.map(([key, text]) =>
            h(
                "button",
                { type: "button", "aria-pressed": String(key === value), onclick: guard(() => change(key)) },
                text,
            ),
        ),
    );
}
export function progress(percent) {
    const bar = h("i");
    bar.style.width = `${Math.max(0, Math.min(100, percent))}%`;
    return h("span", { class: "progress", role: "img", "aria-label": `${Math.floor(percent)}%` }, bar);
}

/** Runs something that can fail, says what went wrong, and doesn't run it
 * again while it still does. */
export function guard(action) {
    let running = false;
    return async (event) => {
        event?.preventDefault?.();
        if (running) return;
        running = true;
        const target = event?.currentTarget;
        const part = target?.tagName === "FORM" ? target.querySelector(".button") : target;
        part?.classList?.add("busy");
        try {
            await action(event);
        } catch (error) {
            // What the server refuses isn't an error of this website.
            if (!error.status) console.error(error);
            await alert("That didn't work", error.message);
        } finally {
            running = false;
            part?.classList?.remove("busy");
        }
    };
}

// Alerts and sheets

function dialog(kind, content) {
    return new Promise((resolve) => {
        const box = h("dialog", { class: kind });
        const close = (value) => {
            box.classList.add("closing");
            setTimeout(() => {
                box.close();
                box.remove();
                resolve(value);
            }, 180);
        };
        box.append(...content(close));
        box.addEventListener("cancel", (event) => {
            event.preventDefault();
            close(null);
        });
        document.body.append(box);
        box.showModal();
    });
}
export function alert(title, text, buttons = [["OK", true]]) {
    return dialog("alert", (close) => [
        h("h2", {}, title),
        text && h("p", {}, text),
        h(
            "div",
            { class: "buttons" },
            buttons.map(([label, value]) =>
                h("button", { type: "button", class: value ? "strong" : "", onclick: () => close(value) }, label),
            ),
        ),
    ]);
}
export const confirm = (title, text, yes = "OK") =>
    alert(title, text, [
        ["Cancel", null],
        [yes, true],
    ]);
/** Asks for one or more texts. Returns null after "Cancel". */
export function ask(title, text, fields, yes = "OK") {
    return dialog("alert", (close) => [
        h("h2", {}, title),
        text && h("p", {}, text),
        h(
            "form",
            {
                onsubmit: (event) => {
                    event.preventDefault();
                    close(Object.fromEntries(new FormData(event.target)));
                },
            },
            fields.map(({ label, options, ...more }) =>
                options
                    ? h("select", { "aria-label": label, ...more }, options.map(([key, name]) => h("option", { value: key }, name)))
                    : h("input", { placeholder: label, "aria-label": label, autocomplete: "off", ...more }),
            ),
            h(
                "div",
                { class: "buttons" },
                h("button", { type: "button", onclick: () => close(null) }, "Cancel"),
                h("button", { class: "strong" }, yes),
            ),
        ),
    ]);
}
/** The actions that come from below. Each is [text, what to do, kind]. */
export async function sheet(title, actions) {
    const chosen = await dialog("sheet", (close) => [
        title && h("p", {}, title),
        ...actions.map((action) =>
            h("button", { type: "button", class: `button ${action[2] ?? ""}`, onclick: () => close(action) }, action[0]),
        ),
        h("button", { type: "button", class: "button dark", onclick: () => close(null) }, "Cancel"),
    ]);
    await chosen?.[1]();
}

/** A banner as for an achievement in a game. */
export function banner({ title, text, left, href }) {
    const box = h(
        href ? "a" : "div",
        { class: "banner", href },
        left ?? medal(true),
        h("span", {}, h("small", {}, title), h("b", {}, text)),
    );
    document.getElementById("banners").append(box);
    setTimeout(() => box.classList.add("gone"), 4500);
    setTimeout(() => box.remove(), 5000);
}

// Texts

const day = 24 * 3600;
export function ago(time) {
    if (!time) return "never";
    const passed = Date.now() / 1000 - time;
    if (passed < 60) return "now";
    if (passed < 3600) return `${Math.floor(passed / 60)} min`;
    if (passed < day) return `${Math.floor(passed / 3600)} h`;
    if (passed < 7 * day) return `${Math.floor(passed / day)} d`;
    return new Date(time * 1000).toLocaleDateString();
}
export const date = (time) => new Date(time * 1000).toLocaleDateString(undefined, { dateStyle: "medium" });
export const dateTime = (time) =>
    new Date(time * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
export function duration(seconds) {
    if (!seconds) return "0 min";
    if (seconds < 60) return "< 1 min";
    const [hours, minutes] = [Math.floor(seconds / 3600), Math.floor((seconds % 3600) / 60)];
    return hours ? `${hours.toLocaleString()} h ${minutes} min` : `${minutes} min`;
}
export const plural = (count, one, many = `${one}s`) => `${count.toLocaleString()} ${count === 1 ? one : many}`;
export const percent = (part) => `${(part * 100).toFixed(part < 0.1 ? 1 : 0)}%`;

/** Scores come as text, because they can have more digits than numbers here. */
export function score(value, format) {
    const whole = /^-?\d+$/.test(value);
    const units = { seconds: 1, centiseconds: 100, milliseconds: 1000 }[format];
    if (units) {
        const total = Number(value) / units;
        const digits = { seconds: 0, centiseconds: 2, milliseconds: 3 }[format];
        const minutes = Math.floor(total / 60);
        const rest = (total - minutes * 60).toFixed(digits);
        return `${minutes}:${rest.padStart(digits ? digits + 3 : 2, "0")}`;
    }
    return whole ? BigInt(value).toLocaleString() : Number(value).toLocaleString();
}
export const link = (section, ...parts) => `#/${[section, ...parts.map(encodeURIComponent)].join("/")}`;
export const PROVIDERS = {
    game_center: "Game Center",
    openfeint: "OpenFeint",
    crystal: "Crystal",
    gree: "GREE",
    heyzap: "Heyzap",
    gameloft_live: "Gameloft LIVE",
};
