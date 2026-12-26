// Spec p8/10: saved views and record pages in kn-mcp's view app. `show_view {view}` shows a view an
// admin offered to agents, by name; `show_record {collection, id}` shows a collection's record page
// as the app resolves it. These are the JSON-RPC cases; the View drawing them is
// `mcp-saved-views-ui.spec.ts`, and core's three reads as a person calls them are
// acceptance/api/tests/views/agent-views.spec.ts. Kelta Next only; every case skips until the stack
// has built p8/10. The cases run in order: some change the install's settings and restore them.
import { expect, test, type APIRequestContext } from "@playwright/test";

import { admin, call, isRecord, resourceOf, show, uniqueName, type Client } from "../support/api";
import { closeFixture, delegatedClient, installActing, uninstall, type FixtureInstall } from "../support/delegated";
import {
  callTool,
  dropScratch,
  ensureLatest,
  expectToolError,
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

function tool(tools: readonly Tool[], name: string): Tool {
  const found = tools.find((entry) => entry.name === name);
  expect(found, `${name} in tools/list`).toBeDefined();
  return found as Tool;
}

function viewInput(tools: readonly Tool[]): Record<string, unknown> | undefined {
  const properties = tool(tools, SHOW_VIEW).inputSchema.properties;
  return isRecord(properties) && isRecord(properties.view) ? properties.view : undefined;
}

function definition(nodes: unknown[], sources: Record<string, unknown> = {}, actions: Record<string, unknown> = {}): Record<string, unknown> {
  return { schemaVersion: 1, state: {}, sources, actions, nodes };
}

function table(source: string): Record<string, unknown> {
  return {
    kind: "component",
    id: "table",
    type: "kn.data-table",
    componentVersion: "1.2.0",
    props: { source, columns: [{ label: "Title", path: ["attributes", "title"] }] },
    slots: {},
    events: {},
  };
}

/** The tool error of a saved view the view app cannot show: one error per diagnostic. */
function expectNotShowable(result: ToolResult, pointer: string): void {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(true);
  expect(result.structuredContent.status).toBe(422);
  expect(result.structuredContent.code).toBe("VIEW_NOT_SHOWABLE");
  const errors = Array.isArray(result.structuredContent.errors) ? result.structuredContent.errors.filter(isRecord) : [];
  const match = errors.find((error) => isRecord(error.source) && error.source.pointer === pointer);
  expect(match, `${pointer} in ${JSON.stringify(errors)}`).toBeDefined();
}

test.describe("P8.10 kn-mcp saved views and record pages", forSlice("p8/10"), () => {
  test.describe.configure({ mode: "serial" });

  const prefix = uniqueName("p810-mcp").replace(/_/g, "-").toLowerCase();
  const named = (rest: string): string => `acc.${prefix}-${rest}`;
  const views: string[] = [];
  let installId: string;
  let saved: Record<string, unknown> = {};
  let scratch: Scratch | null = null;
  let recordId = "";
  const marker = `${prefix}-marker`;

  const sc = (): Scratch => {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  };

  async function offer(request: APIRequestContext, name: string, attributes: Record<string, unknown>): Promise<void> {
    const made = await call(request, admin, "POST", "/api/ui-views", {
      data: { type: "ui-views", attributes: { name, displayName: `Board ${name}`, published: true, offeredToAgents: true, ...attributes } },
    });
    expect(made.status, show(made)).toBe(201);
    views.push(resourceOf(made).id);
  }

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    saved = await settingsOf(request, admin, installId);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_saved"), ["title"], false, { canRead: true, canCreate: true });
    const made = await call(request, admin, "POST", `/api/${scratch.name}`, {
      data: { type: scratch.name, attributes: { title: marker } },
    });
    expect(made.status, show(made)).toBe(201);
    recordId = resourceOf(made).id;
    const rows = { rows: { kind: "query", collection: scratch.name, select: ["title"], pageSize: 20 } };
    await offer(request, named("rows"), { description: "Every scratch row", definition: definition([table("rows")], rows) });
    await offer(request, named("bound"), {
      definition: definition([{ kind: "component", id: "a", type: "kn.alert", componentVersion: "1.0.0", props: { title: { $route: "id" } }, slots: {}, events: {} }]),
    });
    await offer(request, named("form"), {
      definition: definition([{ kind: "component", id: "f", type: "kn.favorite-toggle", componentVersion: "1.1.0", props: {}, slots: {}, events: {} }]),
    });
    await offer(request, named("users"), {
      definition: definition([table("people")], { people: { kind: "query", collection: "users", select: ["email"], pageSize: 20 } }),
    });
    await offer(request, named("go"), {
      definition: definition([table("rows")], rows, {
        open: { kind: "navigate", routeId: "core.app.records", params: { collection: scratch.name } },
      }),
    });
    const plain = await call(request, admin, "POST", "/api/ui-views", {
      data: { type: "ui-views", attributes: { name: named("plain"), displayName: "Not offered", published: true, definition: definition([table("rows")], rows) } },
    });
    expect(plain.status, show(plain)).toBe(201);
    views.push(resourceOf(plain).id);
  });

  test.afterAll(async ({ request }) => {
    await setSettings(request, admin, installId, saved);
    for (const id of views) await call(request, admin, "DELETE", `/api/ui-views/${id}`);
    await dropScratch(request, admin, scratch);
  });

  // R9: the listing.

  test("tools/list puts the offered names in view's enum", async ({ request }) => {
    await setSettings(request, admin, installId, { ...saved, "max-listed-views": 200 });
    const tools = await toolsOf(request, admin);
    const view = viewInput(tools);
    expect(view, JSON.stringify(tool(tools, SHOW_VIEW).inputSchema)).toBeDefined();
    const names = Array.isArray(view?.enum) ? view.enum : [];
    expect(names).toContain(named("rows"));
    expect(names).not.toContain(named("plain"));
    expect(tool(tools, SHOW_VIEW).description).toContain(`${named("rows")}: Board ${named("rows")} — Every scratch row`);
    expect(tool(tools, SHOW_RECORD).inputSchema.required).toEqual(["collection", "id"]);
  });

  test("max-listed-views 0 removes view", async ({ request }) => {
    await setSettings(request, admin, installId, { ...saved, "max-listed-views": 0 });
    expect(viewInput(await toolsOf(request, admin))).toBeUndefined();
  });

  test("more than the cap makes view free-form and says so", async ({ request }) => {
    await setSettings(request, admin, installId, { ...saved, "max-listed-views": 1 });
    const tools = await toolsOf(request, admin);
    const view = viewInput(tools);
    expect(view?.enum).toBeUndefined();
    expect(typeof view?.pattern).toBe("string");
    expect(tool(tools, SHOW_VIEW).description).toContain("More views exist; ask the person for the view's name.");
    await setSettings(request, admin, installId, saved);
  });

  // R10, R11: show_view {view}.

  test("definition and view together are INVALID_ARGUMENT", async ({ request }) => {
    const result = await callTool(request, admin, SHOW_VIEW, { view: named("rows"), definition: definition([]) });
    expectToolError(result, 400, "INVALID_ARGUMENT");
  });

  test("show_view {view} answers origin saved with the row's displayName", async ({ request }) => {
    const result = await callTool(request, admin, SHOW_VIEW, { view: named("rows") });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    const structured = result.structuredContent;
    expect(structured.kind).toBe("kn-view");
    expect(structured.contractVersion).toBe(3); // view-result.v1 contract 3 since p8/17 R21
    expect(structured.origin).toBe("saved");
    expect(structured.view).toBe(named("rows"));
    expect(structured.readOnly).toBe(true);
    expect(structured.title).toBe(`Board ${named("rows")}`);
    expect(Array.isArray(structured.routes)).toBe(true);
    expect(JSON.stringify(structured)).not.toContain(marker);
  });

  test("an unoffered name is VIEW_NOT_FOUND", async ({ request }) => {
    for (const name of [named("plain"), named("missing")]) {
      expectToolError(await callTool(request, admin, SHOW_VIEW, { view: name }), 404, "VIEW_NOT_FOUND");
    }
  });

  test("a saved view with an excluded block is VIEW_NOT_SHOWABLE with its pointer", async ({ request }) => {
    expectNotShowable(await callTool(request, admin, SHOW_VIEW, { view: named("form") }), "/definition/nodes/0/type");
  });

  test("a saved view's source over a collection the meet cannot read is VIEW_NOT_SHOWABLE", async ({ request }) => {
    expectNotShowable(await callTool(request, admin, SHOW_VIEW, { view: named("users") }), "/definition/sources/people/collection");
  });

  test("a navigate action to a listed route is admitted", async ({ request }) => {
    const result = await callTool(request, admin, SHOW_VIEW, { view: named("go") });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    const routes = result.structuredContent.routes as { name: string }[];
    expect(routes.map((route) => route.name)).toContain("core.app.records");
  });

  test("a missing bound param is INVALID_ARGUMENT", async ({ request }) => {
    expectToolError(await callTool(request, admin, SHOW_VIEW, { view: named("bound") }), 400, "INVALID_ARGUMENT");
    expectToolError(await callTool(request, admin, SHOW_VIEW, { view: named("rows"), params: { id: "x" } }), 400, "INVALID_ARGUMENT");
    const ok = await callTool(request, admin, SHOW_VIEW, { view: named("bound"), params: { id: recordId } });
    expect(ok.isError, JSON.stringify(ok.structuredContent)).toBe(false);
  });

  // R12: show_record.

  test("show_record answers origin record with collection and id", async ({ request }) => {
    const result = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    expect(result.structuredContent.origin).toBe("record");
    expect(result.structuredContent.params).toEqual({ collection: sc().name, id: recordId });
    expect(result.structuredContent.contractVersion).toBe(3);
  });

  test("a system collection is INVALID_ARGUMENT", async ({ request }) => {
    expectToolError(await callTool(request, admin, SHOW_RECORD, { collection: "users", id: "x" }), 400, "INVALID_ARGUMENT");
  });

  test("show_record reads no record", async ({ request }) => {
    const result = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: recordId });
    expect(JSON.stringify(result.structuredContent)).not.toContain(marker);
    const missing = await callTool(request, admin, SHOW_RECORD, { collection: sc().name, id: wire('rec', "00000000-0000-4000-8000-000000000999") });
    expect(missing.isError, JSON.stringify(missing.structuredContent)).toBe(false);
  });

  // K3: the shell's render stays refused to a delegated token; the agent read is not.

  test.describe("a delegated token", () => {
    let acting: FixtureInstall | null = null;
    let delegated: Client;

    test.beforeAll(async ({ request }) => {
      acting = await installActing(request, admin, "p810-acting", { system: [] });
      delegated = await delegatedClient(request, admin, acting);
    });

    test.afterAll(async ({ request }) => {
      await uninstall(request, admin, acting);
      await closeFixture();
    });

    test("renderUiView still answers 404 to a delegated token", async ({ request }) => {
      const rendered = await call(request, delegated, "GET", `/api/ui-views/${named("rows")}/render`);
      expect(rendered.status, show(rendered)).toBe(404);
      const agent = await call(request, delegated, "GET", `/api/agent-views/${named("rows")}`);
      expect(agent.status, show(agent)).toBe(200);
    });
  });
});
