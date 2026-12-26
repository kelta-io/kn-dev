#!/usr/bin/env node
// The gate runner's loopback (kn-dev spec p1/12, "The runner container", D2, D9): a TCP pipe from
// 127.0.0.1:8080 inside the runner container to the stack's edge, so the browser and every suite
// see exactly the origins the stack is configured with (http://localhost:8080 all-in-one;
// http://app.localhost:8080 and http://auth.app.localhost:8080 split, which `--add-host` maps to
// 127.0.0.1 for Node's resolver). No gate stack publishes a host port (R13), so this is the only
// way in. Node only, no package.
//
//   node acceptance/gate/loopback.mjs --target <host:port> [--listen 127.0.0.1:8080]
//
// <host> is the edge's service name on the stack network (kn in all-in-one, kn-edge in split).
// Every new connection looks the name up again and tries each address in turn, so a stopped
// replica (the fault cases stop one) costs a reconnect, not the run. Prints one line,
// "loopback: listening on <listen>, forwarding to <target>", once it accepts connections; errors
// go to stderr. It stops on SIGTERM or SIGINT.
import { lookup } from "node:dns/promises";
import net from "node:net";
import { parseArgs } from "node:util";
import { startStripeCapture } from "./stripe-capture.mjs";

const CONNECT_TIMEOUT_MS = 5_000;

function hostPort(value, what) {
  const match = /^(.+):(\d{1,5})$/.exec(value ?? "");
  if (!match || Number(match[2]) > 65535) throw new Error(`${what} must be <host>:<port>, not ${value}`);
  return { host: match[1].replace(/^\[(.*)\]$/, "$1"), port: Number(match[2]) };
}

/** Connects to the first address of `host` that answers within the timeout. */
async function connectAny(host, port) {
  const addresses = net.isIP(host) ? [{ address: host }] : await lookup(host, { all: true });
  let last = new Error(`no address for ${host}`);
  for (const { address } of addresses) {
    try {
      return await new Promise((resolve, reject) => {
        const socket = net.connect({ host: address, port });
        const timer = setTimeout(() => socket.destroy(new Error(`connect to ${address}:${port} timed out`)), CONNECT_TIMEOUT_MS);
        socket.once("connect", () => {
          clearTimeout(timer);
          socket.removeListener("error", reject);
          resolve(socket);
        });
        socket.once("error", (error) => {
          clearTimeout(timer);
          reject(error);
        });
      });
    } catch (error) {
      last = error;
    }
  }
  throw last;
}

/** Starts the forwarder; resolves to the listening server. */
export async function startLoopback({ listen, target, log = (line) => process.stderr.write(`${line}\n`) }) {
  const from = hostPort(listen, "--listen");
  const to = hostPort(target, "--target");
  const server = net.createServer({ allowHalfOpen: true, pauseOnConnect: true }, async (client) => {
    client.on("error", () => {});
    let upstream;
    try {
      upstream = await connectAny(to.host, to.port);
    } catch (error) {
      log(`loopback: ${to.host}:${to.port}: ${error.message}`);
      client.destroy();
      return;
    }
    upstream.on("error", () => client.destroy());
    client.on("error", () => upstream.destroy());
    client.on("close", () => upstream.destroy());
    upstream.on("close", () => client.destroy());
    client.pipe(upstream);
    upstream.pipe(client);
    client.resume();
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(from.port, from.host, resolve);
  });
  return server;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const { values } = parseArgs({ options: { listen: { type: "string", default: "127.0.0.1:8080" }, target: { type: "string" }, "stripe-capture": { type: "boolean", default: false } } });
    if (!values.target) throw new Error("usage: loopback.mjs --target <host:port> [--listen 127.0.0.1:8080]");
    const server = await startLoopback(values);
    const capture = values["stripe-capture"] ? await startStripeCapture() : null;
    console.log(`loopback: listening on ${values.listen}, forwarding to ${values.target}`);
    const stop = () => {
      capture?.close();
      server.close(() => process.exit(0));
    };
    process.on("SIGTERM", stop);
    process.on("SIGINT", stop);
  } catch (error) {
    console.error(`loopback: ${error.message}`);
    process.exit(2);
  }
}
