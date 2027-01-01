// gate.json: the run verdicts of every topology merged (kn-dev spec p1/12, R6, R7, R20, D7).
//
// A job is one topology's runs in one workflow run attempt. It passes when its runs 1 and 2 both
// passed on one distribution.yaml hash and one tests commit (two consecutive clean runs; a failed
// run ends the job, so a job with a failed run never passes). The tests commit is the kn-dev commit
// the gate ran from (its acceptance/ suites), or, in a run recorded before the suites moved to
// kn-dev, its kn-acceptance commit. The gate passes when every topology has a passing job on the
// same hash and tests commit, and none of those runs'
// exclusions waits for approval. The jobs may come from different attempts: a split-only failure
// reruns only split. Phase 5 also has an explicitly verified split-only fixture source binding
// (p5/23 R4a), handled separately below.
//
// A grouped list (kn-dev spec p6/11 C3) merges one group at a time (`group`): its runs pair by the
// group's hash (and its needs' hashes) in place of the list's, a run counts as passed for it when
// the group passed in it and its execution checks all held, and the two runs of a job resolve the
// same selection of the group's and its needs' entries. A list edit that leaves the group alone
// leaves its evidence valid.
import { checkExecution } from "./execution.mjs";
import { InputError, schemaValidator } from "./list.mjs";
import { readJson } from "./run.mjs";
import { isDeepStrictEqual } from "node:util";

const validateRun = schemaValidator("gate-result.schema.json", "#/$defs/run");
const validateGate = schemaValidator("gate-result.schema.json");

/** Run verdicts from verdict.json and gate.json files (a gate.json contributes its runs). */
export function runsFrom(files) {
  const runs = [];
  for (const file of files) {
    const value = readJson(file, "a verdict or gate result");
    const found = value.kind === "gate" ? value.runs : value.kind === "run" ? [value] : null;
    if (found === null) throw new InputError(`${file} is neither a run verdict nor a gate.json`);
    for (const run of found) {
      const problems = validateRun(run);
      if (problems.length > 0) throw new InputError(`${file}: a run breaks the schema: ${problems.join("; ")}`);
      checkExecution(run);
      runs.push(run);
    }
  }
  const unique = new Map();
  for (const run of runs) {
    const key = `${run.topology}|${run.workflow.runId}|${run.workflow.attempt}|${run.run}`;
    const previous = unique.get(key);
    if (previous && !isDeepStrictEqual(previous, run)) throw new InputError(`conflicting verdicts for ${key}`);
    unique.set(key, run);
  }
  return [...unique.values()].sort((a, b) => a.finishedAt.localeCompare(b.finishedAt));
}

/**
 * How runs are judged: the whole list (`group` null) or one group of it, `{ name, members, suites }`
 * (members: the group and its needs; suites: their entries' ids).
 */
function judge(group) {
  const bound = group === null
    ? (run) => run.list.sha256
    : (run) => group.members.map((m) => `${m}=${run.groups?.[m]?.hash ?? "-"}`).join(",");
  const pairKey = (run) => `${run.phase}|${run.distribution.sha256}|${run.commits.knAcceptance ?? run.commits.knDev}|${bound(run)}`;
  // A group's run passed when the group passed in it and every execution check held (the seal's;
  // checkExecution refuses a run without one, except historical Phase 1 runs, which have no groups).
  const passed = group === null
    ? (run) => run.passed
    : (run) => run.groups?.[group.name]?.passed === true && (run.execution === undefined || Object.values(run.execution.receipt?.checks ?? { sealed: false }).every(Boolean));
  // Topologies may have different approved exclusions. Within one topology pair the
  // resolved selection must be identical, including cases excluded or tagged as later.
  const selectionKey = (run) => JSON.stringify(run.cases.filter((c) => group === null || group.suites.includes(c.suite)).map((c) =>
    [c.suite, c.id, c.gate, c.excluded ?? null, c.later ?? null, c.notGated ?? null],
  ).sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b))));
  const ref = (run) => ({ runId: run.workflow.runId, attempt: run.workflow.attempt, run: run.run, passed: passed(run) });
  return { pairKey, passed, selectionKey, ref };
}

/** Each job's result: passed, or why not. */
function jobsOf(runs, { pairKey, passed, selectionKey }) {
  const jobs = new Map();
  for (const run of runs) {
    const key = `${run.topology}|${run.workflow.runId}|${run.workflow.attempt}`;
    if (!jobs.has(key)) jobs.set(key, { topology: run.topology, runs: [] });
    jobs.get(key).runs.push(run);
  }
  return [...jobs.values()].map((job) => {
    job.runs.sort((a, b) => a.run - b.run);
    const first = job.runs.find((r) => r.run === 1);
    const second = job.runs.find((r) => r.run === 2);
    const failed = job.runs.find((r) => !passed(r));
    let reason = null;
    if (failed) reason = `run ${failed.run} of ${failed.workflow.runId}/${failed.workflow.attempt} failed`;
    else if (!first || !second) reason = `job ${job.runs[0].workflow.runId}/${job.runs[0].workflow.attempt} has no ${first ? "second" : "first"} run`;
    else if (pairKey(first) !== pairKey(second)) reason = `runs 1 and 2 of ${first.workflow.runId}/${first.workflow.attempt} ran different distributions or tests commits or gate lists`;
    else if (selectionKey(first) !== selectionKey(second)) reason = `runs 1 and 2 of ${first.workflow.runId}/${first.workflow.attempt} resolved different case selections`;
    return { ...job, passed: reason === null, reason, key: first ? pairKey(first) : null, finishedAt: job.runs.at(-1).finishedAt };
  });
}

/** Merges run verdicts into a gate result. `topologies` are the ones the gate needs. */
export function merge(runs, topologies, now = new Date(), group = null) {
  const result = mergeEvaluations(runs, topologies, now, group);
  for (const run of runs) checkExecution(run);
  return result;
}

