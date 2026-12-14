// verdict.mjs's run rules (kn-dev spec p1/12 §6: R1–R5, R12, R20) and the later-phase rule
// (README → Later-phase cases) on fixture result files.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { verdict as pendingVerdict, resolve, evaluateRun as verdict } from "../lib/run.mjs";
import { attempt, editJson, editTest, fixtureList, readJsonIn, ROOT, runDir, writeIn } from "./helpers.mjs";

const VERDICT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "verdict.mjs");

/** Resolves the run before any change to its results (the gate's order), then judges it. */
function judge(change = () => {}) {
  const loaded = fixtureList();
  const dir = runDir();
  resolve(loaded, dir);
  change(dir);
  const result = verdict(loaded, dir);
  pendingVerdict(loaded, dir);
  return { dir, result };
}

const caseOf = (result, id) => result.cases.find((c) => c.id === id);
const FIRST = "kn/demo/tests/a.spec.ts › Outer › first";

describe("a run", () => {
  test("passes when every gate case passed once", () => {
    const { result } = judge();
    assert.equal(result.passed, true, JSON.stringify(result.problems));
    assert.deepEqual(result.counts, { gate: 9, passed: 9, failed: 0, excluded: 2, later: 0 });
    assert.deepEqual(
      result.suites.map((s) => [s.id, s.gate, s.passed, s.excluded, s.later]),
      [
        ["demo", 4, 4, 1, 0],
        ["contract", 2, 2, 0, 0],
        ["probes", 2, 2, 1, 0],
        ["split-only", 1, 1, 0, 0],
      ],
    );
  });

  test("an excluded case's failure does not count", () => {
    const { result } = judge((dir) =>
      editTest(dir, "demo/results.json", "Later › phase two", (t) => {
        t.expectedStatus = "passed";
        t.status = "unexpected";
        t.results = [attempt("failed", 0, { error: { message: "Error: boom" } })];
      }),
    );
    assert.equal(result.passed, true);
    const later = caseOf(result, "kn/demo/tests/b.spec.ts › Later › phase two");
    assert.deepEqual([later.gate, later.outcome, later.excluded], [false, "failed", "a later phase serves this area"]);
    assert.equal(result.exclusions.find((e) => e.case.startsWith("kn/demo/tests/b.spec.ts")).matched, 1);
  });

  test("a skipped gate case fails the run, a runtime test.skip() included", () => {
    const { result } = judge((dir) =>
      editTest(dir, "demo/results.json", "Outer › first", (t) => {
        t.expectedStatus = "skipped";
        t.status = "skipped";
        t.annotations = [{ type: "skip", description: "needs MEMBER_TOKEN" }];
        t.results = [attempt("skipped")];
      }),
    );
    assert.equal(result.passed, false);
    assert.deepEqual([caseOf(result, FIRST).outcome, caseOf(result, FIRST).detail], ["skipped", "needs MEMBER_TOKEN"]);
    assert.equal(result.counts.failed, 1);
  });

  for (const [name, outcome, edit] of [
    ["failed", "failed", (t) => Object.assign(t, { status: "unexpected", results: [attempt("failed", 0, { error: { message: "Error: expected 200\n  at x" } })] })],
    ["timed-out", "timedOut", (t) => Object.assign(t, { status: "unexpected", results: [attempt("timedOut")] })],
    ["interrupted", "interrupted", (t) => Object.assign(t, { status: "unexpected", results: [attempt("interrupted")] })],
    ["expected-failure", "expected-failure", (t) => Object.assign(t, { expectedStatus: "failed", status: "expected", annotations: [{ type: "fail" }], results: [attempt("failed")] })],
    ["flaky", "flaky", (t) => Object.assign(t, { status: "flaky", results: [attempt("failed"), attempt("passed", 1)] })],
    ["not-run", "not-run", (t) => Object.assign(t, { status: "skipped", results: [] })],
  ]) {
    test(`a ${name} gate case fails the run`, () => {
      const { result } = judge((dir) => editTest(dir, "demo/results.json", "Outer › first", edit));
      assert.equal(result.passed, false);
      assert.equal(caseOf(result, FIRST).outcome, outcome);
    });
  }

  test("a failed case's detail is its first error line", () => {
    const { result } = judge((dir) =>
      editTest(dir, "demo/results.json", "Outer › first", (t) => Object.assign(t, { status: "unexpected", results: [attempt("failed", 0, { error: { message: "\u001b[31mError: expected 200\u001b[39m\n  at x" } })] })),
    );
    assert.equal(caseOf(result, FIRST).detail, "Error: expected 200");
  });

  test("a result with a retry fails the run, even when the retry passed", () => {
    const { result } = judge((dir) =>
      editTest(dir, "demo/results.json", "Outer › first", (t) => Object.assign(t, { status: "expected", results: [attempt("failed"), attempt("passed", 1)] })),
    );
    assert.equal(result.passed, false);
    assert.equal(caseOf(result, FIRST).outcome, "retried");
  });

  test("a run that allowed retries fails, though no case retried", () => {
    const { result } = judge((dir) => editJson(dir, "demo/results.json", (r) => void (r.config.projects[1].retries = 1)));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /project main ran with retries 1; the gate passes --retries=0/);
  });

  test("a resolved case missing from the results fails the run", () => {
    const { result } = judge((dir) =>
      editJson(dir, "demo/results.json", (r) => {
        const outer = r.suites.find((s) => s.file === "a.spec.ts").suites[0];
        outer.specs = outer.specs.filter((s) => s.title !== "first");
      }),
    );
    assert.equal(result.passed, false);
    assert.equal(caseOf(result, FIRST).outcome, "missing");
  });

  test("a suite without results.json fails every case of it", () => {
    const { result } = judge((dir) => rmSync(path.join(dir, "contract", "results.json")));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /suite contract: no results\.json/);
    assert.deepEqual(result.cases.filter((c) => c.suite === "contract").map((c) => c.outcome), ["missing", "missing"]);
  });

  test("a case in the results that was not resolved fails the run", () => {
    const { result } = judge((dir) =>
      editJson(dir, "contract/results.json", (r) => {
        const specs = r.suites[0].suites[0].specs;
        specs.push({ ...structuredClone(specs[0]), title: "three" });
      }),
    );
    assert.equal(result.passed, false);
    assert.equal(caseOf(result, "api/tests/x.spec.ts › contract › three").outcome, "unresolved");
  });

  test("a report-level error (a file that did not load) fails the run", () => {
    const { result } = judge((dir) => editJson(dir, "contract/results.json", (r) => void r.errors.push({ message: "Error: set OIDC_USERNAME\n at x" })));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /suite contract: Error: set OIDC_USERNAME/);
  });

  test("a run without images.json fails (R12)", () => {
    const { result } = judge((dir) => rmSync(path.join(dir, "images.json")));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /no images\.json/);
  });
});

