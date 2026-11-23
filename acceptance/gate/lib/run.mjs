// One run: resolve its gate cases before the suites start (R4), then judge the results (R2, R3,
// R5) into verdict.json and a Markdown summary (kn-dev spec p1/12, "What green means", "Results").
// A case is a gate case, a later-phase case (tagged for a later phase's slice: out by rule) or an
// excluded case (the list's `exclude:`), in that order of precedence.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { provisional } from "./execution.mjs";
import { caseBase, exclusionFor, groupHash, groupsClosure, InputError, kindOf, laterPhaseOf, planOf, schemaValidator, SLICE_TAG, sliceOfTag } from "./list.mjs";

const validateMeta = schemaValidator("gate-result.schema.json", "#/$defs/meta");
const validateImages = (value) =>
  Array.isArray(value) ? value.flatMap((image, i) => schemaValidator("gate-result.schema.json", "#/$defs/image")(image).map((p) => `[${i}]${p}`)) : ["/ must be an array"];
const validateRun = schemaValidator("gate-result.schema.json", "#/$defs/run");

export function readJson(file, what) {
  let text;
  try {
    text = readFileSync(file, "utf-8");
  } catch (error) {
    throw new InputError(`cannot read ${what} ${file}: ${error.message}`);
  }
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new InputError(`${what} ${file} is not JSON: ${error.message}`);
  }
}

/** <run dir>/meta.json, written by gate.sh before the run starts. */
export function readMeta(runDir) {
  const meta = readJson(path.join(runDir, "meta.json"), "the run's meta.json");
  const problems = validateMeta(meta);
  if (problems.length > 0) throw new InputError(`${runDir}/meta.json: ${problems.join("; ")}`);
  return meta;
}

/**
 * Every test of a Playwright JSON report (list or run), with its id: '<dir>/<testDir>/<file> ›
 * <describe…> › <title>' and its tags (the describes' included), without '@', as Playwright
 * reports them.
 */
export function testsOf(report, suite) {
  // testDir "." is the suite folder itself (spec p6/11 C10: acceptance/tenant-modules).
  const base = caseBase(suite);
  const rootDir = String(report.config?.rootDir ?? "");
  if (!rootDir.replace(/\\/g, "/").replace(/\/$/, "").endsWith(`/${base}`)) {
    throw new InputError(`suite ${suite.id}: the report's rootDir ${rootDir} is not ${base}`);
  }
  const out = [];
  const walk = (node, titles) => {
    for (const spec of node.specs ?? []) {
      for (const test of spec.tests ?? []) {
        const file = `${base}/${spec.file}`;
        const title = [...titles, spec.title].join(" › ");
        out.push({ file, title, id: `${file} › ${title}`, project: test.projectName ?? "", tags: spec.tags ?? [], line: spec.line, test });
      }
    }
    for (const child of node.suites ?? []) walk(child, child.file && child.title === child.file ? titles : [...titles, child.title]);
  };
  for (const top of report.suites ?? []) walk(top, []);
  // Two projects running one test would share an id: only then does the id name the project.
  const counts = new Map();
  for (const t of out) counts.set(t.id, (counts.get(t.id) ?? 0) + 1);
  for (const t of out) if (counts.get(t.id) > 1) t.id = `${t.id} [${t.project}]`;
  return out;
}

