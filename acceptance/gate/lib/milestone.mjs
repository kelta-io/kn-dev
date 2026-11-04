// Explicitly partial integration evidence; no milestone object is an official gate result.
import { createHash } from "node:crypto";
import { readFileSync, realpathSync, lstatSync, writeFileSync } from "node:fs";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import YAML from "yaml";
import {
  COHORT_NAME,
  COHORT_SLICES,
  operationOwner,
  projectOperations,
} from "../../support/operation-owners.mjs";
import {
  exclusionFor,
  InputError,
  listProblems,
  planOf,
  schemaValidator,
} from "./list.mjs";
import { listWithPlaywright } from "./counts.mjs";
import { evaluateRun, readJson, readMeta, resolve, testsOf } from "./run.mjs";
import { mergeEvaluations as merge } from "./merge.mjs";
const validateWrapper = schemaValidator("milestone-list.schema.json");
const validateRun = schemaValidator("gate-result.schema.json", "#/$defs/run");
const sha = (value) => createHash("sha256").update(value).digest("hex");
const bad = (message) => {
  throw new InputError(message);
};
const keys = (value, expected) =>
  value &&
  typeof value === "object" &&
  !Array.isArray(value) &&
  isDeepStrictEqual(Object.keys(value).sort(), expected.sort());
