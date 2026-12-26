// Spec p8/17: a record list and a draft record page drawn by the View in p8/08 R23's test host (an
// MCP Apps host that offers `openLinks`, support/mcp-view-host.ts). `kn.record-list` draws
// read-only in the View's read-only session, and links its rows only on an admin-written page
// (R17); a draft from `show_record {…, definition}` draws inert and unlinked, under its own caption
// (R21). The JSON-RPC cases are mcp-view-authoring.spec.ts. Kelta Next only.
import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

import { admin, call, isRecord, resourceOf, show, uniqueName } from "../support/api";
import { callTool, dropScratch, ensureLatest, scratchCollection, type Scratch, type ToolResult } from "../support/mcp";
import { openView, type HostedView } from "../support/mcp-view-host";
import { forSlice } from "../support/slices";

const DRAFT_CAPTION = "A draft drawn by your agent, not saved";
const DRAFT_INERT = "This is a draft your agent wrote. Its buttons work once it is saved in Kelta.";
const DRAWN_MS = 60_000;

/** The `ui/open-link` URLs the View sent, in order. */
function opened(hosted: HostedView): string[] {
  return hosted.seen
    .filter((message) => message.method === "ui/open-link")
    .map((message) => String((message.params as { url?: unknown } | undefined)?.url));
}

/** The paths the View read through `view_request`, in order. */
function relayedPaths(hosted: HostedView): string[] {
  return hosted.seen
    .filter((message) => message.method === "tools/call")
    .map((message) => (isRecord(message.params) ? message.params : {}))
    .filter((params) => params.name === "view_request")
    .map((params) => (isRecord(params.arguments) ? String(params.arguments.path) : ""));
}

function node(id: string, type: string, componentVersion: string, props: Record<string, unknown>, slots: Record<string, unknown> = {}, events: Record<string, unknown> = {}): Record<string, unknown> {
  return { kind: "component", id, type, componentVersion, props, slots, events };
}

function view(nodes: unknown[], actions: Record<string, unknown> = {}): Record<string, unknown> {
  return { schemaVersion: 1, state: {}, sources: {}, actions, nodes };
}

/** A `kn.record-list` over `collection` with every route, and its views mode asked for. */
function recordList(collection: string): Record<string, unknown> {
  return node("lines", "kn.record-list", "1.10.0", {
    collection,
    title: "Orders",
    columns: ["title"],
    views: true,
    routes: { list: "core.app.records", detail: "core.app.record", new: "core.app.record-new", edit: "core.app.record-edit" },
  });
}

