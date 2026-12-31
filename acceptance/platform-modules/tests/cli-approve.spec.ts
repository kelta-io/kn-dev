// Spec p8/06 R11–R15: a person carries out an operation plan. `kelta approve <id>` needs a terminal
// and a typed confirmation (R13), so these cases send what it sends after that confirmation: the
// plan's request, built from the contract (support/plans.ts `OPERATIONS`), on the person's own
// session with `Kn-Operation-Plan: <id>`. The CLI's own steps (the bundled contract, its digest,
// PLAN_CHANGED, PLAN_UNKNOWN_OPERATION, the confirmation) are kn-cli's `approve.test.ts`. An agent
// drafts through kn-mcp's draft tools; a module apply, whose gate MANAGE_MODULES is not delegation
// readable, and a config apply of a security type, which no agent may plan (p5/15 C2), are drafted by
// the person's own session (`POST /api/operation-plans` needs only the gate).
// Kelta Next only; every case skips until the stack has built p8/06. The cases run in order.
import { randomUUID } from "node:crypto";

import { expect, test, type APIRequestContext } from "@playwright/test";

import {
  admin,
  call,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  until,
  type Client,
  type Resource,
} from "../support/api";
import { closeFixture, installActing, uninstall, type FixtureInstall } from "../support/delegated";
import {
  callTool,
  dropScratch,
  ensureLatest,
  expectToolError,
  grant,
  mintPat,
  onAdmin,
  profileId,
  scratchCollection,
  type Scratch,
} from "../support/mcp";
import {
  carryOut,
  drafted,
  errorMeta,
  expectMismatch,
  planIn,
  planOfDraft,
  readPlan,
  send,
  withdraw,
} from "../support/plans";
import { forSlice } from "../support/slices";

const SANDBOX_SETTLE_MS = 180_000;

function reindexBody(collection: string | null): unknown {
  return { data: { type: "search-reindexes", attributes: { collection } } };
}

function invitationBody(userId: string): unknown {
  return { data: { type: "user-invitations", attributes: { userId } } };
}

async function createUser(request: APIRequestContext): Promise<string> {
  const standard = await profileId(request, admin, "Standard User");
  const made = await call(request, admin, "POST", "/api/users", {
    data: {
      type: "users",
      attributes: { email: `${uniqueName("acc-p806-cli").replace(/_/g, "-")}@example.com`, firstName: "Approve", lastName: "Acceptance" },
      relationships: { profileId: { data: { type: "profiles", id: standard } } },
    },
  });
  expect(made.status, show(made)).toBe(201);
  return resourceOf(made).id;
}

async function deactivate(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, "PATCH", `/api/users/${id}`, { data: { type: "users", id, attributes: { status: "INACTIVE" } } });
}

async function assignProfile(request: APIRequestContext, userId: string, profile: string): Promise<void> {
  const moved = await call(request, admin, "PATCH", `/api/users/${userId}`, {
    data: { type: "users", id: userId, relationships: { profileId: { data: { type: "profiles", id: profile } } } },
  });
  expect(moved.status, show(moved)).toBe(200);
}

/** Tenant audit events, newest first, until one satisfies `accept` (30 s); the caller asserts. */
async function auditUntil(request: APIRequestContext, accept: (events: Resource[]) => boolean): Promise<Resource[]> {
  const last = await until(
    () => call(request, admin, "GET", "/api/audit-events?sort=-createdAt&page[size]=100"),
    (result) => result.status === 200 && accept(resourcesOf(result)),
    30_000,
  );
  expect(last.status, show(last)).toBe(200);
  return resourcesOf(last);
}

function mentions(event: Resource, value: string): boolean {
  return JSON.stringify(event.attributes).includes(value);
}

