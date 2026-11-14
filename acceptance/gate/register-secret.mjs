#!/usr/bin/env node
// Native probes send one generated value on stdin, never in argv or diagnostics.
import { spawn } from "node:child_process";
import { credentialVariants } from "../support/credential-values.mjs";
import {
  beginRunSecretCapture,
  markRunSecretCaptureIncomplete,
  registerRunSecret,
} from "../support/run-secrets.mjs";
const mode = process.argv[2];
let complete;
// Fixed words and numbers only: fixture-diagnostic.mjs lets this leave the runner.
let reason = "";
const fail = () => {
  markRunSecretCaptureIncomplete();
  if (reason) process.stderr.write(`supervised: ${reason}\n`);
  process.stderr.write("credential inventory incomplete\n");
  process.exit(1);
};
try {
  complete = beginRunSecretCapture();
  if (mode === "record") {
    const timer = setTimeout(fail, 5000);
    let total = 0;
    const chunks = [];
    try {
      for await (const chunk of process.stdin) {
        total += chunk.length;
        if (total > 64 * 1024) throw new Error("limit");
        chunks.push(chunk);
      }
      const value = new TextDecoder("utf-8", { fatal: true }).decode(
        Buffer.concat(chunks),
      );
      for (const variant of credentialVariants(value))
        registerRunSecret(variant);
      complete();
    } finally {
      clearTimeout(timer);
    }
  } else if (mode === "supervise" && process.argv.length > 3) {
    const child = spawn(process.argv[3], process.argv.slice(4), {
      stdio: "inherit",
      detached: true,
    });
    const stop = () => {
      markRunSecretCaptureIncomplete();
      if (child.pid !== undefined) {
        try {
          process.kill(-child.pid, "SIGKILL");
        } catch {
          /* Closed. */
        }
      }
    };
    const timer = setTimeout(stop, 600000);
    try {
      const [code, signal] = await new Promise((resolve, reject) => {
        child.once("error", () => {
          reason = "spawn";
          reject(new Error("command failed"));
        });
        child.once("close", (exit, killed) => resolve([exit, killed]));
      });
      if (code !== 0 && (signal || code === null)) {
        reason = signal ? `signal ${signal}` : "exit unknown";
        throw new Error("command failed");
      }
      if (code !== 0) {
        // A command that exits on its own with a code still printed nothing unregistered: every
        // supervised script registers a value before it prints or sends it, and a registration
        // that fails closes the inventory itself. Its output stays scannable, so a failed fixture
        // still leaves its log (kn-dev spec p4/15; gate run 43640217369).
        complete();
        process.stderr.write(`supervised: exit ${code}\n`);
        process.exit(1);
      }
      reason = "capture";
      complete();
    } finally {
      clearTimeout(timer);
    }
  } else throw new Error("usage");
} catch {
  fail();
}
