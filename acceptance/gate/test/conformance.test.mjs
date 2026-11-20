// acceptance/modules/conformance.sh (kn-dev spec p4/15 C7, D3) against a stubbed kit: KIT names a
// script that prints one `<WORD> <check id>` line per check of its scenario, as kn-conformance
// does, and records its arguments and stdin. REGISTER_SECRET names a stub that records each value.
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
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
const ALL = [...TARGETS, "kn-notify", "kn-mcp", "kn-observability"];

/** A kit that answers each target's expected outcomes, with `change` applied to `target`'s. */
function kit(dir, target, change = (lines) => lines, code = 0) {
  const scenarios = {};
  for (const t of ALL) {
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
manifest=""; native=""; prev=""
for a in "$@"; do [[ "$prev" == --manifest ]] && manifest="$a"; [[ "$prev" == --native ]] && native="$a"; prev="$a"; done
case "$manifest" in
  /run/kn-conformance/manifest) t="$native" ;;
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
  // As the default's last word, the service name: the kn-notify target's volume goes before it.
  return { KIT: `${script} kn-conformance`, REGISTER_SECRET: register };
}

async function probe(env, script = PROBE) {
  try {
    const { stdout, stderr } = await run("bash", [script], { env: { PATH: process.env.PATH, COMPOSE: "docker compose -p x", ...env }, timeout: 30_000 });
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
    for (const line of argv) assert.match(line, /^kn-conformance run --listen 0\.0\.0\.0:9000 --issuer http:\/\/kn-conformance:9000\/api\/modules /);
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

  describe("the kn-notify target (spec p4/15 C6)", () => {
    const TENANT = "0190a0a0-0000-7000-8000-00000000000a";
    /** Stubs on PATH for psql and docker, and a compose command, each logging to dir/log. */
    function notifyStack(dir, { tenant = TENANT, up = 0 } = {}) {
      const bin = path.join(dir, "bin");
      execFileSync("mkdir", ["-p", bin]);
      const log = path.join(dir, "log");
      writeFileSync(log, "");
      const stub = (name, body) => {
        writeFileSync(path.join(bin, name), `#!/usr/bin/env bash\nprintf '%s %s\\n' ${name} "$*" >> ${JSON.stringify(log)}\n${body}\n`);
        chmodSync(path.join(bin, name), 0o755);
      };
      // A script psql reads on stdin (no -c) is logged as "psql-stdin <text>": only there does psql
      // interpolate a variable such as :'slug'.
      stub("psql", `script=""
if [[ " $* " != *" -c "* ]]; then script="$(cat)"; printf 'psql-stdin %s\\n' "$script" >> ${JSON.stringify(log)}; fi
case "$* $script" in
  *"SELECT id FROM public.tenant"*) echo ${JSON.stringify(tenant)} ;;
  *"SELECT count(*)"*) echo 0 ;;
  *"TO STDOUT"*) printf 'row-of-tenant-a\\n' ;;
  *"FROM STDIN"*) cat >> ${JSON.stringify(path.join(dir, "copied"))} ;;
esac`);
      stub("docker", `[[ "$1" != cp ]] || cp -r "$2" ${JSON.stringify(path.join(dir, "seeded"))}`);
      stub("compose", `case "$1" in
  up) exit ${up} ;;
  config) if [[ ",\${COMPOSE_PROFILES:-}," == *,kit,* && ",\${COMPOSE_PROFILES:-}," == *,conformance,* ]]; then echo '{"services": {"kn-notify-conformance": {"environment": {"KN_INTERNAL_TOKEN": "replica-token"}}, "kn-conformance": {"image": "kit@sha256:00"}}}'; else echo '{"services": {}}'; fi ;;
esac`);
      return {
        PATH: `${bin}:${process.env.PATH}`,
        COMPOSE: path.join(bin, "compose"),
        TENANT_SLUG: "gate-a",
        MODULE_ISSUER: "http://app.localhost:8080/api/modules",
        PGHOST: "postgres",
        ADMIN_USER: "postgres",
        ADMIN_PASSWORD: "pg-dev",
        log,
      };
    }

    test("copies tenant A, recreates the replica, seeds the kit's inputs and runs it natively", async () => {
      const dir = tempDir("kn-conformance-");
      const env = { ...kit(dir), ...notifyStack(dir) };
      const result = await probe(env, path.join(MODULES, "conformance-notify.sh"));
      assert.equal(result.code, 0, result.stdout + result.stderr);
      const passes = Object.values(expected("kn-notify")).filter((v) => v === "passed").length;
      assert.equal(result.stdout.split("\n").map(probeLine).filter(Boolean).length, passes);
      assert.ok(result.stdout.split("\n").filter(Boolean).every((x) => x.includes(" kn-notify › ")));
      const log = readFileSync(env.log, "utf8");
      assert.match(log, /^compose up -d --no-deps --force-recreate --wait --wait-timeout 180 kn-notify-conformance$/m);
      assert.match(log, /^psql .*-d kn_notify_conformance -c COPY public\.tenant FROM STDIN$/m);
      assert.match(log, /^psql .*-v slug=gate-a$/m, "the slug is a psql variable");
      assert.match(log, /^psql-stdin SELECT id FROM public\.tenant WHERE slug = :'slug'$/m, "read as a script, so psql interpolates it");
      assert.equal(readFileSync(path.join(dir, "copied"), "utf8"), "row-of-tenant-a\n");
      const seeded = path.join(dir, "seeded");
      assert.equal(readFileSync(path.join(seeded, "internal-token"), "utf8"), "replica-token");
      assert.deepEqual(JSON.parse(readFileSync(path.join(seeded, "fixtures.json"), "utf8")), { version: 1, tenant: { id: TENANT, slug: "gate-a" } });
      assert.deepEqual(
        JSON.parse(readFileSync(path.join(seeded, "manifest", "kn-module.json"), "utf8")),
        JSON.parse(readFileSync(path.join(MODULES, "conformance", "inputs", "kn-notify", "kn-module.json"), "utf8")),
      );
      assert.match(log, /^docker volume rm -f kn-conformance-notify-/m, "the volume is removed");
      const argv = readFileSync(path.join(dir, "argv"), "utf8").trim();
      assert.match(argv, /^-v kn-conformance-notify-[0-9]+-[0-9]+:\/run\/kn-conformance:ro kn-conformance run --listen 0\.0\.0\.0:9000 --issuer http:\/\/app\.localhost:8080\/api\/modules /);
      assert.match(argv, /--native kn-notify --target http:\/\/kn-notify-conformance:8081\/modules\/kn-notify --manifest \/run\/kn-conformance\/manifest --fixtures \/run\/kn-conformance\/fixtures\.json --internal-token-file \/run\/kn-conformance\/internal-token$/);
    });

    test("a missing tenant, an unready replica or a missing value fails the target before the kit runs", async () => {
      for (const [stack, extra, why] of [
        [{ tenant: "" }, {}, /no tenant gate-a/],
        [{ up: 1 }, {}, /kn-notify-conformance is not ready/],
        [{}, { MODULE_ISSUER: "" }, /set MODULE_ISSUER/],
      ]) {
        const dir = tempDir("kn-conformance-");
        const result = await probe({ ...kit(dir), ...notifyStack(dir, stack), ...extra }, path.join(MODULES, "conformance-notify.sh"));
        assert.equal(result.code, 1, result.stdout);
        assert.deepEqual(fails(result.stdout).length, 1, result.stdout);
        assert.match(fails(result.stdout)[0], /^FAIL {3}kn-notify › the kit: /);
        assert.match(fails(result.stdout)[0], why);
        assert.throws(() => readFileSync(path.join(dir, "argv")), "the kit never ran");
      }
    });
  });

  describe("the kn-mcp and kn-observability targets (spec p5/23 C9)", () => {
    const TENANT = "0190a0a0-0000-7000-8000-00000000000a";
    const PROBE_P5 = path.join(MODULES, "conformance-p5.sh");
    /** Stubs on PATH for docker and a compose command, each logging to dir/log. */
    function twinStack(dir, { up = 0 } = {}) {
      const bin = path.join(dir, "bin");
      execFileSync("mkdir", ["-p", bin]);
      const log = path.join(dir, "log");
      writeFileSync(log, "");
      const stub = (name, body) => {
        writeFileSync(path.join(bin, name), `#!/usr/bin/env bash\nprintf '%s %s\\n' ${name} "$*" >> ${JSON.stringify(log)}\n${body}\n`);
        chmodSync(path.join(bin, name), 0o755);
      };
      // Each seed is copied to its own folder, named by the volume's prefix.
      stub("docker", `if [[ "$1" == create ]]; then v="\${5%%:*}"; echo "\${v%-*-*}" > ${JSON.stringify(path.join(dir, "volume"))}; fi
[[ "$1" != cp ]] || cp -r "$2" ${JSON.stringify(dir)}/seeded-"$(cat ${JSON.stringify(path.join(dir, "volume"))})"`);
      stub("compose", `case "$1" in
  up) exit ${up} ;;
  config) if [[ ",\${COMPOSE_PROFILES:-}," == *,kit,* && ",\${COMPOSE_PROFILES:-}," == *,conformance,* ]]; then echo '{"services": {"kn-mcp-conformance": {"environment": {"KN_INTERNAL_TOKEN": "twin-token"}}, "kn-observability-conformance": {"environment": {"KN_INTERNAL_TOKEN": "twin-token"}}, "kn-conformance": {"image": "kit@sha256:00"}}}'; else echo '{"services": {}}'; fi ;;
esac`);
      return { PATH: `${bin}:${process.env.PATH}`, COMPOSE: path.join(bin, "compose"), TENANT_ID: TENANT, TENANT_SLUG: "gate-a", log };
    }

    test("recreates each twin, seeds its manifest copy and fixtures with tenant A, and runs the kit natively on the kit's issuer", async () => {
      const dir = tempDir("kn-conformance-");
      const env = { ...kit(dir), ...twinStack(dir) };
      const result = await probe(env, PROBE_P5);
      assert.equal(result.code, 0, result.stdout + result.stderr);
      const passes = ["kn-mcp", "kn-observability"].reduce((n, t) => n + Object.values(expected(t)).filter((v) => v === "passed").length, 0);
      assert.equal(result.stdout.split("\n").map(probeLine).filter(Boolean).length, passes);
      const log = readFileSync(env.log, "utf8");
      const argv = readFileSync(path.join(dir, "argv"), "utf8").trim().split("\n");
      for (const [i, target] of ["kn-mcp", "kn-observability"].entries()) {
        assert.match(log, new RegExp(`^compose up -d --no-deps --force-recreate --wait --wait-timeout 180 ${target}-conformance$`, "m"));
        const seeded = path.join(dir, `seeded-kn-conformance-${target}`);
        assert.equal(readFileSync(path.join(seeded, "internal-token"), "utf8"), "twin-token");
        const own = JSON.parse(readFileSync(path.join(MODULES, "conformance", "inputs", `${target}.json`), "utf8"));
        assert.deepEqual(JSON.parse(readFileSync(path.join(seeded, "fixtures.json"), "utf8")), { ...own, tenant: { id: TENANT, slug: "gate-a" } });
        assert.deepEqual(
          JSON.parse(readFileSync(path.join(seeded, "manifest", "kn-module.json"), "utf8")),
          JSON.parse(readFileSync(path.join(MODULES, "conformance", "inputs", target, "kn-module.json"), "utf8")),
        );
        assert.match(argv[i], new RegExp(`^-v kn-conformance-${target}-[0-9]+-[0-9]+:/run/kn-conformance:ro kn-conformance run --listen 0\\.0\\.0\\.0:9000 --issuer http://kn-conformance:9000/api/modules `));
        assert.match(argv[i], new RegExp(`--native ${target} --target http://${target}-conformance:8080/modules/${target} --manifest /run/kn-conformance/manifest --fixtures /run/kn-conformance/fixtures\\.json --internal-token-file /run/kn-conformance/internal-token$`));
      }
    });

    test("an unready twin or a missing tenant fails its target before the kit runs", async () => {
      for (const [stack, extra, why] of [
        [{ up: 1 }, {}, /kn-mcp-conformance is not ready/],
        [{}, { TENANT_ID: "" }, /set TENANT_ID/],
      ]) {
        const dir = tempDir("kn-conformance-");
        const result = await probe({ ...kit(dir), ...twinStack(dir, stack), ...extra, TARGETS: "kn-mcp" }, path.join(MODULES, "conformance.sh"));
        assert.equal(result.code, 1, result.stdout);
        assert.equal(fails(result.stdout).length, 1, result.stdout);
        assert.match(fails(result.stdout)[0], /^FAIL {3}kn-mcp › the kit: /);
        assert.match(fails(result.stdout)[0], why);
        assert.throws(() => readFileSync(path.join(dir, "argv")), "the kit never ran");
      }
    });
  });
});
