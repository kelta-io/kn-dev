// Spec p8/08: kn-mcp's view app (MCP Apps). `show_view` checks a `view.v1` definition and answers
// it for the client to draw; `view_request` is the View's one way to read, a relay admitted only as
// wide as the caller's tools (R14). These are the black-box API cases; the browser cases that host
// the View are `mcp-view-ui.spec.ts`. Kelta Next only; every case skips until the stack has built
// p8/08 (support/slices.ts). The cases run in order: some change the install's settings and
// restore them.
import { expect, test, type APIRequestContext } from "@playwright/test";

import { admin, call, isRecord, member, resourceOf, show, uniqueName, type Client } from "../support/api";
import {
  callTool,
  collectionEnum,
  dropScratch,
  ensureLatest,
  expectToolError,
  rpc,
  rpcErrorOf,
  resultOf,
  scratchCollection,
  setSettings,
  settingsOf,
  toolsOf,
  type Scratch,
  type Tool,
  type ToolResult,
} from "../support/mcp";
import { forSlice } from "../support/slices";

const SHOW_VIEW = "show_view";
const VIEW_REQUEST = "view_request";
const VIEW_URI = "ui://kn-mcp/view";
const VIEW_MIME = "text/html;profile=mcp-app";

function tool(tools: readonly Tool[], name: string): Tool & { _meta?: Record<string, unknown> } {
  const found = tools.find((entry) => entry.name === name);
  expect(found, `${name} in tools/list`).toBeDefined();
  return found as Tool & { _meta?: Record<string, unknown> };
}

/** The JSON pointers of every `$ref` member in `schema`. */
function refsIn(schema: unknown, at = ""): string[] {
  if (Array.isArray(schema)) return schema.flatMap((entry, index) => refsIn(entry, `${at}/${index}`));
  if (!isRecord(schema)) return [];
  return Object.entries(schema).flatMap(([key, value]) => [...(key === "$ref" ? [at] : []), ...refsIn(value, `${at}/${key}`)]);
}

/** The tenant's system collections' names (`systemCollection`), read as the admin: one page. */
async function systemNames(request: APIRequestContext): Promise<Set<string>> {
  const listed = await call(request, admin, "GET", "/api/collections?filter[systemCollection][eq]=true&page[size]=200");
  expect(listed.status, show(listed)).toBe(200);
  const body = listed.body;
  expect(isRecord(body.links) ? body.links.next ?? null : null, "the system collections fit one page").toBeNull();
  const data = Array.isArray(body.data) ? body.data.filter(isRecord) : [];
  return new Set(data.map((entry) => (isRecord(entry.attributes) ? String(entry.attributes.name) : "")));
}

/** A `view.v1` definition with `nodes`, `sources` and `actions`. */
function view(nodes: unknown[], sources: Record<string, unknown> = {}, actions: Record<string, unknown> = {}): Record<string, unknown> {
  return { schemaVersion: 1, state: {}, sources, actions, nodes };
}

function table(source: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    kind: "component",
    id: "table",
    type: "kn.data-table",
    componentVersion: "1.2.0",
    props: { source, columns: [{ label: "Title", path: ["attributes", "title"] }], ...extra },
    slots: {},
    events: {},
  };
}

function query(collection: string, select: string[] = ["title"]): Record<string, unknown> {
  return { kind: "query", collection, select, pageSize: 20 };
}

/** The `VIEW_INVALID` error of `code` at `pointer` (under `/definition`). */
function expectInvalid(result: ToolResult, code: string, pointer?: string): void {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(true);
  expect(result.structuredContent.status).toBe(422);
  expect(result.structuredContent.code).toBe("VIEW_INVALID");
  const errors = Array.isArray(result.structuredContent.errors) ? result.structuredContent.errors.filter(isRecord) : [];
  const match = errors.find(
    (error) =>
      error.code === code &&
      isRecord(error.source) &&
      typeof error.source.pointer === "string" &&
      error.source.pointer.startsWith("/definition") &&
      (pointer === undefined || error.source.pointer === pointer),
  );
  expect(match, `${code} ${pointer ?? ""} in ${JSON.stringify(errors)}`).toBeDefined();
}

