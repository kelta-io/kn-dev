// acceptance/platform-modules/cli-smoke.sh (kn-dev spec p5/23 C10) against a stubbed stack: a local
// HTTP server serves /cli/manifest.json and a stub `kelta` (a bash script) whose real SHA-256 and
// size are the pin. The stub answers each command as the CLI does with `--output json`, unless the
// case's STUB_* variable makes one step exit non-zero, print non-JSON, drop a field or leak the
// PAT. REGISTER_SECRET names a stub that records each value; every event goes to one order log.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { promisify } from "node:util";
import { GATE_DIR } from "../lib/list.mjs";
import { probeLine } from "../lib/run.mjs";
import { tempDir } from "./helpers.mjs";

const run = promisify(execFile);
const PROBE = path.join(GATE_DIR, "..", "platform-modules", "cli-smoke.sh");
const PAT = "kn_pat_smoke_0123456789abcdefSECRET";
const RELEASE = "/cli/releases/9.9.9/kelta-linux-x64";

// The stub CLI: logs its call to $STUB_ORDER, checks the probe's environment, answers per command.
const STUB = `#!/usr/bin/env bash
cmd="$1 $2"
case "$1" in docs) cmd=docs ;; config) cmd="config $2 $3" ;; records) cmd="records $2 $3" ;; esac
printf 'cli %s\\n' "$cmd" >> "$STUB_ORDER"
printf '%s|%s|%s|%s|%s\\n' "$cmd" "$HOME" "$KN_CREDENTIAL_STORE" "\${KN_API_TOKEN:-}\${KN_CONFIG_DIR:-}" "$0" >> "$STUB_ENV"
[[ " $* " == *" --output json "* ]] || { echo '{"errors":[{"code":"NO_JSON_FLAG"}]}' >&2; exit 2; }
if [[ "$cmd" == "\${STUB_FAIL:-}" ]]; then echo '{"errors":[{"code":"FORBIDDEN","status":"403","detail":"secret detail"}]}' >&2; exit 1; fi
if [[ "$cmd" == "\${STUB_TEXT:-}" ]]; then echo 'not json'; exit 0; fi
if [[ "$cmd" == "\${STUB_LEAK:-}" ]]; then echo "{\\"leak\\":\\"$(cat "$HOME/stored" 2>/dev/null)\\"}"; exit 0; fi
missing=0; [[ "$cmd" == "\${STUB_BARE:-}" ]] && missing=1
case "$cmd" in
  "auth login")
    token="$(head -n 1)"
    [[ "$token" == "$STUB_PAT" ]] || { echo '{"errors":[{"code":"TOKEN_INVALID"}]}' >&2; exit 3; }
    printf '%s' "$token" > "$HOME/stored"
    ((missing)) && { echo '{}'; exit 0; }
    echo '{"profile":"acme","baseUrl":"x","store":"file","tokenId":null,"method":"pat"}' ;;
  "config permissions list") ((missing)) && { echo '[]'; exit 0; }; echo '[{"key":"API_ACCESS","provenance":"platform","modified":false,"personal":false,"inTree":false,"content":{}}]' ;;
  "records list users") ((missing)) && { echo '{"meta":{}}'; exit 0; }; echo '{"data":[{"type":"users","id":"1","attributes":{}}]}' ;;
  "flow-runs list") ((missing)) && { echo '{"meta":{}}'; exit 0; }; echo '{"data":[]}' ;;
  "audit events") ((missing)) && { echo '{"meta":{}}'; exit 0; }; echo '{"data":[]}' ;;
  docs) ((missing)) && { echo '{"topics":[]}'; exit 0; }; echo '{"topics":[{"topic":"agent","title":"Agent"},{"topic":"mcp","title":"MCP"}]}' ;;
  "auth logout") ((missing)) && { echo '{"profile":"acme","hadSession":false,"revoked":false}'; exit 0; }; rm -f "$HOME/stored"; echo '{"profile":"acme","hadSession":true,"revoked":false}' ;;
  *) echo '{"errors":[{"code":"UNKNOWN"}]}' >&2; exit 2 ;;
esac
`;
const STUB_BYTES = Buffer.from(STUB);
const PIN = { sha256: createHash("sha256").update(STUB_BYTES).digest("hex"), size: STUB_BYTES.length };

