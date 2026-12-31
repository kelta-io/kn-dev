// Spec p8/06: kn-mcp's admin reads and operation plans, always as the caller. Security
// administration an agent reads through read-only delegated permissions (R3–R6), and changes it
// drafts as operation plans that change nothing until its person carries them out (R8–R12, R17).
// Kelta Next only; every case skips until the stack has built p8/06 (support/slices.ts). The
// cases run in order. Where kn-mcp makes no call a case needs (a DELETE or POST of a plan-tier
// route, or an install without the read-only grants), a fixture module's delegated token stands in
// for it (support/delegated.ts). R7: kn-observability's routes through `delegatedCallers`, as kn-mcp's
// consent (`moduleRoutes`) names them.
import { randomUUID } from "node:crypto";

import { expect, test, type APIRequestContext } from "@playwright/test";

import {
  admin,
  call,
  isRecord,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  until,
  type Client,
  type Resource,
} from "../support/api";
import {
  closeFixture,
  delegatedClient,
  installActing,
  uninstall,
  type FixtureInstall,
} from "../support/delegated";
import {
  callTool,
  documentOf,
  ensureLatest,
  expectToolError,
  installApply,
  onAdmin,
  planConsent,
  profileId,
  rpc,
  rpcErrorOf,
  toolsOf,
  collectionEnum,
} from "../support/mcp";
import {
  carryOut,
  errorMeta,
  identity,
  issuerOf,
  planOfDraft,
  readPlan,
  storedUserIdOf,
  withdraw,
} from "../support/plans";
import { MODULE as OBSERVABILITY, TRACE_ID, traced, waitForRequest } from "../support/observability";
import { registerSecret } from "../support/run-secrets";
import { forSlice } from "../support/slices";
import { storedId } from "../../support/wire";

/**
 * The read-only delegated permissions kn-mcp's generated grant holds (R2, R3). MANAGE_EGRESS is
 * delegation-readable too, but the grant needs it for nothing: VIEW_SETUP reads `egress-hosts` (R2,
 * rule 1).
 */
const READ_ONLY = ["MANAGE_CONNECTED_APPS", "MANAGE_SANDBOXES", "MANAGE_USERS"];
const SYSTEM_READS = ["connected-apps", "sandboxes", "egress-hosts"];

function rowsOf(document: Record<string, unknown>): Record<string, unknown>[] {
  return Array.isArray(document.data) ? document.data.filter(isRecord) : [];
}

/** A user of tenant A on Standard User; answers its id and its creation's delivery work id. */
async function createUser(request: APIRequestContext): Promise<{ id: string; workId: string | null }> {
  const standard = await profileId(request, admin, "Standard User");
  const email = `${uniqueName("acc-p806").replace(/_/g, "-")}@example.com`;
  const made = await call(request, admin, "POST", "/api/users", {
    data: {
      type: "users",
      attributes: { email, firstName: "Plan", lastName: "Acceptance" },
      relationships: { profileId: { data: { type: "profiles", id: standard } } },
    },
  });
  expect(made.status, show(made)).toBe(201);
  const data = made.body.data;
  const meta = isRecord(data) && isRecord(data.meta) ? data.meta : {};
  const work = isRecord(meta.identityWork) ? meta.identityWork : {};
  return { id: resourceOf(made).id, workId: typeof work.id === "string" ? work.id : null };
}

async function deactivate(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, "PATCH", `/api/users/${id}`, { data: { type: "users", id, attributes: { status: "INACTIVE" } } });
}

