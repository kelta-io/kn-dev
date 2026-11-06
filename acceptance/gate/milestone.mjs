#!/usr/bin/env node
// Explicit milestone namespace. verdict.mjs must never consume these manifests/results.
import { writeFileSync } from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";
import { InputError, REPO_ROOT } from "./lib/list.mjs";
import { readJson } from "./lib/run.mjs";
import {
  checkDiscovery,
  judgeMilestone,
  loadMilestone,
  mergeMilestone,
  milestoneDiscovery,
  milestonePlan,
  resolveMilestone,
  sealMilestone,
  executionReceipt,
} from "./lib/milestone.mjs";
const usage =
  "milestone.mjs validate|counts|freeze|plan|resolve|verdict|receipt|seal|merge --list <wrapper.yaml> [--root <root>] [--run-dir <dir>] [--topology <topology>] [--out <file>] [milestone results...]";
function main(args) {
  if (process.env.KN_GATE_OPERATION_SCOPE !== undefined)
    throw new InputError("ambient operation scope is forbidden");
  if (process.env.KN_SLICES !== undefined)
    throw new InputError("KN_SLICES is forbidden for milestone integration");
  const [command, ...rest] = args;
  const { values, positionals } = parseArgs({
    args: rest,
    allowPositionals: command === "merge",
    options: {
      list: { type: "string" },
      root: { type: "string", default: REPO_ROOT },
      "run-dir": { type: "string" },
      topology: { type: "string" },
      out: { type: "string" },
      execution: { type: "string" },
    },
  });
  const need = (name) => {
    if (!values[name]) throw new InputError(`needs --${name}; ${usage}`);
    return values[name];
  };
  const loaded = loadMilestone(need("list"), path.resolve(values.root), {
    requireDiscovery: command !== "freeze",
  });
  switch (command) {
    case "validate":
      console.log(
        `milestone ${loaded.milestone.name}: valid; NOT a phase gate`,
      );
      return 0;
    case "counts":
      checkDiscovery(
        loaded,
        milestoneDiscovery(loaded, path.resolve(values.root)),
      );
      console.log("milestone counts and exact frozen case identities match");
      return 0;
    case "freeze": {
      const snapshot = milestoneDiscovery(loaded, path.resolve(values.root));
      writeFileSync(need("out"), JSON.stringify(snapshot, null, 2) + "\n");
      console.log(
        "wrote proposed discovery; update reviewed manifest SHA256 before running",
      );
      return 0;
    }
    case "plan":
      console.log(
        JSON.stringify(milestonePlan(loaded, need("topology")), null, 2),
      );
      return 0;
    case "resolve": {
      const result = resolveMilestone(loaded, need("run-dir"));
      console.log(
        `milestone selection resolved: ${result.problems.length} problems`,
      );
      return result.problems.length ? 1 : 0;
    }
    case "verdict": {
      const result = judgeMilestone(loaded, need("run-dir"));
      console.log(
        `milestone ${result.evaluationPassed ? "evaluation passed; seal pending" : "FAILED"} (${result.topology})`,
      );
      return result.evaluationPassed ? 0 : 1;
    }
    case "receipt": {
      const receipt = executionReceipt(
        loaded,
        need("run-dir"),
        readJson(need("execution"), "host execution checks"),
      );
      writeFileSync(need("out"), JSON.stringify(receipt, null, 2) + "\n");
      console.log("bound milestone execution receipt written");
      return 0;
    }
    case "seal": {
      const result = sealMilestone(
        loaded,
        need("run-dir"),
        readJson(need("execution"), "execution receipt"),
      );
      console.log(
        `milestone execution ${result.passed ? "passed" : "FAILED"}; NOT a phase gate`,
      );
      return result.passed ? 0 : 1;
    }
    case "merge": {
      if (!positionals.length) throw new InputError("no milestone run results");
      const result = mergeMilestone(
        loaded,
        positionals.map((file) => readJson(file, "milestone run")),
      );
      writeFileSync(need("out"), JSON.stringify(result, null, 2) + "\n");
      console.log(
        `milestone ${result.passed ? "passed" : "FAILED"}; NOT a full Phase2 gate`,
      );
      return result.passed ? 0 : 1;
    }
    default:
      throw new InputError(usage);
  }
}
try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  console.error("milestone: unusable or inconsistent input; no milestone pass");
  process.exitCode =
    error instanceof InputError || error.code?.startsWith("ERR_PARSE_ARGS")
      ? 2
      : 3;
}
