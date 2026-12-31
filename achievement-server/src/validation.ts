/** How much the server trusts what a client tells it.
 *
 * HyperHLE is open source and runs on the player's own device: whoever wants
 * to can send anything. No check changes that. So the server never says that
 * an achievement is authentic. It says how it came here:
 *
 * imported      It happened before the account existed.
 * offline       It was sent later than it happened.
 * synchronized  It was sent when it happened.
 * validated     It was also in a game that the server saw running, is known
 *               from the achievement database, and breaks none of the rules.
 * reviewed      A person looked at it.
 *
 * "suspicion" says what is odd about something. It then doesn't count for
 * rankings until a moderator has looked at it. Cheats, a changed speed and
 * the like ("assisted") don't count for rankings either. */

import type { Row } from "./db";

/** The App Store opened in July 2008. */
const FIRST = 1_215_000_000;
const FUTURE = 5 * 60;
const LIVE = 10 * 60;
/** So many achievements at once are a game that reports all again, or a
 * cheat. */
export const BURST = 25;

export interface Event {
    uuid: string;
    kind: "progress" | "score" | "reset" | "session";
    game: string;
    version: string;
    provider: string;
    subject: string;
    /** Exact, as text. */
    value: string | null;
    integer: boolean;
    at: number;
    assisted: boolean;
    status: string;
    suspicion: string;
}

/** Why this event can't be true, if so. */
export function refusal(event: Event, time: number): string | null {
    const value = event.value === null ? null : Number(event.value);
    if (event.at > time + FUTURE) return "It is in the future";
    if (event.at < FIRST) return "It is before these games existed";
    if (["progress", "score"].includes(event.kind) && !event.subject) {
        return "It isn't said what this is for";
    }
    if (event.kind === "progress" && (value === null || value < 0 || value > 100)) {
        return "Progress is from 0 to 100";
    }
    if (event.kind === "score") {
        if (value === null) return "There is no score";
        const limit = 2n ** 63n;
        const large = event.integer
            ? BigInt(event.value!) >= limit || BigInt(event.value!) < -limit
            : Math.abs(value) > 1e18;
        if (large) return "This score is too large";
    }
    if (event.kind === "session" && (value === null || value < 0 || value > 7 * 24 * 3600)) {
        return "A session can't be that long";
    }
    return null;
}

export function status(
    event: Event,
    time: number,
    createdAt: number,
    known: boolean,
    playing: boolean,
): string {
    if (event.at < createdAt - LIVE) return "imported";
    if (time - event.at > LIVE) return "offline";
    return known && playing && !event.assisted && !event.suspicion ? "validated" : "synchronized";
}

/** `board` has the rules, and the best score of the others. */
export function oddScore(event: Event, board?: Row): string {
    if (!board) return "";
    const value = Number(event.value);
    if (board.min_value !== null && value < board.min_value) return "impossible";
    if (board.max_value !== null && value > board.max_value) return "impossible";
    if (board.lowest_first) return value < 0 ? "impossible" : "";
    return board.players >= 4 && board.best > 0 && value > 20 * board.best ? "abnormal" : "";
}
