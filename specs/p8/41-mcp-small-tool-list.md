# P8.41 — A small MCP tool list: a user and an admin address, short schemas, a byte budget and results a model can read (security)

> **Status:** 🟡 Built (2026-12-30), waiting for Craig's review; §9 has the measurements, the agent
> evaluation and what the build settled. Craig chose the two addresses (R14) and the 48 KB result limit
> (R18) on 2026-12-30; no question is open. **Security slice**: it touches kn-mcp's crates, `kn-protocol/modules/kn-mcp/`,
> `kn-protocol/schemas/agent/`, `kn-protocol/generated/agent-tools.json`, kn-core's resource read, and
> the CLI and shell files that carry a person's token to kn-mcp, so Craig reviews this spec and the code
> PR waits for that review (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, `kn-protocol/`, `kn-sdk-rust/`, `kn-core/`,
> `kn-cli/`, `kn-shell/`, `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session
> **Reference:** today's Kelta serves a user and an admin MCP server per tenant (p5/14 §4 has the
> evidence). Every claim about kn-dev was checked at `e49a5b55f`. Amends Phase 5's design call 8
> (p5/README), p4/06 C1, p5/14 C6, C7, C11 and C13, p5/15 C2, C4 and C13, p5/22 C7, C12, C13 and C16,
> p8/05 C2, C3, C5 and C7, p8/06 R6 and R17, p8/07 C11, C12 and C18, p8/08 R2 and p8/17 R19.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "KB" is 1,000 bytes. A
token count here is bytes divided by 4: an estimate, never a measurement.

## 0. Why now

An MCP client reads `tools/list` before it does anything, and many clients put all of it in the
model's context. Measured on 2026-12-30 by serializing the real assembled list, config tools
included, for a caller who holds every gate, in a tenant of 134 collections and 67 config types, with
no module actions:

| List | Tools | Bytes | Tokens, about |
|---|---|---|---|
| **An install at its defaults** | **127** | **2,245 KB** | **561,000** |
| The same with nothing cut by `max-operation-tools` | 172 | 2,288 KB | 572,000 |
| A member who holds no system permission | 63 | 614 KB | 153,000 |

Eight tools are 93% of the default list:

| Tool | Bytes | Of which one argument |
|---|---|---|
| `preview_document` | 1,475,828 | `attributes.definition`: 1,473,885 |
| `show_view` | 240,338 | `definition`: 238,296 |
| `show_record` | 238,857 | `definition` |
| `preview_form_template` | 49,959 | `attributes.definition`: 48,561 |
| `create_own_list_view`, `update_own_list_view` | 18,948 and 19,022 | `columnDisplay`, `filters`, `modeConfig` |
| `create_own_menu`, `update_own_menu` | 17,928 and 18,024 | `attributes.items`: 15,459 |
| The other 119 tools together | 166,189 | |

What the numbers say:

1. **The cause is copying, not the number of tools.** `schema_deref.rs` `inline` copies every `$ref`'s
   target at each use. `document-template.v1` is 22 KB in kn-protocol; it nests blocks in blocks, so its
   inlined copy is 1.5 MB.
2. **A client that loads tools on demand is not safe either.** It avoids the list, but it loads a tool
   whole when the model picks it: `preview_document` alone is about 369,000 tokens.
3. **The budget test counts tools, never bytes** (p8/05 C7, `admin_catalog_fits_the_budget`), and its
   fixture has no config tool. Nothing failed as the list grew.
4. **The default list is cut in the wrong place.** With `admin` on, `max-operation-tools` (100) keeps all
   29 `draft_` tools and drops 45 `admin` tools after them by name. `get_operation_plan` is one of the
   45, and every draft's description tells the agent to call it.
5. **A result may be as large as a list.** `max-result-bytes` is 1 MiB, about 260,000 tokens.

### What clients do (checked 2026-12-30)

| Client | Loads tool definitions | Source |
|---|---|---|
| Claude Code | On demand by default. All up front on models before Claude Opus 4, Sonnet 4 and Haiku 4.5, on some hosting, or when the person turns it off | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| claude.ai, Claude Desktop and mobile | A "Tool access" choice per conversation: Auto (default), On demand, Always available | [Tool access](https://support.claude.com/en/articles/13730515-manage-claude-s-tool-access) |
| An app on the Claude API | Up front, unless the app sets `defer_loading` | [Tool search tool](https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool) |
| An app on the OpenAI Responses API | Up front, unless the app sets `defer_loading` (`gpt-5.4` and later) | [Tool search](https://developers.openai.com/api/docs/guides/tools-tool-search) |
| Cursor | Names only; the agent looks up the rest | [Dynamic context discovery](https://cursor.com/blog/dynamic-context-discovery) |
| VS Code | An experimental setting groups tools; one harness refuses more than 128 tools in a request | [VS Code tools](https://code.visualstudio.com/docs/agents/run/tools) |
| Gemini CLI | Registers every tool at startup; its page names no deferral | [Gemini CLI MCP](https://geminicli.com/docs/tools/mcp-server/) |
| Codex | **Not verified**: its page does not say | [Codex MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) |

So both kinds of client exist. Search on demand is a client's job in MCP's own guide
([client best practices](https://modelcontextprotocol.io/docs/2026-07-28/develop/clients/client-best-practices)),
which suggests loading everything only while the definitions stay under 1–5% of the context window.

**What this slice does.** One list of 2,245 KB becomes two, on two addresses that a person connects to
separately:

| List | Tools | Bytes, about | Tokens, about |
|---|---|---|---|
| User address, a member | 61 | 76 KB | 19,000 |
| User address, a caller with every gate | 73 | 89 KB | 22,000 |
| Admin address, a caller with every gate | 113 | 136 KB | 34,000 |

No tool is over 6 KB. Every call is still checked against the whole contract.

## 1. Scope

Inventory rows, each amended: `mcp.operation-tools`, `mcp.view-app`, `mcp.admin-read`,
`mcp.admin-package-tools`, `mcp.user-record-tools`.

kn-mcp lists a short form of any schema that is too large, and a new tool, `describe_tool`, gives the
whole one. CI holds each tool and each list to a number of bytes. Tool texts lose their repeats.
Setup and security administration move to an address of their own. A result the model reads gets its
own, smaller limit. No gate suite moves.

Not in this slice: the reporting tools (specs/p11), which already take a plain object and describe it
themselves (R9 says how the two fit).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A call's arguments are checked against the whole contract before anything is sent, with the caller's enums. A short listing never makes a call looser. | p5/14 C13; `tools.rs` `problems` |
| K2 | The gates, toolsets, claims and tree rules decide which tools are listed, as today. The address (R14) only takes tools away. | p8/05 C4, C6, C7; p9/06 R54 |
| K3 | A listed schema holds no `$ref` and no top-level combinator. | p5/15 C4; p8/05 C3 |
| K4 | The list depends on the address, the caller's authority, the install and the tenant's data only: never on the client, the connection or an earlier call. Its order is fixed. MCP 2026-07-28 requires the first and recommends the second. Two addresses are two servers to a client, each with its own list. | [MCP tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools); p5/14 C9 |
| K5 | A plan-tier operation has only its draft tool. A draft changes nothing until a person approves it, and says so where the model reads it. | p8/06 R17 |
| K6 | A view's relays, `view_open` and files keep today's `max-result-bytes`. | p8/08 R15; p8/37 R19; p8/05 C5 |

## 3. Deliberate changes

### Short schemas

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R1 | **A tool's entry in `tools/list` is at most `max-listed-tool-bytes`** (new install setting, 2048–65536, default 6144). The entry is the whole tool object as compact JSON in UTF-8. When it is larger, kn-mcp replaces its largest arguments with short ones (R2), largest first, ties by pointer, until it fits. The arguments that can be replaced are the input's properties and, for a generated tool with a body, the properties of `attributes` in place of `attributes` itself. An argument is replaced only when its short form is smaller. The rule applies to every tool: hand-written, generated, draft and module action. It runs after p8/37 R23. | yes | No list of "large tools" to keep by hand: a contract that grows is handled the day it grows. D1 has the choice against `$defs` |
| R2 | **The short form** keeps the argument's `type` when it has one, and whether it is required. Its `description` is, in this order: the argument's own description (at most 300 characters), its member names or the number of its enum's values (at most 200 characters), and one fixed sentence: ``Read its schema with describe_tool {"tool": "<name>", "argument": "<pointer>"} before you write it.`` It holds nothing else. | yes | The type stops a model from sending the object as a string. The member names keep the tool findable: a client's tool search reads argument names and descriptions |
| R3 | **`describe_tool {tool, argument?}`** (new, hand-written, `readOnlyHint: true`, `openWorldHint: false`, last of the hand-written tools before p5/16's). It answers `{tool, argument?, schema}`. `schema` is the schema a call of that tool is checked against, for this caller, enums included: JSON Schema 2020-12, each shared definition once under `$defs`, each recursion a real `$ref`. `argument` is a JSON pointer below the arguments (`/attributes/definition/body`); the answer is then that part with the `$defs` it reaches. It works for every tool in the caller's list, short or not, and is itself always listed. | yes | One way to read any large argument. A member has no other: `describe_config_type` needs `VIEW_SETUP`. As a result, `$ref` is only text a model reads, so no client has to resolve it |
| R4 | It describes the tools of its own address. A `tool` that is not in the caller's list, and a name that does not exist, are the same `INVALID_ARGUMENT` at `/tool`. An `argument` that names nothing is `INVALID_ARGUMENT` at `/argument`, with the names one level up. `describe_tool` sends no platform request beyond the catalog parts of R5. Below the root it is admitted and describes only the tools listed there. | yes | It must not say that a tool exists which the caller cannot have |
| R5 | `parts::needs` gives `describe_tool` the parts `tools/list` reads, from the cache (p8/37 R8 stays about `tools/list` alone). `tree::operations_of` gives it no operation. | no | Both tables fail closed for a tool they do not name |
| R6 | **The checked schema keeps its references.** kn-mcp no longer inlines a contract to check a call. It checks against the `$defs` form, compiled once per process; a caller's enums are checked beside it. Every document today's inlined copy refuses is still refused. One thing gets stricter: today a recursive reference becomes "any value" (`open_cycles`), so a wrong block inside a nested block passes kn-mcp and is refused by the platform; now kn-mcp refuses it, at its pointer. | only for a wrong nested value | Today a `preview_document` call compiles a 1.5 MB schema each time |
| R7 | **`tools/list` builds no inlined copy of a large schema**, per request or per process. The short entry of a generated tool is computed once per process and limit, then given the caller's enums. | no | p8/21: kn-mcp was OOM-killed twice. The list is also 2.2 MB on the wire today |
| R8 | **A refused argument says enough to fix it.** Every check of a call answers one error per problem, at most 20, each `INVALID_ARGUMENT` with its pointer, and at most 8 KB in all. Where a union's members differ by one constant member (a block's `type`), the errors are those of the member the value names; when it names none, one error lists the allowed values. When a problem lies under a short argument, the first error carries `meta.describe: {tool, argument}`. | yes | Today only the first problem is answered, and a wrong block says only that no variant matched. A model that wrote from a short schema needs the pointers to correct itself in one more call |
| R9 | A contract may already be short: an argument that is a plain object, with its own describing tool named in its description, is left as it is. | no | specs/p11 does this with `describe_report_format` (p11/01 R47, R47a), so `describe_tool` adds nothing there. D5 says why the other large tools do not |

### The byte budget

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R10 | **CI measures the lists a client gets.** The assembly of `transport.rs` `list_tools` becomes one function of the address and the catalog parts, used by the server and by the test `tools_list_fits_the_byte_budget`. The fixture is a caller with every gate, 60 collections (the most p8/37 R23 still lists by name), every config type of `system-collection-agents.json` readable and writable, 50 saved views with full descriptions, and one flow. It fails when:<br>• any tool is over **6,144 bytes** at the default setting;<br>• the user list is over **110,000 bytes**;<br>• the user list of a caller without system permissions is over **96,000 bytes**;<br>• the admin list is over **152,000 bytes**.<br>A failure names the ten largest tools. Once the toolset `reports` of specs/p11 exists, both user numbers are 20,000 higher, its own bound (p11/01 R47a), whichever slice is built first. Any other slice that needs more raises the number in its spec. | no | The number that matters is in the test. Expected today: about 105, 91 and 144 KB. 60 collections cost the user list about 13 KB more than §0's 134, whose names are not listed |
| R11 | The count test stays, on the same fixture with 50 action tools, and holds **each address to 140**, p8/05 C7's number. | no | The user list is 73 today; 50 action tools and the eight tools of specs/p11 make 131. The admin list is 113. The 141 that p11/03 R9 allows is no longer needed |
| R12 | A histogram `kn.mcp.tools_list.bytes`, without labels, records each answered list. | no | Actions, flows and views are a tenant's own data: CI cannot see their size |

### Shorter texts

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R13 | **What a generated tool says of its operation is at most 500 characters.**<br>• `x-kn-agent` gains `about` (1–500 characters): what the operation does for an agent, what it changes and what cannot be undone, in place of the OpenAPI summary and description. The lint requires it when those two together are longer, and refuses the words of our own documents in it (`kn-dev`, `spec p…`, a Rust type). 40 of the 154 generated tools need one, and 47 name a spec or a Rust type today. kn-mcp's own sentences below come on top of the 500. The cut at 1,000 characters goes.<br>• "Reads only." goes: `readOnlyHint` says it. **"Changes data as you." stays** on every direct write.<br>• A draft starts with one sentence: **"Drafts this change for your person to approve: nothing changes until they do."** It replaces 280 characters repeated 29 times. The approval command is already in each draft's result, and the packaged instructions and `kn://docs/administration` keep the whole procedure.<br>• `show_view` describes saved views in at most 2,000 bytes, in core's order; the `view` enum still names all of them.<br>• The packaged instructions stay under 4,096 characters, and name `describe_tool`. | yes | A model may see one draft tool alone, so each keeps the safety sentence itself. Eight texts are cut at 1,000 characters today, some in mid-sentence. Claude Code cuts a description and the instructions at 4,096 characters, and 50 saved views pass that |

### Two addresses

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R14 | **kn-mcp has two addresses** (Craig, 2026-12-30), two routes of the one module and install:<br>• **user**: `/{slug}/modules/kn-mcp`, today's route `mcp`, with the permission `KN_MCP__USE`;<br>• **admin**: `/{slug}/modules/kn-mcp/admin`, a new route `mcp-admin` (path `/admin`), with a new permission `KN_MCP__ADMIN`.<br>Everything else of the new route equals `mcp`: methods, kind, `actsFor`, `oauthResource`, headers, limits, tree scope. The protocol, the settings, the catalog cache and the in-flight bounds are shared; a caller's calls on both addresses count together. | yes | Everyday work never loads the setup tools, and nobody needs a setting to say so: the address is the choice. D6 has the choice against one address |
| R15 | **Each tool belongs to an address.**<br>• A toolset says which in `toolsets.json`, a new required member `server`: `config`, `checks` and `admin` are `admin`'s; `records`, `approvals`, `flows`, `documents`, `me`, `files`, `metrics` and later `reports` are `user`'s. `create_calendar_evaluation` moves from `checks` to `records`, since members use it.<br>• The hand-written tools have one closed table in kn-mcp. The eight config tools are `admin`'s. The record writes, the flow and approval tools and the module actions are `user`'s.<br>• **On both:** `list_collections`, `describe_collection`, `list_records`, `get_record`, `search`, `get_me`, `get_my_permissions`, `show_view`, `show_record`, `view_request`, `view_open`, `describe_view_components` and `describe_tool`.<br>A tool that no row names is on neither, and a unit test fails. | yes | One place per tool, as data where the tool is data. The shared ones are 15 KB: an admin's agent must read a collection before it changes one, and show the view it wrote |
| R16 | **The address is a limit, not only a list.** A `tools/call`, a `describe_tool` and a view's relay (`view_request`, `view_open`) for a tool that is not on the called address are refused before any platform request. When the name is a packaged tool of the other address, the `-32602` says so, in the same words for every caller. | yes | An agent on the user address that reads a hostile record cannot change setup or draft a security change, even when its person is an admin. The words are the same for everyone, so they do not tell what a caller may do |
| R17 | **What the read tools reach.** On the user address, the read tools' `collection` names system collections only when their generated row (`system-collection-agents.json`) has `kind: data` or no `readPermission`. The admin address names every one the caller may read, as today. | yes | Configuration and logs are the admin address's. Kind `data` keeps what daily work needs, such as finding the person to assign a record to |
| R25 | **`KN_MCP__ADMIN`** ("Use the admin MCP server": "Connect AI agents that change this workspace's setup as you."), `setupGrade: false`, granted by the package to System Administrator only. It does not include `KN_MCP__USE`, nor the reverse. It opens no tool by itself: every gate still applies. | yes | The package may grant only a permission of its own that is not `setupGrade` (p5/14 C7). An admin grants it to another profile like any permission |
| R26 | **Signing in is per address.** Each is its own OAuth resource (p8/07 C2), so a token for one is `401` at the other, and a person approves each. A personal access token is not tied to an address: it works where its person's permission does. | yes | p8/07 as it is. No change in kn-edge or kn-identity |
| R27 | **The consent page says which address it is for.** A module route with `oauthResource` may have a `title` (1–80 characters, refused on any other route). Core's resource read (p8/07 C11) then answers `<module title>: <route title>` (the module's title is cut so that both fit its 200 characters), so the page reads "Act as you through Kelta MCP: workspace setup in …". The derived edge route does not carry it. Only `mcp-admin` has one. | yes | Without it both pages say "Kelta MCP", and a person cannot see that they are approving setup access. The module's own title stays in front, so a route cannot pose as something else |
| R28 | **Each address introduces itself.** `serverInfo` is `kn-mcp` "Kelta MCP" and `kn-mcp-admin` "Kelta MCP: workspace setup". Each has its own packaged instructions, which name the other address for the other kind of work. An install's `instructions` setting replaces the user address's only. `resources/list` and the templates follow the address: a guide's entry in `docs/agents/index.json` lists its addresses, and `kn://config-types/{type}` is the admin address's. | yes | A second 1,000-character setting would not fit the signed settings' bound. An agent on the wrong address must be able to tell its person where to go |
| R29 | **The CLI and the shell offer both.** `kelta mcp serve --admin` and `kelta mcp install <client> --admin` use the admin address; the entry's default name gets `-admin`, so both can be installed. The two addresses are the only ones the CLI sends a session to, and no value from outside picks a URL. The created-token dialog adds a choice of address when the person holds both permissions; with one permission it shows that one. | yes | p5/22 C7 fixed one target for a token; it is now one of two fixed ones |
| R30 | `operation-toolsets` keeps every toolset on by default. **The defaults never cut a list:** `max-operation-tools` counts per address, its default becomes 200, and a unit test fails when an address's generated tools pass it (93 on the admin address today). | yes | Today the default cuts 45 admin tools, `get_operation_plan` among them |
| R31 | When the platform answers `OPERATION_NEEDS_APPROVAL` on the user address, the error names the operation and says that it is drafted at the admin address. It names no tool. | yes | p8/06 R17 names a tool the agent would not find there |
| R32 | **No bridge for older installs.** The split holds for every install the new binary serves. An install on an older version has no admin route until its admin upgrades, and its plan shows the new route as a consent widening. | yes | Kelta Next is not in production. Serving setup tools on the user address until each upgrade would undo R16 |

