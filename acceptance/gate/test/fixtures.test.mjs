// fixtures.sh against a stand-in stack: a local HTTP server answers the settings, users, profiles,
// claim-link and authorize calls, and test/fixtures/stub-platform/ stands in for the acceptance/platform
// scripts and kn-dev's stack-origin.sh. kn-dev spec p1/12 R24: the secrets go only to the 0600
// env file, never to stdout or stderr; the file is written on a tmpfs or not at all. With
// KN_PHASE=3 (spec p3/15 C18): the git tenant and the GitHub stand-in's egress host. Spec p5/19
// C12: every copy of the CLI client sets `refreshTokens: false`, one copy is the identity suite's
// client without refresh tokens, and the platform admin's sign-in with the seeded CLI client (which
// has refresh tokens, C11) revokes its grant once it is done. With KN_PHASE=6 (spec p6/04 C17):
// kn-files' store credential and settings, the https-only connect origin and tenant A's sweep schedule;
// spec p6/10 C20: the echo API's host in apis.call.private-hosts, not in net.egress.allowed-hosts.
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { appendFileSync, chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { promisify } from "node:util";
import { FIXTURES } from "./helpers.mjs";
import { GATE_DIR } from "../lib/list.mjs";

const run = promisify(execFile);
const STUBS = path.join(FIXTURES, "stub-platform");
const SHM = process.platform === "linux" ? "/dev/shm" : standInTmpfs();

/**
 * macOS has no tmpfs, and fixtures.sh writes its secrets nowhere else. These tests' secrets are
 * stand-ins, so there a `stat` on PATH calls one temporary directory a tmpfs and any other a disk:
 * the script keeps its check, and its refusal is still tested.
 */
function standInTmpfs() {
  const root = mkdtempSync(path.join(realpathSync(tmpdir()), "kn-gate-tmpfs-"));
  process.on("exit", () => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "bin"));
  writeFileSync(path.join(root, "bin", "stat"), `#!/usr/bin/env bash
[[ "$1 $2 $3" == "-f -c %T" ]] || exec /usr/bin/stat "$@"
case "$4" in ${root} | ${root}/*) echo tmpfs ;; *) echo disk ;; esac
`, { mode: 0o755 });
  process.env.PATH = `${path.join(root, "bin")}:${process.env.PATH}`;
  return root;
}

/** The id the psql stub answers for the retired module version (spec p4/16 C6). */
const RETIRED_ID = "01900000-0000-4000-8000-000000000201";

/**
 * A psql on PATH in `bin` (Phase 4 on): it records its arguments, its connection's environment
 * and its script in `log`, and answers `answer` (default RETIRED_ID) as the script's one row.
 */
function psqlStub(bin, log, answer = RETIRED_ID) {
  execFileSync("mkdir", ["-p", bin]);
  writeFileSync(path.join(bin, "psql"), `#!/usr/bin/env bash
{ printf 'psql %s\\n' "$*"; printf 'env %s %s %s %s\\n' "$PGHOST" "$PGPORT" "$PGDATABASE" "$PGUSER"; cat; } >> ${JSON.stringify(log)}
printf '%s\\n' ${JSON.stringify(answer)}
`);
  chmodSync(path.join(bin, "psql"), 0o755);
  return bin;
}
// The file goes on a tmpfs; fixtures.sh needs bash, curl and jq (the runner image has them).
const skipReason = (() => {
  try {
    if (execFileSync("stat", ["-f", "-c", "%T", SHM], { encoding: "utf-8" }).trim() !== "tmpfs") return `${SHM} is not a tmpfs`;
    for (const tool of ["bash", "curl", "jq"]) execFileSync("sh", ["-c", `command -v ${tool}`], { stdio: "ignore" });
    return false;
  } catch {
    return `needs ${SHM} on a tmpfs, bash, curl and jq`;
  }
})();

const SEEDED_CLIENTS = [
  { clientId: "kelta-platform", name: "Kelta Platform", type: "public", redirectRule: "origin-tenant-callback", redirectUris: ["http://localhost:5173/auth/callback"], scopes: ["openid"], accessTokenTtlSeconds: 3600, idTokenTtlSeconds: 1800 },
  { clientId: "kelta-cli", name: "Kelta CLI", type: "public", redirectRule: "loopback-tenant-callback", redirectUris: [], scopes: ["openid", "profile", "email"], requirePkce: true, accessTokenTtlSeconds: 900, idTokenTtlSeconds: 1800, apiAccess: true },
];

