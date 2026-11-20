// acceptance/identity/oidf.sh (kn-dev spec p5/23 C8, R8) against a stubbed suite: a local HTTP
// server plays the suite's API (/api/runner/available, /api/plan, /api/info, /api/log) and the
// issuer's discovery; OIDF_RUNNER names a script that "creates" one plan per call, as the suite's
// run-test-plan.py does, and records its arguments; COMPOSE and `docker` are stubs that start
// nothing and answer the containers' images; `compose run` (the twin of the stack's edge and
// identity, spec D2) is recorded. The judge is kn-identity's own summarize.py, with
// kn-identity/conformance's plan-config.json, expected-skips.json and accepted-warnings.json, as
// the probe takes them in the gate.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import { describe, test } from "node:test";
import { promisify } from "node:util";
import YAML from "yaml";
import { REPO_ROOT } from "../lib/list.mjs";
import { probeLine } from "../lib/run.mjs";
import { tempDir } from "./helpers.mjs";

const run = promisify(execFile);
const PROBE = path.join(REPO_ROOT, "acceptance", "identity", "oidf.sh");
const CONF = path.join(REPO_ROOT, "kn-identity", "conformance");
const pins = Object.fromEntries(
  readFileSync(path.join(CONF, "pins.env"), "utf8")
    .split("\n")
    .filter((line) => /^[A-Z_]+=/.test(line))
    .map((line) => {
      const at = line.indexOf("=");
      return [line.slice(0, at), line.slice(at + 1).replace(/^"(.*)"$/, "$1")];
    }),
);
const PIN = { "oidf-mongo": "MONGO_IMAGE", "oidf-server": "SUITE_SERVER_IMAGE", "oidf-nginx": "SUITE_NGINX_IMAGE", "oidf-front": "SUITE_NGINX_IMAGE" };
const RUNNER_CONTAINER = "kn-gate-p5-split-runner";
const SKIPS = JSON.parse(readFileSync(path.join(CONF, "expected-skips.json"), "utf8")).map((s) => s["test-name"]);

const CLIENTS = { id1: "kca_0123456789abcdefghjkmnpqrs", secret1: "kcs_oidf-client-one-secret-value-aaaaaaaaaaaaaaaa", id2: "kca_23456789abcdefghjkmnpqrstv", secret2: "kcs_oidf-client-two-secret-value-bbbbbbbbbbbbbbbb" };
const ADMIN = { username: "admin@tenant-a.example.test", password: "oidf-admin-password-cccccccc" };
const basicCredential = (id, secret) => Buffer.from(`${id}:${secret}`).toString("base64");

/** A module: `result` and the log's conditions; `instances: false` is a module that never ran. */
const mod = (name, result = "PASSED", log = [], extra = {}) => ({ name, result, status: "FINISHED", log, ...extra });
const accepted = { result: "WARNING", src: "VerifyScopesReturnedInUserInfoClaims", msg: "missing", missing_items: ["given_name", "locale"] };

/** The 2026-11-01 shape (kn-identity/.claude/docs/conformance.md → Results): every plan passes. */
function passingPlans() {
  const basic = [
    mod("oidcc-server"),
    mod("oidcc-response-type-missing", "PASSED", [{ result: "REVIEW", src: "ExpectErrorPage", msg: "screenshot" }]),
    mod("oidcc-prompt-login", "REVIEW", [{ result: "REVIEW", src: "ExpectSecondLoginPage", msg: "screenshot" }]),
    mod("oidcc-scope-profile", "WARNING", [accepted]),
  ];
  for (let i = basic.length; i < 31; i++) basic.push(mod(`oidcc-basic-module-${String(i).padStart(2, "0")}`, i % 7 === 0 ? "REVIEW" : "PASSED"));
  for (const skip of SKIPS) basic.push(mod(skip, "SKIPPED"));
  const logout = [mod("oidcc-rp-initiated-logout")];
  for (let i = 1; i < 11; i++) logout.push(mod(`oidcc-rp-initiated-logout-module-${String(i).padStart(2, "0")}`, i < 3 ? "PASSED" : "REVIEW"));
  const config = [mod("oidcc-discovery-endpoint-verification")];
  return { basic, logout, config };
}

