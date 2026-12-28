// Spec p8/08 R23: kn-mcp's view app drawn by a test host that plays the MCP Apps host (SEP-1865)
// under the host policy R6a recorded for Claude Desktop, and once under the extension's default CSP.
// The View is the document kn-mcp serves for ui://kn-mcp/view; its tools/call goes to kn-mcp with
// tenant A admin's token (support/mcp-view-host.ts). Rules: R6a, R8, R13, R23.
import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

import { admin, call, show, uniqueName } from "../support/api";
import {
  callTool,
  dropScratch,
  ensureLatest,
  scratchCollection,
  setSettings,
  settingsOf,
  type Scratch,
  type ToolResult,
} from "../support/mcp";
import {
  breakWasm,
  DEFAULT_POLICY,
  DEFAULT_WASM_POLICY,
  openView,
  type HostedView,
  type HostOptions,
} from "../support/mcp-view-host";
import { forSlice, sliceBuilt } from "../support/slices";

const SHOW_VIEW = "show_view";
const VIEW_REQUEST = "view_request";
/** The first open's reads in one call (kn-dev spec p8/37). */
const VIEW_OPEN = "view_open";
const CAPTION = "Drawn by your agent from your Kelta data";
const NOT_A_VIEW = "This result is not a Kelta view";
const CANNOT_DRAW = "This client cannot draw Kelta views yet";
/** Boot, the WASM compile and the first read through the host. */
const DRAWN_MS = 60_000;

