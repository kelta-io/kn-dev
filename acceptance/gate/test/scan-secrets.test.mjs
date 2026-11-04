// scan-secrets.sh (kn-dev spec p1/12 R24): a run's output holds none of the run's passwords and
// tokens, those of the fixtures file and those env.sh minted; a hit names the file, never the
// secret.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmodSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { promisify } from "node:util";
import { GATE_DIR } from "../lib/list.mjs";
import { tempDir } from "./helpers.mjs";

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
});