test.describe("P8.06 carrying out an operation plan", forSlice("p8/06"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;
  let target: FixtureInstall | null = null;
  let invitation: string | null = null;
  const users: string[] = [];
  const plans: string[] = [];

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_p806_cli"), ["title"]);
  });

  test.afterAll(async ({ request }) => {
    for (const id of plans) await withdraw(request, admin, id);
    for (const id of users) await deactivate(request, id);
    await dropScratch(request, admin, scratch);
    await uninstall(request, admin, target);
    await closeFixture();
  });

  function sc(): Scratch {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  }

  /** The agent drafts a reindex of the scratch collection through kn-mcp; answers the plan. */
  async function reindexDraft(request: APIRequestContext): Promise<Resource> {
    const plan = planOfDraft(
      await callTool(request, onAdmin(admin), "draft_start_search_reindex", { attributes: { collection: sc().name }, note: "Rebuild the index." }),
    );
    plans.push(plan.id);
    return plan;
  }

  /** The agent drafts an invitation of `userId` as `client` through kn-mcp; answers the plan. */
  async function invitationDraft(request: APIRequestContext, userId: string, client: Client = admin): Promise<Resource> {
    const plan = planOfDraft(
      await callTool(request, onAdmin(client), "draft_request_user_invitation", { attributes: { userId }, note: "Invite them." }),
    );
    plans.push(plan.id);
    return plan;
  }

  // -------------------------------------------------------------------------------------------
  // A plan with a basis, and the sandbox refresh (R11)
  // -------------------------------------------------------------------------------------------

  test("a module plan whose digest moved is PLAN_CHANGED", async ({ request }) => {
    target = await installActing(request, admin, "p806-target", { system: ["VIEW_SETUP"] });
    const installId = target.installId;
    const relationships = { tenantModule: { data: { type: "tenant-modules", id: installId } } };
    const planned = await call(request, admin, "POST", "/api/tenant-module-plans", {
      data: { type: "tenant-module-plans", attributes: { operation: "uninstall" }, relationships },
    });
    expect(planned.status, show(planned)).toBe(200);
    const digest = resourceOf(planned).id;
    const body = {
      data: { type: "tenant-module-applies", attributes: { operation: "uninstall", planDigest: digest, allowDestructive: false }, relationships },
    };
    const plan = await drafted(request, admin, {
      operation: "applyTenantModulePlan",
      parameters: {},
      body,
      basis: { kind: "tenant-module", digest },
      note: "Remove the module.",
    });
    plans.push(plan.id);
    // The install changes after the plan: its digest moves.
    const disabled = await call(request, admin, "PATCH", `/api/tenant-modules/${installId}`, {
      data: { type: "tenant-modules", id: installId, attributes: { enabled: false } },
    });
    expect(disabled.status, show(disabled)).toBe(200);
    // What `kelta approve` recomputes as the person: a digest other than the basis is PLAN_CHANGED
    // (exit 5) and nothing is sent.
    const again = await call(request, admin, "POST", "/api/tenant-module-plans", {
      data: { type: "tenant-module-plans", attributes: { operation: "uninstall" }, relationships },
    });
    expect(again.status, show(again)).toBe(200);
    expect(resourceOf(again).id, "the recomputed digest").not.toBe(digest);
    // Sent anyway, the apply recomputes under its locks and refuses the stale digest (K5). A plan runs
    // at most once, so the refusal leaves it failed (D10): the agent drafts the change again.
    const stale = await carryOut(request, admin, "applyTenantModulePlan", plan.id, body);
    expect(errorMeta(stale, 409, "PLAN_STALE").currentPlanDigest).toBe(resourceOf(again).id);
    const failed = await planIn(request, admin, plan.id, ["failed"]);
    expect(failed.attributes.state, JSON.stringify(failed.attributes)).toBe("failed");
    expect(failed.attributes.outcome).toEqual({ status: 409, errorCodes: ["PLAN_STALE"] });
    const install = await call(request, admin, "GET", `/api/tenant-modules/${installId}`);
    expect(install.status, show(install)).toBe(200);
  });

  test("a config plan of profiles applies as the person", async ({ request }) => {
    const name = uniqueName("Acc p806 profile");
    const items = [{ configType: "profiles", content: { name, description: "kn-dev acceptance p8/06" } }];
    // An agent cannot plan a security type: `plan_config` names only the types its meet may write
    // (p5/15 C2), so kn-mcp sends nothing. The person's own session plans and drafts it.
    const unlisted = expectToolError(await callTool(request, onAdmin(admin), "plan_config", { items }), 400, "INVALID_ARGUMENT");
    expect(JSON.stringify(unlisted.source)).toContain("/items/0/configType");
    const planned = await call(request, admin, "POST", "/api/admin/config/plans", { data: { type: "config-plans", attributes: { items } } });
    expect(planned.status, show(planned)).toBe(200);
    const { digest, touchesAdministrators } = resourceOf(planned).attributes;
    const body = {
      data: { type: "config-applies", attributes: { items, planDigest: digest, touchesAdministrators: touchesAdministrators === true, allowDestructive: false } },
    };
    const plan = await drafted(request, admin, {
      operation: "applyConfigTree",
      parameters: {},
      body,
      basis: { kind: "config", digest },
      note: "Add the profile.",
    });
    plans.push(plan.id);
    expect(plan.attributes.basis).toEqual({ kind: "config", digest });
    try {
      // `kelta approve` recomputes the plan as the person and compares the digest (R13 step 6).
      const mine = await call(request, admin, "POST", "/api/admin/config/plans", { data: { type: "config-plans", attributes: { items } } });
      expect(mine.status, show(mine)).toBe(200);
      expect(resourceOf(mine).attributes.digest).toBe(digest);
      const applied = await carryOut(request, admin, "applyConfigTree", plan.id, body);
      expect([200, 201], show(applied)).toContain(applied.status);
      expect((await planIn(request, admin, plan.id, ["applied"])).attributes.state).toBe("applied");
      const found = await call(request, admin, "GET", `/api/profiles?filter%5Bname%5D=${encodeURIComponent(name)}`);
      expect(resourcesOf(found).map((row) => row.attributes.name)).toContain(name);
    } finally {
      const found = await call(request, admin, "GET", `/api/profiles?filter%5Bname%5D=${encodeURIComponent(name)}`);
      if (found.status === 200) for (const row of resourcesOf(found)) await call(request, admin, "DELETE", `/api/profiles/${row.id}`);
    }
  });

  test("a sandbox refresh is planned as the person and carried out", async ({ request }) => {
    test.setTimeout(3 * SANDBOX_SETTLE_MS);
    const created = await call(request, admin, "POST", "/api/admin/sandboxes", {
      data: { type: "sandboxes", attributes: { name: `acc-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 5)}` } },
    });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    try {
      const active = await until(
        () => call(request, admin, "GET", `/api/admin/sandboxes/${id}`),
        (read) => read.status === 200 && resourceOf(read).attributes.status === "ACTIVE",
        SANDBOX_SETTLE_MS,
      );
      expect(resourceOf(active).attributes.status, show(active)).toBe("ACTIVE");
      // The agent drafts the refresh with its parameters and no digest: only the signed-in owner may
      // plan a refresh (K5), so the plan's digest member is left out of the request digest (R9, R11).
      const plan = planOfDraft(await callTool(request, onAdmin(admin), "draft_refresh_sandbox", { id, attributes: {}, note: "Refresh it." }));
      plans.push(plan.id);
      // `kelta approve` plans the refresh as the person…
      const planned = await call(request, admin, "POST", `/api/admin/sandboxes/${id}/refresh-plans`, {
        data: { type: "sandbox-refresh-plans", attributes: {} },
      });
      expect(planned.status, show(planned)).toBe(200);
      const digest = String(resourceOf(planned).attributes.digest);
      // …and sends the refresh with that digest.
      const refreshed = await carryOut(request, admin, "refreshSandbox", plan.id, { data: { type: "sandbox-refreshes", attributes: { planDigest: digest } } }, { id });
      expect(refreshed.status, show(refreshed)).toBe(200);
      expect((await planIn(request, admin, plan.id, ["applied"])).attributes.state).toBe("applied");
    } finally {
      await call(request, admin, "POST", `/api/admin/sandboxes/${id}/archives`, { data: { type: "sandbox-archives", attributes: {} } });
    }
  });

  // -------------------------------------------------------------------------------------------
  // The service consumes the plan (R12)
  // -------------------------------------------------------------------------------------------

  test("a PAT with the plan header is PLAN_MISMATCH session", async ({ request }) => {
    const plan = await reindexDraft(request);
    const minted = await mintPat(request, admin, new Date(Date.now() + 3_600_000));
    try {
      const patClient: Client = { label: "tenant A admin PAT", base: admin.base, token: minted.token };
      expectMismatch(await carryOut(request, patClient, "startSearchReindex", plan.id, reindexBody(sc().name)), "session");
      expect((await readPlan(request, admin, plan.id)).attributes.state).toBe("pending");
    } finally {
      await call(request, admin, "DELETE", `/api/me/tokens/${minted.id}`);
    }
  });

  test("another user's session is PLAN_MISMATCH actor", async ({ request }) => {
    const other = need(member, "MEMBER_TOKEN is required");
    const plan = await reindexDraft(request);
    expectMismatch(await carryOut(request, other, "startSearchReindex", plan.id, reindexBody(sc().name)), "actor");
    expect((await readPlan(request, admin, plan.id)).attributes.state).toBe("pending");
  });

  test("an edited body is PLAN_MISMATCH digest", async ({ request }) => {
    const plan = await reindexDraft(request);
    // Every user collection instead of the one drafted.
    expectMismatch(await carryOut(request, admin, "startSearchReindex", plan.id, reindexBody(null)), "digest");
    expect((await readPlan(request, admin, plan.id)).attributes.state).toBe("pending");
  });

  test("a second request with the header is PLAN_MISMATCH state", async ({ request }) => {
    const plan = await reindexDraft(request);
    const first = await carryOut(request, admin, "startSearchReindex", plan.id, reindexBody(sc().name));
    expect(first.status, show(first)).toBe(202);
    expect((await readPlan(request, admin, plan.id)).attributes.state).toBe("applied");
    expectMismatch(await carryOut(request, admin, "startSearchReindex", plan.id, reindexBody(sc().name)), "state");
  });

  test("kn-identity reports the outcome of an approved invitation", async ({ request }) => {
    const userId = await createUser(request);
    users.push(userId);
    const plan = await invitationDraft(request, userId);
    invitation = plan.id;
    const carried = await carryOut(request, admin, "requestUserInvitation", plan.id, invitationBody(userId));
    expect(carried.status, show(carried)).toBe(202);
    // kn-identity reserved the plan before its effect and reported the outcome after its commit.
    const applied = await planIn(request, admin, plan.id, ["applied"]);
    expect(applied.attributes.outcome).toEqual({ status: 202, errorCodes: [] });
    expect(applied.attributes.decidedAt).toEqual(expect.any(String));
  });

  test("the carried-out invitation is audited with the person as actor and the plan id", async ({ request }) => {
    expect(invitation, "the plan of the previous case").not.toBeNull();
    const id = invitation as string;
    const person = resourceOf(await call(request, admin, "GET", "/api/me")).id;
    const carriedOut = (event: Resource): boolean => event.attributes.eventType === "operation-plan.applied" && mentions(event, id);
    // The plan's own event names the plan, the operation and the person (D10: the invitation's
    // event does not name the plan).
    const applied = (await auditUntil(request, (rows) => rows.some(carriedOut))).find(carriedOut);
    expect(applied, "operation-plan.applied").toBeDefined();
    expect(applied?.attributes.details).toMatchObject({ planId: id, operation: "requestUserInvitation", status: 202 });
    expect(applied?.relationships?.actor?.data, JSON.stringify(applied)).toEqual({ type: "users", id: person });
    // The plan's events never carry its body.
    expect(JSON.stringify(applied?.attributes)).not.toContain("user-invitations");
  });

  test("a forged plan header is refused and not recorded", async ({ request }) => {
    const forged = randomUUID();
    expectMismatch(await carryOut(request, admin, "startSearchReindex", forged, reindexBody(sc().name)), "state");
    // A refused request is not audited as carrying a plan out (R14).
    const recent = await call(request, admin, "GET", "/api/audit-events?sort=-createdAt&page[size]=100");
    expect(recent.status, show(recent)).toBe(200);
    expect(resourcesOf(recent).filter((event) => mentions(event, forged)).map((event) => event.attributes.eventType)).toEqual([]);
  });

  test("a person without MANAGE_USERS carries out an invitation draft and gets 403", async ({ request }) => {
    const person = need(member, "MEMBER_TOKEN is required");
    const userId = await createUser(request);
    users.push(userId);
    // A built-in profile's permissions cannot change, so the member moves to a profile of its own. It
    // holds MANAGE_USERS while its agent drafts, and no longer when the plan is carried out.
    const standard = await profileId(request, admin, "Standard User");
    const me = resourceOf(await call(request, person, "GET", "/api/me")).id;
    const own = await call(request, admin, "POST", "/api/profiles", {
      data: { type: "profiles", attributes: { name: uniqueName("Acc p806 inviter"), description: "kn-dev acceptance p8/06" } },
    });
    expect(own.status, show(own)).toBe(201);
    const inviter = resourceOf(own).id;
    let grantRow: string | null = null;
    try {
      for (const permissionName of ["API_ACCESS", "KN_MCP__USE", "KN_MCP__ADMIN", "MANAGE_USERS"])
        grantRow = await grant(request, admin, "profile-system-permissions", { profileId: inviter, permissionName });
      await assignProfile(request, me, inviter);
      const plan = await until(
        () => callTool(request, onAdmin(person), "draft_request_user_invitation", { attributes: { userId }, note: "Invite them." }),
        (result) => !result.isError,
        30_000,
      ).then(planOfDraft);
      plans.push(plan.id);
      const revoked = await call(request, admin, "DELETE", `/api/profile-system-permissions/${grantRow}`);
      expect(revoked.status, show(revoked)).toBe(204);
      const lost = await until(
        () => send(request, person, "GET", `${person.base}/api/me/permissions`),
        (read) => {
          const data = read.body.data;
          const held = isRecord(data) && isRecord(data.attributes) && isRecord(data.attributes.systemPermissions) ? data.attributes.systemPermissions : {};
          return read.status === 200 && held.MANAGE_USERS !== true;
        },
        30_000,
      );
      expect(lost.status, show(lost)).toBe(200);
      // The person's own authority decides the request (R15): the plan adds checks, never a grant.
      const refused = await carryOut(request, person, "requestUserInvitation", plan.id, invitationBody(userId));
      expect(refused.status, show(refused)).toBe(403);
      expect(refused.body.data, show(refused)).toBeUndefined();
      const after = await readPlan(request, person, plan.id);
      expect(["pending", "failed"], JSON.stringify(after.attributes)).toContain(String(after.attributes.state));
      if (after.attributes.state === "failed") expect(isRecord(after.attributes.outcome) && after.attributes.outcome.status).toBe(403);
    } finally {
      await assignProfile(request, me, standard);
      await call(request, admin, "DELETE", `/api/profiles/${inviter}`);
    }
  });
});
