// Kn-dev spec p8/37 §6: kn-mcp's fast path over JSON-RPC. Narrow catalogs and the per-caller cache
// (R5, R5a, R8, R10, R11, R15): a call sees what the caller may use now, never another caller's
// names, and a lost grant leaves by its broadcast. `view_open` (R16, R16a, R18, R19c): the view
// app's first reads in one call, checked and admitted as `view_request`'s. The compact
// `describe_collection` (R20–R22). Kelta Next only; the browser cases are
// `mcp-fast-path-ui.spec.ts`. The cases run in order: some change grants and restore them.
import { expect, test, type APIRequestContext } from "@playwright/test";

import { admin, call, isRecord, member, need, resourceOf, show, uniqueName, until, type Client } from "../support/api";
import {
  callTool,
  documentOf,
  dropScratch,
  ensureLatest,
  expectToolError,
  grant,
  profileId,
  resultOf,
  rpc,
  scratchCollection,
  toolsOf,
  type Scratch,
  type ToolResult,
} from "../support/mcp";
import { forSlice } from "../support/slices";

const VIEW_OPEN = "view_open";
const TEXT = "The first reads of a Kelta view, for the view app.";
const VIEW_URI = "ui://kn-mcp/view";
/** R16a: the bound of an admin-written definition, over any `max-view-bytes`. */
const MAX_INPUT_BYTES = 262_144;

function view(sources: Record<string, unknown>, label = "Rows"): Record<string, unknown> {
  const nodes = Object.keys(sources).map((source) => ({
    kind: "component",
    id: `table-${source}`,
    type: "kn.data-table",
    componentVersion: "1.2.0",
    props: { source, label, columns: [{ label: "Title", path: ["attributes", "title"] }] },
    slots: {},
    events: {},
  }));
  return { schemaVersion: 1, state: {}, sources, actions: {}, nodes };
}

function query(collection: string): Record<string, unknown> {
  return { kind: "query", collection, select: ["title"], pageSize: 20 };
}

/** `view_open`'s input for `definition`. */
function opening(definition: unknown, origin = "agent"): Record<string, unknown> {
  return {
    definition,
    params: {},
    routes: [],
    origin,
    context: { now: new Date().toISOString(), timeZone: "UTC", locale: "en-US", sizeClass: "regular", weekStart: 1 },
  };
}

interface Answer {
  readonly path: string;
  readonly query: unknown;
  readonly status: number;
  readonly body: unknown;
}

/** The answers of a successful `view_open`. */
function answersOf(result: ToolResult): Answer[] {
  const opened = documentOf(result);
  expect(opened.contractVersion).toBe(1);
  expect(Array.isArray(opened.answers)).toBe(true);
  return opened.answers as Answer[];
}

function textOf(result: ToolResult): string {
  return result.content
    .filter(isRecord)
    .map((part) => String(part.text ?? ""))
    .join("\n");
}

/** The detail of a call refused because its collection is not in the tool's enum. */
async function refusal(request: APIRequestContext, client: Client, tool: string, collection: string): Promise<string> {
  const error = expectToolError(await callTool(request, client, tool, { collection }), 400, "INVALID_ARGUMENT");
  return String(error.detail ?? "").replaceAll(collection, "<name>");
}

