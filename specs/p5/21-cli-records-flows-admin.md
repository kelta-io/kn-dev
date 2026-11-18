# P5.21 — kn-cli records, flow runs and admin commands

> **Status:** 🔵 Building (2026-11-18): kn-cli's commands and their unit tests are in the
> implementer's PR. Spec reviewed (Craig, 2026-11-17: "approve everything and continue on the plan";
> drafted 2026-11-17). Not a security slice (README → Decisions Q5), but its code PR
> touches kn-cli security paths (CLAUDE.md rule 10, kn-cli `CLAUDE.md`): `src/http/**` (C3's
> issuer client and C5's link rule) and the commands that print a credential (C23, C28, C31: `src/commands/users/`, `tokens.ts`,
> `tenants.ts`, added to `.github/security-paths.yaml` by that PR). That
> PR names them and follows rule 10 as written.
> **Repos:** kn-cli (the commands), kn-dev (`acceptance/platform-modules/`). No kn-core, kn-identity
> or kn-protocol change: every command calls a route that exists. · **Extractor session:** the
> p5/21 extractor session, 2026-11-17 · **Implementer session:** the p5/21 implementer session, 2026-11-18
> **Reference:** `kelta-io/kelta` at `2fe937b`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `CLI/` =
`kelta-web/packages/cli/src/`. "Spec p1/NN" to "p5/NN" are earlier slices, and their terms are used
as defined there: base URL, issuer, profile, session, connection, secret record, `ApiSession`,
config type, collection definition, field security, flow run, PAT, claim link, quota, tier. The
README's design calls 8 and 12 and its Decisions Q5 apply. Spec p5/19 (built) is the foundation:
its exit codes (R12), its error rendering (C20), its consent rule (C19), its token confinement
(C18) and its environment (C9) hold for every command here.

## 1. Scope

Inventory rows: `cli.record-commands`, `cli.flow-commands`, `cli.admin-commands`.

A developer or an agent works a tenant's data and operations from a terminal with the caller's own
session, through the public API only:

- **Records.** `kelta records list|get|create|update|delete <collection>` on every collection the
  caller can see, and `kelta records search <text>`. The commands are generated at run time from
  the collection's definition (`GET /api/collection-definitions/{name}`): its fields become typed
  `--set` values, its reference fields become relationships, its display field and fields become
  the text table. Nothing in the binary names a collection.
- **Flow runs.** `kelta flow-runs start|list|get|cancel|retry`: launch a flow (its input typed from
  the flow's `inputSchema`), wait for it, read its steps, cancel and retry it.
- **Admin.** Users (`invite`, `reset-password`, `claim-link`, `sign-ins`), tokens (`list`, `create`,
  `revoke`, own or a user's), quotas (`list`, and per tenant `set`, `clear`), tenants (platform
  admin: `list`, `get`, `create`, `update`) and audit (`events`, `config`, `platform`).

Every command is one or a few JSON:API calls to the profile's tenant (`<origin>/<slug>/api/…`, spec
p5/19 C18) or, for the identity commands, to the profile's issuer (C3). None reads a database, an
internal route or a setting the caller could not read through the API. What a command may do is what
the caller's token may do: the server decides, and a refusal is the server's error object.

**The 20/21 boundary** (README rows 20, 21). Slice 20 owns configuration: the config types' commands
`kelta config <type> list|get|schema|apply|delete` (collections, fields, flows, picklists, validation
rules and the rest; whole trees stay `kn config`, spec p5/20 D1). Slice 21 owns data and operations: records of any
collection, flow runs, identity operations, tokens, quotas, tenants and audit. A flow's definition
(create, update, delete, its webhook URL) is slice 20's `kelta config flows …`; running it is here. A
collection's schema is slice 20's `kelta config collections get`; using it to type a record is here.

Phase 5's gate runs this slice's black-box cases (`acceptance/platform-modules/`, slice 23), and the
CLI smoke probe of slice 23 runs one command of each group here.

### Terms

| Term | Meaning |
|---|---|
| definition | The `collection-definitions` resource of a collection as the caller reads it (spec p1/07 Schema endpoint contract, spec p2/24 D2): its `fields` descriptors, `schema`, `displayField`, `readOnly`, `kind`. Hidden fields are not in it. |
| field value | A `--set <field>=<value>` argument, coerced by the field's descriptor (C9). |
| list command | A command that reads a JSON:API collection document: `records list`, `records search`, `flow-runs list`, `tokens list`, `quotas list`, `tenants list`, `audit …`, `users sign-ins`. They share C5–C7. |
| PAT connection | A connection whose token is a PAT: a profile with a PAT record (spec p5/19 C5), or `KN_API_TOKEN` holding a value with the PAT prefix `klt_` (spec p2/01). |
| credential-issuing command | `tokens create`, `users invite`, `users reset-password`, `users claim-link`, and `tenants create --claim-link-out`: commands whose route the platform refuses to a PAT (spec p2/01 C2, route policy `pat-no-credential-issuance`; spec p2/17 "no PAT credential issuance"). |
| platform command | A command whose route is `x-kn-caller: platform`: `tenants *`, `quotas * --tenant`, `audit platform`, and `users … --tenant`. |

## 2. Behavior to keep

Each row is a job today's CLI does, with the reference that shows it. §3 says how Kelta Next does it.

### Records