/** A machine connected app of tenant A with one grant: a secret minted and one client_credentials token. */
async function appWithGrant(request: APIRequestContext): Promise<string> {
  const made = await call(request, admin, "POST", "/api/connected-apps", {
    data: {
      type: "connected-apps",
      attributes: {
        name: uniqueName("acc-p806-app"),
        clientType: "confidential",
        grantTypes: ["client_credentials"],
        scopes: ["api"],
      },
    },
  });
  expect(made.status, show(made)).toBe(201);
  const app = resourceOf(made);
  const minted = await identity(request, admin, "POST", "/connected-app-secrets", {
    data: {
      type: "connected-app-secrets",
      attributes: {},
      // kn-identity takes the stored UUID here (as in the auth suite).
      relationships: { connectedApp: { data: { type: "connected-apps", id: storedId("coa", app.id) } } },
    },
  });
  expect(minted.status, show(minted)).toBe(201);
  const secret = registerSecret(String(resourceOf(minted).attributes.secret));
  const issuer = issuerOf(admin);
  const discovery = await request.get(`${issuer}/.well-known/openid-configuration`, { failOnStatusCode: false });
  expect(discovery.status()).toBe(200);
  const endpoint = new URL(String(((await discovery.json()) as Record<string, unknown>).token_endpoint));
  // The runner reaches the issuer at OIDC_ISSUER_BASE's origin, whatever origin discovery names.
  const tokenUrl = `${new URL(issuer).origin}${endpoint.pathname}`;
  const basic = Buffer.from(`${encodeURIComponent(String(app.attributes.clientId))}:${encodeURIComponent(secret)}`).toString("base64");
  const answer = await until(
    async () => {
      const response = await request.post(tokenUrl, {
        form: { grant_type: "client_credentials" },
        headers: { Accept: "application/json", Authorization: `Basic ${basic}` },
        failOnStatusCode: false,
        maxRedirects: 0,
      });
      const json = (await response.json().catch(() => ({}))) as Record<string, unknown>;
      if (typeof json.access_token === "string") registerSecret(json.access_token);
      return response.status();
    },
    (status) => status !== 401,
    15_000,
  );
  expect(answer, "the app's machine token").toBe(200);
  return app.id;
}

