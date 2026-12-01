// Spec p8/05: kn-mcp's generated operation tools, one per `x-kn-agent` operation with a toolset,
// always as the caller. Kelta Next only; every case skips until the stack has built p8/05
// (support/slices.ts). The cases run in order: one changes the install's settings and restores
// them. C9 (kn-files' tools) is deferred (spec §10 N1), so no case here reads an attachment.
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

/** The hand-written tools a full admin catalog starts with (spec p5/14–16). */
const HAND_WRITTEN = [
  "list_collections",
  "describe_collection",
  "list_records",
  "get_record",
  "create_record",
  "update_record",
  "delete_record",
  "list_approvals",
  "search",
];
/** The toolsets in `toolsets.json`'s order (spec p8/05 C7). */
const TOOLSETS = ["records", "config", "approvals", "flows", "documents", "checks", "me"];
/** One generated tool of each toolset. */
const ONE_PER_TOOLSET: Record<string, string> = {
  records: "list_record_versions",
  config: "get_config_graph",
  approvals: "decide_approval_assignment",
  flows: "cancel_flow_run",
  documents: "generate_document",
  checks: "create_formula_check",
  me: "get_me",
};
/** Operations the platform refuses to a delegated caller: never generated (C11, §5 Q4). */
const REFUSED = ["render_ui_view", "create_ui_view_validation", "update_document", "delete_document"];
const HOUR = 3600;

interface Flow {
  readonly id: string;
  readonly name: string;
}

function names(tools: readonly Tool[]): string[] {
  return tools.map((tool) => tool.name);
}

/** The single resource of a tool's JSON:API document. */
function dataOf(document: Record<string, unknown>): Resource {
  expect(isRecord(document.data), JSON.stringify(document)).toBe(true);
  return document.data as Resource;
}

function rowsOf(document: Record<string, unknown>): Resource[] {
  return Array.isArray(document.data) ? (document.data as Resource[]) : [];
}

async function meOf(request: APIRequestContext, client: Client): Promise<{ id: string; email: string }> {
  const read = await call(request, client, "GET", "/api/me");
  expect(read.status, show(read)).toBe(200);
  const me = resourceOf(read);
  return { id: me.id, email: String(me.attributes.email) };
}

async function createFlow(request: APIRequestContext, attributes: Record<string, unknown>): Promise<Flow> {
  const name = uniqueName("acc-mcp-op-flow").replace(/_/g, "-");
  const made = await call(request, admin, "POST", "/api/flows", {
    data: {
      type: "flows",
      attributes: {
        name,
        displayName: "MCP operation flow",
        description: "Acceptance flow",
        active: true,
        trigger: { type: "manual", config: {} },
        ...attributes,
      },
    },
  });
  expect(made.status, show(made)).toBe(201);
  return { id: resourceOf(made).id, name };
}

/** A flow that waits an hour for the signal `go`, then succeeds. */
const SIGNAL_FLOW = {
  signals: { go: {} },
  definition: {
    startAt: "Wait",
    states: {
      Wait: { type: "wait", signal: { name: "go" }, timeoutSeconds: HOUR, resultPath: "$.answer", next: "Done" },
      Done: { type: "succeed" },
    },
  },
};

async function launch(request: APIRequestContext, flow: Flow): Promise<string> {
  const run = await call(request, admin, "POST", "/api/flow-runs", {
    data: {
      type: "flow-runs",
      attributes: { input: {} },
      relationships: { flow: { data: { type: "flows", id: flow.id } } },
    },
  });
  expect(run.status, show(run)).toBe(201);
  return resourceOf(run).id;
}

async function runStatus(request: APIRequestContext, runId: string, status: string): Promise<Resource> {
  return until(
    async () => {
      const read = await call(request, admin, "GET", `/api/flow-runs/${runId}`);
      expect(read.status, show(read)).toBe(200);
      return resourceOf(read);
    },
    (run) => run.attributes.status === status,
    60_000,
  );
}

