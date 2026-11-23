// Gate groups (kn-dev spec p6/11 C2–C4, C9): the list's groups, the per-group counts, verdicts and
// evidence, and the plan of selected groups. The grouped fixture is helpers.mjs's groupedList.
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { countsOf, countsReport } from "../lib/counts.mjs";
import { groupHash, listProblems, planOf } from "../lib/list.mjs";
import { merge } from "../lib/merge.mjs";
import { evaluateRun, resolve, testsOf } from "../lib/run.mjs";
import { FIXTURES, groupedList, groupedListValue, groupedRunDir, ROOT, tagReport, writeIn } from "./helpers.mjs";
import { readFileSync } from "node:fs";
import path from "node:path";

const TOPOLOGIES = ["all-in-one", "split"];
const report = (id) => JSON.parse(readFileSync(path.join(FIXTURES, "run-split-1", id, "list.json"), "utf-8"));
const lister = (tags) => (_root, suite) => tagReport(report(suite.id), suite.id, tags);

let clock = 0;
function aRun(loaded, { topology = "split", run = 1, runId = "200", attempt = 1, fail = null, groups, tags } = {}) {
  const dir = groupedRunDir({
    topology,
    run,
    workflow: { runId, attempt },
    startedAt: new Date(Date.UTC(2026, 10, 2, 10, clock)).toISOString(),
    ...(groups ? { groups } : {}),
  }, tags);
  resolve(loaded, dir);
  if (fail === "probes") writeIn(dir, "probes/check.sh.out", "PASS   first case\nFAIL   second case: want 1 row, got 0\n");
  if (fail === "demo") writeIn(dir, "demo/results.json", JSON.stringify({ config: { rootDir: "/work/kn/demo/tests" }, suites: [] }));
  clock += 1;
  // A sealed run: every execution check held.
  const run1 = evaluateRun(loaded, dir, new Date(Date.UTC(2026, 10, 2, 11, clock)));
  return { ...run1, passed: run1.passed, evaluationPassed: run1.passed, execution: { status: "sealed", receipt: { checks: { fixtures: true, digests: true, secretScan: true, cleanup: true } } } };
}
const job = (loaded, options = {}) => [aRun(loaded, { ...options, run: 1 }), aRun(loaded, { ...options, run: 2 })];
/** The merge options verdict.mjs builds for one group. */
function groupOf(loaded, name) {
  const { list } = loaded;
  const members = name === "api" ? ["api", "core"] : [name];
  return {
    name,
    hash: groupHash(list, name),
    slices: list.groups[name].slices,
    own: list.suites.filter((s) => s.group === name).map((s) => s.id),
    members,
    suites: list.suites.filter((s) => members.includes(s.group)).map((s) => s.id),
    hashes: Object.fromEntries(members.map((m) => [m, groupHash(list, m)])),
  };
}
// merge() re-checks the seal; these tests judge the evaluation only (the seal has its own tests).
const mergeGroup = (runs, loaded, name) => merge(runs.map((r) => ({ ...r, phase: 1, execution: undefined, evaluationPassed: undefined, passed: r.passed })), TOPOLOGIES, new Date(), groupOf(loaded, name));

describe("gate groups in the list", () => {
  test("the grouped fixture is valid", () => {
    assert.deepEqual(listProblems(groupedList().list, ROOT), []);
  });

  test("an entry without a group, an unknown group, a slice in two groups and a needs cycle are refused", () => {
    const problems = (change) => listProblems(groupedListValue(change), ROOT).join("\n");
    assert.match(problems((l) => delete l.suites[0].group), /suite demo: no group/);
    assert.match(problems((l) => (l.suites[0].group = "nope")), /suite demo: unknown group nope/);
    assert.match(problems((l) => l.groups.api.slices.push("p1/01")), /slice p1\/01 is in groups core and api/);
    assert.match(problems((l) => (l.groups.core.needs = ["api"])), /its needs form a cycle/);
    assert.match(problems((l) => (l.groups.core.needs = ["gone"])), /needs the unknown group gone/);
    assert.match(problems((l) => (l.groups.core.slices = ["p2/01"])), /slice p2\/01 is not of phase 1/);
    assert.match(problems((l) => (l.notGated[0].slice = "p1/01")), /notGated: slice p1\/01 is in group core/);
  });

  test("lists without groups refuse group and notGated", () => {
    const problems = (change) => listProblems(groupedListValue((l) => { delete l.groups; change(l); }), ROOT).join("\n");
    assert.match(problems(() => {}), /group core, but the list has no groups/);
    assert.match(problems((l) => l.suites.forEach((s) => delete s.group)), /notGated needs groups/);
  });
});