describe("probes", () => {
  test("a probe SKIP fails the run", () => {
    const { result } = judge((dir) => writeIn(dir, "probes/check.sh.out", "PASS   first case\nSKIP   second case: needs ALLOW_MUTATION=1\n"));
    assert.equal(result.passed, false);
    assert.equal(caseOf(result, "kn/probes/check.sh › second case").outcome, "skipped");
  });

  test("a probe FAIL fails the run", () => {
    const { result } = judge((dir) => {
      writeIn(dir, "probes/check.sh.out", "PASS   first case\nFAIL   second case: want 1 row, got 0\n");
      writeIn(dir, "probes/check.sh.rc", "1\n");
    });
    assert.equal(result.passed, false);
    assert.deepEqual([caseOf(result, "kn/probes/check.sh › second case").outcome, caseOf(result, "kn/probes/check.sh › second case").detail], ["failed", "want 1 row, got 0"]);
  });

  test("a probe PASS count other than the list's fails the run", () => {
    const { result } = judge((dir) => writeIn(dir, "probes/check.sh.out", "PASS   first case\n"));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /kn\/probes\/check\.sh: 1 PASS lines, the gate list says 2/);
  });

  test("a probe's non-zero exit fails the run", () => {
    const { result } = judge((dir) => writeIn(dir, "probes/check.sh.rc", "124\n"));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /check\.sh: exit 124/);
  });

  test("a probe without output fails the run", () => {
    const { result } = judge((dir) => rmSync(path.join(dir, "split-only", "split.sh.out")));
    assert.equal(result.passed, false);
    assert.match(result.problems.join("\n"), /kn\/probes\/split\.sh: no output/);
  });
});