/** `view_request` of `GET path` with `query`. */
function relay(request: APIRequestContext, client: Client, path: string, query?: [string, string][]): Promise<ToolResult> {
  return callTool(request, client, VIEW_REQUEST, { method: "GET", path, ...(query === undefined ? {} : { query }) });
}

/** Asserts a relayed answer of `status`; returns its `{status, headers, body}`. */
function answerOf(result: ToolResult, status: number): { status: number; headers: Record<string, unknown>; body: unknown } {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
  const answer = result.structuredContent;
  expect(answer.status, JSON.stringify(answer)).toBe(status);
  expect(isRecord(answer.headers), JSON.stringify(answer)).toBe(true);
  return answer as { status: number; headers: Record<string, unknown>; body: unknown };
}

/** Asserts a relay refusal with `reason` (R14): `403 VIEW_REQUEST_REFUSED`. */
function expectRefused(result: ToolResult, reason: string): void {
  const error = expectToolError(result, 403, "VIEW_REQUEST_REFUSED");
  expect(isRecord(error.meta) ? error.meta.reason : undefined, JSON.stringify(error)).toBe(reason);
}

test.describe("P8.08 kn-mcp view app", forSlice("p8/08"), () => {
  test.describe.configure({ mode: "serial" });

  let installId: string;
  let scratch: Scratch | null = null;
  let saved: Record<string, unknown> = {};
  let recordId = "";

  const sc = (): Scratch => {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  };

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    saved = await settingsOf(request, admin, installId);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_view"), ["title", "body"], false, { canRead: true, canCreate: true });
    const made = await call(request, admin, "POST", `/api/${scratch.name}`, {
      data: { type: scratch.name, attributes: { title: "first", body: "short" } },
    });
    expect(made.status, show(made)).toBe(201);
    recordId = resourceOf(made).id;
  });

  test.afterAll(async ({ request }) => {
    await setSettings(request, admin, installId, saved);
    await dropScratch(request, admin, scratch);
  });

  // R1, R13: the listing.

  test("tools/list lists show_view with _meta.ui.resourceUri for a reader", async ({ request }) => {
    const tools = await toolsOf(request, admin);
    const shown = tool(tools, SHOW_VIEW);
    expect(shown._meta).toEqual({ ui: { resourceUri: VIEW_URI } });
    expect(shown.annotations).toMatchObject({ readOnlyHint: true, openWorldHint: false });
    expect(shown.description ?? "").toContain("kn://docs/view-app");
    expect(isRecord(shown.inputSchema.properties) && isRecord(shown.inputSchema.properties.definition)).toBe(true);
    // Dereferenced (R2): no `$ref` member anywhere. view.v1's prose may still name `$ref`.
    expect(refsIn(shown.inputSchema)).toEqual([]);
  });

  test("a caller with only system collections readable gets neither tool", async ({ request }) => {
    // Both tools follow the caller's non-system read enum (list_records' less the system
    // collections an agent may read, spec p8/06 R6), nothing else: checked for each caller the run
    // has, whichever side of the rule it is on.
    const system = await systemNames(request);
    for (const client of [admin, member].filter((entry): entry is Client => entry !== null)) {
      const tools = await toolsOf(request, client);
      const names = tools.map((entry) => entry.name);
      const reads = collectionEnum(tools, "list_records").some((name) => !system.has(name));
      expect(names.includes(SHOW_VIEW), client.label).toBe(reads);
      expect(names.includes(VIEW_REQUEST), client.label).toBe(reads);
    }
  });

  test("view_request has visibility app only and readOnlyHint", async ({ request }) => {
    const relayTool = tool(await toolsOf(request, admin), VIEW_REQUEST);
    expect(relayTool._meta).toEqual({ ui: { resourceUri: VIEW_URI, visibility: ["app"] } });
    expect(relayTool.annotations).toMatchObject({ readOnlyHint: true, openWorldHint: false });
    expect(relayTool.description ?? "").toMatch(/^Used by the Kelta view app only\./);
  });

  // R2, R3: the check.

  test("an unknown member is INVALID_ARGUMENT", async ({ request }) => {
    const result = await callTool(request, admin, SHOW_VIEW, { definition: view([]), extra: true });
    expectToolError(result, 400, "INVALID_ARGUMENT");
  });

  test("data-table rowActions are VIEW_ACTION_INVALID", async ({ request }) => {
    const definition = view([table("rows", { rowActions: [] })], { rows: query(sc().name) });
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_ACTION_INVALID", "/definition/nodes/0/props/rowActions");
  });

  test("an unknown block is VIEW_INVALID with a pointer", async ({ request }) => {
    const definition = view([{ kind: "component", id: "x", type: "kn.no-such-block", componentVersion: "1.0.0", props: {}, slots: {}, events: {} }]);
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_COMPONENT_UNKNOWN", "/definition/nodes/0/type");
  });

  test("an excluded block is VIEW_COMPONENT_UNKNOWN", async ({ request }) => {
    const definition = view([{ kind: "component", id: "form", type: "kn.record-form", componentVersion: "1.0.0", props: {}, slots: {}, events: {} }]);
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_COMPONENT_UNKNOWN", "/definition/nodes/0/type");
  });

  test("a system collection source is VIEW_SOURCE_UNRESOLVED", async ({ request }) => {
    const definition = view([table("rows")], { rows: query("ui-views", ["name"]) });
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_SOURCE_UNRESOLVED", "/definition/sources/rows/collection");
  });

  test("an unknown field is VIEW_SOURCE_UNRESOLVED", async ({ request }) => {
    const definition = view([], { counts: { kind: "aggregate", collection: sc().name, groupBy: ["no_such_field"] } });
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_SOURCE_UNRESOLVED", "/definition/sources/counts/groupBy/0");
  });

  test("a submitForm action is VIEW_ACTION_INVALID", async ({ request }) => {
    const definition = view([table("rows")], { rows: query(sc().name) }, { save: { kind: "submitForm", nodeId: "table" } });
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_ACTION_INVALID", "/definition/actions/save/kind");
  });

  test("a module-route source is VIEW_INVALID", async ({ request }) => {
    const definition = view([], { items: { kind: "module-route", module: "kn-mcp", route: "mcp" } });
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_SOURCE_INVALID", "/definition/sources/items/kind");
  });

  // Spec p8/11: core-views' refusals of a definition that would draw nothing reach show_view.

  test("a record path without data is VIEW_INVALID at its segment", forSlice("p8/11"), async ({ request }) => {
    const one = { kind: "record", collection: sc().name, id: recordId, select: ["title"] };
    const stat = {
      kind: "component",
      id: "title",
      type: "kn.stat",
      componentVersion: "1.2.0",
      props: { label: "Title", value: { $source: "one", path: ["attributes", "title"] } },
      slots: {},
      events: {},
    };
    const definition = view([stat], { one });
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "VIEW_SOURCE_PATH_INVALID", "/definition/nodes/0/props/value/path/0");
  });

  test("a top-level kn.record-field is VIEW_INVALID", forSlice("p8/11"), async ({ request }) => {
    const field = { kind: "component", id: "title", type: "kn.record-field", componentVersion: "1.1.0", props: { field: "title" }, slots: {}, events: {} };
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition: view([field]) }), "VIEW_COMPONENT_PLACEMENT", "/definition/nodes/0");
  });

  test("an unbounded timeBucket is VIEW_SOURCE_INVALID at its filter", forSlice("p8/11"), async ({ request }) => {
    const series = { kind: "aggregate", collection: sc().name, groupBy: ["createdAt"], timeBucket: "month", filter: { title: { eq: "first" } } };
    const result = await callTool(request, admin, SHOW_VIEW, { definition: view([], { series }) });
    expectInvalid(result, "VIEW_SOURCE_INVALID", "/definition/sources/series/filter");
    const errors = Array.isArray(result.structuredContent.errors) ? result.structuredContent.errors.filter(isRecord) : [];
    expect(errors.map((error) => error.detail)).toContain("timeBucket needs filter[createdAt][gte] and filter[createdAt][lt]");
  });

  test("over max-view-bytes is INVALID_ARGUMENT", async ({ request }) => {
    await setSettings(request, admin, installId, { ...saved, "max-view-bytes": 4096 });
    try {
      const columns = Array.from({ length: 80 }, (_, index) => ({ label: `Column ${index} ${"x".repeat(40)}`, path: ["attributes", "title"] }));
      const definition = view([table("rows", { columns })], { rows: query(sc().name) });
      expectToolError(await callTool(request, admin, SHOW_VIEW, { definition }), 400, "INVALID_ARGUMENT");
    } finally {
      await setSettings(request, admin, installId, saved);
    }
  });

  // R4: the result.

  test("a valid definition answers kind kn-view with the workspace, the permissions and no record data", async ({ request }) => {
    const definition = view([table("rows")], { rows: query(sc().name) });
    const result = await callTool(request, admin, SHOW_VIEW, { definition, title: "Scratch rows" });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    const content = result.structuredContent;
    expect(content.kind).toBe("kn-view");
    expect(content.contractVersion).toBe(3); // view-result.v1 contract 3 since p8/17 R21
    expect(content.title).toBe("Scratch rows");
    expect(content.definition).toEqual(definition);
    expect(content.params).toEqual({});
    expect(isRecord(content.workspace)).toBe(true);
    const workspace = content.workspace as Record<string, unknown>;
    expect(typeof workspace.origin === "string" && !String(workspace.origin).endsWith("/")).toBe(true);
    expect(typeof workspace.slug === "string" && String(workspace.slug).length > 0).toBe(true);
    expect(isRecord(content.permissions) && isRecord((content.permissions as Record<string, unknown>).objectPermissions)).toBe(true);
    // No record data: the record's values are nowhere in the result, the text included.
    expect(JSON.stringify(result)).not.toContain(recordId);
    const text = result.content.filter(isRecord).map((part) => String(part.text ?? "")).join("\n");
    expect(text).toContain("Scratch rows");
    expect(text).toContain(`/${String(workspace.slug)}/app`);
  });

  test("a result over max-result-bytes is RESULT_TOO_LARGE", async ({ request }) => {
    await setSettings(request, admin, installId, { ...saved, "max-result-bytes": 65_536 });
    try {
      const definition = view([table("rows")], { rows: query(sc().name) });
      const params = { big: "p".repeat(70_000) };
      expectToolError(await callTool(request, admin, SHOW_VIEW, { definition, params }), 413, "RESULT_TOO_LARGE");
    } finally {
      await setSettings(request, admin, installId, saved);
    }
  });

  // R6: the resource.

  test("resources/read ui://kn-mcp/view answers the mcp-app HTML with empty CSP lists", async ({ request }) => {
    const result = resultOf(await rpc(request, admin, "resources/read", { uri: VIEW_URI }));
    const contents = Array.isArray(result.contents) ? result.contents.filter(isRecord) : [];
    expect(contents.length).toBe(1);
    const [item] = contents;
    expect(item.uri).toBe(VIEW_URI);
    expect(item.mimeType).toBe(VIEW_MIME);
    expect(String(item.text).trimStart().toLowerCase().startsWith("<!doctype html")).toBe(true);
    expect(item._meta).toEqual({
      ui: { csp: { connectDomains: [], resourceDomains: [], frameDomains: [], baseUriDomains: [] }, prefersBorder: true },
    });
  });

  test("resources/list does not list it", async ({ request }) => {
    const result = resultOf(await rpc(request, admin, "resources/list"));
    const uris = (Array.isArray(result.resources) ? result.resources.filter(isRecord) : []).map((entry) => String(entry.uri));
    expect(uris.some((uri) => uri.startsWith("ui://"))).toBe(false);
    expect(uris).toContain("kn://docs/view-app");
  });

  test("another ui:// URI is -32002", async ({ request }) => {
    expect(rpcErrorOf(await rpc(request, admin, "resources/read", { uri: "ui://kn-mcp/other" })).code).toBe(-32002);
  });

  test("kn://docs/view-app reads", async ({ request }) => {
    const result = resultOf(await rpc(request, admin, "resources/read", { uri: "kn://docs/view-app" }));
    const text = (Array.isArray(result.contents) ? result.contents.filter(isRecord) : []).map((item) => String(item.text)).join("");
    expect(text).toContain("show_view");
    expect(text).toContain("plan_config");
  });

  // R13–R16: the relay.

  // Since p11/03 R8 a `POST` is one of a report's two computations, or refused.
  test("a POST is refused write-tier", async ({ request }) => {
    const result = await callTool(request, admin, VIEW_REQUEST, { method: "POST", path: `/api/${sc().name}`, body: { data: { type: sc().name } } });
    expectRefused(result, "write-tier");
    for (const method of ["PATCH", "DELETE"]) {
      expectToolError(await callTool(request, admin, VIEW_REQUEST, { method, path: `/api/${sc().name}` }), 400, "INVALID_ARGUMENT");
    }
  });

  test("no input header is forwarded", async ({ request }) => {
    // The input has no member for headers: one is refused before anything is sent.
    const result = await callTool(request, admin, VIEW_REQUEST, { method: "GET", path: `/api/${sc().name}`, headers: { "If-Match": "x" } });
    expectToolError(result, 400, "INVALID_ARGUMENT");
  });

  test("a readable collection's list is relayed", async ({ request }) => {
    const answer = answerOf(await relay(request, admin, `/api/${sc().name}`, [["page[size]", "5"], ["fields[" + sc().name + "]", "title"]]), 200);
    expect(JSON.stringify(answer.body)).toContain(recordId);
  });

  test("only ETag, Location and Content-Type are returned", async ({ request }) => {
    const answer = answerOf(await relay(request, admin, `/api/${sc().name}/${recordId}`), 200);
    for (const name of Object.keys(answer.headers)) expect(["ETag", "Location", "Content-Type"]).toContain(name);
    expect(typeof answer.headers.ETag).toBe("string");
    expect(String(answer.headers["Content-Type"])).toContain("application/vnd.api+json");
  });

  test("a platform 404 is a successful result with status 404", async ({ request }) => {
    const answer = answerOf(await relay(request, admin, `/api/${sc().name}/00000000-0000-7000-8000-000000000000`), 404);
    expect(JSON.stringify(answer.body)).toContain("errors");
  });

  test("an id with a reserved character is encoded once", async ({ request }) => {
    // `a%20b` decodes once to `a b`, which the client encodes again: the platform looks up `a b`
    // and answers 404, never a 400 for `a%2520b`.
    answerOf(await relay(request, admin, `/api/${sc().name}/a%20b`), 404);
  });

  test("/api/me/permissions is getMyPermissions", async ({ request }) => {
    const answer = answerOf(await relay(request, admin, "/api/me/permissions"), 200);
    expect(JSON.stringify(answer.body)).toContain("objectPermissions");
  });

  test("/api/{c}/_aggregate is aggregateRecords", async ({ request }) => {
    const answer = answerOf(await relay(request, admin, `/api/${sc().name}/_aggregate`, [["groupBy", "title"]]), 200);
    expect(JSON.stringify(answer.body)).toContain("groups");
  });

  test("/api/flow-runs is listFlowRuns, not listRecords", async ({ request }) => {
    // listFlowRuns is claimed by list_flow_runs, whose bound a raw request cannot carry: matched as
    // listRecords it would be relayed for a caller who reads flow-runs.
    expectRefused(await relay(request, admin, "/api/flow-runs"), "not-in-catalog");
  });

  test("a dot segment is refused path", async ({ request }) => {
    expectRefused(await relay(request, admin, `/api/${sc().name}/../users`), "path");
    expectRefused(await relay(request, admin, `/api/${sc().name}/%2e%2e/users`), "path");
  });

  test("an encoded slash is refused path", async ({ request }) => {
    expectRefused(await relay(request, admin, `/api/${sc().name}/a%2Fb`), "path");
  });

  test("a /modules/ path is refused path", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/modules/kn-mcp"), "path");
  });

  test("an unmatched path is refused unknown-operation", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/a/b/c/d/e/f"), "unknown-operation");
  });

  test("a system collection's list is refused not-in-catalog", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/ui-views"), "not-in-catalog");
  });

  test("a system collection's definition is refused not-in-catalog", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/collection-definitions/ui-views"), "not-in-catalog");
    answerOf(await relay(request, admin, `/api/collection-definitions/${sc().name}`), 200);
  });

  test("a system collection's _aggregate is refused not-in-catalog", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/ui-views/_aggregate"), "not-in-catalog");
  });

  test("a system collection's _history is refused not-in-catalog", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/ui-views/_history"), "not-in-catalog");
  });

  test("listCollectionDefinitions is refused not-in-catalog", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/collection-definitions"), "not-in-catalog");
  });

  test("a search with another query member is refused not-in-catalog", async ({ request }) => {
    answerOf(await relay(request, admin, "/api/_search", [["filter[text]", "first"]]), 200);
    expectRefused(await relay(request, admin, "/api/_search", [["filter[text]", "first"], ["filter[collection]", sc().name]]), "not-in-catalog");
  });

  test("a security-area collection's read is refused security-area", async ({ request }) => {
    // `users` is readable by the admin's catalog: check 4 runs before check 3.
    expectRefused(await relay(request, admin, "/api/users"), "security-area");
    expectRefused(await relay(request, admin, "/api/credentials"), "security-area");
  });

  test("a query member the operation tool does not declare is refused not-in-catalog", async ({ request }) => {
    expectRefused(await relay(request, admin, `/api/${sc().name}/_aggregate`, [["nope", "1"]]), "not-in-catalog");
  });

  test("a module action list read outside the catalog is refused", async ({ request }) => {
    expectRefused(await relay(request, admin, "/api/module-actions"), "not-in-catalog");
  });

  test("a switched-off toolset's read is refused not-in-catalog", async ({ request }) => {
    const all = Array.isArray(saved["operation-toolsets"]) ? (saved["operation-toolsets"] as string[]) : ["records", "config", "approvals", "flows", "documents", "checks", "me"];
    await setSettings(request, admin, installId, { ...saved, "operation-toolsets": all.filter((name) => name !== "records") });
    try {
      expectRefused(await relay(request, admin, `/api/${sc().name}/_aggregate`), "not-in-catalog");
    } finally {
      await setSettings(request, admin, installId, saved);
    }
  });

  test("a model's view_request is admitted exactly as the View's", async ({ request }) => {
    // kn-mcp cannot tell a model's call from the View's and does not try (R16): this client is a
    // model as much as a View, and two calls answer alike.
    const path = `/api/${sc().name}/${recordId}`;
    const first = answerOf(await relay(request, admin, path), 200);
    const second = answerOf(await relay(request, admin, path), 200);
    expect(second.body).toEqual(first.body);
    expectRefused(await relay(request, admin, "/api/users"), "security-area");
  });

  test("a large list is RESULT_TOO_LARGE", async ({ request }) => {
    for (let index = 0; index < 20; index += 1) {
      const made = await call(request, admin, "POST", `/api/${sc().name}`, {
        data: { type: sc().name, attributes: { title: `big ${index}`, body: "b".repeat(5_000) } },
      });
      expect(made.status, show(made)).toBe(201);
    }
    await setSettings(request, admin, installId, { ...saved, "max-result-bytes": 65_536 });
    try {
      expectToolError(await relay(request, admin, `/api/${sc().name}`, [["page[size]", "50"]]), 413, "RESULT_TOO_LARGE");
    } finally {
      await setSettings(request, admin, installId, saved);
    }
  });
});

