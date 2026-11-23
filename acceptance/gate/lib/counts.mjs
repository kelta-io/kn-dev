// The gate list's case counts against the suites themselves: every Playwright entry's `cases` must
// equal what `playwright test --list` names for it, with the gate's environment (the list's `env`
// and the entry's, KN_SLICES unset) and the entry's --grep or --grep-invert. kn-dev's acceptance
// workflow runs this on every pull request, so a count that drifts from the tests cannot merge; the
// gate's resolve step checks the same count again at run time (README → The gate list).
import { spawnSync } from "node:child_process";
import path from "node:path";
import { exclusionFor, InputError, kindOf, laterPhaseOf, selectionOf } from "./list.mjs";
import { groupTagsOf, testsOf } from "./run.mjs";

/**
 * Runs `npx playwright test --list --reporter=json` for one entry in <root>/<dir> and returns the
 * report. Nothing runs: --list only loads the test files. A load error is an InputError.
 */
export function listWithPlaywright(root, suite, env, extraArgs = []) {
  const childEnv = { ...process.env, ...env };
  delete childEnv.KN_SLICES;
  delete childEnv.PLAYWRIGHT_JSON_OUTPUT_NAME;
  const args = ["playwright", "test", "--list", "--reporter=json", ...selectionOf(suite), ...extraArgs];
  const run = spawnSync("npx", args, { cwd: path.join(root, suite.dir), env: childEnv, encoding: "utf-8", maxBuffer: 256 * 1024 * 1024 });
  const tail = (text) => String(text ?? "").trim().split("\n").slice(-20).join("\n");
  if (run.error) throw new InputError(`suite ${suite.id}: cannot run npx playwright in ${suite.dir}: ${run.error.message}`);
  let report;
  try {
    report = JSON.parse(run.stdout);
  } catch {
    throw new InputError(`suite ${suite.id}: playwright --list printed no JSON report (exit ${run.status}); is ${suite.dir} installed (npm ci)?\n${tail(run.stderr)}`);
  }
  const errors = (report.errors ?? []).map((e) => String(e.message ?? e).split("\n")[0]);
  if (run.status !== 0 || errors.length > 0) {
    throw new InputError(`suite ${suite.id}: playwright --list failed (exit ${run.status}): ${errors.join("; ") || tail(run.stderr)}`);
  }
  return report;
}

/**
 * Lists every Playwright entry of the list with `lister(root, suite, env)` and compares the count
 * with its `cases`. Returns one row per entry: the listed and expected counts, and the gate cases
 * per topology (listed, minus later-phase cases, minus the topology's exclusions).
 */
export function countsOf(loaded, root, lister = listWithPlaywright) {
  if (process.env.KN_GATE_OPERATION_SCOPE !== undefined) throw new InputError("ambient operation scope is forbidden");
  const { list } = loaded;
  const rows = [];
  for (const suite of list.suites) {
    if (kindOf(suite) !== "playwright") continue;
    const listed = testsOf(lister(root, suite, { ...list.env, ...(suite.env ?? {}) }), suite);
    const later = listed.filter((t) => laterPhaseOf(t.tags, list.phase).later !== null);
    // Grouped lists (spec p6/11 C2, C9): every other case is of this entry's group or not gated.
    const problems = [];
    const notGated = [];
    for (const t of listed) {
      if (later.includes(t)) continue;
      const grouped = groupTagsOf(list, suite, t);
      problems.push(...grouped.problems);
      if (grouped.notGated) notGated.push(t);
    }
    const gate = {};
    for (const topology of list.topologies) {
      if (suite.topologies && !suite.topologies.includes(topology)) continue;
      gate[topology] = listed.filter((t) => !later.includes(t) && !notGated.includes(t) && exclusionFor(list, t.id, topology) === null).length;
    }
    rows.push({ id: suite.id, dir: suite.dir, expected: suite.cases, listed: listed.length, later: later.length, gate,
      ...(list.groups ? { group: suite.group, notGated: notGated.length, problems } : {}) });
  }
  return rows;
}

/** The rows as a table, and one line per entry whose count is wrong, naming the right number. */
export function countsReport(loaded, rows) {
  const { list } = loaded;
  const grouped = list.groups !== undefined;
  const lines = [`suite | ${grouped ? "group | " : ""}listed | ${loaded.path} | later phase | ${grouped ? "not gated | " : ""}${list.topologies.map((t) => `gate cases ${t}`).join(" | ")}`];
  for (const row of rows) {
    const mark = row.listed === row.expected ? "" : "  <- differs";
    lines.push(`${row.id} | ${grouped ? `${row.group} | ` : ""}${row.listed} | ${row.expected} | ${row.later} | ${grouped ? `${row.notGated} | ` : ""}${list.topologies.map((t) => row.gate[t] ?? "-").join(" | ")}${mark}`);
  }
  const wrong = rows.filter((r) => r.listed !== r.expected);
  const fixes = wrong.map((r) => `set \`cases: ${r.listed}\` on ${r.id} in ${loaded.path} (it says ${r.expected})`);
  for (const row of rows) for (const problem of row.problems ?? []) fixes.push(problem);
  return { text: lines.join("\n"), fixes };
}
