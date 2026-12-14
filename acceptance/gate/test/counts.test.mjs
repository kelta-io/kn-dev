// `verdict.mjs counts`: the gate list's `cases` against `playwright test --list`, so a count that
// drifts from the suites fails kn-dev's acceptance workflow (README → The gate list).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { countsOf, countsReport, listWithPlaywright, wholePhaseProblems } from "../lib/counts.mjs";
import { InputError } from "../lib/list.mjs";
import { FIXTURES, fixtureList, ROOT, tempDir } from "./helpers.mjs";

const VERDICT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "verdict.mjs");
const report = (id) => JSON.parse(readFileSync(path.join(FIXTURES, "run-split-1", id, "list.json"), "utf-8"));

/** A lister that answers each entry with the fixture run's list.json, changed by `change`. */
const fixtureLister =
  (change = () => {}) =>
  (_root, suite) => {
    const r = report(suite.id);
    change(suite.id, r);
    return r;
  };

describe("the case counts", () => {
  test("match when every entry lists its `cases`", () => {
    const loaded = fixtureList();
    const rows = countsOf(loaded, ROOT, fixtureLister());
    assert.deepEqual(
      rows.map((r) => [r.id, r.listed, r.expected]),
      [
        ["demo", 5, 5],
        ["contract", 2, 2],
      ],
    );
    assert.deepEqual(countsReport(loaded, rows).fixes, []);
  });

  test("a test added without its count names the right number", () => {
    const loaded = fixtureList();
    const rows = countsOf(
      loaded,
      ROOT,
      fixtureLister((id, r) => {
        if (id !== "demo") return;
        const file = r.suites.find((s) => s.title === "a.spec.ts");
        file.specs.push({ ...structuredClone(file.specs[0]), title: "added" });
      }),
    );
    const { text, fixes } = countsReport(loaded, rows);
    assert.deepEqual(fixes, ["set `cases: 6` on demo in gate.yaml (it says 5)"]);
    assert.match(text, /^demo \| 6 \| 5 \| .*<- differs$/m);
  });

  test("gate cases per topology leave out later-phase and excluded cases", () => {
    const loaded = fixtureList();
    const tagLater = (id, r) => {
      if (id !== "demo") return;
      r.suites.find((s) => s.title === "a.spec.ts").specs[0].tags = ["p2-05"];
    };
    const [demo] = countsOf(loaded, ROOT, fixtureLister(tagLater));
    // 5 listed: "top level" is a later-phase case, "Later › phase two" is excluded (gate.yaml).
    assert.deepEqual([demo.listed, demo.later, demo.gate], [5, 1, { "all-in-one": 3, split: 3 }]);
  });

  test("runs playwright --list with the gate's env, the entry's grep and no KN_SLICES", () => {
    const bin = tempDir();
    const seen = path.join(bin, "seen.json");
    writeFileSync(
      path.join(bin, "npx"),
      `#!/usr/bin/env node\nrequire("node:fs").writeFileSync(${JSON.stringify(seen)}, JSON.stringify({ args: process.argv.slice(2), cwd: process.cwd(), KN_PHASE: process.env.KN_PHASE, KN_SLICES: process.env.KN_SLICES ?? null, E2E_STACK: process.env.E2E_STACK }));\nprocess.stdout.write(JSON.stringify({ config: {}, suites: [], errors: [] }));\n`,
    );
    chmodSync(path.join(bin, "npx"), 0o755);
    const { list } = fixtureList();
    const contract = list.suites.find((s) => s.id === "contract");
    const saved = { PATH: process.env.PATH, KN_SLICES: process.env.KN_SLICES };
    process.env.PATH = `${bin}${path.delimiter}${process.env.PATH}`;
    process.env.KN_SLICES = "p2/05";
    try {
      listWithPlaywright(ROOT, contract, { ...list.env, ...contract.env });
    } finally {
      process.env.PATH = saved.PATH;
      if (saved.KN_SLICES === undefined) delete process.env.KN_SLICES;
      else process.env.KN_SLICES = saved.KN_SLICES;
    }
    const call = JSON.parse(readFileSync(seen, "utf-8"));
    assert.deepEqual(call.args, ["playwright", "test", "--list", "--reporter=json", "--grep=@contract"]);
    assert.equal(call.cwd, path.join(ROOT, "api"));
    assert.deepEqual([call.KN_PHASE, call.KN_SLICES, call.E2E_STACK], ["1", null, "kelta-next"]);
  });

  test("a suite whose files do not load is an input error", () => {
    const bin = tempDir();
    writeFileSync(path.join(bin, "npx"), `#!/bin/sh\necho '{"config":{},"suites":[],"errors":[{"message":"SyntaxError: bad.spec.ts"}]}'\nexit 1\n`);
    chmodSync(path.join(bin, "npx"), 0o755);
    const { list } = fixtureList();
    const saved = process.env.PATH;
    process.env.PATH = `${bin}${path.delimiter}${saved}`;
    try {
      assert.throws(() => listWithPlaywright(ROOT, list.suites[0], list.env), (e) => e instanceof InputError && /SyntaxError: bad\.spec\.ts/.test(e.message));
    } finally {
      process.env.PATH = saved;
    }
  });

  test("verdict.mjs counts exits 1 and prints the fix when a count differs", () => {
    const bin = tempDir();
    // Answers every entry with a one-test list under its own rootDir.
    writeFileSync(
      path.join(bin, "npx"),
      `#!/usr/bin/env node\nconst dir = process.cwd();\nprocess.stdout.write(JSON.stringify({ config: { rootDir: dir + "/tests" }, errors: [], suites: [{ title: "a.spec.ts", file: "a.spec.ts", specs: [{ title: "only", file: "a.spec.ts", tags: [], tests: [{ projectName: "", annotations: [], expectedStatus: "passed", results: [] }] }], suites: [] }] }));\n`,
    );
    chmodSync(path.join(bin, "npx"), 0o755);
    const run = spawnSync(process.execPath, [VERDICT, "counts", "--list", path.join(ROOT, "gate.yaml"), "--root", ROOT], {
      encoding: "utf-8",
      env: { ...process.env, PATH: `${bin}${path.delimiter}${process.env.PATH}` },
    });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stderr, /counts: set `cases: 1` on demo in gate\.yaml \(it says 5\)/);
    assert.match(run.stderr, /counts: set `cases: 1` on contract in gate\.yaml \(it says 2\)/);
  });
});

