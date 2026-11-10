// failure-locations.mjs: a failed run's closed facts (suite, checkout file, declared line,
// outcome) and nothing a test wrote.
import assert from "node:assert/strict";
import { cpSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { failureLocations } from "../failure-locations.mjs";
import { resolve, verdict } from "../lib/run.mjs";
import { attempt, editJson, editTest, fixtureList, ROOT, runDir, tempDir } from "./helpers.mjs";

const CANARY = "secret-canary-value";

/** The fixture root with the demo suite's spec files, and a run whose demo case failed. */
function failedRun(change) {
  const root = tempDir();
  cpSync(ROOT, root, { recursive: true });
  mkdirSync(path.join(root, "kn/demo/tests"), { recursive: true });
  for (const file of ["a.spec.ts", "b.spec.ts"]) writeFileSync(path.join(root, "kn/demo/tests", file), "// fixture\n");
  const loaded = fixtureList(path.join(root, "gate.yaml"));
  const dir = runDir();
  resolve(loaded, dir);
  editTest(dir, "demo/results.json", "Outer › Inner › second", (t) => {
    t.status = "unexpected";
    t.results = [attempt("timedOut", 0, { error: { message: `Error: ${CANARY}` } })];
  });
  change?.(dir);
  verdict(loaded, dir);
  return { list: loaded.list, dir, root };
}

test("a failed case gives its suite, file, declared line and outcome", () => {
  const { list, dir, root } = failedRun();
  const result = failureLocations(list, dir, root);
  assert.deepEqual(result, {
    kind: "failed-case-locations",
    failed: 1,
    cases: [{ suite: "demo", file: "kn/demo/tests/a.spec.ts", line: 5, outcome: "timedOut" }],
  });
  assert(!JSON.stringify(result).includes(CANARY));
  assert(!JSON.stringify(result).includes("second"));
});

test("a file outside the checkout or a line that is not a number is null", () => {
  const { list, dir, root } = failedRun((dir) => {
    editTest(dir, "demo/results.json", "Outer › Inner › second", (t, spec) => {
      spec.line = CANARY;
    });
  });
  editJson(dir, "verdict.json", (run) => {
    for (const c of run.cases) if (c.outcome === "timedOut") c.file = `kn/demo/tests/${CANARY}.spec.ts`;
  });
  const [only] = failureLocations(list, dir, root).cases;
  assert.deepEqual(only, { suite: "demo", file: null, line: null, outcome: "timedOut" });
});

test("a suite the list does not name and an unknown outcome give no value", () => {
  const { list, dir, root } = failedRun();
  editJson(dir, "verdict.json", (run) => {
    for (const c of run.cases) if (c.outcome === "timedOut") Object.assign(c, { suite: CANARY, outcome: CANARY });
  });
  assert.deepEqual(failureLocations(list, dir, root).cases, [{ suite: null, file: null, line: null, outcome: "other" }]);
});