/** The stand-in stack: what fixtures.sh calls, with the state a test reads back. */
function stack(log) {
  const state = { ready: {}, readyCalls: {}, settings: {}, writes: {}, users: {}, usernames: {}, claimed: {}, clients: new Set(SEEDED_CLIENTS.map((c) => c.clientId)), unauthenticated: 0, revocations: [], cliAfterRevocation: 0 };
  let origin = "";
  let next = 0;
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", () => {
      const url = new URL(req.url, origin);
      const send = (status, value, type = "application/vnd.api+json", headers = {}) => {
        res.writeHead(status, { "content-type": type, ...headers });
        res.end(typeof value === "string" ? value : JSON.stringify(value));
      };
      const bearer = /^Bearer \S+$/.test(req.headers.authorization ?? "");
      const p = url.pathname;
      let m;
      // A module service's readiness probe (Phase 4), unauthenticated: answers 503 until state.ready[name] calls.
      if (req.method === "GET" && (m = /^\/readyz\/([a-z-]+)$/.exec(p))) {
        state.readyCalls[m[1]] = (state.readyCalls[m[1]] ?? 0) + 1;
        const after = state.ready[m[1]];
        return send(after !== undefined && state.readyCalls[m[1]] > after ? 200 : 503, "", "text/plain");
      }
      if (req.method === "GET" && p === "/dev/api/me") {
        return send(bearer ? 200 : 401, { data: { type: "me", id: "platform-admin" } });
      }
      if (req.method === "GET" && (m = /^\/auth\/([a-z0-9-]+)\/oauth2\/authorize$/.exec(p))) {
        return state.clients.has(url.searchParams.get("client_id")) ? send(302, "", "text/plain", { location: "/x" }) : send(400, "unknown client", "text/html");
      }
      if (req.method === "GET" && (m = /^\/auth\/([a-z0-9-]+)\/\.well-known\/openid-configuration$/.exec(p))) {
        return send(200, { issuer: `${origin}/auth/${m[1]}`, revocation_endpoint: `${origin}/auth/${m[1]}/oauth2/revoke` }, "application/json");
      }
      if (req.method === "POST" && (m = /^\/auth\/([a-z0-9-]+)\/oauth2\/revoke$/.exec(p))) {
        state.revocations.push({ slug: m[1], type: req.headers["content-type"], form: Object.fromEntries(new URLSearchParams(body)) });
        return send(200, "", "application/json");
      }
      if (req.method === "GET" && (m = /^\/auth\/([a-z0-9-]+)\/claim$/.exec(p))) {
        return send(200, `<html><form method="post" action="&#x2f;auth&#x2f;${m[1]}&#x2f;claim"><input type="hidden" name="token" value=""><input type="password" name="newPassword"><input type="password" name="confirmPassword"></form></html>`, "text/html");
      }
      if (req.method === "POST" && (m = /^\/auth\/([a-z0-9-]+)\/claim$/.exec(p))) {
        const form = new URLSearchParams(body);
        const userId = (form.get("token") ?? "").replace(/^tok-/, "");
        const ok = req.headers.origin === origin && userId in state.users && form.get("newPassword") === form.get("confirmPassword");
        if (!ok) return send(400, "<title>Set your password</title>", "text/html");
        state.claimed[state.users[userId].email] = form.get("newPassword");
        appendFileSync(log, `claim\t${state.users[userId].email}\t${form.get("newPassword")}\n`);
        return send(200, "<html><head><title>Acceptance Tenant</title></head><body><h1>Password set</h1></body></html>", "text/html");
      }
      if (!bearer) {
        state.unauthenticated += 1;
        return send(401, { errors: [{ code: "UNAUTHORIZED" }] });
      }
      // A kelta-cli access token used after a revocation: its grant was revoked too early.
      try {
        const claims = JSON.parse(Buffer.from(req.headers.authorization.slice(7).split(".")[1], "base64url"));
        if (claims.client_id === "kelta-cli" && state.revocations.length > 0) state.cliAfterRevocation += 1;
      } catch {
        // Not one of the stub's tokens.
      }
      if (req.method === "POST" && (m = /^\/auth\/([a-z0-9-]+)\/claim-links$/.exec(p))) {
        const userId = JSON.parse(body).data.attributes.userId;
        return send(201, { data: { type: "claim-links", attributes: { url: `${origin}/auth/${m[1]}/claim#tok-${userId}` } } });
      }
      if (req.method === "GET" && p === "/dev/api/admin/settings/identity.clients") {
        return send(200, { data: { type: "effective-settings", id: "identity.clients", attributes: { value: SEEDED_CLIENTS } } });
      }
      if (req.method === "GET" && p === "/dev/api/admin/settings/net.egress.allowed-hosts") {
        // The effective value: the stored platform value, else the seeded default [].
        const value = state.settings["net.egress.allowed-hosts"] ?? [];
        return send(200, { data: { type: "effective-settings", id: "net.egress.allowed-hosts", attributes: { value } } });
      }
      if (req.method === "GET" && (m = /^\/dev\/api\/admin\/settings\/(notify\.feedback\.ses\.cert-(?:hosts|subjects)|apis\.call\.private-hosts|identity\.client-metadata-documents\.private-hosts)$/.exec(p))) {
        // Phase 5's and 6's list settings (and spec p8/07's): the stored platform value, else the seeded default [].
        return send(200, { data: { type: "effective-settings", id: m[1], attributes: { value: state.settings[m[1]] ?? [] } } });
      }
      // The platform values are `setting-values` resources (spec p2/40 → Settings): ids `value-<key>`.
      const stored = (key) => ({ type: "setting-values", id: `value-${key}`, attributes: { key, scope: "platform", value: state.settings[key] } });
      const store = (key, value) => {
        state.settings[key] = value;
        state.writes[key] = (state.writes[key] ?? 0) + 1;
        state.order = [...(state.order ?? []), key];
        if (key === "identity.clients") for (const client of value) state.clients.add(client.clientId);
      };
      if (req.method === "GET" && p === "/dev/api/admin/setting-values") {
        const key = url.searchParams.get("filter[key]");
        const scope = url.searchParams.get("filter[scope]");
        return send(200, { data: key in state.settings && scope === "platform" ? [stored(key)] : [] });
      }
      if (req.method === "POST" && p === "/dev/api/admin/setting-values") {
        const { key, scope, value } = JSON.parse(body).data.attributes;
        if (scope !== "platform") return send(400, { errors: [{ code: "SCOPE_NOT_ALLOWED" }] });
        if (key in state.settings) return send(409, { errors: [{ code: "CONFLICT", meta: { id: `value-${key}` } }] });
        store(key, value);
        return send(201, { data: stored(key) });
      }
      if (req.method === "PATCH" && (m = /^\/dev\/api\/admin\/setting-values\/value-([a-z.-]+)$/.exec(p))) {
        const { data } = JSON.parse(body);
        if (!(m[1] in state.settings) || data.id !== `value-${m[1]}`) return send(404, { errors: [{ code: "NOT_FOUND" }] });
        store(m[1], data.attributes.value);
        return send(200, { data: stored(m[1]) });
      }
      if (req.method === "GET" && p === "/gate-a/api/me") {
        return send(200, { data: { type: "principals", id: "user-admin", attributes: { email: "gate-a@example.test" } } });
      }
      if (req.method === "PATCH" && (m = /^\/gate-a\/api\/users\/([a-z0-9-]+)$/.exec(p))) {
        state.usernames[m[1]] = JSON.parse(body).data.attributes.username;
        return send(200, { data: { type: "users", id: m[1] } });
      }
      if (req.method === "GET" && p === "/gate-a/api/profiles") {
        return send(200, { data: [{ type: "profiles", id: `profile:${url.searchParams.get("filter[name][eq]")}` }] });
      }
      // Phase 5 (spec p5/23 C3): kn-mcp's install, the delegate's profile and tenant A's id.
      if (req.method === "GET" && p === "/gate-a/api/tenant-modules") {
        return send(200, { data: [] });
      }
      if (req.method === "GET" && p === "/gate-a/api/module-versions") {
        return send(200, { data: ["0.9.0", "0.10.0"].map((version) => ({ type: "module-versions", id: `kn-mcp@${version}`, attributes: { moduleId: "kn-mcp", version } })) });
      }
      if (req.method === "POST" && p === "/gate-a/api/tenant-module-plans") {
        state.mcpPlans = [...(state.mcpPlans ?? []), JSON.parse(body).data];
        return send(200, { data: { type: "tenant-module-plans", id: "plan-digest", attributes: { blockers: [] } } });
      }
      if (req.method === "POST" && p === "/gate-a/api/tenant-module-applies") {
        state.mcpApplies = [...(state.mcpApplies ?? []), JSON.parse(body).data];
        return send(201, { data: { type: "tenant-module-applies", id: "apply-1" } });
      }
      if (req.method === "POST" && p === "/gate-a/api/profiles") {
        const { attributes } = JSON.parse(body).data;
        state.profiles = [...(state.profiles ?? []), attributes.name];
        return send(201, { data: { type: "profiles", id: `profile:${attributes.name}`, attributes } });
      }
      if (req.method === "POST" && p === "/gate-a/api/profile-system-permissions") {
        const { attributes, relationships } = JSON.parse(body).data;
        state.grants = [...(state.grants ?? []), `${relationships.profileId.data.id}\t${attributes.permissionName}`];
        return send(201, { data: { type: "profile-system-permissions", id: `grant-${state.grants.length}` } });
      }
      // Phase 6 (spec p6/04 C17): the store's platform credential, the connect origins and the sweep's row.
      if (req.method === "GET" && p === "/dev/api/admin/platform-credentials") {
        const name = url.searchParams.get("filter[name]");
        const rows = Object.entries(state.credentials ?? {}).filter(([, c]) => c.name === name);
        return send(200, { data: rows.map(([id, c]) => ({ type: "platform-credentials", id, attributes: { name: c.name, credentialType: c.credentialType, properties: c.properties } })) });
      }
      if (req.method === "POST" && p === "/dev/api/admin/platform-credentials") {
        const { attributes } = JSON.parse(body).data;
        const id = `credential-${Object.keys(state.credentials ?? {}).length + 1}`;
        state.credentials = { ...(state.credentials ?? {}), [id]: attributes };
        state.credentialWrites = [...(state.credentialWrites ?? []), `POST ${id}`];
        return send(201, { data: { type: "platform-credentials", id, attributes: { name: attributes.name } } });
      }
      if (req.method === "PATCH" && (m = /^\/dev\/api\/admin\/platform-credentials\/(credential-[0-9]+)$/.exec(p))) {
        const { data } = JSON.parse(body);
        if (!(m[1] in (state.credentials ?? {})) || data.id !== m[1]) return send(404, { errors: [{ code: "NOT_FOUND" }] });
        state.credentials[m[1]] = { ...state.credentials[m[1]], ...data.attributes };
        state.credentialWrites = [...(state.credentialWrites ?? []), `PATCH ${m[1]}`];
        return send(200, { data: { type: "platform-credentials", id: m[1] } });
      }
      if (req.method === "GET" && p === "/dev/api/admin/settings/edge.connect-origins") {
        return send(200, { data: { type: "effective-settings", id: "edge.connect-origins", attributes: { value: state.settings["edge.connect-origins"] ?? [] } } });
      }
      if (req.method === "GET" && p === "/gate-a/api/scheduled-jobs") {
        const name = url.searchParams.get("filter[name]");
        const rows = state.sweep && name === state.sweep.name ? [{ type: "scheduled-jobs", id: "job-sweep", attributes: state.sweep }] : [];
        return send(200, { data: rows });
      }
      if (req.method === "PATCH" && p === "/gate-a/api/scheduled-jobs/job-sweep") {
        const { data } = JSON.parse(body);
        if (!state.sweep || data.id !== "job-sweep") return send(404, { errors: [{ code: "NOT_FOUND" }] });
        state.sweep = { ...state.sweep, ...data.attributes };
        state.sweepWrites = (state.sweepWrites ?? 0) + 1;
        return send(200, { data: { type: "scheduled-jobs", id: "job-sweep", attributes: state.sweep } });
      }
      // A tenant's own values, as the platform admin writes them (spec p2/06; Phase 9, spec p9/14 C4).
      if ((m = /^\/dev\/api\/admin\/tenants\/([a-z0-9-]+)\/setting-values(?:\/(tv-[a-z.-]+))?$/.exec(p))) {
        state.tenantValues ??= {};
        const values = (state.tenantValues[m[1]] ??= {});
        const resource = (key) => ({ type: "setting-values", id: `tv-${key}`, attributes: { key, scope: "tenant", value: values[key] } });
        if (req.method === "GET" && !m[2]) return send(200, { data: Object.keys(values).map(resource) });
        const { data } = JSON.parse(body || "{}");
        if (req.method === "POST" && !m[2]) {
          if (data.attributes.scope !== "tenant") return send(400, { errors: [{ code: "enum" }] });
          if (data.attributes.key in values) return send(409, { errors: [{ code: "CONFLICT" }] });
          values[data.attributes.key] = data.attributes.value;
          state.tenantWrites = [...(state.tenantWrites ?? []), `POST ${m[1]} ${data.attributes.key}`];
          return send(201, { data: resource(data.attributes.key) });
        }
        if (req.method === "PATCH" && m[2]) {
          const key = m[2].slice(3);
          if (!(key in values) || data.id !== m[2]) return send(404, { errors: [{ code: "NOT_FOUND" }] });
          values[key] = data.attributes.value;
          state.tenantWrites = [...(state.tenantWrites ?? []), `PATCH ${m[1]} ${key}`];
          return send(200, { data: resource(key) });
        }
      }
      if (req.method === "GET" && p === "/dev/api/admin/tenants") {
        return send(200, { data: ["dev", "gate-b", "gate-a"].map((slug) => ({ type: "tenants", id: `tenant-${slug}`, attributes: { slug } })) });
      }
      if (req.method === "POST" && p === "/gate-a/api/users") {
        const { attributes, relationships } = JSON.parse(body).data;
        const id = `user-${++next}`;
        const profileId = relationships?.profileId?.data?.id;
        state.users[id] = { email: attributes.email, profileId, firstName: attributes.firstName, lastName: attributes.lastName };
        return send(201, { data: { type: "users", id, attributes } });
      }
      return send(404, { errors: [{ code: "NOT_FOUND", detail: `${req.method} ${p}` }] });
    });
  });
  return {
    state,
    get origin() {
      return origin;
    },
    async start() {
      await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
      origin = `http://127.0.0.1:${server.address().port}`;
    },
    stop: () => new Promise((resolve) => server.close(resolve)),
  };
}

