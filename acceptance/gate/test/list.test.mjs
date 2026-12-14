// The gate list's validator (schema/gate-list.schema.json plus listProblems): kn-dev spec p1/12
// R1 (every exclusion names its reason), R8 (KN_SLICES never set), and the plan gate.sh runs.
import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, test } from "node:test";
import YAML from "yaml";
import { exclusionFor, GATE_DIR, listProblems, loadList, patternOf, planOf, REPO_ROOT } from "../lib/list.mjs";
import { ROOT } from "./helpers.mjs";

const fixture = () => YAML.parse(readFileSync(path.join(ROOT, "gate.yaml"), "utf-8"));
const problems = (change) => {
  const list = fixture();
  change(list);
  return listProblems(list, ROOT).join("\n");
};

describe("the gate list", () => {
  test("p1.yaml is valid", () => {
    assert.deepEqual(listProblems(loadList(path.join(GATE_DIR, "p1.yaml")).list, REPO_ROOT), []);
  });

  test("every committed list validates at its own phase", () => {
    const lists = readdirSync(GATE_DIR).filter((name) => /^p[1-9][0-9]*\.yaml$/.test(name));
    assert.ok(lists.includes("p3.yaml"), lists.join(", "));
    for (const name of lists) {
      const { list } = loadList(path.join(GATE_DIR, name));
      assert.equal(`p${list.phase}.yaml`, name);
      assert.equal(list.env.KN_PHASE, String(list.phase), name);
    }
    // Spec p9/14 C1: the Phase 9 list passes every check of the list itself.
    assert.deepEqual(listProblems(loadList(path.join(GATE_DIR, "p9.yaml")).list, REPO_ROOT), []);
  });

  test("a p9 exclusion without status: proposed is refused until approved", () => {
    const whole = (exclusion) => problems((l) => {
      l.wholePhase = true;
      l.exclude = l.exclude.map((e) => ({ ...e, status: "proposed" }));
      l.exclude[0] = { ...l.exclude[0], status: undefined, ...exclusion };
      if (l.exclude[0].status === undefined) delete l.exclude[0].status;
    });
    assert.match(whole({ status: undefined }), /exclude\[0\]: a wholePhase list's exclusion states its status: proposed until Craig approves it/);
    assert.equal(whole({ status: "proposed" }), "");
    assert.match(whole({ status: "accepted" }), /names the date Craig approved it \(approved\)/);
    assert.equal(whole({ status: "accepted", approved: "2026-12-14" }), "");
    assert.match(whole({ status: "proposed", approved: "2026-12-14" }), /approved/);
    // A list that is not wholePhase keeps its rules.
    assert.equal(problems((l) => delete l.exclude[0].status), "");
  });

  test("every kn-org-tree entry's timeout is under the gate token's lifetime", () => {
    // Spec p9/14 R7, C15: ADMIN_TOKEN and the cases' sign-ins come from the gate token client, whose
    // accessTokenTtlSeconds fixtures.sh sets; an entry that outlives them fails on expired tokens.
    const fixtures = readFileSync(path.join(GATE_DIR, "fixtures.sh"), "utf-8");
    const ttl = Number(/clientId: env\.TOKENS, name: "Gate runner tokens", accessTokenTtlSeconds: (\d+)/.exec(fixtures)?.[1]);
    assert.equal(ttl, 7200);
    const { list } = loadList(path.join(GATE_DIR, "p9.yaml"));
    const entries = list.suites.filter((s) => s.fixture === "kn-org-tree");
    assert.equal(entries.length, 9);
    for (const entry of entries) assert.ok(entry.timeout < ttl, `${entry.id}: timeout ${entry.timeout} reaches the token's ${ttl} s`);
  });

  test("timeouts.run is required and positive", () => {
    const write = (change) => {
      const list = fixture();
      change(list);
      const file = path.join(mkdtempSync(path.join(tmpdir(), "kn-gate-list-")), "gate.yaml");
      writeFileSync(file, YAML.stringify(list));
      return () => loadList(file, ROOT);
    };
    assert.equal(write(() => {})().list.timeouts.run, 30);
    assert.throws(write((l) => delete l.timeouts.run), /timeouts must have required property 'run'/);
    assert.match(problems((l) => (l.timeouts.run = 0)), /\/timeouts\/run must be >= 1/);
    assert.match(problems((l) => (l.timeouts.run = "270")), /\/timeouts\/run must be integer/);
  });

  test("p1.yaml's suites run in the spec's order, the lifecycle probe last", () => {
    const { list } = loadList(path.join(GATE_DIR, "p1.yaml"));
    assert.deepEqual(
      list.suites.map((s) => s.id),
      ["kn-api", "kn-edge", "kn-identity", "kn-identity-direct-login-off", "kn-platform", "kn-ui", "kn-probes", "settings-propagation", "edge-lifecycle"],
    );
  });

  test("the fixture list is valid", () => {
    assert.equal(problems(() => {}), "");
  });

  test("the gate and every suite use the selected phase", () => {
    assert.match(problems((l) => (l.phase = 2)), /env.KN_PHASE must match/);
    assert.match(problems((l) => (l.suites[0].env = { KN_PHASE: "2" })), /suite demo: KN_PHASE must match/);
    assert.equal(problems((l) => { l.phase = 2; l.env.KN_PHASE = "2"; }), "");
  });

  test("an exclusion without a reason is refused", () => {
    assert.match(problems((l) => delete l.exclude[0].why), /\/exclude\/0 must have required property 'why'/);
    assert.match(problems((l) => (l.exclude[0].why = "")), /\/exclude\/0\/why must NOT have fewer than 10 characters/);
  });

  test("KN_SLICES is refused in the list's and a suite's env (R8)", () => {
    assert.match(problems((l) => (l.env.KN_SLICES = "01,02")), /\/env/);
    assert.match(problems((l) => (l.suites[0].env = { KN_SLICES: "10" })), /\/suites\/0/);
  });

  test("an unknown topology or field is refused", () => {
    assert.match(problems((l) => (l.exclude[1].topologies = ["hybrid"])), /must be equal to one of the allowed values/);
    assert.match(problems((l) => (l.suites[0].retries = 1)), /\/suites\/0/);
  });

  test("a Playwright suite needs its case count and timeout", () => {
    assert.match(problems((l) => delete l.suites[0].cases), /\/suites\/0/);
    assert.match(problems((l) => delete l.suites[0].timeout), /\/suites\/0/);
  });

  test("a suite that skips a topology needs an exclusion that says why", () => {
    assert.match(
      problems((l) => l.exclude.splice(1, 1)),
      /suite split-only: it does not run on all-in-one; an exclusion of kn\/probes\/split\.sh › \* on all-in-one must say why/,
    );
  });

  test("a missing folder, config or probe script is refused", () => {
    assert.match(problems((l) => (l.suites[0].dir = "kn/nowhere")), /suite demo: no folder kn\/nowhere/);
    assert.match(problems((l) => (l.suites[2].probes = { "gone.sh": 1 })), /kn\/probes\/gone\.sh is missing or not executable/);
  });

  test("a suite id used twice is refused", () => {
    assert.match(problems((l) => (l.suites[1].id = "demo")), /suite demo: the id is used twice/);
  });
});

describe("exclusion patterns", () => {
  test("'*' matches any text, ' › ' included; the rest is literal", () => {
    const pattern = patternOf("acceptance/ui/tests/shell/security.spec.ts › * › sign-in works (here)");
    assert.equal(pattern.test("acceptance/ui/tests/shell/security.spec.ts › Shell › Headers › sign-in works (here)"), true);
    assert.equal(pattern.test("acceptance/ui/tests/shell/security.spec.ts › Shell › sign-in works (here) too"), false);
    assert.equal(patternOf("api/tests/edge/pat.spec.ts › *").test("api/tests/edge/pat.spec.ts › personal access tokens › a PAT"), true);
    assert.equal(patternOf("api/tests/edge/pat.spec.ts › *").test("api/tests/edge/jwt.spec.ts › x"), false);
  });

  test("an exclusion with topologies applies only on them", () => {
    const list = fixture();
    assert.equal(exclusionFor(list, "kn/probes/split.sh › only case", "all-in-one")?.why, "needs a split-only service");
    assert.equal(exclusionFor(list, "kn/probes/split.sh › only case", "split"), null);
  });
});

describe("plan", () => {
  test("merges the env, passes --retries=0 and --grep, and keeps the order", () => {
    const steps = planOf(fixture(), "split");
    assert.deepEqual(steps.map((s) => s.id), ["demo", "contract", "probes", "split-only"]);
    assert.deepEqual(steps[1], {
      id: "contract",
      kind: "playwright",
      dir: "api",
      env: { KN_PHASE: "1", E2E_STACK: "kelta-next" },
      args: ["--retries=0", "--grep=@contract"],
      cases: 2,
      timeout: 60,
    });
    assert.deepEqual(steps[2].scripts, [{ script: "check.sh", pass: 2, timeout: 60 }]);
  });

  test("passes --grep-invert for the cases another entry runs in a pass of its own", () => {
    const { list } = loadList(path.join(GATE_DIR, "p1.yaml"));
    const steps = planOf(list, "split");
    const identity = steps.find((s) => s.id === "kn-identity");
    const off = steps.find((s) => s.id === "kn-identity-direct-login-off");
    assert.deepEqual(identity.args, ["--retries=0", "--grep-invert=@direct-login-off"]);
    assert.deepEqual(off.args, ["--retries=0", "--grep=@direct-login-off"]);
    assert.equal(off.dir, identity.dir);
  });

  test("drops a suite on a topology it does not run on", () => {
    assert.deepEqual(planOf(fixture(), "all-in-one").map((s) => s.id), ["demo", "contract", "probes"]);
  });

  test("refuses a topology the list does not run", () => {
    assert.throws(() => planOf(fixture(), "hybrid"), /topology hybrid is not in the list/);
  });
});
