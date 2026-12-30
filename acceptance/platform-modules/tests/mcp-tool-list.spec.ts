/**
 * P8.41 a small MCP tool list (kn-dev specs/p8/41-mcp-small-tool-list.md §6, black-box): short
 * arguments and `describe_tool`, the byte budget, kn-mcp's user and admin addresses, and the 48 KB
 * result. Kelta Next only; every case skips until the stack has built p8/41 (support/slices.ts).
 *
 * As tenant A's admin on the user address unless a case says member or admin address (`onAdmin`).
 * `beforeAll` upgrades kn-mcp's install to the newest version and clears its settings, so the lists
 * are the ones an install gets by default; `afterAll` restores them. The member cases need
 * `MEMBER_TOKEN` (a Standard User). The `KN_MCP__ADMIN` cases move that member to a profile of
 * their own and back.
 */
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
} from "../support/api";
import {
  callTool,
  documentOf,
  dropScratch,
  endpoint,
  ensureLatest,
  expectToolError,
  grant,
  initializeParams,
  onAdmin,
  resultOf,
  rpc,
  rpcErrorOf,
  scratchCollection,
  send,
  setSettings,
  settingsOf,
  toolsOf,
  type McpClient,
  type Scratch,
  type Tool,
} from "../support/mcp";
import { forSlice } from "../support/slices";

const MEMBER_WAIT = "MEMBER_TOKEN is required";
const TOOL_BYTES = 6144;
const MODEL_BYTES = 49_152;

/** On both addresses (spec R15), less the app-only two and what a caller's data decides. */
const SHARED = [
  "list_collections",
  "describe_collection",
  "list_records",
  "get_record",
  "search",
  "get_me",
  "get_my_permissions",
  "show_view",
  "show_record",
  "describe_view_components",
  "describe_tool",
];
const CONFIG_TOOLS = [
  "list_config_types",
  "describe_config_type",
  "list_config_items",
  "get_config_item",
  "plan_config",
  "apply_config",
  "export_config",
  "seed_records",
];
const RECORD_WRITES = ["create_record", "update_record", "delete_record"];
/** The 15 tools of the caller's own rows, each a tool of its own (spec R22). */
const OWN = ["list_view", "menu", "setting_value"].flatMap((row) => [
  `list_own_${row}s`,
  `get_own_${row}`,
  `create_own_${row}`,
  `update_own_${row}`,
  `delete_own_${row}`,
]);

function names(tools: readonly Tool[]): string[] {
  return tools.map((tool) => tool.name);
}

function bytes(value: unknown): number {
  return Buffer.byteLength(JSON.stringify(value), "utf8");
}

/** `describe_tool`'s `{tool, argument?, schema}`. */
async function described(
  request: APIRequestContext,
  client: McpClient,
  args: Record<string, unknown>,
): Promise<{ schema: Record<string, unknown>; text: string }> {
  const answer = documentOf(await callTool(request, client, "describe_tool", args));
  expect(answer.tool).toBe(args.tool);
  expect(answer.argument).toBe(args.argument);
  expect(isRecord(answer.schema), JSON.stringify(answer).slice(0, 400)).toBe(true);
  return { schema: answer.schema as Record<string, unknown>, text: JSON.stringify(answer.schema) };
}

/** The HTTP status of `tools/list` for `client`, which a missing permission answers with 403. */
async function listStatus(request: APIRequestContext, client: McpClient): Promise<number> {
  return (await send(request, client, JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }))).status;
}