const binding = (loaded) => ({
  name: loaded.milestone.name,
  manifestSha256: loaded.sha256,
  discoverySha256: loaded.milestone.discovery.sha256,
});
export function loadMilestone(file, root, { requireDiscovery = true } = {}) {
  let text, wrapper;
  try {
    const expected = path.join(
      realpathSync(root),
      "acceptance/milestones/implemented-platform-cohort.yaml",
    );
    if (
      realpathSync(file) !== expected ||
      lstatSync(file).isSymbolicLink() ||
      !lstatSync(file).isFile() ||
      lstatSync(file).size > 8 * 1024 * 1024
    )
      bad("milestone manifest is not owned by this checkout");
    text = readFileSync(file, "utf8");
    wrapper = YAML.parse(text);
  } catch {
    bad("cannot read milestone manifest");
  }
  if (Buffer.byteLength(text) > 8 * 1024 * 1024)
    bad("milestone manifest exceeds limit");
  const problems = validateWrapper(wrapper);
  if (problems.length) bad(`invalid milestone wrapper: ${problems.join("; ")}`);
  problems.push(...listProblems(wrapper.selection, root));
  const list = wrapper.selection;
  if (
    list.env.KN_GATE_OPERATION_SCOPE !== undefined ||
    list.suites.some((s) => s.env?.KN_GATE_OPERATION_SCOPE !== undefined)
  )
    problems.push("milestone operation scope must be derived by planner");
  if (list.phase !== 2 || list.env.KN_PHASE !== "2" || list.env.CI !== "1")
    problems.push("milestone needs phase2, KN_PHASE2 and CI1");
  if (!isDeepStrictEqual([...list.topologies].sort(), ["all-in-one", "split"]))
    problems.push("milestone requires both topologies");
  if (
    !isDeepStrictEqual([...wrapper.milestone.slices].sort(), [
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
    ])
  )
    problems.push("milestone must declare its complete reviewed slice scope");
  if (list.exclude.some((e) => e.status === "proposed"))
    problems.push("milestone rejects proposed exclusions");
  for (const suite of list.suites) {
    if (
      suite.fixture &&
      !suite.fixture.startsWith("kn-" + suite.dir.split("/").at(-1))
    )
      problems.push(`suite ${suite.id}: fixture does not own its directory`);
    if (suite.env?.CI !== undefined && suite.env.CI !== "1")
      problems.push("suite cannot disable CI guards");
  }
  if (problems.length) bad(problems.join("; "));
  const loaded = {
    list,
    path: path.relative(root, path.resolve(file)),
    sha256: sha(text),
    milestone: wrapper.milestone,
    root,
  };
  if (requireDiscovery) {
    const snapshotFile = path.join(
      path.dirname(file),
      loaded.milestone.discovery.file,
    );
    let bytes;
    try {
      if (
        lstatSync(snapshotFile).isSymbolicLink() ||
        !lstatSync(snapshotFile).isFile() ||
        lstatSync(snapshotFile).size > 8 * 1024 * 1024 ||
        path.dirname(realpathSync(snapshotFile)) !==
          realpathSync(path.dirname(file))
      )
        bad("milestone discovery must not be a symlink");
      bytes = readFileSync(snapshotFile);
    } catch {
      bad("milestone discovery snapshot is missing or unsafe");
    }
    if (
      bytes.length > 8 * 1024 * 1024 ||
      sha(bytes) !== loaded.milestone.discovery.sha256
    )
      bad("milestone discovery hash differs");
    loaded.discovery = JSON.parse(bytes);
    validateSnapshot(loaded, loaded.discovery);
  }
  return loaded;
}
const identity = (entry) => ({
  id: entry.id,
  file: entry.file,
  title: entry.title,
  project: entry.project ?? "",
  tags: [...(entry.tags ?? [])].sort(),
});
function scope(loaded, entries, suite) {
  const seen = new Set();
  for (const entry of entries) {
    if (seen.has(entry.id))
      bad(`milestone suite ${suite}: duplicate case identity`);
    seen.add(entry.id);
    for (const raw of entry.tags ?? []) {
      const tag = raw.replace(/^@/, "");
      if (
        /^p[0-9]/.test(tag) &&
        (!/^p[1-9][0-9]*-[0-9]{2}[a-z]?$/.test(tag) ||
          (!tag.startsWith("p1-") && !loaded.milestone.slices.includes(tag)))
      )
        bad(`milestone suite ${suite}: case outside approved slice scope`);
    }
  }
}
function validateSnapshot(loaded, snapshot, topology) {
  if (
    !keys(snapshot, ["schema", "kind", "milestone", "suites"]) ||
    snapshot.schema !== 1 ||
    snapshot.kind !== "milestone-discovery" ||
    snapshot.milestone !== loaded.milestone.name ||
    !Array.isArray(snapshot.suites)
  )
    bad("invalid milestone discovery snapshot");
  const expected = loaded.list.suites.filter(
    (s) =>
      !s.probes &&
      (!topology || !s.topologies || s.topologies.includes(topology)),
  );
  if (
    !isDeepStrictEqual(
      snapshot.suites.map((s) => s.id),
      expected.map((s) => s.id),
    )
  )
    bad("snapshot suite selection differs");
  for (const [i, s] of snapshot.suites.entries()) {
    if (
      !keys(s, ["id", "cases"]) ||
      !Array.isArray(s.cases) ||
      s.cases.length !== expected[i].cases
    )
      bad("snapshot case count differs");
    for (const c of s.cases)
      if (
        !keys(c, ["id", "file", "title", "project", "tags"]) ||
        !["id", "file", "title", "project"].every(
          (k) => typeof c[k] === "string",
        ) ||
        !Array.isArray(c.tags) ||
        c.tags.some((t) => typeof t !== "string")
      )
        bad("invalid frozen case");
    scope(loaded, s.cases, s.id);
  }
  for (const selectedTopology of topology
    ? [topology]
    : loaded.list.topologies) {
    const eligibleTags = new Set();
    for (const suite of snapshot.suites) {
      const definition = loaded.list.suites.find((s) => s.id === suite.id);
      if (
        definition.topologies &&
        !definition.topologies.includes(selectedTopology)
      )
        continue;
      for (const entry of suite.cases) {
        if (exclusionFor(loaded.list, entry.id, selectedTopology)) continue;
        for (const tag of entry.tags) eligibleTags.add(tag.replace(/^@/, ""));
      }
    }
    for (const slice of loaded.milestone.slices)
      if (!eligibleTags.has(slice))
        bad(
          `milestone ${selectedTopology}: declared slice has no eligible case`,
        );
  }
}
// Only the validated milestone planner introduces this complete, test-only child scope.
function operationSelection(loaded, suite) {
  if (suite.dir !== "acceptance/api") return undefined;
  const bytes = readFileSync(
    path.join(loaded.root, "acceptance/api/conformance/operations.json"),
  );
  const operations = JSON.parse(bytes).operations;
  const scope = {
    kind: "milestone-operation-scope",
    name: COHORT_NAME,
    manifestSha256: loaded.sha256,
    operationsSha256: sha(bytes),
    slices: [...COHORT_SLICES],
  };
  const selected = projectOperations(operations, scope);
  const ids = new Set(selected.map((op) => op.operationId));
  return {
    scope,
    evidence: {
      operationsSha256: scope.operationsSha256,
      selected: selected.map((op) => ({
        id: op.operationId,
        owner: operationOwner(op),
      })),
      omitted: operations
        .filter((op) => !ids.has(op.operationId))
        .map((op) => ({
          id: op.operationId,
          owner: operationOwner(op),
          reason: "contract-only owner outside implemented cohort",
        })),
    },
  };
}
function milestoneEnv(loaded, suite, env) {
  if (env.KN_GATE_OPERATION_SCOPE !== undefined)
    bad("operation scope cannot be authored in manifest environment");
  const projection = operationSelection(loaded, suite);
  return projection
    ? { ...env, KN_GATE_OPERATION_SCOPE: JSON.stringify(projection.scope) }
    : env;
}
export function milestoneDiscovery(
  loaded,
  root,
  lister = (r, s, e) => listWithPlaywright(r, s, e, ["--forbid-only"]),
) {
  const suites = loaded.list.suites
    .filter((s) => !s.probes)
    .map((suite) => {
      const entries = testsOf(
        lister(
          root,
          suite,
          milestoneEnv(loaded, suite, { ...loaded.list.env, ...suite.env }),
        ),
        suite,
      )
        .map(identity)
        .sort((a, b) => a.id.localeCompare(b.id));
      scope(loaded, entries, suite.id);
      if (entries.length !== suite.cases)
        bad(
          `milestone suite ${suite.id}: expected ${suite.cases}, discovered ${entries.length}`,
        );
      return { id: suite.id, cases: entries };
    });
  return {
    schema: 1,
    kind: "milestone-discovery",
    milestone: loaded.milestone.name,
    suites,
  };
}
export function checkDiscovery(loaded, snapshot, topology) {
  validateSnapshot(loaded, snapshot, topology);
  const expected = topology
    ? {
        ...loaded.discovery,
        suites: loaded.discovery.suites.filter((s) => {
          const suite = loaded.list.suites.find((x) => x.id === s.id);
          return !suite.topologies || suite.topologies.includes(topology);
        }),
      }
    : loaded.discovery;
  if (!isDeepStrictEqual(snapshot, expected))
    bad("milestone exact case identities/tags differ from frozen discovery");
}
export function milestonePlan(loaded, topology) {
  return planOf(loaded.list, topology).map((step) =>
    step.kind === "playwright"
      ? {
          ...step,
          args: [...step.args, "--forbid-only"],
          env: milestoneEnv(loaded, step, step.env),
          ...(operationSelection(loaded, step)
            ? { operationProjection: operationSelection(loaded, step).evidence }
            : {}),
        }
      : step,
  );
}
function recordedDiscovery(loaded, runDir, filename, topology) {
  const suites = loaded.list.suites
    .filter(
      (s) => !s.probes && (!s.topologies || s.topologies.includes(topology)),
    )
    .map((suite) => {
      const report = readJson(
        path.join(runDir, suite.id, filename),
        "milestone report",
      );
      if (report.errors?.length)
        bad("milestone report contains load/run errors");
      const entries = testsOf(report, suite)
        .map(identity)
        .sort((a, b) => a.id.localeCompare(b.id));
      scope(loaded, entries, suite.id);
      return { id: suite.id, cases: entries };
    });
  return {
    schema: 1,
    kind: "milestone-discovery",
    milestone: loaded.milestone.name,
    suites,
  };
}
export function resolveMilestone(loaded, runDir) {
  const { topology } = readMeta(runDir);
  checkDiscovery(
    loaded,
    recordedDiscovery(loaded, runDir, "list.json", topology),
    topology,
  );
  const result = resolve(loaded, runDir, { persist: false });
  result.kind = "milestone-cases";
  result.milestone = binding(loaded);
  writeFileSync(
    path.join(runDir, "cases.json"),
    JSON.stringify(result, null, 2) + "\n",
  );
  return result;
}
export function judgeMilestone(loaded, runDir, now = new Date()) {
  const cases = readJson(path.join(runDir, "cases.json"), "milestone cases");
  if (
    cases.kind !== "milestone-cases" ||
    !isDeepStrictEqual(cases.milestone, binding(loaded))
  )
    bad("not this milestone resolved selection");
  const { topology } = readMeta(runDir);
  checkDiscovery(
    loaded,
    recordedDiscovery(loaded, runDir, "results.json", topology),
    topology,
  );
  const { milestone: ignored, ...internalCases } = cases;
  const run = evaluateRun(loaded, runDir, now, {
    ...internalCases,
    kind: "cases",
  });
  if (run.run > loaded.milestone.runsPerTopology || run.workflow.attempt !== 1)
    bad("milestone requires first workflow attempt and declared run count");
  const result = {
    ...run,
    passed: false,
    evaluationPassed: run.passed,
    execution: { status: "pending" },
    kind: "milestone-run",
    milestone: binding(loaded),
  };
  checkedRun(loaded, result, { allowPending: true });
  writeFileSync(
    path.join(runDir, "milestone-run.json"),
    JSON.stringify(result, null, 2) + "\n",
  );
  writeFileSync(
    path.join(runDir, "summary.md"),
    `## Milestone ${loaded.milestone.name}: ${run.topology} run ${run.run}\n\n${run.passed ? "Evaluation passed; execution seal pending" : "FAILED"}; ${run.counts.passed}/${run.counts.gate} selected cases. This is not a full Phase2 gate.\n\n` +
      run.problems.map((p) => `- ${p}\n`).join(""),
  );
  return result;
}
function checkedRun(loaded, value, { allowPending = false } = {}) {
  if (
    value?.kind !== "milestone-run" ||
    !isDeepStrictEqual(value.milestone, binding(loaded))
  )
    bad("not this milestone run");
  const { milestone: ignored, evaluationPassed, execution, ...plain } = value;
  const run = { ...plain, kind: "run" };
  const problems = validateRun(run);
  if (
    problems.length ||
    run.phase !== 2 ||
    run.list.sha256 !== loaded.sha256 ||
    run.workflow.attempt !== 1 ||
    run.run > loaded.milestone.runsPerTopology
  )
    bad("invalid milestone run binding");
  const expected = loaded.discovery.suites.filter(
    (s) =>
      loaded.list.suites
        .find((x) => x.id === s.id)
        ?.topologies?.includes(run.topology) ?? true,
  );
  for (const suite of expected) {
    const actual = run.cases.filter((c) => c.suite === suite.id);
    if (
      !isDeepStrictEqual(
        actual.map((c) => c.id).sort(),
        suite.cases.map((c) => c.id).sort(),
      )
    )
      bad("milestone verdict case set differs from frozen selection");
  }
  const ids = new Set();
  const planned = planOf(loaded.list, run.topology);
  for (const c of run.cases) {
    const key = `${c.suite}|${c.id}`;
    if (ids.has(key)) bad("milestone verdict contains duplicate cases");
    ids.add(key);
    const step = planned.find((s) => s.id === c.suite);
    if (
      !step ||
      (step.kind === "probes" &&
        !step.scripts.some((s) => c.file === `${step.dir}/${s.script}`))
    )
      bad("milestone result includes an unexpected suite/script");
    const exclusion = exclusionFor(loaded.list, c.id, run.topology);
    if (
      c.gate !== (exclusion === null) ||
      (c.excluded ?? null) !== (exclusion?.why ?? null)
    )
      bad("milestone result changed case eligibility");
    if (c.later || (c.gate && c.outcome !== "passed" && run.passed))
      bad("milestone verdict hides missing/skipped/retried/later cases");
  }
  const selected = run.cases.filter((c) => c.gate),
    failed = selected.filter((c) => c.outcome !== "passed");
  if (
    run.counts.gate !== selected.length ||
    run.counts.passed !== selected.length - failed.length ||
    run.counts.failed !== failed.length ||
    (run.passed && (failed.length || run.problems.length))
  )
    bad("milestone result has inconsistent outcome counts");
  for (const step of planned.filter((s) => s.kind === "probes"))
    for (const script of step.scripts)
      if (
        selected.filter(
          (c) =>
            c.suite === step.id && c.file === `${step.dir}/${script.script}`,
        ).length !== script.pass
      )
        bad("milestone probe count differs");
  if (run.exclusions.some((e) => e.status === "proposed"))
    bad("milestone rejects proposed exclusions");
  if (
    typeof evaluationPassed !== "boolean" ||
    evaluationPassed !== (failed.length === 0 && run.problems.length === 0)
  )
    bad("milestone evaluation flag differs");
  if (execution?.status === "pending") {
    if (!allowPending || !keys(execution, ["status"]) || run.passed)
      bad("milestone execution is not sealed");
  } else {
    if (
      !keys(execution, ["status", "receipt"]) ||
      execution.status !== "sealed"
    )
      bad("invalid milestone execution seal");
    const pending = {
      ...value,
      passed: false,
      execution: { status: "pending" },
    };
    validateReceipt(
      loaded,
      value,
      execution.receipt,
      sha(JSON.stringify(pending, null, 2) + "\n"),
    );
    if (
      run.passed !==
      (evaluationPassed &&
        Object.values(execution.receipt.checks).every(Boolean))
    )
      bad("milestone seal/outcome differs");
  }
  return run;
}

