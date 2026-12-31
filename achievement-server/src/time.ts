import { badRequest } from "./http";

/** The beginning of the present day, week, month or quarter, in UTC. */
export function since(period: string, date = new Date()): number {
    const [year, month, day] = [date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate()];
    const starts: Record<string, number> = {
        all: 0,
        day: Date.UTC(year, month, day),
        // Monday is the first day.
        week: Date.UTC(year, month, day - ((date.getUTCDay() + 6) % 7)),
        month: Date.UTC(year, month),
        season: Date.UTC(year, month - (month % 3)),
    };
    if (!Object.hasOwn(starts, period)) throw badRequest("There is no such period");
    return starts[period]! / 1000;
}
