// Spec p8/05: kn-mcp's generated operation tools, one per `x-kn-agent` operation with a toolset,
// always as the caller. Kelta Next only; every case skips until the stack has built p8/05
// (support/slices.ts). The cases run in order: one changes the install's settings and restores
// them. C9's cases (kn-files' tools, `delegatedCallers`) have their own describe at the end.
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
  installApply,
  MODULE_ID,
  onAdmin,
  planConsent,
  profileId,
  resultOf,
  rpc,
  scratchCollection,
  setSettings,
  settingsOf,
  toolsOf,
  type Scratch,
  type Tool,
} from "../support/mcp";
import { closeFixture, delegatedClient, installActing, uninstall, type FixtureInstall } from "../support/delegated";
import { ATTACHMENTS, createAttachment, dropParent, list as listAttachments, parentRecord, PNG, stored, type Parent } from "../support/files";
import { carryOut, planIn, planOfDraft, readPlan } from "../support/plans";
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
const TOOLSETS = ["records", "approvals", "flows", "documents", "me"];
/** One generated tool of each of the user address's toolsets. */
const ONE_PER_TOOLSET: Record<string, string> = {
  records: "list_record_versions",
  approvals: "decide_approval_assignment",
  flows: "cancel_flow_run",
  documents: "generate_document",
  me: "get_me",
};
/** One of each of the admin address's (spec p8/41 R15). */
const ONE_PER_ADMIN_TOOLSET = ["get_config_graph", "create_formula_check"];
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
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_ops"), ["title", "secret", "stage"], true, { canRead: true, canCreate: true, canEdit: true, canDelete: true });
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
    const setup = names(await toolsOf(request, onAdmin(admin)));
    for (const name of ONE_PER_ADMIN_TOOLSET) expect(setup, name).toContain(name);
    for (const name of ONE_PER_ADMIN_TOOLSET) expect(listed, name).not.toContain(name);
  });

  test("no refused operation is listed", async ({ request }) => {
    const listed = [...names(await toolsOf(request, admin)), ...names(await toolsOf(request, onAdmin(admin)))];
    for (const name of REFUSED) expect(listed, name).not.toContain(name);
    for (const name of listed) expect(name, name).not.toMatch(/bulk/);
  });

  test("the install's consent shows GENERATE_DOCUMENTS and the decide disclosure", async ({ request }) => {
    // The record of what was consented to names the grant; the plan the admin reads adds the text.
    expect(JSON.stringify(await installApply(request, admin, null))).toContain("GENERATE_DOCUMENTS");
    const consent = JSON.stringify(await planConsent(request, admin, installId));
    expect(consent).toContain("GENERATE_DOCUMENTS");
    expect(consent).toContain("CREATE_REPORTS");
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
        fromVersion: 1,
        toVersion: 2,
      }),
    );
    expect(JSON.stringify(diff)).toContain("second");
  });

  test("revert_record writes the version as the caller via kn-mcp", async ({ request }) => {
    // A record is reverted only where its collection has a DEFINED_VALUES field (specs p2/30 §4,
    // p10/11 R32). Anywhere else the platform answers 404.
    const plain = await record(request, { title: "plain" });
    expectToolError(await callTool(request, admin, "revert_record", { collection: sc().name, id: plain, attributes: { version: 1 } }), 404);
    const added = await call(request, admin, "POST", "/api/fields", {
      data: {
        type: "fields",
        attributes: { name: "details", displayName: "details", fieldType: "DEFINED_VALUES", fieldTypeConfig: { select: { stage: "stage" } } },
        relationships: { collectionId: { data: { type: "collections", id: sc().id } } },
      },
    });
    expect(added.status, show(added)).toBe(201);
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
    // The newest version records the caller, through kn-mcp's principal; the person's own writes,
    // through nobody.
    const me = resourceOf(await call(request, admin, "GET", "/api/me")).id;
    const versions = rowsOf(documentOf(await callTool(request, admin, "list_record_versions", { collection: sc().name, id })));
    const newest = versions.find((version) => version.attributes.versionNumber === versions.length);
    expect(newest?.relationships?.changedBy?.data, JSON.stringify(versions)).toMatchObject({ type: "users", id: me });
    const via = newest?.relationships?.changedVia?.data;
    expect(isRecord(via) && via.type, JSON.stringify(newest)).toBe("users");
    expect(isRecord(via) && via.id).not.toBe(me);
    const first = versions.find((version) => version.attributes.versionNumber === 1);
    expect(first, JSON.stringify(versions)).toBeDefined();
    expect(first?.relationships?.changedVia?.data ?? null).toBeNull();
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
    // A page is an image (kn-protocol `documentPage`), never the document's text.
    const page = dataOf(documentOf(await callTool(request, admin, "get_document_page", { id: generated.id, n: "1" })));
    expect(page.type).toBe("document-pages");
    expect(page.attributes.number).toBe(1);
    expect(String(page.attributes.image).slice(0, 40)).toMatch(/^data:image\/png;base64,iVBORw0KGgo/);
    const check = dataOf(
      documentOf(
        await callTool(request, onAdmin(admin), "create_formula_check", {
          attributes: { expression: "1 +", returnType: "NUMBER" },
          relationships: { collectionId: sc().id },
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
      const setup = names(await toolsOf(request, onAdmin(admin)));
      for (const name of ONE_PER_ADMIN_TOOLSET) expect(setup, name).not.toContain(name);
      expect(setup).toContain("plan_config");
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
        await callTool(request, reader, "diff_record_versions", { collection: sc().name, id, fromVersion: 1, toVersion: 2 }),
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

// Spec p8/09 R1, R7, R12, R16, R17: the `metrics` toolset, generated from tags alone, always as the
// caller through the delegated token. Its own describe: every case skips until the stack has built
// p8/09. One case changes the install's settings and restores them.
const METRIC_TOOLS = ["list_metric_definitions", "get_metric_definition", "get_metric_results", "list_metric_drivers"];
/** kn-mcp's `operation-toolsets` default before p8/09: a stored value an install keeps. */
const BEFORE_METRICS = ["records", "config", "approvals", "flows", "documents", "checks", "me", "files"];

test.describe("P8.09 kn-mcp metrics toolset", forSlice("p8/09"), () => {
  test.describe.configure({ mode: "serial" });

  let installId: string;
  let scratch: Scratch | null = null;
  let hidden: Scratch | null = null;
  const prefix = uniqueName("acc-mcp-metric").replace(/_/g, "-");
  /** Metric row ids, deleted before the collections. */
  const metricIds: string[] = [];
  const grants: string[] = [];
  /** A count on the member's readable collection, one filtered on its hidden field, one on a collection the member cannot read. */
  const keys = { readable: `${prefix}-readable`, overHidden: `${prefix}-over-hidden`, unreadable: `${prefix}-unreadable` };

  async function metric(request: APIRequestContext, name: string, collection: string, extra: Record<string, unknown> = {}): Promise<void> {
    const created = await call(request, admin, "POST", "/api/metrics", {
      data: {
        type: "metrics",
        attributes: { name, displayName: `Acc ${name}`, collection, measure: { kind: "count" }, dimensions: [{ field: "stage" }], ...extra },
      },
    });
    expect(created.status, show(created)).toBe(201);
    metricIds.push(resourceOf(created).id);
  }

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_metrics"), ["title", "secret", "stage"], false, { canRead: true, canCreate: true });
    hidden = await scratchCollection(request, admin, uniqueName("acc_mcp_metrics_private"), ["stage"], false, { canRead: true, canCreate: true });
    for (const [target, attributes] of [
      [scratch, { stage: "a", secret: "s" }], [scratch, { stage: "a", secret: "s" }], [scratch, { stage: "b", secret: "s" }], [hidden, { stage: "a" }],
    ] as const) {
      const made = await call(request, admin, "POST", `/api/${target.name}`, { data: { type: target.name, attributes } });
      expect(made.status, show(made)).toBe(201);
    }
    await metric(request, keys.readable, scratch.name);
    await metric(request, keys.overHidden, scratch.name, { filter: { secret: { eq: "s" } } });
    await metric(request, keys.unreadable, hidden.name);
    if (member !== null) {
      // The member reads the scratch collection, but never its `secret` field, and not the other one.
      const standard = await profileId(request, admin, "Standard User");
      grants.push(`profile-object-permissions ${await grant(request, admin, "profile-object-permissions", {
        profileId: standard, collectionId: scratch.id, canCreate: false, canRead: true, canEdit: false, canDelete: false,
      })}`);
      grants.push(`profile-field-permissions ${await grant(request, admin, "profile-field-permissions", {
        profileId: standard, fieldId: scratch.fieldIds.secret, visibility: "HIDDEN",
      })}`);
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of metricIds) await call(request, admin, "DELETE", `/api/metrics/${id}`);
    for (const [collection, id] of grants.map((entry) => entry.split(" "))) await call(request, admin, "DELETE", `/api/${collection}/${id}`);
    await dropScratch(request, admin, hidden);
    await dropScratch(request, admin, scratch);
  });

  /** `total.value` of a `metric-results` document. */
  function totalValue(document: Record<string, unknown>): unknown {
    const data = isRecord(document.data) ? document.data : {};
    const attributes = isRecord(data.attributes) ? data.attributes : {};
    return isRecord(attributes.total) ? attributes.total.value : undefined;
  }

  /** The caller's own `GET …/results` document, for comparison with the tool's. */
  async function direct(request: APIRequestContext, client: Client, name: string): Promise<Record<string, unknown>> {
    const read = await call(request, client, "GET", `/api/metric-definitions/${name}/results`);
    expect(read.status, show(read)).toBe(200);
    return read.body;
  }

  test("the metrics toolset lists four tools", async ({ request }) => {
    const tools = await toolsOf(request, admin);
    const listed = names(tools);
    for (const name of METRIC_TOOLS) expect(listed, name).toContain(name);
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    for (const name of METRIC_TOOLS) expect(byName.get(name)?.annotations?.readOnlyHint, name).toBe(true);
    // The toolset comes after `me`, in `toolsets.json`'s order.
    expect(listed.indexOf("list_metric_definitions")).toBeGreaterThan(listed.indexOf("get_me"));
    // A Standard User has the same four: the route decides per metric (gate none).
    const reader = need(member, "MEMBER_TOKEN is required");
    const theirs = names(await toolsOf(request, reader));
    for (const name of METRIC_TOOLS) expect(theirs, name).toContain(name);
  });

  test("get_metric_results answers as the caller", async ({ request }) => {
    const answered = documentOf(await callTool(request, admin, "get_metric_results", { name: keys.readable }));
    expect(isRecord(answered.data) ? answered.data.type : undefined).toBe("metric-results");
    expect(totalValue(answered)).toBe("3");
    expect(totalValue(answered)).toEqual(totalValue(await direct(request, admin, keys.readable)));
    const grouped = documentOf(await callTool(request, admin, "get_metric_results", { name: keys.readable, groupBy: "stage" }));
    expect(JSON.stringify(grouped)).toContain('"stage"');
    const definition = documentOf(await callTool(request, admin, "get_metric_definition", { name: keys.readable }));
    expect(isRecord(definition.data) ? definition.data.id : undefined).toBe(keys.readable);
    // The admin reads the metric over the hidden field; the member does not.
    expect(totalValue(documentOf(await callTool(request, admin, "get_metric_results", { name: keys.overHidden })))).toBe("3");
    const reader = need(member, "MEMBER_TOKEN is required");
    expect(totalValue(documentOf(await callTool(request, reader, "get_metric_results", { name: keys.readable }))))
      .toEqual(totalValue(await direct(request, reader, keys.readable)));
    expectToolError(await callTool(request, reader, "get_metric_results", { name: keys.overHidden }), 404, "METRIC_NOT_FOUND");
  });

  test("get_metric_results under a delegated token is the meet", async ({ request }) => {
    // The delegated request passes only where the caller and kn-mcp's delegation grants both do
    // (spec p5/01 C11): kn-mcp reads every user collection, the member only the scratch one.
    const reader = need(member, "MEMBER_TOKEN is required");
    expect(totalValue(documentOf(await callTool(request, admin, "get_metric_results", { name: keys.unreadable })))).toBe("1");
    expectToolError(await callTool(request, reader, "get_metric_results", { name: keys.unreadable }), 404, "METRIC_NOT_FOUND");
    expectToolError(await callTool(request, reader, "list_metric_drivers", { name: keys.unreadable }), 404, "METRIC_NOT_FOUND");
    expect(totalValue(documentOf(await callTool(request, reader, "get_metric_results", { name: keys.readable })))).toBe("3");
  });

  test("a delegated caller sees the meet's metrics", async ({ request }) => {
    const ids = (document: Record<string, unknown>): string[] =>
      (Array.isArray(document.data) ? document.data.filter(isRecord) : []).map((row) => String(row.id));
    const all = ids(documentOf(await callTool(request, admin, "list_metric_definitions", { filter: { q: prefix } })));
    expect(all.sort()).toEqual([keys.overHidden, keys.readable, keys.unreadable].sort());
    const reader = need(member, "MEMBER_TOKEN is required");
    const theirs = ids(documentOf(await callTool(request, reader, "list_metric_definitions", { filter: { q: prefix } })));
    expect(theirs).toEqual([keys.readable]);
    expectToolError(await callTool(request, reader, "get_metric_definition", { name: keys.overHidden }), 404, "METRIC_NOT_FOUND");
  });

  test("list_records on metrics is refused to a member", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    expect(collectionEnum(await toolsOf(request, reader), "list_records")).not.toContain("metrics");
    const refused = await callTool(request, reader, "list_records", { collection: "metrics" });
    expect(refused.isError, JSON.stringify(refused.structuredContent)).toBe(true);
    expect(JSON.stringify(refused)).not.toContain(keys.readable);
    // The admin, a setup reader, reads the rows at the admin address (spec p8/41 R17).
    const rows = documentOf(await callTool(request, onAdmin(admin), "list_records", { collection: "metrics" }));
    expect(JSON.stringify(rows)).toContain(keys.readable);
  });

  test("an install with a stored operation-toolsets value does not gain metrics", async ({ request }) => {
    const before = await settingsOf(request, admin, installId);
    try {
      await setSettings(request, admin, installId, { ...before, "operation-toolsets": BEFORE_METRICS });
      const listed = names(await toolsOf(request, admin));
      for (const name of METRIC_TOOLS) expect(listed, name).not.toContain(name);
      expect(listed).toContain("get_me");
      expect(listed).toContain("aggregate_records");
    } finally {
      await setSettings(request, admin, installId, before);
    }
  });

  test("kn://docs/metrics reads", async ({ request }) => {
    const listed = resultOf(await rpc(request, admin, "resources/list"));
    const uris = (Array.isArray(listed.resources) ? listed.resources.filter(isRecord) : []).map((resource) => String(resource.uri));
    expect(uris).toContain("kn://docs/metrics");
    const read = JSON.stringify(resultOf(await rpc(request, admin, "resources/read", { uri: "kn://docs/metrics" })));
    for (const word of ["list_metric_definitions", "aggregate_records", "displayName", "drivers"]) expect(read, word).toContain(word);
    const configuration = JSON.stringify(resultOf(await rpc(request, onAdmin(admin), "resources/read", { uri: "kn://docs/configuration" })));
    expect(configuration).toContain("metrics");
  });
});

// Spec p11/01 R47: the `reports` toolset, gated by CREATE_REPORTS: the generated `preview_report` and
// the format it takes. A report runs as its reader, so the member's tool counts what the member's
// list shows.
const REPORT_TOOLS = ["preview_report", "describe_report_format"];

test.describe("P11.01 kn-mcp reports toolset", forSlice("p11/01"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;
  let hidden: Scratch | null = null;
  const grants: string[] = [];

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_reports"), ["title", "stage"], false, { canRead: true, canCreate: true });
    hidden = await scratchCollection(request, admin, uniqueName("acc_mcp_reports_private"), ["stage"], false, { canRead: true, canCreate: true });
    for (const [target, stage] of [[scratch, "a"], [scratch, "a"], [scratch, "b"], [hidden, "a"]] as const) {
      const made = await call(request, admin, "POST", `/api/${target.name}`, { data: { type: target.name, attributes: { stage } } });
      expect(made.status, show(made)).toBe(201);
    }
    if (member !== null) {
      grants.push(await grant(request, admin, "profile-object-permissions", {
        profileId: await profileId(request, admin, "Standard User"), collectionId: scratch.id, canCreate: false, canRead: true, canEdit: false, canDelete: false,
      }));
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of grants) await call(request, admin, "DELETE", `/api/profile-object-permissions/${id}`);
    await dropScratch(request, admin, hidden);
    await dropScratch(request, admin, scratch);
  });

  function byStage(target: Scratch | null): Record<string, unknown> {
    return { schemaVersion: 1, datasets: [{
      key: "d", collection: (target as Scratch).name, rows: [{ key: "stage", field: "stage" }], values: [{ key: "n", fn: "count" }], totals: ["rows"],
    }] };
  }

  function attributesOf(document: Record<string, unknown>): Record<string, unknown> {
    const data = isRecord(document.data) ? document.data : {};
    return isRecord(data.attributes) ? data.attributes : {};
  }

  test("P11.01 reports toolset", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    for (const client of [admin, reader]) {
      const tools = new Map((await toolsOf(request, client)).map((tool) => [tool.name, tool]));
      for (const name of REPORT_TOOLS) expect(tools.get(name)?.annotations?.readOnlyHint, `${client.label} ${name}`).toBe(true);
      // A preview answers a check's problems, so the check is no second tool.
      expect(tools.has("check_report"), client.label).toBe(false);
      const [table] = attributesOf(documentOf(await callTool(request, client, "preview_report", { attributes: { definition: byStage(scratch) } }))).datasets as Array<Record<string, unknown>>;
      expect(table.status, JSON.stringify(table)).toBe("ok");
      const counts = (table.cells as Array<Array<Array<{ value: unknown }>>>).map((row) => row[0][0].value);
      expect(counts).toEqual(["2", "1", "3"]);
    }
    // The delegated run is the meet: the member may not read the other collection.
    const closed = JSON.stringify(documentOf(await callTool(request, reader, "preview_report", { attributes: { definition: byStage(hidden) } })));
    expect(closed).toContain('"noAccess"');
    // A broken definition is told with its pointer.
    const broken = { schemaVersion: 1, datasets: [{ key: "d", collection: (scratch as Scratch).name, values: [{ key: "v", fn: "sum", field: "title" }] }] };
    const refused = await callTool(request, admin, "preview_report", { attributes: { definition: broken } });
    expectToolError(refused, 422, "REPORT_INVALID");
    const [error] = (refused.structuredContent as { errors: Array<{ source: { pointer: string }; meta: { problem: string; hint: string } }> }).errors;
    expect(error.source.pointer).toBe("/data/attributes/definition/datasets/0/values/0/field");
    expect(error.meta.problem).toBe("REPORT_FUNCTION_TYPE");
    expect(error.meta.hint).toContain("need a number");
    // The format, for a client that reads no resources: the guide's own text.
    const format = documentOf(await callTool(request, reader, "describe_report_format", {})).format as string;
    for (const word of ["prefer a metric", "schemaVersion", "REPORT_FUNCTION_TYPE"]) expect(format, word).toContain(word);
    const guide = resultOf(await rpc(request, admin, "resources/read", { uri: "kn://docs/reports" }));
    expect((guide.contents as Array<{ text: string }>)[0].text).toBe(format);
  });
});

