// acceptance/modules/conformance.sh (kn-dev spec p4/15 C7, D3) against a stubbed kit: KIT names a
// script that prints one `<WORD> <check id>` line per check of its scenario, as kn-conformance
// does, and records its arguments and stdin. REGISTER_SECRET names a stub that records each value.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmodSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import { promisify } from "node:util";
import { GATE_DIR } from "../lib/list.mjs";
import { probeLine } from "../lib/run.mjs";
import { tempDir } from "./helpers.mjs";

const run = promisify(execFile);
const MODULES = path.join(GATE_DIR, "..", "modules");
const PROBE = path.join(MODULES, "conformance.sh");
const expected = (target) => JSON.parse(readFileSync(path.join(MODULES, "conformance", `${target}.json`), "utf8")).checks;
const TARGETS = ["conformance-stub", "conformance-stub-wasm", "kn-billing"];

/** A kit that answers each target's expected outcomes, with `change` applied to `target`'s. */
function kit(dir, target, change = (lines) => lines, code = 0) {
  const scenarios = {};
  for (const t of TARGETS) {
    const lines = Object.entries(expected(t)).map(([id, want]) => `${want === "passed" ? "PASS" : "SKIP"}  ${id}`);
    scenarios[t] = t === target ? change(lines) : lines;
  }
  writeFileSync(path.join(dir, "scenarios.json"), JSON.stringify(scenarios));
  const script = path.join(dir, "kit");
  writeFileSync(
    script,
    `#!/usr/bin/env bash
printf '%s\\n' "$*" >> "${dir}/argv"
cat > "${dir}/stdin-$$"
manifest=""; prev=""
for a in "$@"; do [[ "$prev" == --manifest ]] && manifest="$a"; prev="$a"; done
case "$manifest" in
  */wasm/*) t=conformance-stub-wasm ;;
  *kn-module-stub-conformance*) t=conformance-stub ;;
  *kn-billing-conformance*) t=kn-billing ;;
esac
cat "${dir}/stdin-$$" > "${dir}/stdin-$t"
jq -r --arg t "$t" '.[$t][]' "${dir}/scenarios.json"
echo "verdict: done"
[[ "$t" == "${target ?? ""}" ]] && exit ${code}
exit 0
`,
  );
  chmodSync(script, 0o755);
  const register = path.join(dir, "register.mjs");
  writeFileSync(register, `import { appendFileSync, readFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(path.join(dir, "secrets"))}, readFileSync(0, "utf8") + "\\n");\n`);
  writeFileSync(path.join(dir, "secrets"), "");
  return { KIT: script, REGISTER_SECRET: register };
}

async function probe(env) {
  try {
    const { stdout, stderr } = await run("bash", [PROBE], { env: { PATH: process.env.PATH, COMPOSE: "docker compose -p x", ...env }, timeout: 30_000 });
    return { code: 0, stdout, stderr };
  } catch (error) {
    return { code: error.code, stdout: error.stdout ?? "", stderr: error.stderr ?? "" };
  }
}

const words = (stdout) => stdout.trim().split("\n").map((line) => line.split(/\s+/)[0]);
const fails = (stdout) => stdout.split("\n").filter((line) => line.startsWith("FAIL"));