/** Runs fixtures.sh; resolves to {code, stdout, stderr}. */
async function fixtures(env) {
  try {
    const { stdout, stderr } = await run("bash", [path.join(GATE_DIR, "fixtures.sh")], { env: { PATH: process.env.PATH, HOME: process.env.HOME, ...env }, timeout: 60_000 });
    return { code: 0, stdout, stderr };
  } catch (error) {
    return { code: error.code, stdout: error.stdout ?? "", stderr: error.stderr ?? "" };
  }
}

/** The GATE_* values of a fixtures file, read as env.sh reads it (bash `source`). */
async function sourced(file) {
  const { stdout } = await run("bash", ["-c", 'source "$1"; for v in ${!GATE_@}; do printf "%s=%s\\0" "$v" "${!v}"; done', "_", file]);
  return Object.fromEntries(stdout.split("\0").filter(Boolean).map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
}

describe("fixtures.sh", { skip: skipReason }, () => {
  const fake = { stack: null, dir: "", log: "" };
  let result;
  let values;

  const baseEnv = () => ({
    KN_GATE_TOPOLOGY: "all-in-one",
    KN_GATE_ORIGIN: fake.stack.origin,
    KN_GATE_ISSUER_BASE: `${fake.stack.origin}/auth`,
    KN_GATE_COMPOSE: "docker compose -p kn-gate-test -f compose.yaml",
    KN_GATE_STACK_ORIGIN: path.join(STUBS, "stack-origin.sh"),
    KN_GATE_PG_PASSWORD: "pg-dev-value-not-secret-here",
    KN_GATE_PLATFORM_DIR: STUBS,
    KN_GATE_SETTLE_SECONDS: "3",
    STUB_ISSUER_BASE: `${fake.stack.origin}/auth`,
    STUB_LOG: fake.log,
  });

  before(async () => {
    fake.dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    fake.log = path.join(fake.dir, "stub.log");
    writeFileSync(fake.log, "");
    fake.stack = stack(fake.log);
    await fake.stack.start();
    result = await fixtures({ ...baseEnv(), KN_GATE_SECRETS: path.join(fake.dir, "gate.env") });
    if (result.code === 0) values = await sourced(path.join(fake.dir, "gate.env"));
  });

  after(async () => {
    await fake.stack.stop();
    rmSync(fake.dir, { recursive: true, force: true });
  });

  test("makes every fixture and prints only its steps", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.equal(result.stdout, "");
    for (const line of result.stderr.trim().split("\n")) assert.match(line, /^(fixtures|stack-origin): /);
    assert.match(result.stderr, /fixtures: done$/m);
  });

  test("writes private fixture and dynamic inventories with no pending capture or work files", () => {
    assert.equal(statSync(path.join(fake.dir, "gate.env")).mode & 0o777, 0o600);
    assert.equal(statSync(path.join(fake.dir, "gate.env.minted")).mode & 0o777, 0o600);
    assert.deepEqual(readdirSync(fake.dir, { withFileTypes: false }).sort(), ["gate.env", "gate.env.minted", "stub.log"]);
    const captured = readFileSync(path.join(fake.dir, "gate.env.minted"), "utf8").split("\n");
    for (const name of ["GATE_A_PASSWORD", "GATE_B_PASSWORD", "GATE_MEMBER_PASSWORD", "GATE_MINIMUM_PASSWORD", "GATE_SECOND_PASSWORD"])
      assert(captured.includes(values[name]), `${name} must enter private inventory before use`);
  });

  test("never prints a password or a token (R24)", () => {
    const secrets = Object.entries(values).filter(([name, value]) => /(PASSWORD|_TOKEN)$/.test(name) && value !== "").map(([, value]) => value);
    assert.equal(secrets.length, 9, `secrets found: ${secrets.length}`);
    for (const secret of secrets) {
      assert.ok(secret.length >= 15);
      assert.equal(result.stdout.includes(secret) || result.stderr.includes(secret), false);
    }
  });

  test("gives every account its own random password, the one it was claimed with", () => {
    const passwords = ["PLATFORM", "A", "B", "MEMBER", "MINIMUM", "SECOND", "FORCED"].map((who) => values[`GATE_${who}_PASSWORD`]);
    assert.equal(new Set(passwords).size, passwords.length);
    for (const password of passwords) assert.match(password, /^Pw-[0-9]{16,48}$/);
    // kn-identity's personal-data rule: no segment of 3 or more characters of an account's email
    // local part or name (split on . + _ - and spaces) is in its password.
    const segments = [
      ...Object.values(fake.stack.state.users).flatMap((u) => [u.email.split("@")[0], u.firstName ?? "", u.lastName ?? ""]),
      "gate-a", "gate-b", "Acceptance gate-a", "Acceptance gate-b", "admin",
    ]
      .flatMap((text) => text.split(/[.+_\-\s]/))
      .map((segment) => segment.toLowerCase())
      .filter((segment) => segment.length >= 3);
    assert.ok(segments.includes("gate") && segments.includes("fixture"), segments.join(","));
    for (const password of passwords) {
      for (const segment of segments) assert.equal(password.toLowerCase().includes(segment), false, `${segment} in a password`);
    }
    assert.equal(fake.stack.state.claimed[values.GATE_MEMBER_USERNAME], values.GATE_MEMBER_PASSWORD);
    assert.equal(fake.stack.state.claimed[values.GATE_MINIMUM_USERNAME], values.GATE_MINIMUM_PASSWORD);
    assert.equal(fake.stack.state.claimed[values.GATE_SECOND_USERNAME], values.GATE_SECOND_PASSWORD);
  });

  test("makes the tenant A users on their profiles, and names tenant A's admin", () => {
    const byEmail = Object.fromEntries(Object.values(fake.stack.state.users).map((u) => [u.email, u.profileId]));
    assert.deepEqual(byEmail, {
      "gate-member@example.test": "profile:Standard User",
      "gate-minimum@example.test": "profile:Minimum Access",
      "gate-second-admin@example.test": "profile:System Administrator",
    });
    assert.deepEqual(fake.stack.state.usernames, { "user-admin": values.GATE_A_LOGIN_NAME });
    assert.equal(fake.stack.state.unauthenticated, 0);
  });

  test("turns direct login on, allows one CORS origin and adds the gate clients", () => {
    const { settings } = fake.stack.state;
    assert.equal(settings["identity.direct-login.enabled"], true);
    assert.deepEqual(settings["edge.cors.allowed-origin-patterns"], [values.GATE_CORS_ORIGIN]);
    const clients = Object.fromEntries(settings["identity.clients"].map((c) => [c.clientId, c]));
    assert.deepEqual(Object.keys(clients).sort(), ["kelta-cli", "kelta-platform", "kn-gate-cli", "kn-gate-confidential", "kn-gate-expiring", "kn-gate-tokens"]);
    assert.equal(clients["kn-gate-tokens"].accessTokenTtlSeconds, 7200);
    assert.equal(clients["kn-gate-expiring"].accessTokenTtlSeconds, 60);
    assert.equal(clients["kn-gate-tokens"].redirectRule, "loopback-tenant-callback");
    assert.equal(clients["kn-gate-confidential"].type, "confidential");
    assert.equal(values.GATE_TOKEN_CLIENT, "kn-gate-tokens");
    assert.equal(values.GATE_CONFIDENTIAL_CLIENT, "kn-gate-confidential");
  });

  test("every copy of the CLI client sets refreshTokens, and one is the CLI client without refresh tokens (spec p5/19 C12)", () => {
    const clients = Object.fromEntries(fake.stack.state.settings["identity.clients"].map((c) => [c.clientId, c]));
    const seeded = SEEDED_CLIENTS.find((c) => c.clientId === "kelta-cli");
    for (const id of ["kn-gate-tokens", "kn-gate-expiring", "kn-gate-cli"]) {
      assert.equal(clients[id].refreshTokens, false, `${id} sets refreshTokens: false`);
      assert.equal(clients[id].redirectRule, seeded.redirectRule, id);
      assert.equal(clients[id].apiAccess, true, id);
    }
    // The client without refresh tokens is the seeded CLI client otherwise: its 900 s access token.
    assert.deepEqual(clients["kn-gate-cli"], { ...seeded, clientId: "kn-gate-cli", name: "Gate CLI without refresh tokens", refreshTokens: false });
    assert.deepEqual(clients["kelta-cli"], seeded);
    assert.equal(values.GATE_CLI_CLIENT, "kn-gate-cli");
  });

  test("revokes the platform admin's kelta-cli grant once it is done with its token (spec p5/19 C12)", () => {
    const { revocations, cliAfterRevocation } = fake.stack.state;
    assert.equal(revocations.length, 1, JSON.stringify(revocations.map((r) => r.slug)));
    const [revocation] = revocations;
    assert.equal(revocation.slug, values.GATE_PLATFORM_SLUG);
    assert.equal(revocation.type, "application/x-www-form-urlencoded");
    assert.deepEqual(Object.keys(revocation.form).sort(), ["client_id", "token", "token_type_hint"]);
    assert.match(revocation.form.token, /^rt-[0-9a-f]{24}$/);
    assert.equal(revocation.form.token_type_hint, "refresh_token");
    assert.equal(revocation.form.client_id, "kelta-cli");
    assert.equal(cliAfterRevocation, 0, "a kelta-cli token was used after its grant was revoked");
    assert.equal(result.stdout.includes(revocation.form.token) || result.stderr.includes(revocation.form.token), false);
  });

  test("keeps the expired tokens and when they are two minutes past expiry", () => {
    const exp = (jwt) => JSON.parse(Buffer.from(jwt.split(".")[1], "base64url")).exp;
    assert.equal(Number(values.GATE_EXPIRED_USABLE_AT), exp(values.GATE_EXPIRED_A_TOKEN) + 125);
    const claims = JSON.parse(Buffer.from(values.GATE_EXPIRED_A_TOKEN.split(".")[1], "base64url"));
    assert.equal(claims.client_id, "kn-gate-expiring");
    assert.equal(claims.sub, values.GATE_A_USERNAME);
  });

  test("records the stack, the tenants, the refresh client and the forced-change accounts", () => {
    assert.equal(values.GATE_TOPOLOGY, "all-in-one");
    assert.equal(values.GATE_COMPOSE, "docker compose -p kn-gate-test -f compose.yaml");
    assert.equal(values.GATE_PLATFORM_ISSUER, `${fake.stack.origin}/auth/dev`);
    assert.equal(values.GATE_PLATFORM_SLUG, "dev");
    assert.equal(values.GATE_A_ISSUER, `${fake.stack.origin}/auth/gate-a`);
    assert.equal(values.GATE_B_ISSUER, `${fake.stack.origin}/auth/gate-b`);
    assert.equal(values.GATE_REFRESH_REDIRECT_URI, "http://localhost:5173/gate-a/auth/callback");
    assert.equal(values.GATE_FORCED_ISSUER, `${fake.stack.origin}/auth/acc-forced`);
    assert.equal(values.GATE_PG_HOST, "postgres");
    assert.equal(values.GATE_NATS_URL, "nats://nats:4222");
  });

  test("Phase 1 writes no later phase's fixture", () => {
    for (const name of ["GATE_TENANT_GIT", "GATE_GIT_ISSUER", "GATE_GIT_USERNAME", "GATE_GIT_PASSWORD", "GATE_RETIRED_MODULE_VERSION_ID"])
      assert.equal(name in values, false, name);
    assert.doesNotMatch(result.stderr, /retired module version/);
    assert.equal("net.egress.allowed-hosts" in fake.stack.state.settings, false);
    assert.equal(readFileSync(fake.log, "utf8").includes("gate-git@"), false);
  });

  test("refuses a directory that is not a tmpfs", async (t) => {
    const disk = mkdtempSync(path.join(GATE_DIR, ".test-disk-"));
    try {
      const { stdout: type } = await run("stat", ["-f", "-c", "%T", disk]);
      if (type.trim() === "tmpfs") return t.skip("the checkout is on a tmpfs here");
      const refused = await fixtures({ ...baseEnv(), KN_GATE_SECRETS: path.join(disk, "gate.env") });
      assert.equal(refused.code, 1);
      assert.match(refused.stderr, /is not on a tmpfs: the secrets must never reach a disk/);
      assert.deepEqual(readdirSync(disk), []);
    } finally {
      rmSync(disk, { recursive: true, force: true });
    }
  });

  test("refuses to overwrite a fixtures file", async () => {
    const refused = await fixtures({ ...baseEnv(), KN_GATE_SECRETS: path.join(fake.dir, "gate.env") });
    assert.equal(refused.code, 1);
    assert.match(refused.stderr, /exists: each run writes a new one/);
  });

  test("refuses an unknown topology before it calls anything", async () => {
    const dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    try {
      const refused = await fixtures({ ...baseEnv(), KN_GATE_TOPOLOGY: "hybrid", KN_GATE_SECRETS: path.join(dir, "gate.env") });
      assert.equal(refused.code, 1);
      assert.match(refused.stderr, /set KN_GATE_TOPOLOGY to all-in-one or split/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("fixtures.sh with KN_PHASE=3", { skip: skipReason }, () => {
  const fake = { stack: null, dir: "", log: "" };
  let result;
  let values;
  let again;

  const phaseEnv = (secrets) => ({
    KN_PHASE: "3",
    KN_GATE_TOPOLOGY: "split",
    KN_GATE_ORIGIN: fake.stack.origin,
    KN_GATE_ISSUER_BASE: `${fake.stack.origin}/auth`,
    KN_GATE_COMPOSE: "docker compose -p kn-gate-p3-test -f compose.split.yaml",
    KN_GATE_STACK_ORIGIN: path.join(STUBS, "stack-origin.sh"),
    KN_GATE_PG_PASSWORD: "pg-dev-value-not-secret-here",
    KN_GATE_PLATFORM_DIR: STUBS,
    KN_GATE_SETTLE_SECONDS: "3",
    KN_GATE_SECRETS: secrets,
    STUB_ISSUER_BASE: `${fake.stack.origin}/auth`,
    STUB_LOG: fake.log,
  });

  before(async () => {
    fake.dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    fake.log = path.join(fake.dir, "stub.log");
    writeFileSync(fake.log, "");
    fake.stack = stack(fake.log);
    await fake.stack.start();
    // An operator's entry, which the stand-in's host joins (spec p3/05 C18).
    fake.stack.state.settings["net.egress.allowed-hosts"] = ["relay.example.test:2525"];
    result = await fixtures(phaseEnv(path.join(fake.dir, "gate.env")));
    if (result.code === 0) values = await sourced(path.join(fake.dir, "gate.env"));
    // A second run on the same stack finds the host listed.
    const second = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    again = await fixtures(phaseEnv(path.join(second, "gate.env")));
    rmSync(second, { recursive: true, force: true });
  });

  after(async () => {
    await fake.stack.stop();
    rmSync(fake.dir, { recursive: true, force: true });
  });

  test("makes every fixture and prints only its steps", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.equal(result.stdout, "");
    for (const line of result.stderr.trim().split("\n")) assert.match(line, /^(fixtures|stack-origin): /);
    assert.match(result.stderr, /fixtures: first access: tenant gate-git \(the git connector's\)$/m);
  });

  test("adds the GitHub stand-in to net.egress.allowed-hosts and keeps the entries it holds", () => {
    assert.deepEqual(fake.stack.state.settings["net.egress.allowed-hosts"], ["relay.example.test:2525", "github-stand-in:443"]);
    assert.equal(again.code, 0, again.stderr);
    assert.match(again.stderr, /^fixtures: net\.egress\.allowed-hosts already lists github-stand-in:443$/m);
    assert.equal(fake.stack.state.writes["net.egress.allowed-hosts"], 1, "a value that lists the host is not written again");
  });

  test("bootstraps the git tenant, whose admin env.sh signs in, and keeps Phase 2's fixtures", () => {
    assert.equal(values.GATE_TENANT_GIT, "gate-git");
    assert.equal(values.GATE_GIT_ISSUER, `${fake.stack.origin}/auth/gate-git`);
    assert.equal(values.GATE_GIT_USERNAME, "gate-git@example.test");
    assert.match(values.GATE_GIT_PASSWORD, /^Pw-[0-9]{16,48}$/);
    assert.ok(readFileSync(fake.log, "utf8").includes(`first-access\tgate-git@example.test\t${values.GATE_GIT_PASSWORD}\n`));
    assert.notEqual(values.GATE_GIT_PASSWORD, values.GATE_A_PASSWORD);
    assert.equal(values.GATE_C_ISSUER, `${fake.stack.origin}/auth/gate-c`);
    assert.equal(fake.stack.state.settings["notify.smtp.host"], "mailpit");
  });

  test("never prints the git admin's password, and inventories it before use (R24)", () => {
    assert.equal(result.stdout.includes(values.GATE_GIT_PASSWORD) || result.stderr.includes(values.GATE_GIT_PASSWORD), false);
    const captured = readFileSync(path.join(fake.dir, "gate.env.minted"), "utf8").split("\n");
    assert(captured.includes(values.GATE_GIT_PASSWORD));
  });
});

describe("fixtures.sh with KN_PHASE=4", { skip: skipReason }, () => {
  const fake = { stack: null, dir: "", log: "", bin: "", psql: "" };
  let result;
  let values;

  const phaseEnv = (secrets, extra = {}) => ({
    KN_PHASE: "4",
    KN_GATE_TOPOLOGY: "split",
    KN_GATE_ORIGIN: fake.stack.origin,
    KN_GATE_ISSUER_BASE: `${fake.stack.origin}/auth`,
    KN_GATE_COMPOSE: "docker compose -p kn-gate-p4-test -f compose.split.yaml",
    KN_GATE_STACK_ORIGIN: path.join(STUBS, "stack-origin.sh"),
    KN_GATE_PG_PASSWORD: "pg-dev-value-not-secret-here",
    KN_GATE_PLATFORM_DIR: STUBS,
    KN_GATE_SETTLE_SECONDS: "3",
    KN_GATE_SECRETS: secrets,
    KN_GATE_MODULE_READY: `${fake.stack.origin}/readyz/stub ${fake.stack.origin}/readyz/billing`,
    KN_GATE_MODULE_READY_SECONDS: "20",
    STUB_ISSUER_BASE: `${fake.stack.origin}/auth`,
    STUB_LOG: fake.log,
    PATH: `${fake.bin}:${process.env.PATH}`,
    ...extra,
  });
  const fresh = () => path.join(mkdtempSync(path.join(SHM, "kn-gate-fixtures-")), "gate.env");

  before(async () => {
    fake.dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    fake.log = path.join(fake.dir, "stub.log");
    fake.psql = path.join(fake.dir, "psql.log");
    writeFileSync(fake.log, "");
    writeFileSync(fake.psql, "");
    fake.bin = psqlStub(path.join(fake.dir, "bin"), fake.psql);
    fake.stack = stack(fake.log);
    await fake.stack.start();
    // The stub stays unready for two probes, kn-billing for one: the wait outlasts both.
    fake.stack.state.ready = { stub: 2, billing: 1 };
    result = await fixtures(phaseEnv(path.join(fake.dir, "gate.env")));
    if (result.code === 0) values = await sourced(path.join(fake.dir, "gate.env"));
  });

  after(async () => {
    await fake.stack.stop();
    rmSync(fake.dir, { recursive: true, force: true });
  });

  test("phase 4 waits for the module services (spec p4/15 C8) and reads no isolated origin (spec p4/16 C19)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.equal(fake.stack.state.readyCalls.stub, 3);
    assert.equal(fake.stack.state.readyCalls.billing, 2);
    const steps = result.stderr.trim().split("\n");
    const wait = steps.findIndex((line) => line.startsWith("fixtures: the module services' readiness: "));
    assert.ok(wait >= 0 && wait < steps.findIndex((line) => line === "fixtures: first access: the platform admin"), "the wait comes before any fixture");
    assert.doesNotMatch(result.stderr, /isolated|module-ui/);
    assert.ok(readFileSync(fake.log, "utf8").includes("stack-origin\tphase 4\n"), "stack-origin.sh runs with the phase");
    assert.ok(fake.stack.state.settings["net.egress.allowed-hosts"].includes("module-fixture:8443"));
  });

  test("phase 4 stores tenant A's retired module version as the superuser and writes its id (spec p4/16 C6)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.equal(values.GATE_RETIRED_MODULE_VERSION_ID, RETIRED_ID);
    assert.match(result.stderr, /^fixtures: tenant gate-a: the retired module version gate-retired-ui 1\.0\.0$/m);
    const log = readFileSync(fake.psql, "utf8");
    assert.equal(log.match(/^psql /gm).length, 1, "one psql session");
    assert.match(log, /^psql -X -q -A -t -v ON_ERROR_STOP=1 -v slug=gate-a -v module=gate-retired-ui -v version=1\.0\.0 -v url=https:\/\/module-fixture:8443\/gate\/gate-retired-ui\/kn-module\.json$/m);
    assert.match(log, /^env postgres 5432 kelta_next postgres$/m, "the stack's database as its superuser");
    // One transaction; the tenant store's tables, written only when the row is new.
    assert.match(log, /^BEGIN;$[\s\S]*^COMMIT;$/m);
    for (const table of ["tenant_module_blob", "tenant_module_version", "tenant_module_version_file"]) assert.match(log, new RegExp(`INSERT INTO public\\.${table} `));
    assert.match(log, /ON CONFLICT \(tenant_id, module_id, version\) DO NOTHING/);
    assert.match(log, /'ui', jsonb_build_object\('manifest'/);
    assert.match(log, /\(2, 'ui-manifest', 'ui\/ui-manifest\.json'/);
    assert.match(log, /AND manifest \? 'ui';$/m);
    assert.equal(result.stderr.includes("pg-dev-value-not-secret-here") || log.includes("pg-dev-value-not-secret-here"), false, "the password stays in the environment");
  });

  test("a stored row without a ui member fails fixtures and writes no file", async () => {
    const secrets = fresh();
    const bin = psqlStub(path.join(path.dirname(secrets), "bin"), path.join(path.dirname(secrets), "psql.log"), "");
    const failed = await fixtures(phaseEnv(secrets, { KN_GATE_MODULE_READY: "", PATH: `${bin}:${process.env.PATH}` }));
    assert.equal(failed.code, 1);
    assert.match(failed.stderr, /^fixtures: tenant gate-a holds gate-retired-ui 1\.0\.0 without a ui member: delete that row and run fixtures again$/m);
    assert.equal(readdirSync(path.dirname(secrets)).includes("gate.env"), false);
    rmSync(path.dirname(secrets), { recursive: true, force: true });
  });

  test("a module service that never answers fails fixtures and writes no file", async () => {
    const secrets = fresh();
    const failed = await fixtures(phaseEnv(secrets, { KN_GATE_MODULE_READY: `${fake.stack.origin}/readyz/missing`, KN_GATE_MODULE_READY_SECONDS: "1" }));
    assert.equal(failed.code, 1);
    assert.match(failed.stderr, /^fixtures: .*\/readyz\/missing is not ready \(last answer: 503\): is its module service up\?$/m);
    assert.doesNotMatch(failed.stderr, /first access/);
    assert.equal(readdirSync(path.dirname(secrets)).includes("gate.env"), false);
    rmSync(path.dirname(secrets), { recursive: true, force: true });
  });
});

describe("fixtures.sh with KN_PHASE=5", { skip: skipReason }, () => {
  const fake = { stack: null, dir: "", log: "", bin: "" };
  let result;
  let values;
  /** A compose command and a docker on PATH: `kn identity-client-secret` writes a secret per client. */
  const stubs = (dir) => {
    const bin = path.join(dir, "bin");
    execFileSync("mkdir", ["-p", bin]);
    const log = path.join(dir, "docker.log");
    writeFileSync(path.join(bin, "compose"), `#!/usr/bin/env bash\nprintf 'compose %s\\n' "$*" >> ${JSON.stringify(log)}\n`);
    writeFileSync(path.join(bin, "docker"), `#!/usr/bin/env bash
printf 'docker %s\\n' "$*" >> ${JSON.stringify(log)}
if [[ "$1" == cp ]]; then c="\${2%%:*}"; printf 'oidf-secret-%s-%s\\n' "\${c##*-}" 0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ > "$3"; fi
`);
    chmodSync(path.join(bin, "compose"), 0o755);
    chmodSync(path.join(bin, "docker"), 0o755);
    return psqlStub(bin, path.join(dir, "psql.log"));
  };

  const phaseEnv = (secrets, extra = {}) => ({
    KN_PHASE: "5",
    KN_GATE_TOPOLOGY: "split",
    KN_GATE_ORIGIN: fake.stack.origin,
    KN_GATE_ISSUER_BASE: `${fake.stack.origin}/auth`,
    KN_GATE_COMPOSE: `${path.join(fake.bin, "compose")} -p kn-gate-p5-test -f compose.split.yaml`,
    KN_GATE_STACK_ORIGIN: path.join(STUBS, "stack-origin.sh"),
    KN_GATE_PG_PASSWORD: "pg-dev-value-not-secret-here",
    KN_GATE_PLATFORM_DIR: STUBS,
    KN_GATE_SETTLE_SECONDS: "3",
    KN_GATE_SECRETS: secrets,
    KN_GATE_MODULE_READY: "",
    KN_GATE_STAND_IN_READY: `${fake.stack.origin}/readyz/keycloak ${fake.stack.origin}/readyz/lgtm`,
    KN_GATE_STAND_IN_READY_SECONDS: "20",
    STUB_ISSUER_BASE: `${fake.stack.origin}/auth`,
    STUB_LOG: fake.log,
    PATH: `${fake.bin}:${process.env.PATH}`,
    ...extra,
  });

  before(async () => {
    fake.dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    fake.bin = stubs(fake.dir);
    fake.log = path.join(fake.dir, "stub.log");
    writeFileSync(fake.log, "");
    fake.stack = stack(fake.log);
    await fake.stack.start();
    // Keycloak stays unready for two probes: the wait outlasts it.
    fake.stack.state.ready = { keycloak: 2, lgtm: 0 };
    result = await fixtures(phaseEnv(path.join(fake.dir, "gate.env")));
    if (result.code === 0) values = await sourced(path.join(fake.dir, "gate.env"));
  });

  after(async () => {
    await fake.stack.stop();
    rmSync(fake.dir, { recursive: true, force: true });
  });

  test("waits for the Phase 5 stand-ins before any fixture (spec p5/23 C7)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.equal(fake.stack.state.readyCalls.keycloak, 3);
    assert.equal(fake.stack.state.readyCalls.lgtm, 1);
    const steps = result.stderr.trim().split("\n");
    const wait = steps.findIndex((line) => line.startsWith("fixtures: the Phase 5 stand-ins' readiness: "));
    assert.ok(wait >= 0 && wait < steps.findIndex((line) => line === "fixtures: first access: the platform admin"), "the wait comes before any fixture");
  });

  test("a stand-in that never answers fails fixtures and writes no file", async () => {
    const secrets = path.join(mkdtempSync(path.join(SHM, "kn-gate-fixtures-")), "gate.env");
    const failed = await fixtures(phaseEnv(secrets, { KN_GATE_STAND_IN_READY: `${fake.stack.origin}/readyz/missing`, KN_GATE_STAND_IN_READY_SECONDS: "1" }));
    assert.equal(failed.code, 1);
    assert.match(failed.stderr, /^fixtures: .*\/readyz\/missing is not ready \(last answer: 503\)/m);
    assert.doesNotMatch(failed.stderr, /first access/);
    assert.equal(readdirSync(path.dirname(secrets)).includes("gate.env"), false);
    rmSync(path.dirname(secrets), { recursive: true, force: true });
  });

  test("installs kn-mcp in tenant A at its newest version", () => {
    assert.deepEqual(fake.stack.state.mcpPlans.map((plan) => [plan.attributes.operation, plan.relationships.moduleVersion.data.id]), [["install", "kn-mcp@0.10.0"]]);
    assert.equal(fake.stack.state.mcpApplies[0].attributes.planDigest, "plan-digest");
  });

  test("makes the delegate's profile with API_ACCESS and MANAGE_CONNECTED_APPS alone (spec p5/23 C3)", () => {
    const profile = "profile:Gate connected-app delegate";
    assert.deepEqual(fake.stack.state.profiles, ["Gate connected-app delegate"]);
    assert.deepEqual(fake.stack.state.grants, [`${profile}\tAPI_ACCESS`, `${profile}\tMANAGE_CONNECTED_APPS`]);
    const users = Object.fromEntries(Object.values(fake.stack.state.users).map((user) => [user.email, user.profileId]));
    assert.equal(users["gate-delegate@example.test"], profile);
    assert.equal(users["gate-session@example.test"], "profile:Standard User");
    assert.equal(users["gate-grant-holder@example.test"], "profile:Standard User");
  });

  test("writes the Phase 5 users and tenant A's id, each claimed with its own password", () => {
    for (const name of ["DELEGATE", "SESSION"]) {
      assert.equal(values[`GATE_${name}_USERNAME`].length > 0, true, name);
      assert.equal(fake.stack.state.claimed[`gate-${name.toLowerCase()}@example.test`], values[`GATE_${name}_PASSWORD`], name);
    }
    const holder = Object.entries(fake.stack.state.users).find(([, user]) => user.email === "gate-grant-holder@example.test")[0];
    assert.equal(values.GATE_GRANT_HOLDER_USER_ID, holder);
    assert.equal(values.GATE_A_TENANT_ID, "tenant-gate-a");
    assert.equal(values.GATE_DELEGATE_PASSWORD === values.GATE_SESSION_PASSWORD, false);
  });

  test("adds the OpenID conformance suite's two static clients and sets each one's secret in a one-off kn-bootstrap (spec p5/23 C8)", () => {
    const clients = fake.stack.state.settings["identity.clients"].filter((c) => c.clientId.startsWith("kn-gate-oidf-"));
    assert.deepEqual(clients.map((c) => c.clientId), ["kn-gate-oidf-1", "kn-gate-oidf-2"]);
    for (const client of clients) {
      assert.equal(client.type, "confidential");
      assert.equal(client.requirePkce, false);
      assert.deepEqual(client.redirectUris, ["https://suite.conformance.test:8443/test/a/kn-identity/callback"]);
      assert.deepEqual(client.postLogoutRedirectUris, ["https://suite.conformance.test:8443/test/a/kn-identity/post_logout_redirect"]);
    }
    const docker = readFileSync(path.join(fake.dir, "docker.log"), "utf8");
    for (const i of [1, 2]) {
      assert.match(docker, new RegExp(`^compose -p kn-gate-p5-test -f compose\\.split\\.yaml run --name kn-gate-oidf-secret-[0-9a-f]{12}-${i} --no-deps -T kn-bootstrap identity-client-secret kn-gate-oidf-${i} --out /tmp/kn-gate-oidf-secret$`, "m"));
      assert.match(docker, new RegExp(`^docker rm -f kn-gate-oidf-secret-[0-9a-f]{12}-${i}$`, "m"), "the container goes");
      assert.equal(values[`GATE_OIDF_CLIENT_${i}_ID`], `kn-gate-oidf-${i}`);
      assert.equal(values[`GATE_OIDF_CLIENT_${i}_SECRET`], `oidf-secret-${i}-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ`);
    }
    assert.ok(!result.stderr.includes("oidf-secret-"), "no secret is printed");
  });
});

describe("fixtures.sh with KN_PHASE=6", { skip: skipReason }, () => {
  const fake = { stack: null, dir: "", log: "", bin: "" };
  const SECRET = "files-store-secret-for-the-stub-0123456789";
  let result;
  let again;
  /** A compose command and a docker on PATH, as Phase 5's (`kn identity-client-secret`). */
  const stubs = (dir) => {
    const bin = path.join(dir, "bin");
    execFileSync("mkdir", ["-p", bin]);
    writeFileSync(path.join(bin, "compose"), "#!/usr/bin/env bash\n");
    writeFileSync(path.join(bin, "docker"), `#!/usr/bin/env bash
if [[ "$1" == cp ]]; then c="\${2%%:*}"; printf 'oidf-secret-%s-%s\\n' "\${c##*-}" 0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ > "$3"; fi
`);
    chmodSync(path.join(bin, "compose"), 0o755);
    chmodSync(path.join(bin, "docker"), 0o755);
    return psqlStub(bin, path.join(dir, "psql.log"));
  };

  const phaseEnv = (secrets, extra = {}) => ({
    KN_PHASE: "6",
    KN_GATE_TOPOLOGY: "split",
    KN_GATE_ORIGIN: fake.stack.origin,
    KN_GATE_ISSUER_BASE: `${fake.stack.origin}/auth`,
    KN_GATE_COMPOSE: `${path.join(fake.bin, "compose")} -p kn-gate-p6-test -f compose.split.yaml`,
    KN_GATE_STACK_ORIGIN: path.join(STUBS, "stack-origin.sh"),
    KN_GATE_PG_PASSWORD: "pg-dev-value-not-secret-here",
    KN_GATE_PLATFORM_DIR: STUBS,
    KN_GATE_SETTLE_SECONDS: "3",
    KN_GATE_SECRETS: secrets,
    KN_GATE_MODULE_READY: "",
    KN_GATE_STAND_IN_READY: `${fake.stack.origin}/readyz/keycloak`,
    KN_GATE_STAND_IN_READY_SECONDS: "20",
    KN_GATE_FILES_READY: `${fake.stack.origin}/readyz/minio`,
    KN_GATE_FILES_STORE_SECRET_KEY: SECRET,
    STUB_ISSUER_BASE: `${fake.stack.origin}/auth`,
    STUB_LOG: fake.log,
    PATH: `${fake.bin}:${process.env.PATH}`,
    ...extra,
  });

  before(async () => {
    fake.dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    fake.bin = stubs(fake.dir);
    fake.log = path.join(fake.dir, "stub.log");
    writeFileSync(fake.log, "");
    fake.stack = stack(fake.log);
    await fake.stack.start();
    // The store stays unready for one probe: the wait outlasts it.
    fake.stack.state.ready = { keycloak: 0, minio: 1 };
    fake.stack.state.sweep = { name: "kn-files-sweep", jobType: "kn-files.sweep", cron: "*/15 * * * *", active: true };
    result = await fixtures(phaseEnv(path.join(fake.dir, "gate.env")));
    fake.stack.state.firstOrder = fake.stack.state.order;
    fake.stack.state.order = [];
    // A second run on the same stack, whose store is https: the credential is written again, the
    // origin joins edge.connect-origins and the sweep, already every minute, is left alone.
    again = await fixtures(phaseEnv(path.join(fake.dir, "again.env"), { KN_GATE_FILES_STORE_PUBLIC_ENDPOINT: "https://store.example.test:9443/s3" }));
  });

  after(async () => {
    await fake.stack.stop();
    rmSync(fake.dir, { recursive: true, force: true });
  });

  test("lists the echo API's host in apis.call.private-hosts only (spec p6/10 C20)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.deepEqual(fake.stack.state.settings["apis.call.private-hosts"], ["api.stand-in.test:443"]);
    assert.equal(fake.stack.state.settings["net.egress.allowed-hosts"].includes("api.stand-in.test:443"), false);
    assert.equal(JSON.stringify(fake.stack.state.settings).includes("api-private.stand-in.test"), false);
    assert.equal(again.code, 0, again.stderr);
    assert.match(again.stderr, /^fixtures: apis\.call\.private-hosts already lists api.stand-in.test:443$/m);
    assert.equal(fake.stack.state.writes["apis.call.private-hosts"], 1, "a value that lists the host is not written again");
  });

  test("lists the client document host in identity.client-metadata-documents.private-hosts only (spec p8/07 C8)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.deepEqual(fake.stack.state.settings["identity.client-metadata-documents.private-hosts"], ["client-docs.test:443"]);
    assert.equal(fake.stack.state.settings["net.egress.allowed-hosts"].includes("client-docs.test:443"), false);
    assert.equal(again.code, 0, again.stderr);
    assert.equal(fake.stack.state.writes["identity.client-metadata-documents.private-hosts"], 1, "a value that lists the host is not written again");
  });

  test("waits for the store before any fixture (spec p6/04 C17)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.equal(fake.stack.state.readyCalls.minio >= 2, true);
    const steps = result.stderr.trim().split("\n");
    const wait = steps.findIndex((line) => line.startsWith("fixtures: the Phase 6 store's readiness: "));
    assert.ok(wait >= 0 && wait < steps.findIndex((line) => line === "fixtures: first access: the platform admin"), "the wait comes before any fixture");
  });

  test("stores the store's key as the platform credential kn-files-store and never prints its secret", () => {
    assert.equal(result.code, 0, result.stderr);
    const credentials = Object.values(fake.stack.state.credentials);
    assert.equal(credentials.length, 1);
    assert.equal(credentials[0].name, "kn-files-store");
    assert.equal(credentials[0].credentialType, "kn-files-s3-access-key");
    assert.deepEqual(credentials[0].properties, { accessKeyId: "kn-files-test" });
    assert.deepEqual(credentials[0].secret, { secretAccessKey: SECRET });
    for (const output of [result.stdout, result.stderr, again.stdout, again.stderr]) assert.ok(!output.includes(SECRET), "no secret is printed");
  });

  test("writes the store settings, the endpoint last", () => {
    const settings = fake.stack.state.settings;
    assert.equal(settings["files.store.bucket"], "kn-files");
    assert.equal(settings["files.store.region"], "us-east-1");
    assert.equal(settings["files.store.path-style"], true);
    assert.equal(settings["files.store.credential"], "kn-files-store");
    assert.equal(settings["files.store.endpoint"], "http://minio:9000");
    const order = fake.stack.state.firstOrder.filter((key) => key.startsWith("files."));
    assert.equal(order.at(-1), "files.store.endpoint");
    assert.ok(order.indexOf("files.store.credential") < order.indexOf("files.store.public-endpoint"));
  });

  test("an http store stays out of edge.connect-origins; an https one joins it", () => {
    assert.ok(!fake.stack.state.firstOrder.includes("edge.connect-origins"), "the http store is left out");
    assert.match(result.stderr, /^fixtures: edge\.connect-origins takes https origins only: the store's http:\/\/store\.localhost:9000 is left out$/m);
    assert.equal(again.code, 0, again.stderr);
    assert.deepEqual(fake.stack.state.settings["edge.connect-origins"], ["https://store.example.test:9443"]);
    assert.equal(fake.stack.state.settings["files.store.public-endpoint"], "https://store.example.test:9443/s3");
    assert.deepEqual(fake.stack.state.credentialWrites, ["POST credential-1", "PATCH credential-1"], "a second run writes the key again");
  });

  test("sets tenant A's kn-files-sweep every minute, once", () => {
    assert.equal(fake.stack.state.sweep.cron, "* * * * *");
    assert.equal(fake.stack.state.sweep.active, true);
    assert.equal(fake.stack.state.sweepWrites, 1);
    assert.match(again.stderr, /^fixtures: kn-files-sweep already runs every minute in tenant gate-a$/m);
  });

  test("a tenant without the sweep's row fails fixtures and writes no file", async () => {
    const saved = fake.stack.state.sweep;
    fake.stack.state.sweep = null;
    const secrets = path.join(mkdtempSync(path.join(SHM, "kn-gate-fixtures-")), "gate.env");
    const failed = await fixtures(phaseEnv(secrets));
    fake.stack.state.sweep = saved;
    assert.equal(failed.code, 1);
    assert.match(failed.stderr, /^fixtures: tenant gate-a has no scheduled job kn-files-sweep/m);
    assert.equal(readdirSync(path.dirname(secrets)).includes("gate.env"), false);
    rmSync(path.dirname(secrets), { recursive: true, force: true });
  });
});

describe("fixtures.sh with KN_PHASE=9", { skip: skipReason }, () => {
  const fake = { stack: null, dir: "", log: "", bin: "" };
  let result;
  let again;
  const stubs = (dir) => {
    const bin = path.join(dir, "bin");
    execFileSync("mkdir", ["-p", bin]);
    writeFileSync(path.join(bin, "compose"), "#!/usr/bin/env bash\n");
    writeFileSync(path.join(bin, "docker"), `#!/usr/bin/env bash
if [[ "$1" == cp ]]; then c="\${2%%:*}"; printf 'oidf-secret-%s-%s\\n' "\${c##*-}" 0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ > "$3"; fi
`);
    chmodSync(path.join(bin, "compose"), 0o755);
    chmodSync(path.join(bin, "docker"), 0o755);
    return psqlStub(bin, path.join(dir, "psql.log"));
  };
  const phaseEnv = (secrets, extra = {}) => ({
    KN_PHASE: "9",
    KN_GATE_TOPOLOGY: "split",
    KN_GATE_ORIGIN: fake.stack.origin,
    KN_GATE_ISSUER_BASE: `${fake.stack.origin}/auth`,
    KN_GATE_COMPOSE: `${path.join(fake.bin, "compose")} -p kn-gate-p9-test -f compose.split.yaml`,
    KN_GATE_STACK_ORIGIN: path.join(STUBS, "stack-origin.sh"),
    KN_GATE_PG_PASSWORD: "pg-dev-value-not-secret-here",
    KN_GATE_PLATFORM_DIR: STUBS,
    KN_GATE_SETTLE_SECONDS: "3",
    KN_GATE_SECRETS: secrets,
    KN_GATE_MODULE_READY: "",
    KN_GATE_STAND_IN_READY: `${fake.stack.origin}/readyz/keycloak`,
    KN_GATE_STAND_IN_READY_SECONDS: "20",
    KN_GATE_FILES_READY: `${fake.stack.origin}/readyz/minio`,
    // Any HTTP answer is ready: the stand-in's 503 counts, Pebble's comes after one failure.
    KN_GATE_DOMAINS_READY: `${fake.stack.origin}/readyz/pebble ${fake.stack.origin}/readyz/dns-stand-in`,
    KN_GATE_FILES_STORE_SECRET_KEY: "files-store-secret-for-the-stub-0123456789",
    STUB_ISSUER_BASE: `${fake.stack.origin}/auth`,
    STUB_LOG: fake.log,
    PATH: `${fake.bin}:${process.env.PATH}`,
    ...extra,
  });

  before(async () => {
    fake.dir = mkdtempSync(path.join(SHM, "kn-gate-fixtures-"));
    fake.bin = stubs(fake.dir);
    fake.log = path.join(fake.dir, "stub.log");
    writeFileSync(fake.log, "");
    fake.stack = stack(fake.log);
    await fake.stack.start();
    fake.stack.state.ready = { keycloak: 0, minio: 0, pebble: 0, "dns-stand-in": 0 };
    fake.stack.state.sweep = { name: "kn-files-sweep", jobType: "kn-files.sweep", cron: "*/15 * * * *", active: true };
    result = await fixtures(phaseEnv(path.join(fake.dir, "gate.env")));
    again = await fixtures(phaseEnv(path.join(fake.dir, "again.env")));
  });

  after(async () => {
    await fake.stack.stop();
    rmSync(fake.dir, { recursive: true, force: true });
  });

  test("phase 9 waits for Pebble and the DNS stand-in before any fixture (spec p9/14 C4)", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.ok(fake.stack.state.readyCalls.pebble >= 1 && fake.stack.state.readyCalls["dns-stand-in"] >= 1);
    const steps = result.stderr.trim().split("\n");
    const wait = steps.findIndex((line) => line.startsWith("fixtures: the Phase 9 stand-ins' readiness: "));
    assert.ok(wait >= 0 && wait < steps.findIndex((line) => line === "fixtures: first access: the platform admin"), "the wait comes before any fixture");
  });

  test("phase 9 points domains at Pebble and the stand-in", () => {
    assert.equal(result.code, 0, result.stderr);
    const settings = fake.stack.state.settings;
    assert.deepEqual(settings["domains.dns.resolvers"], ["10.254.54.53:8053"]);
    assert.equal(settings["domains.acme.directory-url"], "https://pebble:14000/dir");
    assert.equal(settings["domains.acme.terms-of-service-agreed"], true);
    assert.equal(settings["domains.takeover.confirm-seconds"], 5);
    assert.ok(settings["net.egress.allowed-hosts"].includes("pebble:14000"), "core reaches Pebble's private address");
    const compose = readFileSync(path.join(GATE_DIR, "..", "..", "compose", "overlays", "split.p9.gate.yaml"), "utf8");
    assert.match(compose, /ipv4_address: 10\.254\.54\.53$/m, "the resolver is the split stand-in's fixed address");
  });

  test("phase 9 lifts tenant A's domain quotas through the API", () => {
    assert.equal(result.code, 0, result.stderr);
    assert.deepEqual(fake.stack.state.tenantValues["tenant-gate-a"], {
      "quota.max-custom-domains": null,
      "quota.custom-domain-adds-per-day": null,
      "quota.max-email-domains": null,
      "quota.email-domain-adds-per-day": null,
      "quota.max-org-nodes": 1000,
      "quota.max-tree-depth": 8,
    });
    assert.deepEqual(Object.keys(fake.stack.state.tenantValues), ["tenant-gate-a"], "no other tenant's values");
    assert.equal(again.code, 0, again.stderr);
    assert.equal(fake.stack.state.tenantWrites.filter((w) => w.startsWith("PATCH")).length, 6, "a second run PATCHes the stored values");
    const psql = readFileSync(path.join(fake.dir, "psql.log"), "utf8");
    assert.ok(!/setting_value|quota\./.test(psql), "no setting is written in SQL");
  });

  test("an earlier phase writes no domain setting or tenant value", () => {
    const text = readFileSync(path.join(GATE_DIR, "fixtures.sh"), "utf8");
    const step = text.slice(text.indexOf("# --- 13."), text.indexOf("# --- the file"));
    assert.match(step, /^if \(\(KN_PHASE >= 9\)\); then$/m);
    assert.equal((text.match(/put_tenant_setting "/g) ?? []).length, 1, "tenant values are written in step 13 only");
  });
});