| # | Rule | Reference |
|---|---|---|
| R1 | `records list <collection>` lists one page with filters (`field[.op]=value`, repeatable, ANDed), sort (`a,-b`), sparse fields, include, page and size (max 200). | `CLI/commands/records.ts:12-21`, `:55-120`; `CLI/query.ts` |
| R2 | `--all` pages through every page, with a client cap of 10 000 rows and a warning when the cap stops it. | `records.ts:7-8`, `:104-119` |
| R3 | `records get <collection> <id>` reads one record, with `--include` and `--fields`. | `records.ts:122-152` |
| R4 | `records create <collection>` and `records update <collection> <id>` take the attributes as JSON, `@file` or `-` (stdin); update is partial. | `records.ts:154-198`; `CLI/data.ts` |
| R5 | `records delete <collection> <id>` is dangerous: it needs consent (`--yes` off a terminal). | `records.ts:200-220` |
| R6 | `records search <text>` searches every collection, text at least 3 characters, a result limit (max 100), shown as collection, display value, id and rank. | `records.ts:247-272` |
| R7 | A filter spec without `=` or with an empty field or operator is a usage error, exit 2, before any request. | `CLI/query.ts:20-41` |
| R8 | `--output json` prints the JSON:API document; text prints rows. | `CLI/render/` |

### Flow runs

| # | Rule | Reference |
|---|---|---|
| R9 | Start a run of a flow with input as JSON, `@file` or `-`, optionally as a test run; `--wait` polls until the run is final within a budget. | `CLI/commands/flows.ts:194-252` |
| R10 | List a flow's recent runs, with a limit. | `flows.ts:273-298` |
| R11 | Show one run, with `--steps` for its step log. | `flows.ts:300-321` |
| R12 | Cancel a running run (dangerous). | `flows.ts:323-337` |
| R13 | Retry a run, `full` or `from-failure`, as a new run. | `flows.ts:339-361` |

### Admin

| # | Rule | Reference |
|---|---|---|
| R14 | Send (or resend) an existing user's invitation. | `CLI/commands/users.ts:58-71` |
| R15 | Trigger a password reset for a user (dangerous). | `users.ts:107-121` |
| R16 | Show a user's sign-in history. | `users.ts:158-180` |
| R17 | List, create and revoke one's own PATs; the created token is shown once. Create takes a name and a lifetime in days (1–365, default 90). | `CLI/commands/token.ts` |
| R18 | An admin mints a PAT for a user of the tenant (dangerous). | `users.ts:123-156` |
| R19 | Show the tenant's limits; set the tenant's tier and individual limits (dangerous). | `CLI/commands/limits.ts` |
| R20 | A platform operator gets into a tenant: today a short-lived PAT minted as the tenant's admin, shown once, for a tenant named by slug or id. | `CLI/commands/tenants.ts` |
| R21 | Read the audit logs: setup changes, security events, sign-ins, newest first, `--since` and a size (max 200). | `CLI/commands/audit.ts` |
| R22 | A failed command maps to the stable exit codes; the server's error is shown. | `CLI/errors.ts`; spec p5/19 R12 |

## 3. Deliberate changes

