// acceptance/platform-modules/mcp-smoke.sh (kn-dev spec p5/23 C11) against a stubbed tenant A: a
// local HTTP server that speaks enough of kn-mcp's Streamable HTTP (spec p5/14 C8, C9: one SSE
// event per request, `202` for a notification, `405` for GET) for the SDK's initialize, tools/list,
// tools/call and resources/list, plus `GET /api/me` and the users PATCH that suspends the
// disposable user. REGISTER_SECRET names a stub that records each value.
//
// The probe's client imports `@modelcontextprotocol/sdk` from acceptance/platform-modules, so that
// suite must be installed (`npm ci` there) before these tests run.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { promisify } from "node:util";
import { GATE_DIR } from "../lib/list.mjs";
import { probeLine } from "../lib/run.mjs";
import { tempDir } from "./helpers.mjs";

const run = promisify(execFile);
const PROBE = path.join(GATE_DIR, "..", "platform-modules", "mcp-smoke.sh");
const ADMIN_TOKEN = "admin-token-0123456789abcdef";
const USER_TOKEN = "user-token-fedcba9876543210";
const ADMIN_ID = "0190a0a0-0000-7000-8000-0000000000ad";
const USER_ID = "0190a0a0-0000-7000-8000-0000000000d1";
const SLUG = "gate-a";
const TOOLS = ["list_collections", "describe_collection", "list_records", "get_record"];

/**
 * The stub. `scenario` steers it: `tools` (the names tools/list answers), `suspendRefuses` (false:
 * a suspended user's call is still answered), `suspendStatus` (the PATCH's answer), `userId` (the
 * disposable token's `/api/me` id).
 */
function stub() {
  const state = { scenario: {}, suspended: false, patches: [], seen: [] };
  const sse = (res, message) => {
    res.writeHead(200, { "Content-Type": "text/event-stream" });
    res.end(`event: message\ndata: ${JSON.stringify(message)}\n\n`);
  };
  const json = (res, status, body) => {
    res.writeHead(status, { "Content-Type": "application/vnd.api+json" });
    res.end(body === undefined ? "" : JSON.stringify(body));
  };
  const server = http.createServer((req, res) => {
    let raw = "";
    req.on("data", (chunk) => (raw += chunk));
    req.on("end", () => {
      const s = state.scenario;
      const auth = req.headers.authorization ?? "";
      const who = auth === `Bearer ${ADMIN_TOKEN}` ? "admin" : auth === `Bearer ${USER_TOKEN}` ? "user" : null;
      let rpc = null;
      try {
        rpc = raw === "" ? null : JSON.parse(raw).method;
      } catch {
        rpc = null;
      }
      state.seen.push({ method: req.method, url: req.url, who, rpc, protocol: req.headers["mcp-protocol-version"] });
      if (who === null) return json(res, 401, { errors: [{ status: "401", code: "UNAUTHENTICATED" }] });
      const refused = who === "user" && state.suspended && s.suspendRefuses !== false;
      if (req.url === `/${SLUG}/api/me` && req.method === "GET") {
        if (refused) return json(res, 401, { errors: [{ status: "401", code: "UNAUTHENTICATED" }] });
        return json(res, 200, { data: { type: "users", id: who === "admin" ? ADMIN_ID : (s.userId ?? USER_ID), attributes: {} } });
      }
      const user = req.url.match(new RegExp(`^/${SLUG}/api/users/([^/?]+)$`));
      if (user && req.method === "PATCH") {
        state.patches.push({ who, id: user[1], body: JSON.parse(raw) });
        const status = s.suspendStatus ?? 200;
        if (status === 200 && who === "admin") state.suspended = true;
        return json(res, status, status === 200 ? { data: { type: "users", id: user[1], attributes: { status: "INACTIVE" } } } : { errors: [{ code: "FORBIDDEN" }] });
      }
      if (req.url !== `/${SLUG}/modules/kn-mcp`) return json(res, 404, { errors: [{ code: "NOT_FOUND" }] });
      if (req.method === "GET") {
        res.writeHead(405, { "Content-Type": "application/json" });
        return res.end(JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32600, message: "no stream" } }));
      }
      if (refused) {
        res.writeHead(401, { "WWW-Authenticate": "Bearer", "Content-Type": "application/vnd.api+json" });
        return res.end(JSON.stringify({ errors: [{ status: "401", code: "UNAUTHENTICATED" }] }));
      }
      const message = JSON.parse(raw);
      if (message.id === undefined) {
        res.writeHead(202, { "Content-Type": "text/event-stream" });
        return res.end();
      }
      const answer = (result) => sse(res, { jsonrpc: "2.0", id: message.id, result });
      switch (message.method) {
        case "initialize":
          return answer({
            protocolVersion: message.params.protocolVersion,
            capabilities: { tools: { listChanged: false }, resources: { subscribe: false, listChanged: false } },
            serverInfo: { name: "kn-mcp", title: "Kelta MCP", version: "1.2.0" },
          });
        case "tools/list":
          return answer({
            tools: (s.tools ?? TOOLS).map((name) => ({ name, description: name, inputSchema: { type: "object", additionalProperties: false } })),
          });
        case "tools/call": {
          const collections = [{ name: "tasks", displayName: "Tasks", system: false, actions: ["read"] }];
          return answer({ content: [{ type: "text", text: JSON.stringify({ collections }) }], structuredContent: { collections }, isError: false });
        }
        case "resources/list":
          return answer({ resources: [{ uri: "kn://collections", name: "collections", mimeType: "application/json" }, { uri: "kn://docs/api", name: "api", mimeType: "text/markdown" }] });
        default:
          return sse(res, { jsonrpc: "2.0", id: message.id, error: { code: -32601, message: "Method not found" } });
      }
    });
  });
  return { server, state };
}

