import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  cpSync,
  readFileSync,
  writeFileSync,
  rmSync,
  mkdirSync,
  symlinkSync,
} from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import YAML from "yaml";
import {
  fixtureList,
  FIXTURES,
  ROOT,
  runDir,
  readJsonIn,
  editJson,
  tempDir,
} from "./helpers.mjs";
import {
  loadMilestone,
  milestoneDiscovery,
  checkDiscovery,
  resolveMilestone,
  judgeMilestone,
  mergeMilestone,
  sealMilestone,
  executionReceipt,
} from "../lib/milestone.mjs";
import { listProblems, REPO_ROOT, GATE_DIR } from "../lib/list.mjs";
const cli = path.join(GATE_DIR, "verdict.mjs");
const hash = (text) => createHash("sha256").update(text).digest("hex");
function tagReport(report, suite) {
  const walk = (node) => {
    for (const spec of node.specs ?? []) {
      const tag =
        suite === "demo"
          ? {
              "sign in": "p2-04",
              "top level": "p2-07",
              first: "p2-14",
              second: "p2-15",
            }[spec.title]
          : suite === "contract"
            ? "p2-16"
            : undefined;
      if (tag) spec.tags = [...(spec.tags ?? []), tag];
      if (suite === "demo" && spec.title === "sign in")
        spec.tags.push(
          "p2-01",
          "p2-02",
          "p2-03",
          "p2-05",
          "p2-06",
          "p2-08",
          "p2-09",
          "p2-09a",
          "p2-10",
          "p2-13",
          "p2-16",
          "p2-40",
        );
    }
    for (const child of node.suites ?? []) walk(child);
  };
  walk(report);
  return report;
}
function milestoneRunDir(meta = {}) {
  const dir = runDir(meta);
  for (const suite of ["demo", "contract"])
    for (const file of ["list.json", "results.json"])
      editJson(dir, `${suite}/${file}`, (report) => {
        tagReport(report, suite);
      });
  return dir;
}
function fixture(change = () => {}, runs = 1) {
  const root = tempDir();
  cpSync(ROOT, root, { recursive: true });
  const selection = structuredClone(fixtureList().list);
  selection.phase = 2;
  selection.env = { KN_PHASE: "2", CI: "1" };
  const milestone = {
    name: "implemented-platform-cohort",
    slices: [
      "p2-01",
      "p2-02",
      "p2-03",
      "p2-04",
      "p2-05",
      "p2-06",
      "p2-07",
      "p2-08",
      "p2-09",
      "p2-09a",
      "p2-10",
      "p2-13",
      "p2-14",
      "p2-15",
      "p2-16",
      "p2-40",
    ],
    notCovered: ["Other Phase2 jobs"],
    runsPerTopology: runs,
    discovery: {
      file: "implemented-platform-cohort.cases.json",
      sha256: "0".repeat(64),
    },
  };
  const manifestDir = path.join(root, "acceptance/milestones");
  mkdirSync(manifestDir, { recursive: true });
  const file = path.join(manifestDir, "implemented-platform-cohort.yaml");
  change(selection);
  writeFileSync(file, YAML.stringify({ milestone, selection }));
  let loaded = loadMilestone(file, root, { requireDiscovery: false });
  const discovery = milestoneDiscovery(loaded, root, (_root, suite) =>
    tagReport(
      JSON.parse(
        readFileSync(path.join(FIXTURES, "run-split-1", suite.id, "list.json")),
      ),
      suite.id,
    ),
  );
  const bytes = JSON.stringify(discovery, null, 2) + "\n";
  writeFileSync(path.join(manifestDir, milestone.discovery.file), bytes);
  milestone.discovery.sha256 = hash(bytes);
  writeFileSync(file, YAML.stringify({ milestone, selection }));
  loaded = loadMilestone(file, root);
  return {
    root,
    file,
    loaded,
    close() {
      rmSync(root, { recursive: true, force: true });
    },
  };
}
function judge(f, change = () => {}, topology = "split", run = 1) {
  const dir = milestoneRunDir({ topology, run });
  try {
    change(dir);
    resolveMilestone(f.loaded, dir);
    judgeMilestone(f.loaded, dir);
    return sealMilestone(
      f.loaded,
      dir,
      executionReceipt(f.loaded, dir, {
        fixtures: true,
        digests: true,
        secretScan: true,
        cleanup: true,
      }),
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
test("official default CLI rejects milestone manifests and results without producing gate output", () => {
  const f = fixture();
  const dir = tempDir();
  try {
    const validation = spawnSync(
      process.execPath,
      [cli, "validate", "--list", f.file, "--root", f.root],
      { encoding: "utf8" },
    );
    assert.equal(validation.status, 2);
    const result = path.join(dir, "milestone-run.json");
    writeFileSync(result, JSON.stringify(judge(f)));
    const merged = spawnSync(
      process.execPath,
      [cli, "merge", "--out", path.join(dir, "gate.json"), result],
      { encoding: "utf8" },
    );
    assert.equal(merged.status, 2);
    assert.match(merged.stderr, /neither a run verdict nor a gate/);
    assert.throws(() => readFileSync(path.join(dir, "gate.json")));
  } finally {
    f.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
test("milestone writes only its own run kind and binds both topology reports to one cohort", () => {
  const f = fixture();
  try {
    const split = judge(f),
      all = judge(f, () => {}, "all-in-one");
    assert.equal(split.kind, "milestone-run");
    assert.equal(split.passed, true);
    const merged = mergeMilestone(f.loaded, [split, all]);
    assert.equal(merged.kind, "milestone");
    assert.equal(merged.passed, true);
    assert.equal(mergeMilestone(f.loaded, [split]).passed, false);
    assert.throws(() => mergeMilestone(f.loaded, [split, split]), /duplicate/);
    assert.throws(
      () =>
        mergeMilestone(f.loaded, [
          split,
          { ...all, list: { ...all.list, sha256: "f".repeat(64) } },
        ]),
      /binding/,
    );
    const anotherCohort = judge(
      f,
      (dir) =>
        editJson(dir, "meta.json", (meta) => {
          meta.distribution.sha256 = "b".repeat(64);
        }),
      "all-in-one",
    );
    assert.throws(
      () => mergeMilestone(f.loaded, [split, anotherCohort]),
      /cohort/,
    );
  } finally {
    f.close();
  }
});
test("frozen discovery fails on changed identity, scope, duplicates or count despite equal suite counts", () => {
  const f = fixture();
  try {
    const changed = structuredClone(f.loaded.discovery);
    changed.suites[0].cases[0].title = "different";
    assert.throws(() => checkDiscovery(f.loaded, changed), /identities/);
    const scope = structuredClone(f.loaded.discovery);
    scope.suites[0].cases[0].tags = ["p2-17"];
    assert.throws(() => checkDiscovery(f.loaded, scope), /scope/);
    const missing = structuredClone(f.loaded.discovery);
    missing.suites[0].cases.pop();
    assert.throws(() => checkDiscovery(f.loaded, missing), /count/);
    const duplicate = structuredClone(f.loaded.discovery);
    duplicate.suites[0].cases[1] = duplicate.suites[0].cases[0];
    assert.throws(() => checkDiscovery(f.loaded, duplicate), /duplicate/);
    assert.throws(
      () =>
        judge(f, (dir) =>
          editJson(dir, "demo/results.json", (report) => {
            report.suites[0].specs[0].tags = ["p2-18"];
          }),
        ),
      /scope/,
    );
    assert.throws(
      () =>
        judge(f, (dir) =>
          editJson(dir, "demo/list.json", (report) => {
            report.suites[0].specs[0].title = "renamed";
          }),
        ),
      /identities/,
    );
  } finally {
    f.close();
  }
});
test("selected retries/skips remain failures and hidden eligibility or duplicate probes cannot pass", () => {
  const f = fixture();
  try {
    const failed = judge(f, (dir) =>
      editJson(dir, "demo/results.json", (report) => {
        const t = report.suites[0].specs[0].tests[0];
        t.results.push({ ...t.results[0], retry: 1 });
      }),
    );
    assert.equal(failed.passed, false);
    const good = judge(f);
    const hidden = structuredClone(good);
    hidden.cases.find((c) => c.gate).gate = false;
    assert.throws(() => mergeMilestone(f.loaded, [hidden]), /eligibility/);
    assert.throws(
      () =>
        judge(f, (dir) =>
          writeFileSync(
            path.join(dir, "probes/check.sh.out"),
            "PASS   first case\nPASS   first case\nPASS   a proxy case\n",
          ),
        ),
      /duplicate/,
    );
  } finally {
    f.close();
  }
});
test("safe relative files/config selectors work and symlink escapes or traversal fail validation", () => {
  const root = tempDir();
  try {
    cpSync(ROOT, root, { recursive: true });
    const list = structuredClone(fixtureList().list);
    mkdirSync(path.join(root, "kn/demo/tests"), { recursive: true });
    writeFileSync(path.join(root, "kn/demo/tests/selected.spec.ts"), "");
    writeFileSync(path.join(root, "kn/demo/playwright.runtime.config.ts"), "");
    list.suites[0].files = ["tests/selected.spec.ts"];
    list.suites[0].config = "playwright.runtime.config.ts";
    assert.deepEqual(listProblems(list, root), []);
    list.suites[0].files = ["../escape.spec.ts"];
    assert(listProblems(list, root).length);
    list.suites[0].files = ["tests/selected.spec.ts"];
    rmSync(path.join(root, "kn/demo/tests/selected.spec.ts"));
    symlinkSync(
      path.join(root, "gate.yaml"),
      path.join(root, "kn/demo/tests/selected.spec.ts"),
    );
    assert(listProblems(list, root).some((p) => p.includes("escapes")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("topology-limited Playwright suites compare against the matching frozen projection", () => {
  const f = fixture((list) => {
    list.suites.find((s) => s.id === "contract").topologies = ["split"];
    list.exclude.push({
      case: "api/tests › *",
      why: "split-only fixture coverage",
      topologies: ["all-in-one"],
    });
  });
  try {
    const all = judge(
      f,
      (dir) => {
        rmSync(path.join(dir, "contract"), { recursive: true, force: true });
      },
      "all-in-one",
    );
    assert.equal(all.passed, true);
    assert(!all.cases.some((c) => c.suite === "contract"));
    assert.equal(judge(f).passed, true);
  } finally {
    f.close();
  }
});
test("official CLI refuses milestone-cases even if the resolved list hash is relabelled", () => {
  const dir = milestoneRunDir();
  const f = fixture();
  try {
    resolveMilestone(f.loaded, dir);
    editJson(dir, "cases.json", (c) => {
      c.list.sha256 = fixtureList().sha256;
    });
    const verdict = spawnSync(
      process.execPath,
      [
        cli,
        "verdict",
        "--list",
        path.join(ROOT, "gate.yaml"),
        "--root",
        ROOT,
        "--run-dir",
        dir,
      ],
      { encoding: "utf8" },
    );
    assert.equal(verdict.status, 2);
    assert.match(verdict.stderr, /not this run/);
  } finally {
    f.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("milestone scope, workflow-attempt and frozen hash cannot be relabelled", () => {
  const f = fixture();
  try {
    const result = judge(f);
    assert.throws(
      () =>
        mergeMilestone(f.loaded, [
          {
            ...result,
            milestone: { ...result.milestone, name: "other-scope" },
          },
        ]),
      /not this milestone/,
    );
    assert.throws(
      () =>
        mergeMilestone(f.loaded, [
          { ...result, workflow: { ...result.workflow, attempt: 2 } },
        ]),
      /binding/,
    );
    const snapshot = path.join(
      path.dirname(f.file),
      f.loaded.milestone.discovery.file,
    );
    writeFileSync(snapshot, readFileSync(snapshot, "utf8") + "\n");
    assert.throws(() => loadMilestone(f.file, f.root), /hash differs/);
  } finally {
    f.close();
  }
});

test("manual workflow and host opt-in preserve the official namespace and security boundaries", () => {
  const workflow = YAML.parse(
    readFileSync(
      path.join(REPO_ROOT, ".github/workflows/milestone.yml"),
      "utf8",
    ),
  );
  assert.deepEqual(Object.keys(workflow.on), ["workflow_dispatch"]);
  assert.equal(workflow.env.KN_GATE_PHASE, "2");
  assert.equal(workflow.env.KN_GATE_MILESTONE, "implemented-platform-cohort");
  assert.deepEqual(workflow.permissions, {
    contents: "read",
    packages: "read",
  });
  for (const job of Object.values(workflow.jobs)) {
    const boundary = job.steps[0];
    assert.match(boundary.run, /GITHUB_REF.*refs\/heads\/main/);
    assert.match(boundary.run, /GITHUB_RUN_ATTEMPT.*1/);
    for (const step of job.steps.filter((s) => s.uses))
      assert.match(step.uses, /@[0-9a-f]{40}(?:$| )/);
    for (const step of job.steps.filter((s) =>
      s.uses?.startsWith("actions\/upload-artifact"),
    )) {
      assert.match(step.if, /boundary.outcome/);
      assert(!step.with.name.includes("-gate-"));
    }
  }
  const host = readFileSync(path.join(REPO_ROOT, "scripts/gate.sh"), "utf8");
  assert.match(host, /RUN_LIST="acceptance\/gate\/p\$\{PHASE\}\.yaml"/);
  assert.match(host, /if \[\[ -n "\$MILESTONE" \]\]/);
  assert.match(host, /milestone discovery must be tracked/);
  assert.match(host, /milestone candidate must be tracked/);
});

test("evaluation cannot pass before secret scan and cleanup seal, and a failed seal cannot be retried green", () => {
  const f = fixture();
  const dir = milestoneRunDir();
  try {
    resolveMilestone(f.loaded, dir);
    const pending = judgeMilestone(f.loaded, dir);
    assert.equal(pending.evaluationPassed, true);
    assert.equal(pending.passed, false);
    assert.throws(() => mergeMilestone(f.loaded, [pending]), /not sealed/);
    const failed = sealMilestone(
      f.loaded,
      dir,
      executionReceipt(f.loaded, dir, {
        fixtures: true,
        digests: true,
        secretScan: false,
        cleanup: true,
      }),
    );
    assert.equal(failed.passed, false);
    assert.equal(mergeMilestone(f.loaded, [failed]).passed, false);
    assert.throws(
      () => sealMilestone(f.loaded, dir, failed.execution.receipt),
      /already sealed/,
    );
  } finally {
    f.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("missing, forged and cross-run execution receipts fail closed; cleanup failure cannot pass", () => {
  const f = fixture();
  const dir = milestoneRunDir();
  try {
    resolveMilestone(f.loaded, dir);
    judgeMilestone(f.loaded, dir);
    const receipt = executionReceipt(f.loaded, dir, {
      fixtures: true,
      digests: true,
      secretScan: true,
      cleanup: true,
    });
    assert.throws(() => sealMilestone(f.loaded, dir, undefined), /receipt/);
    assert.throws(
      () =>
        sealMilestone(f.loaded, dir, {
          ...receipt,
          checks: { ...receipt.checks, secretScan: 1 },
        }),
      /receipt/,
    );
    assert.throws(
      () =>
        sealMilestone(f.loaded, dir, {
          ...receipt,
          evaluationSha256: "0".repeat(64),
        }),
      /receipt/,
    );
    assert.throws(
      () =>
        sealMilestone(f.loaded, dir, {
          ...receipt,
          scope: { ...receipt.scope, run: 2 },
        }),
      /receipt/,
    );
    const failed = sealMilestone(f.loaded, dir, {
      ...receipt,
      checks: { ...receipt.checks, cleanup: false },
    });
    assert.equal(failed.passed, false);
    assert.equal(mergeMilestone(f.loaded, [failed]).passed, false);
  } finally {
    f.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
test("scan incomplete leaves an unsealed failure and second-run failure cannot become a passing pair", () => {
  const f = fixture(() => {}, 2);
  const dir = milestoneRunDir();
  try {
    resolveMilestone(f.loaded, dir);
    const scanIncomplete = judgeMilestone(f.loaded, dir);
    assert.equal(scanIncomplete.passed, false);
    assert.throws(
      () => mergeMilestone(f.loaded, [scanIncomplete]),
      /not sealed/,
    );
    const one = judge(f),
      allOne = judge(f, () => {}, "all-in-one");
    const two = judge(
      f,
      (d) =>
        editJson(d, "demo/results.json", (report) => {
          const t = report.suites[0].specs[0].tests[0];
          t.status = "unexpected";
          t.results[0].status = "failed";
        }),
      "split",
      2,
    );
    const allTwo = judge(f, () => {}, "all-in-one", 2);
    assert.equal(two.passed, false);
    assert.equal(
      mergeMilestone(f.loaded, [one, allOne, two, allTwo]).passed,
      false,
    );
  } finally {
    f.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("every declared slice needs eligible frozen and recorded coverage on each topology", () => {
  const f = fixture();
  try {
    const absent = structuredClone(f.loaded.discovery);
    for (const suite of absent.suites)
      for (const entry of suite.cases)
        entry.tags = entry.tags.filter((t) => t !== "p2-07");
    assert.throws(() => checkDiscovery(f.loaded, absent), /no eligible case/);
    const excluded = structuredClone(f.loaded);
    for (const suite of excluded.discovery.suites)
      for (const entry of suite.cases)
        if (entry.tags.includes("p2-07"))
          excluded.list.exclude.push({
            case: entry.id,
            why: "closed coverage canary",
          });
    assert.throws(
      () => checkDiscovery(excluded, excluded.discovery),
      /no eligible case/,
    );
    const omitted = structuredClone(f.loaded);
    omitted.list.suites.find((s) => s.id === "demo").topologies = ["split"];
    assert.throws(
      () => checkDiscovery(omitted, omitted.discovery),
      /all-in-one.*no eligible case/,
    );
    const probesOnly = structuredClone(f.loaded);
    probesOnly.list.suites = probesOnly.list.suites.filter((s) => s.probes);
    probesOnly.discovery.suites = [];
    assert.throws(
      () => checkDiscovery(probesOnly, probesOnly.discovery),
      /no eligible case/,
    );
    assert.throws(
      () =>
        judge(f, (dir) => {
          for (const suite of ["demo", "contract"])
            editJson(dir, `${suite}/results.json`, (report) => {
              const walk = (node) => {
                for (const spec of node.specs ?? [])
                  spec.tags = (spec.tags ?? []).filter((t) => t !== "p2-07");
                for (const child of node.suites ?? []) walk(child);
              };
              walk(report);
            });
        }),
      /no eligible case/,
    );
  } finally {
    f.close();
  }
});

test("actual host missing-inventory prerequisite is scan2 for milestones before any output copy", () => {
  const host = readFileSync(path.join(REPO_ROOT, "scripts/gate.sh"), "utf8");
  const start = host.indexOf(
    '  if timeout -k 30 "$(limit verdict)" docker exec "$RUNNER" sh -c \'test -f "$1" || test -f "$1.minted"\' - "$SECRETS"; then',
  );
  const end = host.indexOf("  if ((scan == 1)); then", start);
  assert(start > 0 && end > start);
  const fragment = host.slice(start, end);
  const dir = tempDir();
  try {
    const script = `scan=0\nlimit() { printf 1; }\ntimeout() { return 1; }\nin_runner() { printf unexpected; return 1; }\n${fragment}\nprintf '%s' "$scan"`;
    const result = spawnSync("bash", ["-c", script], {
      encoding: "utf8",
      env: {
        ...process.env,
        MILESTONE: "implemented-platform-cohort",
        stage: dir,
        RUNNER: "unused",
        SECRETS: "private-canary-not-for-output",
      },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, "2");
    assert(
      !readFileSync(path.join(dir, "scan.txt"), "utf8").includes(
        "private-canary-not-for-output",
      ),
    );
    const official = spawnSync("bash", ["-c", script], {
      encoding: "utf8",
      env: {
        ...process.env,
        MILESTONE: "",
        stage: dir,
        RUNNER: "unused",
        SECRETS: "unused",
      },
    });
    assert.equal(official.stdout, "2"); // Official results now share the same fail-closed prerequisite.
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// The smaller proposal must not retain a second execution namespace after scope review.
test("the retired five-slice milestone name cannot execute", () => {
  const f = fixture();
  try {
    const doc = YAML.parse(readFileSync(f.file, "utf8"));
    doc.milestone.name = "formula-picklist-notify";
    writeFileSync(f.file, YAML.stringify(doc));
    assert.throws(
      () => loadMilestone(f.file, f.root),
      /invalid milestone wrapper/,
    );
  } finally {
    f.close();
  }
});