### Every command

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Public API, the caller's token, nothing else.** Every command's requests go through kn-cli's `ApiSession` (spec p5/19 C1: refresh before expiry and after a `401`) to the profile's tenant API, or through C3's issuer client. No command takes a database URL, an internal token, an internal route, a `Kn-Assertion` or another tenant's base URL. A platform admin acts on another tenant only through the `/api/admin/tenants/{id}/…` routes reached on their own tenant's base URL (spec p1/06, p2/06). | no | README design call 8; rule 4: tenant isolation is the server's, and the CLI has nothing to bypass it with. |
| C2 | **The server decides; the CLI only coerces.** The CLI refuses before any request only what it can know for sure: a malformed argument (C8, C9, C10), an unknown field name in the caller's own definition (C9), a credential on the command line (C11), a PAT connection on a credential-issuing command (C4), and a dangerous command without consent (spec p5/19 C19). Every permission, validation, quota and state rule is the server's: its answer is shown unchanged (spec p5/19 C20) and its status maps to the exit code (spec p5/19 R12: `401` → 3, `403` → 1, `404` → 4, `409`, `429` → 5, any other → 1). The CLI copies no validation rule (required fields, patterns, enums, transitions). | yes | One authority; a copied rule drifts. A refused write must look the same from the CLI, the shell and MCP. |
| C3 | **The issuer client.** The identity commands (`users invite`, `reset-password`, `claim-link`; `tenants create --claim-link-out`) call kn-identity's JSON:API routes on the issuer base (`<issuer>/user-invitations`, `<issuer>/admin-password-resets`, `<issuer>/claim-links`; kn-protocol `openapi/identity/admin.yaml`). The issuer is the one the profile recorded at sign-in (spec p5/19 C2), never an argument, and the request carries the session's access token with the same rules as C18 of spec p5/19: no redirect followed, a timeout, `Authorization` redacted in `--verbose`, `Content-Type` and `Accept` `application/vnd.api+json`. The client lives in `src/http/` (a security path). A connection from the environment (`KN_BASE_URL` with `KN_API_TOKEN`) has no recorded issuer: it reads `<origin>/cli/config.json` and its discovery exactly as `auth login` does (spec p5/19 C2), and refuses `ISSUER_MISMATCH` (exit 3) the same way. | yes | The access token goes only to the platform that issued it: the tenant API or the issuer. kn-identity's routes are where the platform serves these jobs (spec p2/17). |
| C4 | **A credential-issuing command needs a session.** On a PAT connection (Terms) it refuses `SESSION_REQUIRED`, exit 3, before any request, with the detail "sign in with `kelta auth login`: a personal access token cannot issue credentials". The server refuses it too (`403` at the edge, spec p2/01 C2); the client check only saves the request and explains why. | yes | A PAT cannot mint a PAT, an invitation or a claim link (spec p2/01 C2, p2/17), so the failure is known before the call. |
| C5 | **Pages follow `links.next`.** A list command reads the server's paging: with `--all` (R2) it requests `links.next` until it is absent or null, whatever the paging is (page numbers on records, keyset on the config audit, spec p2/22). A `links.next` is followed only when it resolves under the connection's own `<origin>/<slug>/api/` and passes spec p5/19 C18's path rules; any other value stops with `NEXT_LINK_REFUSED`, exit 1, and the rows read so far are not printed. The CLI never builds a page number itself. | yes | The server owns paging; a link off the tenant's API would carry the token elsewhere. |
| C6 | **`--all` has a cap.** `--max <n>` (default 10 000, 1–100 000) stops `--all` once `n` resources are read: it prints those and one warning line on stderr ("stopped at `<n>`: more rows exist"), and exits 0. `--size <n>` is sent as `page[size]`; the server clamps it (spec p1/08: `query.page-size.max-http`, 200; search 100) and the CLI does not. Without `--all`, one page is read; the text output ends with "more rows: use `--all`" when `links.next` is present. | yes | R2 keeps its cap, as a flag; the server owns the clamp (C2). |
| C7 | **Output.** `--output json` prints the server's JSON:API document unchanged for one page or one resource. With `--all` it prints one document `{"data": [...], "included": [...], "meta": {"pages": n, "truncated": bool}}`: the pages' `data` in order, `included` merged without duplicates (by `type` and `id`). Text prints a table: `id`, then the definition's `displayField` when it has one, then the `--fields` given, else the definition's first five fields that are not audit fields, references as their id. A command that returns no rows prints `no rows` (text) and an empty `data` (JSON). Field values are printed as the server sent them; a hidden field is absent from the server's answer, so it is absent from the table. A write prints the resource it answered (text: `created <collection> <id>`, `updated …`, `deleted …`). | yes | JSON:API is the one shape every client reads (rule 2); the text table comes from metadata, not a column list per collection (rule 1). |
| C8 | **Path segments are checked.** A collection name, a record id, a run id, a token id, a user id, a tenant id and a setting key go into a URL path as one segment, percent-encoded. A value that is empty, holds `/`, `\`, a control character, or is `.` or `..`, is refused `INVALID_ARGUMENTS`, exit 2, before any request. A collection name is also checked by C9's definition read: only a name the server answers a definition for is used, so `records list me` reads no `/api/me`. | yes | spec p5/19 C18's confinement for every command, not only `api`. |

### Records

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **The definition types the command.** Every `records` command on a collection first reads its definition (`GET /api/collection-definitions/{name}?fields[collection-definitions]=name,fields,displayField,readOnly,kind`), once per run, with no cache. An unknown collection, or one the caller cannot see, is the server's `404` (exit 4). `--set <field>=<value>` (repeatable) names a field of the definition; any other name is refused `UNKNOWN_FIELD`, exit 2, before the write, with the nearest names in the detail. The value is coerced by the field's `type` (field-type keys, spec p2/05): `INTEGER` and `LONG` to an integer, `DOUBLE`, `CURRENCY` and `PERCENT` to a number (a JSON number literal), `BOOLEAN` from `true` or `false`, `JSON` and `ARRAY` as JSON text, every other type as the string given; the literal `null` sets `null` on every type. A value that does not parse for its type is refused `INVALID_VALUE`, exit 2. A reference field (`isRelationship`) goes to `data.relationships.<field>.data` as `{"type": <reference.target>, "id": <value>}` (spec p2/40 D6), `null` clearing it. A field marked `systemMaintained` is refused `UNKNOWN_FIELD`-like as `FIELD_NOT_WRITABLE`, exit 2. `--data` (JSON, `@file` or `-`, R4) takes a flat object of field names to values, split into attributes and relationships the same way and checked the same way; `--set` values are merged over it. | yes | README design call 8: commands come from schemas at run time. A cached schema could be stale and is not needed: one small read per command. Because the definition is the caller's view (spec p2/24 D2), a hidden field cannot be set. |
| C10 | **Filters and sort.** `--filter <field>[.<op>]=<value>` (R1, R7) becomes `filter[<field>][<op>]=<value>` (no operator: `filter[<field>]`). The field must be `id` or a field of the definition (else `UNKNOWN_FIELD`, exit 2): field names hold no `.` (spec p1/07), so the last `.` before `=` starts the operator. The operator and the value are sent as given; the server checks them (spec p1/08: `400` `INVALID_QUERY`). `--sort` sends `sort` as given, `--fields` sends `fields[<collection>]`, `--include` sends `include`. | yes | The grammar is the server's (spec p1/08, p2/40); the CLI only names fields it knows. |
| C11 | **A secret never goes on the command line.** A field whose descriptor has `writeOnly: true` or `classification: "secret"` (spec p2/21) refuses a `--set` value (`SECRET_ON_COMMAND_LINE`, exit 2, before any request). Its value comes from `--set-stdin <field>` (one line from standard input, no echo on a terminal; one `--set-stdin` per run) or from a `--data @file`. The value is never printed, not in `--verbose`, and not in an error. | yes | spec p5/19 C5's rule (an argument is visible to every process on the machine) applied to secret fields. |
| C12 | **Writes.** `create` sends `POST /api/<collection>`; `update` sends `PATCH /api/<collection>/<id>` with only the fields given (R4), and `--if-match <etag>` adds `If-Match` (spec p1/08 R5: `409` `STALE_WRITE`, exit 5). `delete` is dangerous (R5) and sends `DELETE`. A collection whose definition has `readOnly: true` is still sent the write, and the server's `403` `READ_ONLY_COLLECTION` answers (C2). A config-type collection (`kind: config`) works through these commands as through the record API, and the CLI says on stderr that `kelta config <type> apply` (slice 20) is the way to change configuration. | yes | The record API is the one write path (spec p1/08); slice 20 keeps configuration in plan/apply. |
| C13 | **Search.** `records search <text>` sends `GET /api/_search?filter[text]=<text>` with `--size` as `page[size]`. The server owns the minimum and maximum length (`search.query.min-length`, `max-length`: a short text answers an empty page, spec p2/32 R3), the clamp (100) and the ranking; the CLI does not check the length. Text columns: collection, display value (the hit's `meta.label`), id, rank (the hit's position in the answer: a hit carries no score). | yes | R6's limits are settings now (rule 1); `q` and `limit` are gone (spec p2/32 C1). |
| C14 | **Help comes from the definition.** `records create <collection> --help` and `records update <collection> --help` print the static help, then, when the profile has a session, the collection's writable fields: name, type, `required`, `enum`, reference target. Without a session, or when the read fails, they print the static help and one line saying how to see the fields; `--help` never fails on it and never refreshes a session it does not need. | yes | The fields are data; an agent reads them where it reads the flags (slice 22's manifest adds examples). |

### Flow runs

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **`flow-runs`, not `flows execute`.** The group is named after its resource, `flow-runs` (spec p3/03), because `flows` is a config type (slice 20's `kelta config flows …`). `start <flow>` takes a flow's `name` or id: a name is resolved with `GET /api/flows?filter[name][eq]=<name>&fields[flows]=name,active,inputSchema,trigger`; none is `FLOW_NOT_FOUND`, exit 4. It sends `POST /api/flow-runs` with `relationships.flow` and `attributes.input` (default `{}`) and `test` with `--test`. Today: `flows execute <flowId>` (`flows.ts:194`). | yes | Guiding rule 1: names follow Kelta Next's resources. |
| C16 | **The input is typed from the flow's `inputSchema`.** `--input <json>` (JSON, `@file` or `-`) gives the whole input; `--set <key>=<value>` (repeatable) sets one top-level property, coerced by that property's JSON Schema `type` (`integer`, `number`, `boolean`, `object` and `array` as JSON, `string` as given, `null` literal), merged over `--input`. A key the schema's `properties` lacks is refused `UNKNOWN_FIELD`, exit 2, when the schema sets `additionalProperties: false`; otherwise it is sent as a string. A flow without `inputSchema` takes `--set` values as strings. The server checks the input (spec p3/03 C2, `400` at `/data/attributes/input/…`). | yes | Design call 8: the flow's own schema is the source. |
| C17 | **`--record <collection>:<id>`** sends `relationships.record` for a flow whose trigger names a collection (spec p3/07 C9, p3/12 C8); the server refuses it for any other flow (`400` `recordNotAllowed`). | yes | A record flow launched by hand runs against a record. |
| C18 | **`--wait` waits for a final status.** It polls `GET /api/flow-runs/<id>?fields[flow-runs]=status,output,error,waiting,finishedAt` at 1 s, doubling to at most 5 s, until `SUCCEEDED`, `FAILED` or `CANCELLED` (spec p3/03), or `--timeout <seconds>` (default 300, 1–3600). `SUCCEEDED` prints the run and its `output`, exit 0. `FAILED` prints the run and its `error` and exits 1 with `FLOW_RUN_FAILED`; `CANCELLED` exits 1 with `FLOW_RUN_CANCELLED`; each error's `meta.runId` is the run id. The timeout exits 1 with `WAIT_TIMEOUT`, says the run goes on, and names its id; a `WAITING` run is not final, and the text output shows what it waits for (`waiting`). An interrupt (`SIGINT`) stops the polling, not the run. | yes | R9's `--wait`; a script needs the outcome in the exit code. |
| C19 | **Read, cancel, retry.** `list` sends `GET /api/flow-runs` with `--flow <name or id>` (resolved as C15) as `filter[flow]`, `--status` as `filter[status]`, `--test` as `filter[test]=true`, newest first (`sort=-queuedAt`), and C5–C7. `get <id>` reads one run; `--steps` also reads `GET /api/flow-runs/<id>/steps` (every page). `cancel <id>` is dangerous and sends `PATCH` `status: CANCELLED` (`409` `FLOW_RUN_FINAL`, exit 5). `retry <id>` sends `POST /api/flow-runs` with `relationships.retryOf` and `--mode full|from-failure` (default `full`), and takes `--wait` as `start` does. | yes | R10–R13 on spec p3/03's API: launch and retry are creates, cancel an update. |

### Users and tokens

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C20 | **Users are records.** Listing, reading and changing users (`status`, `profile`, …) is `kelta records list|get|update users` (spec p1/06 Users contract; `DELETE` is the server's `403`). The `users` group holds only what is not record CRUD: `invite`, `reset-password`, `claim-link` and `sign-ins`. Today: `users list`, `users get` (`users.ts:7-56`). | yes | One way to do one job; no alias per collection. |
| C21 | **A user argument.** `<user>` is a user id (UUID) or an email: an email is lower-cased and resolved with `GET /api/users?filter[email][eq]=<email>&fields[users]=email,status`; none is `USER_NOT_FOUND`, exit 4. With `--tenant` (C24) only an id is taken, since another tenant's users are not readable through `/api/users` (an email: `INVALID_ARGUMENTS`, exit 2). | yes | People know emails; ids are exact. |
| C22 | **Invite and reset are delivery requests.** `users invite <user>` sends `POST <issuer>/user-invitations` (`userId`); `users reset-password <user>` (dangerous: it ends the user's sessions and forces a change, spec p2/17) sends `POST <issuer>/admin-password-resets`. Both are credential-issuing (C4). The answer is `202` with `state: PENDING` and `expiresAt`: the CLI prints the operation id and says the mail is queued, not delivered. A user who is not eligible is the server's `400` or `409` (C2). Today: `POST /api/admin/users/{id}/invite` and `/reset-password` (`users.ts:58-121`). | yes | The platform's invitation and reset are kn-identity's sealed link deliveries (spec p2/17); there is no second path. |
| C23 | **`users claim-link <user>`** (dangerous) sends `POST <issuer>/claim-links` and prints the link (the answer's `url`) once on stdout, or, with `--out <path>`, writes it to that new file, created exclusively with mode `0600` (an existing path is refused, `FILE_EXISTS`, exit 5) and prints only the path. The link is never in `--verbose`, a log or an error. Credential-issuing (C4). | yes | The only way to give a user without a credential a first one by hand (spec p1/09a); a terminal job for an operator with no mail relay. `--out` keeps the link out of terminal history, like `kn bootstrap --claim-link-out`. |
| C24 | **`--tenant <slug or id>`** on `users invite`, `reset-password` and `claim-link` sends `tenantId` in the body: a platform admin acting on another tenant's user (spec p2/17, p1/09a: "a grant holder's link only by a platform admin"). A slug is resolved with `GET /api/admin/tenants?filter[slug][eq]=<slug>` (a platform route: a non-admin gets the server's `403`, exit 1); none is `TENANT_NOT_FOUND`, exit 4. | yes | One mechanism for every platform command that names a tenant. |
| C25 | **`users sign-ins <user>`** lists `GET /api/audit-events?filter[category][eq]=sign-in&filter[user][eq]=<id>&sort=-occurredAt` (spec p2/11 C3), with C5–C7. Successes and failures both show, with the reason. Today: API activity from `login-history` (`users.ts:158-180`). | yes | spec p2/11 C2, C3: sign-in history is the audit log's sign-in category. |
| C26 | **`tokens`, own or a user's.** `tokens list|create|revoke` act on the caller's own PATs (`/api/me/tokens`); with `--user <user>` (C21) on that user's (`/api/admin/users/{id}/tokens`, needs `MANAGE_USERS`). `list` shows id, name, `tokenPrefix`, `createdAt`, `expiresAt`, `lastUsedAt`, never a token. `revoke <id>` is dangerous. Today: `token …` and `users token-create` (`token.ts`, `users.ts:123-156`). | yes | One group for one resource. |
| C27 | **`tokens create`** sends `name` (`--name`, required) and `expiresAt`: `--expires-at <RFC 3339>`, or `--expires-in <days>` (an integer ≥ 1) as now plus that many days, default 30. The server checks the lifetime against `pat.max-lifetime-days` and the live count (spec p2/01: `400` `maxValue`, `409` `TOO_MANY_TOKENS`); the CLI has no 365 cap of its own. Credential-issuing (C4). `--user` makes it dangerous: an admin mints a token that acts as someone else. Today: `--expires-in` 1–365, default 90 (`token.ts:36-66`). | yes | The limits are settings (rule 1, C2). A default shorter than the platform's usual maximum fits more tenants' settings and is the safer default. |
| C28 | **A minted token is printed once, on stdout only.** Text prints the token alone on stdout and, on stderr, its id, expiry and "it is not shown again"; JSON prints the server's document (which holds the token). The token never reaches `--verbose`, a log, the config, an error or the secret store: `tokens create` does not sign the profile in with it (that is `auth login --with-token`, spec p5/19 C5). | yes | spec p5/19 C15: a token in an answer body is that answer's data; nowhere else. |

### Quotas, tenants and audit

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C29 | **Quotas are settings** (spec p2/06 C1, C7). `quotas list` reads `GET /api/admin/settings?filter[category][eq]=quota` (needs `VIEW_SETUP`): key, limit (`null` is "no limit"), where it comes from (`source`: platform, tier or tenant), and `meta.usage`. With `--tenant <slug or id>` (a platform command, C24's resolution) it reads `GET /api/admin/tenants/{id}/settings?filter[category][eq]=quota`. Today: `GET /api/governor-limits` (`limits.ts:7-17`). | yes | One settings API (spec p2/06 C7). |
| C30 | **Only a platform admin sets a quota, per tenant.** `quotas set <key> <limit|none> --tenant <t>` and `quotas clear <key> --tenant <t>` (both dangerous) need `--tenant` (else `INVALID_ARGUMENTS`, exit 2): a tenant cannot change its own quotas (spec p2/06 C14, `protected`). The CLI first reads `GET /api/admin/tenants/{id}/settings/{key}` and refuses a key whose `category` is not `quota` (`NOT_A_QUOTA`, exit 2): the command is not a general settings writer. `set` writes the tenant-scope value through `/api/admin/tenants/{id}/setting-values` (a `PATCH` of the tenant's existing value, else a `POST`), `none` writing `null`; `clear` deletes the tenant's value, so the tier's or platform's applies. `<limit>` is an integer ≥ 0. Today: `PUT /api/governor-limits` with a raw map (`limits.ts:38-56`). | yes | spec p2/06 C7, C14. |
| C31 | **Tenants** (platform commands; `/api/admin/tenants`, spec p1/06). `tenants list [--status]`, `tenants get <slug or id>`, `tenants create --slug --name [--tier <code>] --admin-email [--admin-first-name] [--admin-last-name]` and `tenants update <slug or id> [--name] [--tier <code>] [--status <status>]`. `--tier` is the tenant's `edition` (spec p2/06: a tenant's tier; today's `limits set-tier`, `limits.ts:19-36`). An `update` that changes `--status` is dangerous. `create` prints the tenant and the first admin's id (`meta.adminUserId`); `--claim-link-out <path>` then mints that admin's claim link (C23's file rules, `tenantId` the new tenant) so the operator can hand over the first sign-in; a failure there leaves the tenant created, says so, and exits 1 (a rerun is `users claim-link <id> --tenant <slug> --out <path>`). | yes | R20's job, getting a new tenant's admin in, is the claim link: it gives the admin their own credential, where today's bootstrap PAT lets the operator act as them (→ Not ported). |
| C32 | **Audit.** `audit events` lists the tenant's audit log, `GET /api/audit-events` (spec p2/11; needs `MANAGE_USERS`), newest first, with `--category`, `--type` (`filter[eventType]`), `--user` (C21), `--since` and `--until` (`filter[occurredAt][gte]`, `[lt]`). `audit config` lists configuration changes, `GET /api/admin/config/audit` (spec p2/22), with `--type` (`filter[configType][eq]`), `--since` and `--until` (that route's `filter[since]`, `filter[until]`), keyset pages through `links.next` (C5). `audit platform` (a platform command) lists `GET /api/admin/audit-events`, with `--type`, `--tenant` (`filter[targetTenantId][eq]`, C24's resolution), `--since`, `--until`. `--since` and `--until` take RFC 3339 instants; anything else is `INVALID_ARGUMENTS`, exit 2. Today: `audit setup`, `audit security`, `audit logins` on three collections (`audit.ts`). | yes | spec p2/11 C3: one log; the config history is its own read (spec p2/22). |

### Errors

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C33 | **New CLI error codes** (kn-cli `src/errors.ts`, spec p5/19 C20's shape): `UNKNOWN_FIELD` 2, `INVALID_VALUE` 2, `FIELD_NOT_WRITABLE` 2, `SECRET_ON_COMMAND_LINE` 2, `NOT_A_QUOTA` 2, `SESSION_REQUIRED` 3, `FLOW_NOT_FOUND` 4, `USER_NOT_FOUND` 4, `TENANT_NOT_FOUND` 4, `FILE_EXISTS` 5, `NEXT_LINK_REFUSED` 1, `FLOW_RUN_FAILED` 1, `FLOW_RUN_CANCELLED` 1, `WAIT_TIMEOUT` 1, `WAIT_INTERRUPTED` 1 (C18's SIGINT: the run goes on). No new exit code. | yes | The README's exit table keeps spec p5/19's exits and names the new codes under them. |
| C34 | **Wrong tenant, expired or revoked token.** A token sent to another tenant's base URL is the server's `401` (spec p1/08: the assertion's `tid` is another tenant), exit 3; a revoked or expired PAT is `401`, exit 3; an OAuth session that cannot refresh ends with spec p5/19 C1's `SESSION_ENDED`, exit 3. A `401` on a write is never resent after the one refresh of spec p5/19 C1. A non-admin running a platform command gets the server's `403` `FORBIDDEN` `Platform admin required`, exit 1. | yes | spec p5/19 R12 and C1; these are the negative paths every command shares. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `records bulk` (`POST /api/operations`, all or nothing) | Atomic operations are `later` (`core.query.atomic-operations`, spec p2/40 D9). A loop of single writes would not be all or nothing; the command comes with that row. → `specs/p5/README.md` Rows moved out. | `records.ts:222-245`; inventory `core.query.atomic-operations` |
| `records semantic-search` | Moved out with `ai.semantic-search` (README → Rows moved out; kn-ai not planned). | `records.ts:274-298` |
| `warnIfCallerScoped` | Every collection is served by the one generic router with paging metadata (spec p1/08); no hand-written controller scopes a list. | `records.ts:28-53` |
| `flows list|describe|create|update|delete|webhook-url` | Slice 20: `flows` is a config type (spec p3/02), and the webhook URL is its computed `webhookUrl` (spec p3/14 C14). | `flows.ts:53-190`, `:254-270`, `:395-410` |
| `flows publish`, `flows versions` | No publish: every save is a version in the metadata history (spec p3/02 C4). | `flows.ts:363-393` |
| `users list`, `users get` | `records list|get users` (C20). | `users.ts:7-56` |
| `users portal-invite` | Spec p5/10 C12: a portal user is `records create users` with `userType` `PORTAL` (R4), and its invite is `users invite` (C22) on that user. No command of its own. → README Rows moved out. | `users.ts:73-105` |
| `tenants bootstrap-token` | A PAT minted as a tenant's admin lets the operator act as that person, and a PAT cannot be issued by a PAT session anyway. The job (getting a new tenant's admin in) is `tenants create --claim-link-out` and `users claim-link --tenant` (C31, C23). A platform admin manages any tenant through the `/api/admin/tenants/…` routes without its token. | `tenants.ts`; spec p2/01 C2 |
| `limits set` with a raw limits map | Each quota is a setting with a schema (spec p2/06 C1): `quotas set <key>`. | `limits.ts:38-56` |
| `notifications list` | In-app notifications are `later` (`notify.in-app-notifications`; README → Rows moved out, the MCP tools' row). → README. | `CLI/commands/notifications.ts` |
| `audit security` on `security-audit-logs`, `audit logins` on `login-history` | One audit log (spec p2/11 C3): `audit events`, `--category sign-in`, `users sign-ins`. | `audit.ts:39-43` |
| Signals to a waiting run, record history and diff, tier CRUD | No today's CLI command does them. The record API serves them to `kelta api` (spec p5/19 R13); a command waits for a user who needs it. | — |

## 5. Open questions

None for Craig: every choice above is a design call (README → Design calls 8). The two calls a
reviewer is most likely to question, with the reason kept:

- **`flow-runs` instead of `flows run`** (C15): slice 20 generates `kelta config flows …` from the config
  type, and a fixed verb inside a generated group would shadow a future config action.
- **`tokens create --expires-in` defaults to 30 days, not 90** (C27): the server's
  `pat.max-lifetime-days` decides the maximum, and a default above a tenant's maximum would fail
  every bare `tokens create` there.

## 6. Test map

### Internal (kn-cli unit tests, `fakeRuntime` and `FakePlatform`, spec p5/19 → Idioms)

`FakePlatform` gains the routes these commands call: `collection-definitions`, the record routes of
a fake collection with every field type C9 names (a reference, a `systemMaintained` and a
`writeOnly` field among them), `_search`, `flows`, `flow-runs` (with steps and a status script for
`--wait`), `users`, `audit-events`, `admin/config/audit`, `admin/audit-events`, `admin/settings`,
`admin/tenants` (with settings and setting values), the token routes and the three issuer routes. It
records every request, so a test asserts "no request".

| Rule | Test |
|---|---|
| C1 | `commands/routes.test.ts › every command's requests go to the tenant API or the recorded issuer` (each command once against `FakePlatform`, every request's origin and path prefix checked) |
| C2, R22, C34 | `commands/errors.test.ts › server errors pass through with their exit code` (`401` 3, `403` 1, `404` 4, `409` 5, `429` 5, `400` 1), `› a 401 on a write is not resent after the one refresh` |
| C3 | `http/issuer.test.ts › issuer routes use the profile's recorded issuer`, `› no redirect is followed`, `› Authorization is redacted in --verbose`, `› an environment connection reads config.json and discovery`, `› a mismatched discovery issuer is ISSUER_MISMATCH` |
| C4 | `commands/credentials.test.ts › each credential-issuing command refuses a PAT profile and a klt_ KN_API_TOKEN with SESSION_REQUIRED before any request` |
| C5, R2 | `commands/pages.test.ts › --all follows links.next through numbered and keyset pages`, `› a next link off the tenant API is NEXT_LINK_REFUSED and prints nothing`, `› a next link with a dot segment is refused` |
| C6, R2 | `commands/pages.test.ts › --max stops, warns once and exits 0`, `› --size is sent as page[size] unclamped`, `› one page says more rows exist` |
| C7, R8 | `commands/output.test.ts › json prints the document unchanged`, `› --all merges data and included without duplicates`, `› the text table is id, display field, then fields`, `› no rows`, `› a hidden field is absent` |
| C8 | `commands/segments.test.ts › empty, slash, backslash, control, dot and dot-dot are INVALID_ARGUMENTS before any request`, `› ids are percent-encoded as one segment`, `› records list me reads no /api/me` |
| C9 | `commands/records/coerce.test.ts › each field type coerces`, `› null on every type`, `› a bad integer, number or boolean is INVALID_VALUE`, `› a reference becomes a relationship with its target type`, `› UNKNOWN_FIELD names the nearest fields and sends nothing`, `› a systemMaintained field is FIELD_NOT_WRITABLE`, `› --data splits attributes and relationships and --set wins`; `commands/records/definition.test.ts › one definition read per run, no cache`, `› an unknown collection is exit 4` |
| C10, R1, R7 | `commands/records/filter.test.ts › field=value and field.op=value`, `› an unknown filter field is UNKNOWN_FIELD`, `› no = or an empty part is exit 2`, `› operator and value are sent as given`, `› sort, fields and include` |
| C11 | `commands/records/secret.test.ts › a writeOnly or secret field refuses --set`, `› --set-stdin reads one line without echo`, `› the value is in no output, verbose line or error` (a canary through `credentials/leaks.test.ts`) |
| C12, R4, R5 | `commands/records/write.test.ts › create posts, update patches only the given fields`, `› --if-match sends If-Match and STALE_WRITE is exit 5`, `› delete asks, --yes skips, no terminal refuses`, `› a read-only collection gets the server's 403`, `› a config collection write notes kelta config <type> apply` |
| C13, R6 | `commands/records/search.test.ts › filter[text] and page[size]`, `› no client length check`, `› the text columns` |
| C14 | `commands/records/help.test.ts › help lists writable fields with a session`, `› help without a session prints the static help and a hint`, `› help never refreshes or fails` |
| C15 | `commands/flowRuns/start.test.ts › a name resolves to the flow id`, `› an unknown flow is FLOW_NOT_FOUND`, `› --test sends test: true` |
| C16 | `commands/flowRuns/input.test.ts › --set coerces by the input schema`, `› an unknown key with additionalProperties false is UNKNOWN_FIELD`, `› without a schema values are strings`, `› --set merges over --input` |
| C17 | `commands/flowRuns/start.test.ts › --record sends the record relationship`, `› a malformed --record is exit 2` |
| C18, R9 | `commands/flowRuns/wait.test.ts › backs off from 1 s to 5 s`, `› SUCCEEDED exits 0 with output`, `› FAILED is FLOW_RUN_FAILED with the run id`, `› CANCELLED is FLOW_RUN_CANCELLED`, `› WAITING keeps waiting and shows the wait`, `› --timeout is WAIT_TIMEOUT and names the run`, `› SIGINT stops polling only` (fake clock) |
| C19, R10–R13 | `commands/flowRuns/read.test.ts › list filters by flow, status and test, newest first`, `› get --steps reads every page`, `› cancel is dangerous and patches CANCELLED`, `› FLOW_RUN_FINAL is exit 5`, `› retry posts retryOf with the mode`, `› retry --wait` |
| C20, C21 | `commands/users/user.test.ts › an email is lower-cased and resolved`, `› none is USER_NOT_FOUND`, `› --tenant takes only an id` |
| C22, R14, R15 | `commands/users/delivery.test.ts › invite posts user-invitations to the issuer and prints the operation id`, `› reset-password is dangerous`, `› the answer says queued, not delivered` |
| C23 | `commands/users/claimLink.test.ts › prints the link once on stdout`, `› --out creates a 0600 file exclusively and prints only the path`, `› an existing --out path is FILE_EXISTS`, `› the link is in no verbose line, log or error` |
| C24 | `commands/tenantRef.test.ts › a slug resolves through the admin tenants list`, `› none is TENANT_NOT_FOUND`, `› an id passes through`, `› --tenant sends tenantId` |
| C25, R16 | `commands/users/signIns.test.ts › filters category sign-in and the user, newest first` |
| C26, R17, R18 | `commands/tokens.test.ts › own routes without --user, admin routes with it`, `› list shows no token`, `› revoke is dangerous` |
| C27 | `commands/tokens.test.ts › --expires-in is now plus days, default 30`, `› --expires-at is sent as given`, `› no client cap`, `› --user makes create dangerous` |
| C28 | `commands/tokens.test.ts › the token is on stdout once, the notice on stderr`, `› json prints the document`, `› the store, config and verbose output hold no minted token` (`credentials/leaks.test.ts`) |
| C29, R19 | `commands/quotas.test.ts › list reads the quota category with usage`, `› --tenant reads the tenant routes` |
| C30, R19 | `commands/quotas.test.ts › set and clear need --tenant`, `› a key outside the quota category is NOT_A_QUOTA`, `› set patches the existing value else posts`, `› none writes null`, `› clear deletes the tenant value`, `› a negative or non-integer limit is exit 2` |
| C31, R20 | `commands/tenants.test.ts › list, get, create, update`, `› --tier is edition`, `› a status change is dangerous`, `› create --claim-link-out mints the admin's link into a 0600 file`, `› a failed link after a create says the tenant exists and exits 1` |
| C32, R21 | `commands/audit.test.ts › events filters category, type, user and time`, `› config pages by links.next`, `› platform filters by tenant`, `› a non-RFC-3339 --since is exit 2` |
| C33 | `errors.test.ts › every new code has its exit` |

