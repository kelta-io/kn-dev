import assert from "node:assert/strict";
import { test } from "node:test";
import path from "node:path";
import { loadMilestone } from "../lib/milestone.mjs";
import { exclusionFor, REPO_ROOT } from "../lib/list.mjs";
const load = () =>
  loadMilestone(
    path.join(
      REPO_ROOT,
      "acceptance/milestones/implemented-platform-cohort.yaml",
    ),
    REPO_ROOT,
  );
const FILTER =
  "acceptance/ui/tests/shell/setup-hub.spec.ts › Setup Home › filter tab narrows the visible groups";

test("checked cohort preserves exact real discovery with no duplicated multi-pass case", () => {
  const loaded = load();
  const cases = loaded.discovery.suites.flatMap((s) => s.cases);
  assert.equal(cases.length, 1005);
  assert.equal(new Set(cases.map((c) => c.id)).size, 1005);
  assert.deepEqual(
    loaded.discovery.suites.map((s) => [s.id, s.cases.length]),
    [
      ["reg-kn-api", 214],
      ["reg-kn-edge", 53],
      ["reg-kn-identity", 121],
      ["reg-kn-identity-direct-login-off", 1],
      ["reg-kn-platform", 52],
      ["implemented-api", 223],
      ["implemented-edge", 32],
      ["implemented-identity", 1],
      ["implemented-platform", 58],
      ["implemented-metadata-contract", 47],
      ["implemented-authz", 51],
      ["cohort-ui", 151],
      ["runtime-authz", 1],
    ],
  );
  for (const topology of loaded.list.topologies) {
    const eligible = cases.filter(
      (c) => !exclusionFor(loaded.list, c.id, topology),
    );
    assert.equal(eligible.length, topology === "split" ? 1003 : 1002);
    assert.equal(
      eligible.filter((c) => c.tags.includes("p2-09a")).length,
      12,
      "all actual09a jobs stay selected",
    );
  }
  assert.equal(
    loaded.list.suites.find((s) => s.id === "kn-probes").probes[
      "user-tables.sh"
    ],
    11,
  );
  assert.deepEqual(
    loaded.list.suites.find((s) => s.id === "kn-sdk-node").probes,
    { "sdk-node.sh": 1 },
  );
});

test("only the exact existing conditional second-group case is deferred, with explicit coverage caveat", () => {
  const loaded = load();
  const rows = loaded.list.exclude.filter((e) => e.case.includes("filter tab"));
  assert.equal(rows.length, 1);
  assert.equal(rows[0].case, FILTER);
  assert.match(rows[0].why, /still seeds only core/);
  assert.match(rows[0].why, /existing P1 spec11 conditional prerequisite/);
  assert.equal(rows[0].status ?? "accepted", "accepted");
  assert(
    loaded.milestone.notCovered.some(
      (reason) =>
        reason.includes("second-setup-group") &&
        reason.includes("not runtime-certified"),
    ),
  );
  const cases = loaded.discovery.suites.flatMap((s) => s.cases);
  assert.equal(cases.filter((c) => c.id === FILTER).length, 1);
  for (const topology of loaded.list.topologies) {
    const uiExcluded = cases.filter(
      (c) =>
        c.file.startsWith("acceptance/ui/") &&
        exclusionFor(loaded.list, c.id, topology),
    );
    assert.deepEqual(
      uiExcluded.filter((c) => c.id !== FILTER).map((c) => c.id),
      topology === "all-in-one"
        ? [
            "acceptance/ui/tests/shell/security.spec.ts › Shell serving and headers › sign-in works with the issuer on its own origin",
          ]
        : [],
    );
  }
});
