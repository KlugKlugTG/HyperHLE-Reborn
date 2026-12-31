// Makes the key from a password, on this device. In a worker of its own: it
// takes a moment, on purpose.
import { argon2id } from "@noble/hashes/argon2.js";

const toHex = (data) => [...data].map((byte) => byte.toString(16).padStart(2, "0")).join("");

self.onmessage = ({ data: { password, salt, kdf } }) => {
    // The server must not be able to ask for something weak.
    if (kdf.name !== "argon2id" || kdf.memory < 19456 || kdf.passes < 2 || kdf.length !== 32) {
        self.postMessage({ error: "This server asks for an unsafe way to sign in" });
        return;
    }
    const bytes = Uint8Array.from(salt.match(/../g), (byte) => parseInt(byte, 16));
    // The same letters can be written in different ways.
    const key = argon2id(password.normalize("NFKC"), bytes, {
        t: kdf.passes,
        m: kdf.memory,
        p: kdf.lanes,
        dkLen: kdf.length,
    });
    self.postMessage({ key: toHex(key) });
};
