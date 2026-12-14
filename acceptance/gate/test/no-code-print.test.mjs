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

/** The lines of `suites` that print a redirect. */
function printing(suites) {
  const found = [];
  for (const suite of suites) {
    for (const file of specs(path.join(REPO_ROOT, "acceptance", suite))) {
      readFileSync(file, "utf8").split("\n").forEach((line, index) => {
        if (PRINTS_REDIRECT.test(line)) found.push(`${path.relative(REPO_ROOT, file)}:${index + 1}`);
      });
    }
  }
  return found;
}

test("no suite prints a sign-in redirect through expect(...).toBeNull()", () => {
  assert.deepEqual(printing(["auth", "identity"]), [], "use expectNoCode (acceptance/support/no-code.ts)");
});

// Spec p9/14 C8: the org-tree suite signs in through redirects too; a printed code fails the scan.
// A message argument does not hide one: `expect(x.callback, '…').toBeNull()` prints the URL as well.
test("org-tree", () => {
  assert.deepEqual(printing(["org-tree"]), [], "use expectNoCode (acceptance/support/no-code.ts)");
  const withMessage = /expect\([^;\n]*\b(?:code|callback)\b[^;\n]*\)\.toBeNull\(\)/;
  const found = specs(path.join(REPO_ROOT, "acceptance", "org-tree")).flatMap((file) =>
    readFileSync(file, "utf8").split("\n").flatMap((line, index) => (withMessage.test(line) ? [`${path.relative(REPO_ROOT, file)}:${index + 1}`] : [])),
  );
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
