// Kn-dev spec p8/37 §6 (R19a, R19b, C5): the view app's first open reads through one `view_open`
// call, drawn by p8/08's test host (support/mcp-view-host.ts); with `max-view-open-reads` 0 it
// draws through its relays as before.
import { expect, test, type APIRequestContext } from "@playwright/test";

import { admin, call, show, uniqueName } from "../support/api";
import {
  callTool,
  dropScratch,
  ensureLatest,
  scratchCollection,
  setSettings,
  settingsOf,
  toolsOf,
  type Scratch,
  type ToolResult,
} from "../support/mcp";
import { openView } from "../support/mcp-view-host";
import { forSlice } from "../support/slices";

const SOURCES = 12;
const DRAWN_MS = 60_000;

test.describe("P8.37 the view app's first open", forSlice("p8/37"), () => {
  test.describe.configure({ mode: "serial" });

  let scratch: Scratch | null = null;
  let installId = "";
  let saved: Record<string, unknown> = {};

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    saved = await settingsOf(request, admin, installId);
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_open"), ["title"], false, { canRead: true, canCreate: true });
    const made = await call(request, admin, "POST", `/api/${scratch.name}`, {
      data: { type: scratch.name, attributes: { title: "only" } },
    });
    expect(made.status, show(made)).toBe(201);
  });

  test.afterAll(async ({ request }) => {
    await setSettings(request, admin, installId, saved);
    await dropScratch(request, admin, scratch);
  });

  /** `show_view` of a view with `SOURCES` tables, each its own read. */
  async function twelve(request: APIRequestContext): Promise<ToolResult> {
    const name = (scratch as Scratch).name;
    const numbers = Array.from({ length: SOURCES }, (_, n) => n);
    const definition = {
      schemaVersion: 1,
      state: {},
      actions: {},
      sources: Object.fromEntries(
        numbers.map((n) => [`rows${n}`, { kind: "query", collection: name, select: ["title"], sort: ["title"], pageSize: 5 + n }]),
      ),
      nodes: numbers.map((n) => ({
        kind: "component",
        id: `table${n}`,
        type: "kn.data-table",
        componentVersion: "1.2.0",
        props: { source: `rows${n}`, columns: [{ label: "Title", path: ["attributes", "title"] }] },
        slots: {},
        events: {},
      })),
    };
    const result = await callTool(request, admin, "show_view", { definition, title: "Twelve" });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    return result;
  }

  test("a 12-source view draws with one view_open and no view_request", async ({ page, request }) => {
    // The longest wait, so a loaded runner's reads all come in the one call.
    await setSettings(request, admin, installId, { ...saved, "view-open-wait-ms": 10_000 });
    const hosted = await openView(page, request, admin, { result: await twelve(request) });
    for (let n = 0; n < SOURCES; n += 1) {
      await expect(hosted.view.getByTestId(`view-node-table${n}-table-row`)).toHaveCount(1, { timeout: DRAWN_MS });
    }
    expect(hosted.proxied).toEqual(["view_open"]);
    expect(hosted.failures).toEqual([]);
    // A refresh reads afresh, through the relay.
    await hosted.view.getByTestId("mcp-view-refresh").click();
    await expect.poll(() => hosted.proxied.filter((tool) => tool === "view_request").length, { timeout: DRAWN_MS }).toBe(SOURCES);
    expect(hosted.proxied.filter((tool) => tool === "view_open")).toHaveLength(1);
  });

  test("with max-view-open-reads 0 the view draws through relays", async ({ page, request }) => {
    await setSettings(request, admin, installId, { ...saved, "max-view-open-reads": 0 });
    expect((await toolsOf(request, admin)).map((tool) => tool.name)).not.toContain("view_open");
    const hosted = await openView(page, request, admin, { result: await twelve(request) });
    for (let n = 0; n < SOURCES; n += 1) {
      await expect(hosted.view.getByTestId(`view-node-table${n}-table-row`)).toHaveCount(1, { timeout: DRAWN_MS });
    }
    expect(hosted.proxied).toEqual(Array.from({ length: SOURCES }, () => "view_request"));
    expect(hosted.refused).toEqual([]);
    expect(hosted.failures).toEqual([]);
  });
});