test.describe("P8.06 kn-mcp admin read and plan", forSlice("p8/06"), () => {
  test.describe.configure({ mode: "serial" });

  let appId: string;
  let full: FixtureInstall | null = null;
  let bare: FixtureInstall | null = null;
  let invitee: { id: string; workId: string | null } | null = null;
  let invitationPlan: string | null = null;
  const plans: string[] = [];

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    appId = await appWithGrant(request);
    invitee = await createUser(request);
  });

  test.afterAll(async ({ request }) => {
    for (const id of plans) await withdraw(request, admin, id);
    if (invitee !== null) await deactivate(request, invitee.id);
    await call(request, admin, "DELETE", `/api/connected-apps/${appId}`);
    await uninstall(request, admin, full);
    await uninstall(request, admin, bare);
    await closeFixture();
  });

  /** A delegated token of the admin through a fixture install holding the read-only grants (as kn-mcp's do). */
  async function fullToken(request: APIRequestContext): Promise<Client> {
    if (full === null) {
      full = await installActing(request, admin, "p806-full", {
        system: ["VIEW_SETUP", "CUSTOMIZE_APPLICATION"],
        readOnlySystem: ["MANAGE_USERS", "MANAGE_CONNECTED_APPS"],
      });
    }
    return delegatedClient(request, admin, full);
  }

  /** A delegated token of the admin through a fixture install without any read-only grant. */
  async function bareToken(request: APIRequestContext): Promise<Client> {
    if (bare === null) bare = await installActing(request, admin, "p806-bare", { system: ["VIEW_SETUP"] });
    return delegatedClient(request, admin, bare);
  }

  /** The app's grants on kn-identity, whose filter takes the stored UUID (as in the auth suite). */
  function grantsPath(): string {
    return `/connected-app-grants?filter[connectedApp]=${storedId("coa", appId)}`;
  }

  async function grantId(request: APIRequestContext): Promise<string> {
    const listed = await identity(request, admin, "GET", grantsPath());
    expect(listed.status, show(listed)).toBe(200);
    const rows = resourcesOf(listed);
    expect(rows.length, show(listed)).toBeGreaterThan(0);
    return rows[0].id;
  }

  // -------------------------------------------------------------------------------------------
  // System collections through the read-only set (R4, R6, R8)
  // -------------------------------------------------------------------------------------------

  test.describe("as tenant A's admin", () => {
    test("list_records of connected-apps, sandboxes and egress-hosts returns rows", async ({ request }) => {
      const tools = await toolsOf(request, onAdmin(admin));
      for (const collection of SYSTEM_READS) expect(collectionEnum(tools, "list_records"), collection).toContain(collection);
      // R6: the write tools' enums stay user collections only.
      const everyday = await toolsOf(request, admin);
      for (const collection of SYSTEM_READS) expect(collectionEnum(everyday, "update_record"), collection).not.toContain(collection);
      for (const collection of SYSTEM_READS) {
        const listed = documentOf(await callTool(request, onAdmin(admin), "list_records", { collection }));
        expect(Array.isArray(listed.data), `${collection}: ${JSON.stringify(listed)}`).toBe(true);
      }
      const apps = documentOf(await callTool(request, onAdmin(admin), "list_records", { collection: "connected-apps" }));
      expect(rowsOf(apps).map((row) => row.id)).toContain(appId);
      // No secret reaches a generic read path (K6).
      expect(JSON.stringify(apps)).not.toMatch(/kcs_/);
    });

    test("update_record of profiles is refused, and a delegated write is OPERATION_NEEDS_APPROVAL", async ({ request }) => {
      const id = await profileId(request, admin, "Standard User");
      const before = await call(request, admin, "GET", `/api/profiles/${id}`);
      expect(before.status, show(before)).toBe(200);
      // R6: `profiles` is not in the write tools' enum, so kn-mcp sends nothing.
      const attributes = { description: "changed by an agent" };
      const unlisted = expectToolError(await callTool(request, admin, "update_record", { collection: "profiles", id, attributes }), 400, "INVALID_ARGUMENT");
      expect(unlisted.source, JSON.stringify(unlisted)).toEqual({ pointer: "/collection" });
      // R8: the platform refuses a delegated token's write itself, whatever the module sends.
      const direct = await call(request, await fullToken(request), "PATCH", `/api/profiles/${id}`, { data: { type: "profiles", id, attributes } });
      expect(errorMeta(direct, 403, "OPERATION_NEEDS_APPROVAL").collection, show(direct)).toBe("profiles");
      const after = await call(request, admin, "GET", `/api/profiles/${id}`);
      expect(resourceOf(after).attributes.description).toEqual(resourceOf(before).attributes.description);
    });
  });

  // -------------------------------------------------------------------------------------------
  // kn-identity's delegated reads (R5)
  // -------------------------------------------------------------------------------------------

  // Fails on every topology: kn-mcp sends an issuer operation to `{KN_MODULE_API_BASE}/{slug}/…`,
  // where the edge serves the shell, not kn-identity (`502 PLATFORM_UNAVAILABLE`). R18 has to say
  // where a delegated token for the issuer goes first. The next cases call kn-identity directly.
  test.fixme("lists a connected app's grants and reads delivery work", async ({ request }) => {
    const grants = await until(
      async () => documentOf(await callTool(request, onAdmin(admin), "list_connected_app_grants", { filter: { connectedApp: appId } })),
      (document) => rowsOf(document).length > 0,
      15_000,
    );
    expect(rowsOf(grants).length, JSON.stringify(grants)).toBeGreaterThan(0);
    const one = documentOf(await callTool(request, onAdmin(admin), "get_connected_app_grant", { id: String(rowsOf(grants)[0].id) }));
    expect(isRecord(one.data) && one.data.type, JSON.stringify(one)).toBe("connected-app-grants");
    // No token of the grant reaches the agent.
    expect(JSON.stringify(grants)).not.toMatch(/access_token|refresh_token/);
    const workId = invitee?.workId ?? null;
    test.skip(workId === null, "the user create answered no identity work (spec p2/17)");
    const work = documentOf(await callTool(request, onAdmin(admin), "get_user_delivery_work", { operationId: workId }));
    expect(isRecord(work.data) && work.data.type, JSON.stringify(work)).toBe("user-delivery-work");
    expect(isRecord(work.data) && isRecord(work.data.attributes) && work.data.attributes.userId).toBe(invitee?.id);
    const foreign = { operationId: workId, tenantId: randomUUID() };
    expectToolError(await callTool(request, onAdmin(admin), "get_user_delivery_work", foreign), 403);
  });

  test("a delegated read without the install's read-only grant is 403", async ({ request }) => {
    const token = await bareToken(request);
    const refused = await identity(request, token, "GET", grantsPath());
    expect(refused.status, show(refused)).toBe(403);
    expect(refused.body.data, show(refused)).toBeUndefined();
    // The control: the same caller through an install that holds the read-only grant.
    const allowed = await identity(request, await fullToken(request), "GET", grantsPath());
    expect(allowed.status, show(allowed)).toBe(200);
  });

  test("a delegated DELETE connected-app-grants/{id} is refused at the edge and in kn-identity", async ({ request }) => {
    const id = await grantId(request);
    const token = await fullToken(request);
    // The DELETE row keeps `session-only` (R5 d), so the edge answers before kn-identity; kn-identity's
    // own refusal of a delegated DELETE is kn_identity::routes::tests::only_listed_reads_admit_delegated.
    const refused = await identity(request, token, "DELETE", `/connected-app-grants/${id}`);
    expect(refused.status, show(refused)).toBe(403);
    // The GET of the same grant is admitted: the split row (R5 d).
    const read = await identity(request, token, "GET", `/connected-app-grants/${id}`);
    expect(read.status, show(read)).toBe(200);
    const after = resourceOf(await identity(request, admin, "GET", `/connected-app-grants/${id}`));
    expect(after.attributes.revokedAt ?? null, JSON.stringify(after.attributes)).toBeNull();
  });

  test("a delegated POST user-invitations is refused", async ({ request }) => {
    const target = invitee?.id ?? "";
    const refused = await identity(request, await fullToken(request), "POST", "/user-invitations", {
      data: { type: "user-invitations", attributes: { userId: target } },
    });
    expect(refused.status, show(refused)).toBe(403);
    expect(refused.body.data, show(refused)).toBeUndefined();
  });

  test("a delegated read with another tenantId is 403", async ({ request }) => {
    const workId = invitee?.workId ?? null;
    test.skip(workId === null, "the user create answered no identity work (spec p2/17)");
    const foreign = randomUUID();
    const direct = await identity(request, await fullToken(request), "GET", `/user-delivery-work/${workId}?tenantId=${foreign}`);
    expect(direct.status, show(direct)).toBe(403);
  });

  // -------------------------------------------------------------------------------------------
  // Plan-tier refusals and drafts (R8, R9, R17)
  // -------------------------------------------------------------------------------------------

  test("a direct reindex is refused with the draft tool named", async ({ request }) => {
    const tools = await toolsOf(request, onAdmin(admin));
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    expect(byName.has("start_search_reindex"), "no tool performs a plan-tier operation (K9)").toBe(false);
    const draft = byName.get("draft_start_search_reindex");
    expect(draft, "the draft tool").toBeDefined();
    expect(draft?.description ?? "").toMatch(/^Drafts this change for your person to approve: nothing changes until they do\./);
    expect(draft?.annotations?.readOnlyHint).toBe(false);
    expect(draft?.annotations?.destructiveHint).toBe(false);
    // The operation itself, sent with a delegated token, is refused before the handler.
    const direct = await call(request, await fullToken(request), "POST", "/api/admin/search-reindexes", {
      data: { type: "search-reindexes", attributes: { collection: null } },
    });
    expect(errorMeta(direct, 403, "OPERATION_NEEDS_APPROVAL").operation).toBe("startSearchReindex");
    // The operation's own name is no tool on either address.
    for (const client of [admin, onAdmin(admin)]) {
      const called = await rpc(request, client, "tools/call", { name: "start_search_reindex", arguments: { attributes: {} } });
      expect(rpcErrorOf(called).code).toBe(-32602);
    }
  });

  test("an invitation draft changes nothing until carried out", async ({ request }) => {
    const target = invitee?.id ?? "";
    const before = await call(request, admin, "GET", `/api/audit-events?sort=-createdAt&page[size]=50`);
    expect(before.status, show(before)).toBe(200);
    const plan = planOfDraft(
      await callTool(request, onAdmin(admin), "draft_request_user_invitation", {
        attributes: { userId: target },
        note: "Invite the new teammate so they can sign in.",
      }),
    );
    invitationPlan = plan.id;
    plans.push(plan.id);
    expect(plan.attributes.state).toBe("pending");
    expect(plan.attributes.operation).toBe("requestUserInvitation");
    expect(String(plan.attributes.requestDigest)).toMatch(/^[0-9a-f]{64}$/);
    expect(plan.attributes.approveCommand).toBe(`kelta approve ${plan.id}`);
    expect(plan.attributes.note).toBe("Invite the new teammate so they can sign in.");
    expect(plan.relationships?.requestedBy?.data).toEqual({ type: "users", id: await storedUserIdOf(request, admin) });
    const via = plan.relationships?.via?.data;
    expect(isRecord(via) && via.type, JSON.stringify(plan.relationships)).toBe("users");
    // Nothing else happened: the plan reads back pending, and no invitation of the user is audited.
    expect((await readPlan(request, admin, plan.id)).attributes.state).toBe("pending");
    const seen = new Set(resourcesOf(before).map((event) => event.id));
    const after = await call(request, admin, "GET", `/api/audit-events?sort=-createdAt&page[size]=50`);
    const fresh = resourcesOf(after).filter((event) => !seen.has(event.id));
    const invited = fresh.filter(
      (event) => /invit/i.test(String(event.attributes.eventType)) && JSON.stringify(event.attributes).includes(target),
    );
    expect(invited.map((event) => event.attributes.eventType)).toEqual([]);
    expect(fresh.some((event) => event.attributes.eventType === "operation-plan.created")).toBe(true);
    // The draft reads back through the generated tool, which shows the agent only its caller's plans.
    const listed = documentOf(await callTool(request, onAdmin(admin), "list_operation_plans", { filter: { state: "pending" } }));
    expect(rowsOf(listed).map((row) => row.id)).toContain(plan.id);
  });

  test("get_operation_plan shows applied after kelta approve", async ({ request }) => {
    expect(invitationPlan, "the draft of the previous case").not.toBeNull();
    const id = invitationPlan as string;
    // What `kelta approve <id>` sends after the typed confirmation: the request on the person's session.
    const carried = await carryOut(request, admin, "requestUserInvitation", id, {
      data: { type: "user-invitations", attributes: { userId: invitee?.id } },
    });
    expect(carried.status, show(carried)).toBe(202);
    const read = await until(
      async () => documentOf(await callTool(request, onAdmin(admin), "get_operation_plan", { id })),
      (document) => isRecord(document.data) && isRecord(document.data.attributes) && document.data.attributes.state === "applied",
      30_000,
    );
    const plan = read.data as Resource;
    expect(plan.attributes.state, JSON.stringify(read)).toBe("applied");
    expect(isRecord(plan.attributes.outcome) && plan.attributes.outcome.status).toBe(202);
  });

  // -------------------------------------------------------------------------------------------
  // Consent (R21) and kn-observability (R7)
  // -------------------------------------------------------------------------------------------

  test("the upgrade's consent lists the read-only grants", async ({ request }) => {
    const delegated = (await planConsent(request, admin, await ensureLatest(request, admin))).delegated;
    const readOnly = isRecord(delegated) && isRecord(delegated.readOnlySystem) ? delegated.readOnlySystem : {};
    expect([...(Array.isArray(readOnly.permissions) ? readOnly.permissions : [])].sort(), JSON.stringify(delegated)).toEqual(READ_ONLY);
    expect(readOnly.disclosure).toContain("It can never use them to change anything");
    // The stored consent record names the same grants.
    const text = JSON.stringify(await installApply(request, admin, null));
    expect(text).toContain("readOnlySystem");
    for (const name of READ_ONLY) expect(text, name).toContain(name);
    // The read-only grants stay out of the full delegated grant (R3).
    for (const refused of ["MODIFY_ALL_DATA", "MANAGE_MODULES", "MANAGE_DELEGATED_ADMINS"]) expect(text, refused).not.toContain(refused);
  });

  test("reads the request log and a request's spans through kn-observability", async ({ request }) => {
    // R7: the generated tools read kn-observability's `delegatedCallers` routes as the caller.
    const names = (await toolsOf(request, onAdmin(admin))).map((tool) => tool.name);
    for (const name of ["list_requests", "get_request", "list_request_spans", "get_request_span", "list_logs"]) {
      expect(names, name).toContain(name);
    }
    const { requestId } = await traced(request, admin, "/api/me");
    const row = await waitForRequest(request, admin, requestId);
    const traceId = String(row.attributes.traceId);
    expect(traceId).toMatch(TRACE_ID);
    const listed = documentOf(await callTool(request, onAdmin(admin), "list_requests", { filter: { requestId } }));
    expect(rowsOf(listed).length, JSON.stringify(listed)).toBe(1);
    const detail = documentOf(await callTool(request, onAdmin(admin), "get_request", { traceId }));
    expect(isRecord(detail.data) && detail.data.id, JSON.stringify(detail)).toBe(traceId);
    const spans = documentOf(await callTool(request, onAdmin(admin), "list_request_spans", { traceId }));
    const first = rowsOf(spans)[0];
    expect(first, JSON.stringify(spans)).toBeDefined();
    const span = documentOf(await callTool(request, onAdmin(admin), "get_request_span", { traceId, spanId: String(first.id) }));
    expect(isRecord(span.data) && span.data.id, JSON.stringify(span)).toBe(first.id);
  });

  test("an install without the moduleRoutes consent is 403 on kn-observability", async ({ request }) => {
    // R7, p8/05 C9: the route permission alone is not consent; `moduleRoutes` names the route. A
    // delegated POST is refused even where the GET is consented.
    let without: FixtureInstall | null = null;
    let consented: FixtureInstall | null = null;
    try {
      without = await installActing(request, admin, "p806-r7-without", { system: ["KN_OBSERVABILITY__READ"] });
      const plain = await delegatedClient(request, admin, without);
      const refused = await call(request, plain, "GET", `${OBSERVABILITY}/requests`);
      expect(refused.status, show(refused)).toBe(403);
      consented = await installActing(request, admin, "p806-r7-consented", {
        system: ["KN_OBSERVABILITY__READ"],
        moduleRoutes: [{ module: "kn-observability", routes: ["requests"] }],
      });
      const agent = await delegatedClient(request, admin, consented);
      const read = await call(request, agent, "GET", `${OBSERVABILITY}/requests`);
      expect(read.status, show(read)).toBe(200);
      const logs = await call(request, agent, "GET", `${OBSERVABILITY}/logs`);
      expect(logs.status, `a route the consent does not name: ${show(logs)}`).toBe(403);
    } finally {
      await uninstall(request, admin, without);
      await uninstall(request, admin, consented);
    }
  });
});
