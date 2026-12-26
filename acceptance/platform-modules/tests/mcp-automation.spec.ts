// Spec p5/16: kn-mcp's automation, approval, search and module-action tools, always as the caller.
// Kelta Next only; every case skips until the stack has built p5/16 (support/slices.ts). The cases
// run in order: one changes the install's settings and restores them. Direct actions need a module
// that declares one; Phase 5's distribution has none, so C1–C6 and C17 are integration tests in
// kn-core and kn-mcp (spec §6) and these cases check only the caller's view and the refusals.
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
import {
  callTool,
  collectionEnum,
  documentOf,
  dropScratch,
  ensureLatest,
  expectToolError,
  grant,
  MODULE_ID,
  profileId,
  scratchCollection,
  setSettings,
  settingsOf,
  toolsOf,
  type Scratch,
  type Tool,
} from "../support/mcp";
import { forSlice } from "../support/slices";

const FLOW_TOOLS = [
  "describe_flow",
  "get_flow_run",
  "list_flow_runs",
  "run_flow",
];
const SUCCEED = {
  startAt: "Done",
  states: {
    Done: {
      type: "pass",
      result: { ok: "passed" },
      resultPath: "$.result",
      end: true,
    },
  },
};
const BOOM = {
  startAt: "Boom",
  states: {
    Boom: { type: "fail", error: "Acc.Boom", cause: "it failed on purpose" },
  },
};
const INPUT_SCHEMA = {
  type: "object",
  properties: { message: { type: "string" } },
  additionalProperties: false,
};

interface Flow {
  readonly id: string;
  readonly name: string;
}

/** The `enum` of `property` of `tool`, or [] when absent. */
function enumOf(
  tools: readonly Tool[],
  tool: string,
  property: string,
): string[] {
  const found = tools.find((entry) => entry.name === tool);
  const properties = found?.inputSchema.properties;
  if (!isRecord(properties) || !isRecord(properties[property])) return [];
  const values = (properties[property] as Record<string, unknown>).enum;
  return Array.isArray(values) ? values.map(String) : [];
}

/** The single resource of a tool's JSON:API document. */
function dataOf(document: Record<string, unknown>): Resource {
  expect(isRecord(document.data), JSON.stringify(document)).toBe(true);
  return document.data as Resource;
}

/** A relationship's linkage id, or null. */
function relatedId(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return isRecord(data) && typeof data.id === "string" ? data.id : null;
}

async function meId(
  request: APIRequestContext,
  client: Client,
): Promise<{ id: string; email: string }> {
  const read = await call(request, client, "GET", "/api/me");
  expect(read.status, show(read)).toBe(200);
  const me = resourceOf(read);
  return { id: me.id, email: String(me.attributes.email) };
}

async function createFlow(
  request: APIRequestContext,
  definition: Record<string, unknown>,
  extra: Record<string, unknown> = {},
): Promise<Flow> {
  const name = uniqueName("acc-mcp-flow").replace(/_/g, "-");
  const made = await call(request, admin, "POST", "/api/flows", {
    data: {
      type: "flows",
      attributes: {
        name,
        displayName: "MCP flow",
        description: "Acceptance flow",
        active: true,
        trigger: { type: "manual", config: {} },
        definition,
        ...extra,
      },
    },
  });
  expect(made.status, show(made)).toBe(201);
  return { id: resourceOf(made).id, name };
}

async function deleteFlow(
  request: APIRequestContext,
  flow: Flow | null,
): Promise<void> {
  if (flow !== null)
    await call(request, admin, "DELETE", `/api/flows/${flow.id}`);
}