/** The stubbed suite and issuer: answers `plans` (kind → modules) by plan id `<kind>1`. */
async function suite(plans, { named } = {}) {
  let origin;
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://stub");
    const send = (body, status = 200) => {
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(body));
    };
    const [, api, what, id] = url.pathname.split("/");
    if (url.pathname === "/tenant-a/.well-known/openid-configuration") return send({ issuer: named ?? `${origin}/tenant-a` });
    if (api !== "api") return send({ error: "no" }, 404);
    if (what === "runner" && id === "available") return send([]);
    if (what === "plan") {
      const kind = id.replace(/1$/, "");
      if (!plans[kind]) return send({ error: "no plan" }, 404);
      return send({
        planName: kind,
        variant: {},
        modules: plans[kind].map((m, i) => ({ testModule: m.name, variant: {}, instances: m.instances === false ? [] : [`${kind}-${i}`] })),
      });
    }
    const [kind, index] = (id ?? "").split("-");
    const m = plans[kind]?.[Number(index)];
    if (!m) return send({ error: "no instance" }, 404);
    if (what === "info") return send({ status: m.status, result: m.result });
    if (what === "log") return send(m.log);
    return send({ error: "no" }, 404);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
  return { server, origin };
}

/** The stubs: compose, docker, the suite's runner and REGISTER_SECRET, in `dir`. */
function stubs(dir, { images = {}, noStart = "", upFails = false, runFails = false } = {}) {
  const bin = path.join(dir, "bin");
  mkdirSync(bin, { recursive: true });
  const containers = {};
  for (const [svc, variable] of Object.entries(PIN)) {
    const want = images[svc] ?? pins[variable];
    const name = want.replace(/@.*$/, "").replace(/:[^/:]*$/, "");
    containers[`cid-${svc}`] = { ref: want, image: `img-${svc}`, repoDigests: [`${name}@${pins[variable].split("@")[1]}`] };
  }
  writeFileSync(path.join(dir, "containers.json"), JSON.stringify(containers));
  const write = (file, text) => {
    writeFileSync(file, text);
    chmodSync(file, 0o755);
  };
  write(
    path.join(bin, "compose"),
    `#!/usr/bin/env bash
printf '%s\\n' "$*" >> "${dir}/compose.argv"
case " $* " in
  *" up "*) ${upFails ? 'echo "no such container: kn-gate-runner" >&2; exit 1' : "exit 0"} ;;
  *" run "*) ${runFails ? 'echo "no such service: kn-identity" >&2; exit 1' : "exit 0"} ;;
  *" ps "*) echo "cid-\${@: -1}" ;;
esac
exit 0
`,
  );
  write(
    path.join(bin, "docker"),
    `#!/usr/bin/env bash
c="${dir}/containers.json"
printf '%s\\n' "$*" >> "${dir}/docker.argv"
if [[ "$1" == logs ]]; then
  echo "twin log of $4"
elif [[ "$1" == rm ]]; then
  exit 0
elif [[ "$1" == inspect ]]; then
  jq --arg id "$2" '[.[$id] | {Config: {Image: .ref}, Image: .image}]' "$c"
elif [[ "$1 $2" == "image inspect" ]]; then
  jq --arg img "$3" '[.[] | select(.image == $img) | {RepoDigests: .repoDigests}] | .[:1]' "$c"
else
  exit 1
fi
`,
  );
  write(
    path.join(bin, "runner"),
    `#!/usr/bin/env bash
printf '%s\\n' "$*" >> "${dir}/runner.argv"
[[ -f "${dir}/secrets-at-first-plan" ]] || cp "${dir}/secrets" "${dir}/secrets-at-first-plan"
cp "\${@: -1}" "${dir}/plan.json"
case "$*" in
  *oidcc-basic-certification*) kind=basic ;;
  *oidcc-rp-initiated-logout-certification*) kind=logout ;;
  *oidcc-config-certification*) kind=config ;;
esac
[[ "$kind" == "${noStart}" ]] && { echo "the suite refused the plan"; exit 1; }
echo "Created test plan, new id: \${kind}1"
exit 0
`,
  );
  const register = path.join(dir, "register.mjs");
  writeFileSync(register, `import { appendFileSync, readFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(path.join(dir, "secrets"))}, readFileSync(0, "utf8") + "\\n");\n`);
  writeFileSync(path.join(dir, "secrets"), "");
  return { bin, register, runner: path.join(bin, "runner"), compose: path.join(bin, "compose") };
}

