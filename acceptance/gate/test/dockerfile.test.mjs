// The runner image (kn-dev spec p1/12 R22): Chromium only from the pinned Playwright image.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import YAML from "yaml";
import { GATE_DIR, loadList, REPO_ROOT } from "../lib/list.mjs";

const dockerfile = readFileSync(path.join(GATE_DIR, "Dockerfile"), "utf-8");
// Every committed gate list's suites (spec p3/16 C2): a new phase's list needs no edit here.
const committedSuites = () =>
  readdirSync(GATE_DIR)
    .filter((name) => /^p[1-9][0-9]*\.yaml$/.test(name))
    .flatMap((name) => loadList(path.join(GATE_DIR, name)).list.suites);
const code = dockerfile
  .split("\n")
  .filter((line) => !line.trim().startsWith("#"))
  .join("\n");

describe("the runner Dockerfile", () => {
  test("starts FROM the Playwright image pinned by digest", () => {
    const arg = code.match(/^ARG PLAYWRIGHT_IMAGE=(\S+)$/m);
    assert.ok(arg, "an ARG PLAYWRIGHT_IMAGE default");
    assert.match(arg[1], /^mcr\.microsoft\.com\/playwright:v\d+\.\d+\.\d+-noble@sha256:[0-9a-f]{64}$/);
    const froms = [...code.matchAll(/^FROM (\S+)/gm)].map((m) => m[1]);
    assert.equal(froms.at(-1), "${PLAYWRIGHT_IMAGE}");
    for (const from of froms.slice(0, -1)) assert.match(from, /@sha256:[0-9a-f]{64}$/, `${from} is pinned by digest`);
  });

  // CI builds the image with this default (acceptance.yml "gate runner image"); gate.sh passes
  // distribution.yaml's gate.playwright. They must be one image, or CI proves a different build.
  test("its Playwright default is distribution.yaml's gate.playwright", () => {
    const arg = code.match(/^ARG PLAYWRIGHT_IMAGE=(\S+)$/m)[1];
    const dist = YAML.parse(readFileSync(path.join(REPO_ROOT, "distribution.yaml"), "utf-8"));
    assert.equal(arg, dist.gate.playwright);
  });

  test("installs the tools the probe scripts need", () => {
    const apt = code.match(/apt-get install -y --no-install-recommends ([^\\\n]+)/)[1].trim().split(/\s+/);
    for (const tool of ["postgresql-client", "jq", "curl", "openssl", "apache2-utils", "python3"]) assert.ok(apt.includes(tool), `${tool} is installed`);
    assert.match(code, /^COPY --from=docker-cli \/usr\/local\/bin\/docker /m);
    assert.match(code, /^COPY --from=compose \/docker-compose \/usr\/local\/lib\/docker\/cli-plugins\/docker-compose$/m);
  });

  test("never downloads a browser", () => {
    assert.doesNotMatch(code, /playwright\s+install|PLAYWRIGHT_BROWSERS_PATH|install-deps/);
  });

  test("its Playwright version is the one of every suite's @playwright/test", () => {
    const version = code.match(/playwright:v(\d+\.\d+\.\d+)-noble/)[1];
    const suites = committedSuites();
    for (const dir of new Set(suites.filter((s) => !s.probes).map((s) => s.dir))) {
      const pkg = JSON.parse(readFileSync(path.join(REPO_ROOT, dir, "package.json"), "utf-8"));
      const wanted = pkg.devDependencies?.["@playwright/test"] ?? pkg.dependencies?.["@playwright/test"];
      assert.equal(wanted, version, `${dir}/package.json pins @playwright/test ${wanted}`);
    }
  });

  test("every COPY from the context is in the context (Dockerfile.dockerignore)", () => {
    // The ignore file excludes everything (`*`) and lists what the runner may see; a COPY of a
    // path it leaves out fails only on the build ("not found").
    const ignore = readFileSync(path.join(GATE_DIR, "Dockerfile.dockerignore"), "utf-8").split("\n");
    const kept = new Set(ignore.filter((line) => line.startsWith("!")).map((line) => line.slice(1).trim()));
    const copies = [...code.matchAll(/^COPY (?!--)(.+)$/gm)].map((m) => m[1].trim().split(/\s+/).slice(0, -1));
    for (const source of copies.flat()) {
      const parts = source.replace(/\/$/, "").split("/");
      const covered = parts.some((_, i) => kept.has(parts.slice(0, i + 1).join("/")));
      assert.ok(covered, `${source} is listed in Dockerfile.dockerignore`);
    }
  });

  test("the image holds the tree files the org-tree tagging sweep reads (spec p9/04 R4, R6)", () => {
    const spec = readFileSync(path.join(GATE_DIR, "..", "org-tree", "tests", "tagging.spec.ts"), "utf-8");
    const hashed = readFileSync(path.join(GATE_DIR, "..", "..", "scripts", "gate.sh"), "utf-8");
    const inputs = hashed.match(/tool_inputs=\(([^)]*)\)/s)[1].split(/\s+/);
    const read = [...spec.matchAll(/'kn-protocol', ([^)]*)\)/g)].map((m) =>
      ["kn-protocol", ...[...m[1].matchAll(/'([^']+)'/g)].map((part) => part[1])].join("/"),
    );
    assert.equal(read.length, 2, `the files the sweep reads: ${read}`);
    for (const file of read) {
      const dir = `${path.posix.dirname(file)}/`;
      assert.ok(code.split("\n").includes(`COPY ${file} ${dir}`), `the Dockerfile copies ${file}`);
      assert.ok(inputs.includes(file), `gate.sh hashes ${file}`);
    }
  });

  test("the image installs every suite a list names", () => {
    const suites = committedSuites();
    const installed = code.match(/^RUN for suite in ([^;]+); do/m)[1].trim().split(/\s+/);
    assert.ok(suites.some((s) => s.dir === "acceptance/automation"), "p3.yaml's automation suite is read");
    for (const dir of new Set(suites.filter((s) => !s.probes).map((s) => s.dir))) assert.ok(installed.includes(dir), `${dir} is installed`);
    assert.ok(installed.includes("acceptance/gate"));
    for (const dir of installed) assert.match(code, new RegExp(`^COPY ${dir}/package\\.json ${dir}/package-lock\\.json ${dir}/$`, "m"));
  });
});

test('installed Node transport uses locked runner tooling, never a baked application archive', () => {
  assert.match(code, /python3 -m venv \/opt\/kn-gate-python/);
  assert.match(code, /--require-hashes -r scripts\/requirements-distribution.txt/);
  for (const module of ['distribution.py', 'oci_verify.py', 'node_sdk_probe.py', 'node_sdk_bundle.py']) assert(code.includes(module));
  assert(!/^COPY.*sdk-node\.tgz/m.test(code));
  const host=readFileSync(path.join(REPO_ROOT,'scripts/gate.sh'),'utf8');
  assert(host.includes('tool_inputs='));
  assert(host.includes('scripts/node_sdk_bundle.py'));
  assert.match(host,/node_sdk_bundle\.py" --distribution "\$DIST" --output "\$stage\/sdk-node"/);
  assert(host.includes('KN_NODE_SDK_PREPARED=/run/kn-gate/sdk-node'));
  // `docker cp` cannot reach the runner's tmpfs: the probe would find nothing there.
  assert(!/docker cp [^\n]*\/run\/kn-gate/.test(host));
});