// Spec p11/02 R43, R44: an assistant saves, changes, runs and looks into its person's own reports, and
// drafts a share. It deletes none, writes no workspace one, and has no tool that gives one away.
test.describe("P11.02 kn-mcp saved reports", forSlice("p11/02"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;
  const made: string[] = [];

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_saved"), ["title", "stage"], false, { canRead: true, canCreate: true });
    for (const stage of ["a", "a", "b"]) {
      const row = await call(request, admin, "POST", `/api/${scratch.name}`, { data: { type: scratch.name, attributes: { stage } } });
      expect(row.status, show(row)).toBe(201);
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of made) await call(request, admin, "DELETE", `/api/reports/${id}`);
    await dropScratch(request, admin, scratch);
  });

  test("P11.02 reports", async ({ request }) => {
    const tools = new Map((await toolsOf(request, admin)).map((tool) => [tool.name, tool]));
    for (const name of ["run_report", "drill_report", "list_report_grantees"]) expect(tools.get(name)?.annotations?.readOnlyHint, name).toBe(true);
    expect(tools.has("draft_share_report")).toBe(true);
    for (const name of tools.keys()) expect(name, "nothing gives a report away").not.toMatch(/transfer|report_registration|publish_report/);

    const title = uniqueName("acc_mcp_saved_report");
    const definition = { schemaVersion: 1, datasets: [{
      key: "d", collection: (scratch as Scratch).name, rows: [{ key: "stage", field: "stage" }], values: [{ key: "n", fn: "count" }], totals: ["rows"],
    }] };
    const saved = documentOf(await callTool(request, admin, "create_record", { collection: "reports", attributes: { displayName: title, definition } }));
    const { id } = saved.data as { id: string };
    made.push(id);
    const changed = await callTool(request, admin, "update_record", { collection: "reports", id, attributes: { description: "Rows by stage" } });
    expect(changed.isError, JSON.stringify(changed.structuredContent)).toBe(false);
    expect(JSON.stringify(documentOf(await callTool(request, admin, "get_record", { collection: "reports", id })))).toContain("Rows by stage");

    const about = { report: id };
    const ran = JSON.stringify(documentOf(await callTool(request, admin, "run_report", { attributes: {}, relationships: about })));
    expect(ran).toContain('"report-results"');
    const drilled = documentOf(await callTool(request, admin, "drill_report", {
      attributes: { dataset: "d", value: "n", row: { kind: "group", keys: [{ value: "a" }] } }, relationships: about,
    }));
    expect((((drilled.data as { attributes: { records: { rows: unknown[] } } }).attributes).records.rows)).toHaveLength(2);

    // It is the person's to delete, and a workspace report is everyone's.
    const gone = await callTool(request, admin, "delete_record", { collection: "reports", id });
    expect(gone.isError, "delete_record takes no report").toBe(true);
    const publish = await call(request, admin, "POST", "/api/report-transfers", { data: {
      type: "report-transfers", attributes: { to: "workspace" }, relationships: { report: { data: { type: "reports", id } } },
    } });
    expect(publish.status, show(publish)).toBe(201);
    expectToolError(await callTool(request, admin, "update_record", { collection: "reports", id, attributes: { displayName: "Ours" } }), 403, "FORBIDDEN");
  });
});