/** Runs the probe against `plans` (default: all passing), with `options` for the stubs. */
async function probe(plans = passingPlans(), options = {}) {
  const dir = tempDir("kn-oidf-");
  const { bin, register, runner, compose } = stubs(dir, options);
  const { server, origin } = await suite(plans, options);
  try {
    const { stdout, stderr, code } = await run("bash", [PROBE], {
      env: {
        PATH: `${bin}:${process.env.PATH}`,
        HOME: dir,
        COMPOSE: `${compose} -p kn-gate-split`,
        REGISTER_SECRET: register,
        OIDF_SUITE_URL: origin,
        OIDF_SUITE_MTLS_URL: origin,
        OIDF_ISSUER: `${origin}/tenant-a`,
        OIDF_OP_SERVICES: options.opServices ?? "kn-identity kn-edge",
        KN_GATE_RUNNER_CONTAINER: RUNNER_CONTAINER,
        OIDF_USERNAME: ADMIN.username,
        OIDF_PASSWORD: ADMIN.password,
        OIDF_CLIENT_1_ID: CLIENTS.id1,
        OIDF_CLIENT_1_SECRET: CLIENTS.secret1,
        OIDF_CLIENT_2_ID: CLIENTS.id2,
        OIDF_CLIENT_2_SECRET: CLIENTS.secret2,
        OIDF_RUNNER: runner,
        OIDF_READY_TIMEOUT: "5",
        OIDF_OUT: path.join(dir, "out"),
      },
      timeout: 60_000,
    }).then(
      (r) => ({ ...r, code: 0 }),
      (error) => ({ stdout: error.stdout ?? "", stderr: error.stderr ?? "", code: error.code }),
    );
    return { dir, stdout, stderr, code };
  } finally {
    server.close();
  }
}

/** probe(), with the stub's origin (the twin's issuer base). */
async function probeWithOrigin(plans = passingPlans(), options = {}) {
  const result = await probe(plans, options);
  const config = JSON.parse(readFileSync(path.join(result.dir, "plan.json"), "utf8"));
  return { ...result, origin: config.server.discoveryUrl.replace(/\/tenant-a\/\.well-known\/openid-configuration$/, "") };
}

const lines = (stdout, word) => stdout.split("\n").filter((line) => line.startsWith(word));