test.describe("P8.41 a small tool list", forSlice("p8/41"), () => {
  test.describe.configure({ mode: "serial" });

  let installId = "";
  let saved: Record<string, unknown> = {};
  let scratch: Scratch | null = null;

  const sc = (): Scratch => {
    expect(scratch, "beforeAll's collection").not.toBeNull();
    return scratch as Scratch;
  };

  test.beforeAll(async ({ request }) => {
    installId = await ensureLatest(request, admin);
    saved = await settingsOf(request, admin, installId);
    await setSettings(request, admin, installId, {});
    scratch = await scratchCollection(request, admin, uniqueName("acc_mcp_small"), ["title"], false, {
      canRead: true,
      canCreate: true,
      canEdit: true,
    });
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
    if (installId !== "") await setSettings(request, admin, installId, saved);
  });

  async function record(request: APIRequestContext, title: string): Promise<string> {
    const made = await call(request, admin, "POST", `/api/${sc().name}`, {
      data: { type: sc().name, attributes: { title } },
    });
    expect(made.status, show(made)).toBe(201);
    return resourceOf(made).id;
  }

  // -------------------------------------------------------------------------------------------
  // Short arguments and describe_tool (R1–R8, K1)
  // -------------------------------------------------------------------------------------------

  test("describe_tool gives preview_document's definition with $defs", async ({ request }) => {
    const client = onAdmin(admin);
    const listed = (await toolsOf(request, client)).find((tool) => tool.name === "preview_document");
    const attributes = (listed?.inputSchema.properties as Record<string, Record<string, unknown>>).attributes;
    const short = (attributes.properties as Record<string, Record<string, unknown>>).definition;
    expect(Object.keys(short).sort()).toEqual(["description", "type"]);
    expect(short.description).toContain(
      'describe_tool {"tool": "preview_document", "argument": "/attributes/definition"}',
    );

    const { schema, text } = await described(request, client, {
      tool: "preview_document",
      argument: "/attributes/definition",
    });
    expect(isRecord(schema.$defs), text.slice(0, 400)).toBe(true);
    expect(text).toContain('"$ref":"#/$defs/');
    for (const block of ["heading", "paragraph", "table"]) expect(text, block).toContain(`"${block}"`);
    expect(bytes(schema)).toBeLessThanOrEqual(MODEL_BYTES);
  });

  test("describe_tool narrows to one argument", async ({ request }) => {
    const client = onAdmin(admin);
    const whole = await described(request, client, { tool: "preview_document" });
    const body = await described(request, client, {
      tool: "preview_document",
      argument: "/attributes/definition/body",
    });
    expect(whole.text).toContain('"attributes"');
    expect(body.schema.type).toBe("array");
    expect(body.text.length).toBeLessThan(whole.text.length);
    const error = expectToolError(
      await callTool(request, client, "describe_tool", { tool: "preview_document", argument: "/attributes/nope" }),
      400,
      "INVALID_ARGUMENT",
    );
    expect(isRecord(error.source) && error.source.pointer).toBe("/argument");
    expect(String(error.detail)).toContain("definition");
  });

  test("a definition the contract refuses is refused before anything is sent", async ({ request }) => {
    // The columns of an own list view: a short argument, whose contract still holds (K1).
    const before = documentOf(await callTool(request, admin, "list_own_list_views", {}));
    const error = expectToolError(
      await callTool(request, admin, "create_own_list_view", {
        attributes: { name: "acc-small", displayName: "Small", columns: { title: true } },
        relationships: { collectionId: sc().id },
      }),
      400,
      "INVALID_ARGUMENT",
    );
    expect(isRecord(error.source) && String(error.source.pointer)).toMatch(/^\/attributes\/columns/);
    const after = documentOf(await callTool(request, admin, "list_own_list_views", {}));
    expect(after.data).toEqual(before.data);
  });

  test("a template with three mistakes answers three pointers", async ({ request }) => {
    const id = await record(request, "three mistakes");
    const refused = await callTool(request, onAdmin(admin), "preview_document", {
      attributes: {
        record: id,
        definition: {
          key: "small",
          label: "Small",
          collection: sc().name,
          body: [
            { type: "heading", level: 9, content: [{ type: "text", text: "A" }] },
            { type: "spacer" },
            { type: "divider", colour: "red" },
          ],
        },
      },
    });
    const first = expectToolError(refused, 400, "INVALID_ARGUMENT");
    const errors = (refused.structuredContent.errors as Record<string, unknown>[]).filter(isRecord);
    expect(errors.map((error) => (isRecord(error.source) ? error.source.pointer : undefined))).toEqual([
      "/attributes/definition/body/0/level",
      "/attributes/definition/body/1",
      "/attributes/definition/body/2",
    ]);
    expect(isRecord(first.meta) && first.meta.describe).toEqual({
      tool: "preview_document",
      argument: "/attributes/definition",
    });
  });

  // -------------------------------------------------------------------------------------------
  // The budget and the addresses (R10, R14–R17, R28)
  // -------------------------------------------------------------------------------------------

  test("no listed tool is over 6,144 bytes, on either address", async ({ request }) => {
    for (const client of [admin, onAdmin(admin)]) {
      const tools = await toolsOf(request, client);
      expect(tools.length, endpoint(client)).toBeGreaterThan(20);
      const over = tools.filter((tool) => bytes(tool) > TOOL_BYTES).map((tool) => `${tool.name}: ${bytes(tool)}`);
      expect(over, endpoint(client)).toEqual([]);
    }
  });

  test("the admin address answers initialize and tools/list", async ({ request }) => {
    const [user, setup] = [
      resultOf(await rpc(request, admin, "initialize", initializeParams())),
      resultOf(await rpc(request, onAdmin(admin), "initialize", initializeParams())),
    ];
    expect(user.serverInfo).toMatchObject({ name: "kn-mcp", title: "Kelta MCP" });
    expect(setup.serverInfo).toMatchObject({ name: "kn-mcp-admin", title: "Kelta MCP: workspace setup" });
    expect(setup.instructions).not.toEqual(user.instructions);
    const listed = names(await toolsOf(request, onAdmin(admin)));
    for (const name of SHARED) expect(listed, name).toContain(name);
  });

  test("the user address lists no setup tool", async ({ request }) => {
    const listed = names(await toolsOf(request, admin));
    for (const name of [...SHARED, ...RECORD_WRITES, ...OWN]) expect(listed, name).toContain(name);
    for (const name of [...CONFIG_TOOLS, "get_config_graph", "create_formula_check", "preview_document"])
      expect(listed, name).not.toContain(name);
    expect(listed.filter((name) => name.startsWith("draft_"))).toEqual([]);
  });

  test("apply_config on the user address is -32602, names the admin address and changes nothing", async ({ request }) => {
    const name = uniqueName("acc_small_pl");
    const items = [{ configType: "global-picklists", content: { name, values: [{ value: "low" }] } }];
    const planned = documentOf(await callTool(request, onAdmin(admin), "plan_config", { items }));
    const plan = isRecord(planned.data) && isRecord(planned.data.attributes) ? planned.data.attributes : {};
    const refused = await rpc(request, admin, "tools/call", {
      name: "apply_config",
      arguments: { items, planDigest: plan.digest, touchesAdministrators: false, allowDestructive: false },
    });
    const error = rpcErrorOf(refused);
    expect(error.code).toBe(-32602);
    expect(error.message).toContain(endpoint(onAdmin(admin)));
    expectToolError(
      await callTool(request, onAdmin(admin), "get_config_item", { type: "global-picklists", key: name }),
      404,
      "CONFIG_ITEM_NOT_FOUND",
    );
    // An unlisted name of no packaged tool says nothing of an address.
    const unknown = rpcErrorOf(await rpc(request, admin, "tools/call", { name: "no_such_tool", arguments: {} }));
    expect(unknown).toMatchObject({ code: -32602 });
    expect(unknown.message).not.toContain("/modules/");
  });

  test("list_records of profile-system-permissions is refused on the user address and answers on the admin one", async ({
    request,
  }) => {
    const args = { collection: "profile-system-permissions", page: { size: 1 } };
    const error = expectToolError(await callTool(request, admin, "list_records", args), 400, "INVALID_ARGUMENT");
    expect(isRecord(error.source) && error.source.pointer).toBe("/collection");
    const listed = documentOf(await callTool(request, onAdmin(admin), "list_records", args));
    expect(Array.isArray(listed.data) && listed.data.length, JSON.stringify(listed).slice(0, 400)).toBe(1);
  });

  // -------------------------------------------------------------------------------------------
  // Results (R18–R20)
  // -------------------------------------------------------------------------------------------

  test("a page of records over the bound is RESULT_TOO_LARGE and a smaller page answers", async ({ request }) => {
    for (let index = 0; index < 5; index += 1) await record(request, `${"y".repeat(12_000)}-${index}`);
    const page = (size: number) =>
      callTool(request, admin, "list_records", { collection: sc().name, sort: ["-createdAt"], page: { size } });
    const error = expectToolError(await page(5), 413, "RESULT_TOO_LARGE");
    expect(error.meta).toMatchObject({ maxBytes: MODEL_BYTES });
    expect(isRecord(error.meta) && Number(error.meta.bytes)).toBeGreaterThan(MODEL_BYTES);
    expect(String(error.detail)).toContain("page.size");
    const smaller = documentOf(await page(2));
    expect(Array.isArray(smaller.data) && smaller.data.length).toBe(2);
  });

  test("update_record of a long text answers done and the record is changed", async ({ request }) => {
    const id = await record(request, "short");
    const title = "z".repeat(60_000);
    const done = documentOf(
      await callTool(request, admin, "update_record", { collection: sc().name, id, attributes: { title } }),
    );
    expect(done.done).toMatchObject({ id });
    expect(done.omitted).toMatchObject({ maxBytes: MODEL_BYTES });
    const read = await call(request, admin, "GET", `/api/${sc().name}/${id}`);
    expect(read.status, show(read).slice(0, 400)).toBe(200);
    expect(resourceOf(read).attributes.title).toBe(title);
  });

  // -------------------------------------------------------------------------------------------
  // As a member
  // -------------------------------------------------------------------------------------------

  test.describe("as a member", () => {
    test("describe_tool gives create_own_list_view's filters", async ({ request }) => {
      const reader = need(member, MEMBER_WAIT);
      const { text } = await described(request, reader, {
        tool: "create_own_list_view",
        argument: "/attributes/filters",
      });
      for (const word of ["field", "op"]) expect(text, word).toContain(`"${word}"`);
    });

    test("describe_tool of list_flow_runs answers as for a name that does not exist", async ({ request }) => {
      const reader = need(member, MEMBER_WAIT);
      expect(names(await toolsOf(request, reader))).not.toContain("list_flow_runs");
      const answered: string[] = [];
      for (const tool of ["list_flow_runs", "no_such_tool"]) {
        const refused = await callTool(request, reader, "describe_tool", { tool });
        const error = expectToolError(refused, 400, "INVALID_ARGUMENT");
        expect(isRecord(error.source) && error.source.pointer).toBe("/tool");
        answered.push(JSON.stringify(refused.structuredContent).split(tool).join("<tool>"));
      }
      expect(answered[0]).toBe(answered[1]);
    });

    test("create_calendar_evaluation is listed", async ({ request }) => {
      expect(names(await toolsOf(request, need(member, MEMBER_WAIT)))).toContain("create_calendar_evaluation");
    });
  });

  // -------------------------------------------------------------------------------------------
  // The admin address (R14–R16, R25)
  // -------------------------------------------------------------------------------------------

  test.describe("admin address", () => {
    test("lists the config tools, the drafts and no record write", async ({ request }) => {
      const listed = names(await toolsOf(request, onAdmin(admin)));
      for (const name of [...CONFIG_TOOLS, "get_operation_plan", "draft_request_user_invitation"])
        expect(listed, name).toContain(name);
      for (const name of [...RECORD_WRITES, ...OWN, "run_flow", "submit_for_approval", "decide_approval_assignment"])
        expect(listed, name).not.toContain(name);
    });

    test("update_record is -32602", async ({ request }) => {
      const id = await record(request, "unchanged");
      const refused = await rpc(request, onAdmin(admin), "tools/call", {
        name: "update_record",
        arguments: { collection: sc().name, id, attributes: { title: "changed" } },
      });
      expect(rpcErrorOf(refused).code).toBe(-32602);
      const read = await call(request, admin, "GET", `/api/${sc().name}/${id}`);
      expect(resourceOf(read).attributes.title).toBe("unchanged");
    });

    test("as a member › is 403", async ({ request }) => {
      const reader = need(member, MEMBER_WAIT);
      expect(await listStatus(request, reader), "the member reaches the user address").toBe(200);
      expect(await listStatus(request, onAdmin(reader))).toBe(403);
    });

    test.describe("a profile with KN_MCP__ADMIN alone", () => {
      let userId = "";
      let home = "";
      let profile = "";

      async function moveTo(request: APIRequestContext, target: string): Promise<void> {
        const moved = await call(request, admin, "PATCH", `/api/users/${userId}`, {
          data: {
            type: "users",
            id: userId,
            attributes: {},
            relationships: { profileId: { data: { type: "profiles", id: target } } },
          },
        });
        expect(moved.status, show(moved)).toBe(200);
      }

      test.beforeAll(async ({ request }) => {
        const reader: Client = need(member, MEMBER_WAIT);
        const me = await call(request, reader, "GET", "/api/me");
        expect(me.status, show(me)).toBe(200);
        userId = resourceOf(me).id;
        const user = await call(request, admin, "GET", `/api/users/${userId}`);
        expect(user.status, show(user)).toBe(200);
        const linked = resourceOf(user).relationships?.profileId?.data;
        expect(isRecord(linked), show(user)).toBe(true);
        home = String((linked as Record<string, unknown>).id);
        const made = await call(request, admin, "POST", "/api/profiles", {
          data: { type: "profiles", attributes: { name: uniqueName("acc-mcp-admin-only"), description: "p8/41 acceptance" } },
        });
        expect(made.status, show(made)).toBe(201);
        profile = resourceOf(made).id;
        for (const permissionName of ["API_ACCESS", "KN_MCP__ADMIN"])
          await grant(request, admin, "profile-system-permissions", { profileId: profile, permissionName });
        await grant(request, admin, "profile-object-permissions", {
          profileId: profile,
          collectionId: sc().id,
          canCreate: false,
          canRead: true,
          canEdit: false,
          canDelete: false,
        });
        await moveTo(request, profile);
      });

      test.afterAll(async ({ request }) => {
        if (home !== "") {
          await moveTo(request, home);
          await until(() => listStatus(request, need(member, MEMBER_WAIT)), (status) => status === 200, 30_000);
        }
        if (profile !== "") await call(request, admin, "DELETE", `/api/profiles/${profile}`);
      });

      test("gets the shared tools and no config tool", async ({ request }) => {
        const setup = onAdmin(need(member, MEMBER_WAIT));
        expect(await until(() => listStatus(request, setup), (status) => status === 200, 30_000)).toBe(200);
        const listed = await until(
          async () => names(await toolsOf(request, setup)),
          (tools) => tools.includes("list_records"),
          30_000,
        );
        for (const name of SHARED) expect(listed, name).toContain(name);
        for (const name of CONFIG_TOOLS) expect(listed, name).not.toContain(name);
        expect(listed.filter((name) => name.startsWith("draft_"))).toEqual([]);
      });

      test("and is 403 on the user address", async ({ request }) => {
        const reader = need(member, MEMBER_WAIT);
        expect(await until(() => listStatus(request, reader), (status) => status === 403, 30_000)).toBe(403);
      });
    });
  });

  // -------------------------------------------------------------------------------------------
  // The consent of the upgrade (R14, R32)
  // -------------------------------------------------------------------------------------------

  test("the install's grants hold KN_MCP__ADMIN for System Administrator only", async ({ request }) => {
    const rows = await call(
      request,
      admin,
      "GET",
      "/api/profile-system-permissions?filter%5BpermissionName%5D=KN_MCP__ADMIN&include=profileId&page%5Bsize%5D=100",
    );
    expect(rows.status, show(rows)).toBe(200);
    const included = Array.isArray(rows.body.included) ? rows.body.included.filter(isRecord) : [];
    const packaged = included.filter((row) => isRecord(row.attributes) && row.attributes.isSystem === true);
    expect(packaged.map((row) => (row.attributes as Record<string, unknown>).name)).toEqual(["System Administrator"]);
    expect(resourcesOf(rows).length).toBeGreaterThan(0);
  });
});