// Spec p11/03 R1, R2, R4, R5, K3: an assistant writes a report from its question to a saved, shown one,
// as its person. It gives none away, and reaches only its person's own.
test.describe("P11.03 kn-mcp makes reports", forSlice("p11/03"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;
  const made: string[] = [];

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_made"), ["title", "stage"], false, { canRead: true, canCreate: true });
    for (const stage of ["a", "a", "b"]) {
      const row = await call(request, admin, "POST", `/api/${scratch.name}`, { data: { type: scratch.name, attributes: { stage } } });
      expect(row.status, show(row)).toBe(201);
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of made) await call(request, admin, "DELETE", `/api/reports/${id}`);
    await dropScratch(request, admin, scratch);
  });

  function byStage(fn = "count", field?: string): Record<string, unknown> {
    return { schemaVersion: 1, datasets: [{
      key: "d", collection: (scratch as Scratch).name, rows: [{ key: "stage", field: "stage" }],
      values: [{ key: "n", fn, ...(field === undefined ? {} : { field }) }], totals: ["rows"],
    }] };
  }

  async function save(request: APIRequestContext, attributes: Record<string, unknown>): Promise<string> {
    const saved = documentOf(await callTool(request, admin, "create_record", { collection: "reports", attributes }));
    const { id } = saved.data as { id: string };
    made.push(id);
    return id;
  }

  test("P11.03 make a report and save it", async ({ request }) => {
    const { name } = scratch as Scratch;
    // R1: the order, in the guide and in what the server says of itself.
    const format = documentOf(await callTool(request, admin, "describe_report_format", {})).format as string;
    const order = ["`describe_report_format`", "with `collection`", "`preview_report`", "`create_record` on `reports`", "`show_report`"];
    let from = 0;
    for (const step of order) {
      const at = format.indexOf(step, from);
      expect(at, step).toBeGreaterThanOrEqual(from);
      from = at + step.length;
    }
    // R2: one collection's card, alone and small.
    const described = documentOf(await callTool(request, admin, "describe_report_format", { collection: name }));
    expect(described.format, "the guide is not sent twice").toBeUndefined();
    const card = JSON.stringify(described);
    expect(Buffer.byteLength(card)).toBeLessThanOrEqual(16_384);
    expect(card).toContain('"stage"');
    // A wrong draft is told what to correct, then runs.
    expectToolError(await callTool(request, admin, "preview_report", { attributes: { definition: byStage("sum", "title") } }), 422, "REPORT_INVALID");
    const ran = JSON.stringify(documentOf(await callTool(request, admin, "preview_report", { attributes: { definition: byStage() } })));
    expect(ran).toContain('"ok"');
    // R4: saved through the record tools, and `show_report` has its address and no figure.
    const title = uniqueName("acc_mcp_made_report");
    const id = await save(request, { displayName: title, definition: byStage() });
    const shown = await callTool(request, admin, "show_report", { report: id });
    expect(shown.isError, JSON.stringify(shown.structuredContent)).toBe(false);
    const text = shown.content.filter(isRecord).map((part) => String(part.text ?? "")).join("\n");
    expect(text).toContain(title);
    expect(text).toContain(`/app/reports/${id}`);
    expect(JSON.stringify(shown)).not.toContain('"cells"');
  });

  test("P11.03 cannot share, publish or delete", async ({ request }) => {
    const id = await save(request, { displayName: uniqueName("acc_mcp_kept"), definition: byStage() });
    const tools = names(await toolsOf(request, admin));
    for (const name of tools) expect(name, "nothing gives a report away").not.toMatch(/transfer|report_registration|publish_report|^share_report|^delete_report/);
    // It drafts a share for its person to approve; nobody has gained the report by it.
    expect(tools).toContain("draft_share_report");
    const gone = await callTool(request, admin, "delete_record", { collection: "reports", id });
    expect(gone.isError, "delete_record takes no report").toBe(true);
    const share = await callTool(request, admin, "create_record", { collection: "report-shares", attributes: { access: "view" }, relationships: { report: id } });
    expect(share.isError, "no share by a record write").toBe(true);
    // The model's prose is its person's workspace's to pay for: no tool offers `summary` (R30).
    const run = (await toolsOf(request, admin)).find((tool) => tool.name === "run_report");
    expect(JSON.stringify(run?.inputSchema)).not.toContain('"summary"');
    const kept = await call(request, admin, "GET", `/api/reports/${id}`);
    expect(kept.status, show(kept)).toBe(200);
  });

  test("P11.03 own reports only", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    const id = await save(request, { displayName: uniqueName("acc_mcp_own"), definition: byStage() });
    // R5: found and read with the record tools, by its owner's assistant alone.
    const found = documentOf(await callTool(request, admin, "list_records", { collection: "reports", filter: { id: { eq: id } } }));
    expect(rowsOf(found).map((row) => row.id)).toEqual([id]);
    // The view tools are offered only to a reader of some collection of the workspace (p8/08 R1): a
    // member with none has no `show_report` to call, which is a refusal too. The others are offered.
    const offered = (await toolsOf(request, reader)).map((tool) => tool.name);
    expect(offered).toEqual(expect.arrayContaining(["get_record", "update_record", "run_report"]));
    for (const [name, args] of [
      ["get_record", { collection: "reports", id }],
      ["update_record", { collection: "reports", id, attributes: { displayName: "Taken" } }],
      ["run_report", { attributes: {}, relationships: { report: id } }],
      ["show_report", { report: id }],
    ] as const) {
      if (!offered.includes(name)) continue;
      const refused = await callTool(request, reader, name, args);
      expect(refused.isError, `${name} on another person's report`).toBe(true);
    }
  });
});