describe("resolve", () => {
  test("resolve does not scan other folders", () => {
    // Spec p9/14 C2: wholePhase is a check of the list (verdict.mjs counts), never of a run: a run
    // resolves its entries' own list.json files and nothing else, so a run's verdict is the same.
    const plain = resolve(fixtureList(), runDir(), { persist: false });
    const loaded = fixtureList();
    loaded.list = { ...loaded.list, wholePhase: true };
    const whole = resolve(loaded, runDir(), { persist: false });
    assert.deepEqual(whole, plain);
    const source = readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "lib", "run.mjs"), "utf-8");
    assert.doesNotMatch(source, /listWithPlaywright|suiteFolders|wholePhase/, "run.mjs lists no folder");
  });

  test("writes cases.json with the gate and excluded cases of the topology", () => {
    const dir = runDir();
    const resolved = resolve(fixtureList(), dir);
    assert.deepEqual(resolved.problems, []);
    assert.deepEqual(readJsonIn(dir, "cases.json"), resolved);
    const demo = resolved.suites.find((s) => s.id === "demo");
    assert.deepEqual(
      demo.cases.map((c) => [c.id, c.gate]),
      [
        ["kn/demo/tests/auth.setup.ts › sign in", true],
        ["kn/demo/tests/a.spec.ts › top level", true],
        [FIRST, true],
        ["kn/demo/tests/a.spec.ts › Outer › Inner › second", true],
        ["kn/demo/tests/b.spec.ts › Later › phase two", false],
      ],
    );
    assert.deepEqual(resolved.suites.find((s) => s.id === "split-only").probes, [{ script: "split.sh", file: "kn/probes/split.sh", pass: 1 }]);
  });

  test("a topology runs only its suites", () => {
    const dir = runDir({ topology: "all-in-one" });
    assert.deepEqual(resolve(fixtureList(), dir).suites.map((s) => s.id), ["demo", "contract", "probes"]);
  });

  test("a listed count other than the list's is a problem the verdict fails on", () => {
    const loaded = fixtureList();
    const dir = runDir();
    editJson(dir, "contract/list.json", (r) => void r.suites[0].suites[0].specs.pop());
    assert.match(resolve(loaded, dir).problems.join("\n"), /suite contract: --list names 1 tests, the gate list says 2/);
    editJson(dir, "contract/results.json", (r) => void r.suites[0].suites[0].specs.pop());
    const result = verdict(loaded, dir);
    assert.equal(result.passed, false);
    assert.equal(result.counts.failed, 0);
  });

  test("a gate case that skips at list time is a problem", () => {
    const dir = runDir();
    editTest(dir, "demo/list.json", "Outer › first", (t) => {
      t.expectedStatus = "skipped";
      t.annotations = [{ type: "skip", description: "needs UI_MEMBER_USERNAME" }];
    });
    assert.match(resolve(fixtureList(), dir).problems.join("\n"), /Outer › first: a gate case that skips at list time \(needs UI_MEMBER_USERNAME\)/);
  });

  test("a report of another folder is refused", () => {
    const dir = runDir();
    editJson(dir, "demo/list.json", (r) => void (r.config.rootDir = "/work/kn/other/tests"));
    assert.throws(() => resolve(fixtureList(), dir), /the report's rootDir \/work\/kn\/other\/tests is not kn\/demo\/tests/);
  });

  test("the verdict refuses cases.json of another run", () => {
    const loaded = fixtureList();
    const dir = runDir();
    resolve(loaded, dir);
    editJson(dir, "meta.json", (m) => void (m.run = 2));
    assert.throws(() => verdict(loaded, dir), /cases\.json is not this run's \(split run 2\)/);
  });
});

