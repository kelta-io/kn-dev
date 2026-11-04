#!/usr/bin/env node
// The gate's verdict tool (kn-dev spec p1/12, "Results"). kn-dev's scripts/gate.sh calls it; it
// needs Node and this folder's node_modules (npm ci), never a stack.
//
//   verdict.mjs validate [--list <gate list>]
//       Checks the list against schema/gate-list.schema.json and the rules a schema cannot state.
//   verdict.mjs counts [--list <gate list>]
//       Runs `playwright test --list` for every Playwright entry (the gate's env, KN_SLICES unset,
//       the entry's grep) and fails unless each listed count equals the entry's `cases`, printing
//       the right numbers and each suite's gate cases per topology. Needs each suite installed.
//   verdict.mjs plan --topology <all-in-one|split> [--list <gate list>]
//       Prints the topology's steps as JSON, in run order: id, kind, dir, env, and the Playwright
//       arguments, expected case count and timeout, or the probe scripts with their PASS counts
//       and timeouts. gate.sh reads it with jq.
//   verdict.mjs resolve --run-dir <dir> [--list <gate list>]
//       Before the suites run (R4): reads <dir>/meta.json and each Playwright suite's
//       <dir>/<suite>/list.json and writes <dir>/cases.json. A case tagged for a later phase's
//       slice (@p<phase>-<nn>) is out of the gate by rule; the list's exclusions take the rest.
//   verdict.mjs verdict --run-dir <dir> [--list <gate list>]
//       After the run: reads cases.json, <dir>/<suite>/results.json, the probes'
//       <dir>/<suite>/<script>.out and .rc, meta.json and images.json; writes <dir>/verdict.json
//       and <dir>/summary.md. Evaluation is provisional (passed=false) until host execution seals it.
//   verdict.mjs receipt|seal --run-dir <dir> --execution <checks-or-receipt.json> [--out <receipt.json>]
//       Binds actual fixtures/digests/secret-scan/cleanup checks to this exact evaluation.
//   verdict.mjs merge --out <gate.json> [--list <gate list>] <verdict.json|gate.json>...
//       Merges run verdicts (and earlier gate.json files) into gate.json.
//
// The list defaults to p1.yaml next to this file; --root names the kn-dev checkout its suite
// folders are in (default: this file's ../..). Exit codes: 0 valid / passed; 1 the run or the
// gate did not pass (verdict, merge) or a count differs (counts); 2 an unusable input or usage (a bad list, a missing or
// malformed file); 3 an internal error (a bug here). Every output file is written before the exit
// code is decided.
import { writeFileSync } from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { GATE_DIR, InputError, loadList, planOf, REPO_ROOT } from "./lib/list.mjs";
import { countsOf, countsReport } from "./lib/counts.mjs";
import { merge, runsFrom } from "./lib/merge.mjs";
import { executionReceipt, sealExecution } from "./lib/execution.mjs";
import { readJson, summaryOf } from "./lib/run.mjs";
import { resolve, verdict } from "./lib/run.mjs";

const USAGE = "usage: verdict.mjs validate|counts|plan|resolve|verdict|receipt|seal|merge [--list <file>] [--root <dir>] [--topology <t>] [--run-dir <dir>] [--out <file>] [files…]";

