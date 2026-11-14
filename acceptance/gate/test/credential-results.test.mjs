import assert from "node:assert/strict";
import { test } from "node:test";
import { registerHooks } from "node:module";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (
      specifier === "../identity/support/run-secrets" &&
      context.parentURL?.endsWith("/credential-results.ts")
    )
      return next("../identity/support/run-secrets.ts", context);
    return next(specifier, context);
  },
});
const {
  credentialRequest,
  credentialText,
  credentialDocument,
  credentialHeader,
  credentialVariants,
  generatedPassword,
  registerGeneratedSecret,
  requestError,
} = await import("../../support/credential-results.ts");
hooks.deregister();
const url = "https://issuer.invalid/tenant/oauth2/token";
const reply = (body, overrides = {}) => ({
  url: () => url,
  status: () => 200,
  headers: () => ({}),
  headersArray: () => [],
  text: async () => body,
  ...overrides,
});
const fixture = (run) => async () => {
  const directory = mkdtempSync(path.join(tmpdir(), "kn-http-secrets-"));
  const prior = process.env.KN_GATE_SECRETS;
  const file = path.join(directory, "fixtures.env");
  process.env.KN_GATE_SECRETS = file;
  try {
    await run({
      file,
      inventory: () => readFileSync(file + ".minted", "utf8").split("\n"),
      pending: () =>
        readdirSync(directory).filter(
          (n) => n.includes(".capture-") || n.endsWith(".incomplete"),
        ),
    });
  } finally {
    if (prior === undefined) delete process.env.KN_GATE_SECRETS;
    else process.env.KN_GATE_SECRETS = prior;
    rmSync(directory, { recursive: true, force: true });
  }
};
test("closed parser captures OIDC PAT and claim values without inspecting business variables", () => {
  const values = [];
  const save = (v) => values.push(v);
  credentialDocument(
    {
      access_token: "access",
      id_token: "id",
      refresh_token: "refresh",
      client_secret: "client",
      data: {
        type: "records",
        attributes: { variables: { access_token: "ordinary" } },
      },
    },
    save,
  );
  credentialDocument(
    { data: { type: "personal-access-tokens", attributes: { token: "pat" } } },
    save,
  );
  credentialDocument(
    {
      data: {
        type: "claim-links",
        attributes: { url: "https://issuer.invalid/claim#one%2Btwo" },
      },
    },
    save,
  );
  assert.deepEqual(values, [
    "access",
    "id",
    "refresh",
    "client",
    "pat",
    "https://issuer.invalid/claim#one%2Btwo",
    "one%2Btwo",
    "one+two",
  ]);
});
test("rotated refresh and issuer cookies captured; notice and clear cookies ignored", () => {
  const values = [];
  credentialHeader(
    "Set-Cookie",
    "kn_rt=first; Path=/\n__Secure-kn_rt=second; Secure\n__Host-session-12345678-1234-1234-1234-123456789abc=third; Secure\nsession-12345678-1234-1234-1234-123456789abc-notice=notice; Path=/\nkn_rt=; Max-Age=0",
    (v) => values.push(v),
  );
  credentialHeader(
    "Location",
    "https://app.invalid/cb?code=code%2Bvalue",
    (v) => values.push(v),
  );
  assert.deepEqual(values, ["first", "second", "third", "code+value"]);
});
test(
  "generated inputs retain Unicode JSON and form wire variants before use",
  fixture(async (f) => {
    const value = "valid password+雪😀";
    registerGeneratedSecret(value);
    assert(f.inventory().includes(value));
    assert(f.inventory().includes("valid+password%2B%E9%9B%AA%F0%9F%98%80"));
    assert(
      credentialVariants(value).some((v) =>
        v.includes("\\u96ea\\ud83d\\ude00"),
      ),
    );
    assert.deepEqual(f.pending(), []);
  }),
);
test(
  "mint starts pending before transport and captures before status-only caller returns",
  fixture(async (f) => {
    const response = await credentialRequest(url, async () => {
      assert(f.pending().length);
      return reply('{"access_token":"fresh-access"}', {
        headersArray: () => [{ name: "Set-Cookie", value: "kn_rt=rotated" }],
      });
    });
    assert.equal(response.status(), 200);
    assert(f.inventory().includes("fresh-access"));
    assert(f.inventory().includes("rotated"));
    assert.deepEqual(f.pending(), []);
  }),
);
test(
  "transport and response metadata errors are redacted and fail closed",
  fixture(async (f) => {
    await assert.rejects(
      credentialRequest(url, async () => {
        throw Error("secret-network-value");
      }),
      /^Error: credential request inventory incomplete$/,
    );
    assert(f.pending().length);
    await assert.rejects(
      credentialText(
        reply("", {
          url: () => {
            throw Error("secret-header-value");
          },
        }),
      ),
      /^Error: credential response inventory incomplete$/,
    );
  }),
);
test(
  "oversized invalid request still reaches unchanged HTTP assertion; ordinary large response is not inspected",
  fixture(async (f) => {
    const input = "x".repeat(100000);
    let reached = false;
    const response = await credentialRequest(url, async () => {
      assert.equal(input.length, 100000);
      reached = true;
      return reply('{"error":"invalid_request"}', { status: () => 413 });
    });
    assert(reached);
    assert.equal(response.status(), 413);
    assert.deepEqual(f.pending(), []);
    const ordinary = "x".repeat(100000);
    assert.equal(
      await credentialText(
        reply(ordinary, { url: () => "https://api.invalid/api/records" }),
      ),
      ordinary,
    );
    assert.deepEqual(f.pending(), []);
  }),
);
test(
  "successful unreadable mint fails closed but OPTIONS can succeed without minting",
  fixture(async (f) => {
    await credentialRequest(url, async () => reply(""), "OPTIONS");
    assert.deepEqual(f.pending(), []);
    await assert.rejects(
      credentialRequest(url, async () => reply("{}")),
      /inventory incomplete/,
    );
    assert(f.pending().length);
    await assert.rejects(
      credentialText(reply("x".repeat(65537))),
      /inventory incomplete/,
    );
  }),
);
test(
  "native stdin and supervisor capture without placing secrets in argv or diagnostics",
  fixture(async (f) => {
    const run = (args, input) =>
      spawnSync(
        process.execPath,
        [
          fileURLToPath(new URL("../register-secret.mjs", import.meta.url)),
          ...args,
        ],
        { input, encoding: "utf8", timeout: 4000, env: process.env },
      );
    const value = "native secret+雪";
    let result = run(["record"], value);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, "");
    assert(f.inventory().includes(value));
    assert.deepEqual(f.pending(), []);
    result = run(["supervise", process.execPath, "-e", "process.exit(0)"]);
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(f.pending(), []);
    result = run(["record"], Buffer.from([0xff]));
    assert.equal(result.status, 1);
    assert.equal(result.stderr, "credential inventory incomplete\n");
    assert(f.pending().length);
  }),
);
test(
  "native command that exits with a code keeps the inventory complete; a signal does not",
  fixture(async (f) => {
    const result = spawnSync(
      process.execPath,
      [
        fileURLToPath(new URL("../register-secret.mjs", import.meta.url)),
        "supervise",
        process.execPath,
        "-e",
        "process.exit(3)",
      ],
      { encoding: "utf8", timeout: 4000, env: process.env },
    );
    assert.equal(result.status, 1);
    // Every supervised script registers a value before it prints it, so its own exit leaves
    // the output scannable (kn-dev spec p4/15, gate run 43640217369).
    assert.equal(result.stderr, "supervised: exit 3\n");
    assert.deepEqual(f.pending(), []);
    const killed = spawnSync(
      process.execPath,
      [
        fileURLToPath(new URL("../register-secret.mjs", import.meta.url)),
        "supervise",
        process.execPath,
        "-e",
        "process.kill(process.pid, 'SIGKILL')",
      ],
      { encoding: "utf8", timeout: 4000, env: process.env },
    );
    assert.equal(killed.status, 1);
    assert.equal(
      killed.stderr,
      "supervised: signal SIGKILL\ncredential inventory incomplete\n",
    );
    assert(f.pending().length);
  }),
);

