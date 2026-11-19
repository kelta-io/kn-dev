#!/usr/bin/env node
// P5.23 — the MCP smoke's client (kn-dev spec p5/23 C11), run by ./mcp-smoke.sh, which documents
// the steps, the lines and the environment. A real MCP client: the official TypeScript SDK
// (`@modelcontextprotocol/sdk`, pinned in this suite's package-lock.json) over Streamable HTTP,
// revision 2025-11-25 (spec p5/14 C8, C9), against tenant A's kn-mcp route.
//
// Tokens arrive in the environment only, are sent only as `Authorization: Bearer`, and are never
// printed: every line this script writes passes through `clean`, which also cuts it to 300
// characters.
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport, StreamableHTTPError } from "@modelcontextprotocol/sdk/client/streamableHttp.js";

const PROTOCOL = "2025-11-25";
const READ_TOOL = "list_collections";
const COLLECTIONS_RESOURCE = "kn://collections";

const env = (name, fallback) => {
  const value = process.env[name];
  return value === undefined || value === "" ? fallback : value;
};
const BASE = env("API_BASE_URL", "").replace(/\/+$/, "");
const ADMIN_TOKEN = env("API_TOKEN", "");
const USER_TOKEN = env("MCP_SMOKE_TOKEN", "");
const ENDPOINT = env("MCP_URL", `${BASE}/modules/kn-mcp`);
const TIMEOUT_MS = Number(env("MCP_SMOKE_TIMEOUT_MS", "30000"));
const REFUSE_SECONDS = Number(env("MCP_SMOKE_REFUSE_SECONDS", "30"));

const SECRETS = [ADMIN_TOKEN, USER_TOKEN].filter((value) => value.length >= 8);
/** One line of output: no token, no newline, at most 300 characters. */
function clean(text) {
  let line = String(text).replace(/\s+/g, " ").trim();
  for (const secret of SECRETS) line = line.split(secret).join("[redacted]");
  return line.length > 300 ? `${line.slice(0, 297)}...` : line;
}
const pass = (step, detail) => process.stdout.write(`PASS   mcp-smoke › ${step}${detail ? ` (${clean(detail)})` : ""}\n`);
class StepFailure extends Error {}
const failure = (why) => new StepFailure(why);

/** Why an SDK or fetch call threw, without any body text beyond the cut. */
function why(error) {
  if (error instanceof StreamableHTTPError) return `HTTP ${error.code}`;
  if (error instanceof StepFailure) return error.message;
  const code = error?.code === undefined ? "" : ` ${error.code}`;
  return `${error?.name ?? "Error"}${code}: ${error?.message ?? error}`;
}

/** An MCP client of `token`, connected (`initialize`, then `notifications/initialized`). */
async function connect(token) {
  const client = new Client({ name: "kn-mcp-smoke", version: "1.0.0" });
  const transport = new StreamableHTTPClientTransport(new URL(ENDPOINT), {
    requestInit: { headers: { Authorization: `Bearer ${token}` } },
  });
  await client.connect(transport, { timeout: TIMEOUT_MS });
  return { client, transport };
}