describe("conformance.sh", () => {
  test("an expected pass prints PASS, a declared skip INFO; the count is the sum of the targets' passes", async () => {
    const dir = tempDir("kn-conformance-");
    const result = await probe(kit(dir));
    assert.equal(result.code, 0, result.stdout + result.stderr);
    const want = TARGETS.reduce((n, target) => n + Object.values(expected(target)).filter((v) => v === "passed").length, 0);
    const parsed = result.stdout.split("\n").map(probeLine).filter(Boolean);
    assert.equal(parsed.filter((p) => p.outcome === "passed").length, want);
    assert.equal(parsed.length, want, "an INFO line is no case, and no SKIP line is printed");
    assert.ok(!words(result.stdout).includes("SKIP"));
    assert.match(result.stdout, /^PASS {3}conformance-stub › auth\.valid$/m);
    assert.match(result.stdout, /^INFO {3}conformance-stub › version\.ui skipped as declared$/m);
    assert.match(result.stdout, /^PASS {3}conformance-stub-wasm › version\.wasm-components$/m);
    assert.match(result.stdout, /^INFO {3}kn-billing › route\.sse-stream skipped as declared$/m);
  });

  test("each target runs the kit as kn-conformance with its manifest, and its inputs on stdin", async () => {
    const dir = tempDir("kn-conformance-");
    await probe(kit(dir));
    const argv = readFileSync(path.join(dir, "argv"), "utf8").trim().split("\n");
    assert.equal(argv.length, 3);
    for (const line of argv) assert.match(line, /^run --listen 0\.0\.0\.0:9000 --issuer http:\/\/kn-conformance:9000\/api\/modules /);
    assert.match(argv[0], /--target http:\/\/kn-module-stub-conformance:8080 .*--fixtures \/dev\/stdin/);
    assert.match(argv[1], /--manifest http:\/\/kn-module-stub-conformance:8080\/wasm\/kn-module\.json$/);
    assert.match(argv[2], /--target http:\/\/kn-billing-conformance:8080 .*--fixtures \/dev\/stdin/);
    assert.deepEqual(JSON.parse(readFileSync(path.join(dir, "stdin-kn-billing"), "utf8")), JSON.parse(readFileSync(path.join(MODULES, "conformance", "inputs", "kn-billing.json"), "utf8")));
    assert.equal(readFileSync(path.join(dir, "stdin-conformance-stub-wasm"), "utf8"), "");
  });

  test("registers every fixture secret before the first target runs", async () => {
    const dir = tempDir("kn-conformance-");
    await probe(kit(dir));
    const secrets = readFileSync(path.join(dir, "secrets"), "utf8").split("\n").filter(Boolean);
    for (const value of ["conformance-test-secret", "sk_test_conformancefixturefiller", "whsec_conformancefixturefiller"]) assert.ok(secrets.includes(value), value);
  });

  const broken = [
    ["a failure", (l) => l.map((x) => (x.endsWith(" auth.valid") ? "FAIL   auth.valid  401" : x)), /conformance-stub › auth\.valid: the kit reported FAIL/],
    ["an error", (l) => l.map((x) => (x.endsWith(" auth.expired") ? "ERROR auth.expired" : x)), /auth\.expired: the kit reported ERROR/],
    ["an unknown status", (l) => l.map((x) => (x.endsWith(" auth.typ") ? "MAYBE auth.typ" : x)), /auth\.typ: unknown status MAYBE/],
    ["an undeclared skip", (l) => l.map((x) => (x.endsWith(" health.ok") ? "SKIP  health.ok" : x)), /health\.ok: skipped, which the target does not declare/],
    ["a declared skip that ran", (l) => l.map((x) => (x.endsWith(" version.ui") ? "PASS  version.ui" : x)), /version\.ui: declared skipped, the kit reported PASS/],
    ["a missing check", (l) => l.filter((x) => !x.endsWith(" route.raw-body")), /route\.raw-body: the kit did not report it/],
    ["an unlisted check", (l) => [...l, "PASS  auth.brand-new"], /auth\.brand-new: the kit reported it, conformance-stub\.json does not list it/],
    ["a repeated check", (l) => [...l, "PASS  auth.valid"], /auth\.valid: reported 2 times/],
  ];
  for (const [name, change, line] of broken) {
    test(`${name} prints FAIL and the probe fails`, async () => {
      const dir = tempDir("kn-conformance-");
      const result = await probe(kit(dir, "conformance-stub", change));
      assert.equal(result.code, 1);
      assert.equal(fails(result.stdout).length, 1, result.stdout);
      assert.match(fails(result.stdout)[0], line);
      assert.equal(probeLine(fails(result.stdout)[0]).outcome, "failed");
    });
  }

  test("a kit that exits non-zero, or reports nothing, fails its target", async () => {
    let dir = tempDir("kn-conformance-");
    let result = await probe(kit(dir, "kn-billing", (l) => l, 1));
    assert.equal(result.code, 1);
    assert.deepEqual(fails(result.stdout), ["FAIL   kn-billing › the kit: exit 1"]);
    dir = tempDir("kn-conformance-");
    result = await probe(kit(dir, "kn-billing", () => [], 2));
    assert.ok(fails(result.stdout).some((x) => /^FAIL {3}kn-billing › the kit: reported no check \(exit 2\)/.test(x)), result.stdout);
  });

  test("TARGETS selects targets and an unknown one is refused", async () => {
    const dir = tempDir("kn-conformance-");
    const env = kit(dir);
    const result = await probe({ ...env, TARGETS: "kn-billing" });
    assert.equal(result.code, 0);
    assert.ok(result.stdout.split("\n").filter(Boolean).every((x) => x.includes(" kn-billing › ")));
    const refused = await probe({ ...env, TARGETS: "kn-nope" });
    assert.equal(refused.code, 2);
    assert.match(refused.stderr, /no target "kn-nope"/);
  });
});
