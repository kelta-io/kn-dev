// The gate list (acceptance/gate/p<phase>.yaml): loading, validation, the plan of one topology, the
// exclusion patterns (kn-dev spec p1/12, "The gate list", R1, R5, R8, R9), and the later-phase
// rule: a case tagged for a later phase's slice is out of the gate without an exclusion (README →
// Later-phase cases; Craig, 2026-11-02).
import { createHash } from "node:crypto";
import { accessSync, constants, existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import Ajv2020 from "ajv/dist/2020.js";
import YAML from "yaml";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const GATE_DIR = path.resolve(HERE, "..");
/** The kn-dev root: acceptance/gate/lib/../../.. */
export const REPO_ROOT = path.resolve(GATE_DIR, "../..");

/** An error in an input (the list, a run directory file): verdict.mjs exits 2 on it. */
export class InputError extends Error {}

const ajv = new Ajv2020({ allErrors: true, strict: true, validateFormats: false });

/** A compiled validator of one of acceptance/gate/schema/*.json. */
export function schemaValidator(file, ref) {
  const schema = JSON.parse(readFileSync(path.join(GATE_DIR, "schema", file), "utf-8"));
  if (!ajv.getSchema(schema.$id)) ajv.addSchema(schema);
  const validate = ajv.getSchema(ref ? `${schema.$id}${ref}` : schema.$id);
  if (!validate) throw new Error(`no schema ${file}${ref ?? ""}`);
  return (value) => {
    if (validate(value)) return [];
    return validate.errors.map((e) => `${e.instancePath || "/"} ${e.message}${e.params?.allowedValues ? ` (${e.params.allowedValues.join(", ")})` : ""}`);
  };
}

const validateListSchema = schemaValidator("gate-list.schema.json");

/** The suite kind of a list entry. */
export function kindOf(suite) {
  return suite.probes ? "probes" : "playwright";
}

/**
 * A case-id pattern as a RegExp: '*' matches any text, ' › ' included; everything else is literal.
 * The whole id must match.
 */
export function patternOf(pattern) {
  const literal = pattern.split("*").map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(`^${literal.join(".*")}$`, "s");
}

/** The exclusion that applies to `caseId` on `topology`, or null. */
export function exclusionFor(list, caseId, topology) {
  for (const exclusion of list.exclude) {
    if (exclusion.topologies && !exclusion.topologies.includes(topology)) continue;
    if (patternOf(exclusion.case).test(caseId)) return exclusion;
  }
  return null;
}

/**
 * A slice tag as Playwright reports it, without '@': `p<phase>-<nn>`, as `p2-05` or `p2-09a`. The
 * suites set it with `forSlice('p2/05')` (their support/slices.ts), the same call that skips the
 * case until the stack has built the slice.
 */
export const SLICE_TAG = /^p([1-9][0-9]*)-([0-9]{2}[a-z]?)$/;

/**
 * A case's slice tags against the gate's phase: `later` is `{ phase, slices }` when the latest
 * phase among them is after `gatePhase` (the slices of that phase), else null; `malformed` lists
 * tags that start like a slice tag (`p` and a digit) and are not one.
 */
export function laterPhaseOf(tags, gatePhase) {
  const slices = [];
  const malformed = [];
  for (const tag of tags ?? []) {
    const match = SLICE_TAG.exec(tag);
    if (match) slices.push({ phase: Number(match[1]), tag });
    else if (/^p[0-9]/.test(tag)) malformed.push(tag);
  }
  const phase = Math.max(0, ...slices.map((s) => s.phase));
  const later = phase > gatePhase ? { phase, slices: slices.filter((s) => s.phase === phase).map((s) => s.tag) } : null;
  return { later, malformed };
}

/**
 * Checks what the schema cannot: unique suite ids, folders and scripts that exist, a reason for
 * every topology a suite does not run on, and exclusion topologies the list runs. Returns the problems; empty means valid.
 */
export function listProblems(list, root = REPO_ROOT) {
  const problems = validateListSchema(list);
  if (problems.length > 0) return problems;
  if (list.env?.KN_GATE_OPERATION_SCOPE !== undefined || list.suites.some(s => s.env?.KN_GATE_OPERATION_SCOPE !== undefined)) problems.push("operation scope cannot be authored in a gate list");
  if (list.env?.KN_PHASE !== String(list.phase)) problems.push("env.KN_PHASE must match the gate phase");
  const seen = new Set();
  for (const suite of list.suites) {
    const where = `suite ${suite.id}`;
    if (suite.env?.KN_PHASE !== undefined && suite.env.KN_PHASE !== String(list.phase)) {
      problems.push(`${where}: KN_PHASE must match the gate phase`);
    }
    if (seen.has(suite.id)) problems.push(`${where}: the id is used twice`);
    seen.add(suite.id);
    if (!existsSync(path.join(root, suite.dir))) problems.push(`${where}: no folder ${suite.dir}`);
    for (const topology of suite.topologies ?? []) {
      if (!list.topologies.includes(topology)) problems.push(`${where}: topology ${topology} is not in the list's topologies`);
    }
    if (kindOf(suite) === "playwright") {
      if (!existsSync(path.join(root, suite.dir, suite.config ?? "playwright.config.ts"))) problems.push(`${where}: no owned Playwright config`);
      for (const selected of [...(suite.files ?? []), ...(suite.config ? [suite.config] : [])]) {
        try {
          const owner = realpathSync(path.join(root, suite.dir));
          const actual = realpathSync(path.join(owner, selected));
          if (!actual.startsWith(`${owner}${path.sep}`)) problems.push(`${where}: selected path escapes its suite`);
        } catch { problems.push(`${where}: selected file ${selected} does not exist`); }
      }
    } else {
      for (const script of Object.keys(suite.probes)) {
        const file = path.join(root, suite.dir, script);
        try {
          accessSync(file, constants.X_OK);
        } catch {
          problems.push(`${where}: ${suite.dir}/${script} is missing or not executable`);
        }
      }
    }
    // A suite that skips a topology needs an exclusion that says why, for each of its files.
    for (const topology of list.topologies) {
      if (!suite.topologies || suite.topologies.includes(topology)) continue;
      const probes = kindOf(suite) === "probes" ? Object.keys(suite.probes) : [suite.testDir ?? "tests"];
      for (const file of probes) {
        const covered = list.exclude.some(
          (e) => (!e.topologies || e.topologies.includes(topology)) && patternOf(e.case).test(`${suite.dir}/${file} › any case`),
        );
        if (!covered) problems.push(`${where}: it does not run on ${topology}; an exclusion of ${suite.dir}/${file} › * on ${topology} must say why`);
      }
    }
  }
  for (const [i, exclusion] of list.exclude.entries()) {
    for (const topology of exclusion.topologies ?? []) {
      if (!list.topologies.includes(topology)) problems.push(`exclude[${i}]: topology ${topology} is not in the list's topologies`);
    }
  }
  return problems;
}

/** Reads and validates a gate list; throws InputError with every problem. */
export function loadList(file, root = REPO_ROOT) {
  let text;
  try {
    text = readFileSync(file, "utf-8");
  } catch (error) {
    throw new InputError(`cannot read the gate list ${file}: ${error.message}`);
  }
  let list;
  try {
    list = YAML.parse(text, { prettyErrors: true });
  } catch (error) {
    throw new InputError(`${file} is not YAML: ${error.message}`);
  }
  const problems = listProblems(list, root);
  // gate.yml's plan job budgets each run from it (spec p3/16 C6). A milestone's selection shares
  // this schema and never runs in gate.yml, so the schema leaves `run` optional.
  if (problems.length === 0 && list.timeouts.run === undefined) problems.push("/timeouts must have required property 'run'");
  if (problems.length > 0) throw new InputError(`${file} is not a valid gate list:\n  ${problems.join("\n  ")}`);
  return {
    list,
    path: path.relative(root, path.resolve(file)) || file,
    sha256: createHash("sha256").update(text).digest("hex"),
  };
}

/** A Playwright entry's case selection: its `--grep` or `--grep-invert` (a pass of its own). */
export function selectionOf(suite) {
  const args = [...(suite.files ?? [])];
  if (suite.config !== undefined) args.push(`--config=${suite.config}`);
  if (suite.grep !== undefined) args.push(`--grep=${suite.grep}`);
  if (suite.grepInvert !== undefined) args.push(`--grep-invert=${suite.grepInvert}`);
  return args;
}

/**
 * The suites of one topology, in run order, as gate.sh runs them: the merged environment
 * (list, then suite), the Playwright arguments or the probe scripts, and each step's timeout.
 */
export function planOf(list, topology) {
  if (!list.topologies.includes(topology)) throw new InputError(`topology ${topology} is not in the list (${list.topologies.join(", ")})`);
  const steps = [];
  for (const suite of list.suites) {
    if (suite.topologies && !suite.topologies.includes(topology)) continue;
    const env = { ...list.env, ...(suite.env ?? {}) };
    if (kindOf(suite) === "playwright") {
      const args = ["--retries=0", ...selectionOf(suite)];
      steps.push({ id: suite.id, kind: "playwright", dir: suite.dir, env, args, cases: suite.cases, timeout: suite.timeout, ...(suite.fixture ? { fixture: suite.fixture } : {}) });
    } else {
      const scripts = Object.entries(suite.probes).map(([script, pass]) => ({ script, pass, timeout: list.timeouts.probe }));
      steps.push({ id: suite.id, kind: "probes", dir: suite.dir, env, scripts });
    }
  }
  return steps;
}
