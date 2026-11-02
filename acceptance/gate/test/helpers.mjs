// Shared fixtures for the acceptance/gate tests: a small gate list (fixtures/root/gate.yaml) and one
// passing split run (fixtures/run-split-1/), copied to a temporary directory per test so a test
// can craft a failure into it.
import { cpSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadList } from "../lib/list.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const FIXTURES = path.join(HERE, "fixtures");
export const ROOT = path.join(FIXTURES, "root");

export function fixtureList(file = path.join(ROOT, "gate.yaml")) {
  return loadList(file, ROOT);
}

export function tempDir(prefix = "kn-gate-") {
  return mkdtempSync(path.join(os.tmpdir(), prefix));
}

/** A copy of the passing run, with meta.json changed by `meta` (topology, run, workflow, …). */
export function runDir(meta = {}) {
  const dir = tempDir();
  cpSync(path.join(FIXTURES, "run-split-1"), dir, { recursive: true });
  if (Object.keys(meta).length > 0) editJson(dir, "meta.json", (m) => Object.assign(m, meta));
  return dir;
}

export function readJsonIn(dir, file) {
  return JSON.parse(readFileSync(path.join(dir, file), "utf-8"));
}

export function editJson(dir, file, change) {
  const value = readJsonIn(dir, file);
  const result = change(value) ?? value;
  writeFileSync(path.join(dir, file), `${JSON.stringify(result, null, 2)}\n`);
}

export function writeIn(dir, file, text) {
  writeFileSync(path.join(dir, file), text);
}

/** Every test of a Playwright report, depth first, with its title path. */
export function testsIn(report) {
  const out = [];
  const walk = (node, titles) => {
    for (const spec of node.specs ?? []) for (const test of spec.tests) out.push({ title: [...titles, spec.title].join(" › "), spec, test });
    for (const child of node.suites ?? []) walk(child, [...titles, child.title]);
  };
  for (const top of report.suites) walk(top, []);
  return out;
}

/** Changes the test titled `title` (path below the file) in <dir>/<file>. */
export function editTest(dir, file, title, change) {
  editJson(dir, file, (report) => {
    const found = testsIn(report).find((t) => t.title === title);
    if (!found) throw new Error(`no test ${title} in ${file}`);
    change(found.test, found.spec, report);
  });
}

export function attempt(status, retry = 0, extra = {}) {
  return {
    workerIndex: 0,
    parallelIndex: 0,
    status,
    duration: 50,
    errors: [],
    stdout: [],
    stderr: [],
    retry,
    startTime: "2026-11-01T10:00:00.000Z",
    annotations: [],
    attachments: [],
    ...extra,
  };
}
