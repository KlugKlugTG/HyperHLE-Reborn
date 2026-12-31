// Temporary: a server for the check, with two players. Prints what is needed.
import { createServer, request } from "node:http";
import { writeFileSync } from "node:fs";
import { event, start } from "../achievement-server/tests/harness.mjs";
const server = await start();
await server.open();
const [alice, bob] = [await server.person("Alice"), await server.person("Bob")];
const { id } = await alice.post("/posts", { title: "Hello", text: "First" });
let dropped = false;
const target = new URL(await server.mf.ready);
createServer((from, to) => {
    if (from.url === "/bob") {
        bob.post(`/posts/${id}/comments`, { text: "Nice game!" }).then(() => to.end("ok"), (e) => to.end(String(e)));
        return;
    }
    if (from.url === "/state") {
        const query = "SELECT (SELECT count(*) FROM images) images, (SELECT json_group_array(title||':'||(image IS NOT NULL)) FROM posts) posts, (SELECT json_group_array(id||'='||name) FROM games) games, (SELECT json_group_array(id||'='||title) FROM definitions) definitions";
        server.sql(query).then((rows) => to.end(JSON.stringify(rows)), (e) => to.end(String(e)));
        return;
    }
    console.log(from.method, from.url);
    // The first photo is lost, as with a bad connection.
    if (from.url === "/v1/images" && !dropped) {
        dropped = true;
        console.log("dropped");
        setTimeout(() => from.socket.destroy(), 300);
        return;
    }
    const on = request({ host: target.hostname, port: target.port, path: from.url, method: from.method,
        headers: { ...from.headers, "cf-connecting-ip": "10.1.1.1" } }, (answer) => {
        to.writeHead(answer.statusCode, answer.headers); answer.pipe(to); });
    on.on("error", () => to.destroy());
    from.pipe(on);
}).listen(8788, "0.0.0.0", () => {
    writeFileSync(process.argv[2], JSON.stringify({ access: alice.token, refresh: alice.refresh }));
    console.log("ready");
});