/** Merge a verified split-only fixture proof, retaining every original receipt (p5/23 R4a).
 * The CLI recomputes the proof from Git; each topology still passes as an ordinary two-run job.
 */
export function mergeSplitFixtureReuse(runs, proof, now = new Date()) {
  if (proof.baseCommit === proof.targetCommit || proof.previous.runId === proof.split.runId) {
    throw new InputError("split fixture evidence requires distinct source commits and official workflow runs");
  }
  const prior = runs.filter((run) => run.topology === "all-in-one");
  const split = runs.filter((run) => run.topology === "split");
  if (prior.length !== 2 || split.length < 1 || split.length > 2 || runs.length !== prior.length + split.length) {
    throw new InputError("split fixture evidence requires the original all-in-one pair and this split job's verdicts");
  }
  for (const [topology, receipts, commit, workflow] of [
    ["all-in-one", prior, proof.baseCommit, proof.previous],
    ["split", split, proof.targetCommit, proof.split],
  ]) {
    for (const run of receipts) {
      if (run.phase !== 5 || run.commits.knDev !== commit || run.commits.knAcceptance !== undefined
          || run.distribution.sha256 !== proof.distributionSha256 || run.list.sha256 !== proof.listSha256
          || run.workflow.runId !== workflow.runId || run.workflow.attempt !== workflow.attempt
          || !isDeepStrictEqual(run.distribution, split[0].distribution) || !isDeepStrictEqual(run.list, split[0].list)
          || run.execution?.status !== "sealed") {
        throw new InputError(`split fixture evidence contains a receipt outside the bound ${topology} job`);
      }
    }
  }
  const allInOne = merge(prior, ["all-in-one"], now);
  if (!allInOne.passed) throw new InputError("the original official all-in-one pair did not pass");
  const fresh = merge(split, ["split"], now);
  const gate = {
    ...fresh,
    topologies: { ...allInOne.topologies, ...fresh.topologies },
    splitFixtureReuse: proof,
    runs,
  };
  const problems = validateGate(gate);
  if (problems.length > 0) throw new InputError(`split fixture evidence breaks the schema: ${problems.join("; ")}`);
  return gate;
}

/** Shared pure evaluator. Milestone callers verify their own distinct execution receipts. */
export function mergeEvaluations(runs, topologies, now = new Date(), group = null) {
  if (runs.length === 0) throw new InputError(group ? `no run verdict of group ${group.name} to merge` : "no run verdicts to merge");
  const phases = new Set(runs.map((r) => r.phase));
  if (phases.size !== 1) throw new InputError(`the verdicts are of different phases (${[...phases].join(", ")})`);
  const judged = judge(group);
  const { pairKey, ref } = judged;
  const jobs = jobsOf(runs, judged);
  const passing = jobs.filter((j) => j.passed);
  // The newest key on which every topology has a passing job.
  const keys = [...new Set(passing.map((j) => j.key))].filter((key) => topologies.every((t) => passing.some((j) => j.topology === t && j.key === key)));
  const latest = (list) => list.reduce((a, b) => (b.finishedAt > a.finishedAt ? b : a));
  const key = keys.length > 0 ? keys.map((k) => ({ k, at: latest(passing.filter((j) => j.key === k)).finishedAt })).sort((a, b) => b.at.localeCompare(a.at))[0].k : null;

  const reasons = [];
  const result = {};
  for (const topology of topologies) {
    const mine = jobs.filter((j) => j.topology === topology);
    const chosen = key ? latest(passing.filter((j) => j.topology === topology && j.key === key)) : mine.length > 0 ? latest(mine) : null;
    if (chosen === null) {
      result[topology] = { passed: false, runs: [], reason: "no run of this topology" };
      reasons.push(`${topology}: no run`);
      continue;
    }
    const passedHere = key !== null;
    let reason = chosen.reason;
    if (!passedHere && chosen.passed) reason = "passed, but not on a distribution and tests commit every other topology passed on";
    result[topology] = { passed: passedHere, runs: chosen.runs.map(ref), ...(reason && !passedHere ? { reason } : {}) };
    if (!passedHere) reasons.push(`${topology}: ${reason}`);
  }

  const basis = key ? runs.filter((r) => pairKey(r) === key && topologies.some((t) => result[t].runs.some((x) => x.runId === r.workflow.runId && x.attempt === r.workflow.attempt && x.run === r.run && r.topology === t))) : [runs.at(-1)];
  const proposed = new Set(basis.flatMap((r) => r.exclusions.filter((e) => e.status === "proposed").map((e) => e.case)));
  if (key !== null && proposed.size > 0) reasons.push(`exclusions wait for approval (spec Q1): ${[...proposed].join("; ")}`);
  const reference = key ? basis[0] : runs.at(-1);
  const gate = {
    schema: 1,
    kind: "gate",
    phase: runs[0].phase,
    passed: reasons.length === 0,
    reasons,
    generatedAt: now.toISOString(),
    distribution: reference.distribution,
    commits: reference.commits,
    topologies: result,
    ...(group === null ? {} : {
      group: {
        name: group.name,
        hash: group.hash,
        slices: group.slices,
        suites: group.own,
        needs: Object.fromEntries(group.members.filter((m) => m !== group.name).map((m) => [m, {
          hash: reference.groups?.[m]?.hash ?? group.hashes[m],
          passed: basis.length > 0 && basis.every((r) => r.groups?.[m]?.passed === true),
        }])),
      },
    }),
    runs,
  };
  const problems = validateGate(gate);
  if (problems.length > 0) throw new Error(`internal: gate.json breaks its schema: ${problems.join("; ")}`);
  return gate;
}
