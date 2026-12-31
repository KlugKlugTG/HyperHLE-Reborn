/** Requests, answers, and the checks of what clients send. */

import type { Context } from "./context";

/** An answer that isn't a success. */
export class Refused extends Error {
    constructor(
        readonly status: number,
        readonly error: string,
        message: string,
        readonly more: Record<string, unknown> = {},
    ) {
        super(message);
    }
}
export const notFound = (what: string) => new Refused(404, "not_found", `There is no such ${what}`);
export const badRequest = (message: string) => new Refused(400, "bad_request", message);

type Handler = (context: Context, ...parts: string[]) => Promise<unknown>;
interface Route {
    method: string;
    path: string;
    expression: RegExp;
    handler: Handler;
}
export const routes: Route[] = [];

/** "/v1/players/:/games": each ":" is one part of the path, "*" the rest. */
export function route(method: string, path: string, handler: Handler): void {
    const text = path.replace(/:/g, "([^/]+)").replace("*", "(.+)");
    routes.push({ method, path, expression: new RegExp(`^${text}$`), handler });
}

/** JSON of any size and with exact integers. JavaScript's numbers can't have
 * all 64-bit integers, so large ones become a BigInt. */
export function parseJson(text: string): unknown {
    return JSON.parse(text, ((_key: string, value: unknown, context: { source?: string }) => {
        const source = context?.source;
        if (typeof value === "number" && source && /^-?\d+$/.test(source)) {
            return Number.isSafeInteger(value) ? value : BigInt(source);
        }
        // "60.0" is a fraction, also if JavaScript doesn't see the difference.
        if (typeof value === "number" && source && Number.isInteger(value)) return new Fraction(value);
        return value;
    }) as (key: string, value: unknown) => unknown);
}
export class Fraction {
    constructor(readonly value: number) {}
}

// Checks. Each returns the value, or refuses the request.

type Check<T> = (value: unknown, name: string) => T;
type Shape = Record<string, Check<any>>;
type Checked<S extends Shape> = { [K in keyof S]: ReturnType<S[K]> };

const fail = (name: string, what: string): never => {
    throw badRequest(`${name} ${what}`);
};

export function text(minimum: number, maximum: number, trim = true): Check<string> {
    return (value, name) => {
        if (typeof value !== "string") return fail(name, "must be a text");
        const result = trim ? value.trim() : value;
        const length = [...result].length;
        if (length < minimum) return fail(name, `needs at least ${minimum} characters`);
        if (length > maximum) return fail(name, `can have up to ${maximum} characters`);
        // SQLite would end the text there.
        if (result.includes("\0")) return fail(name, "has a character that isn't allowed");
        return result;
    };
}
export function matching(expression: RegExp, what: string): Check<string> {
    return (value, name) =>
        typeof value === "string" && expression.test(value) ? value : fail(name, what);
}
export function integer(minimum: number, maximum: number): Check<number> {
    return (value, name) =>
        typeof value === "number" && Number.isInteger(value) && value >= minimum && value <= maximum
            ? value
            : fail(name, `must be a whole number from ${minimum} to ${maximum}`);
}
export const flag: Check<boolean> = (value, name) =>
    typeof value === "boolean" ? value : fail(name, "must be true or false");
export function choice<T extends string>(...values: T[]): Check<T> {
    return (value, name) =>
        values.includes(value as T) ? (value as T) : fail(name, `must be one of ${values.join(", ")}`);
}
export function maybe<T>(check: Check<T>): Check<T | undefined> {
    return (value, name) => (value === undefined || value === null ? undefined : check(value, name));
}
export function list<T>(check: Check<T>, minimum: number, maximum: number): Check<T[]> {
    return (value, name) => {
        if (!Array.isArray(value) || value.length < minimum || value.length > maximum) {
            return fail(name, `must be a list of ${minimum} to ${maximum}`);
        }
        return value.map((item, index) => check(item, `${name}.${index}`));
    };
}
export function shape<S extends Shape>(checks: S): Check<Checked<S>> {
    return (value, name) => {
        if (typeof value !== "object" || value === null || Array.isArray(value)) {
            return fail(name, "must be an object");
        }
        for (const key of Object.keys(value)) {
            if (!Object.hasOwn(checks, key)) fail(key, "isn't known");
        }
        const result: Record<string, unknown> = {};
        for (const [key, check] of Object.entries(checks)) {
            result[key] = check((value as Record<string, unknown>)[key], key);
        }
        return result as Checked<S>;
    };
}
export const anyObject: Check<Record<string, any>> = (value, name) =>
    typeof value === "object" && value !== null && !Array.isArray(value)
        ? (value as Record<string, any>)
        : fail(name, "must be an object");

export const ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
export const GAME = /^[A-Za-z0-9_-][A-Za-z0-9._-]{0,154}$/;

/** The number of something, from a path. */
export function number(part: string): number {
    if (!/^\d{1,15}$/.test(part)) throw notFound("page");
    return Number(part);
}
