// A sign-in's client redirect carries a code, and the credential capture registers that code as a
// run secret (support/credential-results.ts). `expect(<redirect>).toBeNull()` prints the received
// URL, code included, into results.json and run.log when it fails, and the secret scan then drops
// both files and fails the run (Phase 5 gate diagnostics 2 and 3, kn-auth jit-provisioning).
// Such a check is expectNoCode (support/no-code.ts), which never prints the URL.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { REPO_ROOT } from "../lib/list.mjs";
import { expectNoCode } from "../../support/no-code.ts";

const PRINTS_REDIRECT = /expect\([^;\n]*(?:\.code|\.callback|\bcallback)\)\.toBeNull\(\)/;

function specs(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    if (entry.name === "node_modules") return [];
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return specs(full);
    return entry.name.endsWith(".ts") ? [full] : [];
  });
}

test("no suite prints a sign-in redirect through expect(...).toBeNull()", () => {
  const found = [];
  for (const suite of ["auth", "identity"]) {
    for (const file of specs(path.join(REPO_ROOT, "acceptance", suite))) {
      readFileSync(file, "utf8").split("\n").forEach((line, index) => {
        if (PRINTS_REDIRECT.test(line)) found.push(`${path.relative(REPO_ROOT, file)}:${index + 1}`);
      });
    }
  }
  assert.deepEqual(found, [], "use expectNoCode (acceptance/support/no-code.ts)");
});

test("expectNoCode names the check and never the URL", () => {
  assert.doesNotThrow(() => expectNoCode(null));
  const url = new URL("https://app.example/callback?code=ksl_value-that-must-not-print&state=s");
  assert.throws(() => expectNoCode(url, "the quota refuses"), (error) => {
    assert.match(error.message, /^the quota refuses: the client got a code/);
    assert.doesNotMatch(error.message, /ksl_value|code=|app\.example/);
    return true;
  });
});
