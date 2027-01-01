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

/** Points per second only say something after a while. */
export const PACE_TIME = 120;
/** How many times better than all others a score has to be to look odd: the
 * score itself, and the points per second of play. With only one or two others
 * it has to be extreme, because they may be beginners. */
const TOO_FAST = { others: 3, best: 2, pace: 10 };
const TOO_FAST_FEW = { others: 1, best: 100, pace: 100 };

/** `board` has the rules, and the best score of the others. `seconds` is how
 * long this player has played the game. */
export function oddScore(event: Event, board: Row | undefined, seconds: number): string {
    if (!board) return "";
    const value = Number(event.value);
    if (board.min_value !== null && value < board.min_value) return "impossible";
    if (board.max_value !== null && value > board.max_value) return "impossible";
    if (board.lowest_first) return value < 0 ? "impossible" : "";
    const pace = value / Math.max(60, seconds);
    const isTooFast = [TOO_FAST, TOO_FAST_FEW].some(
        (rule) =>
            board.paced >= rule.others &&
            board.pace > 0 &&
            value > rule.best * board.best &&
            pace > rule.pace * board.pace,
    );
    if (isTooFast) return "too_fast";
    return board.players >= 4 && board.best > 0 && value > 20 * board.best ? "abnormal" : "";
}

/** The same as a query, for the best player of each leaderboard with scores
 * after number ?1. When a score arrives, there may be nobody yet to compare
 * it with. ?2 is the present time. What a moderator accepted stays. */
export const HOLD_TOO_FAST = `
    WITH boards AS (SELECT DISTINCT game, provider, leaderboard FROM (
             SELECT * FROM scores WHERE id > ?1 ORDER BY id LIMIT 2000)),
         bests AS (
             SELECT s.game, s.provider, s.leaderboard, s.user_id, max(s.value) AS best,
                    coalesce((SELECT sum(seconds) FROM plays p
                              WHERE p.user_id = s.user_id AND p.game = s.game), 0)
                    + coalesce((SELECT max(?2 - game_since) FROM sessions n
                              WHERE n.user_id = s.user_id AND n.game = s.game
                                  AND n.seen_at > ?2 - 900), 0) AS seconds
             FROM boards b JOIN scores s ON s.game = b.game AND s.provider = b.provider
                 AND s.leaderboard = b.leaderboard
             JOIN leaderboards l ON l.game = b.game AND l.provider = b.provider
                 AND l.id = b.leaderboard AND NOT l.lowest_first
             WHERE s.suspicion = '' AND NOT s.removed AND NOT s.assisted
             GROUP BY s.game, s.provider, s.leaderboard, s.user_id),
         places AS (SELECT *, CAST(best AS REAL) / max(60, seconds) AS pace, row_number() OVER (
             PARTITION BY game, provider, leaderboard ORDER BY best DESC) AS place FROM bests),
         odd AS (
             SELECT t.game, t.provider, t.leaderboard, t.user_id, max(o.best) AS others
             FROM places t JOIN places o ON o.game = t.game AND o.provider = t.provider
                 AND o.leaderboard = t.leaderboard AND o.place > 1
             WHERE t.place = 1
             GROUP BY t.game, t.provider, t.leaderboard
             HAVING ${[TOO_FAST, TOO_FAST_FEW]
                 .map(
                     (rule) => `(
                 sum(o.seconds >= ${PACE_TIME}) >= ${rule.others} AND t.best > ${rule.best} * max(o.best)
                 AND max(CASE WHEN o.seconds >= ${PACE_TIME} THEN o.pace END) > 0
                 AND t.pace > ${rule.pace} * max(CASE WHEN o.seconds >= ${PACE_TIME} THEN o.pace END))`,
                 )
                 .join(" OR ")})
    UPDATE scores SET suspicion = 'too_fast' FROM odd
    WHERE scores.game = odd.game AND scores.provider = odd.provider
        AND scores.leaderboard = odd.leaderboard AND scores.user_id = odd.user_id
        AND scores.value > ${TOO_FAST.best} * odd.others AND scores.suspicion = ''
        AND NOT scores.removed AND NOT scores.assisted AND scores.status <> 'reviewed'`;