test.describe("P5.16 kn-mcp automation", forSlice("p5/16"), () => {
  test.describe.configure({ mode: "serial" });

  let installId: string;
  let scratch: Scratch | null = null;
  let flow: Flow | null = null;
  let failing: Flow | null = null;
  let process: string | null = null;
  const requests: string[] = [];
  const grants: string[] = [];

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    scratch = await scratchCollection(
      request,
      admin,
      uniqueName("acc_mcp_auto"),
      ["title", "secret"],
      false, { canRead: true, canCreate: true },
    );
    for (const field of ["title", "secret"]) {
      const patched = await call(
        request,
        admin,
        "PATCH",
        `/api/fields/${scratch.fieldIds[field]}`,
        {
          data: {
            type: "fields",
            id: scratch.fieldIds[field],
            attributes: { searchable: true },
          },
        },
      );
      expect(patched.status, show(patched)).toBe(200);
    }
    if (member !== null) {
      // The member reads the scratch collection (an available approver needs it, spec p3/11 C5),
      // but not its `secret` field.
      const standard = await profileId(request, admin, "Standard User");
      grants.push(
        `profile-object-permissions ${await grant(
          request,
          admin,
          "profile-object-permissions",
          {
            profileId: standard,
            collectionId: scratch.id,
            canCreate: false,
            canRead: true,
            canEdit: false,
            canDelete: false,
          },
        )}`,
      );
      grants.push(
        `profile-field-permissions ${await grant(
          request,
          admin,
          "profile-field-permissions",
          {
            profileId: standard,
            fieldId: scratch.fieldIds.secret,
            visibility: "HIDDEN",
          },
        )}`,
      );
    }
    flow = await createFlow(request, SUCCEED, { inputSchema: INPUT_SCHEMA });
    failing = await createFlow(request, BOOM);
  });

  test.afterAll(async ({ request }) => {
    for (const id of requests) {
      await call(request, admin, "PATCH", `/api/approval-requests/${id}`, {
        data: {
          type: "approval-requests",
          id,
          attributes: { status: "CANCELLED" },
        },
      });
    }
    if (process !== null)
      await call(
        request,
        admin,
        "DELETE",
        `/api/approval-processes/${process}`,
      );
    for (const [collection, id] of grants.map((entry) => entry.split(" "))) {
      await call(request, admin, "DELETE", `/api/${collection}/${id}`);
    }
    await deleteFlow(request, flow);
    await deleteFlow(request, failing);
    await dropScratch(request, admin, scratch);
  });

  function sc(): Scratch {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  }

  function fl(): Flow {
    expect(flow).not.toBeNull();
    return flow as Flow;
  }

  async function record(
    request: APIRequestContext,
    title: string,
    secret = "s",
  ): Promise<string> {
    const created = await call(request, admin, "POST", `/api/${sc().name}`, {
      data: { type: sc().name, attributes: { title, secret } },
    });
    expect(created.status, show(created)).toBe(201);
    return resourceOf(created).id;
  }

  /** An approval process on the scratch collection whose one step's approver is `email`. */
  async function ensureProcess(
    request: APIRequestContext,
    email: string,
    selfApproval: boolean,
  ): Promise<void> {
    if (process !== null) return;
    const made = await call(request, admin, "POST", "/api/approval-processes", {
      data: {
        type: "approval-processes",
        attributes: {
          name: uniqueName("acc-mcp-approval").replace(/_/g, "-"),
          displayName: "MCP approval",
          collection: sc().name,
          allowSelfApproval: selfApproval,
          steps: [{ name: "review", approvers: [{ user: email }] }],
        },
      },
    });
    expect(made.status, show(made)).toBe(201);
    process = resourceOf(made).id;
  }

  // -------------------------------------------------------------------------------------------
  // The catalog (C10, C11)
  // -------------------------------------------------------------------------------------------

  test("an admin's catalog lists the flow tools with an enum of flow names, and describe_flow gives the input schema", async ({
    request,
  }) => {
    const tools = await toolsOf(request, admin);
    const names = tools.map((tool) => tool.name);
    for (const name of [
      ...FLOW_TOOLS,
      "submit_for_approval",
      "list_approvals",
      "search",
    ])
      expect(names, name).toContain(name);
    expect(enumOf(tools, "run_flow", "flow")).toContain(fl().name);
    expect(enumOf(tools, "describe_flow", "flow")).toContain(fl().name);
    expect(collectionEnum(tools, "submit_for_approval")).toContain(sc().name);
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    expect(byName.get("search")?.annotations?.readOnlyHint).toBe(true);
    expect(byName.get("run_flow")?.annotations?.readOnlyHint).toBe(false);
    expect(byName.get("run_flow")?.annotations?.destructiveHint).toBe(false);
    const described = documentOf(
      await callTool(request, admin, "describe_flow", { flow: fl().name }),
    );
    expect(JSON.stringify(described)).toContain('"message"');
    expect(JSON.stringify(described)).not.toContain('"startAt"');
  });

  test("the install's consent shows MANAGE_WORKFLOWS and directActions", async ({
    request,
  }) => {
    const listed = await call(
      request,
      admin,
      "GET",
      `/api/tenant-module-applies?filter%5BmoduleId%5D=${MODULE_ID}&sort=-createdAt&page%5Bsize%5D=1`,
    );
    expect(listed.status, show(listed)).toBe(200);
    const consent = JSON.stringify(resourcesOf(listed)[0]?.attributes ?? {});
    expect(consent).toContain("MANAGE_WORKFLOWS");
    expect(consent).toContain("directActions");
  });

  // -------------------------------------------------------------------------------------------
  // Flow tools (C12, C13)
  // -------------------------------------------------------------------------------------------

  test("run_flow with waitSeconds answers the succeeded run and its output", async ({
    request,
  }) => {
    const run = dataOf(
      documentOf(
        await callTool(request, admin, "run_flow", {
          flow: fl().name,
          input: { message: "hello" },
          waitSeconds: 20,
        }),
      ),
    );
    expect(run.type).toBe("flow-runs");
    expect(run.attributes.status, JSON.stringify(run)).toBe("SUCCEEDED");
    expect(JSON.stringify(run.attributes.output)).toContain("passed");
  });

  test("run_flow without waitSeconds answers the queued run, and get_flow_run reads it with its steps", async ({
    request,
  }) => {
    const run = dataOf(
      documentOf(
        await callTool(request, admin, "run_flow", {
          flow: fl().name,
          input: { message: "later" },
        }),
      ),
    );
    expect(["QUEUED", "RUNNING", "SUCCEEDED"]).toContain(run.attributes.status);
    const final = await until(
      async () =>
        dataOf(
          documentOf(
            await callTool(request, admin, "get_flow_run", { id: run.id }),
          ),
        ),
      (read) => read.attributes.status === "SUCCEEDED",
      30_000,
    );
    expect(final.attributes.status).toBe("SUCCEEDED");
    const withSteps = documentOf(
      await callTool(request, admin, "get_flow_run", {
        id: run.id,
        steps: true,
      }),
    );
    expect(
      isRecord(withSteps.run) && isRecord(withSteps.steps),
      JSON.stringify(withSteps),
    ).toBe(true);
    expect(JSON.stringify(withSteps.steps)).toContain("Done");
  });

  test("a failing flow is a run with status FAILED, not a tool error", async ({
    request,
  }) => {
    const result = await callTool(request, admin, "run_flow", {
      flow: (failing as Flow).name,
      waitSeconds: 20,
    });
    const run = dataOf(documentOf(result));
    expect(run.attributes.status, JSON.stringify(run)).toBe("FAILED");
    expect(JSON.stringify(run.attributes.error)).toContain("Acc.Boom");
  });

  test("input outside the flow's input schema is a tool error at its pointer", async ({
    request,
  }) => {
    const error = expectToolError(
      await callTool(request, admin, "run_flow", {
        flow: fl().name,
        input: { other: 1 },
      }),
      400,
    );
    expect(
      String(
        (error.source as Record<string, unknown> | undefined)?.pointer ?? "",
      ),
    ).toContain("/data/attributes/input");
  });

  test("an inactive flow is not among run_flow's flows, and run_flow takes no test argument", async ({
    request,
  }) => {
    const inactive = await createFlow(request, SUCCEED, { active: false });
    try {
      // The flow enum is the caller's launchable flows, active ones only even for a
      // MANAGE_WORKFLOWS holder (spec p8/19 R14, R21), so the argument is refused before a launch.
      const refused = expectToolError(
        await callTool(request, admin, "run_flow", { flow: inactive.name }),
        400,
        "INVALID_ARGUMENT",
      );
      expect((refused.source as Record<string, unknown> | undefined)?.pointer).toBe("/flow");
      // A delegated test run would run a flow no person activated (spec p5/16 C8): no `test`
      // argument, even on an active flow.
      expectToolError(
        await callTool(request, admin, "run_flow", {
          flow: fl().name,
          test: true,
        }),
        400,
        "INVALID_ARGUMENT",
      );
    } finally {
      await deleteFlow(request, inactive);
    }
  });

  test("list_flow_runs filters by flow and status, newest first", async ({
    request,
  }) => {
    dataOf(
      documentOf(
        await callTool(request, admin, "run_flow", {
          flow: fl().name,
          input: { message: "listed" },
          waitSeconds: 20,
        }),
      ),
    );
    const listed = documentOf(
      await callTool(request, admin, "list_flow_runs", {
        flow: fl().name,
        status: "SUCCEEDED",
      }),
    );
    const rows = Array.isArray(listed.data) ? (listed.data as Resource[]) : [];
    expect(rows.length, JSON.stringify(listed)).toBeGreaterThanOrEqual(2);
    for (const row of rows) expect(row.attributes.status).toBe("SUCCEEDED");
    const queued = rows.map((row) => String(row.attributes.queuedAt));
    expect([...queued].sort().reverse()).toEqual(queued);
  });

  test("a run launched through kn-mcp acts as the caller via kn-mcp", async ({
    request,
  }) => {
    const me = await meId(request, admin);
    const run = dataOf(
      documentOf(
        await callTool(request, admin, "run_flow", {
          flow: fl().name,
          input: { message: "who" },
        }),
      ),
    );
    const read = await call(request, admin, "GET", `/api/flow-runs/${run.id}`);
    expect(read.status, show(read)).toBe(200);
    const stored = resourceOf(read);
    expect(relatedId(stored, "actor")).toBe(me.id);
    const via = relatedId(stored, "actorVia") ?? stored.attributes.actorVia;
    expect(via, JSON.stringify(stored)).toBeTruthy();
    expect(via).not.toBe(me.id);
  });

  // -------------------------------------------------------------------------------------------
  // Approval tools (C14, C15)
  // -------------------------------------------------------------------------------------------

  test("submit_for_approval submits a record and a second submit is APPROVAL_PENDING", async ({
    request,
  }) => {
    const me = await meId(request, admin);
    await ensureProcess(
      request,
      member === null ? me.email : (await meId(request, member)).email,
      member === null,
    );
    const id = await record(request, "mcp-approve");
    const submitted = dataOf(
      documentOf(
        await callTool(request, admin, "submit_for_approval", {
          collection: sc().name,
          id,
          comment: "via mcp",
        }),
      ),
    );
    requests.push(submitted.id);
    expect(submitted.type).toBe("approval-requests");
    expect(submitted.attributes.status).toBe("PENDING");
    expectToolError(
      await callTool(request, admin, "submit_for_approval", {
        collection: sc().name,
        id,
      }),
      409,
      "APPROVAL_PENDING",
    );
  });

  test("list_approvals lists the caller's requests by status and by record", async ({
    request,
  }) => {
    const me = await meId(request, admin);
    await ensureProcess(
      request,
      member === null ? me.email : (await meId(request, member)).email,
      member === null,
    );
    const id = await record(request, "mcp-listed");
    const submitted = dataOf(
      documentOf(
        await callTool(request, admin, "submit_for_approval", {
          collection: sc().name,
          id,
        }),
      ),
    );
    requests.push(submitted.id);
    const pending = documentOf(
      await callTool(request, admin, "list_approvals", { status: "PENDING" }),
    );
    expect(JSON.stringify(pending)).toContain(submitted.id);
    const byRecord = documentOf(
      await callTool(request, admin, "list_approvals", {
        collection: sc().name,
        id,
      }),
    );
    const rows = Array.isArray(byRecord.data)
      ? (byRecord.data as Resource[])
      : [];
    expect(rows.map((row) => row.id)).toEqual([submitted.id]);
    expectToolError(
      await callTool(request, admin, "list_approvals", {
        collection: sc().name,
      }),
      400,
    );
  });

  // -------------------------------------------------------------------------------------------
  // Search (C16)
  // -------------------------------------------------------------------------------------------

  test("search finds a record by its text and get_record reads the hit", async ({
    request,
  }) => {
    const word = `zq${Date.now().toString(36)}word`;
    const id = await record(request, `mcp ${word}`);
    const found = await until(
      async () =>
        documentOf(await callTool(request, admin, "search", { text: word })),
      (document) => JSON.stringify(document).includes(id),
      60_000,
    );
    const hits = Array.isArray(found.data) ? (found.data as Resource[]) : [];
    const hit = hits.find((entry) => entry.id === id);
    expect(hit, JSON.stringify(found)).toBeDefined();
    expect(hit?.type).toBe(sc().name);
    const read = dataOf(
      documentOf(
        await callTool(request, admin, "get_record", {
          collection: sc().name,
          id,
        }),
      ),
    );
    expect(read.attributes.title).toBe(`mcp ${word}`);
  });

  // -------------------------------------------------------------------------------------------
  // Module actions (C3, C4, C9)
  // -------------------------------------------------------------------------------------------

  test("module-actions lists no action the caller cannot call", async ({
    request,
  }) => {
    const listed = await call(request, admin, "GET", "/api/module-actions");
    expect(listed.status, show(listed)).toBe(200);
    const permissions = await call(
      request,
      admin,
      "GET",
      "/api/me/permissions",
    );
    expect(permissions.status, show(permissions)).toBe(200);
    const held = JSON.stringify(permissions.body);
    for (const action of resourcesOf(listed)) {
      expect(action.type).toBe("module-actions");
      expect(held, String(action.attributes.permission)).toContain(
        String(action.attributes.permission),
      );
    }
    const written = await call(request, admin, "POST", "/api/module-actions", {
      data: { type: "module-actions", attributes: {} },
    });
    expect(written.status, show(written)).toBe(405);
  });

  test("a module-action call of an unknown action is 404 and a malformed one is 400", async ({
    request,
  }) => {
    const unknown = await call(
      request,
      admin,
      "POST",
      "/api/module-action-calls",
      {
        data: {
          type: "module-action-calls",
          attributes: {
            action: `acc-none.${uniqueName("missing")}`,
            parameters: {},
          },
        },
      },
    );
    expect(unknown.status, show(unknown)).toBe(404);
    const malformed = await call(
      request,
      admin,
      "POST",
      "/api/module-action-calls",
      {
        data: {
          type: "module-action-calls",
          attributes: { action: "acc-none.x", parameters: "not an object" },
        },
      },
    );
    expect(malformed.status, show(malformed)).toBe(400);
  });

  test("a non-direct action is 404 like an unknown one", async ({
    request,
  }) => {
    const body = (action: string) => ({
      data: {
        type: "module-action-calls",
        attributes: { action, parameters: {} },
      },
    });
    // kn-notify.email is the distribution's flow-only action (no `direct`).
    const flowOnly = await call(
      request,
      admin,
      "POST",
      "/api/module-action-calls",
      body("kn-notify.email"),
    );
    const unknown = await call(
      request,
      admin,
      "POST",
      "/api/module-action-calls",
      body(`kn-notify.${uniqueName("none")}`),
    );
    expect(flowOnly.status, show(flowOnly)).toBe(404);
    expect(unknown.status, show(unknown)).toBe(404);
    const code = (result: typeof unknown) =>
      JSON.stringify(
        (result.body.errors as unknown[] | undefined)?.map((error) =>
          isRecord(error)
            ? [
                error.code,
                (error.source as Record<string, unknown> | undefined)?.pointer,
              ]
            : null,
        ),
      );
    expect(code(flowOnly)).toBe(code(unknown));
  });

  test("max-action-tools 0 lists no action tool", async ({ request }) => {
    const before = await settingsOf(request, admin, installId);
    try {
      await setSettings(request, admin, installId, {
        ...before,
        "max-action-tools": 0,
      });
      const tools = await toolsOf(request, admin);
      expect(
        tools
          .filter((tool) => tool.name.includes("."))
          .map((tool) => tool.name),
      ).toEqual([]);
      expect(tools.map((tool) => tool.name)).toContain("run_flow");
    } finally {
      await setSettings(request, admin, installId, before);
    }
  });

  // -------------------------------------------------------------------------------------------
  // As a Standard User (C10, C15, C16)
  // -------------------------------------------------------------------------------------------

  test.describe("as a Standard User", () => {
    test("the catalog has no flow tools, and list_approvals and search are listed", async ({
      request,
    }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const names = (await toolsOf(request, reader)).map((tool) => tool.name);
      for (const name of FLOW_TOOLS) expect(names, name).not.toContain(name);
      expect(names).toContain("list_approvals");
      expect(names).toContain("search");
    });

    test("list_approvals assignedToMe lists the assignment waiting on the member", async ({
      request,
    }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      await ensureProcess(request, (await meId(request, reader)).email, false);
      const id = await record(request, "mcp-assigned");
      const submitted = dataOf(
        documentOf(
          await callTool(request, admin, "submit_for_approval", {
            collection: sc().name,
            id,
          }),
        ),
      );
      requests.push(submitted.id);
      const assigned = documentOf(
        await callTool(request, reader, "list_approvals", {
          assignedToMe: true,
        }),
      );
      const rows = Array.isArray(assigned.data)
        ? (assigned.data as Resource[])
        : [];
      expect(
        rows.some(
          (row) =>
            row.type === "approval-assignments" &&
            relatedId(row, "request") === submitted.id,
        ),
        JSON.stringify(assigned),
      ).toBe(true);
      for (const row of rows) expect(row.attributes.status).toBe("PENDING");
    });

    test("module-actions lists no action the member cannot call", async ({
      request,
    }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const listed = await call(request, reader, "GET", "/api/module-actions");
      expect(listed.status, show(listed)).toBe(200);
      const permissions = await call(
        request,
        reader,
        "GET",
        "/api/me/permissions",
      );
      expect(permissions.status, show(permissions)).toBe(200);
      const system = resourceOf(permissions).attributes.systemPermissions;
      for (const action of resourcesOf(listed)) {
        const name = String(action.attributes.permission);
        expect(
          isRecord(system) && system[name] === true,
          `${action.id} needs ${name}`,
        ).toBe(true);
      }
    });

    test("search does not match a field hidden from the member", async ({
      request,
    }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const stamp = Date.now().toString(36);
      const titleWord = `zq${stamp}shown`;
      const hiddenWord = `zq${stamp}hidden`;
      const id = await record(request, `mcp ${titleWord}`, hiddenWord);
      // Positive control: the member finds the record by its visible title once it is indexed.
      const found = await until(
        async () =>
          documentOf(
            await callTool(request, reader, "search", { text: titleWord }),
          ),
        (document) => JSON.stringify(document).includes(id),
        60_000,
      );
      expect(JSON.stringify(found)).toContain(id);
      const admins = documentOf(
        await callTool(request, admin, "search", { text: hiddenWord }),
      );
      expect(JSON.stringify(admins)).toContain(id);
      const theirs = documentOf(
        await callTool(request, reader, "search", { text: hiddenWord }),
      );
      expect(JSON.stringify(theirs)).not.toContain(id);
    });
  });
});
