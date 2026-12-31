/** Photos. They are made small on the member's device, because the free plan
 * has no time for it here. This checks that they really are.
 *
 * The bytes are in R2 if the server has a bucket, or in a second D1 database,
 * which works without a payment method. */

import { type Context, type Player, RANKS } from "./context";
import { type Row, now, used } from "./db";
import { Refused, badRequest, notFound, route } from "./http";
import { are, may } from "./people";
import { economy } from "./usage";

export const MAX_BYTES = 300 * 1024;
const MAX_SIDE = 2048;
/** D1 allows 500 MB for each database, and base64 needs a third more. */
const D1_ROOM = 330 * 1024 * 1024;
/** R2 has 10 GB for free. More would cost money, so this stops long before. */
const R2_ROOM = 8 * 1024 * 1024 * 1024;

/** The size of a WebP picture, or a refusal. Without the parts for metadata:
 * they can tell where a photo was taken.
 * https://developers.google.com/speed/webp/docs/riff_container */
export function checkWebp(data: Uint8Array): { width: number; height: number } {
    const wrong = badRequest("This isn't a WebP picture");
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    const name = (at: number) => String.fromCharCode(...data.subarray(at, at + 4));
    if (data.length < 30 || name(0) !== "RIFF" || name(8) !== "WEBP") throw wrong;
    if (view.getUint32(4, true) + 8 !== data.length) throw wrong;
    let size: { width: number; height: number } | null = null;
    let at = 12;
    while (at + 8 <= data.length) {
        const kind = name(at);
        const length = view.getUint32(at + 4, true);
        const start = at + 8;
        if (start + length > data.length) throw wrong;
        if (kind === "VP8 " && length >= 10) {
            if (view.getUint8(start + 3) !== 0x9d) throw wrong;
            size = {
                width: view.getUint16(start + 6, true) & 0x3fff,
                height: view.getUint16(start + 8, true) & 0x3fff,
            };
        } else if (kind === "VP8L" && length >= 5) {
            if (view.getUint8(start) !== 0x2f) throw wrong;
            const bits = view.getUint32(start + 1, true);
            size = { width: (bits & 0x3fff) + 1, height: ((bits >>> 14) & 0x3fff) + 1 };
        } else if (!["VP8X", "ALPH", "ICCP"].includes(kind)) {
            throw badRequest("This picture has parts that aren't allowed");
        }
        at = start + length + (length % 2);
    }
    if (!size || at !== data.length) throw wrong;
    if (size.width < 1 || size.height < 1 || Math.max(size.width, size.height) > MAX_SIDE) {
        throw badRequest(`A picture can have up to ${MAX_SIDE} pixels on each side`);
    }
    return size;
}

const noRoom = new Refused(507, "no_room", "There is no more room for photos on this server");

async function put(c: Context, id: string, data: Uint8Array): Promise<"d1" | "r2"> {
    const stored = await c.db.all("SELECT store, sum(bytes) AS bytes FROM images GROUP BY store");
    const total = (store: string) => stored.find((row) => row.store === store)?.bytes ?? 0;
    if (c.env.IMAGES) {
        if (total("r2") + data.length > R2_ROOM) throw noRoom;
        used.writes++;
        await c.env.IMAGES.put(id, data, { httpMetadata: { contentType: "image/webp" } });
        return "r2";
    }
    if (!c.env.IMAGES_DB || total("d1") + data.length > D1_ROOM) throw noRoom;
    const text = Buffer.from(data).toString("base64");
    const query = c.env.IMAGES_DB.prepare("INSERT INTO image_data VALUES (?, ?)");
    const result = await query.bind(id, text).run();
    used.rows_written += result.meta.rows_written ?? 0;
    return "d1";
}

export async function getImage(env: Context["env"], row: Row): Promise<Uint8Array | null> {
    if (row.store === "r2") {
        used.reads++;
        const object = await env.IMAGES?.get(row.id);
        return object ? new Uint8Array(await object.arrayBuffer()) : null;
    }
    const text = await env.IMAGES_DB?.prepare("SELECT data FROM image_data WHERE id = ?")
        .bind(row.id)
        .first<string>("data");
    used.rows_read++;
    return text ? new Uint8Array(Buffer.from(text, "base64")) : null;
}

