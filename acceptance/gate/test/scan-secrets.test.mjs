// scan-secrets.sh (kn-dev spec p1/12 R24): a run's output holds none of the run's passwords and
// tokens, those of the fixtures file and those env.sh minted; a hit names the file, never the
// secret.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmodSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { promisify } from "node:util";
import { GATE_DIR } from "../lib/list.mjs";
import { tempDir } from "./helpers.mjs";

// The automation suite's registration (spec p3/16 C2), without that suite's node_modules: only
// its framework-free sibling is resolved.
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "../../support/credential-results" && context.parentURL?.endsWith("/automation/support/run-secrets.ts"))
      return next("../../support/credential-results.ts", context);
    return next(specifier, context);
  },
});
const { registerSecret } = await import("../../automation/support/run-secrets.ts");
hooks.deregister();

const run = promisify(execFile);
const SCAN = path.join(GATE_DIR, "scan-secrets.sh");
const PASSWORD = "Gate-0123456789abcdef0123456789abcdef";
const EXPIRED = "eyJhbGciOiJub25lIn0.eyJleHAiOjF9.c2ln";
const MINTED = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJhIn0.bWludGVk";

async function scan(env, ...paths) {
  try {
    const { stdout, stderr } = await run("bash", [SCAN, ...paths], { env: { PATH: process.env.PATH, ...env } });
    return { code: 0, stdout, stderr };
  } catch (error) {
    return { code: error.code, stdout: error.stdout ?? "", stderr: error.stderr ?? "" };
  }
}

