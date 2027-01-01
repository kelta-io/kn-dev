// gate.json (verdict.mjs merge): kn-dev spec p1/12 R6, R7, R20, D7, Q1.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { merge, mergeSplitFixtureReuse, runsFrom } from "../lib/merge.mjs";
import { resolve, evaluateRun as verdict } from "../lib/run.mjs";
import YAML from "yaml";
import { executionReceipt, provisional, sealExecution } from "../lib/execution.mjs";
import { loadList } from "../lib/list.mjs";
import { fixtureList, ROOT, runDir, tempDir, writeIn } from "./helpers.mjs";

const VERDICT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "verdict.mjs");
const TOPOLOGIES = ["all-in-one", "split"];
const SHA_A = "a".repeat(64);
const SHA_D = "d".repeat(64);

let clock = 0;
/** One run's verdict from the fixture run, judged as `topology` run `run` of a job. */
function aRun({ topology = "split", run = 1, runId = "100", attempt = 1, sha256 = SHA_A, fail = false, list } = {}) {
  const loaded = list ?? fixtureList();
  const dir = runDir({
    topology,
    run,
    workflow: { runId, attempt },
    distribution: { name: "phase-1", sha256 },
    startedAt: new Date(Date.UTC(2026, 10, 1, 10, clock)).toISOString(),
  });
  resolve(loaded, dir);
  if (fail) writeIn(dir, "probes/check.sh.out", "PASS   first case\nFAIL   second case: want 1 row, got 0\n");
  clock += 1;
  return verdict(loaded, dir, new Date(Date.UTC(2026, 10, 1, 11, clock)));
}

/** A job: runs 1 and 2 of one topology in one attempt. */
const job = (options) => [aRun({ ...options, run: 1, fail: options.fail === 1 }), aRun({ ...options, run: 2, fail: options.fail === 2 })];

describe("Phase 5 split fixture evidence binding", () => {
  const base = "1".repeat(40);
  const target = "3".repeat(40);
  const green = { fixtures: true, digests: true, secretScan: true, cleanup: true };
  function receipts({ failSplit = false } = {}) {
    const allInOne = job({ topology: "all-in-one", runId: "100" });
    const split = job({ topology: "split", runId: "101", fail: failSplit ? 2 : undefined });
    const runs = [...allInOne, ...split].map((run) => {
      const pending = provisional({ ...run, phase: 5, commits: { knDev: run.topology === "all-in-one" ? base : target } });
      return sealExecution(pending, executionReceipt(pending, green));
    });
    const proof = { baseCommit: base, targetCommit: target,
      paths: ["acceptance/modules/conformance/inputs/kn-mcp.json"],
      distributionSha256: SHA_A, listSha256: runs[0].list.sha256,
      previous: { runId: "100", attempt: 1 }, split: { runId: "101", attempt: 1 } };
    return { runs, proof };
  }

  test("both original sealed receipts are preserved and two fresh split passes bind to the target", () => {
    const { runs, proof } = receipts();
    const original = structuredClone(runs);
    assert.equal(merge(runs, TOPOLOGIES).passed, false);
    const result = mergeSplitFixtureReuse(runs, proof);
    assert.equal(result.passed, true, result.reasons.join("; "));
    assert.deepEqual(result.commits, { knDev: target });
    assert.deepEqual(result.splitFixtureReuse, proof);
    assert.deepEqual(result.runs, original);
    assert.deepEqual(runs, original);
    assert.deepEqual(result.topologies["all-in-one"].runs.map((r) => r.runId), ["100", "100"]);
    assert.deepEqual(result.topologies.split.runs.map((r) => r.runId), ["101", "101"]);
  });

  test("a failed or missing second split run cannot pass", () => {
    const failed = receipts({ failSplit: true });
    assert.equal(mergeSplitFixtureReuse(failed.runs, failed.proof).passed, false);
    const { runs, proof } = receipts();
    assert.equal(mergeSplitFixtureReuse(runs.slice(0, 3), proof).passed, false);
    assert.throws(() => mergeSplitFixtureReuse(runs.slice(1), proof), /original all-in-one pair/);
  });

  test("wrong source, distribution, gate list, job, or unsealed evidence is refused", () => {
    for (const field of ["baseCommit", "targetCommit", "distributionSha256", "listSha256"]) {
      const { runs, proof } = receipts();
      proof[field] = field.endsWith("Commit") ? "4".repeat(40) : SHA_D;
      assert.throws(() => mergeSplitFixtureReuse(runs, proof), /outside the bound/);
    }
    const { runs, proof } = receipts();
    assert.throws(() => mergeSplitFixtureReuse(runs, { ...proof, split: { runId: "102", attempt: 1 } }), /outside the bound split job/);
    runs[0].execution = { status: "pending" };
    assert.throws(() => mergeSplitFixtureReuse(runs, proof), /outside the bound/);
  });
});