let server;
let origin;
let order;
before(async () => {
  server = createServer((req, res) => {
    if (order) appendFileSync(order, `GET ${req.url}\n`);
    if (req.url === "/cli/manifest.json") {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ manifestVersion: 1, version: "9.9.9", commit: "c", builtAt: "t", targets: { "linux-x64": { path: RELEASE, ...PIN } } }));
    } else if (req.url === RELEASE) {
      res.setHeader("content-type", "application/octet-stream");
      res.end(STUB_BYTES);
    } else {
      res.statusCode = 404;
      res.end();
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
});
after(() => server.close());

/** Runs the probe with the stub world; `pin` replaces the linux-x64 pin, `env` adds STUB_* knobs. */
async function probe({ pin = PIN, env = {} } = {}) {
  const dir = tempDir("kn-cli-smoke-");
  order = path.join(dir, "order");
  writeFileSync(order, "");
  writeFileSync(path.join(dir, "env"), "");
  const register = path.join(dir, "register.mjs");
  writeFileSync(
    register,
    `import { appendFileSync, readFileSync } from "node:fs";\nconst v = readFileSync(0, "utf8");\nappendFileSync(${JSON.stringify(path.join(dir, "secrets"))}, v + "\\n");\nappendFileSync(${JSON.stringify(order)}, "register\\n");\n`,
  );
  writeFileSync(path.join(dir, "secrets"), "");
  mkdirSync(path.join(dir, "bin-root"));
  const vars = {
    PATH: process.env.PATH,
    API_BASE_URL: `${origin}/acme`,
    CLI_PAT: PAT,
    KN_CLI_PINNED_FILES: JSON.stringify({ "darwin-arm64": { sha256: "0".repeat(64), size: 1 }, "linux-x64": pin }),
    REGISTER_SECRET: register,
    WORK_ROOT: dir,
    BIN_ROOT: path.join(dir, "bin-root"),
    CLI_TIMEOUT: "20",
    // The pinned target, whatever machine runs the test.
    CLI_TARGET: "linux-x64",
    // The caller's KN_* values must not reach the binary.
    KN_API_TOKEN: "caller-token",
    KN_CONFIG_DIR: "/nowhere",
    STUB_ORDER: order,
    STUB_ENV: path.join(dir, "env"),
    STUB_PAT: PAT,
    ...env,
  };
  let result;
  try {
    const { stdout, stderr } = await run("bash", [PROBE], { env: vars, timeout: 30_000 });
    result = { code: 0, stdout, stderr };
  } catch (error) {
    result = { code: error.code, stdout: error.stdout ?? "", stderr: error.stderr ?? "" };
  }
  return {
    ...result,
    dir,
    order: readFileSync(order, "utf8").trim().split("\n").filter(Boolean),
    secrets: readFileSync(path.join(dir, "secrets"), "utf8"),
    env: readFileSync(path.join(dir, "env"), "utf8").trim().split("\n").filter(Boolean),
  };
}

const parsed = (stdout) => stdout.split("\n").map(probeLine).filter(Boolean);
const fails = (stdout) => stdout.split("\n").filter((line) => line.startsWith("FAIL"));
const STEPS = [
  "download kelta-linux-x64",
  "auth login --with-token",
  "config permissions list",
  "records list users",
  "flow-runs list",
  "audit events",
  "docs",
  "auth logout",
];