const checksValid = (checks) =>
  keys(checks, ["fixtures", "digests", "secretScan", "cleanup"]) &&
  Object.values(checks).every((v) => typeof v === "boolean");
const executionScope = (loaded, run) => ({
  milestone: binding(loaded),
  topology: run.topology,
  run: run.run,
  distribution: run.distribution,
  commits: run.commits,
  workflow: run.workflow,
  list: run.list,
});
function validateReceipt(loaded, run, receipt, digest) {
  if (
    !keys(receipt, ["schema", "kind", "scope", "evaluationSha256", "checks"]) ||
    receipt.schema !== 1 ||
    receipt.kind !== "milestone-execution-receipt" ||
    !checksValid(receipt.checks) ||
    !isDeepStrictEqual(receipt.scope, executionScope(loaded, run)) ||
    receipt.evaluationSha256 !== digest
  )
    bad("execution receipt scope/evaluation/checks differ");
}

/** Host status comes only after its actual scan and bounded cleanup, never from a test report. */
export function executionReceipt(loaded, runDir, checks) {
  if (!checksValid(checks)) bad("invalid execution checks");
  const bytes = readFileSync(path.join(runDir, "milestone-run.json"));
  const result = readJson(
    path.join(runDir, "milestone-run.json"),
    "pending milestone run",
  );
  checkedRun(loaded, result, { allowPending: true });
  if (
    result.execution.status !== "pending" ||
    sha(bytes) !== sha(JSON.stringify(result, null, 2) + "\n")
  )
    bad("not a canonical pending evaluation");
  return {
    schema: 1,
    kind: "milestone-execution-receipt",
    scope: executionScope(loaded, result),
    evaluationSha256: sha(bytes),
    checks,
  };
}