### Black-box (`acceptance/platform-modules/tests/cli-commands.spec.ts`, `forSlice('p5/21')`)

The cases run the binary the stack serves, as spec p5/19's do (`support/cli.ts`): each in its own
config directory with the file store. A case that needs a session signs tenant A's admin in through
the browser (`login`); the others connect with `KN_BASE_URL` and `KN_API_TOKEN`. Each case writes
only a collection, a flow and users it creates, with unique names, and removes them at the end.
Every token a case mints or the CLI prints is registered with the run's secret inventory.

| Rule | Case |
|---|---|
| C9, C10, C12, R1, R3, R4 | `records round trip: create with typed --set values, get, list with a filter, update and delete` |
| C9 | `an unknown field is refused with exit 2 and nothing is written` |
| C9, C34 | `an unknown collection exits 4` |
| C5, C6, C7, R2 | `--all follows links.next across pages and --max stops with a warning` |
| C12, R5 | `records delete without --yes and no terminal exits 2 and the record stays` |
| C13, R6 | `records search finds a record by its display value` |
| C15, C16, C18, R9 | `flow-runs start --wait prints the output of a succeeded run` |
| C18 | `flow-runs start --wait of a failing flow exits 1 FLOW_RUN_FAILED with the run id` |
| C19, R10–R13 | `a waiting run is listed, read with its steps, cancelled, and retried` |
| C26, C27, C28, R17 | `tokens create prints the token once, list shows it without the token, revoke ends it` |
| C4 | `tokens create on a PAT connection exits 3 SESSION_REQUIRED and mints nothing` |
| C21, C22, R14 | `users invite queues an invitation for a new user` |
| C23 | `users claim-link --out writes the link to a new 0600 file` |
| C25, R16 | `users sign-ins lists the admin's own sign-in` |
| C29, R19 | `quotas list shows each quota with its limit, source and usage` |
| C32, R21 | `audit events --category sign-in and audit config list newest first` |
| C34 | `a tenant admin running tenants list exits 1 with the server's 403` |
| C34 | `a member running audit events exits 1 with the server's 403` (skips without `MEMBER_TOKEN`) |
| C34 | `tenant A's token against tenant B's base URL exits 3` (skips without `TENANT_B_BASE_URL`) |
| C34 | `a revoked token exits 3` |
| C24, C30, C31, C32, R19, R20 | `a platform admin creates a tenant with a claim link, sets its tier and a quota, clears it, and reads the platform audit` (skips without `PLATFORM_BASE_URL` and `PLATFORM_TOKEN`) |

