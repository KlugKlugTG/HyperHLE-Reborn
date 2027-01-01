/** The database. All values from outside are parameters, never a part of the
 * text of a query. */

export type Row = Record<string, any>;
type Value = string | number | boolean | null | undefined | object;

/** What this process used since the last time it was written down. */
export const used = { requests: 0, rows_read: 0, rows_written: 0, writes: 0, reads: 0 };

function adapt(values: Value[]): (string | number | null)[] {
    return values.map((value) =>
        value === undefined || value === null
            ? null
            : typeof value === "boolean"
              ? Number(value)
              : typeof value === "object"
                ? JSON.stringify(value)
                : value,
    );
}

function count(meta: D1Meta & Record<string, unknown>): void {
    used.rows_read += meta.rows_read ?? 0;
    used.rows_written += meta.rows_written ?? 0;
}

export class Database {
    constructor(readonly d1: D1Database) {}

    query(text: string, ...values: Value[]): D1PreparedStatement {
        return this.d1.prepare(text).bind(...adapt(values));
    }

    async all(text: string, ...values: Value[]): Promise<Row[]> {
        const result = await this.query(text, ...values).all<Row>();
        count(result.meta);
        return result.results;
    }

    async one(text: string, ...values: Value[]): Promise<Row | null> {
        return (await this.all(text, ...values))[0] ?? null;
    }

    async value(text: string, ...values: Value[]): Promise<any> {
        const row = await this.one(text, ...values);
        return row && Object.values(row)[0];
    }

    /** Returns how many rows were changed. */
    async run(text: string, ...values: Value[]): Promise<number> {
        const result = await this.query(text, ...values).run();
        count(result.meta);
        return result.meta.changes;
    }

    /** All or nothing: one transaction. */
    async batch(queries: D1PreparedStatement[]): Promise<D1Result<Row>[]> {
        if (!queries.length) return [];
        const results = await this.d1.batch<Row>(queries);
        for (const result of results) count(result.meta);
        return results;
    }
}

/** For answers that are the same for everybody and may be a little old. They
 * are in the database, because processes only live for a few requests here,
 * and an address at workers.dev has no cache. */
export async function remember<T>(
    db: Database,
    key: string,
    seconds: number,
    compute: () => Promise<T>,
): Promise<T> {
    const old = await db.value("SELECT answer FROM cache WHERE key = ? AND until > ?", key, now());
    if (old !== null) return JSON.parse(old);
    const answer = await compute();
    await db.run(
        `INSERT INTO cache VALUES (?1, ?2, ?3)
         ON CONFLICT DO UPDATE SET until = excluded.until, answer = excluded.answer`,
        key,
        now() + seconds,
        JSON.stringify(answer),
    );
    return answer;
}

export const now = (): number => Math.floor(Date.now() / 1000);

/** Rows with columns that have JSON. */
export function parsed<T extends Row | null>(row: T, ...columns: string[]): T {
    if (row) for (const name of columns) (row as Row)[name] = JSON.parse(row[name] ?? "null");
    return row;
}

/** For LIKE: the characters with a meaning there don't have it anymore. */
export function pattern(text: string): string {
    // D1 allows patterns of up to 50 bytes.
    let part = text.trim().toLowerCase();
    while (new TextEncoder().encode(part).length > 20) part = part.slice(0, -1);
    return `%${part.replace(/[\\%_]/g, "\\$&")}%`;
}