const { server, state } = stub();
let base;
before(async () => {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}/${SLUG}`;
});
after(() => new Promise((resolve) => server.close(resolve)));

/** Runs the probe against the stub with `scenario`; returns its exit code and output. */
async function probe(scenario = {}, env = {}) {
  state.scenario = scenario;
  state.suspended = false;
  state.patches = [];
  state.seen = [];
  const dir = tempDir("kn-mcp-smoke-");
  const register = path.join(dir, "register.mjs");
  writeFileSync(register, `import { appendFileSync, readFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(path.join(dir, "secrets"))}, readFileSync(0, "utf8") + "\\n");\n`);
  writeFileSync(path.join(dir, "secrets"), "");
  const vars = {
    PATH: process.env.PATH,
    API_BASE_URL: base,
    API_TOKEN: ADMIN_TOKEN,
    MCP_SMOKE_TOKEN: USER_TOKEN,
    REGISTER_SECRET: register,
    MCP_SMOKE_REFUSE_SECONDS: "2",
    MCP_SMOKE_TIMEOUT_MS: "5000",
    ...env,
  };
  let result;
  try {
    const { stdout, stderr } = await run("bash", [PROBE], { env: vars, timeout: 60_000 });
    result = { code: 0, stdout, stderr };
  } catch (error) {
    result = { code: error.code, stdout: error.stdout ?? "", stderr: error.stderr ?? "" };
  }
  result.secrets = readFileSync(path.join(dir, "secrets"), "utf8").split("\n").filter(Boolean);
  return result;
}

const lines = (stdout) => stdout.split("\n").filter(Boolean);
const fails = (stdout) => lines(stdout).filter((line) => line.startsWith("FAIL"));
const STEPS = [
  "initialize",
  "tools/list",
  "tools/call list_collections",
  "resources/list",
  "delegated tools/call list_collections",
  "tools/call refused after the suspension",
];

describe("mcp-smoke.sh", () => {
  test("every step passes: 6 PASS lines and exit 0", async () => {
    const result = await probe();
    assert.equal(result.code, 0, result.stdout + result.stderr);
    const parsed = lines(result.stdout).map(probeLine);
    assert.deepEqual(parsed.map((p) => p?.outcome), Array(6).fill("passed"), result.stdout);
    assert.deepEqual(parsed.map((p) => p.title), STEPS.map((s) => `mcp-smoke › ${s}`));
    assert.match(result.stdout, /^PASS {3}mcp-smoke › initialize \(2025-11-25, kn-mcp 1\.2\.0\)$/m);
    assert.match(result.stdout, /^PASS {3}mcp-smoke › tools\/call refused after the suspension \(HTTP 401\)$/m);
  });

  test("a real client: 2025-11-25 on every request, the admin's steps then the disposable user's, suspended by the admin", async () => {
    const result = await probe();
    assert.equal(result.code, 0, result.stdout);
    const mcp = state.seen.filter((r) => r.url === `/${SLUG}/modules/kn-mcp` && r.method === "POST");
    // Each client's initialize carries no header yet; every later request the negotiated version.
    assert.ok(mcp.filter((r) => r.rpc !== "initialize").every((r) => r.protocol === "2025-11-25"), JSON.stringify(mcp));
    assert.deepEqual(mcp.filter((r) => r.rpc === "initialize").map((r) => r.who), ["admin", "user"]);
    assert.deepEqual(mcp.filter((r) => r.rpc === "tools/call").map((r) => r.who), ["admin", "user", "user"]);
    assert.deepEqual([...new Set(mcp.map((r) => r.who))], ["admin", "user"]);
    assert.deepEqual(state.patches, [{ who: "admin", id: USER_ID, body: { data: { type: "users", id: USER_ID, attributes: { status: "INACTIVE" } } } }]);
  });

  test("a call refused after the suspension passes; one still accepted prints FAIL", async () => {
    const result = await probe({ suspendRefuses: false });
    assert.equal(result.code, 1);
    assert.equal(lines(result.stdout).filter((l) => l.startsWith("PASS")).length, 5, result.stdout);
    assert.deepEqual(fails(result.stdout).length, 1, result.stdout);
    assert.match(fails(result.stdout)[0], /^FAIL {3}mcp-smoke › tools\/call refused after the suspension: still accepted 2s after the suspension: a successful result$/);
    assert.equal(probeLine(fails(result.stdout)[0]).outcome, "failed");
  });

  test("a missing tool prints FAIL and stops the probe", async () => {
    const result = await probe({ tools: ["describe_collection", "list_records"] });
    assert.equal(result.code, 1);
    assert.deepEqual(lines(result.stdout).map((l) => l.split(" ")[0]), ["PASS", "FAIL"], result.stdout);
    assert.match(fails(result.stdout)[0], /^FAIL {3}mcp-smoke › tools\/list: list_collections is not listed \(2 tools: describe_collection, list_records\)$/);
    assert.equal(state.patches.length, 0, "nobody is suspended after a failed step");
  });

  test("a suspension the API refuses prints FAIL", async () => {
    const result = await probe({ suspendStatus: 403 });
    assert.equal(result.code, 1);
    assert.match(fails(result.stdout)[0], /^FAIL {3}mcp-smoke › tools\/call refused after the suspension: suspending the user answered 403 FORBIDDEN$/);
  });

  test("a disposable token that is the admin's prints FAIL before anyone is suspended", async () => {
    const result = await probe({ userId: ADMIN_ID });
    assert.equal(result.code, 1);
    assert.match(fails(result.stdout)[0], /^FAIL {3}mcp-smoke › delegated tools\/call list_collections: MCP_SMOKE_TOKEN is tenant A's admin's/);
    assert.equal(state.patches.length, 0);
  });

  test("an endpoint that refuses the admin prints FAIL at initialize", async () => {
    const result = await probe({}, { API_TOKEN: "another-token-not-known-0000" });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), ["FAIL   mcp-smoke › initialize: HTTP 401"]);
  });

  test("tokens are registered before use and never printed", async () => {
    for (const scenario of [{}, { suspendRefuses: false }, { tools: [] }]) {
      const result = await probe(scenario);
      assert.deepEqual(result.secrets, [ADMIN_TOKEN, USER_TOKEN]);
      for (const token of [ADMIN_TOKEN, USER_TOKEN]) {
        assert.ok(!result.stdout.includes(token), "a token in stdout");
        assert.ok(!result.stderr.includes(token), "a token in stderr");
      }
    }
  });

  test("a missing variable exits 2 and contacts nothing", async () => {
    const result = await probe({}, { MCP_SMOKE_TOKEN: "" });
    assert.equal(result.code, 2);
    assert.match(result.stderr, /set MCP_SMOKE_TOKEN/);
    assert.equal(state.seen.length, 0);
  });
});
