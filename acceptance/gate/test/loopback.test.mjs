// loopback.mjs (kn-dev spec p1/12 D9): bytes both ways, half-close, and a refused target.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import net from "node:net";
import path from "node:path";
import { after, describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { startLoopback } from "../loopback.mjs";

const LOOPBACK = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "loopback.mjs");
const servers = [];
after(() => servers.forEach((s) => s.close()));

/** A target that answers each connection with "<prefix>" + what it read, after the client's end. */
async function target(prefix) {
  const server = net.createServer({ allowHalfOpen: true }, (socket) => {
    const chunks = [];
    socket.on("data", (c) => chunks.push(c));
    socket.on("end", () => socket.end(`${prefix}${Buffer.concat(chunks).toString()}`));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  servers.push(server);
  return server.address().port;
}

function exchange(port, text) {
  return new Promise((resolve, reject) => {
    const socket = net.connect({ host: "127.0.0.1", port, allowHalfOpen: true });
    const chunks = [];
    socket.on("data", (c) => chunks.push(c));
    socket.on("end", () => resolve(Buffer.concat(chunks).toString()));
    socket.on("close", () => resolve(Buffer.concat(chunks).toString()));
    socket.on("error", reject);
    socket.end(text);
  });
}

describe("loopback", () => {
  test("forwards both ways and keeps a half-closed connection open for the answer", async () => {
    const port = await target("echo:");
    const server = await startLoopback({ listen: "127.0.0.1:0", target: `127.0.0.1:${port}` });
    servers.push(server);
    const big = "x".repeat(1 << 20);
    assert.equal(await exchange(server.address().port, "GET / HTTP/1.1\r\n\r\n"), "echo:GET / HTTP/1.1\r\n\r\n");
    assert.equal((await exchange(server.address().port, big)).length, big.length + 5);
  });

  test("a target by name is looked up per connection", async () => {
    const port = await target("named:");
    const server = await startLoopback({ listen: "127.0.0.1:0", target: `localhost:${port}` });
    servers.push(server);
    assert.equal(await exchange(server.address().port, "hi"), "named:hi");
  });

  test("a refused target closes the client's connection and logs it", async () => {
    const closed = net.createServer();
    await new Promise((resolve) => closed.listen(0, "127.0.0.1", resolve));
    const port = closed.address().port;
    await new Promise((resolve) => closed.close(resolve));
    const lines = [];
    const server = await startLoopback({ listen: "127.0.0.1:0", target: `127.0.0.1:${port}`, log: (l) => lines.push(l) });
    servers.push(server);
    // closed without an answer: an empty end, or a reset when the request was still unread
    const answer = await exchange(server.address().port, "hi").catch((error) => error.code);
    assert.ok(answer === "" || answer === "ECONNRESET", `got ${answer}`);
    // a busy runner may have no local port left for the connect: EADDRNOTAVAIL is also a refusal
    assert.match(lines.join("\n"), /ECONNREFUSED|EADDRNOTAVAIL/);
  });

  test("the command prints its ready line and refuses a bad target", async () => {
    const port = await target("cli:");
    const child = spawn(process.execPath, [LOOPBACK, "--listen", "127.0.0.1:0", "--target", `127.0.0.1:${port}`]);
    const ready = await new Promise((resolve) => child.stdout.once("data", (d) => resolve(String(d))));
    child.kill("SIGTERM");
    assert.match(ready, /^loopback: listening on 127\.0\.0\.1:0, forwarding to 127\.0\.0\.1:\d+/);
    const bad = spawn(process.execPath, [LOOPBACK, "--target", "nohostport"]);
    const code = await new Promise((resolve) => bad.on("exit", resolve));
    assert.equal(code, 2);
  });
});
