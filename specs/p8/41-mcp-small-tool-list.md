# P8.41 — A small MCP tool list: short schemas, a byte budget and results a model can read (security)

> **Status:** ⚪ Draft (extractor, 2026-12-30). §5 waits for Craig. **Security slice**: it touches
> kn-mcp's crates, `kn-protocol/modules/kn-mcp/`, `kn-protocol/schemas/agent/` and
> `kn-protocol/generated/agent-tools.json`, so Craig reviews this spec and the code PR waits for his
> review (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, `kn-protocol/`, `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session
> **Reference:** none in today's Kelta. Every claim about kn-dev was checked at `e49a5b55f`. Amends
> p5/14 C13, p5/15 C4 and C13, p8/05 C2, C3, C5 and C7, p8/06 R17, p8/08 R2 and p8/17 R19.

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

**What this slice does.** The default list falls from 2,245 KB to about 128 KB, and a member's from
614 KB to about 78 KB (about 32,000 and 19,000 tokens). No tool is over 6 KB. Every call is still checked against the whole contract.

## 1. Scope

Inventory rows, each amended: `mcp.operation-tools`, `mcp.view-app`, `mcp.admin-read`,
`mcp.admin-package-tools`, `mcp.user-record-tools`.

kn-mcp lists a short form of any schema that is too large, and a new tool, `describe_tool`, gives the
whole one. CI holds each tool and the whole list to a number of bytes. Tool texts lose their repeats.
The `admin` toolset becomes a choice an install makes. A result the model reads gets its own, smaller
limit. No gate suite moves.

Not in this slice: the reporting tools (specs/p11), which already take a plain object and describe it
themselves (R9 says how the two fit).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A call's arguments are checked against the whole contract before anything is sent, with the caller's enums. A short listing never makes a call looser. | p5/14 C13; `tools.rs` `problems` |
| K2 | The gates, toolsets, claims and tree rules decide which tools are listed, as today, apart from the default in R14. | p8/05 C4, C6, C7; p9/06 R54 |
| K3 | A listed schema holds no `$ref` and no top-level combinator. | p5/15 C4; p8/05 C3 |
| K4 | The list depends on the caller's authority, the install and the tenant's data only: never on the client, the connection or an earlier call. Its order is fixed. MCP 2026-07-28 requires the first and recommends the second. | [MCP tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools); p5/14 C9 |
| K5 | A plan-tier operation has only its draft tool. A draft changes nothing until a person approves it, and says so where the model reads it. | p8/06 R17 |
| K6 | A view's relays, `view_open` and files keep today's `max-result-bytes`. | p8/08 R15; p8/37 R19; p8/05 C5 |

## 3. Deliberate changes

### Short schemas

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R1 | **A tool's entry in `tools/list` is at most `max-listed-tool-bytes`** (new install setting, 2048–65536, default 6144). The entry is the whole tool object as compact JSON in UTF-8. When it is larger, kn-mcp replaces its largest arguments with short ones (R2), largest first, ties by pointer, until it fits. The arguments that can be replaced are the input's properties and, for a generated tool with a body, the properties of `attributes` in place of `attributes` itself. An argument is replaced only when its short form is smaller. The rule applies to every tool: hand-written, generated, draft and module action. It runs after p8/37 R23. | yes | No list of "large tools" to keep by hand: a contract that grows is handled the day it grows. D1 has the choice against `$defs` |
| R2 | **The short form** keeps the argument's `type` when it has one, and whether it is required. Its `description` is, in this order: the argument's own description (at most 300 characters), its member names or the number of its enum's values (at most 200 characters), and one fixed sentence: ``Read its schema with describe_tool {"tool": "<name>", "argument": "<pointer>"} before you write it.`` It holds nothing else. | yes | The type stops a model from sending the object as a string. The member names keep the tool findable: a client's tool search reads argument names and descriptions |
| R3 | **`describe_tool {tool, argument?}`** (new, hand-written, `readOnlyHint: true`, `openWorldHint: false`, last of the hand-written tools before p5/16's). It answers `{tool, argument?, schema}`. `schema` is the schema a call of that tool is checked against, for this caller, enums included: JSON Schema 2020-12, each shared definition once under `$defs`, each recursion a real `$ref`. `argument` is a JSON pointer below the arguments (`/attributes/definition/body`); the answer is then that part with the `$defs` it reaches. It works for every tool in the caller's list, short or not, and is itself always listed. | yes | One way to read any large argument. A member has no other: `describe_config_type` needs `VIEW_SETUP`. As a result, `$ref` is only text a model reads, so no client has to resolve it |
| R4 | A `tool` that is not in the caller's list, and a name that does not exist, are the same `INVALID_ARGUMENT` at `/tool`. An `argument` that names nothing is `INVALID_ARGUMENT` at `/argument`, with the names one level up. `describe_tool` sends no platform request beyond the catalog parts of R5. Below the root it is admitted and describes only the tools listed there. | yes | It must not say that a tool exists which the caller cannot have |
| R5 | `parts::needs` gives `describe_tool` the parts `tools/list` reads, from the cache (p8/37 R8 stays about `tools/list` alone). `tree::operations_of` gives it no operation. | no | Both tables fail closed for a tool they do not name |
| R6 | **The checked schema keeps its references.** kn-mcp no longer inlines a contract to check a call. It checks against the `$defs` form, compiled once per process; a caller's enums are checked beside it. Every document today's inlined copy refuses is still refused. One thing gets stricter: today a recursive reference becomes "any value" (`open_cycles`), so a wrong block inside a nested block passes kn-mcp and is refused by the platform; now kn-mcp refuses it, at its pointer. | only for a wrong nested value | Today a `preview_document` call compiles a 1.5 MB schema each time |
| R7 | **`tools/list` builds no inlined copy of a large schema**, per request or per process. The short entry of a generated tool is computed once per process and limit, then given the caller's enums. | no | p8/21: kn-mcp was OOM-killed twice. The list is also 2.2 MB on the wire today |
| R8 | **A refused argument says enough to fix it.** Every check of a call answers one error per problem, at most 20, each `INVALID_ARGUMENT` with its pointer, and at most 8 KB in all. Where a union's members differ by one constant member (a block's `type`), the errors are those of the member the value names; when it names none, one error lists the allowed values. When a problem lies under a short argument, the first error carries `meta.describe: {tool, argument}`. | yes | Today only the first problem is answered, and a wrong block says only that no variant matched. A model that wrote from a short schema needs the pointers to correct itself in one more call |
| R9 | A contract may already be short: an argument that is a plain object, with its own describing tool named in its description, is left as it is. | no | specs/p11 does this with `describe_report_format` (p11/01 R47, R47a), so `describe_tool` adds nothing there. D5 says why the other large tools do not |

### The byte budget

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R10 | **CI measures the list a client gets.** The assembly of `transport.rs` `list_tools` becomes one function of the catalog parts, used by the server and by the test `tools_list_fits_the_byte_budget`. The fixture is a caller with every gate, 60 collections (the most p8/37 R23 still lists by name), every config type of `system-collection-agents.json` readable and writable, 50 saved views with full descriptions, and one flow. It fails when:<br>• any tool is over **6,144 bytes** at the default setting;<br>• the default list is over **152,000 bytes**;<br>• the list with every toolset on is over **236,000 bytes**;<br>• the same caller's list without system permissions is over **100,000 bytes**.<br>A failure names the ten largest tools. Once the toolset `reports` of specs/p11 exists, the second and third numbers are 20,000 higher, its own bound (p11/01 R47a), whichever slice is built first. Any other slice that needs more raises the number in its spec. | no | The number that matters is in the test. Expected today: about 145, 226 and 94 KB. 60 collections cost about 14 KB more than the 134 of §0, whose names are not listed |
| R11 | The count test stays, on the same fixture with 50 action tools, and its bound becomes 150, in place of p8/05 C7's 140 and of the 141 that p11/03 R9 allows until then. | no | 133 today; `describe_tool`, R16's three and the eight tools of specs/p11 make 145. VS Code's 128 per request still applies to what a client selects |
| R12 | A histogram `kn.mcp.tools_list.bytes`, without labels, records each answered list. | no | Actions, flows and views are a tenant's own data: CI cannot see their size |

### Shorter texts

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R13 | **What a generated tool says of its operation is at most 500 characters.**<br>• `x-kn-agent` gains `about` (1–500 characters): what the operation does for an agent, what it changes and what cannot be undone, in place of the OpenAPI summary and description. The lint requires it when those two together are longer, and refuses the words of our own documents in it (`kn-dev`, `spec p…`, a Rust type). 40 of the 154 generated tools need one, and 47 name a spec or a Rust type today. kn-mcp's own sentences below come on top of the 500. The cut at 1,000 characters goes.<br>• "Reads only." goes: `readOnlyHint` says it. **"Changes data as you." stays** on every direct write.<br>• A draft starts with one sentence: **"Drafts this change for your person to approve: nothing changes until they do."** It replaces 280 characters repeated 29 times. The approval command is already in each draft's result, and the packaged instructions and `kn://docs/administration` keep the whole procedure.<br>• `show_view` describes saved views in at most 2,000 bytes, in core's order; the `view` enum still names all of them.<br>• The packaged instructions stay under 4,096 characters, and name `describe_tool`. | yes | A model may see one draft tool alone, so each keeps the safety sentence itself. Eight texts are cut at 1,000 characters today, some in mid-sentence. Claude Code cuts a description and the instructions at 4,096 characters, and 50 saved views pass that |

### Toolsets

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R14 | **`admin` is off by default** (Q1): it leaves the default of `operation-toolsets`. An install turns it on in kn-mcp's settings. | yes | 31 tools and 54 KB of the default list, for work most sessions never do. p8/06 D9 named this choice |
| R15 | **The defaults never cut the list.** The default of `max-operation-tools` becomes 200, and a unit test fails when every toolset together passes it (154 today). | yes | An install that turns `admin` on gets all of it, not the first 31 tools by name |
| R16 | `get_operation_plan`, `list_operation_plans` and `withdraw_operation_plan` move from `admin` to `me`. | yes | They are the caller's own plans. A plan drafted before `admin` was turned off must stay readable and removable |
| R17 | When the platform answers `OPERATION_NEEDS_APPROVAL` and the draft tool is not in the caller's list, the error names the operation and says that the workspace's admin can turn on the `admin` toolset. It names no tool. | yes | p8/06 R17 names a tool the agent would not find |

### Results

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R18 | **`max-model-result-bytes`** (new install setting, 16384–4194304, default 49152; Q2) bounds a result the model reads, measured as the JSON of `structuredContent`, which the text item repeats. The smaller of it and `max-result-bytes` holds. `max-result-bytes` alone still bounds: app-only tools (`view_request`, `view_open`), files, `show_view` and `show_record`, and the results a person must see whole (`plan_config`, `apply_config`, the drafts, `get_operation_plan`). `resources/read` does not change. | yes | 49,152 bytes is about 12,000 to 16,000 tokens. Claude Code moves a text result over 50,000 characters into a file and warns at 10,000 tokens |
| R19 | **Too large is an answer to act on.** A read over the bound is `RESULT_TOO_LARGE` with `meta: {bytes, maxBytes}`, and its detail names only arguments that tool has (`fields`, `page.size`, `filter`, `keys`, `roots`). A tool with none of them is bounded by `max-result-bytes` instead; a unit test holds the closed list of those tools. | yes | Today's hint names `fields` and `page.size` for 33 generated reads that take neither |
| R20 | **A write that succeeded is never an error.** When its result is over the bound, the answer is `{done: {operation, id?}, omitted: {bytes, maxBytes}}`, not an error. | yes | An agent that reads an error sends the write again |
| R21 | `list_collections` takes `search` (1–100 characters, matched without case in the name or display name). Over the bound it answers `name`, `displayName` and `system` only, with `shortened: true`; if that is still too large, R19 applies and names `search`. | yes | It has no page, and a tenant of 500 collections would pass the bound |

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
  approval per tool, and one name in its logs. A client that loads everything gets a small list, and an
  install can drop toolsets.
- **D4. 6 KB, not 8.** At 8,192 bytes the two list-view tools keep 7 KB each, and the list is 5 KB
  larger. Nothing else changes.
- **D5. Not a plain object in each contract, as specs/p11 has.** That fits a new format whose one
  checker lives in the platform and which has its own describing tool. `preview_document`, the form
  preview, the list views and the menus have typed requests in kn-protocol, which other clients and
  the generated types use. Loosening those contracts for kn-mcp's list would cost them the types, and
  each would need its own describing tool. R1 shortens only what kn-mcp lists.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Vendor marks in `_meta` (`anthropic/alwaysLoad`, `anthropic/maxResultSizeChars`) | One client's own switches. R18 stays under its limit without them | [Claude Code MCP](https://code.claude.com/docs/en/mcp) |
| A second endpoint with fewer tools | An install already has `operation-toolsets` | p8/05 C7 |
| Pages of `tools/list` | A client reads every page, so nothing is saved | [MCP tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) |
| Example calls in the list | They would cost what R1 saves. `kn://docs/views` has checked examples | p8/17 R6 |

## 5. Open questions

For Craig, each with the extractor's recommendation.

- **Q1. Should `admin` be off until an install turns it on?** (R14) *Recommendation: yes.* An agent then
  cannot read security administration or draft a change to it until an admin decides so, once per
  workspace. A workspace on defaults loses those tools when it upgrades. The alternative keeps it on,
  complete under R15: 73 more tools and about 80 KB for each admin whose client loads everything.
- **Q2. Is 48 KB right for one result the model reads?** (R18) *Recommendation: yes.* It fits the
  clients checked. A longer page of records or a whole export then needs a second, narrower call, or a
  higher setting. The alternative, 96 KB, asks less often but fills twice the context, and Claude Code
  would put the larger results in a file.

Design calls, not questions: D1–D5, R22, R23.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-tool-list.spec.ts` (new,
`forSlice('p8/41')`), as tenant A's admin unless marked member. Unit tests are in kn-mcp unless named.

| Rule | Test | Where |
|---|---|---|
| K1 | `describe::tests::the_listed_and_the_checked_schema_differ_only_in_short_arguments`; `› a definition the contract refuses is refused before anything is sent` | unit; black-box (negative) |
| K2 | the gate, toolset, claim and tree tests of `operations_tests.rs` and `tree.rs`, unchanged except for R14's default; `mcp-operations.spec.ts › as a Standard User › …` | unit; black-box (member, negative) |
| K3 | `describe::tests::no_listed_schema_has_a_ref_or_a_top_level_combinator` (every tool); the `$ref` cases of `mcp-operations.spec.ts` and `mcp-view.spec.ts`, unchanged | unit; black-box |
| K4 | `transport::tests::the_list_is_the_same_after_any_call` (list, `describe_tool`, a refused call, list) | unit |
| K5 | `operations::tests::{plan_tier_generates_only_a_draft_tool, draft_tool_annotations}`, the second with R13's sentence | unit |
| K6 | `view::tests::relays_keep_max_result_bytes`, `operations::tests::a_file_keeps_max_result_bytes` | unit |
| R1 | `describe::tests::{largest_argument_first, ties_go_by_pointer, attributes_members_not_attributes, a_small_tool_is_unchanged, an_action_tool_is_shortened, a_long_flow_enum_is_shortened}`; `tests::module_settings_parse` | unit |
| R2 | `describe::tests::{the_short_form_keeps_type_and_required, its_description_names_members_and_describe_tool}` | unit |
| R3 | `› describe_tool gives preview_document's definition with $defs`, `› describe_tool narrows to one argument`; `› as a member › describe_tool gives create_own_list_view's filters`; `describe::tests::{every_definition_is_given_once, the_answer_is_the_checked_schema, the_answer_fits_the_model_bound}` (every packaged tool) | black-box; black-box (member); unit |
| R4 | `› as a member › describe_tool of plan_config answers as for a name that does not exist`; `describe::tests::{an_unknown_argument_names_its_siblings, no_platform_request_is_sent}`; `tree::tests::describe_tool_below_the_root_describes_listed_tools_only` | black-box (member, negative); unit |
| R5 | `parts::tests::each_tool_reads_its_parts_and_no_other`; `transport::tests::tools_list_never_answers_from_the_cache`, unchanged | unit |
| R6 | `describe::tests::the_new_check_refuses_what_the_inlined_copy_refused` (kn-protocol's document, form, view, list-view, menu and config vectors, valid and invalid), `::a_wrong_block_in_a_nested_block_is_refused`, `::each_schema_is_compiled_once` | unit |
| R7 | `describe::tests::the_list_never_builds_an_inlined_copy` (bytes allocated for one list, under 2 MB) | unit |
| R8 | `› a template with three mistakes answers three pointers`; `tools::tests::{a_union_answers_for_the_named_member, an_unknown_member_lists_the_allowed_values, errors_are_at_most_twenty_and_8_kb, a_short_argument_names_describe_tool}` | black-box (negative); unit |
| R9 | `describe::tests::a_plain_object_is_left_as_it_is` | unit |
| R10 | `transport::tests::tools_list_fits_the_byte_budget`, `::the_server_and_the_test_assemble_one_list`; `› no listed tool is over 6,144 bytes` | unit; black-box |
| R11 | `operations::tests::admin_catalog_fits_the_budget` | unit |
| R12 | `metrics::tests::labels_are_bounded` | unit |
| R13 | `jsonapi-lint › agent › a long text without about fails; about over 500 characters fails; about that names a spec fails`; `operations::tests::{no_operation_text_is_over_500_characters, a_write_says_it_changes_data, every_draft_says_nothing_changes_until_approval}`; `view::tests::saved_views_take_2000_bytes`; `tests::instructions_fit_4096_characters` | `kn-protocol/scripts/jsonapi-lint.test.mjs`; unit |
| R14 | `› the default list has no admin tool`, `› with admin on, the drafts and the admin reads are listed`; the `mcp-admin.spec.ts` cases, with the toolset turned on by its setup | black-box |
| R15 | `operations::tests::the_defaults_never_cut_the_list` | unit |
| R16 | `› as a member › get_operation_plan is listed without admin and another person's plan is not found` | black-box (member, negative) |
| R17 | `operations::tests::needs_approval_names_the_draft_tool_only_when_listed`; `› a direct reindex without admin says how to turn it on` | unit; black-box (negative) |
| R18 | `tools::tests::{the_model_bound_holds_for_reads, a_plan_is_not_bounded_by_it, the_smaller_bound_holds}`; `› a page of records over the bound is RESULT_TOO_LARGE and a smaller page answers` | unit; black-box |
| R19 | `tools::tests::{a_hint_names_only_arguments_the_tool_has, tools_that_cannot_be_narrowed}` (every tool) | unit |
| R20 | `tools::tests::a_large_answer_to_a_write_is_done`; `› update_record of a long text answers done and the record is changed` | unit; black-box |
| R21 | `catalog::tests::{list_collections_searches, list_collections_is_shortened_over_the_bound, an_unreadable_collection_matches_no_search}` | unit (negative among them) |
| R22 | R14's default-list case names the 15 tools | black-box |
| R23, R24 | `describe::tests::no_tool_declares_an_output_schema`; no tool finds or calls another by name (review) | unit |

**Does an agent still manage?** Tests cannot say. Before the PR leaves draft, the implementer runs six
tasks on a local stack with a current Claude model, once with tools on demand and once with all of them
loaded: write a chart view, draft a record page, preview a document template with a nested block,
preview a form template, save a list view with two filters, plan one config change. §9 records, for
each, whether it worked, the calls it took and the input tokens the API reported, before and after. A
task that worked before and does not after blocks the merge.

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/schemas/mcp/describe-tool.v1.schema.json`: R3's input and answer |
| Changed | `kn-protocol/schemas/agent/agent-exposure.v1.schema.json` (`about`); `schemas/agent/toolsets.json` (the texts of `me` and `admin`, R16); `scripts/agent-surface.mjs` and `scripts/jsonapi-lint.mjs` with their tests; the tags of the 40 operations of R13 and the three of R16; `generated/agent-tools.json`, `agent-operations.json` and `agent-surface.json`; `reports/agent-parity.md`; `modules/kn-mcp/package/module-settings.json` (`max-listed-tool-bytes`, `max-model-result-bytes`, the defaults of `operation-toolsets` and `max-operation-tools`) and kn-mcp's version |

No route, permission, grant or consent changes.

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the package map (`describe.rs`), the settings, the catalog order, the byte budget.
- `kn-mcp/instructions.md`, and `docs/agents/` `operations.md` (short arguments, toolsets, results),
  `administration.md` (turning `admin` on), `view-app.md` and `views.md` (`describe_tool` for the
  language), `collections.md` (`search`).
- `kn-protocol/README.md`: `about`.
- A pointer to this spec from p5/14 C13, p5/15 C4 and C13, p8/05 C2, C3, C5, C7 and D1, p8/06 R17 and
  D9, p8/08 R2 and p8/17 R19.
- `acceptance/platform-modules/README.md`: the new suite. `inventory/features.yaml`: the notes of §1's
  rows. This status line.

## 9. As built

Empty until the slice is built.

## Appendix. How §0 was measured

A temporary unit test, not committed, assembled the tools in `list_tools`' order from the fixtures of
`operations_tests.rs`, passed each through `Catalog::listed` and wrote the JSON. The config types are
the 67 collections of kind `config` in `system-collection-agents.json`, all readable and writable, so
their enums are somewhat longer than an install's. Saved views and module actions are left out. An
earlier count of 118 tools and 554,000 tokens left out the config tools.

The sizes after this slice are estimates from a script that applies R1, R2, R13, R14 and R16 to that JSON,
with each long text cut at 500 characters in place of a written `about`: 100 tools and 128 KB by
default, 173 tools and 209 KB with every toolset, 64 tools and 78 KB for a member. The figures of R10
add 60 collection names at 228 bytes each and 3 KB of saved views. The `$defs` sizes of D1 are the
schemas alone, each referenced definition counted once. The member is a caller for
whom only tools without a system permission in their gate are listed.