// Spec p9/14 C2: a wholePhase list is checked against every Phase <n> case of every suite folder.
describe("wholePhase", () => {
  /** The fixture list as a wholePhase list, its demo cases tagged @p1-01 (all of them) . */
  const tagged = (id, r) => {
    if (id !== "demo") return;
    const walk = (s) => { for (const spec of s.specs ?? []) spec.tags = ["p1-01"]; for (const c of s.suites ?? []) walk(c); };
    for (const file of r.suites) walk(file);
  };
  const whole = () => {
    const loaded = fixtureList();
    loaded.list = { ...loaded.list, wholePhase: true };
    return loaded;
  };
  /** The folder scan answers the demo folder's report, tagged; `extra` adds a case to it. */
  const scan = (extra) => (_root, suite) => {
    const r = report("demo");
    tagged("demo", r);
    if (extra) extra(r);
    assert.equal(suite.grep, "@p1-");
    return r;
  };

  test("wholePhase refuses a phase case no entry selects", () => {
    const loaded = whole();
    const rows = countsOf(loaded, ROOT, fixtureLister(tagged));
    assert.deepEqual(wholePhaseProblems(loaded, ROOT, rows, scan(), ["kn/demo"]), []);
    const added = (r) => {
      const file = r.suites.find((s) => s.title === "a.spec.ts");
      file.specs.push({ ...structuredClone(file.specs[0]), title: "unselected" });
    };
    const problems = wholePhaseProblems(loaded, ROOT, rows, scan(added), ["kn/demo"]);
    assert.deepEqual(problems, ["kn/demo/tests/a.spec.ts › unselected: a Phase 1 case no entry of gate.yaml selects (wholePhase)"]);
    const { fixes } = countsReport(loaded, rows, problems);
    assert.ok(fixes.includes(problems[0]), "the counts report fails on it");
  });

  test("wholePhase refuses a case two entries select", () => {
    const loaded = whole();
    const rows = countsOf(loaded, ROOT, fixtureLister(tagged));
    const demo = rows.find((r) => r.id === "demo");
    rows.push({ ...demo, id: "demo-again" });
    const problems = wholePhaseProblems(loaded, ROOT, rows, scan(), ["kn/demo"]);
    assert.ok(problems.length > 0);
    assert.match(problems[0], /: selected by 2 entries \(demo, demo-again\); one entry selects each case \(wholePhase\)$/);
  });

  test("lists without wholePhase are unchanged", () => {
    const loaded = fixtureList();
    const rows = countsOf(loaded, ROOT, fixtureLister(tagged));
    let called = false;
    const problems = wholePhaseProblems(loaded, ROOT, rows, () => { called = true; return report("demo"); }, ["kn/demo"]);
    assert.deepEqual(problems, []);
    assert.equal(called, false, "no folder is scanned");
    assert.deepEqual(countsReport(loaded, rows).fixes, []);
  });
});
