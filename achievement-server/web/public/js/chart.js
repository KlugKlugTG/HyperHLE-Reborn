// Play time for each day, as bars. There is only one series, so there is no
// legend: the title names it. A table has the same numbers.

import { duration, h } from "./ui.js";

const DAYS = 30;

export function bars(title, rows) {
    const seconds = new Map(rows.map((row) => [row.day, row.seconds]));
    const days = Array.from({ length: DAYS }, (_, index) => {
        const time = new Date(Date.now() - (DAYS - 1 - index) * 86_400_000);
        const day = time.toISOString().slice(0, 10);
        const name = time.toLocaleDateString(undefined, { day: "numeric", month: "short", timeZone: "UTC" });
        return { name, seconds: seconds.get(day) ?? 0 };
    });
    const highest = Math.max(...days.map((day) => day.seconds));
    // The line on top is a round number of hours, or of 10 minutes.
    const unit = highest > 3600 ? 3600 : 600;
    const top = Math.max(unit, Math.ceil(highest / unit) * unit);
    const label = h("output", { class: "chart-label" });
    const show = (day) => (label.textContent = day ? `${day.name}: ${duration(day.seconds)}` : "");
    const plot = h(
        "div",
        { class: "plot", onpointerleave: () => show(null) },
        days.map((day) => {
            const bar = h("i");
            bar.style.height = `${(day.seconds / top) * 100}%`;
            return h("span", { onpointerenter: () => show(day), onpointerdown: () => show(day) }, bar);
        }),
    );
    const played = days.filter((day) => day.seconds);
    return h(
        "section",
        { class: "group" },
        h("h2", {}, title),
        h(
            "div",
            { class: "rows chart" },
            h("div", { class: "scale" }, duration(top).replace(" 0 min", ""), label),
            plot,
            h("div", { class: "scale" }, days[0].name, h("span", {}, "Today")),
            h(
                "details",
                {},
                h("summary", {}, "As a table"),
                h("table", {}, played.map((day) => h("tr", {}, h("th", {}, day.name), h("td", {}, duration(day.seconds))))),
            ),
        ),
    );
}
