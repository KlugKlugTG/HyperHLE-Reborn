// Talks to the server, and keeps the session.
//
// The token for requests is only in memory. The one that lasts is in a cookie
// that scripts can't read. Nothing is stored in the browser: everything is on
// the server.

export class ApiError extends Error {
    constructor(status, data) {
        super(data.message ?? "The server doesn't answer. Please try again.");
        Object.assign(this, { status, code: data.error, data });
    }
}

let token = null;
export let user = null;
const events = new EventTarget();
export const on = (name, listener) => events.addEventListener(name, listener);
const emit = (name) => events.dispatchEvent(new Event(name));

// All tabs share one session. Each new token ends the one before, so they
// tell each other.
const tabs = new BroadcastChannel("hyperhle-session");
tabs.onmessage = ({ data }) => {
    if (data.kind === "ask" && token) tabs.postMessage({ kind: "token", token, user });
    if (data.kind === "token") ({ token, user } = data);
    if (data.kind === "out" && token) forget();
};
function remember(answer) {
    token = answer.access_token;
    user = answer.user;
    tabs.postMessage({ kind: "token", token, user });
}
function forget() {
    token = user = null;
    emit("out");
}

const wait = (time) => new Promise((resolve) => setTimeout(resolve, time));
const json = { "Content-Type": "application/json" };

async function send(method, path, body, headers = {}) {
    const isFile = body instanceof Blob;
    let answer;
    try {
        answer = await fetch(`/v1${path}`, {
            method,
            headers: { ...(body === undefined ? {} : isFile ? { "Content-Type": body.type } : json), ...headers },
            body: body === undefined || isFile ? body : JSON.stringify(body),
        });
    } catch {
        throw new ApiError(0, { error: "offline", message: "You are offline, or the server is." });
    }
    if (answer.ok) return answer;
    throw new ApiError(answer.status, await answer.json().catch(() => ({})));
}
const read = (answer) => (answer.status === 204 ? undefined : answer.json());

/** Returns whether there is a session. `old` is the token that didn't work. */
async function refresh(old) {
    const again = async () => {
        // Another tab was faster.
        if (token && token !== old) return true;
        for (let attempt = 0; ; attempt++) {
            try {
                remember(await read(await send("POST", "/auth/refresh", {}, { "X-HyperHLE": "1" })));
                return true;
            } catch (error) {
                if (error.status === 409 && attempt < 3) await wait(300);
                else if (error.status === 401) return false;
                else throw error;
            }
        }
    };
    return navigator.locks ? navigator.locks.request("hyperhle-refresh", again) : again();
}

/** For the beginning. */
export async function resume() {
    tabs.postMessage({ kind: "ask" });
    await wait(80);
    return token ? true : refresh(null);
}

async function request(method, path, body) {
    for (let attempt = 0; ; attempt++) {
        const used = token;
        try {
            return await send(method, path, body, used ? { Authorization: `Bearer ${used}` } : {});
        } catch (error) {
            if (error.code !== "signed_out" || attempt) throw error;
            if (!(await refresh(used))) {
                if (user) forget();
                throw error;
            }
        }
    }
}
export const get = async (path) => read(await request("GET", path));
export const post = async (path, body = {}) => read(await request("POST", path, body));
export const put = async (path, body = {}) => read(await request("PUT", path, body));
export const patch = async (path, body = {}) => read(await request("PATCH", path, body));
export const remove = async (path) => read(await request("DELETE", path));
/** Without a session. */
export const open = async (method, path, body) => read(await send(method, path, body));

// Signing in

function keyFrom(password, salt, kdf) {
    return new Promise((resolve, reject) => {
        const worker = new Worker("/vendor/kdf.js", { type: "module" });
        const end = (action, value) => {
            worker.terminate();
            action(value);
        };
        worker.onmessage = ({ data }) =>
            data.key ? end(resolve, data.key) : end(reject, new Error(data.error));
        worker.onerror = () => end(reject, new Error("This browser is too old to sign in"));
        worker.postMessage({ password, salt, kdf });
    });
}
/** Asks for the salt of the account, and makes the key from the password. */
export async function keyFor(username, password) {
    const { salt, kdf } = await open("POST", "/auth/salt", { username });
    return keyFrom(password, salt, kdf);
}
/** For a new password. */
export async function newKey(password) {
    const { kdf } = await open("POST", "/auth/salt", { username: "new" });
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    const salt = [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
    return { salt, key: await keyFrom(password, salt, kdf) };
}

function browserName() {
    const agent = navigator.userAgent;
    const find = (...names) => names.find(([, expression]) => expression.test(agent))?.[0];
    const browser = find(["Edge", /Edg/], ["Opera", /OPR/], ["Firefox", /Firefox|FxiOS/], ["Chrome", /Chrome|CriOS/], ["Safari", /Safari/]);
    const system = find(["iPhone", /iPhone/], ["iPad", /iPad/], ["Android", /Android/], ["Windows", /Windows/], ["Mac", /Mac OS/], ["Linux", /Linux/]);
    return `${browser ?? "Browser"}${system ? ` on ${system}` : ""}`;
}
export const device = () => ({ id: "web", name: browserName() });

export async function login(username, password, code) {
    const key = await keyFor(username, password);
    const body = { username, key, device: device(), cookie: true, ...(code ? { code } : {}) };
    remember(await open("POST", "/auth/login", body));
}
export async function register(username, password, invitation) {
    const body = { username, ...(await newKey(password)), device: device(), cookie: true };
    if (invitation) body.invitation = invitation;
    const answer = await open("POST", "/auth/register", body);
    remember(answer);
    return answer.recovery_codes;
}
export async function logout() {
    await send("POST", "/auth/logout", {}, { "X-HyperHLE": "1" }).catch(() => {});
    tabs.postMessage({ kind: "out" });
    forget();
}
export function changeUser(changes) {
    user = { ...user, ...changes };
    tabs.postMessage({ kind: "token", token, user });
}

// Pictures need the token, so they can't simply be an address.

const pictures = new Map();
export function picture(id) {
    if (!pictures.has(id)) {
        const address = request("GET", `/images/${id}`)
            .then((answer) => answer.blob())
            .then((blob) => URL.createObjectURL(blob));
        address.catch(() => pictures.delete(id));
        pictures.set(id, address);
    }
    return pictures.get(id);
}