// Spec p11/06 R31: an assistant drafts a schedule as a plan, and nothing exists or is sent by it until
// its person approves it.
test.describe("P11.06 kn-mcp drafts a schedule", forSlice("p11/06"), () => {
  let scratch: Scratch | null = null;
  const made: string[] = [];

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_sent"), ["title"], false, { canRead: true });
  });

  test.afterAll(async ({ request }) => {
    for (const path of made.reverse()) await call(request, admin, "DELETE", path);
    await dropScratch(request, admin, scratch);
  });

  test("P11.06 a drafted schedule sends nothing until approved", async ({ request }) => {
    const definition = { schemaVersion: 1, datasets: [{ key: "d", collection: (scratch as Scratch).name, values: [{ key: "n", fn: "count" }] }] };
    const saved = await call(request, admin, "POST", "/api/reports", { data: { type: "reports", attributes: { displayName: uniqueName("acc_mcp_sent_report"), definition } } });
    expect(saved.status, show(saved)).toBe(201);
    const report = resourceOf(saved).id;
    made.push(`/api/reports/${report}`);
    // No tool sends, changes or stops one.
    for (const name of names(await toolsOf(request, admin))) expect(name).not.toMatch(/^(create|change|delete|stop|run)_report_schedule/);

    const attributes = { cron: "0 8 * * 1", timeZone: "Europe/Berlin", channels: ["email"] };
    const plan = planOfDraft(await callTool(request, admin, "draft_create_report_schedule", {
      attributes, relationships: { report }, note: "Every Monday at eight.",
    }));
    expect(plan.attributes).toMatchObject({ operation: "createReportSchedule", state: "pending" });
    const schedules = async (): Promise<Resource[]> => {
      const listed = await call(request, admin, "GET", "/api/report-schedules?page%5Bsize%5D=100");
      expect(listed.status, show(listed)).toBe(200);
      return resourcesOf(listed).filter((row) => JSON.stringify(row.relationships).includes(report));
    };
    expect(await schedules(), "a draft is no schedule").toEqual([]);

    const body = (await readPlan(request, admin, plan.id)).attributes.body;
    const approved = await carryOut(request, admin, "createReportSchedule", plan.id, body);
    expect(approved.status, show(approved)).toBe(201);
    made.push(`/api/report-schedules/${resourceOf(approved).id}`);
    expect((await planIn(request, admin, plan.id, ["applied"])).attributes.state).toBe("applied");
    expect((await schedules()).map((row) => row.attributes)).toMatchObject([{ ...attributes, data: "own", active: true }]);
  });
});