describe("scan-secrets.sh", () => {
  let dir;
  let file;
  let out;

  before(() => {
    dir = tempDir("kn-gate-scan-");
    file = path.join(dir, "gate.env");
    writeFileSync(
      file,
      `GATE_A_PASSWORD=${PASSWORD}\nGATE_EXPIRED_A_TOKEN=${EXPIRED}\nGATE_TOKEN_CLIENT=kn-gate-tokens\nGATE_ORIGIN=http://localhost:8080\nGATE_PG_PASSWORD=postgres\n`,
    );
    chmodSync(file, 0o600);
    writeFileSync(`${file}.minted`, `${MINTED}\n`, { mode: 0o600 });
    out = path.join(dir, "run");
    mkdirSync(path.join(out, "kn-api"), { recursive: true });
    mkdirSync(path.join(out, "kn-automation"));
    writeFileSync(path.join(out, "kn-api", "results.json"), '{"suites":[],"config":{"rootDir":"/w/kn/api"}}\n');
    writeFileSync(path.join(out, "summary.md"), "kn-gate-tokens signed in at http://localhost:8080\n");
    // The database's dev password is the stack's postgres service name too: no secret of the run.
    writeFileSync(path.join(out, "images.json"), '[{"container":"kn-gate-split-postgres-1","service":"postgres"}]\n');
  });

  after(() => rmSync(dir, { recursive: true, force: true }));

  test("passes a run whose output holds no secret, names and the database's dev password included", async () => {
    const result = await scan({ KN_GATE_SECRETS: file }, out);
    assert.equal(result.code, 0, result.stderr);
    assert.equal(result.stdout, "");
  });

  test("names each file that holds a password, a fixtures token or a minted token, never the secret", async () => {
    writeFileSync(path.join(out, "kn-api", "trace.txt"), `password=${PASSWORD}`);
    writeFileSync(path.join(out, "probe.out"), `Authorization: Bearer ${MINTED}`);
    writeFileSync(path.join(out, "binary.zip"), Buffer.concat([Buffer.from([0, 1, 2, 255]), Buffer.from(EXPIRED)]));
    try {
      const result = await scan({ KN_GATE_SECRETS: file }, out);
      assert.equal(result.code, 1);
      assert.deepEqual(result.stdout.trim().split("\n").sort(), [
        `secret-scan: a secret is in ${path.join(out, "binary.zip")}`,
        `secret-scan: a secret is in ${path.join(out, "kn-api", "trace.txt")}`,
        `secret-scan: a secret is in ${path.join(out, "probe.out")}`,
      ]);
      for (const secret of [PASSWORD, EXPIRED, MINTED]) assert.equal((result.stdout + result.stderr).includes(secret), false);
    } finally {
      for (const f of ["kn-api/trace.txt", "probe.out", "binary.zip"]) rmSync(path.join(out, f));
    }
  });

  test("an automation run secret is found", async () => {
    // A webhook signing secret as support/webhooks.ts makes one: base64, so its encoded forms differ.
    const secret = "whsec_A+b/0123456789abcdefghijklmnopqrstuvwxyzAB=";
    const before = process.env.KN_GATE_SECRETS;
    process.env.KN_GATE_SECRETS = file;
    try {
      assert.equal(registerSecret(secret), secret);
    } finally {
      if (before === undefined) delete process.env.KN_GATE_SECRETS;
      else process.env.KN_GATE_SECRETS = before;
    }
    writeFileSync(path.join(out, "kn-automation", "results.json"), `{"message":"the secret leaked: ${secret}"}\n`);
    writeFileSync(path.join(out, "kn-automation", "line.txt"), `key=${encodeURIComponent(secret)}\n`);
    try {
      const result = await scan({ KN_GATE_SECRETS: file }, out);
      assert.equal(result.code, 1, result.stderr);
      assert.deepEqual(result.stdout.trim().split("\n").sort(), [
        `secret-scan: a secret is in ${path.join(out, "kn-automation", "line.txt")}`,
        `secret-scan: a secret is in ${path.join(out, "kn-automation", "results.json")}`,
      ]);
      for (const form of [secret, encodeURIComponent(secret)]) assert.equal((result.stdout + result.stderr).includes(form), false);
    } finally {
      rmSync(path.join(out, "kn-automation"), { recursive: true, force: true });
      mkdirSync(path.join(out, "kn-automation"));
      writeFileSync(`${file}.minted`, `${MINTED}\n`);
    }
  });

  test("refuses no path, a missing path and a fixtures file others can read", async () => {
    assert.equal((await scan({ KN_GATE_SECRETS: file })).code, 2);
    assert.equal((await scan({ KN_GATE_SECRETS: file }, path.join(dir, "none"))).code, 2);
    chmodSync(file, 0o644);
    try {
      const open = await scan({ KN_GATE_SECRETS: file }, out);
      assert.equal(open.code, 2);
      assert.match(open.stderr, /must be mode 0600/);
    } finally {
      chmodSync(file, 0o600);
    }
  });

  // A fixture failure writes no fixtures file; what the fixtures minted is still searched for, so
  // the failure's log can leave (kn-dev spec p4/15, gate run 43640217369).
  test("scans with the minted inventory alone when the fixtures failed before writing their file", async () => {
    const failed = tempDir("kn-gate-scan-failed-");
    const missing = path.join(failed, "gate.env");
    const log = path.join(failed, "out");
    mkdirSync(log);
    writeFileSync(path.join(log, "fixtures.log"), "fixtures: first access: the platform admin\n");
    try {
      // No inventory at all: nothing may leave.
      assert.equal((await scan({ KN_GATE_SECRETS: missing }, log)).code, 2);
      writeFileSync(`${missing}.minted`, `${PASSWORD}\n`, { mode: 0o600 });
      assert.deepEqual(await scan({ KN_GATE_SECRETS: missing }, log), { code: 0, stdout: "", stderr: "" });
      writeFileSync(path.join(log, "leak.log"), `claim with ${PASSWORD}\n`);
      const hit = await scan({ KN_GATE_SECRETS: missing }, log);
      assert.equal(hit.code, 1);
      assert.equal(hit.stdout, `secret-scan: a secret is in ${path.join(log, "leak.log")}\n`);
      // A capture that did not complete still closes the scan.
      writeFileSync(`${missing}.minted.incomplete`, "incomplete\n", { mode: 0o600 });
      assert.equal((await scan({ KN_GATE_SECRETS: missing }, log)).code, 2);
    } finally {
      rmSync(failed, { recursive: true, force: true });
    }
  });
});