/** A tenant A API call with `token`: `{status, body}` (body parsed when JSON, else null). */
async function api(method, path, token, body) {
  const headers = { Accept: "application/vnd.api+json", Authorization: `Bearer ${token}` };
  if (body !== undefined) headers["Content-Type"] = "application/vnd.api+json";
  const response = await fetch(`${BASE}${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    redirect: "manual",
    signal: AbortSignal.timeout(TIMEOUT_MS),
  });
  const text = await response.text();
  let parsed = null;
  try {
    parsed = text === "" ? null : JSON.parse(text);
  } catch {
    parsed = null;
  }
  return { status: response.status, body: parsed };
}

/** The error codes of a JSON:API error document, for a FAIL line. */
const codes = (body) => (Array.isArray(body?.errors) ? body.errors.map((e) => e?.code).filter(Boolean).join(", ") : "");

async function meId(token, who) {
  const me = await api("GET", "/api/me", token);
  const id = me.body?.data?.id;
  if (me.status !== 200 || typeof id !== "string") throw failure(`GET /api/me as ${who} answered ${me.status}${codes(me.body) ? ` ${codes(me.body)}` : ""}`);
  return id;
}

/** `tools/call` of the read tool; throws unless it is a successful tool result. */
async function readCall(client) {
  const result = await client.callTool({ name: READ_TOOL, arguments: {} }, undefined, { timeout: TIMEOUT_MS });
  if (result.isError === true) {
    const status = result.structuredContent?.status;
    throw failure(`a tool error${status === undefined ? "" : ` (status ${status})`}`);
  }
  if (!Array.isArray(result.structuredContent?.collections)) throw failure("the result holds no collections list");
  return result.structuredContent.collections.length;
}

/**
 * `tools/call` of the read tool after the suspension: "refused" when the edge or the API refuses
 * the caller (HTTP 401 or 403, or a tool error whose platform status is 401 or 403); else
 * "accepted: <how>".
 */
async function refusedCall(client) {
  try {
    const result = await client.callTool({ name: READ_TOOL, arguments: {} }, undefined, { timeout: TIMEOUT_MS });
    const status = result.structuredContent?.status;
    if (result.isError === true && (status === 401 || status === 403)) return { refused: true, how: `tool error ${status}` };
    return { refused: false, how: result.isError === true ? `a tool error (status ${status})` : "a successful result" };
  } catch (error) {
    if (error instanceof StreamableHTTPError && (error.code === 401 || error.code === 403)) return { refused: true, how: `HTTP ${error.code}` };
    return { refused: false, how: why(error) };
  }
}

const STEPS = [];
const step = (name, run) => STEPS.push({ name, run });
const state = {};

step("initialize", async () => {
  const { client, transport } = await connect(ADMIN_TOKEN);
  state.admin = client;
  const negotiated = transport.protocolVersion;
  if (negotiated !== PROTOCOL) throw failure(`negotiated protocol ${negotiated ?? "none"}, not ${PROTOCOL}`);
  const server = client.getServerVersion();
  if (server?.name !== "kn-mcp") throw failure(`serverInfo.name is ${server?.name ?? "absent"}, not kn-mcp`);
  if (client.getServerCapabilities()?.tools === undefined) throw failure("the server declares no tools capability");
  return `${PROTOCOL}, ${server.name} ${server.version}`;
});

step("tools/list", async () => {
  const { tools } = await state.admin.listTools(undefined, { timeout: TIMEOUT_MS });
  const names = tools.map((tool) => tool.name);
  if (!names.includes(READ_TOOL)) throw failure(`${READ_TOOL} is not listed (${names.length} tools: ${names.slice(0, 10).join(", ")})`);
  return `${names.length} tools`;
});

step(`tools/call ${READ_TOOL}`, async () => `${await readCall(state.admin)} collections`);

step("resources/list", async () => {
  const { resources } = await state.admin.listResources(undefined, { timeout: TIMEOUT_MS });
  const uris = resources.map((resource) => resource.uri);
  if (!uris.includes(COLLECTIONS_RESOURCE)) throw failure(`${COLLECTIONS_RESOURCE} is not listed (${uris.length} resources)`);
  return `${uris.length} resources`;
});

step(`delegated tools/call ${READ_TOOL}`, async () => {
  // The probe's own disposable user: never tenant A's admin, so the suspension below ends only it.
  const [adminId, userId] = [await meId(ADMIN_TOKEN, "the admin"), await meId(USER_TOKEN, "the disposable user")];
  if (adminId === userId) throw failure("MCP_SMOKE_TOKEN is tenant A's admin's, not a disposable user's");
  state.userId = userId;
  const { client } = await connect(USER_TOKEN);
  state.user = client;
  return `${await readCall(client)} collections`;
});

step("tools/call refused after the suspension", async () => {
  // Spec p5/01 C14, C16: the caller's status change ends its delegated tokens within the edge's
  // bound; the refusal is awaited for MCP_SMOKE_REFUSE_SECONDS.
  const suspended = await api("PATCH", `/api/users/${state.userId}`, ADMIN_TOKEN, {
    data: { type: "users", id: state.userId, attributes: { status: "INACTIVE" } },
  });
  if (suspended.status !== 200) throw failure(`suspending the user answered ${suspended.status}${codes(suspended.body) ? ` ${codes(suspended.body)}` : ""}`);
  const deadline = Date.now() + REFUSE_SECONDS * 1000;
  for (;;) {
    const outcome = await refusedCall(state.user);
    if (outcome.refused) return outcome.how;
    if (Date.now() >= deadline) throw failure(`still accepted ${REFUSE_SECONDS}s after the suspension: ${outcome.how}`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
});

let failed = false;
for (const { name, run } of STEPS) {
  try {
    pass(name, await run());
  } catch (error) {
    // Every later step needs this one's client or user: stop here.
    process.stdout.write(`FAIL   mcp-smoke › ${name}: ${clean(why(error))}\n`);
    failed = true;
    break;
  }
}
for (const client of [state.admin, state.user]) await client?.close().catch(() => {});
process.exit(failed ? 1 : 0);
