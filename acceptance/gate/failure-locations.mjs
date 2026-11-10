#!/usr/bin/env node
// Closed facts about a run's failed gate cases, for a run whose output may not leave the runner
// (gate.sh: an incomplete secret scan). Each failed case gives its suite (an id of the gate list),
// its file (a regular file of this checkout, in that suite's folder), the line its test is declared on (a number) and
// its outcome (a fixed word). No title, error message or log text, so nothing a test wrote,
// secret or not, leaves with it; a value that is not such a fact is null.
//
//   failure-locations.mjs --run-dir <dir> [--list <gate list>] [--root <kn-dev checkout>]
//
// Reads <dir>/verdict.json and the failed Playwright suites' <dir>/<suite>/results.json, and
// prints {"kind":"failed-case-locations","failed":<n>,"cases":[{suite,file,line,outcome}…]}:
// the first 50 failed cases. Exit 0; 2 on a usage error or an unreadable list or verdict.
import { lstatSync } from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";
import { GATE_DIR, kindOf, loadList, REPO_ROOT } from "./lib/list.mjs";
import { readJson, testsOf } from "./lib/run.mjs";

const OUTCOMES = new Set(["failed", "timedOut", "interrupted", "skipped", "not-run", "missing", "flaky", "retried", "expected-failure", "unresolved"]);
const FILE = /^[A-Za-z0-9_./-]+$/;
const LIMIT = 50;

function checkoutFile(file, suite, root) {
  if (typeof file !== "string" || !FILE.test(file) || !file.startsWith(`${suite.dir}/`)) return null;
  if (file.split("/").some((part) => part === "" || part === ".." || part === ".")) return null;
  try {
    return lstatSync(path.join(root, file)).isFile() ? file : null;
  } catch {
    return null;
  }
}

function declaredLines(suite, runDir) {
  const lines = new Map();
  try {
    for (const t of testsOf(readJson(path.join(runDir, suite.id, "results.json"), `suite ${suite.id}'s results`), suite)) lines.set(t.id, t.line);
  } catch {
    // No report: the lines stay null.
  }
  return lines;
}

/** The closed facts of `runDir`'s failed gate cases; see the header. */
export function failureLocations(list, runDir, root = REPO_ROOT) {
  const run = readJson(path.join(runDir, "verdict.json"), "the run verdict");
  const failed = (run.cases ?? []).filter((c) => c.gate && c.outcome !== "passed");
  const bySuite = new Map();
  const cases = failed.slice(0, LIMIT).map((c) => {
    const suite = list.suites.find((s) => s.id === c.suite);
    const outcome = OUTCOMES.has(c.outcome) ? c.outcome : "other";
    if (suite === undefined) return { suite: null, file: null, line: null, outcome };
    let line = null;
    if (kindOf(suite) === "playwright") {
      if (!bySuite.has(suite.id)) bySuite.set(suite.id, declaredLines(suite, runDir));
      const declared = bySuite.get(suite.id).get(c.id);
      if (Number.isSafeInteger(declared) && declared > 0) line = declared;
    }
    return { suite: suite.id, file: checkoutFile(c.file, suite, root), line, outcome };
  });
  return { kind: "failed-case-locations", failed: failed.length, cases };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const { values } = parseArgs({ options: { list: { type: "string" }, "run-dir": { type: "string" }, root: { type: "string" } } });
    if (!values["run-dir"]) throw new Error("usage: failure-locations.mjs --run-dir <dir> [--list <gate list>] [--root <dir>]");
    const root = values.root ? path.resolve(values.root) : REPO_ROOT;
    const { list } = loadList(values.list ?? path.join(GATE_DIR, "p1.yaml"), root);
    process.stdout.write(`${JSON.stringify(failureLocations(list, values["run-dir"], root))}\n`);
  } catch {
    // Fixed words only: the error could name a path or a value.
    process.stderr.write("failure-locations: unusable input\n");
    process.exit(2);
  }
}