/** A `view.v1` definition with `nodes` and `sources`. */
function view(nodes: unknown[], sources: Record<string, unknown>): Record<string, unknown> {
  return { schemaVersion: 1, state: {}, sources, actions: {}, nodes };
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

/** A bar chart of the row count by `body`, over an `aggregate` source. */
function chart(source: string): Record<string, unknown> {
  return {
    kind: "component",
    id: "chart",
    type: "kn.chart",
    componentVersion: "1.1.0",
    props: {
      title: "Rows by body",
      source,
      kind: "bar",
      rows: ["data", "attributes", "groups"],
      x: ["key", "body"],
      measures: [{ value: ["count"], label: "Rows" }],
    },
    slots: {},
    events: {},
  };
}

test.describe("P8.08 kn-mcp view app in a host", forSlice("p8/08"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;

  const sc = (): Scratch => {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  };

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_view_ui"), ["title", "body"], false, { canRead: true, canCreate: true });
    for (const [title, body] of [
      ["first", "short"],
      ["second", "short"],
      ["third", "long"],
    ]) {
      const made = await call(request, admin, "POST", `/api/${scratch.name}`, {
        data: { type: scratch.name, attributes: { title, body } },
      });
      expect(made.status, show(made)).toBe(201);
    }
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
  });

  /** `show_view` of a table and a chart over the scratch collection. */
  async function shown(request: APIRequestContext, title = "Scratch rows"): Promise<ToolResult> {
    const definition = view([table("rows"), chart("byBody")], {
      rows: { kind: "query", collection: sc().name, select: ["title"], sort: ["title"], pageSize: 20 },
      byBody: { kind: "aggregate", collection: sc().name, groupBy: ["body"] },
    });
    const result = await callTool(request, admin, SHOW_VIEW, { definition, title });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    expect(result.structuredContent.kind).toBe("kn-view");
    return result;
  }

  async function host(page: Page, request: APIRequestContext, options: HostOptions): Promise<HostedView> {
    return openView(page, request, admin, options);
  }

  // R8, R23: boot under the recorded host policy, and the reads through view_request.

  test("the view app draws a data table and a chart from show_view's result", async ({ page, request }) => {
    const hosted = await host(page, request, { result: await shown(request) });
    const { view: frame } = hosted;

    await expect(frame.getByTestId("mcp-view-title")).toHaveText("Scratch rows", { timeout: DRAWN_MS });
    const rows = frame.getByTestId("view-node-table-table-row");
    await expect(rows).toHaveCount(3, { timeout: DRAWN_MS });
    await expect(rows.first()).toContainText("first");
    // Two groups: "short" (2) and "long" (1).
    await expect(frame.getByTestId("kn-chart-mark")).toHaveCount(2, { timeout: DRAWN_MS });
    await expect(frame.getByTestId("mcp-view-cannot-draw")).toHaveCount(0);

    // R8: the boot order, and the reads went only through the app-visible relay.
    const methods = hosted.seen.map((message) => message.method);
    expect(methods.indexOf("ui/initialize")).toBeGreaterThanOrEqual(0);
    expect(methods.indexOf("ui/initialize")).toBeLessThan(methods.indexOf("ui/notifications/initialized"));
    const init = hosted.seen.find((message) => message.method === "ui/initialize");
    expect(init?.params).toMatchObject({ appCapabilities: { availableDisplayModes: ["inline", "fullscreen"] } });
    expect(hosted.proxied.length).toBeGreaterThan(0);
    for (const name of new Set(hosted.proxied)) expect([VIEW_OPEN, VIEW_REQUEST]).toContain(name);
    expect(hosted.refused).toEqual([]);
    expect(hosted.failures).toEqual([]);
    expect(await hosted.violations()).toEqual([]);
  });

  test("the caption is shown and no definition hides it", async ({ page, request }) => {
    // A definition with no nodes, and a title that reads as Kelta's own: the caption is still the View's.
    const empty = await callTool(request, admin, SHOW_VIEW, { definition: view([], {}), title: "Kelta" });
    expect(empty.isError, JSON.stringify(empty.structuredContent)).toBe(false);
    for (const result of [empty, await shown(request, "Kelta settings")]) {
      const fresh = await page.context().newPage();
      try {
        const { view: frame } = await host(fresh, request, { result });
        await expect(frame.getByTestId("mcp-view-title")).toBeVisible({ timeout: DRAWN_MS });
        const caption = frame.getByTestId("mcp-view-caption");
        await expect(caption).toHaveText(CAPTION);
        await expect(caption).toBeVisible();
        // Nothing the definition draws covers it: the caption is the element at its own centre.
        const onTop = await caption.evaluate((element) => {
          const box = element.getBoundingClientRect();
          const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
          return top !== null && (top === element || element.contains(top));
        });
        expect(onTop).toBe(true);
        // A refresh draws the definition again under the same caption.
        await frame.getByTestId("mcp-view-refresh").click();
        await expect(caption).toHaveText(CAPTION);
      } finally {
        await fresh.close();
      }
    }
  });

  test("a result that is not a Kelta view shows the error state", async ({ page, request }) => {
    // Another tool's result, as a host would forward it if it attached the View to the wrong call.
    const other = await callTool(request, admin, "list_records", { collection: sc().name });
    expect(other.isError, JSON.stringify(other.structuredContent)).toBe(false);
    const hosted = await host(page, request, { result: other });
    const { view: frame } = hosted;
    await expect(frame.getByTestId("mcp-view-not-a-view")).toHaveText(NOT_A_VIEW, { timeout: DRAWN_MS });
    await expect(frame.getByTestId("mcp-view-caption")).toHaveText(CAPTION);
    await expect(frame.getByTestId("mcp-view-title")).toHaveCount(0);
    expect(hosted.proxied).toEqual([]);
  });

  // R13, R23: the host keeps app-only and model-only tools apart.

  test("the test host refuses a View call to a tool without app visibility", async ({ page, request }) => {
    // kn-mcp lists no tool without "app" (a tool without `visibility` is ["model", "app"]), so the
    // host is told list_records is model-only, as a host may decide for itself.
    const hosted = await host(page, request, { result: await shown(request), visibility: { list_records: ["model"] } });
    await expect(hosted.view.getByTestId("mcp-view-title")).toBeVisible({ timeout: DRAWN_MS });
    const before = hosted.proxied.length;

    const refused = await hosted.viewRequest("tools/call", { name: "list_records", arguments: { collection: sc().name } });
    expect(refused.result).toBeUndefined();
    expect(refused.error).toMatchObject({ code: -32601 });
    const unknown = await hosted.viewRequest("tools/call", { name: "no_such_tool", arguments: {} });
    expect(unknown.error).toMatchObject({ code: -32601 });
    expect(hosted.refused).toEqual(["list_records", "no_such_tool"]);
    expect(hosted.proxied.length).toBe(before);

    // The app-only relay is proxied, with the test caller's token.
    const relayed = await hosted.viewRequest("tools/call", {
      name: VIEW_REQUEST,
      arguments: { method: "GET", path: `/api/${sc().name}`, query: [["page[size]", "1"]] },
    });
    expect(relayed.error).toBeUndefined();
    expect(relayed.result).toMatchObject({ isError: false, structuredContent: { status: 200 } });
    expect(hosted.proxied.slice(before)).toEqual([VIEW_REQUEST]);
    expect(hosted.failures).toEqual([]);
  });

  // R6a: the error state on a host where the core cannot load.

  test("when loadUiCore fails the View shows its error state", async ({ page, request }) => {
    const hosted = await host(page, request, { result: await shown(request), transform: breakWasm });
    const { view: frame } = hosted;
    await expect(frame.getByTestId("mcp-view-cannot-draw")).toHaveText(CANNOT_DRAW, { timeout: DRAWN_MS });
    await expect(frame.getByTestId("mcp-view-caption")).toHaveText(CAPTION);
    await expect(frame.getByTestId("mcp-view-title")).toHaveCount(0);
    // `view_open` is sent while the core compiles (kn-dev spec p8/37 R19a); no core, no other read.
    expect(hosted.proxied.filter((name) => name !== VIEW_OPEN)).toEqual([]);
  });

  // R23's second case: what Chromium does under the extension's default CSP, against R6a's baseline.

  test("under the default CSP the outcome is R6a's", async ({ browser, request }) => {
    const result = await shown(request);

    // Row 1: the default CSP refuses the WASM compile, so the View shows its error state.
    const refusing = await browser.newPage();
    try {
      const hosted = await host(refusing, request, { result, policy: DEFAULT_POLICY });
      await expect(hosted.view.getByTestId("mcp-view-cannot-draw")).toHaveText(CANNOT_DRAW, { timeout: DRAWN_MS });
      await expect(hosted.view.getByTestId("mcp-view-title")).toHaveCount(0);
      const violations = await hosted.violations();
      expect(
        violations.some((violation) => violation.directive.startsWith("script-src") && violation.blocked === "wasm-eval"),
        JSON.stringify(violations),
      ).toBe(true);
      expect(hosted.proxied.filter((name) => name !== VIEW_OPEN)).toEqual([]);
    } finally {
      await refusing.close();
    }

    // Row 2: the default plus 'wasm-unsafe-eval' compiles and instantiates the core.
    const allowing = await browser.newPage();
    try {
      const hosted = await host(allowing, request, { result, policy: DEFAULT_WASM_POLICY });
      await expect(hosted.view.getByTestId("mcp-view-title")).toHaveText("Scratch rows", { timeout: DRAWN_MS });
      await expect(hosted.view.getByTestId("mcp-view-cannot-draw")).toHaveCount(0);
      const violations = await hosted.violations();
      expect(violations.filter((violation) => violation.blocked === "wasm-eval"), JSON.stringify(violations)).toEqual([]);
    } finally {
      await allowing.close();
    }
  });
});