describe("oidf.sh", () => {
  test("a PASSED or REVIEW module, or one whose WARNINGs are accepted, prints PASS; an expected skip prints INFO; the count is 43", async () => {
    const { stdout, stderr, code } = await probe();
    assert.equal(code, 0, stdout + stderr);
    const parsed = stdout.split("\n").map(probeLine).filter(Boolean);
    assert.equal(parsed.filter((p) => p.outcome === "passed").length, 43, "basic 31, logout 11, config 1");
    assert.equal(parsed.length, 43, "an INFO line is no case");
    assert.equal(new Set(parsed.map((p) => p.title)).size, 43, "every PASS title is its own case");
    assert.match(stdout, /^PASS {3}basic › oidcc-server$/m);
    assert.match(stdout, /^PASS {3}basic › oidcc-prompt-login$/m, "REVIEW passes");
    assert.match(stdout, /^PASS {3}basic › oidcc-scope-profile$/m, "a WARNING accepted by name passes");
    assert.match(stdout, /^PASS {3}logout › oidcc-rp-initiated-logout$/m);
    assert.match(stdout, /^PASS {3}config › oidcc-discovery-endpoint-verification$/m);
    assert.equal(lines(stdout, "INFO").length, SKIPS.length);
    for (const skip of SKIPS) assert.match(stdout, new RegExp(`^INFO {3}basic › ${skip} skipped as expected$`, "m"));
  });

  test("the apps' secrets are in the secret inventory before the first plan", async () => {
    const { dir } = await probe();
    const registered = readFileSync(path.join(dir, "secrets-at-first-plan"), "utf8").split("\n").filter(Boolean);
    for (const value of [CLIENTS.secret1, CLIENTS.secret2, basicCredential(CLIENTS.id1, CLIENTS.secret1), basicCredential(CLIENTS.id2, CLIENTS.secret2), ADMIN.password]) {
      assert.ok(registered.includes(value), "a secret is registered before the first plan");
    }
  });

  test("each plan runs with plan-config.json, the apps' ids and this run's values", async () => {
    const { dir } = await probe();
    const argv = readFileSync(path.join(dir, "runner.argv"), "utf8").trim().split("\n");
    assert.equal(argv.length, 3);
    assert.match(argv[0], /--expected-skips-file \S+\/expected-skips\.json oidcc-basic-certification-test-plan\[server_metadata=discovery\]\[client_registration=static_client\] /);
    assert.match(argv[1], / oidcc-rp-initiated-logout-certification-test-plan\[response_type=code\]\[client_registration=static_client\] /);
    assert.match(argv[2], / oidcc-config-certification-test-plan /);
    const config = JSON.parse(readFileSync(path.join(dir, "plan.json"), "utf8"));
    assert.deepEqual(config.client, { client_id: CLIENTS.id1, client_secret: CLIENTS.secret1 });
    assert.deepEqual(config.client2, { client_id: CLIENTS.id2, client_secret: CLIENTS.secret2 });
    assert.deepEqual(config.client_secret_post, { client_id: CLIENTS.id1, client_secret: CLIENTS.secret1 });
    assert.match(config.server.discoveryUrl, /\/tenant-a\/\.well-known\/openid-configuration$/);
    assert.ok(!JSON.stringify(config).includes("@".repeat(1) + "CLIENT"), "no placeholder is left");
    assert.equal(config.browser[0].tasks[0].commands[0][3], ADMIN.username);
    const compose = readFileSync(path.join(dir, "compose.argv"), "utf8");
    assert.match(compose, /^-p kn-gate-split --profile oidf up -d --no-deps --wait --wait-timeout 5 oidf-mongo oidf-server oidf-nginx oidf-front$/m);
    assert.match(compose, /^-p kn-gate-split --profile oidf rm -f -s -v oidf-mongo oidf-server oidf-nginx oidf-front$/m, "the suite is removed on exit");
  });

  test("split: the twin is the stack's kn-identity and kn-edge with the https issuer base, removed on exit (spec D2)", async () => {
    const { dir, origin } = await probeWithOrigin();
    const compose = readFileSync(path.join(dir, "compose.argv"), "utf8").trim().split("\n");
    const runs = compose.filter((line) => line.includes(" run "));
    const id = `${RUNNER_CONTAINER}-oidf-identity`;
    const op = `${RUNNER_CONTAINER}-oidf-op`;
    assert.deepEqual(runs, [
      `-p kn-gate-split run -d --no-deps --name ${id} -e KELTA_AUTH_ISSUER_URI=${origin} kn-identity`,
      `-p kn-gate-split run -d --no-deps --name ${op} -e KELTA_AUTH_ISSUER_URI=${origin} -e KN_EDGE_PUBLIC_SCHEME=https -e KN_IDENTITY_URL=http://${id}:8080 -e KN_IDENTITY_INTERNAL_URL=http://${id}:8081 kn-edge`,
    ]);
    assert.ok(compose.indexOf(runs[1]) < compose.findIndex((line) => line.includes(" up ")), "the twin starts before the suite");
    assert.ok(!runs.some((line) => line.includes("--use-aliases")), "the twin takes none of the stack's names");
    const docker = readFileSync(path.join(dir, "docker.argv"), "utf8");
    for (const name of [id, op]) {
      assert.match(docker, new RegExp(`^rm -f -v ${name}$`, "m"), `${name} is removed on exit`);
      assert.ok(readdirSync(path.join(dir, "out")).includes(`${name}.log`), `${name}'s log is kept`);
    }
  });

  test("all-in-one: the twin is one kn with the https issuer base", async () => {
    const { dir, origin } = await probeWithOrigin(passingPlans(), { opServices: "kn" });
    const runs = readFileSync(path.join(dir, "compose.argv"), "utf8").split("\n").filter((line) => line.includes(" run "));
    assert.deepEqual(runs, [
      `-p kn-gate-split run -d --no-deps --name ${RUNNER_CONTAINER}-oidf-op -e KELTA_AUTH_ISSUER_URI=${origin} -e KN_EDGE_PUBLIC_SCHEME=https kn`,
    ]);
  });

  test("a twin that does not start prints FAIL and the suite never starts", async () => {
    const { dir, stdout, code } = await probe(passingPlans(), { runFails: true });
    assert.equal(code, 1);
    assert.match(stdout, /^FAIL {3}suite › oidf-identity: no such service: kn-identity$/m);
    assert.ok(!readFileSync(path.join(dir, "compose.argv"), "utf8").includes(" up "), "the suite never starts");
  });

  test("a discovery that names another issuer prints FAIL and no plan runs", async () => {
    const { dir, stdout, code } = await probe(passingPlans(), { named: "http://localhost:8080/auth/tenant-a" });
    assert.equal(code, 1);
    assert.match(stdout, /^FAIL {3}suite › the issuer: discovery names http:\/\/localhost:8080\/auth\/tenant-a, not http:\/\/127\.0\.0\.1:\d+\/tenant-a$/m);
    assert.ok(!existsSync(path.join(dir, "runner.argv")), "no plan ran");
  });

  test("an https issuer needs the front's CA", async () => {
    const result = await run("bash", [PROBE], {
      env: {
        PATH: process.env.PATH, COMPOSE: "compose", OIDF_ISSUER: "https://op.conformance.test/auth/tenant-a",
        OIDF_OP_SERVICES: "kn", KN_GATE_RUNNER_CONTAINER: RUNNER_CONTAINER, OIDF_USERNAME: ADMIN.username,
        OIDF_PASSWORD: ADMIN.password, OIDF_CLIENT_1_ID: CLIENTS.id1, OIDF_CLIENT_1_SECRET: CLIENTS.secret1,
        OIDF_CLIENT_2_ID: CLIENTS.id2, OIDF_CLIENT_2_SECRET: CLIENTS.secret2,
      },
    }).then((r) => ({ ...r, code: 0 }), (error) => ({ stderr: error.stderr ?? "", code: error.code }));
    assert.equal(result.code, 2);
    assert.match(result.stderr, /set OIDF_OP_CA/);
  });

  test("the kept summaries and logs hold no secret", async () => {
    const { dir } = await probe();
    const out = path.join(dir, "out");
    const files = readdirSync(out);
    for (const kind of ["basic", "logout", "config"]) assert.ok(files.includes(`${kind}-summary.json`), `${kind}-summary.json is kept`);
    for (const file of files) {
      const text = readFileSync(path.join(out, file), "utf8");
      for (const value of [CLIENTS.secret1, CLIENTS.secret2, ADMIN.password]) assert.ok(!text.includes(value), `${file} holds no secret`);
    }
    assert.ok(!existsSync(path.join(out, "plan.json")), "the plan configuration is never kept");
  });

  const broken = [
    ["a FAILURE", (p) => { p.basic[0] = mod("oidcc-server", "FAILED", [{ result: "FAILURE", src: "CheckForSubjectInIdToken", msg: "no sub" }]); }, /^FAIL {3}basic › oidcc-server: 1 FAILURE condition\(s\); FAILED$/m],
    ["an unaccepted WARNING", (p) => { p.basic[3] = mod("oidcc-scope-profile", "WARNING", [{ ...accepted, missing_items: ["email"] }]); }, /^FAIL {3}basic › oidcc-scope-profile: 1 WARNING condition\(s\) not accepted; WARNING$/m],
    ["an unexpected skip", (p) => { p.logout[4] = mod(p.logout[4].name, "SKIPPED"); }, /^FAIL {3}logout › oidcc-rp-initiated-logout-module-04: SKIPPED, not in expected-skips\.json$/m],
    ["a module that never ran", (p) => { p.logout[0] = mod("oidcc-rp-initiated-logout", "PASSED", [], { instances: false }); }, /^FAIL {3}logout › oidcc-rp-initiated-logout: never ran$/m],
    ["a module that did not finish", (p) => { p.basic[5] = mod(p.basic[5].name, "PASSED", [], { status: "INTERRUPTED" }); }, /^FAIL {3}basic › oidcc-basic-module-05: status INTERRUPTED$/m],
    ["a config module that is not PASSED", (p) => { p.config[0] = mod("oidcc-discovery-endpoint-verification", "REVIEW"); }, /^FAIL {3}config › oidcc-discovery-endpoint-verification: REVIEW$/m],
  ];
  for (const [name, change, line] of broken) {
    test(`${name} prints FAIL and the probe fails`, async () => {
      const plans = passingPlans();
      change(plans);
      const { stdout, code } = await probe(plans);
      assert.equal(code, 1, stdout);
      assert.match(stdout, line);
      assert.equal(lines(stdout, "FAIL").length, 1, stdout);
      assert.equal(lines(stdout, "PASS").length, 42, "every other module still prints its line");
    });
  }

  test("a plan that does not start prints FAIL; the other plans still run", async () => {
    const { stdout, code } = await probe(passingPlans(), { noStart: "logout" });
    assert.equal(code, 1);
    assert.match(stdout, /^FAIL {3}logout › the plan: did not start \(runner exit 1\)$/m);
    assert.equal(lines(stdout, "PASS").length, 32);
  });

  test("a suite container that runs another image prints FAIL and no plan runs", async () => {
    const other = pins.SUITE_SERVER_IMAGE.replace(/@sha256:[0-9a-f]{64}$/, `@sha256:${"0".repeat(64)}`);
    const { dir, stdout, code } = await probe(passingPlans(), { images: { "oidf-server": other } });
    assert.equal(code, 1);
    assert.match(stdout, new RegExp(`^FAIL {3}suite › oidf-server: runs ${other.replace(/[.[\]]/g, "\\$&")}, not pins\\.env's `, "m"));
    assert.equal(lines(stdout, "PASS").length, 0);
    assert.ok(!existsSync(path.join(dir, "runner.argv")), "no plan ran");
  });

  test("a suite that does not start prints FAIL", async () => {
    const { stdout, code } = await probe(passingPlans(), { upFails: true });
    assert.equal(code, 1);
    assert.match(stdout, /^FAIL {3}suite › start: no such container: kn-gate-runner$/m);
  });
});

