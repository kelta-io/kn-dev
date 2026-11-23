// Shared fixtures for the acceptance/gate tests: a small gate list (fixtures/root/gate.yaml) and one
// passing split run (fixtures/run-split-1/), copied to a temporary directory per test so a test
// can craft a failure into it.
import { cpSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import YAML from "yaml";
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

/**
 * The fixture list as a grouped list (spec p6/11 C2): `core` (p1/01: demo), `api` (p1/02: contract
 * and both probes, needing core), and p1/03 not gated; `change` edits it before it is written.
 */
export function groupedList(change = () => {}) {
  const file = path.join(tempDir("kn-gate-grouped-"), "gate.yaml");
  writeFileSync(file, YAML.stringify(groupedListValue(change)));
  return loadList(file, ROOT);
}

/** groupedList's list as a value, unvalidated. */
export function groupedListValue(change = () => {}) {
  const list = YAML.parse(readFileSync(path.join(ROOT, "gate.yaml"), "utf-8"));
  list.groups = {
    core: { slices: ["p1/01"], needs: [], why: "the demo suite" },
    api: { slices: ["p1/02"], needs: ["core"], why: "the contract cases and the probes" },
  };
  list.notGated = [{ slice: "p1/03", why: "not built: waits for a product call" }];
  for (const suite of list.suites) suite.group = suite.id === "demo" ? "core" : "api";
  change(list);
  return list;
}

/** Tags every case of a Playwright report: demo's @p1-01, contract's @p1-02, unless `tags` says. */
export function tagReport(report, id, tags = (t) => t) {
  const walk = (node) => {
    for (const spec of node.specs ?? []) spec.tags = tags([...(spec.tags ?? []), id === "demo" ? "p1-01" : "p1-02"], spec);
    for (const child of node.suites ?? []) walk(child);
  };
  for (const top of report.suites ?? []) walk(top);
  return report;
}

/** A copy of the passing run with every Playwright case tagged for its group (tagReport). */
export function groupedRunDir(meta = {}, tags) {
  const dir = runDir(meta);
  for (const id of ["demo", "contract"]) {
    for (const file of ["list.json", "results.json"]) editJson(dir, `${id}/${file}`, (r) => tagReport(r, id, tags));
  }
  return dir;
}
