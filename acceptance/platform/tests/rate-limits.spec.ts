/** P2/18 executable requirements, Next only. Explicit disposable
 * platform/proxy fixtures required. Fleet/debt/outage proofs stay mandatory in the spec. */
import { expect, test, type APIRequestContext } from "@playwright/test";
import {
  admin,
  member,
  platform,
  tenantB,
  ALLOW_MUTATION,
  adminRead,
  ownTenantId,
  saveValue,
  restoreValue,
  putValue,
  writeValue,
  valueBody,
  until,
  isRecord,
  type Client,
  type Saved,
} from "../support/settings";
import {
  tenantSetting,
  saveTenantValue,
  restoreTenantValue,
  setTenantValue,
  type SavedTenantValue,
} from "../support/quotas";
import { forSlice } from "../support/slices";
const Q = "quota.api-calls-per-day",
  S = "edge.rate-limit.user-share",
  B = "edge.rate-limit.burst-seconds";
const E = "edge.rate-limit.exempt-cidrs",
  P = "edge.rate-limit.ip-path-budgets",
  L = "identity.rate-limit.login-page-per-minute";
const K = "edge.rate-limit.pat-lookup-per-minute";
const T = "edge.trusted-proxies";
interface Reply {
  status: number;
  headers: Record<string, string>;
  body: Record<string, unknown>;
}
function operator(): Client {
  expect(
    ALLOW_MUTATION,
    "disposable stack requires ALLOW_MUTATION=1, never silently skip",
  ).toBe(true);
  expect(platform, "needs PLATFORM_TOKEN/PLATFORM_BASE_URL").not.toBeNull();
  return platform!;
}
function other(): Client {
  expect(tenantB, "needs TENANT_B_BASE_URL/TENANT_B_TOKEN").not.toBeNull();
  return tenantB!;
}
function input(name: string): string {
  const v = process.env[name]?.trim();
  expect(v, `explicit fixture ${name}`).toBeTruthy();
  return v!;
}
async function get(
  r: APIRequestContext,
  c: Client,
  path = "/api/me",
  extra: Record<string, string> = {},
): Promise<Reply> {
  const a = await r.get(c.base + path, {
    headers: {
      Accept: "application/vnd.api+json",
      ...(c.token ? { Authorization: `Bearer ${c.token}` } : {}),
      ...extra,
    },
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  let body: unknown = {};
  const text = await a.text();
  try {
    body = text ? JSON.parse(text) : {};
  } catch {
    /* identity HTML handled separately */
  }
  return {
    status: a.status(),
    headers: a.headers(),
    body: isRecord(body) ? body : {},
  };
}
function denied(a: Reply, zero = false): void {
  expect(a.status, JSON.stringify(a)).toBe(429);
  expect(a.headers["content-type"]).toContain("application/vnd.api+json");
  expect(a.body.errors).toEqual(
    expect.arrayContaining([
      expect.objectContaining({ status: "429", code: "RATE_LIMIT_EXCEEDED" }),
    ]),
  );
  expect(a.headers["x-ratelimit-remaining"]).toBe("0");
  if (zero) {
    expect(a.headers["retry-after"]).toBeUndefined();
    expect(a.headers["x-ratelimit-reset"]).toBeUndefined();
  } else {
    expect(a.headers["retry-after"]).toMatch(/^[1-9][0-9]*$/);
    expect(Number(a.headers["x-ratelimit-reset"])).toBeGreaterThanOrEqual(
      Math.floor(Date.now() / 1000),
    );
  }
}
async function exhaust(
  r: APIRequestContext,
  c: Client,
  path = "/api/me",
  extra: Record<string, string> = {},
): Promise<Reply> {
  // Existing settings propagation bound only. No new budget, retry of failed assertion or deadline.
  const a = await until(
    async () => {
      const a = await get(r, c, path, extra);
      expect([200, 429, 503], JSON.stringify(a)).toContain(a.status);
      return a;
    },
    (a) => a.status === 429,
  );
  expect(
    a.status,
    "small proposed budget must refuse within existing SETTLE_MS",
  ).toBe(429);
  return a;
}
async function configured(
  r: APIRequestContext,
  c: Client,
  tenant: Record<string, unknown>,
  global: Record<string, unknown>,
  run: (op: Client, id: string) => Promise<void>,
): Promise<void> {
  const op = operator();
  const id = tenantIds.get(c.base);
  expect(
    id,
    "fixture captured tenant UUID before applying a restrictive budget",
  ).toBeTruthy();
  const globals: Saved[] = [],
    tenants: SavedTenantValue[] = [];
  let original: unknown;
  try {
    for (const [k, v] of Object.entries({ [E]: [], ...global })) {
      globals.push(await saveValue(r, op, k, "platform"));
      await putValue(r, op, k, "platform", v);
    }
    for (const [k, v] of Object.entries(tenant)) {
      tenants.push(await saveTenantValue(r, op, id!, k));
      await setTenantValue(r, op, id!, k, v);
    }
    await run(op, id!);
  } catch (error) {
    original = error;
    throw error;
  } finally {
    // Recovery uses the separate platform tenant, never the throttled target caller.
    const failures: unknown[] = [];
    for (const s of tenants.reverse()) {
      try {
        await restoreTenantValue(r, op, s);
      } catch (error) {
        failures.push(error);
      }
    }
    for (const s of globals.reverse()) {
      try {
        await restoreValue(r, op, s);
      } catch (error) {
        failures.push(error);
      }
    }
    if (failures.length)
      throw new AggregateError(
        [...(original === undefined ? [] : [original]), ...failures],
        "Rate-limit fixture failed to restore every stored value",
      );
  }
}
const policy = (pathPrefix: string, limit: number) => ({
  surface: "app",
  pathPrefix,
  requestsPerMinute: limit,
  burst: limit,
});
const tenantIds = new Map<string, string>();
let controlQuota: Saved | undefined;
test.describe("P2.18 rate limits", forSlice("p2/18"), () => {
  test.beforeAll(async ({ playwright }) => {
    const op = operator();
    expect(op.base, "recovery must use a separate platform tenant").not.toBe(
      admin.base,
    );
    expect(op.base).not.toBe(other().base);
    const r = await playwright.request.newContext();
    try {
      // Resolve identity before any test can intentionally close the target's API budget.
      tenantIds.set(admin.base, await ownTenantId(r, admin));
      tenantIds.set(other().base, await ownTenantId(r, other()));
      controlQuota = await saveValue(r, op, Q, "tenant");
      await putValue(r, op, Q, "tenant", null);
      const ready = await until(
        () => get(r, op),
        (a) => a.status === 200 && !a.headers["x-ratelimit-limit"],
      );
      expect(
        ready.status,
        "separate control tenant remains available for fixture recovery",
      ).toBe(200);
      expect(ready.headers["x-ratelimit-limit"]).toBeUndefined();
    } finally {
      await r.dispose();
    }
  });
  test.afterAll(async ({ playwright }) => {
    if (!controlQuota) return;
    const r = await playwright.request.newContext();
    try {
      await restoreValue(r, operator(), controlQuota);
    } finally {
      await r.dispose();
    }
  });
  test("definitions are runtime settings with protected quota and burst controls", async ({
    request: r,
  }) => {
    const op = operator();
    for (const k of [
      S,
      B,
      E,
      P,
      L,
      K,
      "edge.rate-limit.admission-timeout-ms",
      "edge.rate-limit.max-active-keys",
      "edge.rate-limit.idle-seconds",
    ]) {
      const v = await adminRead(r, op, k);
      expect(v.key).toBe(k);
      expect(v.definition?.allowedScopes).toContain("platform");
    }
    expect((await adminRead(r, op, B)).definition).toMatchObject({
      protected: true,
      default: 10,
      allowedScopes: ["platform", "tenant"],
      schema: { type: "integer", minimum: 1, maximum: 300 },
    });
    expect((await adminRead(r, op, S)).definition).toMatchObject({
      protected: true,
      allowedScopes: ["platform", "tenant"],
    });
    expect(
      (await writeValue(r, admin, S, "tenant", valueBody(0.5))).status,
      "tenant cannot write the protected member cap",
    ).toBe(403);
    expect((await adminRead(r, op, Q)).definition).toMatchObject({
      protected: true,
      quota: { counter: "period", period: "day" },
    });
    expect(
      (await writeValue(r, admin, Q, "tenant", valueBody(1000000000))).status,
      "tenant cannot raise protected quota",
    ).toBe(403);
  });
  test("definitions reject invalid policy/CIDR/share inputs atomically", async ({
    request: r,
  }) => {
    const op = operator();
    for (const [k, bad] of [
      [E, ["a-hostname.invalid"]],
      [P, [policy("/api/me", 2), policy("/api/me", 3)]],
      [P, [policy("/api/../me", 2)]],
      [S, 0],
      [S, 0.0001],
      [S, 1],
      [S, 1.01],
      [B, 0],
      [L, 0],
      [K, 0],
    ] as const) {
      const before = await adminRead(r, op, k);
      const a = await writeValue(r, op, k, "platform", valueBody(bad));
      expect(a.status, JSON.stringify(a.body)).toBe(400);
      expect(
        (await adminRead(r, op, k)).value,
        "no partial application",
      ).toEqual(before.value);
    }
  });
  test("finite tenant rate returns429 with coherent headers and another tenant remains usable", async ({
    request: r,
  }) => {
    await configured(
      r,
      other(),
      { [Q]: 8640, [B]: 10, [S]: null },
      {},
      async () => {
        const a = await exhaust(r, other());
        denied(a);
        expect(a.headers["x-ratelimit-limit"]).toBe("1");
        expect((await get(r, admin)).status, "distinct tenant allowance").toBe(
          200,
        );
      },
    );
  });
  test("every budget defaults to unlimited and an unset budget neither limits nor reports", async ({
    request: r,
  }) => {
    // No fixture writes: the tenant is as installed, so seeded tier values would show here.
    const op = operator();
    for (const k of [S, L, K]) {
      const v = await adminRead(r, op, k);
      expect(v.value, k).toBeNull();
      expect(v.source.scope, k).toBe("default");
    }
    // The one seeded path rule is kn-dev spec p8/07 C8's budget `identity.authorize-url-client`:
    // it counts only a URL client's authorize requests, so every other path stays unlimited.
    expect((await adminRead(r, op, P)).value).toEqual([
      {
        surface: "issuer",
        pathPrefix: "/oauth2/authorize",
        urlClient: true,
        requestsPerMinute: 30,
        burst: 30,
      },
    ]);
    const quota = await tenantSetting(r, op, tenantIds.get(other().base)!, Q);
    expect(quota.value).toBeNull();
    expect(quota.source.scope).toBe("default");
    // A guest budget's null is closed, not unlimited (spec C14), but it seeds null all the same.
    for (const k of ["quota.guest-api-calls-per-day", "quota.guest-records-per-day"]) {
      const guest = await tenantSetting(r, op, tenantIds.get(other().base)!, k);
      expect(guest.value, k).toBeNull();
      expect(guest.source.scope, k).toBe("default");
    }
    // Well past any burst a seeded limit could allow; the count is not a budget.
    for (let i = 0; i < 40; i++) {
      const a = await get(r, other());
      expect(a.status, JSON.stringify(a)).toBe(200);
      expect(a.headers["x-ratelimit-limit"]).toBeUndefined();
      expect(a.headers["x-ratelimit-remaining"]).toBeUndefined();
    }
  });
  test("zero blocks while null is unlimited and target settings can recover it", async ({
    request: r,
  }) => {
    await configured(r, other(), { [Q]: 0 }, {}, async (op, id) => {
      denied(await exhaust(r, other()), true);
      await setTenantValue(r, op, id, Q, null);
      const a = await until(
        () => get(r, other()),
        (a) => a.status === 200,
      );
      expect(a.status).toBe(200);
      expect(a.headers["x-ratelimit-limit"]).toBeUndefined();
      for (let i = 0; i < 12; i++)
        expect((await get(r, other())).status).toBe(200);
    });
  });
  test("one verified user cannot consume the tenant by rejected hammering", async ({
    request: r,
  }) => {
    await configured(
      r,
      admin,
      { [Q]: 864000, [B]: 10, [S]: 0.1 },
      {},
      async () => {
        denied(await exhaust(r, member));
        for (let i = 0; i < 10; i++) {
          const a = await get(r, member);
          expect([200, 429], JSON.stringify(a)).toContain(a.status);
        }
        expect(
          (await get(r, admin)).status,
          "member refusals did not exhaust tenant",
        ).toBe(200);
      },
    );
  });
  test("public IP policies choose the longest canonical prefix without sibling or tenant multiplication", async ({
    request: r,
  }) => {
    const proxies: unknown = JSON.parse(input("RATE_LIMIT_TEST_PROXY_CIDRS"));
    expect(Array.isArray(proxies)).toBe(true);
    const ip = "203.0.113.50",
      headers = { "X-Forwarded-For": ip };
    await configured(
      r,
      admin,
      { [Q]: null },
      {
        [T]: proxies,
        [P]: [policy("/api/me", 1), policy("/api/me/permissions", 3)],
      },
      async () => {
        const a = await exhaust(r, admin, "/api/me/permissions", headers);
        denied(a);
        expect(a.headers["x-ratelimit-limit"], "longest prefix").toBe("3");
        denied(await get(r, other(), "/api/me/permissions", headers));
        expect(
          (await get(r, admin, "/api/me", headers)).status,
          "separate prefix",
        ).toBe(200);
        expect(
          (
            await get(r, admin, "/api/me/permissions", {
              "X-Forwarded-For": "203.0.113.220",
            })
          ).status,
          "other client IP",
        ).toBe(200);
        const sibling = await get(r, admin, "/api/membership", headers);
        expect([400, 401, 403, 404], JSON.stringify(sibling)).toContain(
          sibling.status,
        );
      },
    );
  });
  test("trusted-network exemption skips rate budgets but never authentication", async ({
    request: r,
  }) => {
    await configured(
      r,
      admin,
      { [Q]: 0 },
      { [T]: [], [E]: [input("RATE_LIMIT_EXEMPT_TEST_CIDR")] },
      async () => {
        const a = await until(
          () => get(r, admin),
          (a) => a.status === 200 && !a.headers["x-ratelimit-limit"],
        );
        expect(a.status).toBe(200);
        expect(a.headers["x-ratelimit-limit"]).toBeUndefined();
        expect(
          (await get(r, { ...admin, token: null })).status,
          "exemption grants no caller identity",
        ).toBe(401);
        expect(
          (await writeValue(r, admin, Q, "tenant", valueBody(null))).status,
          "exemption grants no platform-admin",
        ).toBe(403);
      },
    );
  });
  test("PAT guesses spend the address's lookup budget only when one is set", async ({
    request: r,
  }) => {
    const guess = (n: number): Client => ({
      ...other(),
      token: `klt_${String(n).padStart(40, "0")}`,
    });
    await configured(r, other(), { [Q]: null }, { [K]: null }, async () => {
      for (let i = 0; i < 12; i++)
        expect((await get(r, guess(i))).status, "no budget set").toBe(401);
    });
    await configured(r, other(), { [Q]: null }, { [K]: 2 }, async () => {
      // A cached PAT spending nothing is per replica, so it is it::cached_pat_* in the spec.
      let n = 100;
      const a = await until(
        async () => {
          const a = await get(r, guess(n++));
          expect([401, 429, 503], JSON.stringify(a)).toContain(a.status);
          return a;
        },
        (a) => a.status === 429,
      );
      denied(a);
      expect(a.headers["x-ratelimit-limit"], "burst of 2 a minute at 10 s").toBe(
        "1",
      );
    });
  });
  test("sign-in GETs have their own IP budget while password POST keeps its ordinary response", async ({
    request: r,
  }) => {
    const issuer = input("OIDC_ISSUER").replace(/\/+$/, "");
    await configured(
      r,
      admin,
      {},
      { [L]: 2, [E]: [input("RATE_LIMIT_EXEMPT_TEST_CIDR")] },
      async () => {
        const a = await until(
          async () => {
            const a = await r.get(`${issuer}/login`, {
              failOnStatusCode: false,
              maxRedirects: 0,
            });
            // 400: no pending request yet (p1/09a); the limiter runs first.
            expect([200, 302, 303, 400, 429, 503]).toContain(a.status());
            return a;
          },
          (a) => a.status() === 429,
        );
        expect(
          a.status(),
          "login protection remains active on exempt infrastructure",
        ).toBe(429);
        expect(a.headers()["retry-after"]).toMatch(/^[1-9][0-9]*$/);
        const post = await r.post(`${issuer}/login`, {
          form: {},
          failOnStatusCode: false,
          maxRedirects: 0,
        });
        expect([400, 401, 403], await post.text()).toContain(post.status()); // ordinary missing-CSRF/form error, not GET limiter429.
      },
    );
  });
});