export async function removeImages(c: Context, rows: Row[]): Promise<void> {
    if (!rows.length) return;
    const ids = rows.map((row) => row.id);
    // First the entry: a photo that nobody finds is better than an entry
    // without a photo.
    await c.db.run("DELETE FROM images WHERE id IN (SELECT value FROM json_each(?))", ids);
    if (rows.some((row) => row.store === "r2")) await c.env.IMAGES?.delete(ids);
    if (rows.some((row) => row.store === "d1")) {
        await c.env.IMAGES_DB?.prepare(
            "DELETE FROM image_data WHERE id IN (SELECT value FROM json_each(?))",
        )
            .bind(JSON.stringify(ids))
            .run();
    }
}
export async function removeImagesOf(c: Context, user: string): Promise<void> {
    await removeImages(c, await c.db.all("SELECT id, store FROM images WHERE user_id = ?", user));
}

async function add(c: Context, me: Player, kind: "avatar" | "photo"): Promise<string> {
    await c.limit("image", me.id, 40, 24 * 3600);
    if (await economy(c)) {
        throw new Refused(503, "economy", "The server saves its strength today. Try again tomorrow.");
    }
    const data = await c.bytes(MAX_BYTES);
    const { width, height } = checkWebp(data);
    const id = crypto.randomUUID();
    const store = await put(c, id, data);
    await c.db.run(
        "INSERT INTO images VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        id,
        me.id,
        kind,
        data.length,
        width,
        height,
        store,
        now(),
    );
    return id;
}

/** The body is the picture. A post then names the id. */
route("POST", "/v1/images", async (c) => {
    const me = await c.me();
    await c.refuseIf(me.id, "mute", "social");
    return { id: await add(c, me, "photo") };
});

route("PUT", "/v1/account/avatar", async (c) => {
    const me = await c.me();
    await c.refuseIf(me.id, "mute", "social");
    const id = await add(c, me, "avatar");
    await c.db.run("UPDATE users SET avatar = ? WHERE id = ?", id, me.id);
    const query = "SELECT id, store FROM images WHERE user_id = ? AND kind = 'avatar' AND id <> ?";
    await removeImages(c, await c.db.all(query, me.id, id));
    return { avatar: id };
});
route("DELETE", "/v1/account/avatar", async (c) => {
    const me = await c.me();
    await removeAvatar(c, me.id).then((queries) => c.db.batch(queries));
});
/** The queries for the entry. The photo itself is gone at once. */
export async function removeAvatar(c: Context, user: string): Promise<D1PreparedStatement[]> {
    const query = "SELECT id, store FROM images WHERE user_id = ? AND kind = 'avatar'";
    await removeImages(c, await c.db.all(query, user));
    return [c.db.query("UPDATE users SET avatar = NULL WHERE id = ?", user)];
}

async function isReported(c: Context, me: Player, image: string): Promise<boolean> {
    if (me.rank < RANKS.moderator! || !me.mfa) return false;
    const query = "SELECT 1 FROM reports WHERE snapshot ->> 'image' = ?";
    return !!(await c.db.one(query, image));
}

/** Only for members, and for photos only if they may see the post. */
route("GET", "/v1/images/:", async (c, id) => {
    const me = await c.me();
    const row = await c.db.one(
        `SELECT i.*, u.privacy, (SELECT max(removed) FROM posts WHERE image = i.id) AS removed
         FROM images i JOIN users u ON u.id = i.user_id WHERE i.id = ?`,
        id,
    );
    if (!row) throw notFound("picture");
    const owner = { id: row.user_id, privacy: row.privacy };
    if (owner.id !== me.id) {
        const hidden = await are(c, "blocked", me.id, owner.id);
        if (await isReported(c, me, row.id)) {
            // Moderators have to see what they judge.
        } else if (hidden) {
            throw notFound("picture");
        } else if (row.kind === "photo" && (row.removed || !(await may(c, me, owner, "activity")))) {
            throw notFound("picture");
        }
    }
    const data = await getImage(c.env, row);
    if (!data) throw notFound("picture");
    return new Response(data as BodyInit, {
        headers: {
            "Content-Type": "image/webp",
            // It never changes: a new picture has a new address. Each browser
            // asks only once.
            "Cache-Control": "private, max-age=31536000, immutable",
        },
    });
});