/** No pending or mismatched receipt is ever a passing retained integration result. */
export function sealMilestone(loaded, runDir, receipt) {
  const bytes = readFileSync(path.join(runDir, "milestone-run.json"));
  const result = readJson(
    path.join(runDir, "milestone-run.json"),
    "pending milestone run",
  );
  checkedRun(loaded, result, { allowPending: true });
  if (result.execution.status !== "pending")
    bad("milestone execution is already sealed");
  validateReceipt(loaded, result, receipt, sha(bytes));
  result.execution = { status: "sealed", receipt };
  result.passed =
    result.evaluationPassed && Object.values(receipt.checks).every(Boolean);
  checkedRun(loaded, result);
  writeFileSync(
    path.join(runDir, "milestone-run.json"),
    JSON.stringify(result, null, 2) + "\n",
  );
  writeFileSync(
    path.join(runDir, "summary.md"),
    `## Milestone ${loaded.milestone.name}: ${result.topology} run ${result.run}\n\n${result.passed ? "Passed selected integration" : "FAILED"}; execution sealed. This is not a full Phase2 gate.\n`,
  );
  return result;
}
export function mergeMilestone(loaded, values, now = new Date()) {
  for (const value of values)
    if (
      value?.kind === "milestone" &&
      (!isDeepStrictEqual(value.milestone, binding(loaded)) ||
        !Array.isArray(value.runs))
    )
      bad("aggregate milestone scope differs");
  const originals = values.flatMap((value) =>
    value?.kind === "milestone" ? value.runs : [value],
  );
  const runs = originals.map((v) => checkedRun(loaded, v));
  if (!runs.length) bad("no milestone runs");
  const cohort = (r) =>
    JSON.stringify([
      r.distribution,
      r.commits,
      r.workflow.runId,
      r.workflow.attempt,
      r.list,
    ]);
  if (new Set(runs.map(cohort)).size !== 1) bad("milestone cohort differs");
  const slots = new Set(runs.map((r) => `${r.topology}|${r.run}`));
  if (slots.size !== runs.length) bad("duplicate milestone run slot");
  let aggregate;
  if (loaded.milestone.runsPerTopology === 2)
    aggregate = merge(runs, loaded.list.topologies, now);
  else {
    const reasons = [];
    for (const t of loaded.list.topologies) {
      const r = runs.find((r) => r.topology === t && r.run === 1);
      if (!r?.passed) reasons.push(`${t}: missing or failed first run`);
    }
    aggregate = {
      schema: 1,
      phase: 2,
      passed: reasons.length === 0,
      reasons,
      generatedAt: now.toISOString(),
      distribution: runs[0].distribution,
      commits: runs[0].commits,
      topologies: Object.fromEntries(
        loaded.list.topologies.map((t) => [
          t,
          { passed: runs.some((r) => r.topology === t && r.passed) },
        ]),
      ),
    };
  }
  return {
    ...aggregate,
    kind: "milestone",
    milestone: binding(loaded),
    runs: originals,
  };
}