describe("the OIDF suite's pins (spec p5/23 C8)", () => {
  test("compose/oidf.yaml runs pins.env's images (the front: the suite's nginx) in the runner's network namespace, only in profile oidf", () => {
    const doc = YAML.parse(readFileSync(path.join(REPO_ROOT, "compose", "oidf.yaml"), "utf8"), { merge: true });
    assert.equal(doc["x-kn-phase"], 5);
    assert.deepEqual(Object.keys(doc.services).sort(), Object.keys(PIN).sort());
    for (const [svc, variable] of Object.entries(PIN)) {
      const service = doc.services[svc];
      assert.equal(service.image, pins[variable], `${svc} runs pins.env's ${variable}`);
      assert.deepEqual(service.profiles, ["oidf"]);
      assert.match(service.network_mode, /^container:\$\{KN_GATE_RUNNER_CONTAINER:\?/);
      assert.equal(service.ports, undefined, `${svc} publishes no port`);
      assert.equal(service.build, undefined, `${svc} builds nothing`);
    }
  });

  test("oidf-requirements.txt pins pins.env's RUNNER_PACKAGES, every line by hash", () => {
    const text = readFileSync(path.join(REPO_ROOT, "acceptance", "gate", "oidf-requirements.txt"), "utf8");
    const reqs = text.split("\n").filter((line) => line && !line.startsWith("#"));
    for (const line of reqs) assert.match(line, /^[a-z0-9-]+==\S+ --hash=sha256:[0-9a-f]{64}$/);
    const pinned = new Set(reqs.map((line) => line.split(" ")[0]));
    for (const wanted of pins.RUNNER_PACKAGES.split(/\s+/)) assert.ok(pinned.has(wanted), `${wanted} is pinned`);
  });
});
