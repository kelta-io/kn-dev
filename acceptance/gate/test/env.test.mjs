// env.sh: the fixtures file mapped to each gate suite's variables, with fresh tokens per suite
// (test/fixtures/stub-platform/identity-token.sh) and replica names from the stack
// (test/fixtures/stub-bin/docker). Every suite and probe script of p1.yaml has a mapping.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmodSync, existsSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { promisify } from "node:util";
import { GATE_DIR, loadList, REPO_ROOT } from "../lib/list.mjs";
import { FIXTURES, tempDir } from "./helpers.mjs";

const run = promisify(execFile);
const ENV_SH = path.join(GATE_DIR, "env.sh");
const ORIGIN = "http://app.localhost:8080";

const now = () => Math.floor(Date.now() / 1000);
const jwt = (claims) => ["e30", Buffer.from(JSON.stringify(claims)).toString("base64url"), "sig"].join(".");

function fixturesFile(dir, values) {
  const file = path.join(dir, "gate.env");
  writeFileSync(file, Object.entries(values).map(([name, value]) => `GATE_${name}='${value}'\n`).join(""));
  chmodSync(file, 0o600);
  return file;
}

const FIXTURE_VALUES = (overrides = {}) => ({
  MCP_SMOKE_USERNAME: "gate-mcp-smoke@example.test",
  MCP_SMOKE_PASSWORD: "mcp-smoke-password-value",
  TOPOLOGY: "split",
  ORIGIN,
  ISSUER_BASE: "http://auth.app.localhost:8080",
  COMPOSE: "docker compose -p kn-gate-test",
  NATS_URL: "nats://nats:4222",
  CORS_ORIGIN: "https://cors.example.test",
  PG_HOST: "postgres",
  PG_PORT: "5432",
  PG_DATABASE: "kelta_next",
  PG_USER: "postgres",
  PG_PASSWORD: "pg-password-value",
  TOKEN_CLIENT: "kn-gate-tokens",
  EXPIRING_CLIENT: "kn-gate-expiring",
  CLI_CLIENT: "kn-gate-cli",
  CONFIDENTIAL_CLIENT: "kn-gate-confidential",
  REFRESH_CLIENT: "kn-gate-refresh",
  REFRESH_REDIRECT_URI: "http://localhost:5173/gate-a/auth/callback",
  PLATFORM_SLUG: "dev",
  PLATFORM_ISSUER: "http://auth.app.localhost:8080/dev",
  PLATFORM_USERNAME: "admin@example.test",
  PLATFORM_PASSWORD: "Gate-platform-password-0000000000",
  TENANT_A: "gate-a",
  A_ISSUER: "http://auth.app.localhost:8080/gate-a",
  A_USERNAME: "gate-a@example.test",
  A_PASSWORD: "Gate-a-password-00000000000000000",
  A_LOGIN_NAME: "gate-a-admin",
  A_REDIRECT_URI: "http://127.0.0.1:53682/gate-a/auth/callback",
  TENANT_B: "gate-b",
  B_ISSUER: "http://auth.app.localhost:8080/gate-b",
  B_USERNAME: "gate-b@example.test",
  B_PASSWORD: "Gate-b-password-00000000000000000",
  MEMBER_USERNAME: "gate-member@example.test",
  MEMBER_PASSWORD: "Gate-member-password-000000000000",
  MEMBER_USER_ID: "01900000-0000-7000-8000-000000000101",
  PORTAL_USER_ID: "01900000-0000-7000-8000-000000000102",
  MEMBER_PROFILE_ID: "01900000-0000-7000-8000-000000000102",
  MINIMUM_USERNAME: "gate-minimum@example.test",
  MINIMUM_PASSWORD: "Gate-minimum-password-00000000000",
  SECOND_USERNAME: "gate-second-admin@example.test",
  SECOND_PASSWORD: "Gate-second-password-000000000000",
  FORCED_PASSWORD: "Gate-forced-password-000000000000",
  FORCED_ISSUER: "http://auth.app.localhost:8080/acc-forced",
  FORCED_USERNAME: "acc-forced@example.test",
  FORCED_REDIRECT_URI: "http://127.0.0.1:53682/acc-forced/auth/callback",
  FORCED_LOCKOUT_ISSUER: "http://auth.app.localhost:8080/acc-forced-lockout",
  FORCED_LOCKOUT_USERNAME: "acc-forced-lockout@example.test",
  FORCED_LOCKOUT_REDIRECT_URI: "http://127.0.0.1:53682/acc-forced-lockout/auth/callback",
  LIMITED_USERNAME: "gate-limited@example.test",
  LIMITED_PASSWORD: "Gate-limited-password-00000000000",
  TENANT_RELAY: "gate-relay",
  RELAY_TENANT_ISSUER: "http://auth.app.localhost:8080/gate-relay",
  RELAY_TENANT_USERNAME: "gate-relay@example.test",
  RELAY_TENANT_PASSWORD: "Gate-relay-password-0000000000000",
  DELEGATE_USERNAME: "gate-delegate@example.test",
  DELEGATE_PASSWORD: "Gate-delegate-password-0000000000",
  SESSION_USERNAME: "gate-session@example.test",
  SESSION_PASSWORD: "Gate-session-password-00000000000",
  GRANT_HOLDER_USERNAME: "gate-grant-holder@example.test",
  GRANT_HOLDER_USER_ID: "01900000-0000-7000-8000-000000000103",
  A_TENANT_ID: "01900000-0000-7000-8000-000000000001",
  RETIRED_MODULE_VERSION_ID: "01900000-0000-4000-8000-000000000201",
  EXPIRED_A_TOKEN: jwt({ sub: "gate-a@example.test", exp: now() - 600 }),
  EXPIRED_USABLE_AT: String(now() - 400),
  ...overrides,
});

