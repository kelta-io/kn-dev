import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import path from "node:path";
import {
  COHORT_NAME,
  COHORT_SLICES,
  operationOwner,
  projectOperations,
  validateOperationScope,
} from "../../support/operation-owners.mjs";
import { milestonePlan } from "../lib/milestone.mjs";
import { REPO_ROOT, GATE_DIR, loadList, listProblems } from "../lib/list.mjs";
const full = JSON.parse(
  readFileSync(
    path.join(REPO_ROOT, "acceptance/api/conformance/operations.json"),
  ),
).operations;
/** Operations whose owner is outside the frozen cohort: the contract-only audit owner (p2/11) and later slices. */
const outside = full.filter(
  (op) => !COHORT_SLICES.includes(operationOwner(op).replace("/", "-")),
);
const envelope = () => ({
  kind: "milestone-operation-scope",
  name: COHORT_NAME,
  manifestSha256: "a".repeat(64),
  operationsSha256: "b".repeat(64),
  slices: [...COHORT_SLICES],
});
test("default universe remains complete; cohort projection omits exactly the owners outside the cohort", () => {
  assert.equal(projectOperations(full), full);
  const selected = projectOperations(full, envelope());
  const omitted = full.filter((op) => !selected.includes(op));
  assert.deepEqual(omitted, outside);
  for (const audit of ["/api/admin/audit-events", "/api/admin/audit-events/{id}"])
    assert.ok(omitted.some((op) => op.path === audit), audit);
  assert.ok(selected.length > 0 && selected.length < full.length);
  for (const op of full)
    assert.equal(
      selected.includes(op),
      COHORT_SLICES.includes(operationOwner(op).replace("/", "-")),
    );
  assert.equal(
    operationOwner({ method: "GET", path: "/api/collection-definitions" }),
    "p2/10",
  );
  assert.equal(
    operationOwner({ method: "POST", path: "/api/collection-definitions" }),
    "p2/40",
  );
  assert.equal(
    operationOwner({ method: "POST", path: "/api/formula-checks" }),
    "p2/16",
  );
  assert.equal(
    operationOwner({ method: "GET", path: "/api/admin/config/types" }),
    "p2/08",
  );
});
test("scope rejects arbitrary subsets, relabelled manifest/table hashes and extra keys", () => {
  const scope = envelope();
  assert.equal(
    validateOperationScope(scope, "a".repeat(64), "b".repeat(64)),
    scope,
  );
  for (const change of [
    (s) => s.slices.pop(),
    (s) => s.slices.push("p2-11"),
    (s) => s.slices.push(s.slices[0]),
    (s) => (s.name = "other"),
    (s) => (s.manifestSha256 = "c".repeat(64)),
    (s) => (s.operationsSha256 = "c".repeat(64)),
    (s) => (s.operationIds = []),
  ]) {
    const invalid = structuredClone(scope);
    change(invalid);
    assert.throws(
      () => validateOperationScope(invalid, "a".repeat(64), "b".repeat(64)),
      /invalid milestone operation scope/,
    );
  }
});
test("milestone plan derives scope plus retained owner evidence and never trusts authored override", () => {
  const list = structuredClone(loadList(path.join(GATE_DIR, "p1.yaml")).list);
  list.phase = 2;
  list.env = { KN_PHASE: "2", CI: "1" };
  list.suites = list.suites.filter((s) => s.id === "kn-api");
  const plan = milestonePlan(
    { list, root: REPO_ROOT, sha256: "a".repeat(64) },
    "split",
  );
  const scope = JSON.parse(plan[0].env.KN_GATE_OPERATION_SCOPE);
  assert.equal(scope.manifestSha256, "a".repeat(64));
  assert.deepEqual(scope.slices, COHORT_SLICES);
  assert.equal(plan[0].operationProjection.omitted.length, outside.length);
  assert.equal(
    plan[0].operationProjection.selected.length,
    full.length - outside.length,
  );
  list.env.KN_GATE_OPERATION_SCOPE = "{}";
  assert.ok(
    listProblems(list).some((p) =>
      p.includes("operation scope cannot be authored"),
    ),
  );
  assert.throws(
    () =>
      milestonePlan({ list, root: REPO_ROOT, sha256: "a".repeat(64) }, "split"),
    /cannot be authored/,
  );
});
test("official CLI refuses an ambient milestone operation scope before evaluating a list", () => {
  const result = spawnSync(
    process.execPath,
    [path.join(GATE_DIR, "verdict.mjs"), "validate"],
    {
      env: {
        ...process.env,
        KN_GATE_OPERATION_SCOPE: JSON.stringify(envelope()),
      },
      encoding: "utf8",
    },
  );
  assert.equal(result.status, 2);
  assert.match(result.stderr, /ambient operation scope is forbidden/);
});
