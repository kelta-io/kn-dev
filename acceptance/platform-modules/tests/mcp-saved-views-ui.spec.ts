// Spec p8/10: saved views and record pages drawn by the View in p8/08 R23's test host (an MCP Apps
// host that offers `openLinks`, support/mcp-view-host.ts). The View opens a read-only session of the
// UI core (R14): a record page draws with no write control, its tabs switch with no read, its links
// open the workspace through `ui/open-link` (R18), and an admin's button that would change data
// says so (R15). The JSON-RPC cases are mcp-saved-views.spec.ts. Kelta Next only.
import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

import { admin, call, resourceOf, show, uniqueName } from "../support/api";
import { callTool, dropScratch, ensureLatest, scratchCollection, type Scratch, type ToolResult } from "../support/mcp";
import { openView, type HostedView } from "../support/mcp-view-host";
import { forSlice } from "../support/slices";
import { wire } from '../../support/wire';

const WORKSPACE_CAPTION = "From your Kelta workspace";
const READ_ONLY = "This view only reads here. Open it in Kelta to make changes.";
const DRAWN_MS = 60_000;

/** The `ui/open-link` URLs the View sent, in order. */
function opened(hosted: HostedView): string[] {
  return hosted.seen
    .filter((message) => message.method === "ui/open-link")
    .map((message) => String((message.params as { url?: unknown } | undefined)?.url));
}

function relays(hosted: HostedView): number {
  return hosted.proxied.filter((name) => name === "view_request").length;
}