function main(argv) {
  if (process.env.KN_GATE_OPERATION_SCOPE !== undefined)
    throw new InputError("ambient operation scope is forbidden");
  const [command, ...rest] = argv;
  const { values, positionals } = parseArgs({
    args: rest,
    allowPositionals: command === "merge",
    options: {
      list: { type: "string", default: path.join(GATE_DIR, "p1.yaml") },
      root: { type: "string", default: REPO_ROOT },
      topology: { type: "string" },
      "run-dir": { type: "string" },
      out: { type: "string" },
      execution: { type: "string" },
    },
  });
  const need = (name) => {
    if (!values[name]) throw new InputError(`${command} needs --${name}\n${USAGE}`);
    return values[name];
  };
  const loaded = loadList(values.list, path.resolve(values.root));
  switch (command) {
    case "validate": {
      const counts = loaded.list.suites.map((s) => `${s.id} ${s.cases ?? Object.values(s.probes).reduce((a, b) => a + b, 0)}`);
      console.log(`${loaded.path}: valid (${counts.join(", ")})`);
      return 0;
    }
    case "counts": {
      const { text, fixes } = countsReport(loaded, countsOf(loaded, path.resolve(values.root)));
      console.log(text);
      if (fixes.length === 0) {
        console.log(`every case count in ${loaded.path} matches playwright test --list`);
        return 0;
      }
      for (const fix of fixes) console.error(`counts: ${fix}`);
      return 1;
    }
    case "plan":
      console.log(JSON.stringify(planOf(loaded.list, need("topology")), null, 2));
      return 0;
    case "resolve": {
      const resolved = resolve(loaded, need("run-dir"));
      const all = resolved.suites.flatMap((s) => s.cases ?? []);
      const probes = resolved.suites.flatMap((s) => s.probes ?? []).reduce((n, p) => n + p.pass, 0);
      console.log(
        `resolved ${all.filter((c) => c.gate).length} gate cases and ${probes} probe PASS lines (${all.filter((c) => c.excluded !== undefined).length} excluded, ${all.filter((c) => c.later !== undefined).length} of a later phase)` +
          (resolved.problems.length > 0 ? `; ${resolved.problems.length} problems the verdict will fail on` : ""),
      );
      for (const problem of resolved.problems) console.error(`resolve: ${problem}`);
      return 0;
    }
    case "verdict": {
      const result = verdict(loaded, need("run-dir"));
      console.log(`${result.topology} run ${result.run}: ${result.evaluationPassed ? "evaluation passed; execution pending" : "FAILED; execution pending"}, ${result.counts.passed}/${result.counts.gate} gate cases passed, ${result.problems.length} problems`);
      return result.evaluationPassed ? 0 : 1;
    }
    case "receipt":
    case "seal": {
      const dir = need("run-dir");
      const file = path.join(dir, "verdict.json");
      const run = readJson(file, "official pending verdict");
      if (run.kind !== "run" || run.phase !== loaded.list.phase || run.list?.sha256 !== loaded.sha256)
        throw new InputError("execution verdict differs from requested gate list");
      const input = readJson(need("execution"), "execution checks or receipt");
      if (command === "receipt") {
        writeFileSync(need("out"), JSON.stringify(executionReceipt(run, input), null, 2) + "\n");
        return 0;
      }
      const sealed = sealExecution(run, input);
      writeFileSync(file, JSON.stringify(sealed, null, 2) + "\n");
      writeFileSync(path.join(dir, "summary.md"), summaryOf(sealed));
      return sealed.passed ? 0 : 1;
    }
    case "merge": {
      if (positionals.length === 0) throw new InputError(`merge needs verdict or gate.json files\n${USAGE}`);
      const runs = runsFrom(positionals);
      if (runs.some((run) => run.phase !== loaded.list.phase || run.list.sha256 !== loaded.sha256)) {
        throw new InputError("run verdict phase or gate-list hash differs from the requested gate list");
      }
      const gate = merge(runs, loaded.list.topologies);
      writeFileSync(need("out"), `${JSON.stringify(gate, null, 2)}\n`);
      console.log(`gate ${gate.passed ? "passed" : "not passed"}${gate.reasons.length > 0 ? `: ${gate.reasons.join("; ")}` : ""}`);
      return gate.passed ? 0 : 1;
    }
    default:
      throw new InputError(USAGE);
  }
}

try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  if (error instanceof InputError || error?.code === "ERR_PARSE_ARGS_UNKNOWN_OPTION" || error?.code === "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL") {
    console.error(`verdict: ${error.message}`);
    process.exitCode = 2;
  } else {
    console.error(error);
    process.exitCode = 3;
  }
}