test.describe("P8.37 kn-mcp fast path", forSlice("p8/37"), () => {
  test.describe.configure({ mode: "serial" });

  let open: Scratch | null = null;
  let closed: Scratch | null = null;
  let recordId = "";
  let standard = "";
  let readGrant: string | null = null;
  const others: string[] = [];

  const readable = (): Scratch => {
    expect(open).not.toBeNull();
    return open as Scratch;
  };
  const unreadable = (): Scratch => {
    expect(closed).not.toBeNull();
    return closed as Scratch;
  };

  async function grantRead(request: APIRequestContext): Promise<void> {
    readGrant = await grant(request, admin, "profile-object-permissions", {
      profileId: standard,
      collectionId: readable().id,
      canCreate: false,
      canRead: true,
      canEdit: false,
      canDelete: false,
    });
  }

  async function revokeRead(request: APIRequestContext): Promise<void> {
    const id = readGrant;
    readGrant = null;
    const gone = await call(request, admin, "DELETE", `/api/profile-object-permissions/${id}`);
    expect([200, 204], show(gone)).toContain(gone.status);
  }

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    open = await scratchCollection(request, admin, uniqueName("acc_mcp_fast"), ["title", "secret"], false, { canRead: true, canCreate: true });
    closed = await scratchCollection(request, admin, uniqueName("acc_mcp_shut"), ["title"], false, { canRead: true, canCreate: true });
    const made = await call(request, admin, "POST", `/api/${open.name}`, {
      data: { type: open.name, attributes: { title: "fast-row", secret: "hidden-value" } },
    });
    expect(made.status, show(made)).toBe(201);
    recordId = resourceOf(made).id;
    if (member === null) return;
    standard = await profileId(request, admin, "Standard User");
    await grantRead(request);
    others.push(
      `profile-field-permissions/${await grant(request, admin, "profile-field-permissions", {
        profileId: standard,
        fieldId: open.fieldIds.secret,
        visibility: "HIDDEN",
      })}`,
    );
  });

  test.afterAll(async ({ request }) => {
    if (readGrant !== null) await revokeRead(request);
    for (const row of others) await call(request, admin, "DELETE", `/api/${row}`);
    await dropScratch(request, admin, open);
    await dropScratch(request, admin, closed);
  });

  // R5, R5a, R8, R10, R11, R15: what a call sees.

  test("a collection the caller cannot use is refused with the same names", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    for (const tool of ["list_records", "describe_collection"]) {
      const hidden = await refusal(request, reader, tool, unreadable().name);
      // The same words, and the same names, as for a collection that does not exist.
      expect(hidden, tool).toBe(await refusal(request, reader, tool, "no_such_collection_here"));
    }
  });

  test("an unreadable collection is in no list and no error", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    const name = unreadable().name;
    const listed = documentOf(await callTool(request, reader, "list_collections", {}));
    expect(JSON.stringify(listed)).toContain(readable().name);
    expect(JSON.stringify(listed)).not.toContain(name);
    expect(JSON.stringify(await toolsOf(request, reader))).not.toContain(name);
    const resource = resultOf(await rpc(request, reader, "resources/read", { uri: "kn://collections" }));
    expect(JSON.stringify(resource)).not.toContain(name);
    expect(await refusal(request, reader, "list_records", "no_such_collection_here")).not.toContain(name);
  });

  test("two users in turn each see only their own collections", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    for (let turn = 0; turn < 3; turn += 1) {
      const mine = JSON.stringify(documentOf(await callTool(request, admin, "list_collections", {})));
      expect(mine).toContain(unreadable().name);
      const theirs = JSON.stringify(documentOf(await callTool(request, reader, "list_collections", {})));
      expect(theirs).toContain(readable().name);
      expect(theirs).not.toContain(unreadable().name);
    }
  });

  test("a new collection is usable by the next call without tools/list", async ({ request }) => {
    // The catalog is kept for this caller; the new name is not in it.
    documentOf(await callTool(request, admin, "list_records", { collection: readable().name }));
    const fresh = await scratchCollection(request, admin, uniqueName("acc_mcp_fresh"), ["title"], false, { canRead: true, canCreate: true });
    try {
      const made = documentOf(await callTool(request, admin, "create_record", { collection: fresh.name, attributes: { title: "one" } }));
      expect(isRecord(made.data)).toBe(true);
    } finally {
      await dropScratch(request, admin, fresh);
    }
  });

  test("a read revoked a moment ago returns no record", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    const name = readable().name;
    const before = documentOf(await callTool(request, reader, "list_records", { collection: name }));
    expect(JSON.stringify(before)).toContain(recordId);
    await revokeRead(request);
    try {
      // At once, and while the drop is on its way: core decides each call, whatever is kept.
      for (let turn = 0; turn < 5; turn += 1) {
        // Refused by core, by the enum, or as an unknown tool: this may be the caller's last collection.
        const listed = await rpc(request, reader, "tools/call", { name: "list_records", arguments: { collection: name } });
        expect("error" in listed || (isRecord(listed.result) && listed.result.isError === true), JSON.stringify(listed)).toBe(true);
        expect(JSON.stringify(listed)).not.toContain(recordId);
        const opened = await rpc(request, reader, "tools/call", { name: VIEW_OPEN, arguments: opening(view({ rows: query(name) })) });
        expect(JSON.stringify(opened)).not.toContain(recordId);
      }
    } finally {
      await grantRead(request);
    }
  });

  test("a revoked read leaves the enum after the broadcast", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    const name = readable().name;
    // Without a collection left the tool itself is unknown, a JSON-RPC error.
    const usable = async (): Promise<boolean> => {
      const answer = await rpc(request, reader, "tools/call", { name: "describe_collection", arguments: { collection: name } });
      return isRecord(answer.result) && answer.result.isError !== true;
    };
    expect(await until(usable, (seen) => seen, 15_000), "granted again").toBe(true);
    await revokeRead(request);
    try {
      expect(await until(usable, (seen) => !seen, 15_000), "the kept catalog was dropped").toBe(false);
      expect(JSON.stringify(await toolsOf(request, reader))).not.toContain(name);
    } finally {
      await grantRead(request);
      await until(usable, (seen) => seen, 15_000);
    }
  });

  // R16, R16a, R18, R19c: view_open.

  test("view_open is app-only", async ({ request }) => {
    const tools = await toolsOf(request, admin);
    const tool = tools.find((entry) => entry.name === VIEW_OPEN) as ({ _meta?: unknown } & (typeof tools)[number]) | undefined;
    expect(tool?._meta).toEqual({ ui: { resourceUri: VIEW_URI, visibility: ["app"] } });
    expect(tool?.annotations).toMatchObject({ readOnlyHint: true, openWorldHint: false });
    expect(JSON.stringify(tool?.inputSchema)).not.toContain('"$ref"');
  });

  test("view_open's text is the fixed sentence", async ({ request }) => {
    const result = await callTool(request, admin, VIEW_OPEN, opening(view({ rows: query(readable().name) })));
    const answers = answersOf(result);
    expect(answers.map((answer) => [answer.path, answer.status])).toEqual([[`/api/${readable().name}`, 200]]);
    expect(JSON.stringify(answers[0].body)).toContain(recordId);
    expect(result.structuredContent.complete).toBe(true);
    expect(textOf(result)).toBe(TEXT);
  });

  test("show_view and show_record hold no record data", async ({ request }) => {
    const definition = view({ rows: query(readable().name) });
    const shown = await callTool(request, admin, "show_view", { definition });
    documentOf(shown);
    expect(JSON.stringify(shown)).not.toContain(recordId);
    expect(JSON.stringify(shown)).not.toContain("fast-row");
    const record = await callTool(request, admin, "show_record", { collection: readable().name, id: recordId });
    documentOf(record);
    expect(JSON.stringify(record)).not.toContain("fast-row");
    expect(JSON.stringify(record)).not.toContain("hidden-value");
  });

  test("a bad definition is INVALID_ARGUMENT", async ({ request }) => {
    const name = readable().name;
    for (const definition of [
      view({ rows: query("no_such_collection_here") }),
      { ...view({ rows: query(name) }), nodes: [{ kind: "component", id: "x", type: "kn.no-such-block", componentVersion: "1.0.0", props: {}, slots: {}, events: {} }] },
      { ...view({ rows: query(name) }), actions: { save: { kind: "submitForm", nodeId: "table-rows" } } },
      {},
    ]) {
      expectToolError(await callTool(request, admin, VIEW_OPEN, opening(definition)), 400, "INVALID_ARGUMENT");
    }
    const extra = { ...opening(view({ rows: query(name) })), permissions: {} };
    expectToolError(await callTool(request, admin, VIEW_OPEN, extra), 400, "INVALID_ARGUMENT");
  });

  test("an oversized definition is refused for every origin", async ({ request }) => {
    const definition = view({ rows: query(readable().name) }, "x".repeat(MAX_INPUT_BYTES));
    for (const origin of ["agent", "saved", "record", "draft"]) {
      expectToolError(await callTool(request, admin, VIEW_OPEN, opening(definition, origin)), 400, "INVALID_ARGUMENT");
    }
  });

  test("a system collection source answers 403 and is not read", async ({ request }) => {
    // A model's view that names one is refused; a record block's own read of one is the relay's 403.
    const definition = view({ rows: query("ui-views") });
    expectToolError(await callTool(request, admin, VIEW_OPEN, opening(definition)), 400, "INVALID_ARGUMENT");
    const relayed = await callTool(request, admin, "view_request", { method: "GET", path: "/api/ui-views" });
    expectToolError(relayed, 403, "VIEW_REQUEST_REFUSED");
    // The default record page reads more than its own collection: each answer is the relay's own.
    const page = documentOf(await callTool(request, admin, "show_record", { collection: readable().name, id: recordId }));
    const input = { ...opening(page.definition, "record"), params: page.params, routes: page.routes };
    const opened = answersOf(await callTool(request, admin, VIEW_OPEN, input));
    expect(opened.map((answer) => answer.path)).toContain(`/api/${readable().name}/${recordId}`);
    // Its reads of a system collection are answered here, not left to the relay.
    expect(opened.filter((answer) => answer.status === 403).map((answer) => answer.path)).toContain("/api/collection-definitions/users");
    for (const { path, query, status, body } of opened) {
      const alone = await callTool(request, admin, "view_request", { method: "GET", path, query });
      if (alone.isError) {
        expectToolError(alone, 403, "VIEW_REQUEST_REFUSED");
        expect(status, path).toBe(403);
        expect(JSON.stringify(body)).toContain("VIEW_REQUEST_REFUSED");
      } else {
        expect(status, path).toBe(documentOf(alone).status);
      }
    }
  });

  // R20–R22: compact schemas.

  test("describe_collection is compact by default", async ({ request }) => {
    const collection = readable().name;
    const compact = documentOf(await callTool(request, admin, "describe_collection", { collection }));
    expect(Object.keys(compact).sort()).toEqual(["displayField", "displayName", "name", "operators", "relatedLists", "schema", "schemaHash"]);
    expect(compact.name).toBe(collection);
    expect(JSON.stringify(compact.schema)).not.toContain("x-kn-operators");
    const properties = (compact.schema as { properties: Record<string, unknown> }).properties;
    expect(Object.keys(properties)).toEqual(expect.arrayContaining(["title", "secret"]));
    expect(Object.keys(compact.operators as object).length).toBeGreaterThan(0);
    const full = documentOf(await callTool(request, admin, "describe_collection", { collection, detail: "full" }));
    expect(JSON.stringify(compact).length).toBeLessThan(JSON.stringify(full).length);
  });

  test("a hidden field is in neither form", async ({ request }) => {
    const reader = need(member, "MEMBER_TOKEN is required");
    for (const detail of [{}, { detail: "full" }]) {
      const described = documentOf(await callTool(request, reader, "describe_collection", { collection: readable().name, ...detail }));
      expect(JSON.stringify(described)).toContain('"title"');
      expect(JSON.stringify(described)).not.toContain('"secret"');
    }
  });

  test("detail full equals the platform's document", async ({ request }) => {
    const collection = readable().name;
    const full = documentOf(await callTool(request, admin, "describe_collection", { collection, detail: "full" }));
    const platform = await call(request, admin, "GET", `/api/collection-definitions/${collection}`);
    expect(platform.status, show(platform)).toBe(200);
    expect(full).toEqual(platform.body);
  });

  test("the collection resource is unchanged", async ({ request }) => {
    const collection = readable().name;
    const read = resultOf(await rpc(request, admin, "resources/read", { uri: `kn://collections/${collection}` }));
    const contents = (read.contents as Record<string, unknown>[])[0];
    const platform = await call(request, admin, "GET", `/api/collection-definitions/${collection}`);
    expect(contents.mimeType).toBe("application/json");
    expect(JSON.parse(String(contents.text))).toEqual(platform.body);
  });
});
