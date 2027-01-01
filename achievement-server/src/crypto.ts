/** Tokens, codes and encryption. */

const encoder = new TextEncoder();

export function toHex(data: ArrayBuffer | Uint8Array): string {
    return [...new Uint8Array(data as ArrayBuffer)]
        .map((byte) => byte.toString(16).padStart(2, "0"))
        .join("");
}
export const toBase64 = (data: Uint8Array | ArrayBuffer): string =>
    Buffer.from(data as ArrayBuffer).toString("base64");
export const fromBase64 = (text: string): Uint8Array => new Uint8Array(Buffer.from(text, "base64"));

export function random(length: number): Uint8Array {
    return crypto.getRandomValues(new Uint8Array(length));
}

export function newToken(): string {
    return Buffer.from(random(32)).toString("base64url");
}

/** Tokens are random, so a fast function is enough for them. The database
 * only has the digests. */
export async function digest(token: string): Promise<string> {
    return toHex(await crypto.subtle.digest("SHA-256", encoder.encode(token)));
}

// No characters that look like others.
const ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/** A code for people to type. */
export function newCode(groups: number): string {
    const letters = [...random(groups * 4)].map((byte) => ALPHABET[byte % 32]).join("");
    return letters.match(/.{4}/g)!.join("-");
}

/** Accepts small letters, and spaces for "-". */
export function cleanCode(code: string): string {
    const letters = code.toUpperCase().replace(/[^A-Z0-9]/g, "");
    return (letters.match(/.{1,4}/g) ?? []).join("-");
}

/** Compares without telling through the time how much was right. */
export function isSame(a: string, b: string): boolean {
    if (a.length !== b.length) return false;
    let difference = 0;
    for (let i = 0; i < a.length; i++) difference |= a.charCodeAt(i) ^ b.charCodeAt(i);
    return difference === 0;
}

async function hmacKey(key: Uint8Array, hash: string): Promise<CryptoKey> {
    return crypto.subtle.importKey("raw", key as BufferSource, { name: "HMAC", hash }, false, ["sign"]);
}

/** The one secret of the server, for different purposes. */
export class Secret {
    constructor(private readonly key: Uint8Array) {
        if (key.length !== 32) throw new Error("SECRET_KEY must be 32 bytes in base64");
    }

    async mac(purpose: string, text: string): Promise<string> {
        const key = await hmacKey(this.key, "SHA-256");
        const data = encoder.encode(`${purpose}\0${text}`);
        return toHex(await crypto.subtle.sign("HMAC", key, data));
    }

    private async encryptionKey(): Promise<CryptoKey> {
        const key = Buffer.from(await this.mac("encryption", ""), "hex");
        return crypto.subtle.importKey("raw", key, "AES-GCM", false, ["encrypt", "decrypt"]);
    }

    async encrypt(data: Uint8Array): Promise<string> {
        const iv = random(12);
        const algorithm = { name: "AES-GCM", iv: iv as BufferSource };
        const text = await crypto.subtle.encrypt(
            algorithm,
            await this.encryptionKey(),
            data as BufferSource,
        );
        return toBase64(Buffer.concat([iv, new Uint8Array(text)]));
    }

    async decrypt(text: string): Promise<Uint8Array> {
        const data = fromBase64(text);
        const algorithm = { name: "AES-GCM", iv: data.slice(0, 12) };
        return new Uint8Array(
            await crypto.subtle.decrypt(algorithm, await this.encryptionKey(), data.slice(12)),
        );
    }
}

/** For backups. The same file gives the same result, so that what didn't
 * change isn't sent again. The name belongs to it: files can't be exchanged.
 * scripts/restore.mjs has the other direction. */
export async function seal(key: Uint8Array, name: string, data: Uint8Array): Promise<Uint8Array> {
    if (key.length !== 32) throw new Error("BACKUP_KEY must be 32 bytes in base64");
    const derive = async (use: string) =>
        new Uint8Array(
            await crypto.subtle.sign("HMAC", await hmacKey(key, "SHA-256"), encoder.encode(use)),
        );
    const label = encoder.encode(`${name}\0`);
    const mac = await crypto.subtle.sign(
        "HMAC",
        await hmacKey(await derive("iv"), "SHA-256"),
        Buffer.concat([label, data]),
    );
    const iv = new Uint8Array(mac).slice(0, 12);
    const secret = await crypto.subtle.importKey(
        "raw",
        (await derive("encryption")) as BufferSource,
        "AES-GCM",
        false,
        ["encrypt"],
    );
    const sealed = await crypto.subtle.encrypt(
        { name: "AES-GCM", iv, additionalData: label },
        secret,
        data as BufferSource,
    );
    return Buffer.concat([encoder.encode("HLE1"), iv, new Uint8Array(sealed)]);
}

// Second factors: https://www.rfc-editor.org/rfc/rfc6238

async function totp(secret: Uint8Array, step: number): Promise<string> {
    const counter = new DataView(new ArrayBuffer(8));
    counter.setBigUint64(0, BigInt(step));
    const key = await hmacKey(secret, "SHA-1");
    const mac = new DataView(await crypto.subtle.sign("HMAC", key, counter.buffer));
    const value = mac.getUint32(mac.getUint8(19) & 15) & 0x7fffffff;
    return String(value % 1000000).padStart(6, "0");
}

/** Returns the time step of the code. It must be newer than the last one: a
 * code is valid once. */
export async function checkTotp(
    secret: Uint8Array,
    code: string,
    lastStep: number,
    seconds = Date.now() / 1000,
): Promise<number | null> {
    const current = Math.floor(seconds / 30);
    for (const step of [current - 1, current, current + 1]) {
        if (step > lastStep && isSame(await totp(secret, step), code.replace(/\s/g, ""))) return step;
    }
    return null;
}

/** https://www.rfc-editor.org/rfc/rfc4648#section-6 */
export function toBase32(data: Uint8Array): string {
    const bits = [...data].map((byte) => byte.toString(2).padStart(8, "0")).join("");
    return bits
        .match(/.{1,5}/g)!
        .map((five) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[parseInt(five.padEnd(5, "0"), 2)])
        .join("");
}
