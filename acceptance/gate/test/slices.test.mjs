// The suites' forSlice (support/slices.ts), the one call that tags a case for its slice and skips
// it until the stack has built it (README → Later-phase cases). The verdict reads the tag; these
// check the tag and the skip it makes, and that every acceptance/ suite's file only re-exports the
// one source, acceptance/support/slices.ts.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import { REPO_ROOT, SLICE_TAG } from "../lib/list.mjs";

const KN_COPY = path.join(REPO_ROOT, "acceptance/support/slices.ts");
/** What each suite's support/slices.ts is: a re-export of the one source, and nothing else. */
const RE_EXPORT = `// The one source is acceptance/support/slices.ts; acceptance/gate's test/slices.test.mjs checks this file.
export { forSlice, sliceBuilt } from '../../support/slices';
`;
/** The suites that tag cases for a slice; each re-exports acceptance/support/slices.ts. */
const KN_SUITES = ["acceptance/api", "acceptance/app-profile", "acceptance/auth", "acceptance/authz", "acceptance/automation", "acceptance/config", "acceptance/edge", "acceptance/identity", "acceptance/metadata-contract", "acceptance/modules", "acceptance/org-tree", "acceptance/platform", "acceptance/platform-modules", "acceptance/tenant-modules", "acceptance/ui", "acceptance/ui-runtime"];

/** forSlice(slice) and sliceBuilt(slice) of the one source, in a Node process with `env` only. */
function call(slice, env) {
  const script = `const m = await import(${JSON.stringify(KN_COPY)});
let out;
try { out = { details: m.forSlice(${JSON.stringify(slice)}), built: m.sliceBuilt(${JSON.stringify(slice)}) }; }
catch (error) { out = { error: error.message }; }
console.log(JSON.stringify(out));`;
  const result = spawnSync(process.execPath, ["--no-warnings", "--input-type=module", "-e", script], {
    encoding: "utf-8",
    env: { PATH: process.env.PATH, ...env },
  });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}

/** The .ts files under `dirs` of a suite, as paths relative to it. */
function sourceFiles(root, dirs) {
  const files = [];
  const walk = (dir) => {
    for (const entry of readdirSync(path.join(root, dir), { withFileTypes: true })) {
      const rel = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(rel);
      else if (entry.isFile() && entry.name.endsWith(".ts")) files.push(rel);
    }
  };
  for (const dir of dirs) if (existsSync(path.join(root, dir))) walk(dir);
  return files;
}

describe("support/slices.ts", () => {
  test("every suite that tags a slice re-exports the one source", () => {
    for (const suite of KN_SUITES) {
      const file = path.join(REPO_ROOT, suite, "support/slices.ts");
      assert.ok(existsSync(file), `${suite}/support/slices.ts`);
      assert.equal(readFileSync(file, "utf-8"), RE_EXPORT, `${suite}/support/slices.ts is not the re-export`);
    }
    const withCopy = readdirSync(path.join(REPO_ROOT, "acceptance"), { withFileTypes: true })
      .filter((entry) => entry.isDirectory() && existsSync(path.join(REPO_ROOT, "acceptance", entry.name, "support/slices.ts")))
      .map((entry) => `acceptance/${entry.name}`);
    assert.deepEqual(withCopy.sort(), [...KN_SUITES].sort(), "a suite with support/slices.ts is missing from KN_SUITES");
  });

  test("a spec declares a later slice only through forSlice", () => {
    // The one way (README → Later-phase cases): no spec reads KN_SLICES or compares a p<n>/ id itself.
    const offenders = [];
    for (const suite of KN_SUITES) {
      for (const name of sourceFiles(path.join(REPO_ROOT, suite), ["support", "tests"])) {
        if (name.endsWith("support/slices.ts")) continue;
        const text = readFileSync(path.join(REPO_ROOT, suite, name), "utf-8");
        if (/['"`]p[2-9][/-][0-9]{2}[a-z]?['"`]/.test(text) && !/forSlice\(|sliceBuilt\(/.test(text)) {
          offenders.push(`${suite}/${name}`);
        }
      }
    }
    assert.deepEqual(offenders, [], "these files name a later slice without forSlice or sliceBuilt");
  });

  test("a later slice is tagged and skipped at a phase gate, with the reason naming it", () => {
    const { details, built } = call("p2/05", { KN_PHASE: "1" });
    assert.equal(built, false);
    assert.deepEqual(details, { tag: "@p2-05", annotation: { type: "skip", description: "runs when p2/05 lands (KN_PHASE=1, KN_SLICES=)" } });
    assert.match(details.tag.slice(1), SLICE_TAG);
  });

  test("a slice of the gate's phase runs at its gate, tagged", () => {
    assert.deepEqual(call("p2/05", { KN_PHASE: "2" }), { details: { tag: "@p2-05" }, built: true });
    assert.deepEqual(call("p2-09a", { KN_PHASE: "3" }), { details: { tag: "@p2-09a" }, built: true });
  });

  test("KN_SLICES names the slices of the current phase a stack has built, in either form", () => {
    assert.equal(call("p2/05", { KN_PHASE: "2", KN_SLICES: "p2/02" }).built, false);
    assert.equal(call("p2/05", { KN_PHASE: "2", KN_SLICES: "p2/02, P2-05" }).built, true);
    assert.equal(call("p2/09a", { KN_PHASE: "2", KN_SLICES: "p2/09a" }).built, true);
    assert.equal(call("p3/01", { KN_PHASE: "2" }).built, false);
  });

  test("a malformed slice id or KN_PHASE is refused, so the file does not load", () => {
    assert.match(call("p2/5", { KN_PHASE: "1" }).error, /"p2\/5" is not a slice id/);
    assert.match(call("p2/05", { KN_PHASE: "two" }).error, /KN_PHASE is "two"/);
  });
});