// Kn-dev spec p8/21 R1: a host that answers each size-changed with host-context-changed (its
// container's width and the new height) must not make the View open again: the height is the
// View's own doing, and the width stays in one size class.
test.describe("P8.21 the View opens once per material change", forSlice("p8/21"), () => {
  const SOURCES = 12;
  let scratch: Scratch | null = null;
  let installId = "";
  let saved: Record<string, unknown> = {};

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    saved = await settingsOf(request, admin, installId);
    // Each open is counted by its relays, so none comes through `view_open` (kn-dev spec p8/37).
    if (sliceBuilt("p8/37")) await setSettings(request, admin, installId, { ...saved, "max-view-open-reads": 0 });
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_view_load"), ["title"], false, { canRead: true, canCreate: true });
    const made = await call(request, admin, "POST", `/api/${scratch.name}`, {
      data: { type: scratch.name, attributes: { title: "only" } },
    });
    expect(made.status, show(made)).toBe(201);
  });

  test.afterAll(async ({ request }) => {
    await setSettings(request, admin, installId, saved);
    await dropScratch(request, admin, scratch);
  });

  test("a host that answers every size change with host-context-changed opens the View once", async ({
    page,
    request,
  }) => {
    expect(scratch).not.toBeNull();
    const name = (scratch as Scratch).name;
    const nodes: unknown[] = [];
    const sources: Record<string, unknown> = {};
    for (let n = 0; n < SOURCES; n += 1) {
      sources[`rows${n}`] = { kind: "query", collection: name, select: ["title"], sort: ["title"], pageSize: 5 + n };
      nodes.push({ ...table(`rows${n}`), id: `table${n}` });
    }
    const result = await callTool(request, admin, SHOW_VIEW, { definition: view(nodes, sources), title: "Twelve" });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    const hosted = await openView(page, request, admin, { result, echoSizeChanges: true });

    await expect(hosted.view.getByTestId("view-node-table11-table-row")).toHaveCount(1, { timeout: DRAWN_MS });
    // Ten seconds of a host echoing each resize: no further open, so no further read.
    await page.waitForTimeout(10_000);
    expect(hosted.seen.some((message) => message.method === "ui/notifications/size-changed")).toBe(true);
    expect(hosted.proxied.filter((tool) => tool === VIEW_REQUEST)).toHaveLength(SOURCES);
    expect(hosted.failures).toEqual([]);
  });
});