// A no-reader FIFO must fail before append/fstat rather than hang in open().
test(
  "native inventory rejects a FIFO without a writer within the subprocess deadline",
  fixture(async (f) => {
    const made = spawnSync("mkfifo", [f.file + ".minted"], {
      encoding: "utf8",
      timeout: 2000,
    });
    assert.equal(made.status, 0, made.stderr);
    const result = spawnSync(
      process.execPath,
      [
        fileURLToPath(new URL("../register-secret.mjs", import.meta.url)),
        "record",
      ],
      {
        input: "fifo-canary-secret",
        encoding: "utf8",
        timeout: 2000,
        env: process.env,
      },
    );
    assert.equal(result.error, undefined);
    assert.equal(result.status, 1);
    assert.equal(result.stderr, "credential inventory incomplete\n");
    assert(f.pending().length);
  }),
);

test(
  "large ordinary 201 with Location and cookies captures headers without inspecting body",
  fixture(async (f) => {
    const body = JSON.stringify({
      data: {
        type: "records",
        attributes: {
          notes: "x".repeat(100000),
          access_token: "ordinary-business-value",
        },
      },
    });
    assert.equal(
      await credentialText(
        reply(body, {
          url: () => "https://api.invalid/api/records",
          status: () => 201,
          headersArray: () => [
            { name: "Location", value: "https://api.invalid/api/records/123" },
            { name: "Set-Cookie", value: "kn_rt=ordinary-header-refresh" },
          ],
        }),
      ),
      body,
    );
    assert(f.inventory().includes("ordinary-header-refresh"));
    assert(!f.inventory().includes("ordinary-business-value"));
    assert.deepEqual(f.pending(), []);
    await assert.rejects(credentialText(reply(body)), /inventory incomplete/);
  }),
);