/** Runs env.sh <args> -- env -0; resolves to {code, vars, stdout, stderr, ms}. */
async function envOf(file, args, extra = {}, command = ["env", "-0"]) {
  const started = Date.now();
  const env = {
    PATH: `${path.join(FIXTURES, "stub-bin")}:${process.env.PATH}`,
    HOME: process.env.HOME,
    KN_GATE_SECRETS: file,
    KN_GATE_PLATFORM_DIR: path.join(FIXTURES, "stub-platform"),
    ...extra,
  };
  try {
    const { stdout, stderr } = await run("bash", [ENV_SH, ...args, "--", ...command], { env, timeout: 30_000 });
    const vars = Object.fromEntries(stdout.split("\0").filter(Boolean).map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
    return { code: 0, vars, stdout, stderr, ms: Date.now() - started };
  } catch (error) {
    return { code: error.code, vars: {}, stdout: error.stdout ?? "", stderr: error.stderr ?? "", ms: Date.now() - started };
  }
}

const claims = (token) => JSON.parse(Buffer.from(token.split(".")[1], "base64url"));

describe("env.sh", () => {
  let dir;
  let split;
  let allInOne;
  let values;

  before(() => {
    dir = tempDir("kn-gate-env-");
    values = FIXTURE_VALUES();
    split = fixturesFile(dir, values);
    const aio = tempDir("kn-gate-env-");
    allInOne = fixturesFile(aio, FIXTURE_VALUES({ TOPOLOGY: "all-in-one", ORIGIN: "http://localhost:8080", ISSUER_BASE: "http://localhost:8080/auth" }));
  });

  after(() => {
    rmSync(dir, { recursive: true, force: true });
    rmSync(path.dirname(allInOne), { recursive: true, force: true });
  });

  test("every suite and probe script of every committed list has a mapping", async () => {
    const lists = readdirSync(GATE_DIR).filter((name) => /^p[1-9][0-9]*\.yaml$/.test(name));
    assert.ok(lists.includes("p3.yaml"), lists.join(", "));
    const suites = lists.flatMap((name) => loadList(path.join(GATE_DIR, name)).list.suites);
    for (const suite of suites) {
      for (const script of suite.probes ? Object.keys(suite.probes) : [null]) {
        const args = ["--known", suite.fixture ?? suite.id, ...(script ? [script] : [])];
        await assert.doesNotReject(run("bash", [ENV_SH, ...args]), `env.sh ${args.join(" ")}`);
      }
    }
  });

  test("kn-api: tenant A's base, an admin, a member, a user without API_ACCESS, the platform admin and tenant B", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-api"], { KN_SLICES: "01,02" });
    assert.equal(code, 0, stderr);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(vars.EDGE_URL, ORIGIN);
    assert.equal(vars.OIDC_ISSUER_BASE, "http://auth.app.localhost:8080");
    assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
    assert.equal(vars.TENANT_B_BASE_URL, `${ORIGIN}/gate-b`);
    assert.equal(vars.ALLOW_MUTATION, "1");
    assert.equal(claims(vars.API_TOKEN).sub, "gate-a@example.test");
    assert.equal(claims(vars.MEMBER_TOKEN).sub, "gate-member@example.test");
    assert.equal(claims(vars.NO_API_ACCESS_TOKEN).sub, "gate-minimum@example.test");
    assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
    assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
    assert.equal(claims(vars.API_TOKEN).client_id, "kn-gate-tokens");
    assert.equal("KN_SLICES" in vars, false, "KN_SLICES is unset (spec R8)");
    assert.equal("GATE_A_PASSWORD" in vars, false, "the fixtures file's own values stay unexported");
    const minted = readFileSync(`${split}.minted`, "utf-8").split("\n");
    for (const token of [vars.API_TOKEN, vars.MEMBER_TOKEN, vars.PLATFORM_TOKEN]) assert.ok(minted.includes(token), "scan-secrets.sh searches for every minted token");
    assert.equal(statSync(`${split}.minted`).mode & 0o777, 0o600);
  });

  test("P2 platform fixtures export the exact ordinary PKCE clients for case-boundary minting", async () => {
    // In the runner, HOSTNAME is the container's: Docker maps it to its stack address.
    const {code, vars} = await envOf(split, ["kn-platform"], {KN_PHASE: "2", HOSTNAME: "localhost"});
    assert.equal(code, 0);
    assert.equal(vars.RATE_LIMIT_TEST_PROXY_CIDRS, '["127.0.0.1/32"]');
    assert.equal(vars.RATE_LIMIT_EXEMPT_TEST_CIDR, "127.0.0.1/32");
    assert.equal(vars.OIDC_ISSUER, `${FIXTURE_VALUES().ISSUER_BASE}/gate-a`);
    assert.equal(vars.REALTIME_CLIENT_ID, "kn-gate-tokens");
    assert.equal(vars.REALTIME_EXPIRING_CLIENT_ID, "kn-gate-expiring");
    assert.equal(vars.REALTIME_ISSUER, `${FIXTURE_VALUES().ISSUER_BASE}/gate-a`);
    assert.equal(vars.REALTIME_PASSWORD, FIXTURE_VALUES().A_PASSWORD);
    assert.equal(vars.SEARCH_CHECK, "1");
    assert.equal(vars.KN_PROFILE_USER_VALUES, "1");
    assert.equal(vars.MEMBER_USER_ID, FIXTURE_VALUES().MEMBER_USER_ID);
    assert.equal(vars.MEMBER_PROFILE_ID, FIXTURE_VALUES().MEMBER_PROFILE_ID);
    assert.equal(vars.PORTAL_TOKEN, "stub-pat-1");
  });

  test("kn-platform's Phase 2 variables hold from Phase 2 on, not only at 2 (spec p3/16 C3)", async () => {
    const later = await envOf(split, ["kn-platform"], {KN_PHASE: "3", HOSTNAME: "localhost"});
    assert.equal(later.code, 0, later.stderr);
    assert.equal(later.vars.SEARCH_CHECK, "1");
    assert.equal(later.vars.REALTIME_CLIENT_ID, "kn-gate-tokens");
    const first = await envOf(split, ["kn-platform"], {KN_PHASE: "1", HOSTNAME: "localhost"});
    assert.equal(first.code, 0, first.stderr);
    assert.equal("SEARCH_CHECK" in first.vars, false);
  });

  test("metadata contract fixtures receive ordinary admin/member credentials without SQL controls", async () => {
    const {code, vars} = await envOf(split, ["kn-metadata-contract"]);
    assert.equal(code, 0);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.ok(vars.API_TOKEN);
    assert.ok(vars.MEMBER_TOKEN);
    assert.equal("PGPASSWORD" in vars, false);
    assert.equal("GATE_A_PASSWORD" in vars, false);
  });

  test("installed Node probe maps only ordinary tenant credentials", async () => {
    const {code, vars} = await envOf(split, ["kn-sdk-node", "sdk-node.sh"]);
    assert.equal(code, 0);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.ok(vars.API_TOKEN);
    assert.equal("PGPASSWORD" in vars, false);
    assert.equal("GATE_A_PASSWORD" in vars, false);
  });

  test("kn-authz maps normal credentials; runtime list discovery receives trusted SQL controls without starting the fixture", async () => {
    const ordinary = await envOf(split, ["kn-authz"]);
    assert.equal(ordinary.code, 0, ordinary.stderr);
    assert.equal(ordinary.vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(ordinary.vars.OIDC_ISSUER_BASE, "http://auth.app.localhost:8080");
    assert.equal(claims(ordinary.vars.API_TOKEN).sub, "gate-a@example.test");
    assert.equal("PGPASSWORD" in ordinary.vars, false);
    const runtime = await envOf(split, ["kn-authz-runtime"], {}, ["bash", "-c", "env -0", "--", "--list"]);
    assert.equal(runtime.code, 0, runtime.stderr);
    assert.equal(runtime.vars.AUTHZ_TOPOLOGY, "split");
    assert.equal(runtime.vars.AUTHZ_TENANT, "gate-a");
    assert.equal(runtime.vars.PGUSER, values.PG_USER);
    assert.equal(runtime.vars.PGPASSWORD, values.PG_PASSWORD);
    assert.equal(runtime.vars.NATS_URL, values.NATS_URL);
    assert.equal(runtime.vars.ALLOW_MUTATION, "1");
    assert.equal("GATE_A_PASSWORD" in runtime.vars, false);
  });

  test("kn-edge: tenant A's expired token, an ID token of the same sign-in and a revocable token of its own", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-edge"]);
    assert.equal(code, 0, stderr);
    assert.equal(vars.EXPIRED_TOKEN, values.EXPIRED_A_TOKEN);
    assert.equal(claims(vars.ID_TOKEN).kind, "id");
    assert.equal(claims(vars.ID_TOKEN).sub, "gate-a@example.test");
    assert.equal(claims(vars.REVOCABLE_TOKEN).sub, "gate-a@example.test");
    assert.equal(claims(vars.REVOCABLE_TOKEN).client_id, "kn-gate-tokens");
    assert.notEqual(vars.REVOCABLE_TOKEN, vars.API_TOKEN, "the revoked case ends its own sign-in's grant, not API_TOKEN's");
    assert.ok(readFileSync(`${split}.minted`, "utf-8").split("\n").includes(vars.REVOCABLE_TOKEN));
    assert.equal(vars.OIDC_ISSUER, "http://auth.app.localhost:8080/gate-a");
    assert.equal(vars.CORS_ORIGIN, "https://cors.example.test");
  });

  test("a suite that reads an expired token waits until it is two minutes past expiry", async () => {
    const waiting = fixturesFile(tempDir("kn-gate-env-"), FIXTURE_VALUES({ EXPIRED_USABLE_AT: String(now() + 2) }));
    try {
      const edge = await envOf(waiting, ["kn-edge"]);
      assert.equal(edge.code, 0, edge.stderr);
      assert.ok(edge.ms >= 1000, `waited ${edge.ms} ms`);
      assert.match(edge.stderr, /^env: waiting [12]s until the expired tokens are two minutes past expiry$/m);
      const api = await envOf(waiting, ["kn-api"]);
      assert.equal(api.stderr, "");
    } finally {
      rmSync(path.dirname(waiting), { recursive: true, force: true });
    }
  });

  test("kn-identity: tenant A's account, tenant B, the SPA, refresh and forced-change clients", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-identity"], { AUTH_BASE_URL: "http://kn-identity:8080" });
    assert.equal(code, 0, stderr);
    assert.equal(vars.OIDC_USERNAME, "gate-a@example.test");
    assert.equal(vars.OIDC_PASSWORD, "Gate-a-password-00000000000000000");
    assert.equal(vars.OIDC_LOGIN_NAME, "gate-a-admin");
    // Spec p5/19 C12: the CLI client's copy without refresh tokens, not the seeded kelta-cli.
    assert.equal(vars.OIDC_CLIENT_ID, "kn-gate-cli");
    assert.equal(vars.OIDC_SPA_REDIRECT_URI, `${ORIGIN}/gate-a/auth/callback`);
    assert.equal(vars.CORS_ALLOWED_ORIGIN, ORIGIN);
    assert.equal(vars.TENANT_B_REDIRECT_URI, "http://127.0.0.1:53682/gate-b/auth/callback");
    assert.equal(vars.OIDC_REFRESH_CLIENT_ID, "kn-gate-refresh");
    assert.equal(vars.FORCED_LOCKOUT_USERNAME, "acc-forced-lockout@example.test");
    assert.equal(vars.DIRECT_LOGIN, "1");
    assert.equal("AUTH_BASE_URL" in vars, false, "the Chromium cases skip when AUTH_BASE_URL is set");
  });

  test("kn-identity-direct-login-off: kn-identity's variables with DIRECT_LOGIN=0, direct login off around the command", async () => {
    const log = path.join(dir, "curl.log");
    const extra = { STUB_CURL_LOG: log, KN_GATE_POLL_SECONDS: "0" };
    const { code, vars, stderr } = await envOf(split, ["kn-identity-direct-login-off"], extra);
    assert.equal(code, 0, stderr);
    assert.equal(vars.DIRECT_LOGIN, "0");
    assert.equal(vars.OIDC_USERNAME, "gate-a@example.test");
    const calls = readFileSync(log, "utf8").trim().split("\n");
    const setting = "http://app.localhost:8080/dev/api/admin/setting-values/v1";
    const probe = "POST http://auth.app.localhost:8080/gate-a/auth/direct-login";
    assert.equal(calls[0], `PATCH ${setting} false`);
    assert.deepEqual(calls.slice(1, 11), Array(10).fill(probe), "ten 404s in a row before the command");
    assert.equal(calls[11], `PATCH ${setting} true`);
    assert.deepEqual(calls.slice(12), Array(10).fill(probe), "and ten non-404 answers after it");
    assert.equal(readFileSync(`${log}.state`, "utf8").trim(), "true");
    rmSync(log, { force: true });
    rmSync(`${log}.state`, { force: true });
  });

  test("kn-identity-direct-login-off: a failed command keeps its exit code and direct login is back on", async () => {
    const log = path.join(dir, "curl-failed.log");
    const env = {
      PATH: `${path.join(FIXTURES, "stub-bin")}:${process.env.PATH}`,
      HOME: process.env.HOME,
      KN_GATE_SECRETS: split,
      KN_GATE_PLATFORM_DIR: path.join(FIXTURES, "stub-platform"),
      STUB_CURL_LOG: log,
      KN_GATE_POLL_SECONDS: "0",
    };
    const failed = await run("bash", [ENV_SH, "kn-identity-direct-login-off", "--", "bash", "-c", "exit 3"], { env }).catch((e) => e);
    assert.equal(failed.code, 3);
    assert.equal(readFileSync(`${log}.state`, "utf8").trim(), "true");
    const kn = await envOf(split, ["kn-identity"], { STUB_CURL_LOG: log });
    assert.equal(kn.vars.DIRECT_LOGIN, "1");
    assert.equal(readFileSync(log, "utf8").split("\n").filter((l) => l.startsWith("PATCH")).length, 2, "kn-identity itself writes no setting");
    rmSync(log, { force: true });
    rmSync(`${log}.state`, { force: true });
  });

  test("kn-platform: a second admin and fault commands on replica 1 of the writer and on NATS", async () => {
    const splitRun = await envOf(split, ["kn-platform"]);
    assert.equal(splitRun.code, 0, splitRun.stderr);
    assert.equal(claims(splitRun.vars.SECOND_TOKEN).sub, "gate-second-admin@example.test");
    assert.equal(splitRun.vars.ADMIN_TOKEN, splitRun.vars.API_TOKEN);
    assert.equal(splitRun.vars.KILL_CMD, "docker kill kn-gate-test-kn-core-1");
    assert.equal(
      splitRun.vars.RECOVER_CMD,
      "docker start kn-gate-test-kn-core-1 && timeout 110 sh -c 'until [ \"$(docker inspect -f \"{{if .State.Health}}{{.State.Health.Status}}{{else}}healthy{{end}}\" kn-gate-test-kn-core-1)\" = healthy ]; do sleep 1; done'",
    );
    assert.equal(splitRun.vars.NATS_KILL_CMD, "docker stop kn-gate-test-nats-1");
    assert.equal(splitRun.vars.LARGE_EVENT, "1");
    const aioRun = await envOf(allInOne, ["kn-platform"]);
    assert.equal(aioRun.vars.KILL_CMD, "docker kill kn-gate-test-kn-1");
  });

  test("kn-automation receives its variables and no other suite's", async () => {
    const gitDir = tempDir("kn-gate-env-");
    const git = fixturesFile(gitDir, FIXTURE_VALUES({
      TENANT_GIT: "gate-git",
      GIT_ISSUER: "http://auth.app.localhost:8080/gate-git",
      GIT_USERNAME: "gate-git@example.test",
      GIT_PASSWORD: "Gate-git-password-000000000000000",
    }));
    const patLog = path.join(gitDir, "pat.log");
    try {
      const { code, vars, stderr } = await envOf(git, ["kn-automation"], { STUB_PAT_LOG: patLog, KN_SLICES: "p3/15" });
      assert.equal(code, 0, stderr);
      assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
      assert.equal(claims(vars.API_TOKEN).sub, "gate-a@example.test");
      assert.equal(claims(vars.MEMBER_TOKEN).sub, "gate-member@example.test");
      assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
      assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
      assert.equal(vars.TENANT_B_BASE_URL, `${ORIGIN}/gate-b`);
      assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
      assert.equal(vars.UI_BASE_URL, ORIGIN);
      assert.equal(vars.UI_TENANT_SLUG, "gate-a");
      assert.equal(vars.UI_USERNAME, "gate-a@example.test");
      assert.equal(vars.UI_PASSWORD, "Gate-a-password-00000000000000000");
      assert.equal(vars.UI_SECURE_ORIGINS, "1");
      assert.equal(vars.UI_MEMBER_USERNAME, "gate-member@example.test");
      assert.equal(vars.UI_MEMBER_PASSWORD, "Gate-member-password-000000000000");
      assert.equal(vars.SECOND_ADMIN_USERNAME, "gate-second-admin@example.test");
      // The git tenant (spec p3/15 §6 → Environment): a session of its admin, and that admin's PAT.
      assert.equal(vars.GIT_TENANT_BASE_URL, `${ORIGIN}/gate-git`);
      assert.equal(claims(vars.GIT_TENANT_TOKEN).sub, "gate-git@example.test");
      assert.equal(claims(vars.GIT_TENANT_TOKEN).iss, "http://auth.app.localhost:8080/gate-git");
      assert.equal(claims(vars.GIT_TENANT_TOKEN).client_id, "kn-gate-tokens");
      assert.equal(vars.GIT_TENANT_PAT, "stub-pat-1");
      assert.deepEqual(readFileSync(patLog, "utf8").trim().split("\n"), [`POST ${ORIGIN}/gate-git/api/me/tokens ${vars.GIT_TENANT_TOKEN}`], "the git admin mints its own PAT");
      assert.equal(vars.GITHUB_STAND_IN_URL, "http://localhost:8027");
      assert.equal(vars.GITHUB_STAND_IN_API, "https://github-stand-in");
      const minted = readFileSync(`${git}.minted`, "utf-8").split("\n");
      for (const token of [vars.GIT_TENANT_TOKEN, vars.GIT_TENANT_PAT]) assert.ok(minted.includes(token), "scan-secrets.sh searches for the git tenant's tokens");
      // probe_common, as the spec's Environment lists it; MAILPIT_URL is gate.sh's (below).
      assert.equal(vars.COMPOSE, values.COMPOSE);
      assert.equal(vars.ISSUER_BASE, "http://auth.app.localhost:8080");
      assert.equal("KN_SLICES" in vars, false);
      assert.equal("GATE_GIT_PASSWORD" in vars, false);
      // No other suite's: kn-platform's NATS, kn-identity's OIDC client, kn-config's tenant C, kn-ui-runtime's limited author.
      for (const name of ["NATS_URL", "OIDC_ISSUER", "OIDC_CLIENT_ID", "TENANT_C_BASE_URL", "LIMITED_AUTHOR_TOKEN", "KN_CONFIG_EXPORT_BIN", "EDGE_URL"]) {
        assert.equal(name in vars, false, name);
      }
      const mail = await envOf(git, ["kn-automation"], { MAILPIT_URL: "http://mailpit:8025" });
      assert.equal(mail.vars.MAILPIT_URL, "http://mailpit:8025", "gate.sh's Mailpit in the runner");
      const moved = await envOf(git, ["kn-automation"], { KN_DEV_GITHUB_PORT: "18027" });
      assert.equal(moved.vars.GITHUB_STAND_IN_URL, "http://localhost:18027", "a local stack's KN_DEV_GITHUB_PORT");
      const runner = await envOf(git, ["kn-automation"], { GITHUB_STAND_IN_URL: "http://github-stand-in:8080" });
      assert.equal(runner.vars.GITHUB_STAND_IN_URL, "http://github-stand-in:8080", "gate.sh's value in the runner");
      // Spec p6/10 C20: the echo API from phase 6 only, on the same admin API.
      for (const name of ["API_STAND_IN_URL", "API_STAND_IN_HOST", "API_STAND_IN_PRIVATE_HOST"]) {
        assert.equal(name in vars, false, `${name} before phase 6`);
      }
      const six = await envOf(git, ["kn-automation"], { KN_PHASE: "6", GITHUB_STAND_IN_URL: "http://github-stand-in:8080" });
      assert.equal(six.code, 0, six.stderr);
      assert.equal(six.vars.API_STAND_IN_URL, "http://github-stand-in:8080");
      assert.equal(six.vars.API_STAND_IN_HOST, "api.stand-in.test");
      assert.equal(six.vars.API_STAND_IN_PRIVATE_HOST, "api-private.stand-in.test");
    } finally {
      rmSync(gitDir, { recursive: true, force: true });
    }
  });

  test("kn-automation refuses fixtures without the git tenant", async () => {
    const { code, stderr } = await envOf(split, ["kn-automation"]);
    assert.equal(code, 1);
    assert.match(stderr, /^env: kn-automation needs the git tenant \(fixtures\.sh with KN_PHASE=3\)$/m);
  });

  test("kn-modules receives its variables and no other suite's (spec p4/15 C2)", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-modules"], { KN_SLICES: "p4/01" });
    assert.equal(code, 0, stderr);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(claims(vars.API_TOKEN).sub, "gate-a@example.test", "tenant A's admin, not the platform admin");
    assert.equal(claims(vars.MEMBER_TOKEN).sub, "gate-member@example.test");
    assert.equal(vars.TENANT_B_BASE_URL, `${ORIGIN}/gate-b`);
    assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
    assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
    assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
    assert.equal(vars.OIDC_ISSUER, "http://auth.app.localhost:8080/gate-a");
    assert.equal(vars.CORS_ORIGIN, "https://cors.example.test");
    assert.equal(vars.UI_BASE_URL, ORIGIN);
    assert.equal(vars.UI_TENANT_SLUG, "gate-a");
    assert.equal(vars.UI_USERNAME, "gate-a@example.test");
    assert.equal(vars.UI_PASSWORD, "Gate-a-password-00000000000000000");
    assert.equal(vars.UI_MEMBER_USERNAME, "gate-member@example.test");
    assert.equal(vars.UI_MEMBER_PASSWORD, "Gate-member-password-000000000000");
    assert.equal(vars.UI_PLATFORM_TENANT_SLUG, "dev");
    assert.equal(vars.UI_PLATFORM_USERNAME, "admin@example.test");
    assert.equal(vars.UI_SECURE_ORIGINS, "1");
    assert.equal(vars.MODULE_FIXTURE_ORIGIN, "https://module-fixture:8443");
    assert.equal(vars.CONFORMANCE_STUB_URL, "http://kn-module-stub:8080");
    assert.equal(vars.KN_BILLING_URL, "http://kn-billing:8080");
    assert.equal(vars.RETIRED_MODULE_VERSION_ID, "01900000-0000-4000-8000-000000000201", "the retired version (spec p4/16 C6)");
    assert.ok(vars.PORTAL_TOKEN, "the billing portal case's PORTAL user");
    assert.equal(vars.COMPOSE, values.COMPOSE);
    assert.equal("KN_SLICES" in vars, false);
    assert.equal("MODULE_ISSUER" in vars, false, "its default is the gate's");
    for (const name of ["NATS_URL", "OIDC_CLIENT_ID", "TENANT_C_BASE_URL", "LIMITED_AUTHOR_TOKEN", "GIT_TENANT_TOKEN", "EDGE_URL", "GATE_A_PASSWORD"]) {
      assert.equal(name in vars, false, name);
    }
  });

  test("kn-auth receives its variables and no other suite's (spec p5/23 C3)", async () => {
    const log = path.join(dir, "auth-curl.log");
    writeFileSync(log, "");
    const { code, vars, stderr } = await envOf(split, ["kn-auth"], {
      KN_SLICES: "p5/01", STUB_CURL_LOG: log, KEYCLOAK_URL: "https://keycloak:8443", AUTH_INSECURE_TLS: "1",
      AUTH_BASE_URL: "http://elsewhere.example.test", KN_GATE_TEST_CA_BUNDLE: "-----BEGIN CERTIFICATE-----\nstub\n-----END CERTIFICATE-----",
    });
    assert.equal(code, 0, stderr);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(vars.OIDC_ISSUER, "http://auth.app.localhost:8080/gate-a");
    assert.equal(claims(vars.API_TOKEN).sub, "gate-a@example.test");
    assert.equal(vars.OIDC_USERNAME, "gate-a@example.test");
    assert.equal(vars.OIDC_PASSWORD, "Gate-a-password-00000000000000000");
    // The shell's platform client, whose ID token carries the claims the suite reads (W1).
    assert.equal(vars.OIDC_CLIENT_ID, "kelta-platform");
    assert.equal(vars.OIDC_REDIRECT_URI, `${ORIGIN}/gate-a/auth/callback`);
    assert.equal(claims(vars.MEMBER_TOKEN).sub, "gate-member@example.test");
    assert.equal(vars.TENANT_B_ISSUER, "http://auth.app.localhost:8080/gate-b");
    assert.equal(vars.TENANT_B_API_BASE_URL, `${ORIGIN}/gate-b`);
    assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
    assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
    assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
    assert.equal(claims(vars.CUSTOMIZER_TOKEN).sub, "gate-limited@example.test", "the limited author: CUSTOMIZE_APPLICATION without MANAGE_USERS");
    assert.equal(claims(vars.DELEGATE_TOKEN).sub, "gate-delegate@example.test");
    assert.equal(claims(vars.SESSION_TOKEN).sub, "gate-session@example.test");
    assert.equal(vars.SESSION_CLIENT_ID, "kn-gate-tokens", "the client the session token was minted with");
    assert.equal(vars.GRANT_HOLDER_EMAIL, "gate-grant-holder@example.test");
    assert.equal(vars.ALLOW_MUTATION, "1");
    assert.equal(vars.MODULE_FIXTURE_ORIGIN, "https://module-fixture:8443");
    assert.equal(vars.KEYCLOAK_URL, "https://keycloak:8443");
    assert.equal(vars.KEYCLOAK_ISSUER_ORIGIN, "https://keycloak:8443");
    // compose/keycloak.yaml's admin literals.
    const keycloak = readFileSync(path.join(GATE_DIR, "..", "..", "compose", "keycloak.yaml"), "utf8");
    assert.match(keycloak, new RegExp(`KC_BOOTSTRAP_ADMIN_USERNAME: ${vars.KEYCLOAK_ADMIN}\\n`));
    assert.match(keycloak, new RegExp(`KC_BOOTSTRAP_ADMIN_PASSWORD: ${vars.KEYCLOAK_ADMIN_PASSWORD}\\n`));
    assert.equal(readFileSync(vars.NODE_EXTRA_CA_CERTS, "utf8").includes("stub"), true, "the bundle by content");
    assert.equal((statSync(vars.NODE_EXTRA_CA_CERTS).mode & 0o777).toString(8), "600");
    // The grant holder holds the grant only around the command (the session tokens' mint is last).
    const calls = readFileSync(log, "utf8").trim().split("\n");
    assert.equal(calls.length, 2, calls.join("\n"));
    assert.match(calls[0], /^POST http:\/\/app\.localhost:8080\/dev\/api\/admin\/platform-admins /);
    assert.deepEqual(JSON.parse(calls[0].slice(calls[0].indexOf("{"))).data.attributes,
      { granteeTenantId: "01900000-0000-7000-8000-000000000001", granteeUserId: "01900000-0000-7000-8000-000000000103" });
    assert.equal(calls[1], "DELETE http://app.localhost:8080/dev/api/admin/platform-admins/g1");
    for (const name of ["KN_SLICES", "AUTH_INSECURE_TLS", "AUTH_BASE_URL", "NATS_URL", "TENANT_B_BASE_URL", "RELAY_TENANT_TOKEN", "API_PAT", "LIMITED_AUTHOR_TOKEN", "GATE_A_PASSWORD"]) {
      assert.equal(name in vars, false, name);
    }
  });

  test("kn-auth: a failed command keeps its exit code and the grant is revoked", async () => {
    const log = path.join(dir, "auth-fail-curl.log");
    writeFileSync(log, "");
    const { code } = await envOf(split, ["kn-auth"], { STUB_CURL_LOG: log }, ["false"]);
    assert.equal(code, 1);
    assert.match(readFileSync(log, "utf8"), /^DELETE .*\/platform-admins\/g1$/m);
  });

  test("kn-auth refuses fixtures without the Phase 5 users", async () => {
    const bare = fixturesFile(tempDir("kn-gate-env-"), FIXTURE_VALUES({ DELEGATE_USERNAME: "" }));
    const { code, stderr } = await envOf(bare, ["kn-auth"]);
    assert.equal(code, 1);
    assert.match(stderr, /kn-auth needs the Phase 5 users/);
    rmSync(path.dirname(bare), { recursive: true, force: true });
  });

  test("kn-platform-modules receives every optional variable of its cases (spec p5/23 C3)", async () => {
    const pinned = JSON.stringify({ "linux-x64": { sha256: "0".repeat(64), size: 1 } });
    const { code, vars, stderr } = await envOf(split, ["kn-platform-modules"], {
      KN_GATE_RELAY_AUTH: "relay-user:relay-pass\n", KN_GATE_CLI_PINNED_FILES: pinned,
      RELAY_MAILPIT_URL: "http://mailpit-relay:8025", KN_GATE_TEST_CA_BUNDLE: "stub-bundle",
    });
    assert.equal(code, 0, stderr);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(claims(vars.API_TOKEN).sub, "gate-a@example.test");
    assert.equal(vars.API_PAT, "stub-pat-1");
    assert.equal(claims(vars.MEMBER_TOKEN).sub, "gate-member@example.test");
    assert.equal(vars.TENANT_B_BASE_URL, `${ORIGIN}/gate-b`);
    assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
    assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
    assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
    assert.equal(vars.OIDC_ISSUER_BASE, "http://auth.app.localhost:8080");
    assert.equal(vars.KN_CLI_PINNED_FILES, pinned);
    assert.equal(vars.RELAY_TENANT_BASE_URL, `${ORIGIN}/gate-relay`);
    assert.equal(claims(vars.RELAY_TENANT_TOKEN).sub, "gate-relay@example.test");
    assert.equal(vars.RELAY_USERNAME, "relay-user");
    assert.equal(vars.RELAY_PASSWORD, "relay-pass");
    assert.equal(vars.RELAY_MAILPIT_URL, "http://mailpit-relay:8025");
    assert.equal(vars.SNS_FIXTURE_HOST, "sns-fixture");
    assert.equal(vars.SNS_FIXTURE_BIND, "0.0.0.0");
    assert.equal(readFileSync(vars.NODE_EXTRA_CA_CERTS, "utf8"), "stub-bundle\n");
    assert.equal(vars.UI_BASE_URL, ORIGIN);
    assert.equal(vars.UI_USERNAME, "gate-a@example.test");
    for (const name of ["KN_SLICES", "CUSTOMIZER_TOKEN", "DELEGATE_TOKEN", "SESSION_TOKEN", "KEYCLOAK_ADMIN", "GATE_A_PASSWORD"]) {
      assert.equal(name in vars, false, name);
    }
    const allInOneRun = await envOf(allInOne, ["kn-platform-modules"], { KN_GATE_RELAY_AUTH: "u:p" });
    assert.equal(allInOneRun.code, 0, allInOneRun.stderr);
    assert.equal(allInOneRun.vars.OIDC_ISSUER_BASE, "http://localhost:8080/auth");
  });

  test("no kn-auth or kn-platform-modules case reads an optional variable the gate leaves unset (R3)", async () => {
    // Every optional() name in each suite's support/ and tests/ against the mapping. AUTH_INSECURE_TLS
    // is the local self-signed escape (the gate trusts the bundle instead), and the tuning knobs keep
    // their defaults.
    const tuning = new Set(["AUTH_INSECURE_TLS", "SETTLE_MS", "MAIL_TIMEOUT_MS", "REVOCATION_BOUND_MS", "RELAY_HOST", "RELAY_PORT", "RELAY_BLOCKED_HOST", "SNS_FIXTURE_PORT", "SNS_FIXTURE_CERTS", "AUTH_BASE_URL"]);
    // From gate.sh, not env.sh.
    const fromGate = new Set(["MAILPIT_URL", "KN_PHASE"]);
    const runs = {
      "kn-auth": await envOf(split, ["kn-auth"], { STUB_CURL_LOG: path.join(dir, "r3-curl.log"), KN_GATE_TEST_CA_BUNDLE: "x" }),
      "kn-platform-modules": await envOf(split, ["kn-platform-modules"], { KN_GATE_RELAY_AUTH: "u:p", KN_GATE_CLI_PINNED_FILES: "{}", KN_GATE_TEST_CA_BUNDLE: "x" }),
    };
    for (const [suite, dirName] of [["kn-auth", "auth"], ["kn-platform-modules", "platform-modules"]]) {
      assert.equal(runs[suite].code, 0, runs[suite].stderr);
      const root = path.join(GATE_DIR, "..", dirName);
      const names = new Set();
      const walk = (folder) => {
        for (const entry of readdirSync(folder, { withFileTypes: true })) {
          const full = path.join(folder, entry.name);
          if (entry.isDirectory()) walk(full);
          else if (/\.ts$/.test(entry.name)) {
            for (const m of readFileSync(full, "utf8").matchAll(/(?:optional|authOptional|required)\(['"]([A-Z][A-Z0-9_]*)['"]/g)) names.add(m[1]);
          }
        }
      };
      walk(path.join(root, "support"));
      walk(path.join(root, "tests"));
      for (const name of names) {
        if (tuning.has(name) || fromGate.has(name)) continue;
        assert.ok(name in runs[suite].vars, `${suite}: ${name} is read and not set`);
      }
    }
  });

  test("kn-tenant-modules receives every variable of its README and no other suite's (spec p6/11 C10)", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-tenant-modules"], { KN_GATE_TEST_CA_BUNDLE: "stub-bundle", AUTH_BASE_URL: "http://elsewhere" });
    assert.equal(code, 0, stderr);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(claims(vars.API_TOKEN).sub, "gate-a@example.test", "tenant A's admin, not the platform admin");
    assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
    assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
    assert.equal(vars.TENANT_B_BASE_URL, `${ORIGIN}/gate-b`);
    assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
    assert.equal(vars.OIDC_ISSUER, "http://auth.app.localhost:8080/gate-a");
    assert.equal(vars.TENANT_B_ISSUER, "http://auth.app.localhost:8080/gate-b");
    assert.equal("AUTH_BASE_URL" in vars, false, "the runner reaches each issuer at its own origin");
    assert.equal(vars.MODULE_FIXTURE_ORIGIN, "https://module-fixture:8443");
    assert.equal(vars.KN_ALERTING_URL, "http://kn-alerting:8080");
    assert.equal(vars.KN_ALERTING_PREVIOUS_URL, "http://kn-alerting-previous:8080");
    assert.equal(vars.KN_ALERTING_P6_13, "1", "the Phase 6 gate selects P6.13 on the audited module release");
    assert.equal(vars.KN_ALERTING_MEMBER_ROUTES, "1", "p6/13 §7's cases run on the pinned kn-alerting 0.4.0");
    assert.equal(vars.KN_ALERTING_UPGRADE, "1", "the pinned previous version, 0.3.1, installs, so the upgrade case runs");
    assert.equal(vars.KN_SUPPORT_URL, "http://kn-support:8080");
    assert.equal(vars.KN_CAMPAIGNS_URL, "http://kn-campaigns:8080");
    assert.equal(vars.KN_BILLING_URL, "http://kn-billing:8080");
    assert.equal(vars.MINIO_URL, "http://minio:9000");
    assert.equal(vars.SNS_FIXTURE_HOST, "sns-fixture");
    assert.equal(vars.SNS_FIXTURE_BIND, "0.0.0.0");
    assert.equal(readFileSync(vars.NODE_EXTRA_CA_CERTS, "utf8"), "stub-bundle\n");
    assert.equal(vars.UI_BASE_URL, ORIGIN);
    assert.equal(vars.UI_TENANT_SLUG, "gate-a");
    assert.equal(vars.UI_SECURE_ORIGINS, "1");
    assert.equal(vars.UI_USERNAME, "gate-a@example.test");
    assert.equal(vars.UI_PORTAL_USER_ID, FIXTURE_VALUES().PORTAL_USER_ID, "the PORTAL user, signed in by magic link (spec p5/10)");
    for (const name of ["KN_SLICES", "CUSTOMIZER_TOKEN", "API_PAT", "GIT_TENANT_TOKEN", "KEYCLOAK_ADMIN", "GATE_A_PASSWORD", "RELAY_USERNAME", "UI_MEMBER_USERNAME", "UI_MEMBER_PASSWORD"]) {
      assert.equal(name in vars, false, name);
    }
  });

  test("MinIO's root login is registered before use (spec p6/11 R8)", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-tenant-modules"], { KN_GATE_TEST_CA_BUNDLE: "x" });
    assert.equal(code, 0, stderr);
    const minio = readFileSync(path.join(REPO_ROOT, "compose", "minio.yaml"), "utf8");
    assert.match(minio, new RegExp(`MINIO_ROOT_USER: ${vars.MINIO_ROOT_USER}$`, "m"));
    assert.match(minio, new RegExp(`MINIO_ROOT_PASSWORD: ${vars.MINIO_ROOT_PASSWORD}$`, "m"));
    const minted = readFileSync(`${split}.minted`, "utf8").split("\n");
    assert.ok(minted.includes(vars.MINIO_ROOT_PASSWORD), "the root password is in the secret inventory");
  });

  test("no kn-tenant-modules case reads an optional variable the gate leaves unset (R3)", async () => {
    const tuning = new Set(["MAIL_TIMEOUT_MS", "SNS_FIXTURE_PORT", "SNS_FIXTURE_CERTS", "AUTH_BASE_URL"]);
    const fromGate = new Set(["MAILPIT_URL", "KN_PHASE", "PUSH_STAND_IN_URL"]);
    const { code, vars, stderr } = await envOf(split, ["kn-tenant-modules"], { KN_GATE_TEST_CA_BUNDLE: "x" });
    assert.equal(code, 0, stderr);
    const names = new Set();
    const walk = (folder) => {
      for (const entry of readdirSync(folder, { withFileTypes: true })) {
        const full = path.join(folder, entry.name);
        if (entry.isDirectory()) { if (entry.name !== "node_modules") walk(full); }
        else if (/\.ts$/.test(entry.name)) {
          const text = readFileSync(full, "utf8");
          for (const m of text.matchAll(/(?:optional|optionalEnv|required)\(['"]([A-Z][A-Z0-9_]*)['"]/g)) names.add(m[1]);
          for (const m of text.matchAll(/process\.env\.([A-Z][A-Z0-9_]*)/g)) if (m[1] !== "CI") names.add(m[1]);
        }
      }
    };
    walk(path.join(GATE_DIR, "..", "tenant-modules"));
    assert.ok(names.has("KN_ALERTING_URL") && names.has("MINIO_URL"), [...names].join(", "));
    for (const name of names) {
      if (tuning.has(name) || fromGate.has(name)) continue;
      assert.ok(name in vars, `kn-tenant-modules: ${name} is read and not set`);
    }
  });

  // Spec p9/14 C3, R3, R7: every variable of acceptance/org-tree's README, so no case skips.
  const ORG_TREE_TUNING = new Set([
    "CERT_BOUND_MS", "CHECK_SPACING_MS", "OFFBOARDING_WAIT_MS", "QUIET_MS", "REVOCATION_BOUND_MS", "RUN_WAIT_MS",
    "SETTLE_MS", "USAGE_WAIT_MS", "AUTH_BASE_URL", "AUTH_INSECURE_TLS", "KN_BILLING_INSTALLED",
  ]);
  const ORG_TREE_FROM_GATE = new Set(["KN_PHASE", "KN_SLICES", "KN_GATE_PLATFORM_DIR"]);
  /** Every variable acceptance/org-tree's cases and helpers read. */
  const orgTreeReads = () => {
    const names = new Set();
    const walk = (folder) => {
      for (const entry of readdirSync(folder, { withFileTypes: true })) {
        const full = path.join(folder, entry.name);
        if (entry.isDirectory()) { if (entry.name !== "node_modules") walk(full); }
        else if (/\.ts$/.test(entry.name)) {
          const text = readFileSync(full, "utf8");
          for (const m of text.matchAll(/(?:optional|optionalEnv|required)\(['"]([A-Z][A-Z0-9_]*)['"]/g)) names.add(m[1]);
          for (const m of text.matchAll(/process\.env\.([A-Z][A-Z0-9_]*)/g)) if (m[1] !== "CI") names.add(m[1]);
          for (const m of text.matchAll(/process\.env\[['"]([A-Z][A-Z0-9_]*)['"]\]/g)) names.add(m[1]);
        }
      }
    };
    walk(path.join(GATE_DIR, "..", "org-tree"));
    return names;
  };
  const orgTreeEnv = (file, extra = {}) => envOf(file, ["kn-org-tree"], { KN_GATE_TEST_CA_BUNDLE: "stub-bundle", KN_GATE_PEBBLE_CA: "stub-pebble-ca", ...extra });

  test("kn-org-tree receives every variable of the suite's README and no other suite's (spec p9/14 C3)", async () => {
    const { code, vars, stderr } = await orgTreeEnv(split, { AUTH_BASE_URL: "http://elsewhere" });
    assert.equal(code, 0, stderr);
    assert.equal(vars.API_BASE_URL, `${ORIGIN}/gate-a`);
    assert.equal(claims(vars.ADMIN_TOKEN).sub, "gate-a@example.test", "tenant A's admin");
    assert.equal(claims(vars.MEMBER_TOKEN).sub, "gate-member@example.test");
    assert.equal(vars.TENANT_B_BASE_URL, `${ORIGIN}/gate-b`);
    assert.equal(claims(vars.TENANT_B_TOKEN).sub, "gate-b@example.test");
    assert.equal(vars.PLATFORM_BASE_URL, `${ORIGIN}/dev`);
    assert.equal(claims(vars.PLATFORM_TOKEN).sub, "admin@example.test");
    assert.equal(vars.ALLOW_MUTATION, "1");
    assert.equal(vars.OIDC_ISSUER, "http://auth.app.localhost:8080/gate-a");
    assert.equal(vars.OIDC_SWITCH_CLIENT_ID, "kelta-cli");
    assert.equal(vars.OIDC_SWITCH_REDIRECT_URI, FIXTURE_VALUES().A_REDIRECT_URI);
    assert.equal(vars.OIDC_REFRESH_CLIENT_ID, "kn-gate-refresh");
    assert.equal(vars.OIDC_REFRESH_REDIRECT_URI, FIXTURE_VALUES().REFRESH_REDIRECT_URI);
    assert.equal(vars.OIDC_SPA_CLIENT_ID, "kelta-platform");
    assert.equal(vars.KEYCLOAK_ISSUER_ORIGIN, "https://keycloak:8443");
    const keycloak = readFileSync(path.join(REPO_ROOT, "compose", "keycloak.yaml"), "utf8");
    assert.match(keycloak, new RegExp(`KC_BOOTSTRAP_ADMIN_USERNAME: ${vars.KEYCLOAK_ADMIN}$`, "m"));
    assert.match(keycloak, new RegExp(`KC_BOOTSTRAP_ADMIN_PASSWORD: ${vars.KEYCLOAK_ADMIN_PASSWORD}$`, "m"));
    assert.equal(vars.DNS_STAND_IN_URL, "http://dns-stand-in:8055");
    assert.equal(vars.EDGE_URL, ORIGIN);
    assert.equal(vars.EDGE_TLS_URL, "https://kn-edge:8443", "the split stack's edge");
    assert.match(readFileSync(vars.CUSTOM_HOST_CA_FILE, "utf8"), /BEGIN CERTIFICATE/);
    assert.equal(vars.MODULE_FIXTURE_ORIGIN, "https://module-fixture:8443");
    assert.equal(vars.KN_BILLING_URL, "http://kn-billing:8080");
    assert.equal(readFileSync(vars.NODE_EXTRA_CA_CERTS, "utf8"), "stub-bundle\n");
    assert.equal("AUTH_BASE_URL" in vars, false, "the runner reaches each issuer at its own origin");
    // The README's variables: every backticked name it gives that a case or helper reads (the
    // README also names the stack's own variables, KN_EDGE_TLS_PORT and the like, which no case
    // reads) is set, but the tuning knobs.
    const readme = readFileSync(path.join(REPO_ROOT, "acceptance", "org-tree", "README.md"), "utf8");
    const named = new Set([...readme.matchAll(/`([A-Z][A-Z0-9_]{2,})`/g)].map((m) => m[1]));
    for (const name of ["ADMIN_TOKEN", "MEMBER_TOKEN", "DNS_STAND_IN_URL", "EDGE_TLS_URL", "KN_BILLING_URL"]) assert.ok(named.has(name), `the README names ${name}`);
    const read = orgTreeReads();
    for (const name of named) {
      if (ORG_TREE_TUNING.has(name) || ORG_TREE_FROM_GATE.has(name) || !read.has(name)) continue;
      assert.ok(name in vars, `kn-org-tree: the README names ${name} and the gate does not set it`);
    }
    for (const name of ["KN_SLICES", "CUSTOMIZER_TOKEN", "API_PAT", "GIT_TENANT_TOKEN", "GATE_A_PASSWORD", "RELAY_USERNAME", "UI_USERNAME", "KN_ALERTING_URL", "MINIO_ROOT_PASSWORD"]) {
      assert.equal(name in vars, false, name);
    }
  });

  test("kn-org-tree's OIDC_CLIENT_ID is the gate token client (spec p9/14 R7)", async () => {
    const { code, vars, stderr } = await orgTreeEnv(allInOne);
    assert.equal(code, 0, stderr);
    assert.equal(vars.OIDC_CLIENT_ID, FIXTURE_VALUES().TOKEN_CLIENT, "the cases sign in with the 7200 s token client, as ADMIN_TOKEN was minted");
    assert.equal(vars.OIDC_REDIRECT_URI, FIXTURE_VALUES().A_REDIRECT_URI);
    assert.equal(vars.EDGE_TLS_URL, "https://kn:8443", "the all-in-one stack's edge");
  });

  test("kn-org-tree sets KN_BILLING_URL (spec p9/14 C17)", async () => {
    const { code, vars, stderr } = await orgTreeEnv(split);
    assert.equal(code, 0, stderr);
    assert.equal(vars.KN_BILLING_URL, "http://kn-billing:8080", "node-billing.spec.ts opens on it, through the module fixture's proxy");
    assert.equal("KN_BILLING_INSTALLED" in vars, false, "the gate's stack is opened by KN_BILLING_URL alone");
  });

  test("no kn-org-tree case reads an unset optional variable (spec p9/14 R3)", async () => {
    const { code, vars, stderr } = await orgTreeEnv(split);
    assert.equal(code, 0, stderr);
    const names = orgTreeReads();
    assert.ok(names.has("DNS_STAND_IN_URL") && names.has("ADMIN_TOKEN"), [...names].join(", "));
    for (const name of names) {
      if (ORG_TREE_TUNING.has(name) || ORG_TREE_FROM_GATE.has(name)) continue;
      assert.ok(name in vars, `kn-org-tree: ${name} is read and not set`);
    }
  });

  test("kn-conformance: the gate's compose command and the secret inventory, no fixture user (spec p4/15 C7)", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-conformance", "conformance.sh"]);
    assert.equal(code, 0, stderr);
    assert.equal(vars.COMPOSE, values.COMPOSE);
    assert.equal(vars.REGISTER_SECRET, path.join(GATE_DIR, "register-secret.mjs"));
    for (const name of ["API_TOKEN", "PLATFORM_TOKEN", "PGPASSWORD", "ADMIN_PASSWORD", "GATE_A_PASSWORD"]) {
      assert.equal(name in vars, false, name);
    }
  });

  test("kn-conformance-notify: as kn-conformance, plus tenant A's slug, the module issuer and the database (spec p4/15 C6)", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-conformance-notify", "conformance-notify.sh"]);
    assert.equal(code, 0, stderr);
    assert.equal(vars.COMPOSE, values.COMPOSE);
    assert.equal(vars.REGISTER_SECRET, path.join(GATE_DIR, "register-secret.mjs"));
    assert.equal(vars.TENANT_SLUG, "gate-a");
    assert.equal(vars.MODULE_ISSUER, `${ORIGIN}/api/modules`);
    for (const name of ["PGHOST", "PGPORT", "PGDATABASE", "ADMIN_USER", "ADMIN_PASSWORD"]) assert.ok(vars[name], name);
    for (const name of ["API_TOKEN", "PLATFORM_TOKEN", "GATE_A_PASSWORD"]) assert.equal(name in vars, false, name);
  });

  test("kn-oidf: the twin's https issuer for tenant A, the services it copies and the front's CA, by topology (spec p5/23 C8, D2)", async () => {
    const oidf = { OIDF_CLIENT_1_ID: "kn-gate-oidf-1", OIDF_CLIENT_1_SECRET: "oidf-secret-1", OIDF_CLIENT_2_ID: "kn-gate-oidf-2", OIDF_CLIENT_2_SECRET: "oidf-secret-2" };
    const splitFile = fixturesFile(tempDir("kn-gate-env-"), FIXTURE_VALUES(oidf));
    const aioFile = fixturesFile(tempDir("kn-gate-env-"), FIXTURE_VALUES({ ...oidf, TOPOLOGY: "all-in-one", ORIGIN: "http://localhost:8080", ISSUER_BASE: "http://localhost:8080/auth" }));
    const ca = readFileSync(path.join(REPO_ROOT, "compose", "oidf", "certs", "ca.test-only.pem"), "utf8").trim();
    const s = await envOf(splitFile, ["kn-oidf", "oidf.sh"]);
    assert.equal(s.code, 0, s.stderr);
    assert.equal(s.vars.OIDF_ISSUER, "https://op.conformance.test/gate-a");
    assert.equal(s.vars.OIDF_OP_SERVICES, "kn-identity kn-edge");
    assert.equal(s.vars.OIDF_OP_CA, ca, "the committed CA, off the gate");
    assert.equal(s.vars.OIDF_CLIENT_1_ID, "kn-gate-oidf-1");
    const a = await envOf(aioFile, ["kn-oidf", "oidf.sh"], { KN_GATE_OIDF_CA: "gate-ca-content" });
    assert.equal(a.code, 0, a.stderr);
    assert.equal(a.vars.OIDF_ISSUER, "https://op.conformance.test/auth/gate-a");
    assert.equal(a.vars.OIDF_OP_SERVICES, "kn");
    assert.equal(a.vars.OIDF_OP_CA, "gate-ca-content", "gate.sh's content first");
  });

  test("kn-ui: tenant A's admin, member and user without API_ACCESS, no token", async () => {
    const { code, vars, stderr } = await envOf(split, ["kn-ui"]);
    assert.equal(code, 0, stderr);
    assert.equal(vars.UI_BASE_URL, ORIGIN);
    assert.equal(vars.UI_TENANT_SLUG, "gate-a");
    assert.equal(vars.UI_MEMBER_USERNAME, "gate-member@example.test");
    assert.equal(vars.UI_NO_API_USERNAME, "gate-minimum@example.test");
    assert.equal("API_TOKEN" in vars, false);
  });

  test("the probes: the database, compose and each script's own values, by topology", async () => {
    const rows = await envOf(split, ["kn-probes", "package-rows.sh"]);
    assert.equal(rows.code, 0, rows.stderr);
    assert.equal(rows.vars.PGHOST, "postgres");
    assert.equal(rows.vars.ADMIN_PASSWORD, "pg-password-value");
    assert.equal(rows.vars.MIGRATE_CMD, "docker compose -p kn-gate-test run --rm --no-deps -T kn-core-migrate");
    const aioRows = await envOf(allInOne, ["kn-probes", "package-rows.sh"]);
    assert.equal(aioRows.vars.MIGRATE_CMD, "docker compose -p kn-gate-test run --rm --no-deps -T kn-migrate");
    const startup = await envOf(split, ["kn-probes", "identity-startup.sh"]);
    assert.equal(startup.vars.SERVICE, "kn-identity");
    assert.equal(startup.vars.STACK_DIRECT_LOGIN_ALLOWED, "true");
    assert.equal(startup.vars.PASSWORD, "Gate-a-password-00000000000000000");
    const bootstrap = await envOf(split, ["kn-probes", "identity-bootstrap.sh"]);
    assert.equal(bootstrap.vars.SERVICE, "kn-bootstrap");
    assert.equal(bootstrap.vars.LOG_SERVICES, "kn-core kn-identity kn-edge");
    assert.equal(bootstrap.vars.CONFIDENTIAL_CLIENT_ID, "kn-gate-confidential");
    const aioBootstrap = await envOf(allInOne, ["kn-probes", "identity-bootstrap.sh"]);
    assert.equal(aioBootstrap.vars.LOG_SERVICES, "kn");
  });

  test("settings-propagation: each kn replica's own listener, replica 1 first", async () => {
    const { code, vars, stderr } = await envOf(allInOne, ["settings-propagation"]);
    assert.equal(code, 0, stderr);
    assert.equal(vars.POD_URLS, "http://kn-gate-test-kn-1:8080/gate-a,http://kn-gate-test-kn-2:8080/gate-a");
  });

  test("edge-lifecycle: the edge and the services it stops", async () => {
    const { code, vars, stderr } = await envOf(split, ["edge-lifecycle"]);
    assert.equal(code, 0, stderr);
    assert.equal(vars.EDGE_URL, ORIGIN);
    assert.equal(vars.CORE_SERVICE, "kn-core");
    assert.equal(vars.COMPOSE, "docker compose -p kn-gate-test");
  });

  test("prints nothing of its own", async () => {
    const result = await run("bash", [ENV_SH, "kn-api", "--", "true"], {
      env: { PATH: `${path.join(FIXTURES, "stub-bin")}:${process.env.PATH}`, KN_GATE_SECRETS: split, KN_GATE_PLATFORM_DIR: path.join(FIXTURES, "stub-platform") },
    });
    assert.equal(result.stdout, "");
    assert.equal(result.stderr, "");
  });

  test("refuses a fixtures file others can read, a missing one, an unknown suite and a missing command", async () => {
    chmodSync(split, 0o644);
    try {
      const open = await envOf(split, ["kn-api"]);
      assert.equal(open.code, 1);
      assert.match(open.stderr, /must be mode 0600/);
    } finally {
      chmodSync(split, 0o600);
    }
    const missing = await envOf(path.join(dir, "none.env"), ["kn-api"]);
    assert.equal(missing.code, 1);
    assert.match(missing.stderr, /does not name the fixtures file/);
    const unknown = await envOf(split, ["kn-nothing"]);
    assert.equal(unknown.code, 2);
    assert.match(unknown.stderr, /no mapping for suite "kn-nothing"/);
    const script = await envOf(split, ["kn-probes", "rls-isolation.sh"]);
    assert.equal(script.code, 2);
    await assert.rejects(run("bash", [ENV_SH, "kn-api"]), (error) => error.code === 2);
  });

  test("an account that cannot sign in stops the suite before it runs", async () => {
    const log = path.join(dir, "stub.log");
    writeFileSync(log, "claim\tgate-member@example.test\tanother-password-000000\n");
    const { code, stderr } = await envOf(split, ["kn-api"], { STUB_LOG: log });
    assert.equal(code, 1);
    assert.match(stderr, /^env: gate-member@example\.test could not sign in at http:\/\/auth\.app\.localhost:8080\/gate-a: supervised: exit 1$/m);
    // The token script exited on its own: what it registered keeps the output scannable.
    assert(!existsSync(`${split}.minted.incomplete`));
    assert(!stderr.includes("another-password-000000"));
  });
});