// Spec p8/05 C9 (with p8/06 R7): kn-files' reads through kn-mcp, on its `delegatedCallers` routes,
// which kn-mcp's consent names in `moduleRoutes`. A delegated token reaches only their `GET`, the
// parent check is two-sided, and no token is forwarded to kn-files.
test.describe("P8.05 C9 kn-files through kn-mcp", forSlice("p8/05"), () => {
  test.describe.configure({ mode: "serial" });

  let parent: Parent | null = null;
  let attachment = "";
  /** A fixture install consenting to kn-files' reads, with no grant of the parent's collection. */
  let narrow: FixtureInstall | null = null;

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    parent = await parentRecord(request, admin);
    attachment = await stored(request, admin, parent, PNG);
  });

  test.afterAll(async ({ request }) => {
    await uninstall(request, admin, narrow);
    await closeFixture();
    if (parent !== null) await dropParent(request, parent);
  });

  test("list_attachments and get_attachment_content read a record's file, its mimeType the answer's Content-Type; a record the caller cannot read is not found", async ({ request }) => {
    const target = parent as Parent;
    const listed = documentOf(
      await callTool(request, admin, "list_attachments", { filter: { collection: target.collection, record: target.record } }),
    );
    expect(rowsOf(listed).map((row) => row.id), JSON.stringify(listed)).toContain(attachment);
    const read = await callTool(request, admin, "get_attachment_content", { id: attachment });
    expect(read.isError, JSON.stringify(read.structuredContent)).toBe(false);
    // kn-files answers every download as `application/octet-stream`; the blob carries that type,
    // never the declared one or a sniffed one.
    expect(read.structuredContent).toEqual({ mediaType: "application/octet-stream", bytes: PNG.length });
    expect(read.content).toEqual([
      {
        type: "resource",
        resource: {
          uri: `kn://operations/getAttachmentContent/${attachment}`,
          mimeType: "application/octet-stream",
          blob: PNG.toString("base64"),
        },
      },
    ]);
    // Two-sided: an install that consents to the routes but reads no row of the parent's
    // collection gets the parent's 404, though its caller reads it.
    narrow = await installActing(request, admin, "p805-c9-narrow", {
      system: ["KN_FILES__USE"],
      moduleRoutes: [{ module: "kn-files", routes: ["attachments", "attachment", "content"] }],
    });
    const agent = await delegatedClient(request, admin, narrow);
    const hidden = await listAttachments(request, agent, target);
    expect(hidden.status, show(hidden)).toBe(404);
    const own = await listAttachments(request, admin, target);
    expect(own.status, show(own)).toBe(200);
  });

  test("a delegated POST /attachments and DELETE /attachments/{id} are 403 at the platform", async ({ request }) => {
    const target = parent as Parent;
    const agent = await delegatedClient(request, admin, narrow as FixtureInstall);
    const created = await createAttachment(request, agent, target, PNG);
    expect(created.status, show(created)).toBe(403);
    const deleted = await call(request, agent, "DELETE", `${ATTACHMENTS}/${attachment}`);
    expect(deleted.status, show(deleted)).toBe(403);
    const still = await listAttachments(request, admin, target);
    expect(resourcesOf(still).map((row) => row.id), show(still)).toContain(attachment);
  });

  test("kn-mcp's consent names KN_FILES__USE and kn-files' routes", async ({ request }) => {
    const text = JSON.stringify(await installApply(request, admin, null));
    expect(text).toContain("KN_FILES__USE");
    expect(text).toContain("moduleRoutes");
    expect(text).toContain("kn-files");
  });
});