test.describe("P8.17 record lists and drafts in a host", forSlice("p8/17"), () => {
  test.describe.configure({ mode: "serial" });

  const prefix = uniqueName("p817-ui").replace(/_/g, "-").toLowerCase();
  const named = (rest: string): string => `acc.${prefix}-${rest}`;
  const views: string[] = [];
  let parent: Scratch | null = null;
  let child: Scratch | null = null;
  let recordId = "";

  const pc = (): Scratch => {
    expect(parent).not.toBeNull();
    return parent as Scratch;
  };

  test.beforeAll(async ({ request }) => {
    // kn-mcp 1.12.0 (p8/17) is the newest version: the install is upgraded to it.
    await ensureLatest(request, admin);
    parent = await scratchCollection(request, admin, uniqueName("acc_authoring_ui"), ["title"], false, { canRead: true, canCreate: true });
    child = await scratchCollection(request, admin, uniqueName("acc_authoring_ui_line"), ["title"], false, { canRead: true, canCreate: true });
    const lookup = await call(request, admin, "POST", "/api/fields", {
      data: {
        type: "fields",
        attributes: { name: "parent", displayName: "Parent", fieldType: "LOOKUP", inverseName: "lines" },
        relationships: {
          collectionId: { data: { type: "collections", id: child.id } },
          referenceCollectionId: { data: { type: "collections", id: parent.id } },
        },
      },
    });
    expect(lookup.status, show(lookup)).toBe(201);
    const made = await call(request, admin, "POST", `/api/${parent.name}`, { data: { type: parent.name, attributes: { title: "Acme order" } } });
    expect(made.status, show(made)).toBe(201);
    recordId = resourceOf(made).id;
    const body = {
      data: { type: child.name, attributes: { title: "First line" }, relationships: { parent: { data: { type: parent.name, id: recordId } } } },
    };
    let line = await call(request, admin, "POST", `/api/${child.name}`, body);
    await expect
      .poll(async () => {
        if (line.status !== 201) line = await call(request, admin, "POST", `/api/${child!.name}`, body);
        return line.status;
      }, { timeout: 30_000 })
      .toBe(201);
    const saved = await call(request, admin, "POST", "/api/ui-views", {
      data: {
        type: "ui-views",
        attributes: { name: named("orders"), displayName: "Orders board", published: true, offeredToAgents: true, definition: view([recordList(parent.name)]) },
      },
    });
    expect(saved.status, show(saved)).toBe(201);
    views.push(resourceOf(saved).id);
  });

  test.afterAll(async ({ request }) => {
    for (const id of views) await call(request, admin, "DELETE", `/api/ui-views/${id}`);
    await dropScratch(request, admin, child);
    await dropScratch(request, admin, parent);
  });

  async function host(page: Page, request: APIRequestContext, result: ToolResult): Promise<HostedView> {
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    return openView(page, request, admin, { result });
  }

  /** `show_record` of the order with a draft page: its detail (its title, then its lines; a body
   *  slot replaces the default fields, spec p2/34 R4) and a flow button. */
  async function draft(request: APIRequestContext): Promise<ToolResult> {
    const record = node("record", "kn.record-detail", "1.5.0", { collection: pc().name, id: { $route: "id" } }, {
      body: [node("title", "kn.record-field", "1.1.0", { field: "title" }), node("lines", "kn.related-list", "1.1.0", { collection: child!.name, field: "parent", title: "Lines" })],
    });
    const button = node("run", "kn.button", "1.1.0", {}, { children: [{ kind: "text", id: "label", value: "Run quote" }] }, { click: ["runQuote"] });
    const definition = view([node("page", "kn.page", "1.1.0", {}, { children: [record, button] })], {
      runQuote: { kind: "invoke", adapter: "flow", operation: "flow.launch", input: { flow: "acc.quote", collection: pc().name, id: { $route: "id" } } },
    });
    const result = await callTool(request, admin, "show_record", { collection: pc().name, id: recordId, definition, title: "Order draft" });
    expect(result.structuredContent.origin, JSON.stringify(result.structuredContent)).toBe("draft");
    return result;
  }

  // R17: kn.record-list in the read-only session.

  test("show_view draws a record list read-only", async ({ page, request }) => {
    const hosted = await host(page, request, await callTool(request, admin, "show_view", { definition: view([recordList(pc().name)]), title: "Orders" }));
    const list = hosted.view.getByTestId("record-list");
    await expect(list).toContainText("Acme order", { timeout: DRAWN_MS });
    for (const id of ["new-button", "edit-button-0", "delete-button-0", "view-selector", "view-actions", "save-view-button", "publish-view-button", "mode-switcher"]) {
      await expect(hosted.view.getByTestId(id), id).toHaveCount(0);
    }
    // No bulk selection and no inline edit.
    await expect(list.getByRole("checkbox")).toHaveCount(0);
    await expect(list.getByRole("row").getByRole("textbox")).toHaveCount(0);
    // It read no list view, and every read went through the relay.
    expect(relayedPaths(hosted).length).toBeGreaterThan(0);
    expect(relayedPaths(hosted).filter((path) => path.includes("list-views"))).toEqual([]);
    expect(new Set(hosted.proxied)).toEqual(new Set(["view_request"]));
    expect(hosted.failures).toEqual([]);
  });

  test("a saved view's list links rows to the workspace", async ({ page, request }) => {
    const result = await callTool(request, admin, "show_view", { view: named("orders") });
    expect((result.structuredContent.routes as { name: string }[]).map((route) => route.name)).toContain("core.app.record");
    const hosted = await host(page, request, result);
    const row = hosted.view.getByTestId("record-list").getByRole("link", { name: /Acme order/ });
    await expect(row).toBeVisible({ timeout: DRAWN_MS });
    await row.click();
    await expect.poll(() => opened(hosted)).toContainEqual(expect.stringContaining(`/app/o/${pc().name}/${recordId}`));
    // The click never followed the href inside the frame.
    await expect(hosted.view.getByTestId("record-list")).toBeVisible();
  });

  test("a model-written list links no row", async ({ page, request }) => {
    const hosted = await host(page, request, await callTool(request, admin, "show_view", { definition: view([recordList(pc().name)]), title: "Orders" }));
    const list = hosted.view.getByTestId("record-list");
    await expect(list).toContainText("Acme order", { timeout: DRAWN_MS });
    await expect(list.getByRole("link", { name: /Acme order/ })).toHaveCount(0);
    await list.getByText("Acme order").click();
    await page.waitForTimeout(1_000);
    expect(opened(hosted)).toEqual([]);
  });

  // R21: a draft draws inert and unlinked.

  test("a draft's button shows the draft toast", async ({ page, request }) => {
    const hosted = await host(page, request, await draft(request));
    const button = hosted.view.getByRole("button", { name: "Run quote" });
    await expect(button).toBeVisible({ timeout: DRAWN_MS });
    await button.click();
    const toasts = hosted.view.getByTestId("mcp-view-toasts");
    await expect(toasts).toContainText(DRAFT_INERT);
    await expect(toasts.getByTestId("mcp-view-toast-link")).toHaveCount(0);
    // Inert: no flow was read or launched.
    expect(relayedPaths(hosted).filter((path) => path.includes("flow"))).toEqual([]);
    expect(hosted.failures).toEqual([]);
  });

  test("a draft's caption says not saved", async ({ page, request }) => {
    const hosted = await host(page, request, await draft(request));
    await expect(hosted.view.getByTestId("mcp-view-caption")).toHaveText(DRAFT_CAPTION, { timeout: DRAWN_MS });
    await expect(hosted.view.getByTestId("mcp-view-title")).toHaveText("Order draft");
  });

  test("a draft links nothing", async ({ page, request }) => {
    const hosted = await host(page, request, await draft(request));
    const frame = hosted.view;
    await expect(frame.getByTestId("record-detail")).toContainText("Acme order", { timeout: DRAWN_MS });
    await expect(frame.getByText("First line")).toBeVisible({ timeout: DRAWN_MS });
    await expect(frame.getByTestId("open-in-kelta")).toHaveCount(0);
    await expect(frame.getByRole("link", { name: /First line/ })).toHaveCount(0);
    await expect(frame.locator('a[href^="http"]')).toHaveCount(0);
    await frame.getByText("First line").click();
    await page.waitForTimeout(1_000);
    expect(opened(hosted)).toEqual([]);
  });
});
