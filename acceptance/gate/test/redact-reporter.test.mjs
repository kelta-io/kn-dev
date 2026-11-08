// The gate's redacting reporter (kn-dev spec p1/12 R24): a failed request's call log lists its
// headers, so the reporter rewrites them before the json and line reporters read the result.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, test } from "node:test";
import { REPO_ROOT } from "../lib/list.mjs";
import RedactReporter, { REDACTED, redact } from "../redact-reporter.mjs";

const TOKEN = "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ4In0.c2lnbmF0dXJl";

// A call log as Playwright prints it: dimmed, indented, one header a line.
const callLog = [
  "Error: apiRequestContext.fetch: Timeout 5000ms exceeded.",
  "Call log:",
  "\u001b[2m  - → GET http://127.0.0.1:8080/acme/api/users\u001b[22m",
  "\u001b[2m    - user-agent: Playwright/1.56.0\u001b[22m",
  `\u001b[2m    - authorization: Bearer ${TOKEN}\u001b[22m`,
  `\u001b[2m    - cookie: kn-session=${TOKEN}\u001b[22m`,
  `\u001b[2m    - x-kn-api-token: ${TOKEN}\u001b[22m`,
].join("\n");

describe("redact", () => {
  test("keeps each credential header's name and drops its value", () => {
    const out = redact(callLog);
    assert.ok(!out.includes(TOKEN), out);
    for (const name of ["authorization", "cookie", "x-kn-api-token"]) {
      assert.match(out, new RegExp(`- ${name}: \\[redacted by the gate\\]\\u001b\\[22m`));
    }
    assert.match(out, /user-agent: Playwright/);
    assert.match(out, /→ GET http:\/\/127\.0\.0\.1:8080\/acme\/api\/users/);
  });

  test("drops a bearer value anywhere in a message", () => {
    assert.equal(redact(`sent Bearer ${TOKEN} twice`), `sent Bearer ${REDACTED} twice`);
  });

  test("leaves other text alone", () => {
    assert.equal(redact("expect(received).toBe(expected)"), "expect(received).toBe(expected)");
  });
});

describe("the reporter", () => {
  test("rewrites a result's errors and nested steps in place", () => {
    const error = () => ({ message: callLog, stack: callLog, snippet: "", value: undefined });
    const result = {
      error: error(),
      errors: [error()],
      steps: [{ error: error(), steps: [{ error: error(), steps: [] }] }],
    };
    new RedactReporter().onTestEnd({}, result);
    assert.ok(!JSON.stringify(result).includes(TOKEN));
  });

  test("gate.sh lists it before the json and line reporters", () => {
    const gate = readFileSync(path.join(REPO_ROOT, "scripts/gate.sh"), "utf-8");
    assert.match(gate, /--reporter=\/work\/acceptance\/gate\/redact-reporter\.mjs,json,line /);
  });
});