describe("later-phase cases (by rule, Craig 2026-11-02)", () => {
  const SKIP = { type: "skip", description: "runs when p2/05 lands (KN_PHASE=1, KN_SLICES=)" };

  /**
   * Gives the demo test `title` the slice tags `tags` in its list and its results. With `skips`
   * (the default) it skips at list time, as forSlice makes a case of an unbuilt slice; without,
   * it runs and passes as before.
   */
  function tag(dir, title, tags, { skips = true } = {}) {
    for (const file of ["demo/list.json", "demo/results.json"]) {
      editTest(dir, file, title, (t, spec) => {
        spec.tags = [...spec.tags, ...tags];
        if (!skips) return;
        t.expectedStatus = "skipped";
        t.annotations = [SKIP];
        if (file === "demo/results.json") Object.assign(t, { status: "skipped", results: [attempt("skipped")] });
      });
    }
  }

  /** Tags before the resolve (a tag is in the list and in the results), then judges. */
  function judgeTagged(edit) {
    const loaded = fixtureList();
    const dir = runDir();
    edit(dir);
    const resolved = resolve(loaded, dir);
    const result = verdict(loaded, dir);
    pendingVerdict(loaded, dir);
    return { dir, resolved, result };
  }

  test("a case tagged for a later phase's slice is out of the gate, with no exclusion", () => {
    const { dir, resolved, result } = judgeTagged((dir) => tag(dir, "Outer › first", ["p2-05"]));
    assert.deepEqual(resolved.problems, []);
    const listed = resolved.suites.find((s) => s.id === "demo").cases.find((c) => c.id === FIRST);
    assert.deepEqual(listed, { id: FIRST, file: "kn/demo/tests/a.spec.ts", title: "Outer › first", gate: false, project: "main", later: { phase: 2, slices: ["p2-05"] } });
    assert.equal(result.passed, true, JSON.stringify(result.problems));
    const judged = caseOf(result, FIRST);
    assert.deepEqual([judged.gate, judged.outcome, judged.later, judged.excluded], [false, "skipped", { phase: 2, slices: ["p2-05"] }, undefined]);
    assert.match(readFileSync(path.join(dir, "summary.md"), "utf-8"), /1 later-phase cases recorded/);
  });

  test("the verdict counts later-phase cases apart from the exclusions", () => {
    const { result } = judgeTagged((dir) => tag(dir, "Outer › first", ["p2-05"]));
    assert.deepEqual(result.counts, { gate: 8, passed: 8, failed: 0, excluded: 2, later: 1 });
    assert.deepEqual(result.suites.find((s) => s.id === "demo"), { id: "demo", dir: "kn/demo", kind: "playwright", gate: 3, passed: 3, excluded: 1, later: 1 });
    assert.deepEqual(result.exclusions.map((e) => e.matched), [1, 0, 1]);
  });

  test("the rule comes before an exclusion: an excluded case with a later slice tag is a later-phase case", () => {
    const { result } = judgeTagged((dir) => tag(dir, "Later › phase two", ["p3-01"]));
    const later = caseOf(result, "kn/demo/tests/b.spec.ts › Later › phase two");
    assert.deepEqual([later.gate, later.later, later.excluded], [false, { phase: 3, slices: ["p3-01"] }, undefined]);
    assert.equal(result.exclusions.find((e) => e.case.startsWith("kn/demo/tests/b.spec.ts")).matched, 0);
    assert.deepEqual([result.counts.excluded, result.counts.later], [1, 1]);
  });

  test("a later-phase case that ran fails the run: its tag and its skip disagree", () => {
    const { result } = judgeTagged((dir) => tag(dir, "Outer › first", ["p2-05"], { skips: false }));
    assert.equal(result.passed, false);
    assert.equal(result.counts.failed, 0);
    assert.match(result.problems.join("\n"), /Outer › first: tagged @p2-05 \(Phase 2\), but it ran at the Phase 1 gate \(passed\): its tag and its skip disagree/);
  });

  test("a slice tag of the gate's phase or an earlier one leaves a gate case", () => {
    const { result } = judgeTagged((dir) => tag(dir, "Outer › first", ["p1-07"], { skips: false }));
    assert.equal(result.passed, true, JSON.stringify(result.problems));
    assert.deepEqual([caseOf(result, FIRST).gate, caseOf(result, FIRST).later], [true, undefined]);
  });

  test("the latest phase among a case's slice tags decides", () => {
    const { result } = judgeTagged((dir) => tag(dir, "Outer › first", ["p1-07", "p2-05", "p2-09a", "contract"]));
    assert.deepEqual(caseOf(result, FIRST).later, { phase: 2, slices: ["p2-05", "p2-09a"] });
  });

  test("a malformed slice tag is a problem the verdict fails on", () => {
    const { resolved, result } = judgeTagged((dir) => tag(dir, "Outer › first", ["p2-5"], { skips: false }));
    assert.match(resolved.problems.join("\n"), /Outer › first: the tag @p2-5 is not a slice tag \(@p<phase>-<nn>, as @p2-05\)/);
    assert.equal(result.passed, false);
    assert.equal(caseOf(result, FIRST).gate, true);
  });

  test("an untagged gate case that waits for a later slice is told its tag", () => {
    const dir = runDir();
    editTest(dir, "demo/list.json", "Outer › first", (t) => Object.assign(t, { expectedStatus: "skipped", annotations: [{ type: "skip", description: "runs when p2/04 lands (KN_PHASE=1, KN_SLICES=)" }] }));
    assert.match(resolve(fixtureList(), dir).problems.join("\n"), /a gate case that skips at list time \(runs when p2\/04 lands .*\); a case that waits for slice p2\/04 takes forSlice\("p2\/04"\)/);
  });

  test("a case the resolve did not see takes its later phase from the report's tags", () => {
    const { result } = judge((dir) =>
      editJson(dir, "demo/results.json", (r) => {
        const outer = r.suites.find((s) => s.file === "a.spec.ts").suites[0];
        const added = { ...structuredClone(outer.specs[0]), title: "added", tags: ["p2-05"] };
        Object.assign(added.tests[0], { expectedStatus: "skipped", status: "skipped", annotations: [SKIP], results: [attempt("skipped")] });
        outer.specs.push(added);
      }),
    );
    const added = caseOf(result, "kn/demo/tests/a.spec.ts › Outer › added");
    assert.deepEqual([added.gate, added.outcome, added.later], [false, "unresolved", { phase: 2, slices: ["p2-05"] }]);
    assert.equal(result.passed, true, JSON.stringify(result.problems));
  });
});