describe("the case counts of a grouped list", () => {
  test("a case of an ungrouped slice is refused", () => {
    const loaded = groupedList();
    const rows = countsOf(loaded, ROOT, lister((tags) => tags.map((t) => (t === "p1-02" ? "p1-04" : t))));
    assert.match(countsReport(loaded, rows).fixes.join("\n"), /slice p1\/04 is in no group and not in notGated/);
  });

  test("a case of another group's slice is refused", () => {
    const loaded = groupedList();
    const rows = countsOf(loaded, ROOT, lister((tags) => tags.map((t) => (t === "p1-02" ? "p1-01" : t))));
    assert.match(countsReport(loaded, rows).fixes.join("\n"), /slice p1\/01 is group core's, but group api's entry contract selects it/);
  });

  test("a not-gated slice's case is counted apart", () => {
    const loaded = groupedList();
    const rows = countsOf(loaded, ROOT, lister((tags, spec) => (spec.title === "two" ? ["contract", "p1-03"] : tags)));
    const contract = rows.find((r) => r.id === "contract");
    assert.equal(contract.notGated, 1);
    assert.deepEqual(contract.gate, { "all-in-one": 1, split: 1 });
    assert.deepEqual(countsReport(loaded, rows).fixes, []);
  });

  test("a notGated slice moved into a group needs no other group's change", () => {
    const before = groupedList();
    const after = groupedList((l) => {
      l.notGated = [];
      l.groups.later = { slices: ["p1/03"], needs: [], why: "the slice is built" };
      l.suites.push({ id: "later", group: "later", dir: "api", grep: "@p1-03", cases: 1, timeout: 60 });
    });
    for (const name of ["core", "api"]) assert.equal(groupHash(after.list, name), groupHash(before.list, name), name);
  });
});

describe("the group hash", () => {
  test("a new group leaves another group's hash unchanged", () => {
    const before = groupedList();
    const after = groupedList((l) => {
      l.groups.extra = { slices: ["p1/05"], needs: [], why: "another module" };
      l.suites.push({ id: "extra", group: "extra", dir: "api", grep: "@p1-05", cases: 1, timeout: 60 });
    });
    assert.equal(groupHash(after.list, "core"), groupHash(before.list, "core"));
    assert.equal(groupHash(after.list, "api"), groupHash(before.list, "api"));
  });

  test("timeouts change no group hash", () => {
    const before = groupedList();
    const after = groupedList((l) => { l.timeouts.run = 999; l.suites[0].timeout = 999; });
    assert.equal(groupHash(after.list, "core"), groupHash(before.list, "core"));
  });

  test("an edited entry, its exclusion or the list's env changes its group's hash only", () => {
    const before = groupedList();
    const entry = groupedList((l) => (l.suites[0].cases = 6));
    assert.notEqual(groupHash(entry.list, "core"), groupHash(before.list, "core"));
    assert.equal(groupHash(entry.list, "api"), groupHash(before.list, "api"));
    const exclusion = groupedList((l) => (l.exclude[0].why = "another reason, edited"));
    assert.notEqual(groupHash(exclusion.list, "core"), groupHash(before.list, "core"));
    assert.equal(groupHash(exclusion.list, "api"), groupHash(before.list, "api"));
    const env = groupedList((l) => (l.env.EXTRA = "1"));
    for (const name of ["core", "api"]) assert.notEqual(groupHash(env.list, name), groupHash(before.list, name));
  });
});