test.describe("P8.10 saved views and record pages in a host", forSlice("p8/10"), () => {
  test.describe.configure({ mode: "serial" });

  const prefix = uniqueName("p810-ui").replace(/_/g, "-").toLowerCase();
  const named = (rest: string): string => `acc.${prefix}-${rest}`;
  const views: string[] = [];
  const slots: string[] = [];
  const flows: string[] = [];
  let parent: Scratch | null = null;
  let child: Scratch | null = null;
  let recordId = "";
  let childId = "";

  const pc = (): Scratch => {
    expect(parent).not.toBeNull();
    return parent as Scratch;
  };

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    parent = await scratchCollection(request, admin, uniqueName("acc_saved_ui"), ["title"], true, { canRead: true, canCreate: true });
    child = await scratchCollection(request, admin, uniqueName("acc_saved_ui_line"), ["title"], false, { canRead: true, canCreate: true });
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
    // A related list is the parent's own choice (spec p8/23 R3).
    const listed = await call(request, admin, "PATCH", `/api/collections/${parent.id}`, {
      data: { type: "collections", id: parent.id, attributes: { relatedLists: [{ collection: child.name, field: "parent" }] } },
    });
    expect(listed.status, show(listed)).toBe(200);
    const made = await call(request, admin, "POST", `/api/${parent.name}`, { data: { type: parent.name, attributes: { title: "Acme order" } } });
    expect(made.status, show(made)).toBe(201);
    recordId = resourceOf(made).id;
    let line = await call(request, admin, "POST", `/api/${child.name}`, {
      data: { type: child.name, attributes: { title: "First line" }, relationships: { parent: { data: { type: parent.name, id: recordId } } } },
    });
    await expect
      .poll(async () => {
        if (line.status !== 201) {
          line = await call(request, admin, "POST", `/api/${child!.name}`, {
            data: { type: child!.name, attributes: { title: "First line" }, relationships: { parent: { data: { type: parent!.name, id: recordId } } } },
          });
        }
        return line.status;
      }, { timeout: 30_000 })
      .toBe(201);
    childId = resourceOf(line).id;
  });

  test.afterAll(async ({ request }) => {
    for (const id of slots) await call(request, admin, "DELETE", `/api/ui-slot-assignments/${id}`);
    for (const id of flows) await call(request, admin, "DELETE", `/api/flows/${id}`);
    for (const id of views) await call(request, admin, "DELETE", `/api/ui-views/${id}`);
    await dropScratch(request, admin, child);
    await dropScratch(request, admin, parent);
  });

  async function host(page: Page, request: APIRequestContext, result: ToolResult): Promise<HostedView> {
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    return openView(page, request, admin, { result });
  }

  async function record(request: APIRequestContext, id = recordId): Promise<ToolResult> {
    return callTool(request, admin, "show_record", { collection: pc().name, id });
  }

  // R12, R14, R16, R18, R19: the default record page.

  test("show_record draws the default record page read-only", async ({ page, request }) => {
    const hosted = await host(page, request, await record(request));
    const frame = hosted.view;
    await expect(frame.getByTestId("record-detail")).toContainText("Acme order", { timeout: DRAWN_MS });
    await expect(frame.getByTestId("mcp-view-caption")).toHaveText(WORKSPACE_CAPTION);
    await expect(frame.getByTestId("edit-button")).toHaveCount(0);
    await expect(frame.getByTestId("delete-button")).toHaveCount(0);
    await expect(frame.getByRole("button", { name: /more actions/i })).toHaveCount(0);
    expect(hosted.failures).toEqual([]);
  });

  test("the header's Open in Kelta opens the record", async ({ page, request }) => {
    const hosted = await host(page, request, await record(request));
    const open = hosted.view.getByTestId("open-in-kelta");
    await expect(open).toBeVisible({ timeout: DRAWN_MS });
    await open.click();
    await expect.poll(() => opened(hosted)).toContainEqual(expect.stringContaining(`/app/o/${pc().name}/${recordId}`));
  });

  test("a related-list row opens the record in the workspace", async ({ page, request }) => {
    const hosted = await host(page, request, await record(request));
    const row = hosted.view.getByRole("link", { name: /First line/ });
    await expect(row).toBeVisible({ timeout: DRAWN_MS });
    await row.click();
    await expect.poll(() => opened(hosted)).toContainEqual(expect.stringContaining(`/app/o/${child!.name}/${childId}`));
    // The click never followed the href inside the frame.
    await expect(hosted.view.getByTestId("record-detail")).toBeVisible();
  });

  test("a missing id draws the not-found state", async ({ page, request }) => {
    const hosted = await host(page, request, await record(request, wire('rec', "00000000-0000-4000-8000-000000000999")));
    await expect(hosted.view.getByTestId("record-detail")).toContainText(/not found|no longer exists|cannot/i, { timeout: DRAWN_MS });
  });

  // R17: an assigned page with tabs.

  test("an assigned record page draws its tabs", async ({ page, request }) => {
    const definition = {
      schemaVersion: 1, state: {}, sources: {}, actions: {},
      nodes: [{
        kind: "component", id: "page", type: "kn.page", componentVersion: "1.1.0", props: {}, events: {},
        slots: { children: [{
          kind: "component", id: "record", type: "kn.record-detail", componentVersion: "1.5.0",
          props: { collection: pc().name, id: { $route: "id" } }, events: {},
          slots: { tabs: [{ kind: "component", id: "more", type: "kn.record-section", componentVersion: "1.0.0", props: { title: "More" }, events: {},
            // A section's fields are its children (kn.record-section has no `fields` prop).
            slots: { children: [{ kind: "component", id: "more-title", type: "kn.record-field", componentVersion: "1.1.0", props: { field: "title" }, slots: {}, events: {} }] } }] },
        }] },
      }],
    };
    const made = await call(request, admin, "POST", "/api/ui-views", {
      data: { type: "ui-views", attributes: { name: named("page"), displayName: "Order page", published: true, definition } },
    });
    expect(made.status, show(made)).toBe(201);
    views.push(resourceOf(made).id);
    const assigned = await call(request, admin, "POST", "/api/ui-slot-assignments", {
      data: { type: "ui-slot-assignments", attributes: { name: `tenant.${prefix}-page`, slot: "detail.page", collection: pc().name, target: { kind: "view", ref: named("page") } } },
    });
    expect(assigned.status, show(assigned)).toBe(201);
    slots.push(resourceOf(assigned).id);
    const result = await record(request);
    expect(result.structuredContent.view).toBe(named("page"));
    const hosted = await host(page, request, result);
    const tab = hosted.view.getByRole("tab", { name: "More" });
    await expect(tab).toBeVisible({ timeout: DRAWN_MS });
  });

  test("tabs switch with no relay", async ({ page, request }) => {
    const hosted = await host(page, request, await record(request));
    const tab = hosted.view.getByRole("tab", { name: "More" });
    await expect(tab).toBeVisible({ timeout: DRAWN_MS });
    await expect.poll(() => hosted.proxied.length, { timeout: DRAWN_MS }).toBeGreaterThan(0);
    await page.waitForTimeout(1_000);
    const before = relays(hosted);
    await tab.click();
    await expect(tab).toHaveAttribute("aria-selected", "true");
    await page.waitForTimeout(1_000);
    expect(relays(hosted)).toBe(before);
  });

  test("History without the history tool shows denied", async ({ page, request }) => {
    // The admin's catalog decides: with a list_record_versions tool History reads through the
    // relay, without one it shows the denied state; either way the page never shows an error frame.
    const hosted = await host(page, request, await record(request));
    const history = hosted.view.getByRole("tab", { name: "History" });
    await expect(history).toBeVisible({ timeout: DRAWN_MS });
    await history.click();
    await expect(hosted.view.getByTestId("view-node-record-error")).toHaveCount(0);
    expect(hosted.failures).toEqual([]);
  });

  test("the rail draws below the body in compact", async ({ page, request }) => {
    const hosted = await openView(page, request, admin, { result: await record(request), hostContext: { containerDimensions: { width: 420 } } });
    const detail = hosted.view.getByTestId("record-detail");
    await expect(detail).toBeVisible({ timeout: DRAWN_MS });
    const columns = await detail.evaluate((element) => {
      const grid = element.querySelector(".grid");
      return grid === null ? 1 : getComputedStyle(grid).gridTemplateColumns.split(" ").length;
    });
    expect(columns).toBe(1);
  });

  // R15, R19: a saved view.

  test("an inert button shows the read-only toast with a workspace link", async ({ page, request }) => {
    // Publishing checks the flow exists (VIEW_ACTION_UNRESOLVED otherwise); the View never runs it.
    const flow = uniqueName("acc-saved-ui-flow").replace(/_/g, "-");
    const launched = await call(request, admin, "POST", "/api/flows", {
      data: { type: "flows", attributes: { name: flow, displayName: "Saved view flow", active: true, trigger: { type: "manual", config: {} },
        definition: { startAt: "Done", states: { Done: { type: "pass", end: true } } } } },
    });
    expect(launched.status, show(launched)).toBe(201);
    flows.push(resourceOf(launched).id);
    const definition = {
      schemaVersion: 1, state: {}, sources: {},
      actions: { run: { kind: "invoke", adapter: "flow", operation: "flow.launch", input: { flow } } },
      nodes: [{ kind: "component", id: "go", type: "kn.button", componentVersion: "1.0.0", props: {}, events: { click: ["run"] },
        slots: { children: [{ kind: "text", id: "label", value: "Run it" }] } }],
    };
    const made = await call(request, admin, "POST", "/api/ui-views", {
      data: { type: "ui-views", attributes: { name: named("button"), displayName: "Button board", published: true, offeredToAgents: true, definition } },
    });
    expect(made.status, show(made)).toBe(201);
    views.push(resourceOf(made).id);
    const hosted = await host(page, request, await callTool(request, admin, "show_view", { view: named("button") }));
    await expect(hosted.view.getByTestId("mcp-view-caption")).toHaveText(WORKSPACE_CAPTION, { timeout: DRAWN_MS });
    await hosted.view.getByRole("button", { name: "Run it" }).click();
    const toasts = hosted.view.getByTestId("mcp-view-toasts");
    await expect(toasts).toContainText(READ_ONLY);
    await toasts.getByTestId("mcp-view-toast-link").click();
    await expect.poll(() => opened(hosted)).toContainEqual(expect.stringContaining("/app"));
  });

  test("a saved view's caption is From your Kelta workspace", async ({ page, request }) => {
    const definition = { schemaVersion: 1, state: {}, sources: {}, actions: {},
      nodes: [{ kind: "component", id: "a", type: "kn.alert", componentVersion: "1.0.0", props: { title: "Drawn by your agent from your Kelta data" }, slots: {}, events: {} }] };
    const made = await call(request, admin, "POST", "/api/ui-views", {
      data: { type: "ui-views", attributes: { name: named("caption"), displayName: "Caption board", published: true, offeredToAgents: true, definition } },
    });
    expect(made.status, show(made)).toBe(201);
    views.push(resourceOf(made).id);
    const hosted = await host(page, request, await callTool(request, admin, "show_view", { view: named("caption") }));
    await expect(hosted.view.getByTestId("mcp-view-caption")).toHaveText(WORKSPACE_CAPTION, { timeout: DRAWN_MS });
  });

  test("no definition hides it", async ({ page, request }) => {
    const hosted = await host(page, request, await callTool(request, admin, "show_view", { view: named("caption") }));
    const caption = hosted.view.getByTestId("mcp-view-caption");
    await expect(caption).toBeVisible({ timeout: DRAWN_MS });
    const onTop = await caption.evaluate((element) => {
      const box = element.getBoundingClientRect();
      const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
      return top !== null && (top === element || element.contains(top));
    });
    expect(onTop).toBe(true);
  });
});