describe("verdict.json", () => {
  test("carries the run's hashes, commits, workflow and image digests (R20)", () => {
    const { dir, result } = judge();
    const written = readJsonIn(dir, "verdict.json");
    assert.deepEqual(written, { ...result, finishedAt: written.finishedAt, passed: false, evaluationPassed: result.passed, execution: { status: "pending" } });
    assert.equal(written.distribution.sha256, "a".repeat(64));
    assert.deepEqual(written.commits, { knDev: "1".repeat(40), knAcceptance: "2".repeat(40) });
    assert.deepEqual(written.workflow, { runId: "100", attempt: 1, url: "https://github.invalid/runs/100" });
    assert.deepEqual(written.images.map((i) => i.digest), [`sha256:${"b".repeat(64)}`, `sha256:${"c".repeat(64)}`]);
    assert.match(written.list.sha256, /^[0-9a-f]{64}$/);
  });

  test("the summary lists the failed cases first", () => {
    const { dir } = judge((d) => editTest(d, "demo/results.json", "Outer › first", (t) => Object.assign(t, { status: "unexpected", results: [attempt("timedOut")] })));
    const summary = readFileSync(path.join(dir, "summary.md"), "utf-8");
    assert.match(summary, /^## Gate run: split, run 1: FAILED/);
    assert.ok(summary.indexOf("### Failed gate cases (1)") < summary.indexOf("### Suites"));
    assert.match(summary, /- `timedOut` kn\/demo\/tests\/a\.spec\.ts › Outer › first/);
  });
});

describe("the command line", () => {
  const run = (...args) => spawnSync(process.execPath, [VERDICT, ...args], { encoding: "utf-8" });
  const list = path.join(ROOT, "gate.yaml");

  test("resolve then verdict: exit 0 on a pass, 1 on a failure", () => {
    const fixture = ["--list", list, "--root", ROOT];
    const dir = runDir();
    assert.equal(run("resolve", ...fixture, "--run-dir", dir).status, 0);
    const passed = run("verdict", ...fixture, "--run-dir", dir);
    assert.equal(passed.status, 0, passed.stderr);
    assert.match(passed.stdout, /split run 1: evaluation passed; execution pending, 9\/9 gate cases passed/);
    const failedDir = runDir();
    assert.equal(run("resolve", ...fixture, "--run-dir", failedDir).status, 0);
    writeIn(failedDir, "probes/check.sh.out", "PASS   first case\nSKIP   second case: needs X\n");
    const failed = run("verdict", ...fixture, "--run-dir", failedDir);
    assert.equal(failed.status, 1);
    assert.equal(readJsonIn(failedDir, "verdict.json").passed, false);
  });

  test("an unknown command is a usage error (exit 2)", () => {
    const result = run("judge");
    assert.equal(result.status, 2);
  });

  test("verdict without --run-dir is a usage error (exit 2)", () => {
    const result = run("verdict", "--list", list, "--root", ROOT);
    assert.equal(result.status, 2);
    assert.match(result.stderr, /verdict needs --run-dir/);
  });

  test("a run directory without meta.json is an input error (exit 2)", () => {
    const dir = runDir();
    rmSync(path.join(dir, "meta.json"));
    const result = run("resolve", "--list", list, "--root", ROOT, "--run-dir", dir);
    assert.equal(result.status, 2);
    assert.match(result.stderr, /cannot read the run's meta\.json/);
    assert.equal(existsSync(path.join(dir, "cases.json")), false);
  });

  test("validate passes on p1.yaml", () => {
    const result = run("validate");
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /acceptance\/gate\/p1\.yaml: valid/);
  });

  test("plan prints the topology's steps in run order, with --retries=0", () => {
    const steps = JSON.parse(execFileSync(process.execPath, [VERDICT, "plan", "--topology", "split"], { encoding: "utf-8" }));
    assert.equal(steps.at(-1).id, "edge-lifecycle");
    assert.ok(steps.every((s) => s.env.KN_PHASE === "1" && !("KN_SLICES" in s.env)));
    assert.ok(steps.filter((s) => s.kind === "playwright").every((s) => s.args[0] === "--retries=0" && s.timeout > 0));
    assert.deepEqual(steps.find((s) => s.id === "kn-identity-direct-login-off").args, ["--retries=0", "--grep=@direct-login-off"]);
  });
});