test("canonical framework-free inventory exports work identically from CommonJS and ESM", async () => {
  const { createRequire } = await import("node:module");
  const require = createRequire(import.meta.url);
  const source = new URL("../../support/run-secrets.mjs", import.meta.url);
  const esm = await import(source.href);
  const cjs = require(fileURLToPath(source));
  for (const name of [
    "registerRunSecret",
    "markRunSecretCaptureIncomplete",
    "beginRunSecretCapture",
    "CAPTURE_INCOMPLETE",
  ])
    assert.equal(cjs[name], esm[name]);
});

test("a generated password cannot hold a segment of an acc-…@example.com account", () => {
  for (let i = 0; i < 1000; i += 1) {
    assert.match(generatedPassword(), /^Kq7[0-9]{32}x$/);
  }
});

test("no suite builds a password from letters or hex", () => {
  const root = fileURLToPath(new URL("../../", import.meta.url));
  for (const file of [
    "api/support/tenancy.ts",
    "authz/support/authz.ts",
    "identity/support/identity.ts",
    "ui/tests/admin/user-delivery-actions.spec.ts",
    "platform/identity-bootstrap.sh",
    "platform/identity-sessions.sh",
    "gate/fixtures.sh",
  ]) {
    const source = readFileSync(path.join(root, file), "utf8");
    assert.doesNotMatch(source, /(?:Kq7|Other|Pw-)(?:%s\S*\s+"\$\(rand_hex|\$\(rand_hex|\$\{(?:token|randomBytes))/, file);
    assert.doesNotMatch(source, /'Pw-%s' "\$\(od -An -N16 -tx1/, file);
  }
});
test("a failed non-credential request loses Playwright's call log and its bearer", async () => {
  const log = [
    "apiRequestContext.fetch: Timeout 5000ms exceeded.",
    "Call log:",
    "  - \u2192 GET https://edge.invalid/t/api/ui-views",
    "    - Authorization: Bearer acc-not-a-real-token",
  ].join("\n");
  const timeout = Object.assign(new Error(log), { name: "TimeoutError" });
  await assert.rejects(
    credentialRequest("https://edge.invalid/t/api/ui-views", async () => {
      throw timeout;
    }, "GET"),
    (error) => {
      assert.equal(error.name, "TimeoutError");
      assert.equal(error.message, "apiRequestContext.fetch: Timeout 5000ms exceeded.");
      return true;
    },
  );
  assert.equal(requestError("read ECONNRESET\nCall log: Bearer x").message, "read ECONNRESET");
});
