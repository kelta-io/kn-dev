// Spec p8/17: kn-mcp view authoring. The view language is read through `describe_config_type
// ui-views` (R1), a missing member is named at its pointer (R3), `describe_view_components` and the
// resources `kn://components` and `kn://components/{key}` answer the blocks a view may place (R4,
// R5), a model-written `kn.record-list` is refused its row actions (R18), and `show_record` takes a
// draft record page (R19–R22). These are the JSON-RPC cases; the View drawing a record list and a
// draft is `mcp-view-authoring-ui.spec.ts`. Kelta Next only; every case skips until the stack has
// built p8/17. The cases run in order: some change the install's settings and restore them.
import { expect, test, type APIRequestContext } from "@playwright/test";

import { admin, call, isRecord, member, need, resourceOf, show, uniqueName, type Client } from "../support/api";
import {
  callTool,
  dropScratch,
  ensureLatest,
  expectToolError,
  grant,
  onAdmin,
  profileId,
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
import { wire } from '../../support/wire';

const SHOW_VIEW = "show_view";
const SHOW_RECORD = "show_record";
const VIEW_REQUEST = "view_request";
const DESCRIBE = "describe_view_components";
const COMPONENTS_URI = "kn://components";
const VIEW_V1_ID = "https://schemas.kelta.io/kn-protocol/schemas/ui/view.v1.schema.json";
/** The module setting `max-result-bytes`'s minimum (kn-mcp `module-settings.json`). */
const MIN_MODEL_RESULT_BYTES = 16_384;

function tool(tools: readonly Tool[], name: string): Tool {
  const found = tools.find((entry) => entry.name === name);
  expect(found, `${name} in tools/list`).toBeDefined();
  return found as Tool;
}

/** The `catalog` enum of `describe_view_components`' input. */
function catalogChoices(tools: readonly Tool[]): unknown {
  const properties = tool(tools, DESCRIBE).inputSchema.properties;
  return isRecord(properties) && isRecord(properties.catalog) ? properties.catalog.enum : undefined;
}

/** A `view.v1` definition with `nodes`, `sources` and `actions`. */
function view(nodes: unknown[], sources: Record<string, unknown> = {}, actions: Record<string, unknown> = {}): Record<string, unknown> {
  return { schemaVersion: 1, state: {}, sources, actions, nodes };
}

function node(id: string, type: string, componentVersion: string, props: Record<string, unknown>, slots: Record<string, unknown> = {}, events: Record<string, unknown> = {}): Record<string, unknown> {
  return { kind: "component", id, type, componentVersion, props, slots, events };
}

function table(source: string): Record<string, unknown> {
  return node("table", "kn.data-table", "1.2.0", { source, columns: [{ label: "Title", path: ["attributes", "title"] }] });
}

/** A `kn.record-list` over `collection`, linking its rows to the record routes. */
function recordList(collection: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return node("lines", "kn.record-list", "1.10.0", {
    collection,
    routes: { list: "core.app.records", detail: "core.app.record" },
    columns: ["title"],
    ...extra,
  });
}

/** A draft record page of `collection`: a record detail bound to `$route.id`, then `more` nodes. */
function draftPage(collection: string, more: unknown[] = [], actions: Record<string, unknown> = {}): Record<string, unknown> {
  const record = node("record", "kn.record-detail", "1.5.0", { collection, id: { $route: "id" } });
  return view([node("page", "kn.page", "1.1.0", {}, { children: [record] }), ...more], {}, actions);
}

/** A button that runs `flow` on the record (the authoring guide's flow button, R6). */
function flowButton(collection: string): { nodes: unknown[]; actions: Record<string, unknown> } {
  return {
    nodes: [node("run", "kn.button", "1.1.0", {}, { children: [{ kind: "text", id: "label", value: "Run quote" }] }, { click: ["runQuote"] })],
    actions: {
      runQuote: { kind: "invoke", adapter: "flow", operation: "flow.launch", input: { flow: "acc.quote", collection, id: { $route: "id" } } },
    },
  };
}

/** The `VIEW_INVALID` tool error holding an error at `pointer` (of `code` when given). */
function expectInvalid(result: ToolResult, pointer: string, code?: string): Record<string, unknown> {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(true);
  expect(result.structuredContent.status).toBe(422);
  expect(result.structuredContent.code).toBe("VIEW_INVALID");
  const errors = Array.isArray(result.structuredContent.errors) ? result.structuredContent.errors.filter(isRecord) : [];
  const match = errors.find(
    (error) => isRecord(error.source) && error.source.pointer === pointer && (code === undefined || error.code === code),
  );
  expect(match, `${code ?? ""} ${pointer} in ${JSON.stringify(errors)}`).toBeDefined();
  return match as Record<string, unknown>;
}

/** The components document of a successful `describe_view_components` call. */
function documentOf(result: ToolResult): { catalog: unknown; components: Record<string, unknown>[]; errors?: unknown; shortened?: unknown } {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
  const components = result.structuredContent.components;
  expect(Array.isArray(components), JSON.stringify(result.structuredContent).slice(0, 500)).toBe(true);
  return { ...result.structuredContent, catalog: result.structuredContent.catalog, components: (components as unknown[]).filter(isRecord) };
}

function entryOf(components: readonly Record<string, unknown>[], key: string): Record<string, unknown> {
  const found = components.find((entry) => entry.key === key);
  expect(found, `${key} in ${components.map((entry) => String(entry.key)).join(", ")}`).toBeDefined();
  return found as Record<string, unknown>;
}

/** `resources/read` of `uri` as `client`: the one JSON content item, parsed. */
async function readJson(request: APIRequestContext, client: Client, uri: string): Promise<Record<string, unknown>> {
  const result = resultOf(await rpc(request, client, "resources/read", { uri }));
  const contents = Array.isArray(result.contents) ? result.contents.filter(isRecord) : [];
  expect(contents.length, JSON.stringify(result).slice(0, 500)).toBe(1);
  expect(contents[0].uri).toBe(uri);
  expect(contents[0].mimeType).toBe("application/json");
  const parsed: unknown = JSON.parse(String(contents[0].text));
  expect(isRecord(parsed)).toBe(true);
  return parsed as Record<string, unknown>;
}

/** `view_request` of `GET path`. */
function relay(request: APIRequestContext, client: Client, path: string): Promise<ToolResult> {
  return callTool(request, client, VIEW_REQUEST, { method: "GET", path });
}

test.describe("P8.17 kn-mcp view authoring", forSlice("p8/17"), () => {
  test.describe.configure({ mode: "serial" });

  let installId: string;
  let saved: Record<string, unknown> = {};
  let scratch: Scratch | null = null;
  let recordId = "";
  const grants: string[] = [];
  const marker = `${uniqueName("p817-marker").replace(/_/g, "-").toLowerCase()}`;

  const sc = (): Scratch => {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  };

  test.beforeAll(async ({ request }) => {
    // kn-mcp 1.12.0 (p8/17) is the newest version: the install is upgraded to it.
    installId = await ensureLatest(request, admin);
    saved = await settingsOf(request, admin, installId);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_authoring"), ["title"], false, { canRead: true, canCreate: true });
    const made = await call(request, admin, "POST", `/api/${scratch.name}`, { data: { type: scratch.name, attributes: { title: marker } } });
    expect(made.status, show(made)).toBe(201);
    recordId = resourceOf(made).id;
    if (member !== null) {
      // The member reads the scratch collection, so show_view (and with it the catalog tool) is listed.
      const standard = await profileId(request, admin, "Standard User");
      grants.push(
        await grant(request, admin, "profile-object-permissions", {
          profileId: standard,
          collectionId: scratch.id,
          canCreate: false,
          canRead: true,
          canEdit: false,
          canDelete: false,
        }),
      );
    }
  });

  test.afterAll(async ({ request }) => {
    await setSettings(request, admin, installId, saved);
    for (const id of grants) await call(request, admin, "DELETE", `/api/profile-object-permissions/${id}`);
    await dropScratch(request, admin, scratch);
  });

  // R1, R3: the view language, readable.

  test.describe("the view language", () => {
    test("describe_config_type ui-views answers the action kinds", async ({ request }) => {
      const described = await callTool(request, onAdmin(admin), "describe_config_type", { type: "ui-views" });
      expect(described.isError, JSON.stringify(described.structuredContent)).toBe(false);
      const data = described.structuredContent.data;
      const attributes = isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
      const schema = isRecord(attributes.schema) ? attributes.schema : {};
      const properties = isRecord(schema.properties) ? schema.properties : {};
      const definition = isRecord(properties.definition) ? properties.definition : {};
      expect(definition.$ref, JSON.stringify(properties.definition)).toBe(VIEW_V1_ID);
      const defs = isRecord(schema.$defs) ? schema.$defs : {};
      expect(isRecord(defs["view.v1"]), Object.keys(defs).join(", ")).toBe(true);
      const language = JSON.stringify(defs["view.v1"]);
      for (const kind of ["navigate", "setState", "openDialog", "closeDialog", "submitForm", "toast", "invoke", "flowLaunchInput", "flow.launch"]) {
        expect(language, kind).toContain(`"${kind}"`);
      }
      // The resource answers the same document as the caller.
      const read = resultOf(await rpc(request, onAdmin(admin), "resources/read", { uri: "kn://config-types/ui-views" }));
      const text = (Array.isArray(read.contents) ? read.contents.filter(isRecord) : []).map((item) => String(item.text)).join("");
      expect(text).toContain(VIEW_V1_ID);
      expect(text).toContain("flowLaunchInput");
    });

    test("show_view names routeId at /definition/actions/go/routeId", async ({ request }) => {
      const definition = view([table("rows")], { rows: { kind: "query", collection: sc().name, select: ["title"], pageSize: 20 } }, {
        go: { kind: "navigate", params: {} },
      });
      const error = expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition }), "/definition/actions/go/routeId", "VIEW_ACTION_INVALID");
      expect(String(error.detail)).toContain("routeId");
    });
  });

  // R4, R5: the component catalog.

  test.describe("describe_view_components", () => {
    test("the index lists bindable props, slots and events", async ({ request }) => {
      const tools = await toolsOf(request, admin);
      expect(tool(tools, DESCRIBE).annotations).toMatchObject({ readOnlyHint: true, openWorldHint: false });
      const index = documentOf(await callTool(request, admin, DESCRIBE, { catalog: "view-app" }));
      expect(index.catalog).toBe("view-app");
      const keys = index.components.map((entry) => String(entry.key));
      expect(keys).toEqual([...keys].sort());
      for (const entry of index.components) {
        for (const member of ["key", "version", "displayName", "description", "placements", "slots", "events", "bindable", "required", "viewApp"]) {
          expect(entry, `${String(entry.key)}.${member}`).toHaveProperty(member);
        }
        expect(entry.viewApp, String(entry.key)).toBe(true);
        expect(entry.propsSchema, `${String(entry.key)}: the index carries no props schema`).toBeUndefined();
        expect(entry.setup, String(entry.key)).toBeUndefined();
      }
      const dataTable = entryOf(index.components, "kn.data-table");
      expect(dataTable.bindable).toEqual(expect.arrayContaining(["/label", "/columns/*/label"]));
      expect(dataTable.required).toEqual(expect.arrayContaining(["source", "columns"]));
      const button = entryOf(index.components, "kn.button");
      expect(button.events).toContain("click");
      expect(button.slots).toContainEqual({ name: "children", multiple: true });
      const detail = entryOf(index.components, "kn.record-detail");
      expect(detail.slots).toEqual(expect.arrayContaining([{ name: "body", multiple: true }, { name: "tabs", multiple: true }]));
      expect(detail.bindable).toEqual(expect.arrayContaining(["/collection", "/id"]));
      // R18: the record list is a block the view app draws.
      expect(keys).toContain("kn.record-list");
    });

    test("keys answer whole descriptors", async ({ request }) => {
      const described = documentOf(await callTool(request, admin, DESCRIBE, { catalog: "view-app", keys: ["kn.data-table", "kn.button"] }));
      expect(described.components.length).toBe(2);
      expect(described.errors).toBeUndefined();
      for (const key of ["kn.data-table", "kn.button"]) {
        const descriptor = entryOf(described.components, key);
        expect(isRecord(descriptor.propsSchema), key).toBe(true);
        expect(descriptor, key).toHaveProperty("stateInit");
        expect(descriptor, key).toHaveProperty("a11y");
        expect(descriptor, key).toHaveProperty("bindable");
      }
      // The props schema as stored, with its x-kn-* annotations.
      const table = entryOf(described.components, "kn.data-table");
      expect(JSON.stringify(table.propsSchema)).toContain('"x-kn-bindable"');
      expect(Object.keys((table.propsSchema as { properties?: object }).properties ?? {})).toEqual(expect.arrayContaining(["source", "columns"]));
    });

    test("an unknown key is COMPONENT_NOT_FOUND and the others answer", async ({ request }) => {
      const described = documentOf(await callTool(request, admin, DESCRIBE, { catalog: "view-app", keys: ["kn.button", "kn.no-such-block"] }));
      expect(described.components.map((entry) => entry.key)).toEqual(["kn.button"]);
      const errors = Array.isArray(described.errors) ? described.errors.filter(isRecord) : [];
      expect(errors.length, JSON.stringify(described.errors)).toBe(1);
      expect(errors[0]).toMatchObject({ status: "404", code: "COMPONENT_NOT_FOUND", source: { pointer: "/keys/1" } });
      // Every key unknown: the call itself is the error.
      expectToolError(await callTool(request, admin, DESCRIBE, { catalog: "view-app", keys: ["kn.no-such-block"] }), 404, "COMPONENT_NOT_FOUND");
    });

    test("a member gets the view-app catalog only", async ({ request }) => {
      const reader = need(member, "MEMBER_TOKEN is required");
      const tools = await toolsOf(request, reader);
      expect(catalogChoices(tools)).toEqual(["view-app"]);
      const index = documentOf(await callTool(request, reader, DESCRIBE, {}));
      expect(index.catalog).toBe("view-app");
      expect(index.components.every((entry) => entry.viewApp === true && entry.setup === undefined)).toBe(true);
      expectToolError(await callTool(request, reader, DESCRIBE, { catalog: "tenant" }), 400, "INVALID_ARGUMENT");
      // The admin, a config reader, may name either; the tenant's is the default.
      expect(catalogChoices(await toolsOf(request, admin))).toEqual(["tenant", "view-app"]);
    });

    test("a config reader's tenant catalog lists setup blocks marked setup", async ({ request }) => {
      const index = documentOf(await callTool(request, admin, DESCRIBE, {}));
      expect(index.catalog).toBe("tenant");
      const setup = index.components.filter((entry) => entry.setup === true);
      expect(setup.length, "a bundle: setup block in the tenant catalog").toBeGreaterThan(0);
      for (const entry of setup) expect(entry.viewApp, String(entry.key)).toBe(false);
      expect(entryOf(index.components, "kn.data-table").viewApp).toBe(true);
      const viewApp = documentOf(await callTool(request, admin, DESCRIBE, { catalog: "view-app" }));
      const viewAppKeys = new Set(viewApp.components.map((entry) => entry.key));
      for (const entry of setup) expect(viewAppKeys.has(entry.key), String(entry.key)).toBe(false);
    });

    test("an index over the bound is shortened, then hints keys", async ({ request }) => {
      // Spec p8/41 R18, R21: the seeded tenant's index is over the 48 KB a model reads.
      const index = documentOf(await callTool(request, admin, DESCRIBE, { catalog: "tenant" }));
      expect(index.shortened, "the tenant's index").toBe(true);
      expect(Object.keys(entryOf(index.components, "kn.button")).sort()).toEqual(["description", "displayName", "key", "version", "viewApp"]);
      await setSettings(request, admin, installId, { ...saved, "max-model-result-bytes": MIN_MODEL_RESULT_BYTES });
      try {
        const error = expectToolError(await callTool(request, admin, DESCRIBE, {}), 413, "RESULT_TOO_LARGE");
        expect(String(error.detail)).toMatch(/\bkeys\b/);
        // A few keys still answer under the same bound.
        const few = documentOf(await callTool(request, admin, DESCRIBE, { keys: ["kn.button"] }));
        expect(few.components.length).toBe(1);
      } finally {
        await setSettings(request, admin, installId, saved);
      }
    });

    test("kn://components and kn://components/{key} read as the caller", async ({ request }) => {
      const listed = resultOf(await rpc(request, admin, "resources/list"));
      const uris = (Array.isArray(listed.resources) ? listed.resources.filter(isRecord) : []).map((entry) => String(entry.uri));
      expect(uris).toContain(COMPONENTS_URI);
      expect(JSON.stringify(resultOf(await rpc(request, admin, "resources/templates/list")))).toContain("kn://components/{key}");

      const adminIndex = await readJson(request, admin, COMPONENTS_URI);
      expect(adminIndex.catalog).toBe("tenant");
      const descriptor = await readJson(request, admin, `${COMPONENTS_URI}/kn.button`);
      expect(descriptor.key).toBe("kn.button");
      expect(isRecord(descriptor.propsSchema)).toBe(true);
      expect(descriptor).toHaveProperty("a11y");
      if (member !== null) {
        const memberIndex = await readJson(request, member, COMPONENTS_URI);
        expect(memberIndex.catalog).toBe("view-app");
        expect((await readJson(request, member, `${COMPONENTS_URI}/kn.button`)).key).toBe("kn.button");
      }
    });

    test("an unknown key is -32002", async ({ request }) => {
      expect(rpcErrorOf(await rpc(request, admin, "resources/read", { uri: `${COMPONENTS_URI}/kn.no-such-block` })).code).toBe(-32002);
      if (member !== null) {
        // A setup block is in the tenant's catalog only: unreadable to a member.
        const index = documentOf(await callTool(request, admin, DESCRIBE, { catalog: "tenant" }));
        const setup = index.components.find((entry) => entry.setup === true);
        if (setup !== undefined) {
          expect(rpcErrorOf(await rpc(request, member, "resources/read", { uri: `${COMPONENTS_URI}/${String(setup.key)}` })).code).toBe(-32002);
        }
      }
    });
  });

  // R18: a model's record list only reads.

  test("a model-written record-list with rowActions is VIEW_ACTION_INVALID", async ({ request }) => {
    const pointer = "/definition/nodes/0/props/rowActions";
    const written = view([recordList(sc().name, { rowActions: ["edit", "delete"] })]);
    expectInvalid(await callTool(request, admin, SHOW_VIEW, { definition: written }), pointer, "VIEW_ACTION_INVALID");
    // Without them the same list checks.
    const plain = await callTool(request, admin, SHOW_VIEW, { definition: view([recordList(sc().name)]) });
    expect(plain.isError, JSON.stringify(plain.structuredContent)).toBe(false);
  });

  // R19–R22: show_record with a draft.

  test.describe("show_record with a definition", () => {
    test("show_record with a definition draws the draft on the record", async ({ request }) => {
      const definition = draftPage(sc().name);
      const result = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition, title: "Quote draft" });
      expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
      const structured = result.structuredContent;
      expect(structured.kind).toBe("kn-view");
      expect(structured.contractVersion).toBe(3);
      expect(structured.origin).toBe("draft");
      expect(structured.view).toBeNull();
      expect(structured.routes).toEqual([]);
      expect(structured.readOnly).toBe(true);
      expect(structured.params).toEqual({ collection: sc().name, id: recordId });
      expect(structured.title).toBe("Quote draft");
      expect(structured.definition).toEqual(definition);
      const text = result.content.filter(isRecord).map((part) => String(part.text ?? "")).join("\n");
      expect(text).toMatch(/draft/i);
      expect(text).toContain("not saved");
      expect(text).toContain("plan_config");
      expect(text).toContain("ui-slot-assignments");
      expect(text).toContain("detail.page");
    });

    test("a draft over max-view-bytes is INVALID_ARGUMENT", async ({ request }) => {
      await setSettings(request, admin, installId, { ...saved, "max-view-bytes": 4096 });
      try {
        const filler = Array.from({ length: 80 }, (_, index) => node(`a${index}`, "kn.alert", "1.0.0", { title: `Alert ${index} ${"x".repeat(40)}` }));
        const definition = draftPage(sc().name, filler);
        const error = expectToolError(await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition }), 400, "INVALID_ARGUMENT");
        expect(error.source).toEqual({ pointer: "/definition" });
        // The same draft without the filler is shown under the same bound.
        const small = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: draftPage(sc().name) });
        expect(small.isError, JSON.stringify(small.structuredContent)).toBe(false);
      } finally {
        await setSettings(request, admin, installId, saved);
      }
    });

    test("a system collection is refused as without a draft", async ({ request }) => {
      const without = await callTool(request, admin, SHOW_RECORD, { collection: "users", id: "x" });
      const withDraft = await callTool(request, admin, SHOW_RECORD, { collection: "users", id: "x", definition: draftPage("users") });
      expect(without.isError, JSON.stringify(without.structuredContent)).toBe(true);
      expect(withDraft.isError, JSON.stringify(withDraft.structuredContent)).toBe(true);
      expect(withDraft.structuredContent.status).toBe(without.structuredContent.status);
      const codes = (result: ToolResult): unknown[] =>
        (Array.isArray(result.structuredContent.errors) ? result.structuredContent.errors.filter(isRecord) : []).map((error) => error.code);
      expect(codes(withDraft)).toEqual(codes(without));
      // Refused before the draft is checked.
      expect(withDraft.structuredContent.code).not.toBe("VIEW_INVALID");
    });

    test("show_record reads no record", async ({ request }) => {
      const result = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: draftPage(sc().name) });
      expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
      expect(JSON.stringify(result)).not.toContain(marker);
      const missing = await callTool(request, admin, SHOW_RECORD, {
        collection: sc().name,
        id: wire('rec', "00000000-0000-4000-8000-000000000999"),
        definition: draftPage(sc().name),
      });
      expect(missing.isError, JSON.stringify(missing.structuredContent)).toBe(false);
    });

    test("a draft without $route.id is INVALID_ARGUMENT", async ({ request }) => {
      const unbound = view([node("page", "kn.page", "1.1.0", {}, { children: [node("record", "kn.record-detail", "1.5.0", { collection: sc().name, id: recordId })] })]);
      const error = expectInvalid(await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: unbound }), "/definition", "INVALID_ARGUMENT");
      expect(String(error.detail)).toContain("$route.id");
    });

    test("a navigate to an unlisted route is VIEW_ACTION_UNRESOLVED", async ({ request }) => {
      const elsewhere = draftPage(sc().name, [], { go: { kind: "navigate", routeId: "acc.no-such-route", params: { id: { $route: "id" } } } });
      expectInvalid(await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: elsewhere }), "/definition/actions/go/routeId", "VIEW_ACTION_UNRESOLVED");
      // A route the record page's answer lists is admitted.
      const listed = draftPage(sc().name, [], { go: { kind: "navigate", routeId: "core.app.records", params: { collection: sc().name } } });
      const ok = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: listed });
      expect(ok.isError, JSON.stringify(ok.structuredContent)).toBe(false);
    });

    test("a flow button is admitted", async ({ request }) => {
      const button = flowButton(sc().name);
      const definition = draftPage(sc().name, button.nodes, button.actions);
      const result = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition });
      expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
      expect(result.structuredContent.origin).toBe("draft");
      // The same button in a model-written show_view still only reads (p8/08 R3).
      const written = await callTool(request, admin, SHOW_VIEW, { definition: view(button.nodes, {}, button.actions) });
      expect(written.isError, JSON.stringify(written.structuredContent)).toBe(true);
    });

    test("an excluded block is VIEW_INVALID at its pointer", async ({ request }) => {
      const definition = draftPage(sc().name, [node("fav", "kn.favorite-toggle", "1.1.0", {})]);
      expectInvalid(await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition }), "/definition/nodes/1/type");
      // A model's record list in a draft is still refused its row actions.
      const lists = draftPage(sc().name, [recordList(sc().name, { rowActions: ["edit"] })]);
      expectInvalid(await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: lists }), "/definition/nodes/1/props/rowActions", "VIEW_ACTION_INVALID");
    });

    test("a draft's reads are view_request calls", async ({ request }) => {
      const shown = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId, definition: draftPage(sc().name, [recordList(sc().name)]) });
      expect(shown.isError, JSON.stringify(shown.structuredContent)).toBe(false);
      // The reads the draft's blocks make are relayed as the caller...
      for (const path of [`/api/${sc().name}/${recordId}`, `/api/${sc().name}`, `/api/collection-definitions/${sc().name}`]) {
        const answer = await relay(request, admin, path);
        expect(answer.isError, `${path}: ${JSON.stringify(answer.structuredContent)}`).toBe(false);
        expect(answer.structuredContent.status, path).toBe(200);
      }
      // ...and the record page read that resolved the draft is not one of them (p8/10 R20).
      expectToolError(await relay(request, admin, `/api/agent-record-pages/${sc().name}`), 403, "VIEW_REQUEST_REFUSED");
    });
  });
});