describe("a grouped run", () => {
  test("plan --groups keeps the selected groups and their needs in list order", () => {
    const { list } = groupedList();
    assert.deepEqual(planOf(list, "split", ["core"]).map((s) => s.id), ["demo"]);
    assert.deepEqual(planOf(list, "split", ["api"]).map((s) => s.id), ["demo", "contract", "probes", "split-only"]);
    assert.deepEqual(planOf(list, "split").map((s) => s.id), ["demo", "contract", "probes", "split-only"]);
    assert.throws(() => planOf(list, "split", ["nope"]), /no group nope/);
    const plain = groupedList((l) => { delete l.groups; delete l.notGated; l.suites.forEach((s) => delete s.group); });
    assert.throws(() => planOf(plain.list, "split", ["core"]), /the list has no groups/);
  });

  test("the verdict judges each group; a group fails when a needs group failed", () => {
    const loaded = groupedList();
    const clean = aRun(loaded);
    assert.deepEqual(Object.keys(clean.groups), ["core", "api"]);
    assert.equal(clean.groups.core.passed, true);
    assert.equal(clean.groups.api.passed, true);
    const probes = aRun(loaded, { fail: "probes" });
    assert.equal(probes.groups.core.passed, true);
    assert.equal(probes.groups.api.passed, false);
    const demo = aRun(loaded, { fail: "demo" });
    assert.equal(demo.groups.core.passed, false);
    assert.equal(demo.groups.api.passed, false, "api needs core");
  });

  test("a run of selected groups records only them and their needs", () => {
    const loaded = groupedList();
    const run = aRun(loaded, { groups: ["core"] });
    assert.deepEqual(Object.keys(run.groups), ["core"]);
    assert.deepEqual(run.suites.map((s) => s.id), ["demo"]);
  });

  test("testDir \".\" matches the report's rootDir", () => {
    const suite = { id: "tm", dir: "acceptance/tenant-modules", testDir: "." };
    const r = { config: { rootDir: "/work/acceptance/tenant-modules" }, suites: [{ title: "kn-alerting/a.spec.ts", file: "kn-alerting/a.spec.ts", specs: [{ title: "one", file: "kn-alerting/a.spec.ts", tags: [], tests: [{}] }] }] };
    assert.deepEqual(testsOf(r, suite).map((t) => t.id), ["acceptance/tenant-modules/kn-alerting/a.spec.ts › one"]);
    assert.throws(() => testsOf({ ...r, config: { rootDir: "/work/acceptance/tenant-modules/kn-alerting" } }, suite), /is not acceptance\/tenant-modules/);
  });
});

describe("group evidence", () => {
  test("group runs bind by group hash", () => {
    const loaded = groupedList();
    const runs = [...job(loaded, { topology: "all-in-one" }), ...job(loaded, { topology: "split" })];
    // Another group's edit changes the list hash, not this group's.
    for (const run of runs.slice(2)) run.list.sha256 = "e".repeat(64);
    const gate = mergeGroup(runs, loaded, "core");
    assert.equal(gate.passed, true, gate.reasons.join("; "));
    assert.equal(gate.group.name, "core");
    assert.equal(gate.group.hash, groupHash(loaded.list, "core"));
    assert.deepEqual(gate.group.suites, ["demo"]);
  });

  test("an edited entry invalidates its group's report", () => {
    const loaded = groupedList();
    const runs = [...job(loaded, { topology: "all-in-one" }), ...job(loaded, { topology: "split" })];
    for (const run of runs.slice(2)) run.groups.core.hash = "f".repeat(64);
    const gate = mergeGroup(runs, loaded, "core");
    assert.equal(gate.passed, false);
  });

  test("a group fails when a needs group failed, and passes on its own", () => {
    const loaded = groupedList();
    const runs = [...job(loaded, { topology: "all-in-one" }), aRun(loaded, { topology: "split", run: 1 }), aRun(loaded, { topology: "split", run: 2, fail: "demo" })];
    const api = mergeGroup(runs, loaded, "api");
    assert.equal(api.passed, false);
    assert.match(api.topologies.split.reason, /run 2 of 200\/1 failed/);
    const probesOnly = [...job(loaded, { topology: "all-in-one" }), aRun(loaded, { topology: "split", run: 1 }), aRun(loaded, { topology: "split", run: 2, fail: "probes" })];
    assert.equal(mergeGroup(probesOnly, loaded, "core").passed, true, "core does not need api");
    const failed = mergeGroup(probesOnly, loaded, "api");
    assert.equal(failed.passed, false);
    assert.deepEqual(Object.keys(failed.group.needs), ["core"]);
  });

  test("lists without groups are unchanged: no groups in the verdict", () => {
    const loaded = groupedList((l) => { delete l.groups; delete l.notGated; l.suites.forEach((s) => delete s.group); });
    const run = aRun(loaded);
    assert.equal(run.groups, undefined);
    assert.equal(run.counts.notGated, undefined);
    assert.equal(run.suites[0].notGated, undefined);
  });
});