describe("merge", () => {
  test("matching source and distribution cannot combine different gate lists", () => {
    const allInOne = job({ topology: "all-in-one" });
    const split = job({ topology: "split" });
    for (const run of split) run.list.sha256 = SHA_D;
    assert.equal(merge([...allInOne, ...split], TOPOLOGIES).passed, false);
  });

  test("one topology cannot pair two different resolved selections", () => {
    const split = job({ topology: "split" });
    split[1].cases[0].id += " changed case";
    const gate = merge([...job({ topology: "all-in-one" }), ...split], TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.match(gate.topologies.split.reason, /different case selections/);
  });

  test("a complete pair can be reused only on the same list identity", () => {
    const earlier = job({ topology: "all-in-one", attempt: 1 });
    const later = job({ topology: "split", attempt: 2 });
    assert.equal(merge([...earlier, ...later], TOPOLOGIES).passed, true);
    later[1].list.sha256 = SHA_D;
    assert.equal(merge([...earlier, ...later], TOPOLOGIES).passed, false);
  });

  test("two clean runs of each topology on one hash pass the gate", () => {
    const gate = merge([...job({ topology: "all-in-one" }), ...job({ topology: "split" })], TOPOLOGIES);
    assert.equal(gate.passed, true, gate.reasons.join("; "));
    assert.deepEqual(gate.reasons, []);
    assert.deepEqual(Object.values(gate.topologies).map((t) => t.passed), [true, true]);
  });

  test("one failed run fails the topology", () => {
    const gate = merge([...job({ topology: "all-in-one" }), ...job({ topology: "split", fail: 2 })], TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.equal(gate.topologies.split.passed, false);
    assert.match(gate.topologies.split.reason, /run 2 of 100\/1 failed/);
  });

  test("a job with one run does not pass", () => {
    const gate = merge([...job({ topology: "all-in-one" }), aRun({ topology: "split", run: 1 })], TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.match(gate.topologies.split.reason, /has no second run/);
  });

  test("different distribution hashes never pass", () => {
    const gate = merge([...job({ topology: "all-in-one", sha256: SHA_A }), ...job({ topology: "split", sha256: SHA_D, runId: "101" })], TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.match(gate.reasons.join("; "), /passed, but not on a distribution and tests commit every other topology passed on/);
  });

  test("runs 1 and 2 of one job on different hashes do not pass", () => {
    const gate = merge([...job({ topology: "all-in-one" }), aRun({ topology: "split", run: 1 }), aRun({ topology: "split", run: 2, sha256: SHA_D })], TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.match(gate.topologies.split.reason, /ran different distributions or tests commits/);
  });

  test("pairs from two attempts on one hash pass (a split-only failure reruns only split)", () => {
    const first = [...job({ topology: "all-in-one", runId: "100", attempt: 1 }), ...job({ topology: "split", runId: "100", attempt: 1, fail: 1 })];
    const second = job({ topology: "split", runId: "100", attempt: 2 });
    const gate = merge([...first, ...second], TOPOLOGIES);
    assert.equal(gate.passed, true, gate.reasons.join("; "));
    assert.deepEqual(gate.topologies.split.runs.map((r) => [r.attempt, r.run, r.passed]), [[2, 1, true], [2, 2, true]]);
    assert.deepEqual(gate.topologies["all-in-one"].runs.map((r) => [r.attempt, r.run]), [[1, 1], [1, 2]]);
  });

  test("a missing topology does not pass", () => {
    const gate = merge(job({ topology: "split" }), TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.match(gate.reasons.join("; "), /all-in-one: no run/);
  });

  test("an exclusion waiting for approval holds the gate (Q1)", () => {
    const loaded = fixtureList();
    loaded.list.exclude[2].status = "proposed";
    const gate = merge([...job({ topology: "all-in-one", list: loaded }), ...job({ topology: "split", list: loaded })], TOPOLOGIES);
    assert.equal(gate.passed, false);
    assert.deepEqual(Object.values(gate.topologies).map((t) => t.passed), [true, true]);
    assert.match(gate.reasons.join("; "), /exclusions wait for approval \(spec Q1\): kn\/probes\/check\.sh › a proxy case/);
  });

  test("gate.json carries the hashes and digests (R20)", () => {
    const gate = merge([...job({ topology: "all-in-one" }), ...job({ topology: "split" })], TOPOLOGIES);
    assert.equal(gate.distribution.sha256, SHA_A);
    assert.deepEqual(gate.commits, { knDev: "1".repeat(40), knAcceptance: "2".repeat(40) });
    assert.equal(gate.runs.length, 4);
    for (const run of gate.runs) {
      assert.match(run.workflow.runId, /^100$/);
      assert.ok(run.images.length > 0 && run.images.every((i) => /^sha256:[0-9a-f]{64}$/.test(i.digest)));
    }
  });

  test("an earlier gate.json's runs count, without duplicates", () => {
    const dir = tempDir();
    const earlier = merge([...job({ topology: "all-in-one" }), ...job({ topology: "split", fail: 1 })], TOPOLOGIES);
    writeFileSync(path.join(dir, "earlier.json"), JSON.stringify(earlier));
    const now = job({ topology: "split", attempt: 2 });
    now.forEach((run, i) => writeFileSync(path.join(dir, `v${i}.json`), JSON.stringify(run)));
    const runs = runsFrom([path.join(dir, "earlier.json"), path.join(dir, "earlier.json"), path.join(dir, "v0.json"), path.join(dir, "v1.json")]);
    assert.equal(runs.length, 6);
    assert.equal(merge(runs, TOPOLOGIES).passed, true);
  });

  test("a file that is neither a verdict nor a gate.json is refused", () => {
    const dir = tempDir();
    writeFileSync(path.join(dir, "x.json"), JSON.stringify({ kind: "cases" }));
    assert.throws(() => runsFrom([path.join(dir, "x.json")]), /neither a run verdict nor a gate\.json/);
  });

  test("conflicting duplicate verdicts cannot overwrite an earlier failure", () => {
    const dir = tempDir();
    const run = aRun();
    const changed = structuredClone(run);
    changed.passed = false;
    changed.problems.push("a recorded failure");
    const first = path.join(dir, "first.json");
    const second = path.join(dir, "second.json");
    writeFileSync(first, JSON.stringify(run));
    writeFileSync(second, JSON.stringify(changed));
    assert.throws(() => runsFrom([first, second]), /conflicting verdicts/);
    assert.throws(() => runsFrom([second, first]), /conflicting verdicts/);
  });

  test("an ungrouped phase 9 list merges into p9-gate.json", () => {
    // Kn-dev spec p9/14 R4, C2: p9.yaml is one ungrouped, wholePhase list; its runs merge as
    // Phases 1-5's do, into one verdict with no groups.
    const value = YAML.parse(readFileSync(path.join(ROOT, "gate.yaml"), "utf-8"));
    value.phase = 9;
    value.env.KN_PHASE = "9";
    value.wholePhase = true;
    value.exclude = value.exclude.map((exclusion) => ({ ...exclusion, status: "accepted", approved: "2026-12-14" }));
    const file = path.join(tempDir("kn-gate-p9-"), "p9.yaml");
    writeFileSync(file, YAML.stringify(value));
    const list = loadList(file, ROOT);
    // A sealed run of phase 9: every execution check held (phases 2 and later need the seal).
    const green = { fixtures: true, digests: true, secretScan: true, cleanup: true };
    const runs = (topology) =>
      [1, 2].map((run) => {
        const value = provisional({ ...aRun({ topology, run, list }), phase: 9 });
        return sealExecution(value, executionReceipt(value, green));
      });
    const gate = merge([...runs("all-in-one"), ...runs("split")], TOPOLOGIES);
    assert.equal(gate.passed, true, gate.reasons.join("; "));
    assert.equal(gate.phase, 9);
    assert.equal(gate.groups, undefined, "an ungrouped list has no group verdicts");
    const out = path.join(tempDir(), "p9-gate.json");
    const files = [...runs("all-in-one"), ...runs("split")].map((run, i) => {
      const verdictFile = path.join(path.dirname(out), `verdict-${i}.json`);
      writeFileSync(verdictFile, JSON.stringify(run));
      return verdictFile;
    });
    const merged = spawnSync(process.execPath, [VERDICT, "merge", "--list", file, "--root", ROOT, "--out", out, ...files], { encoding: "utf-8" });
    assert.equal(merged.status, 0, merged.stderr + merged.stdout);
    assert.equal(JSON.parse(readFileSync(out, "utf-8")).phase, 9);
  });

  test("the merge command writes gate.json and exits 0 only when the gate passed", () => {
    const dir = tempDir();
    const files = [...job({ topology: "all-in-one" }), ...job({ topology: "split" })].map((run, i) => {
      const file = path.join(dir, `verdict-${i}.json`);
      writeFileSync(file, JSON.stringify(run));
      return file;
    });
    const args = [VERDICT, "merge", "--list", path.join(ROOT, "gate.yaml"), "--root", ROOT, "--out", path.join(dir, "gate.json")];
    const passed = spawnSync(process.execPath, [...args, ...files], { encoding: "utf-8" });
    assert.equal(passed.status, 0, passed.stderr);
    assert.equal(JSON.parse(readFileSync(path.join(dir, "gate.json"), "utf-8")).passed, true);
    const partial = spawnSync(process.execPath, [...args, ...files.slice(0, 3)], { encoding: "utf-8" });
    assert.equal(partial.status, 1);
    assert.match(partial.stdout, /gate not passed: .*split: job 100\/1 has no second run/);
    const changed = JSON.parse(readFileSync(files[0], "utf-8"));
    changed.list.sha256 = SHA_D;
    writeFileSync(files[0], JSON.stringify(changed));
    const wrongList = spawnSync(process.execPath, [...args, ...files], { encoding: "utf-8" });
    assert.equal(wrongList.status, 2);
    assert.match(wrongList.stderr, /differs from the requested gate list/);
  });
});