describe("cli-smoke.sh", () => {
  test("every step passes: 8 PASS lines in order, exit 0", async () => {
    const result = await probe();
    assert.equal(result.code, 0, result.stdout + result.stderr);
    const lines = parsed(result.stdout);
    assert.equal(lines.length, 8, result.stdout);
    assert.ok(lines.every((line) => line.outcome === "passed"));
    assert.deepEqual(
      lines.map((line) => line.title),
      STEPS.map((step) => `cli-smoke › ${step}`),
    );
    assert.match(result.stdout, /^PASS {3}cli-smoke › download kelta-linux-x64 \(sha256 and size as pinned\)$/m);
  });

  test("the binary runs from BIN_ROOT with the file store, its own HOME under WORK_ROOT, and no caller KN_* value", async () => {
    const result = await probe();
    assert.equal(result.code, 0, result.stdout + result.stderr);
    assert.equal(result.env.length, 7);
    for (const line of result.env) {
      const [, home, store, leaked, binary] = line.split("|");
      assert.ok(home.startsWith(path.join(result.dir, "kn-cli-smoke.")), home);
      // Not under WORK_ROOT: the gate's secrets tmpfs is noexec (gate run 44630620541).
      assert.ok(binary.startsWith(path.join(result.dir, "bin-root", "kn-cli-smoke-bin.")), binary);
      assert.equal(store, "file");
      assert.equal(leaked, "");
    }
  });

  test("a digest other than the pin's prints FAIL and stops", async () => {
    const result = await probe({ pin: { ...PIN, sha256: "f".repeat(64) } });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), [`FAIL   cli-smoke › download kelta-linux-x64: sha256 ${PIN.sha256}, pinned ${"f".repeat(64)}`]);
    assert.ok(!result.order.some((event) => event.startsWith("cli ")), "the binary never runs");
  });

  test("a size other than the pin's prints FAIL", async () => {
    const result = await probe({ pin: { ...PIN, size: PIN.size + 1 } });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), [`FAIL   cli-smoke › download kelta-linux-x64: size ${PIN.size}, pinned ${PIN.size + 1}`]);
  });

  test("a missing pin for the target prints FAIL", async () => {
    const result = await probe({ env: { CLI_TARGET: "linux-arm64" } });
    assert.equal(result.code, 1);
    assert.match(result.stdout, /^FAIL {3}cli-smoke › download kelta-linux-arm64: KN_CLI_PINNED_FILES has no linux-arm64 entry$/m);
  });

  test("a non-zero exit prints FAIL with the error code only; the other steps still run", async () => {
    const result = await probe({ env: { STUB_FAIL: "records list users" } });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), ["FAIL   cli-smoke › records list users: exit 1 (FORBIDDEN 403)"]);
    assert.ok(!result.stdout.includes("secret detail"), "the CLI's error text is not printed");
    assert.equal(parsed(result.stdout).filter((line) => line.outcome === "passed").length, 7);
  });

  test("a non-JSON answer prints FAIL", async () => {
    const result = await probe({ env: { STUB_TEXT: "flow-runs list" } });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), ["FAIL   cli-smoke › flow-runs list: the answer is not JSON"]);
  });

  for (const step of ["auth login", "config permissions list", "records list users", "audit events", "docs", "auth logout"]) {
    test(`a JSON answer without the expected field prints FAIL (${step})`, async () => {
      const result = await probe({ env: { STUB_BARE: step } });
      assert.equal(result.code, 1);
      const failed = fails(result.stdout);
      assert.equal(failed.length, 1, result.stdout);
      assert.ok(failed[0].startsWith(`FAIL   cli-smoke › ${step}`), failed[0]);
      assert.match(failed[0], /: the answer has no /);
    });
  }

  test("a refused sign-in prints FAIL and runs no other command", async () => {
    const result = await probe({ env: { STUB_PAT: "another" } });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), ["FAIL   cli-smoke › auth login --with-token: exit 3 (TOKEN_INVALID )"]);
    assert.deepEqual(result.order.filter((event) => event.startsWith("cli ")), ["cli auth login"]);
  });

  test("an output that holds the PAT prints FAIL without the PAT", async () => {
    const result = await probe({ env: { STUB_LEAK: "docs" } });
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), ["FAIL   cli-smoke › docs: the output holds the PAT"]);
    assert.ok(!result.stdout.includes(PAT) && !result.stderr.includes(PAT));
  });

  test("the PAT is registered before any request or command, and never printed", async () => {
    for (const env of [{}, { STUB_FAIL: "auth login" }, { STUB_TEXT: "auth logout" }]) {
      const result = await probe({ env });
      assert.equal(result.order[0], "register", result.order.join("\n"));
      assert.equal(result.order.filter((event) => event === "register").length, 1);
      assert.equal(result.secrets, `${PAT}\n`);
      assert.ok(result.order.indexOf("cli auth login") > 0);
      assert.ok(!result.stdout.includes(PAT) && !result.stderr.includes(PAT));
    }
  });

  test("a missing required variable exits 2 before anything runs", async () => {
    const result = await probe({ env: { CLI_PAT: "" } });
    assert.equal(result.code, 2);
    assert.match(result.stderr, /set CLI_PAT/);
    assert.deepEqual(result.order, []);
  });
});
