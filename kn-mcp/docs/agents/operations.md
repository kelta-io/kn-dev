# Tools named after API operations

Besides the record, config, flow and approval tools, this server lists tools generated from the
platform's own API: one tool per API operation, named after the operation in snake_case
(`list_record_versions`, `decide_approval_assignment`, `get_me`). Each one acts exactly as that
operation does when you call it yourself: the platform decides every call as you, and each change
is recorded as yours, made through this MCP server. A tool's description says what the operation
does. One that changes data ends with "Changes data as you."; one that only reads is marked
`readOnlyHint`.

## Arguments

- **Path parameters** are required arguments of their own name: `collection`, `id`, `version`,
  `key`, `n`. A tool on a collection's records names, in its `collection` enum, only the
  collections whose action it needs you may take.
- **Plain query parameters** are optional arguments of their own name (`groupBy`, `fromVersion`).
- **The JSON:API families** are one argument each:
  - `filter`: `{field: value}`, or `{field: {operator: value}}` for an operator. A tool on a
    collection's records takes any field and operator, as `list_records` does (see
    `kn://docs/api`); other tools list the filters they admit.
  - `sort`: field names; a leading `-` sorts descending.
  - `fields`: field names (a sparse fieldset). On a tool that is not about a collection's records it
    is `{type: [field, ...]}`, by resource type.
  - `include`: relationship paths.
  - `page`: `{number, size}` (or `after`, the cursor of `links.next`).
- **A request body** is `attributes` (the resource's attributes) and `relationships`: each
  relationship is the related resource's id, an array of ids for a to-many, or `null` to clear
  it. The server builds the JSON:API document, its `type` and, for an update, its `id`. A body the
  operation refuses is the tool error `INVALID_ARGUMENT` at the argument's pointer, before
  anything is sent.

## Short arguments and `describe_tool`

A large argument is listed in a short form: its type, what it is for, the names of its members, and
the call that answers its schema. Make that call before you write the argument:

```json
{"tool": "create_own_list_view", "argument": "/attributes/filters"}
```

`describe_tool` answers `{tool, argument, schema}`. `schema` is a JSON Schema (2020-12), exactly what
your call is checked against; `#/$defs/<name>` names a definition in its `$defs`. `argument` is a
pointer into the arguments, as deep as you need (`/attributes/definition/body`); without it the
answer is the whole tool. It describes every tool you have, on this server only.

A call that breaks a schema answers every problem at once, at most 20, each with its pointer. When
the problem is inside a short argument, the first error's `meta.describe` is the `describe_tool` call
to make. Fix them all, then call again.

## Results

A document the platform answers is the result, as `structuredContent` and as text. An operation
that answers no content (a delete) is `{done: {operation, id}}`.

A read that is too large to be useful (48 KB unless the install says otherwise) is
`RESULT_TOO_LARGE`, with `meta: {bytes, maxBytes}`. Its detail names the arguments of that tool that
make the answer smaller, such as `fields`, `page.size` or `filter`. A change whose answer is too large
was still made: it answers `{done: {operation, id}, omitted: {bytes, maxBytes}}`. Never send it
again; read the record with fewer `fields` if you need it.

A platform error is a tool error with the platform's `status` and `errors`, unchanged: a `403` means
you may not, and the tool would not have been listed if you could never.

A few tools read a module's own routes, such as an attachment's file or the request log. They only
read. A file is answered as an embedded resource: its `blob` is the bytes in base64 and its
`mimeType` is the file's type, exactly as stored; `structuredContent` gives `{mediaType, bytes}`. A
file over about three quarters of `max-result-bytes` is `RESULT_TOO_LARGE`: you cannot read it here.

## Toolsets

The workspace has two servers, two separate connections: **Kelta MCP** for everyday work and **Kelta
MCP: workspace setup**, at the same address followed by `/admin`. Each toolset is on one of them. A
few tools are on both: the collection and record reads, `search`, `get_me`, `get_my_permissions`, the
view tools and `describe_tool`. A tool of the other server is refused here, and the error names its
address: tell the person, who adds that connection to their client.

An install can switch a toolset off (`operation-toolsets`), and lists at most `max-operation-tools`
of them on each server, in this order:

| Toolset | Server | What it does |
|---|---|---|
| `records` | everyday | a record's versions, one version and the diff of two (`list_record_versions`, `get_record_version`, `diff_record_versions`), a collection's versions (`list_collection_versions`, how a deleted record is found), `revert_record` (an ordinary update to an earlier version's values, only in a collection with a `DEFINED_VALUES` field; elsewhere it is a `404`, and `update_record` with the version's values does the job), and `aggregate_records` (counts and measures per group, instead of paging every row), and `create_calendar_evaluation` (business days and hours between dates) |
| `config` | setup | the config reads the config tools leave out: the graph, an item's dependants, dependencies and packaged copy, the state, the applies, the audit and the git pushes |
| `approvals` | everyday | one approval request or assignment; `decide_approval_assignment`; `update_approval_request` (a submitter's recall) |
| `flows` | everyday | `cancel_flow_run`, a run's steps and signals, `aggregate_flow_runs`, and `create_flow_signal`, which resumes a run waiting for that signal |
| `documents` | everyday | a record's documents and their pages, the templates a record offers, `generate_document` |
| `checks` | setup | `create_formula_check` and `preview_document`: check a formula or a document template without saving it |
| `me` | everyday | `get_me`, `get_my_permissions`, your settings, and your own list views, menus and setting values |
| `files` | everyday | a record's attachments and their bytes, read only |
| `metrics` | everyday | the tenant's named metrics: `list_metric_definitions` (find one by meaning with `filter[q]`), `get_metric_definition`, `get_metric_results` (one metric over a range, with a breakdown and a comparison) and `list_metric_drivers` (what moved it); prefer them to `aggregate_records` (kn://docs/metrics) |
| `reports` | everyday | `preview_report`, and `describe_report_format`, which says how to write what it takes and, with `collection`, what a report over it may use: tables over records and their related records, with comparisons, shares, rankings and blends, run as you and not saved; `show_report` to draw one in the client; `run_report` for a report that is saved, `drill_report` for the records behind one of its figures, `explain_report_change` for what moved one, `list_report_grantees` and `draft_share_report` to share one of your own, `draft_create_report_schedule` to have one sent on a schedule once you approve it (kn://docs/reports) |
| `admin` | setup | security administration: its reads (credentials, admin settings, search indexes, tenant modules, sandboxes, the email log, connected-app grants, delivery work), one `draft_<operation>` tool per change a person must approve, and your plans (`list_operation_plans`, `get_operation_plan`, `withdraw_operation_plan`): kn://docs/administration |

## Decisions that are yours

`decide_approval_assignment` approves or rejects an assignment that waits on you, and
`create_flow_signal` can resume a run that waits for a person. Both are your own decision,
recorded as yours through this server: only call them when the person asked you to decide, and
say what you will decide first. A plan-tier change (one a person approves) is never one of these
tools.