### Results

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R18 | **`max-model-result-bytes`** (new install setting, 16384–4194304, default 49152; Craig, 2026-12-30) bounds a result the model reads, measured as the JSON of `structuredContent`, which the text item repeats. The smaller of it and `max-result-bytes` holds. `max-result-bytes` alone still bounds: app-only tools (`view_request`, `view_open`), files, `show_view` and `show_record`, and the results a person must see whole (`plan_config`, `apply_config`, the drafts, `get_operation_plan`). `resources/read` does not change. | yes | 49,152 bytes is about 12,000 to 16,000 tokens. Claude Code moves a text result over 50,000 characters into a file and warns at 10,000 tokens |
| R19 | **Too large is an answer to act on.** A read over the bound is `RESULT_TOO_LARGE` with `meta: {bytes, maxBytes}`, and its detail names only arguments that tool has (`fields`, `page.size`, `filter`, `keys`, `roots`). A tool with none of them is bounded by `max-result-bytes` instead; a unit test holds the closed list of those tools. | yes | Today's hint names `fields` and `page.size` for 33 generated reads that take neither |
| R20 | **A write that succeeded is never an error.** When its result is over the bound, the answer is `{done: {operation, id?}, omitted: {bytes, maxBytes}}`, not an error. | yes | An agent that reads an error sends the write again |
| R21 | `list_collections` takes `search` (1–100 characters, matched without case in the name or display name). Over the bound it answers `name`, `displayName` and `system` only, with `shortened: true`; if that is still too large, R19 applies and names `search`. The index of `describe_view_components` does the same: over the bound each block is `key`, `version`, `displayName`, `viewApp`, `setup` and, unless it is a setup block, `description`; then R19 names `keys`. | yes | Neither has a page. A tenant of 500 collections would pass the bound, and a new tenant's 226 blocks already do (77 KB): an agent that cannot list the blocks cannot know which `keys` to ask for |