test.describe("P8.05 kn-mcp operation tools", forSlice("p8/05"), () => {
  test.describe.configure({ mode: "serial" });

  let installId: string;
  let scratch: Scratch | null = null;
  let process: string | null = null;
  let template: string | null = null;
  const flows: Flow[] = [];
  const runs: string[] = [];
  const requests: string[] = [];
  const grants: string[] = [];
  const owned: string[] = [];

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_ops"), ["title", "secret", "stage"], true);
    if (member !== null) {
      // The member reads and edits the scratch collection, but never its `secret` field.
      const standard = await profileId(request, admin, "Standard User");
      grants.push(
        `profile-object-permissions ${await grant(request, admin, "profile-object-permissions", {
          profileId: standard,
          collectionId: scratch.id,
          canCreate: false,
          canRead: true,
          canEdit: true,
          canDelete: false,
        })}`,
      );
      grants.push(
        `profile-field-permissions ${await grant(request, admin, "profile-field-permissions", {
          profileId: standard,
          fieldId: scratch.fieldIds.secret,
          visibility: "HIDDEN",
        })}`,
      );
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of runs) {
      await call(request, admin, "PATCH", `/api/flow-runs/${id}`, {
        data: { type: "flow-runs", id, attributes: { status: "CANCELLED" } },
      });
    }
    for (const id of requests) {
      await call(request, admin, "PATCH", `/api/approval-requests/${id}`, {
        data: { type: "approval-requests", id, attributes: { status: "CANCELLED" } },
      });
    }
    if (process !== null) await call(request, admin, "DELETE", `/api/approval-processes/${process}`);
    if (template !== null) await call(request, admin, "DELETE", `/api/document-templates/${template}`);
    for (const flow of flows) await call(request, admin, "DELETE", `/api/flows/${flow.id}`);
    for (const path of owned) if (member !== null) await call(request, member, "DELETE", path);
    for (const [collection, id] of grants.map((entry) => entry.split(" "))) {
      await call(request, admin, "DELETE", `/api/${collection}/${id}`);
    }
    await dropScratch(request, admin, scratch);
  });

  function sc(): Scratch {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  }

  async function record(request: APIRequestContext, attributes: Record<string, unknown>): Promise<string> {
    const created = await call(request, admin, "POST", `/api/${sc().name}`, {
      data: { type: sc().name, attributes },
    });
    expect(created.status, show(created)).toBe(201);
    return resourceOf(created).id;
  }

  async function patch(request: APIRequestContext, id: string, attributes: Record<string, unknown>): Promise<void> {
    const patched = await call(request, admin, "PATCH", `/api/${sc().name}/${id}`, {
      data: { type: sc().name, id, attributes },
    });
    expect(patched.status, show(patched)).toBe(200);
  }

  // -------------------------------------------------------------------------------------------
  // The catalog (C4, C7, C11)
  // -------------------------------------------------------------------------------------------

  test("an admin's catalog lists the operation tools after the hand-written and action tools, by toolset", async ({
    request,
  }) => {
    const tools = await toolsOf(request, admin);
    const listed = names(tools);
    for (const name of [...HAND_WRITTEN, ...Object.values(ONE_PER_TOOLSET)]) expect(listed, name).toContain(name);
    // Every generated tool follows every hand-written and action tool.
    const lastHandOrAction = Math.max(
      ...HAND_WRITTEN.map((name) => listed.indexOf(name)),
      ...listed.map((name, index) => (name.includes(".") ? index : -1)),
    );
    for (const name of Object.values(ONE_PER_TOOLSET)) expect(listed.indexOf(name), name).toBeGreaterThan(lastHandOrAction);
    // The toolsets come in their list's order.
    const positions = TOOLSETS.map((set) => listed.indexOf(ONE_PER_TOOLSET[set]));
    expect([...positions].sort((a, b) => a - b)).toEqual(positions);
    // The records tools name the caller's collections in their `collection` enum.
    expect(collectionEnum(tools, "list_record_versions")).toContain(sc().name);
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    expect(byName.get("list_record_versions")?.annotations?.readOnlyHint).toBe(true);
    expect(byName.get("revert_record")?.annotations?.readOnlyHint).toBe(false);
    expect(byName.get("revert_record")?.annotations?.destructiveHint).toBe(true);
    expect(JSON.stringify(byName.get("revert_record")?.inputSchema)).not.toContain("$ref");
  });

  test("no refused operation is listed", async ({ request }) => {
    const listed = names(await toolsOf(request, admin));
    for (const name of REFUSED) expect(listed, name).not.toContain(name);
    for (const name of listed) expect(name, name).not.toMatch(/bulk/);
  });

  test("the install's consent shows GENERATE_DOCUMENTS and the decide disclosure", async ({ request }) => {
    const listed = await call(
      request,
      admin,
      "GET",
      `/api/tenant-module-applies?filter%5BmoduleId%5D=${MODULE_ID}&sort=-createdAt&page%5Bsize%5D=1`,
    );
    expect(listed.status, show(listed)).toBe(200);
    const consent = JSON.stringify(resourcesOf(listed)[0]?.attributes ?? {});
    expect(consent).toContain("GENERATE_DOCUMENTS");
    expect(consent).toContain("recall and decide approvals assigned to each caller");
  });

  // -------------------------------------------------------------------------------------------
  // Records (R1–R3)
  // -------------------------------------------------------------------------------------------

  test("list_record_versions and diff_record_versions read a record's history in the caller's view", async ({
    request,
  }) => {
    const id = await record(request, { title: "first", secret: "s1" });
    await patch(request, id, { title: "second" });
    const versions = await until(
      async () => documentOf(await callTool(request, admin, "list_record_versions", { collection: sc().name, id })),
      (document) => rowsOf(document).length >= 2,
      30_000,
    );
    expect(rowsOf(versions).length).toBeGreaterThanOrEqual(2);
    const diff = documentOf(
      await callTool(request, admin, "diff_record_versions", {
        collection: sc().name,
        id,
        fromVersion: "1",
        toVersion: "2",
      }),
    );
    expect(JSON.stringify(diff)).toContain("second");
  });

  test("revert_record writes the version as the caller via kn-mcp", async ({ request }) => {
    const id = await record(request, { title: "original" });
    await patch(request, id, { title: "changed" });
    await until(
      async () => documentOf(await callTool(request, admin, "list_record_versions", { collection: sc().name, id })),
      (document) => rowsOf(document).length >= 2,
      30_000,
    );
    const reverted = documentOf(
      await callTool(request, admin, "revert_record", { collection: sc().name, id, attributes: { version: 1 } }),
    );
    expect(dataOf(reverted).type).toBe("metadata-reverts");
    const read = await call(request, admin, "GET", `/api/${sc().name}/${id}`);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.title).toBe("original");
    const versions = documentOf(await callTool(request, admin, "list_record_versions", { collection: sc().name, id }));
    // The newest version records the caller, through kn-mcp.
    expect(JSON.stringify(versions)).toContain(MODULE_ID);
  });

  test("aggregate_records counts per group", async ({ request }) => {
    const stage = uniqueName("stage");
    await record(request, { title: "a", stage });
    await record(request, { title: "b", stage });
    const counted = documentOf(
      await callTool(request, admin, "aggregate_records", {
        collection: sc().name,
        filter: { stage },
        groupBy: "stage",
      }),
    );
    // One record-aggregates resource: `total` matching rows, one group per distinct value.
    const answer = dataOf(counted);
    expect(answer.attributes.total, JSON.stringify(counted)).toBe(2);
    const groups = Array.isArray(answer.attributes.groups) ? (answer.attributes.groups as Record<string, unknown>[]) : [];
    expect(groups.length, JSON.stringify(counted)).toBe(1);
    expect(groups[0].count).toBe(2);
  });

  // -------------------------------------------------------------------------------------------
  // Approvals (R4, C10)
  // -------------------------------------------------------------------------------------------

  async function ensureProcess(request: APIRequestContext, email: string): Promise<void> {
    if (process !== null) return;
    const made = await call(request, admin, "POST", "/api/approval-processes", {
      data: {
        type: "approval-processes",
        attributes: {
          name: uniqueName("acc-mcp-op-approval").replace(/_/g, "-"),
          displayName: "MCP operation approval",
          collection: sc().name,
          allowSelfApproval: false,
          steps: [{ name: "review", approvers: [{ user: email }] }],
        },
      },
    });
    expect(made.status, show(made)).toBe(201);
    process = resourceOf(made).id;
  }

  /** Submits a fresh record for approval as the admin; returns its assignment waiting on `email`. */
  async function assignment(request: APIRequestContext, approver: Client): Promise<{ request: string; assignment: string }> {
    await ensureProcess(request, (await meOf(request, approver)).email);
    const id = await record(request, { title: "to approve" });
    const submitted = dataOf(
      documentOf(await callTool(request, admin, "submit_for_approval", { collection: sc().name, id })),
    );
    requests.push(submitted.id);
    const listed = await until(
      async () => documentOf(await callTool(request, approver, "list_approvals", { assignedToMe: true })),
      (document) =>
        rowsOf(document).some(
          (row) => row.type === "approval-assignments" && JSON.stringify(row.relationships ?? {}).includes(submitted.id),
        ),
      30_000,
    );
    const row = rowsOf(listed).find(
      (entry) => entry.type === "approval-assignments" && JSON.stringify(entry.relationships ?? {}).includes(submitted.id),
    ) as Resource;
    return { request: submitted.id, assignment: row.id };
  }

  test("decide_approval_assignment on another approver's assignment is a 403 tool error", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    const { assignment: id } = await assignment(request, reader);
    expectToolError(
      await callTool(request, admin, "decide_approval_assignment", { id, attributes: { status: "APPROVED" } }),
      403,
    );
  });

  // -------------------------------------------------------------------------------------------
  // Flows (R5)
  // -------------------------------------------------------------------------------------------

  test("cancel_flow_run cancels a waiting run and create_flow_signal resumes another", async ({ request }) => {
    const flow = await createFlow(request, SIGNAL_FLOW);
    flows.push(flow);
    const first = await launch(request, flow);
    const second = await launch(request, flow);
    runs.push(first, second);
    await runStatus(request, first, "WAITING");
    await runStatus(request, second, "WAITING");
    const cancelled = dataOf(
      documentOf(await callTool(request, admin, "cancel_flow_run", { id: first, attributes: { status: "CANCELLED" } })),
    );
    expect(cancelled.attributes.status).toBe("CANCELLED");
    const sent = dataOf(
      documentOf(
        await callTool(request, admin, "create_flow_signal", {
          attributes: { name: "go", payload: { via: "mcp" } },
          relationships: { run: second },
        }),
      ),
    );
    expect(sent.type).toBe("flow-signals");
    const done = await runStatus(request, second, "SUCCEEDED");
    expect(JSON.stringify(done.attributes)).toContain("mcp");
  });

  // -------------------------------------------------------------------------------------------
  // Documents and checks (R6)
  // -------------------------------------------------------------------------------------------

  test("generate_document then get_document_page reads the page; create_formula_check reports an invalid formula", async ({
    request,
  }) => {
    const key = uniqueName("acc-mcp-doc").replace(/_/g, "-");
    const made = await call(request, admin, "POST", "/api/document-templates", {
      data: {
        type: "document-templates",
        attributes: {
          key,
          label: "MCP document",
          collection: sc().name,
          active: true,
          body: [{ type: "paragraph", content: [{ type: "text", text: "Hello " }, { type: "field", path: "title" }] }],
        },
      },
    });
    expect(made.status, show(made)).toBe(201);
    template = resourceOf(made).id;
    const id = await record(request, { title: "documented" });
    const generated = dataOf(
      documentOf(
        await callTool(request, admin, "generate_document", {
          attributes: { template: key, collection: sc().name, record: id },
        }),
      ),
    );
    expect(generated.type).toBe("documents");
    const page = documentOf(await callTool(request, admin, "get_document_page", { id: generated.id, n: 1 }));
    expect(JSON.stringify(page)).toContain("documented");
    const check = dataOf(
      documentOf(
        await callTool(request, admin, "create_formula_check", {
          attributes: { expression: "1 +", returnType: "NUMBER" },
        }),
      ),
    );
    expect(check.attributes.valid).toBe(false);
  });

  // -------------------------------------------------------------------------------------------
  // Settings (C7)
  // -------------------------------------------------------------------------------------------

  test("operation-toolsets [] lists only the hand-written and action tools", async ({ request }) => {
    const before = await settingsOf(request, admin, installId);
    try {
      await setSettings(request, admin, installId, { ...before, "operation-toolsets": [] });
      const listed = names(await toolsOf(request, admin));
      for (const name of Object.values(ONE_PER_TOOLSET)) expect(listed, name).not.toContain(name);
      for (const name of HAND_WRITTEN) expect(listed, name).toContain(name);
    } finally {
      await setSettings(request, admin, installId, before);
    }
  });

  // -------------------------------------------------------------------------------------------
  // As a Standard User (C4, C11, R1, R4, R7, R9)
  // -------------------------------------------------------------------------------------------

  test.describe("as a Standard User", () => {
    test("the catalog has the me, approvals, records and documents tools and no config, flows or checks tool", async ({
      request,
    }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const listed = names(await toolsOf(request, reader));
      for (const name of ["get_me", "create_own_list_view", "decide_approval_assignment", "list_record_versions", "list_documents"])
        expect(listed, name).toContain(name);
      for (const name of ["get_config_graph", "cancel_flow_run", "create_flow_signal", "create_formula_check", "preview_document"])
        expect(listed, name).not.toContain(name);
    });

    test("a hidden field is absent from a version and its diff", async ({ request }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const id = await record(request, { title: "v1", secret: "zq-hidden-one" });
      await patch(request, id, { title: "v2", secret: "zq-hidden-two" });
      const versions = await until(
        async () => documentOf(await callTool(request, reader, "list_record_versions", { collection: sc().name, id })),
        (document) => rowsOf(document).length >= 2,
        30_000,
      );
      expect(JSON.stringify(versions)).toContain("v2");
      expect(JSON.stringify(versions)).not.toContain("zq-hidden");
      const diff = documentOf(
        await callTool(request, reader, "diff_record_versions", { collection: sc().name, id, fromVersion: "1", toVersion: "2" }),
      );
      expect(JSON.stringify(diff)).not.toContain("zq-hidden");
    });

    test("decide_approval_assignment approves the member's own assignment, recorded via kn-mcp", async ({ request }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const { request: requestId, assignment: id } = await assignment(request, reader);
      const decided = dataOf(
        documentOf(
          await callTool(request, reader, "decide_approval_assignment", {
            id,
            attributes: { status: "APPROVED", comment: "approved through kn-mcp" },
          }),
        ),
      );
      expect(decided.attributes.status).toBe("APPROVED");
      const read = await call(request, admin, "GET", `/api/approval-requests/${requestId}`);
      expect(read.status, show(read)).toBe(200);
      const assignmentRead = await call(request, admin, "GET", `/api/approval-assignments/${id}`);
      expect(assignmentRead.status, show(assignmentRead)).toBe(200);
      expect(JSON.stringify(resourceOf(assignmentRead))).toContain(MODULE_ID);
    });

    test("create_own_list_view, update_own_menu and create_own_setting_value change only the member's rows", async ({
      request,
    }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const view = dataOf(
        documentOf(
          await callTool(request, reader, "create_own_list_view", {
            attributes: { name: uniqueName("acc-mcp-view").replace(/_/g, "-"), displayName: "Mine", columns: ["title"] },
            relationships: { collectionId: sc().id },
          }),
        ),
      );
      owned.push(`/api/me/list-views/${view.id}`);
      const theirs = documentOf(await callTool(request, reader, "list_own_list_views", {}));
      expect(rowsOf(theirs).map((row) => row.id)).toContain(view.id);
      const admins = documentOf(await callTool(request, admin, "list_own_list_views", {}));
      expect(rowsOf(admins).map((row) => row.id)).not.toContain(view.id);
      const menus = documentOf(await callTool(request, reader, "list_own_menus", {}));
      for (const menu of rowsOf(menus).slice(0, 1)) {
        const updated = documentOf(
          await callTool(request, reader, "update_own_menu", { id: menu.id, attributes: menu.attributes }),
        );
        expect(dataOf(updated).id).toBe(menu.id);
      }
      // `ui.density` is a client, user-editable setting (as kn-dev's JSON:API conformance suite uses).
      const before = documentOf(await callTool(request, reader, "list_own_setting_values", {}));
      for (const row of rowsOf(before).filter((entry) => entry.attributes.key === "ui.density"))
        await call(request, reader, "DELETE", `/api/me/setting-values/${row.id}`);
      const value = dataOf(
        documentOf(
          await callTool(request, reader, "create_own_setting_value", {
            attributes: { key: "ui.density", value: "compact" },
          }),
        ),
      );
      owned.push(`/api/me/setting-values/${value.id}`);
      const own = documentOf(await callTool(request, admin, "list_own_setting_values", {}));
      expect(rowsOf(own).map((row) => row.id)).not.toContain(value.id);
    });
  });
});