C1, C3, C8, C11, C14, C17 and C33 are internal rules: the unit tests above cover them, since the
black-box cases cannot see which requests were not sent.

## 7. Contracts touched

None. Every command calls a route kn-protocol already has: `openapi/core/records.yaml`,
`collections.yaml`, `search.yaml`, `flow-runs.yaml`, `tokens.yaml`, `settings.yaml`,
`tenant-settings.yaml`, `platform-admin.yaml`, `audit.yaml`, `config-audit.yaml`, and
`openapi/identity/admin.yaml`. The `audit-events`, `users` and `flows` reads are the record API
(`records.yaml`) on system collections.

## 8. Docs to update

- kn-cli `CLAUDE.md`: the map gains `src/commands/records/`, `flowRuns/`, `users/`, `tokens.ts`,
  `quotas.ts`, `tenants.ts`, `audit.ts`, the shared list helpers (C5–C7) and `src/http/issuer.ts`
  (C3, a security path).
- kn-cli `README.md`: the commands, the `--set` coercion table, `--all` and `--max`, the new error
  codes.
- `acceptance/platform-modules/README.md`: the new file, its environment (`MEMBER_TOKEN`,
  `TENANT_B_BASE_URL`, `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` as the other suites read them) and the
  inventory table.
- Inventory rows `cli.record-commands`, `cli.flow-commands`, `cli.admin-commands`: `built:` notes
  when built, with the parts moved out (§4).
- This status line; `specs/p5/README.md` row 21 and Rows moved out.