### Not changed, by decision

| # | Decision | Why |
|---|---|---|
| R22 | **The 15 `*_own_*` tools stay separate.** | They are 79 KB because four of them carry a large schema. R1 brings all 15 to about 20 KB. Folding them into three tools with an `operation` argument would save a few KB more, and would lose the hint that tells a read from a delete, which a client uses to ask the person first. p8/05 D1 stands |
| R23 | **No tool declares `outputSchema` in this slice.** One may be added when its answer has a fixed shape of its own (not a JSON:API document), the schema is at most 1 KB, and the PR shows a client that uses it. It counts in R1 and R10, and R1 never shortens it. | MCP makes a declared schema binding on every answer. Our answers are mostly JSON:API documents whose attributes are the tenant's fields, so a schema would say little. The gain is for clients that call tools from code, which can use a generic type meanwhile. The report tools are the first candidates |
| R24 | **No server-side search tool.** | See D3 |

### Design calls

- **D1. Short forms, not local `$defs`.** Both cure the copying:

  | | The eight largest tools together | Works without `$ref` support | The model sees the whole schema |
  |---|---|---|---|
  | Today | 2,079 KB | yes | yes |
  | `$defs` | about 152 KB | no | yes |
  | **Short (R1)** | **about 23 KB** | **yes** | on request |

  `$defs` would still more than double the list, for tools most sessions never call. Support is not
  general either. Anthropic's managed agents
  [refuse `$ref` anywhere](https://platform.claude.com/docs/en/managed-agents/self-hosted-sandboxes-custom-tools)
  in a wrapped MCP tool's schema and tell the author to inline it. Support in the
  other clients of §0 was not verified. MCP itself forbids only fetching a `$ref` from the network
  ([base protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic)). The price
  of the short form is one more call before the first write of one of these tools. R8 keeps a wrong
  first guess to one more.
- **D2. By size, not by a tag.** A `shallow` mark in `x-kn-agent` would be a second place to keep right,
  and could not cover a module's own actions. The budget would only report a forgotten mark.
- **D3. Search belongs to the client.** MCP's guide gives it to the host, and most clients of §0 already
  have it. The list may not change after a call (K4), so a search tool here would need a second,
  generic `call_tool`. The host would then show one tool for every read, write and delete: no hints, no
  approval per tool, and one name in its logs. A client that loads everything gets a small list for the
  address it is on.
- **D4. 6 KB, not 8.** At 8,192 bytes the two list-view tools keep 7 KB each, and the list is 5 KB
  larger. Nothing else changes.
- **D5. Not a plain object in each contract, as specs/p11 has.** That fits a new format whose one
  checker lives in the platform and which has its own describing tool. `preview_document`, the form
  preview, the list views and the menus have typed requests in kn-protocol, which other clients and
  the generated types use. Loosening those contracts for kn-mcp's list would cost them the types, and
  each would need its own describing tool. R1 shortens only what kn-mcp lists.
- **D6. Two addresses of one module.** Phase 5's design call 8 merged today's two servers because tools
  follow the caller's permissions. That still holds, but an admin's permissions say what they may do,
  not what this conversation is for. The alternatives:
  - *One address with the `admin` toolset off by default* (this spec's first draft): a setting for the
    whole workspace. Once on, every admin's everyday agent has the setup tools again.
  - *Two modules*: separate consent for each at install, but two installs, two versions and two service
    principals to run. The gain is small, since the token that acts for the person never leaves the
    server.

  **What the split does not do:** both addresses act through the one install, with the grants its admin
  approved for the module. Core sees the same delegated token from either, so kn-mcp holds the line of
  R16, not core. Core still decides every call by the person's own permissions.

  **What it costs:** a person who does both kinds of work connects twice. One who writes a flow at the
  admin address runs it from the user address.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Vendor marks in `_meta` (`anthropic/alwaysLoad`, `anthropic/maxResultSizeChars`) | One client's own switches. R18 stays under its limit without them | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| A third address, or one per toolset | Two match the two kinds of work; an install drops toolsets with `operation-toolsets` | p8/05 C7 |
| Pages of `tools/list` | A client reads every page, so nothing is saved | [MCP tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) |
| Example calls in the list | They would cost what R1 saves. `kn://docs/views` has checked examples | p8/17 R6 |

## 5. Open questions

None is open.

- **Q1. Should `admin` be off until an install turns it on?** *Closed 2026-12-30:* Craig chose a
  separate admin address instead (R14–R17, R25–R32).
- **Q2. Is 48 KB right for one result the model reads?** (R18) *Closed 2026-12-30:* yes. It fits the
  clients checked. A longer page of records or a whole export needs a second, narrower call, or a higher
  setting. The alternative, 96 KB, asks less often but fills twice the context, and Claude Code would put
  the larger results in a file.

Design calls, not questions: D1–D6, R15's table, R17, R22, R23, R27.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-tool-list.spec.ts` (new,
`forSlice('p8/41')`), as tenant A's admin on the user address unless marked member or admin address.
The config, admin and view-authoring suites call the admin address from now on. `mcp-oauth.spec.ts` is
`acceptance/auth/tests/`'s. Unit tests are in kn-mcp unless named.

| Rule | Test | Where |
|---|---|---|
| K1 | `describe::tests::the_listed_and_the_checked_schema_differ_only_in_short_arguments`; `› a definition the contract refuses is refused before anything is sent` | unit; black-box (negative) |
| K2 | the gate, toolset, claim and tree tests of `operations_tests.rs` and `tree.rs`, unchanged but for the address they ask; `mcp-operations.spec.ts › as a Standard User › …` | unit; black-box (member, negative) |
| K3 | `describe::tests::no_listed_schema_has_a_ref_or_a_top_level_combinator` (every tool); the `$ref` cases of `mcp-operations.spec.ts` and `mcp-view.spec.ts`, unchanged | unit; black-box |
| K4 | `transport::tests::the_list_is_the_same_after_any_call` (list, `describe_tool`, a refused call, list) | unit |
| K5 | `operations::tests::{plan_tier_generates_only_a_draft_tool, draft_tool_annotations}`, the second with R13's sentence | unit |
| K6 | `view::tests::relays_keep_max_result_bytes`, `operations::tests::a_file_keeps_max_result_bytes` | unit |
| R1 | `describe::tests::{largest_argument_first, ties_go_by_pointer, attributes_members_not_attributes, a_small_tool_is_unchanged, an_action_tool_is_shortened, a_long_flow_enum_is_shortened}`; `tests::module_settings_parse` | unit |
| R2 | `describe::tests::{the_short_form_keeps_type_and_required, its_description_names_members_and_describe_tool}` | unit |
| R3 | `› describe_tool gives preview_document's definition with $defs`, `› describe_tool narrows to one argument`; `› as a member › describe_tool gives create_own_list_view's filters`; `describe::tests::{every_definition_is_given_once, the_answer_is_the_checked_schema, the_answer_fits_the_model_bound}` (every packaged tool) | black-box; black-box (member); unit |
| R4 | `› as a member › describe_tool of list_flow_runs answers as for a name that does not exist`; `describe::tests::{an_unknown_argument_names_its_siblings, no_platform_request_is_sent}`; `tree::tests::describe_tool_below_the_root_describes_listed_tools_only` | black-box (member, negative); unit |
| R5 | `parts::tests::each_tool_reads_its_parts_and_no_other`; `transport::tests::tools_list_never_answers_from_the_cache`, unchanged | unit |
| R6 | `describe::tests::the_new_check_refuses_what_the_inlined_copy_refused` (kn-protocol's document, form, view, list-view, menu and config vectors, valid and invalid), `::a_wrong_block_in_a_nested_block_is_refused`, `::each_schema_is_compiled_once` | unit |
| R7 | `describe::tests::the_list_never_builds_an_inlined_copy` (bytes allocated for one list, under 2 MB) | unit |
| R8 | `› a template with three mistakes answers three pointers`; `tools::tests::{a_union_answers_for_the_named_member, an_unknown_member_lists_the_allowed_values, errors_are_at_most_twenty_and_8_kb, a_short_argument_names_describe_tool}` | black-box (negative); unit |
| R9 | `describe::tests::a_plain_object_is_left_as_it_is` | unit |
| R10 | `transport::tests::tools_list_fits_the_byte_budget` (both addresses), `::the_server_and_the_test_assemble_one_list`; `› no listed tool is over 6,144 bytes, on either address` | unit; black-box |
| R11 | `operations::tests::each_address_fits_the_count` | unit |
| R12 | `metrics::tests::labels_are_bounded` | unit |
| R13 | `jsonapi-lint › agent › a long text without about fails; about over 500 characters fails; about that names a spec fails`; `operations::tests::{no_operation_text_is_over_500_characters, a_write_says_it_changes_data, every_draft_says_nothing_changes_until_approval}`; `view::tests::saved_views_take_2000_bytes`; `tests::instructions_fit_4096_characters` | `kn-protocol/scripts/jsonapi-lint.test.mjs`; unit |
| R14 | `lib.rs` `route_table_only_grows` with `mcp-admin`; `› the admin address answers initialize and tools/list`; `› admin address › as a member › is 403`; the kit's fixture `kn-conformance.json` gains the route | unit; black-box; black-box (member, negative) |
| R15 | `servers::tests::{every_tool_is_on_an_address, a_tool_no_row_names_is_on_neither, the_shared_tools}`; `jsonapi-lint › agent › a toolset without a server fails`; `› the user address lists no setup tool`, `› admin address › lists the config tools, the drafts and no record write`; `› as a member › create_calendar_evaluation is listed` | unit; `kn-protocol/scripts/jsonapi-lint.test.mjs`; black-box (member among them) |
| R16 | `› apply_config on the user address is -32602, names the admin address and changes nothing`; `› admin address › update_record is -32602`; `servers::tests::{the_refusal_is_the_same_for_every_caller, a_refused_tool_sends_no_request, a_relay_of_the_other_addresss_operation_is_refused}` | black-box (negative); unit |
| R17 | `catalog::tests::{the_user_address_names_data_and_open_system_collections, the_admin_address_names_every_readable_one}`; `› list_records of profile-system-permissions is refused on the user address and answers on the admin one` | unit; black-box (negative) |
| R25 | `lib.rs` `the_package_grants_admin_to_system_administrator_only`; `› admin address › a profile with KN_MCP__ADMIN alone gets the shared tools and no config tool`, `› … and is 403 on the user address` | unit; black-box (negative) |
| R26 | `mcp-oauth.spec.ts › OAuth › a token for the user address is 401 at the admin address, and the reverse`, `› the admin address has its own resource metadata`, `› a user without KN_MCP__ADMIN gets access_denied there and no consent page` | black-box (negative) |
| R27 | `kn_routes::module::tests::title_only_on_an_oauth_resource` (with kn-protocol's invalid example); `core_modules::routes::tests::resource_title_names_the_route_after_the_module`; `kn_routes::module::tests::the_derived_route_has_no_title`; `mcp-oauth.spec.ts › the consent page of the admin address says workspace setup` | unit; black-box |
| R28 | `transport::tests::{each_address_names_itself, the_instructions_setting_is_the_user_addresss}`; `resources::tests::{docs_follow_the_address, config_types_are_the_admin_addresss}` | unit |
| R29 | kn-cli `module.test.ts › only the two endpoints get the token`, `install.test.ts › --admin writes its own entry beside the first`; `cli-agent.spec.ts › mcp serve --admin lists plan_config`; kn-shell `apiTokens.test.tsx › the address choice shows only with both permissions` | unit; black-box |
| R30 | `operations::tests::the_defaults_never_cut_a_list` | unit |
| R31 | `operations::tests::needs_approval_names_the_draft_tool_only_when_listed` | unit |
| R32 | `transport::tests::the_split_holds_without_new_settings`; `core_modules::plan::tests::widening_table` (an added route widens, unchanged) | unit |
| R18 | `tools::tests::{the_model_bound_holds_for_reads, a_plan_is_not_bounded_by_it, the_smaller_bound_holds}`; `› a page of records over the bound is RESULT_TOO_LARGE and a smaller page answers` | unit; black-box |
| R19 | `tools::tests::{a_hint_names_only_arguments_the_tool_has, tools_that_cannot_be_narrowed}` (every tool) | unit |
| R20 | `tools::tests::a_large_answer_to_a_write_is_done`; `› update_record of a long text answers done and the record is changed` | unit; black-box |
| R21 | `catalog::tests::{list_collections_searches, list_collections_is_shortened_over_the_bound, an_unreadable_collection_matches_no_search}`; `components::tests::an_index_over_the_bound_is_shortened` | unit (negative among them) |
| R22 | R15's user-address case names the 15 tools | black-box |
| R23, R24 | `describe::tests::no_tool_declares_an_output_schema`; no tool finds or calls another by name (review) | unit |

**Does an agent still manage?** Tests cannot say. Before the PR leaves draft, the implementer runs six
tasks on a local stack with a current Claude model, once with tools on demand and once with all of them
loaded, each on the address its tools are on: write a chart view, draft a record page, preview a
document template with a nested block,
preview a form template, save a list view with two filters, plan one config change. §9 records, for
each, whether it worked, the calls it took and the input tokens the API reported, before and after. A
task that worked before and does not after blocks the merge.

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/schemas/mcp/describe-tool.v1.schema.json`: R3's input and answer |
| Changed | `kn-protocol/schemas/mcp/components.v1.schema.json`: R21's shortened index |
| Changed | `kn-protocol/schemas/agent/agent-exposure.v1.schema.json` (`about`); `schemas/agent/toolsets.json` (`server` on each toolset, the texts of `records` and `checks`); `scripts/agent-surface.mjs` and `scripts/jsonapi-lint.mjs` with their tests; the tags of the 40 operations of R13 and the toolset of `create_calendar_evaluation`; `generated/agent-tools.json`, `agent-operations.json` and `agent-surface.json`; `reports/agent-parity.md`; `modules/kn-mcp/package/module-settings.json` (`max-listed-tool-bytes`, `max-model-result-bytes`, the default of `max-operation-tools`) and kn-mcp's version |
| Changed, for the addresses | `schemas/module/module-routes.v1.schema.json` (`title`, with an invalid example); `modules/kn-mcp/package/module-routes.json` (`mcp-admin`) and `records/` (`KN_MCP__ADMIN` and its grant); `openapi/modules/kn-mcp.yaml` (the second path, with `x-kn-tree`) and `generated/tree-operations.json`; `schemas/internal/oauth-resource.v1.schema.json` (the text of `title`) |

One route and one permission are new. The delegated grants do not change. The consent widens by the new
route, so an admin approves the upgrade (p8/07 C1).

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the package map (`describe.rs`), the settings, the two addresses, the catalog order, the byte
  budget.
- `kn-mcp/instructions.md` and the new `instructions-admin.md`, and `docs/agents/` `operations.md` (short arguments, toolsets, results),
  `administration.md` and `configuration.md` (the admin address), `view-app.md` and `views.md` (`describe_tool` for the
  language), `collections.md` (`search`).
- `kn-protocol/README.md`: `about`, a toolset's `server`, a route's `title`.
- kn-core `docs/modules.md` (a route's `title`); kn-cli `README.md`, `docs/mcp.md`, `docs/agent.md` and
  the generated `docs/commands.md` (`--admin`); `kn-shell/CLAUDE.md` (the dialog's choice).
- A pointer to this spec from p5/README design call 8, p4/06 C1, p5/14 C6, C7, C11 and C13, p5/15 C2,
  C4 and C13, p5/22 C7, C12, C13 and C16, p8/05 C2, C3, C5, C7 and D1, p8/06 R6, R17 and D9, p8/07 C11,
  C12 and C18, p8/08 R2 and p8/17 R19.
- `acceptance/platform-modules/README.md`: the new suite. `inventory/features.yaml`: the notes of §1's
  rows. This status line.

## 9. As built

### The lists

`transport::tests::tools_list_fits_the_byte_budget` measures what the server sends. No budget number changed.

| List | Tools | Bytes | Budget |
|---|---|---|---|
| User address, an administrator | 74 | 101,564 | 110,000 |
| User address, a member | 62 | 89,521 | 96,000 |
| Admin address | 122 | 145,435 | 152,000 |

No entry is over 6,144 bytes. The largest answers of `describe_tool` are `show_view` 26,766,
`show_record` 26,498 and `preview_document` 22,706 bytes. One warm list allocates under 2 MB on each
address; the first list of a process, which computes the short entries, under 4 MB.

### Does an agent still manage?

Yes: every task that worked before works after. Run on 2026-12-30 with `claude-sonnet-5-6`, one fresh
agent for each task and mode, against two local stacks with the same two collections and rows. "Before" is
the image of the commit `676d2a44e` (kn-mcp 1.33.0), "after" is this branch.

The agents were subagents of a coding tool, not an MCP client: they called the servers through a
small script that printed each definition and result into their context. The tokens are the API's own
`usage`: the largest input of any turn, less the 57,814 tokens every run began with. So they count the
definitions, the results and the agent's own working, and they compare runs; they are not what a given
client would report. One run each: read the sizes, not small differences.

| Task (address after) | Before, on demand | After, on demand | After, all loaded |
|---|---|---|---|
| A chart view (user) | worked, 3 calls, 107,664 | worked, 4 calls, 31,278 | worked, 3 calls, 60,204 |
| A draft record page (user) | worked, 4 calls, 143,341 | worked, 6 calls, 54,629 | worked, 4 calls, 72,036 |
| Preview a template with a nested block (admin) | worked, 4 calls, 43,091 ¹ | worked, 4 calls ², 28,648 | worked, 6 calls ², 72,919 |
| Preview a form template (admin) | worked, 4 calls, 48,715 | worked, 5 calls ², 59,636 ³ | worked, 5 calls ², 78,223 |
| A list view with two filters (user) | worked, 2 calls, 25,883 | worked, 4 calls, 20,734 | worked, 4 calls, 47,429 |
| Plan one config change (admin) | worked, 4 calls, 34,299 | worked, 3 calls, 31,248 | worked, 3 calls, 71,981 |

1. The entry of `preview_document` was 793 KB, about 326,000 tokens, and could not be read whole. The agent
   searched it with a script, which an MCP client cannot do.
2. One call answered `503 DOCUMENT_RENDER_BUSY`, because these runs shared one local renderer; the retry worked.
3. This agent read the page image as text, which the "before" run did not.

**All tools loaded, before, was not run.** The administrator's list was 1,509,294 bytes, about 620,000
tokens at the rate of note 1: too large to load. That is the state this slice ends.

The cost is the one §3 names: one `describe_tool` call before the first write of a large argument.

### What the build settled or corrected

- **R1, K3.** A listed schema loses a combinator at its top level only; the call checks it, as before.
- **R8.** Where a union's only branch of the value's type is one constant (a version number or
  `current`), the union's own message stays: naming the constant alone would hide the other way to be right.
- **R13.** The lint also refuses a text that names one of our own documents, so 73 operations got an
  `about`, more than the spec expected.
- **R14.** kn-mcp's native listener mounts each route path by hand. The unit tests passed without the
  admin path, and only the live stack answered `404`. `cli::tests` now compares the mount with every
  packaged route.
- **R21** also covers `describe_view_components`: its index was 77 KB for 226 blocks and is 39.8 KB shortened.
- **R27.** A route's title is a nullable column (migration `0445`). A changed title does not widen the
  consent, and a title takes no control characters. The edge never receives it.
- **R28.** `kn://flows/{name}` and the automation guide are the user address's; the setup guides are the
  admin one's (`docs/agents/index.json`, `addresses`).
- **p8/37's `tools_list_never_answers_from_the_cache`** changed after all: each address reads only what it
  lists (user: actions, flows, index, permissions and the person; admin: index, permissions and types).

### What ran where

Each row of §6 has its test, and the new ones pass. The black-box cases ran against a native stack of this
branch (`scripts/dev-native.sh`), the OAuth ones with the client document host of
`compose/client-docs.yaml`: `mcp-tool-list.spec.ts` 20 of 20, the four p8/41 cases of
`mcp-oauth.spec.ts`, and `cli-agent.spec.ts`'s `mcp serve --admin`.

The other MCP suites ran on the same stack. Cases that failed there fail on the base commit too, or need
what a native stack lacks: the module fixture, a file store, the telemetry backends, or an issuer that is
not under `/auth`. Four stale fixtures that hid cases of this slice were corrected: the version numbers and the page
number that `mcp-operations.spec.ts` sent as the wrong type, the stored id of a connected app in
`mcp-admin.spec.ts`, and the heading of the sign-in error page in `acceptance/auth/support/mcp-oauth.ts`.
The org-tree cases were skipped there and wait for the gate stack.

## Appendix. How §0 was measured

A temporary unit test, not committed, assembled the tools in `list_tools`' order from the fixtures of
`operations_tests.rs`, passed each through `Catalog::listed` and wrote the JSON. The config types are
the 67 collections of kind `config` in `system-collection-agents.json`, all readable and writable, so
their enums are somewhat longer than an install's. Saved views and module actions are left out. An
earlier count of 118 tools and 554,000 tokens left out the config tools.

The sizes after this slice are estimates from a script that applies R1, R2, R13 and R15 to that JSON,
with each long text cut at 500 characters in place of a written `about`. R17 is not applied: with 134
collections the names are not listed. The figures of R10 add 60 collection names, at 213 bytes each on
the user address and 76 on the admin one, and 3 KB of saved views. The `$defs` sizes of D1 are the
schemas alone, each referenced definition counted once. The member is a caller for
whom only tools without a system permission in their gate are listed.
