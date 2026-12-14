// The gate list's case counts against the suites themselves: every Playwright entry's `cases` must
// equal what `playwright test --list` names for it, with the gate's environment (the list's `env`
// and the entry's, KN_SLICES unset) and the entry's --grep or --grep-invert. kn-dev's acceptance
// workflow runs this on every pull request, so a count that drifts from the tests cannot merge; the
// gate's resolve step checks the same count again at run time (README → The gate list).
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import path from "node:path";
import { exclusionFor, InputError, kindOf, laterPhaseOf, selectionOf, SLICE_TAG } from "./list.mjs";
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
    rows.push({ id: suite.id, dir: suite.dir, expected: suite.cases, listed: listed.length, later: later.length, gate, ids: listed.map((t) => t.id),
      ...(list.groups ? { group: suite.group, notGated: notGated.length, problems } : {}) });
  }
  return rows;
}

/**
 * The Playwright suite folders of acceptance/ (each holds a playwright.config.ts), relative to root.
 * The gate's own folder has no config and is not one.
 */
export function suiteFolders(root) {
  const base = path.join(root, "acceptance");
  if (!existsSync(base)) return [];
  return readdirSync(base, { withFileTypes: true })
    .filter((d) => d.isDirectory() && existsSync(path.join(base, d.name, "playwright.config.ts")))
    .map((d) => `acceptance/${d.name}`)
    .sort();
}

/**
 * `wholePhase: true` (kn-dev spec p9/14 C2): every case of the list's phase, in any suite folder,
 * is selected by exactly one entry. Lists every folder of `folders` with `--grep @p<phase>-` and the
 * list's env, keeps the cases tagged for a slice of the phase, and refuses one no entry's listing
 * (the `ids` of `rows`) holds, or one two entries hold. Only `counts` runs it, in the acceptance
 * workflow, where every folder is installed; the gate's resolve step never scans (R2).
 */
export function wholePhaseProblems(loaded, root, rows, lister = listWithPlaywright, folders = suiteFolders(root)) {
  const { list } = loaded;
  if (list.wholePhase !== true) return [];
  const owners = new Map();
  for (const row of rows) for (const id of row.ids ?? []) owners.set(id, [...(owners.get(id) ?? []), row.id]);
  const problems = [];
  for (const dir of folders) {
    const scan = { id: `scan-${path.basename(dir)}`, dir, grep: `@p${list.phase}-` };
    // A folder with no case of the phase lists none: --pass-with-no-tests keeps that an answer.
    const report = lister(root, scan, { ...list.env }, ["--pass-with-no-tests"]);
    // The folder's testDir, from the report: `tests` in most suites, `.` in tenant-modules.
    const rootDir = String(report.config?.rootDir ?? "").replace(/\\/g, "/").replace(/\/$/, "");
    const at = rootDir.lastIndexOf(`/${dir}`);
    const testDir = at >= 0 ? rootDir.slice(at + dir.length + 2) || "." : "tests";
    for (const t of testsOf(report, { ...scan, testDir })) {
      const ofPhase = (t.tags ?? []).some((tag) => Number(SLICE_TAG.exec(tag)?.[1]) === list.phase);
      if (!ofPhase) continue;
      const by = owners.get(t.id) ?? [];
      if (by.length === 0) problems.push(`${t.id}: a Phase ${list.phase} case no entry of ${loaded.path} selects (wholePhase)`);
      else if (by.length > 1) problems.push(`${t.id}: selected by ${by.length} entries (${by.join(", ")}); one entry selects each case (wholePhase)`);
    }
  }
  return problems;
}

/** The rows as a table, and one line per entry whose count is wrong, naming the right number. */
export function countsReport(loaded, rows, scanned = []) {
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
  fixes.push(...scanned);
  return { text: lines.join("\n"), fixes };
}