/** A Playwright test's outcome at the gate: `passed` only for one attempt that passed as expected. */
export function outcomeOf(test) {
  const results = test.results ?? [];
  const skip = (test.annotations ?? []).find((a) => a.type === "skip" || a.type === "fixme");
  if (test.expectedStatus === "failed") return { outcome: "expected-failure" };
  if (test.expectedStatus === "skipped" || results.some((r) => r.status === "skipped")) {
    return { outcome: "skipped", detail: skip?.description ?? (skip ? skip.type : undefined) };
  }
  if (results.length === 0) return { outcome: "not-run" };
  if (results.length > 1 || results.some((r) => (r.retry ?? 0) > 0)) {
    return { outcome: test.status === "flaky" ? "flaky" : "retried", detail: `${results.length} attempts` };
  }
  const [result] = results;
  if (result.status === "passed" && test.status === "expected") return { outcome: "passed" };
  const message = result.error?.message ?? result.errors?.[0]?.message;
  const detail = message ? String(message).replace(/\u001b\[[0-9;]*m/g, "").split("\n").find((l) => l.trim() !== "")?.slice(0, 300) : undefined;
  if (["failed", "timedOut", "interrupted"].includes(result.status)) return { outcome: result.status, detail };
  return { outcome: "failed", detail: detail ?? `status ${result.status}` };
}

/** One probe line: `PASS   <case>[ (<detail>)]`, `FAIL   <case>: <detail>`, `SKIP   <case>: <detail>`. */
export function probeLine(line) {
  const match = line.match(/^(PASS|FAIL|SKIP)\s+(.*)$/);
  if (!match) return null;
  const [, word, rest] = match;
  if (word === "PASS") {
    const detail = rest.match(/^(.*?) \((.*)\)$/);
    return { outcome: "passed", title: (detail ? detail[1] : rest).trim(), detail: detail?.[2] };
  }
  const colon = rest.indexOf(": ");
  return {
    outcome: word === "FAIL" ? "failed" : "skipped",
    title: (colon >= 0 ? rest.slice(0, colon) : rest).trim(),
    detail: colon >= 0 ? rest.slice(colon + 2).slice(0, 300) : undefined,
  };
}

/**
 * A case's slices against a grouped list (spec p6/11 C2, C9): `notGated` is `{ slices }` when every
 * slice tag of the list's phase names a not-gated slice; `problems` names a case of no slice of the
 * phase, of a slice in no group and not in `notGated`, or of another group's slice. Lists without
 * groups have neither.
 */
export function groupTagsOf(list, suite, test) {
  if (list.groups === undefined) return { notGated: null, problems: [] };
  const slices = (test.tags ?? []).filter((t) => Number(SLICE_TAG.exec(t)?.[1]) === list.phase).map(sliceOfTag);
  const notGated = new Set((list.notGated ?? []).map((n) => n.slice));
  const owners = new Map(Object.entries(list.groups).flatMap(([name, g]) => g.slices.map((slice) => [slice, name])));
  const problems = [];
  if (slices.length === 0) problems.push(`${test.id}: tagged for no Phase ${list.phase} slice, but group ${suite.group}'s entry ${suite.id} selects it`);
  for (const slice of slices) {
    if (notGated.has(slice)) continue;
    const owner = owners.get(slice);
    if (owner === undefined) problems.push(`${test.id}: slice ${slice} is in no group and not in notGated`);
    else if (owner !== suite.group) problems.push(`${test.id}: slice ${slice} is group ${owner}'s, but group ${suite.group}'s entry ${suite.id} selects it`);
  }
  const all = slices.length > 0 && slices.every((s) => notGated.has(s));
  return { notGated: all ? { slices } : null, problems };
}

/** The hint for a gate case whose list-time skip names a slice ("runs when p2/04 lands"): its tag. */
function tagHint(description) {
  const slice = /\bp([1-9][0-9]*)[/-]([0-9]{2}[a-z]?)\b/.exec(description ?? "");
  return slice ? `; a case that waits for slice p${slice[1]}/${slice[2]} takes forSlice("p${slice[1]}/${slice[2]}") (acceptance/gate/README.md → Later-phase cases)` : "";
}

/**
 * Resolves the run's gate cases from <run dir>/<suite>/list.json (`playwright test --list
 * --reporter=json` with the plan's arguments) and the list's probe counts, and writes
 * <run dir>/cases.json. A case tagged for a later phase's slice is out by rule (`later`); one the
 * list excludes is out by its entry (`excluded`). A count other than the list's, a gate case
 * that skips at list time, or a malformed slice tag is recorded as a problem: the verdict fails
 * the run on it, after every suite ran.
 */
export function resolve(loaded, runDir, { persist = true } = {}) {
  const { list } = loaded;
  const meta = readMeta(runDir);
  const problems = [];
  const suites = [];
  for (const step of planOf(list, meta.topology, meta.groups ?? [])) {
    const suite = list.suites.find((s) => s.id === step.id);
    if (step.kind === "probes") {
      suites.push({
        id: step.id,
        kind: "probes",
        dir: step.dir,
        probes: step.scripts.map(({ script, pass }) => ({ script, file: `${step.dir}/${script}`, pass })),
      });
      continue;
    }
    const before = problems.length;
    // A grouped list keeps each entry's own problems with it, so a group's verdict sees them (C3).
    const own = (entry) => (list.groups === undefined ? entry : { ...entry, problems: problems.slice(before) });
    const file = path.join(runDir, step.id, "list.json");
    if (!existsSync(file)) {
      problems.push(`suite ${step.id}: no list.json, so its cases are unknown`);
      suites.push(own({ id: step.id, kind: "playwright", dir: step.dir, cases: [] }));
      continue;
    }
    const listed = testsOf(readJson(file, `suite ${step.id}'s`), suite);
    if (listed.length !== suite.cases) {
      problems.push(`suite ${step.id}: --list names ${listed.length} tests, the gate list says ${suite.cases}; update ${loaded.path}`);
    }
    const cases = listed.map((t) => {
      const { later, malformed } = laterPhaseOf(t.tags, list.phase);
      for (const tag of malformed) problems.push(`${t.id}: the tag @${tag} is not a slice tag (@p<phase>-<nn>, as @p2-05)`);
      const grouped = later ? { notGated: null, problems: [] } : groupTagsOf(list, suite, t);
      problems.push(...grouped.problems);
      const notGated = grouped.notGated;
      const exclusion = later || notGated ? null : exclusionFor(list, t.id, meta.topology);
      const entry = { id: t.id, file: t.file, title: t.title, gate: later === null && notGated === null && exclusion === null };
      if (t.project) entry.project = t.project;
      if (later) entry.later = later;
      if (notGated) entry.notGated = notGated;
      if (exclusion) entry.excluded = exclusion.why;
      const statically = (t.test.annotations ?? []).find((a) => ["skip", "fixme", "fail"].includes(a.type));
      if (entry.gate && (t.test.expectedStatus !== "passed" || statically)) {
        problems.push(
          `${t.id}: a gate case that ${statically?.type === "fail" ? "expects to fail" : "skips"} at list time${statically?.description ? ` (${statically.description})` : ""}${tagHint(statically?.description)}`,
        );
      }
      return entry;
    });
    suites.push(own({ id: step.id, kind: "playwright", dir: step.dir, cases }));
  }
  const resolved = {
    schema: 1,
    kind: "cases",
    phase: list.phase,
    topology: meta.topology,
    run: meta.run,
    list: { path: loaded.path, sha256: loaded.sha256 },
    ...(meta.groups ? { groups: meta.groups } : {}),
    problems,
    suites,
  };
  if (persist) writeFileSync(path.join(runDir, "cases.json"), `${JSON.stringify(resolved, null, 2)}\n`);
  return resolved;
}

function readText(file) {
  try {
    return readFileSync(file, "utf-8");
  } catch {
    return null;
  }
}

/**
 * Judges a run from <run dir>: cases.json, each Playwright suite's results.json, each probe's
 * <script>.out and <script>.rc, meta.json and images.json. Writes verdict.json and summary.md.
 */
export function evaluateRun(loaded, runDir, now = new Date(), resolvedInput) {
  const { list } = loaded;
  const meta = readMeta(runDir);
  const resolved = resolvedInput ?? readJson(path.join(runDir, "cases.json"), "the run's cases.json");
  if (resolved.kind !== "cases" || resolved.topology !== meta.topology || resolved.run !== meta.run) {
    throw new InputError(`${runDir}/cases.json is not this run's (${meta.topology} run ${meta.run})`);
  }
  if (resolved.list?.sha256 !== loaded.sha256) {
    throw new InputError(`${runDir}/cases.json was resolved from another gate list (${resolved.list?.path})`);
  }
  const imagesFile = path.join(runDir, "images.json");
  const problems = [...resolved.problems];
  // Grouped lists (spec p6/11 C3): each problem is an entry's or the whole run's.
  const suiteProblems = new Map(resolved.suites.map((s) => [s.id, [...(s.problems ?? [])]]));
  const resolvedOwn = new Set(resolved.suites.flatMap((s) => s.problems ?? []));
  const runProblems = resolved.problems.filter((p) => !resolvedOwn.has(p));
  const problem = (suiteId, text) => {
    problems.push(text);
    if (suiteId === null) runProblems.push(text);
    else suiteProblems.get(suiteId)?.push(text);
  };
  let images = [];
  if (existsSync(imagesFile)) {
    images = readJson(imagesFile, "the run's images.json");
    const imageProblems = validateImages(images);
    if (imageProblems.length > 0) throw new InputError(`${imagesFile}: ${imageProblems.join("; ")}`);
  } else {
    problem(null, "no images.json: the running image digests were not recorded (R12)");
  }

  const cases = [];
  const suites = [];
  const matched = new Map(list.exclude.map((e) => [e, 0]));
  // Why a case is out, if it is: `later` (resolved before the run, or from the report's tags for
  // a case the resolve did not see), else the list's exclusion.
  const outBy = (id, later, notGated = null) => {
    if (later) return { later, notGated: null, exclusion: null };
    if (notGated) return { later: null, notGated, exclusion: null };
    const exclusion = exclusionFor(list, id, meta.topology);
    if (exclusion) matched.set(exclusion, matched.get(exclusion) + 1);
    return { later: null, notGated: null, exclusion };
  };
  // A later-phase case skips below its phase (forSlice); one that ran is gated one way and tagged
  // another, and its outcome would hide a gap in the gate.
  const RAN = new Set(["passed", "failed", "timedOut", "interrupted", "expected-failure", "flaky", "retried"]);
  const checkLater = (suiteId, id, later, outcome) => {
    if (later && RAN.has(outcome)) {
      problem(suiteId, `${id}: tagged ${later.slices.map((s) => `@${s}`).join(", ")} (Phase ${later.phase}), but it ran at the Phase ${list.phase} gate (${outcome}): its tag and its skip disagree`);
    }
  };

  for (const suite of resolved.suites) {
    const listSuite = list.suites.find((s) => s.id === suite.id);
    if (!listSuite || kindOf(listSuite) !== suite.kind) throw new InputError(`cases.json names suite ${suite.id}, which the gate list does not`);
    const before = cases.length;
    if (suite.kind === "playwright") {
      const file = path.join(runDir, suite.id, "results.json");
      const report = existsSync(file) ? readJson(file, `suite ${suite.id}'s results`) : null;
      if (report === null) problem(suite.id, `suite ${suite.id}: no results.json`);
      const ran = new Map();
      if (report !== null) {
        for (const project of report.config?.projects ?? []) {
          if ((project.retries ?? 0) !== 0) problem(suite.id, `suite ${suite.id}: project ${project.name || "(default)"} ran with retries ${project.retries}; the gate passes --retries=0 (R3)`);
        }
        for (const error of report.errors ?? []) {
          problem(suite.id, `suite ${suite.id}: ${String(error.message ?? error).split("\n")[0].slice(0, 300)}`);
        }
        for (const t of testsOf(report, listSuite)) ran.set(t.id, t);
      }
      for (const c of suite.cases) {
        const t = ran.get(c.id);
        ran.delete(c.id);
        const out = outBy(c.id, c.later ?? null, c.notGated ?? null);
        const judged = t ? outcomeOf(t.test) : { outcome: "missing" };
        checkLater(suite.id, c.id, out.later, judged.outcome);
        cases.push(caseRecord(suite.id, c, out, judged));
      }
      for (const t of ran.values()) {
        const later = laterPhaseOf(t.tags, list.phase).later;
        const out = outBy(t.id, later, later ? null : groupTagsOf(list, listSuite, t).notGated);
        const judged = outcomeOf(t.test);
        checkLater(suite.id, t.id, out.later, judged.outcome);
        cases.push(caseRecord(suite.id, { id: t.id, file: t.file, title: t.title, project: t.project || undefined }, out, { ...judged, outcome: "unresolved" }));
      }
    } else {
      for (const probe of suite.probes) {
        const out = readText(path.join(runDir, suite.id, `${probe.script}.out`));
        const rc = readText(path.join(runDir, suite.id, `${probe.script}.rc`));
        if (out === null) {
          problem(suite.id, `${probe.file}: no output (${suite.id}/${probe.script}.out)`);
          continue;
        }
        let passes = 0;
        for (const line of out.split("\n")) {
          const parsed = probeLine(line);
          if (!parsed) continue;
          const id = `${probe.file} › ${parsed.title}`;
          const out = outBy(id, null);
          if (out.exclusion === null && parsed.outcome === "passed") passes += 1;
          cases.push(caseRecord(suite.id, { id, file: probe.file, title: parsed.title }, out, parsed));
        }
        if (passes !== probe.pass) problem(suite.id, `${probe.file}: ${passes} PASS lines, the gate list says ${probe.pass}`);
        const code = rc === null ? null : rc.trim();
        if (code !== "0") problem(suite.id, `${probe.file}: exit ${code ?? "unknown (no .rc file)"}`);
      }
    }
    const mine = cases.slice(before);
    suites.push({
      id: suite.id,
      dir: suite.dir,
      kind: suite.kind,
      gate: mine.filter((c) => c.gate).length,
      passed: mine.filter((c) => c.gate && c.outcome === "passed").length,
      excluded: mine.filter((c) => c.excluded !== undefined).length,
      later: mine.filter((c) => c.later !== undefined).length,
      ...(list.groups ? { notGated: mine.filter((c) => c.notGated !== undefined).length } : {}),
    });
  }

  const gate = cases.filter((c) => c.gate);
  const failed = gate.filter((c) => c.outcome !== "passed");
  const result = {
    schema: 1,
    kind: "run",
    phase: list.phase,
    topology: meta.topology,
    run: meta.run,
    passed: failed.length === 0 && problems.length === 0,
    problems,
    distribution: meta.distribution,
    commits: meta.commits,
    workflow: meta.workflow,
    startedAt: meta.startedAt,
    finishedAt: now.toISOString(),
    images,
    list: { path: loaded.path, sha256: loaded.sha256 },
    counts: {
      gate: gate.length,
      passed: gate.length - failed.length,
      failed: failed.length,
      excluded: cases.filter((c) => c.excluded !== undefined).length,
      later: cases.filter((c) => c.later !== undefined).length,
      ...(list.groups ? { notGated: cases.filter((c) => c.notGated !== undefined).length } : {}),
    },
    ...(list.groups ? { groups: groupResults(list, meta, resolved, cases, suiteProblems, runProblems) } : {}),
    suites,
    exclusions: [...matched].map(([e, n]) => ({
      case: e.case,
      why: e.why,
      ...(e.topologies ? { topologies: e.topologies } : {}),
      status: e.status ?? "accepted",
      matched: n,
    })),
    cases,
  };
  const schemaProblems = validateRun(result);
  if (schemaProblems.length > 0) throw new Error(`internal: the verdict breaks its schema: ${schemaProblems.join("; ")}`);
  return result;
}

/** Official writer: evaluation cannot pass until host execution is sealed. */
export function verdict(loaded, runDir, now = new Date()) {
  if (existsSync(path.join(runDir, "verdict.json")))
    throw new InputError("this run already has an evaluation; use a fresh run directory");
  const result = provisional(evaluateRun(loaded, runDir, now));
  writeFileSync(path.join(runDir, "verdict.json"), `${JSON.stringify(result, null, 2)}\n`);
  writeFileSync(path.join(runDir, "summary.md"), summaryOf(result));
  return result;
}

/**
 * Each group of the run (the selected groups and their needs, spec p6/11 C3, C4): its hash, and
 * whether it passed: no run-level problem, and every entry of it and of its needs without a
 * problem and with every gate case passed. `cases`, `failed` and `skipped` count its own gate cases.
 */
function groupResults(list, meta, resolved, cases, suiteProblems, runProblems) {
  const groupOf = new Map(list.suites.map((s) => [s.id, s.group]));
  const ran = resolved.suites.map((s) => s.id);
  const clean = (id) => (suiteProblems.get(id) ?? []).length === 0 && cases.every((c) => c.suite !== id || !c.gate || c.outcome === "passed");
  const out = {};
  for (const name of groupsClosure(list, meta.groups ?? [])) {
    const members = groupsClosure(list, [name]);
    const mine = cases.filter((c) => c.gate && groupOf.get(c.suite) === name);
    out[name] = {
      hash: groupHash(list, name),
      passed: runProblems.length === 0 && ran.filter((id) => members.includes(groupOf.get(id))).every(clean),
      cases: mine.length,
      failed: mine.filter((c) => c.outcome !== "passed").length,
      skipped: mine.filter((c) => c.outcome === "skipped").length,
    };
  }
  return out;
}

function caseRecord(suite, c, { later, notGated = null, exclusion }, judged) {
  const record = { suite, id: c.id, file: c.file, title: c.title, gate: later === null && notGated === null && exclusion === null, outcome: judged.outcome };
  if (c.project) record.project = c.project;
  if (later) record.later = later;
  if (notGated) record.notGated = notGated;
  if (exclusion) record.excluded = exclusion.why;
  if (judged.detail) record.detail = judged.detail;
  return record;
}

/** The run's Markdown summary for $GITHUB_STEP_SUMMARY: what failed first. */
export function summaryOf(run) {
  const lines = [`## Gate run: ${run.topology}, run ${run.run}: ${run.passed ? "passed" : "FAILED"}`, ""];
  lines.push(
    `${run.counts.passed} of ${run.counts.gate} gate cases passed; ${run.counts.excluded} excluded cases and ${run.counts.later ?? 0} later-phase cases recorded.`,
    "",
  );
  const failed = run.cases.filter((c) => c.gate && c.outcome !== "passed");
  if (run.problems.length > 0) {
    lines.push("### Problems", "");
    for (const p of run.problems) lines.push(`- ${p}`);
    lines.push("");
  }
  if (failed.length > 0) {
    lines.push(`### Failed gate cases (${failed.length})`, "");
    for (const c of failed) lines.push(`- \`${c.outcome}\` ${c.id}${c.detail ? `: ${c.detail}` : ""}`);
    lines.push("");
  }
  lines.push("### Suites", "", "| Suite | Gate cases | Passed | Excluded | Later phase |", "|---|---|---|---|---|");
  for (const s of run.suites) lines.push(`| ${s.id} | ${s.gate} | ${s.passed} | ${s.excluded} | ${s.later ?? 0} |`);
  const proposed = run.exclusions.filter((e) => e.status === "proposed");
  if (proposed.length > 0) {
    lines.push("", `### Exclusions waiting for approval (${proposed.length})`, "");
    for (const e of proposed) lines.push(`- ${e.case}: ${e.why}`);
  }
  return `${lines.join("\n")}\n`;
}