// Spec p11/03 R6–R8: `show_report` draws a saved report or a draft, and the relay runs it.
test.describe("P11.03 kn-mcp shows reports", forSlice("p11/03"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;
  let reportId = "";

  const definitionOf = (field = "title"): Record<string, unknown> => ({
    schemaVersion: 1,
    datasets: [{ key: "d", collection: (scratch as Scratch).name, rows: [{ key: "title", field }], values: [{ key: "n", fn: "count" }] }],
  });

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_shown"), ["title"], false, { canRead: true, canCreate: true });
    const row = await call(request, admin, "POST", `/api/${scratch.name}`, { data: { type: scratch.name, attributes: { title: "only-in-a-run" } } });
    expect(row.status, show(row)).toBe(201);
    const saved = await call(request, admin, "POST", "/api/reports", {
      data: { type: "reports", attributes: { displayName: uniqueName("acc_mcp_shown_report"), definition: definitionOf() } },
    });
    expect(saved.status, show(saved)).toBe(201);
    reportId = resourceOf(saved).id;
  });

  test.afterAll(async ({ request }) => {
    if (reportId !== "") await call(request, admin, "DELETE", `/api/reports/${reportId}`);
    await dropScratch(request, admin, scratch);
  });

  /** `view_request` of `POST path` with `body`, as the View sends it. */
  function compute(request: APIRequestContext, path: string, body: unknown, extra: Record<string, unknown> = {}): Promise<ToolResult> {
    return callTool(request, admin, VIEW_REQUEST, { method: "POST", path, body, ...extra });
  }
  const run = (attributes: Record<string, unknown> = {}): Record<string, unknown> => ({
    data: { type: "report-runs", attributes: { mode: "live", ...attributes }, relationships: { report: { data: { type: "reports", id: reportId } } } },
  });
  const preview = (attributes: Record<string, unknown> = {}): Record<string, unknown> => ({
    data: { type: "report-previews", attributes: { definition: definitionOf(), ...attributes } },
  });

  test("P11.03 a report, a draft", async ({ request }) => {
    const shown = tool(await toolsOf(request, admin), "show_report");
    expect(shown._meta).toEqual({ ui: { resourceUri: VIEW_URI } });
    expect(shown.annotations).toMatchObject({ readOnlyHint: true });

    // R7: version 4 holds the page and no figure.
    const saved = await callTool(request, admin, "show_report", { report: reportId });
    expect(saved.isError, JSON.stringify(saved.structuredContent)).toBe(false);
    expect(saved.structuredContent).toMatchObject({ kind: "kn-view", contractVersion: 4, origin: "report", report: { id: reportId } });
    expect(saved.structuredContent.definition).toBeUndefined();
    const draft = await callTool(request, admin, "show_report", { definition: definitionOf() });
    expect(draft.isError, JSON.stringify(draft.structuredContent)).toBe(false);
    expect(draft.structuredContent).toMatchObject({ contractVersion: 4, origin: "report-draft", report: { definition: definitionOf() } });
    for (const result of [saved, draft]) {
      expect(isRecord(result.structuredContent.report) && isRecord(result.structuredContent.report.page)).toBe(true);
      expect(JSON.stringify(result)).not.toContain("only-in-a-run");
    }
    // A definition the check refuses is told with its problems, a field there is none of too.
    expectToolError(await callTool(request, admin, "show_report", { definition: definitionOf("no_such_field") }), 422, "REPORT_FIELD_UNAVAILABLE");
    expectToolError(await callTool(request, admin, "show_report", { report: reportId, definition: definitionOf() }), 400, "INVALID_ARGUMENT");

    // R8: the View runs both through the relay.
    expect(JSON.stringify(answerOf(await compute(request, "/api/report-runs", run()), 201).body)).toContain("only-in-a-run");
    expect(JSON.stringify(answerOf(await compute(request, "/api/report-previews", preview()), 201).body)).toContain("only-in-a-run");

    // And nothing else by POST.
    for (const path of ["/api/report-drills", "/api/report-drivers", "/api/report-registrations", "/api/reports"]) {
      expectRefused(await compute(request, path, run()), "write-tier");
    }
    for (const attributes of [{ mode: "background" }, { summary: true }, { definition: definitionOf() }]) {
      expectRefused(await compute(request, "/api/report-runs", run(attributes)), "body");
    }
    expectRefused(await compute(request, "/api/report-previews", preview({ summary: true })), "body");
    const queried = await compute(request, "/api/report-runs", run(), { query: [["include", "report"]] });
    expect(queried.isError, "a computation takes no query").toBe(true);
  });
});
