# P2.10 — `@kn/sdk`

> **Delivery update (2026-11-02):** Partially implemented. kn-protocol#43 and kn-core#58 supply contracts and collection schemas/definitions. The generator/core record foundation (kn-sdk-web#15) and typed query builder (#16) are merged after green CI. Document helpers (#17) are merged. HTTP/PAT refinements (#18) are merged after green CI. Schema sources and the checked Node CLI (#19) are merged after green CI. Typed record helpers (#20) and public base-URL parsing (#21) are merged after green CI; #22 corrects nullable array-item typing. The pure/React entry split, optional React peers, renamed useCollectionDefinition hook and blocks/shell/setup shared-facade migration are merged in kn-sdk-web#23 and kn-shell#23 after green CI. Typed React bindings on records(), retirement of the old protocol record aliases and integrated Node/browser acceptance remain. No new tags/releases until Phase 2 completion.
>
> **Status:** Partially implemented (security: kn-sdk-web `packages/sdk/src/http/**`; the generator writes
> code into a developer's build, → G9)
> **Repos:** kn-sdk-web (`@kn/sdk`); kn-core (the collection schema on `collection-definitions`,
> the definitions list); kn-protocol (contracts, kelta-io/kn-protocol#29); kn-shell (the import
> paths); kn-dev (`acceptance/metadata-contract/`) · **Extractor session:** subagent of the kn-dev
> orchestrator session, 2026-11-02 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` (the jobs only:
> compatibility with today's Kelta is dropped). Paths: `WEB/` = `kelta-web/packages/sdk/src/`,
> `CLI/` = `kelta-web/packages/cli/src/`.

Terms: **the client** is `@kn/sdk`'s HTTP client (`packages/sdk/src/http/`, a rule-10 path);
**the generator** is `@kn/sdk/codegen`; **a collection schema** is the JSON Schema spec p2/08's
generator writes for one collection (→ The collection schema); **the record form** is a record as
the record API serves it (spec p2/40 → Resources); **spec 40** is
[`40-jsonapi-conformance.md`](40-jsonapi-conformance.md), whose rule numbers (rule 1–10) and
design calls (D1–D10) are used as defined there; **spec 08** is
[`08-config-schemas-graph.md`](08-config-schemas-graph.md).

## 1. Scope

Inventory rows: `sdk.client`.

Today's `@kelta/sdk` does four jobs for its users: (1) a typed client for the record API (CRUD,
filters, sort, paging, sparse fieldsets, `include`) used by the console, the components, the CLI
and external scripts (`WEB/client/KeltaClient.ts`, `WEB/resources/ResourceClient.ts`,
`WEB/query/QueryBuilder.ts`); (2) tokens, retries and typed errors (`WEB/auth/TokenManager.ts`,
`WEB/errors/index.ts`); (3) an admin client, one hand-written method per admin endpoint
(`WEB/admin/AdminClient.ts`, 2 658 lines); (4) TypeScript types for a tenant's collections,
generated from the tenant's live OpenAPI document (`kelta sdk types`, `CLI/commands/sdk.ts:22-40`,
`WEB/cli/`).

Phase 1 built `@kn/sdk` v0 (spec p1/11 → Catalog v0): the client (destination rule, timeouts,
read retries, `401` refresh-once, `ETag`, the error type), untyped JSON:API reads and writes, the
spec p1/08 query builders and React Query hooks, used by kn-shell and `@kn/blocks`. This slice
makes it v1, the whole of `sdk.client`:

1. **JSON:API 1.1 exactly** on the client side of spec 40: media type, documents, `include` and
   compound documents, `fields[TYPE]`, multi-key `sort`, `page[…]` and `meta.page`, pagination
   links, error objects with all three `source` kinds.
2. **Typed records.** One record API for every collection, typed per collection by a type map
   that generated code fills (→ Typed records). Config types are collections, so the admin client
   is not ported: the same typed records do its job (→ §4).
3. **Generated types from the collection schemas** (spec 08 → Handoffs, slice 10): kn-core serves
   every collection's schema on its `collection-definitions` resource; the generator turns schemas
   into record types, for core's config types at kn-sdk-web's build and for a tenant's
   collections on demand (`kn-sdk-types`).
4. **Outside the browser.** The same client runs in Node 24 with a PAT (spec p2/01), so scripts,
   CI and the Phase 5 CLI use it; React stays a separate entry.

It moves no gate suite of its own. Its black-box cases are in `acceptance/metadata-contract/`
(the server half: the collection schema and its agreement with the record API); the client is
tested by kn-sdk-web's unit tests, and end to end by `acceptance/ui/` through the shell, which
uses nothing else to call the API.

**Depends on** 08 (the generator, the `x-kn-` vocabulary) and 40 (the routes and shapes the client
speaks). Spec 40's build adapts v0 to the moved routes (its § Fixes 6); this slice owns the
client's JSON:API rules as a whole and their tests, and builds v1 on top.

## Design

### Packages and entry points

`@kn/sdk` (kn-sdk-web `packages/sdk`, MIT, TypeScript source as today) has three entry points:

| Entry | Contents | Runs in |
|---|---|---|
| `@kn/sdk` | the client (`createApiClient`, `ApiSession`, `tokenSession`), `ApiError` and `classifyError`, the JSON:API types and helpers, the query builder, `records()`, paging, `CollectionTypes` and core's generated types | browser and Node 24; no React, no Node built-in |
| `@kn/sdk/react` | `ApiProvider`, `useApi`, the hooks (`useRecords`, `useRecord`, `useCollectionDefinition`, `useCreateRecord`, `useUpdateRecord`, `useDeleteRecord`, `useFieldTypes`) and `recordKeys` | browser |
| `@kn/sdk/codegen` | `generateTypes()` (pure), `schemasFromApi()`, `schemasFromDir()` (Node), the `kn-sdk-types` command | Node 24 |

React and TanStack Query become optional peers (`peerDependenciesMeta`): a Node consumer installs
neither. `@kn/blocks` and kn-shell import the hooks from `@kn/sdk/react` (an import-path change in
both; kn-shell's `package.json` bump is its usual security-path PR).

### The client (security path)

v0's rules stay (spec p1/11 → HTTP client): paths under `/api/` only with the `/{slug}` prefix
added by the client, `Authorization` only to `{origin}/{slug}/api/…`, a timeout on every call
combined with the caller's signal, read retries on `503`, timeouts and network failures (at most
3, `Retry-After` honored, capped at 10 s), never a retried write, one refresh after a `401` with a
session, `credentials: 'omit'`, `redirect: 'error'`, `referrerPolicy: 'no-referrer'`. v1 changes
or adds:

- **H1. Media type.** Every request sends `Accept: application/vnd.api+json` (no parameter); a
  request with a body sends `Content-Type: application/vnd.api+json` (no parameter) and a body
  that is a JSON:API document (`{"data": …}`). The client sends no `ext` and no `profile`.
- **H2. Methods.** `GET`, `POST`, `PATCH`, `DELETE`. `ApiClient.put` goes (spec 40 A12).
- **H3. Responses.** A body is parsed only when the response's media type (type and subtype,
  case-insensitive, parameters ignored) is `application/vnd.api+json`. A `2xx` with a body is
  handed on only when it is a JSON:API document: an object with `data` or `meta`, without
  `errors`. Anything else (`application/json`, HTML from a misrouted path, a JSON array, an
  object with `errors`) is `ApiError` `kind: 'http'`, code `INVALID_RESPONSE`, never data. `204`
  is `data: undefined`.
- **H4. Errors.** A non-`2xx` JSON:API body's `errors` become the `ApiError`'s objects with
  `status`, `code`, `title`, `detail`, `source` (`pointer`, `parameter` or `header`) and `meta`;
  `ApiErrorObject` is generated from kn-protocol's error document schema, not written by hand. A
  non-`2xx` that is not JSON:API (a proxy's `502` page) is an `ApiError` with no objects and the
  status. Nothing in an `ApiError` (message, fields, `JSON.stringify`) holds a request header.
- **H5. Links.** A link is followed only when it resolves (against the client's origin) to the
  client's origin, with no userinfo or fragment, to a path under `/{slug}/api/` (spec 40 D8). A
  path-absolute `/{slug}/api/…` and a same-origin absolute URL are accepted; v0's slugless
  `/api/…` link is refused (`refused`, never fetched), as is every other value. The followed
  request keeps the link's query exactly.
- **H6. Origin.** `createApiClient` refuses (`TypeError`) an `origin` that is not `https:`,
  except `http:` on a loopback host (`localhost`, `*.localhost`, `127.0.0.1`, `[::1]`): a token
  never travels in clear text off the machine. The browser passes `window.location.origin`; a
  script passes its base URL's origin (→ Outside the browser).
- **H7. `tokenSession(token)`.** An `ApiSession` over a fixed token (a PAT): `accessToken()`
  returns it, `refresh()` resolves `false`, `unauthorized()` calls an optional callback. A `401`
  then surfaces as `ApiError` `401` after `unauthorized()`, with no retry.
- **H8. Classification.** `classifyError` adds: `403` `CLIENT_ID_UNSUPPORTED`, `409`
  `TYPE_CONFLICT` and `ID_CONFLICT`, `406`, `415` and `400` with `source.header` are `other`
  (defects in the caller, never "access denied" or a field error); `400` with
  `source.parameter` is `invalid-query` whatever its code (spec 40 C15). The rest of spec p1/11's
  mapping stays.

### Documents

`@kn/sdk` exports the JSON:API types, generated from kn-protocol's `schemas/jsonapi/` document
schema (spec 40 P7) where they can be, else written once in `src/jsonapi.ts`:
`ResourceObject<T, A, R>`, `Identifier<T>`, `ToOne<T>` (`{data: Identifier<T> | null}`),
`ToMany<T>`, `Links`, `PageMeta` (`number`, `size`, `total`, `totalPages`, optional
`requestedSize`, `clamped`; spec 40 D5), `ResourceDocument<R>`, `CollectionDocument<R>` (with
`meta.page` and `links` `self`, `first`, `last`, `prev`, `next`), `ErrorDocument`.

Helpers (pure, `src/jsonapi.ts`):

- **`includedIndex(doc)`**: a map from `type` and `id` to the resource, over `data` and
  `included`.
- **`related(doc, resource, name)`**: the resource (to-one) or resources (to-many) a relationship
  names, from `doc`'s `data` and `included`; `undefined` when the relationship is `null`, absent
  or not included. Typed by the relationship's target (→ Typed records).
- **`ref(type, id)`**: an `Identifier`.

### Queries

One builder, `query<C>()`, makes the `[name, value]` pairs `ApiClient.get` takes (v0's
`filterParam`, `sortParam` and `pageParams` become its parts). It writes only:

| Member | Written as | Rule |
|---|---|---|
| `filter: {<field>: {<op>: value}}` | `filter[<field>][<op>]=<value>` per pair, in member order | operators are kn-protocol's `filter-operator` short forms (spec p1/08 R13); `in` takes an array, joined with `,` (R15); an `in` value containing `,` is refused before fetch (R15 splits it); a relationship filters by its name (`filter[owner][eq]=<id>`, spec 40 D6) |
| `sort: ['a', '-b']` | `sort=a,-b` | at least one key; duplicates refused |
| `page: {number, size}` | `page[number]`, `page[size]` | positive integers; `size` absent leaves the server's default |
| `fields: {<type>: [names]}` | `fields[<type>]=a,b` | one per type, the included types too; never plain `fields` (spec 40 A6) |
| `include: ['owner', 'owner.profile']` | `include=owner,owner.profile` | relationship paths |
| `params: {<name>: value}` | `<name>=<value>` | implementation parameters only: a name with a character outside `a-z` (`confirmDestructive`, `fromVersion`), else refused before fetch (spec 40 rule 2.3) |

The builder never writes another name, so a query the server must refuse (`400` rule 2.3) can only
come from a hand-built pair list. `URLSearchParams` encodes the pairs.

### Typed records

```ts
const invoices = records(client, 'invoices');
const page = await invoices.list({ filter: { status: { eq: 'open' } }, sort: ['-dueOn'], include: ['account'] });
const account = related(page.document, page.document.data[0], 'account'); // AccountsRecord | undefined
const created = await invoices.create({ attributes: { number: 'N-1' }, relationships: { account: ref('accounts', id) } });
await invoices.update(created.data.id, { attributes: { status: 'paid' } }, { ifMatch: created.etag });
await invoices.delete(created.data.id, { ifMatch: created.etag });
```

- **`CollectionTypes`** is an empty exported interface that generated code augments
  (`declare module '@kn/sdk' { interface CollectionTypes { invoices: {record; create; update} } }`).
  A collection name in it gets its types; any other name gets the untyped `ResourceObject`. One
  API, typed or not.
- **`records(client, name)`** returns `list(query?)`, `get(id, {include, fields}?)`,
  `create(body, {include}?)`, `update(id, body, {ifMatch, include}?)`,
  `delete(id, {ifMatch, confirmDestructive}?)`, `pages(query?)` and `allByKey(key, filters?)`.
  Paths come from `recordPath` (the id percent-encoded). Reads return the document and the
  `ETag` (`{document, etag}` for one resource).
- **Bodies.** `create` sends `{"data": {"type": <name>, "attributes", "relationships"}}`, never a
  `data.id` (spec 40 rule 6, `CLIENT_ID_UNSUPPORTED`); `update` sends `data.type` = the name and
  `data.id` = the URL's id (`TYPE_CONFLICT`, `ID_CONFLICT` cannot happen from the SDK). A
  relationship is written as linkage (`ref(type, id)` or `null`), typed so the target type must
  be the field's. `delete`'s `confirmDestructive: true` sends `?confirmDestructive=true` (spec 40
  C19).
- **Typing.** For a typed collection: `list`/`get` return its record type; `fields[<name>]`
  narrows the result's attributes and relationships to the names asked (`Pick`); `filter`,
  `sort` and `fields` names are the collection's attributes, relationships, `id` and the audit
  fields; `include` paths start with a relationship name; `create` and `update` take its create
  and update types.
- **Paging.** `pages(query)` is an async iterator of pages following `links.next` under H5, at
  most `MAX_PAGES` (100) pages. `allByKey(key, filters)` is v0's `fetchAllByKey` (keyset paging:
  every row read at most once while others write).
- **Config types are collections**: `records(client, 'ui-routes')` is how any config item is read
  or written through the record API, typed by core's generated types (→ Core's types). The
  config read API (`/api/admin/config/…`, spec 08) is read with `client.get` and the
  `@kn/protocol` types; the SDK adds no function per admin endpoint.

### React (`@kn/sdk/react`)

v0's hooks, typed through `CollectionTypes`, on `records()`. Renames for spec 40:
`useCollectionSchema` → `useCollectionDefinition` (`GET /api/collection-definitions/{name}`);
`useDeleteRecord`'s `force` → `confirmDestructive`. Query keys stay `recordKeys` (each starting
`['kn', slug]`); the queries keep `retry: false` (the client retries reads). The realtime
provider (spec p2/02) invalidates through `recordKeys`.

### Outside the browser

```ts
const client = createApiClient({ slug, origin, timeoutMs: () => 30_000, session: tokenSession(process.env.KN_TOKEN) });
```

Node 24's `fetch`, `AbortController`, `URL` and `Headers` are the browser's, so the client has no
Node-specific path. A script takes a base URL (`https://<host>/<slug>`), splits it into `origin`
and `slug` with `parseBaseUrl()` (refuses a path other than one slug segment, a query or a
fragment), and passes a PAT. The token comes from the environment, never from a command-line
argument (visible to every process).

### The collection schema (kn-core)

- **K1.** The `collection-definitions` resource (spec 40 → Non-resource endpoints) gains two
  attributes: `schema`, the collection's JSON Schema written by spec 08's generator
  (`core_metadata::schema::config_type_schema`, which "works for any collection definition"),
  and `schemaHash`, SHA-256 (lower-case hex) of its canonical compact form (spec 08 → Canonical
  serialization). kn-protocol: `collection-type-schema.v1` (the meta-schema), `collection-schema.v1`'s
  `schema` and `schemaHash` (kelta-io/kn-protocol#29).
- **K2.** For every collection, the generator's rules of spec 08 apply: one property per served
  field except the four audit fields (they are the record envelope, `openapi/core/records.yaml`)
  and server-only fields; `required`; `readOnly`, `x-kn-derived`, `x-kn-immutable`,
  `x-kn-ref` (a `LOOKUP`/`MASTER_DETAIL` is `by: "id"`), `$ref` for a JSON field with a schema.
  Root: `x-kn-type` always; `$id`, `x-kn-package`, `x-kn-natural-key` and its separator,
  `x-kn-personal` only when the collection has them (every config type; never a tenant's own
  collection, which has no package and is addressed by id).
- **K3.** A config type's collection schema is byte for byte its config type schema
  (`GET /api/admin/config/types/{type}`'s `schema`): one function, one document.
- **K4.** Every collection schema validates against `collection-type-schema.v1` and compiles
  alone with a JSON Schema 2020-12 validator (the `x-kn-` vocabulary registered).
- **K5. `GET /api/collection-definitions`**: a collection document of the active collections the
  caller may see (the same set as `GET /api/collections`; spec p2/14 narrows both to the caller's
  readable collections), sorted by `name` unless `sort` is sent. It admits `filter[name]`,
  `sort` (`name`), `page[…]`, `fields[collection-definitions]` and `include` (`collection`,
  `fields`), per spec 40 rule 2.3, and pages per rule 10 (default page 100, largest 1000). It is
  the generator's one read: one paged call, not one per collection. Each item is the resource
  `GET /api/collection-definitions/{name}` serves the same caller (its `relatedLists`, its field
  view, `formulaTimeZone`, its relationships), so a client may batch the definitions it needs as
  `filter[name][in]=a,b,c` (spec ops/request-latency E).
- **K6.** `schemaHash` changes exactly when `schema` does: a field added, removed, renamed or
  retyped, a constraint changed; two reads with no change between them give the same hash.
- **K7. The record form agrees with the schema** (the rule the generator relies on): a record
  resource of collection `c` has `attributes` = every property of `c`'s schema that is not a
  by-id `x-kn-ref`, plus `createdAt` and `updatedAt`; `relationships` = every by-id `x-kn-ref`
  property plus `createdBy` and `updatedBy`, each `{data: null}` or `{data: {type: <x-kn-ref.type>,
  id}}` (`users` for the audit two); each attribute value is `null` or valid against its property
  (a property in `required` is never `null`). With `fields[c]`, both are limited to the names
  asked (spec 40 rule 9).
- **K8.** A create whose body is built from the schema alone (each required property, a by-id
  reference as linkage) succeeds: the schema names everything a valid create needs, apart from
  rules no schema states (uniqueness, references that must exist, hooks).

### Generated types (`@kn/sdk/codegen`)

`generateTypes(schemas, options)` is pure: collection schemas in, one TypeScript module's text
out. Its rules:

- **G1. Names.** A collection's type prefix is its name in PascalCase, splitting on `-` and `_`
  (`ui-routes` → `UiRoutes`, `sales_orders` → `SalesOrders`). Two collections with one prefix
  (`a-b`, `a_b`) fail the generation, naming both. A collection name that does not match
  `^[a-z][a-z0-9_-]*$` or a property name that does not match `^[a-zA-Z][a-zA-Z0-9_]*$` fails it.
- **G2. Per collection** it writes `<P>Attributes`, `<P>Relationships`, `<P>Record`
  (`ResourceObject<'<name>', <P>Attributes, <P>Relationships>`), `<P>Create` and `<P>Update`,
  and one `CollectionTypes` member, in collection-name order (code points), properties in
  `x-kn-order`.
- **G3. Property → TypeScript** (by the schema, never by field-type name; a type spec p2/05 adds
  maps through its storage type in the schema already):

  | Schema | Type |
  |---|---|
  | `x-kn-ref` with `by: "id"` | a relationship `ToOne<'<x-kn-ref.type>'>` (not an attribute) |
  | `type: string` (`x-kn-ref` `by: "key"` included) | `string`; with `enum`, the union of its values as literals |
  | `type: integer` / `number` | `number` |
  | `type: boolean` | `boolean` |
  | `type: array` with `items` | the item's type `[]` |
  | `$ref` to an embedded kn-protocol schema whose `$id` `@kn/protocol` exports | that type, by name (a table `$id` → name, generated by kn-protocol's type generator) |
  | anything else (no `type`, `x-kn-schema-from`, an unknown `$id`) | `JsonValue` |

  `format` (`date`, `date-time`) stays `string`, with the format in the doc comment.
- **G4. Read shape.** An attribute is non-null when its property is in `required`, else
  `T | null`. `createdAt`, `updatedAt` (`string`) and the relationships `createdBy`, `updatedBy`
  (`ToOne<'users'>`) are added to every record.
- **G5. Create shape.** `readOnly` and `x-kn-derived` properties are left out; a `required`
  property is a required member, any other optional and nullable; relationships likewise.
- **G6. Update shape.** As create, every member optional, and `x-kn-immutable` properties left
  out.
- **G7. Docs.** Each property's `title` and `description` become its doc comment, with
  `readOnly`, `x-kn-immutable`, `format`, `default` and the bounds as tags.
- **G8. Deterministic.** The same schemas give the same bytes: no time, host or path in the
  output. The header names the generator's version and lists each collection with its
  `schemaHash`, so a diff shows which collections changed.
- **G9. No code from data.** Schema text reaches the output only as: identifiers that passed G1,
  string literals written with `JSON.stringify`, and doc comments in which `*/` is escaped
  (`*\/`) and line terminators (including U+2028 and U+2029) are normalized. A field description
  is tenant-editable text, and the output is compiled into a developer's application: a
  description or enum value must never end a comment or a literal.
- **G10. Core's types are not repeated.** `@kn/sdk` ships core's config types (→ Core's types)
  and their `$id`s. A schema whose `$id` is one of them is left out of the output; a schema with
  a core `x-kn-package` and an `$id` this SDK does not ship (a newer version) fails the
  generation: "this server serves `<$id>`; upgrade `@kn/sdk`". A system data collection (no
  `$id`, `users`, `tenants`) is generated like a tenant's.
- **G11. Sources.** `schemasFromApi(client)` reads K5's list (all pages, `fields` limited to
  `name`, `schema`, `schemaHash`); `schemasFromDir(dir)` reads every `*.schema.json` of a
  directory (kn-protocol's `schemas/config/types/`, or files a later tool writes).

**`kn-sdk-types`** (`packages/sdk/src/codegen/cli.ts`):

```
kn-sdk-types --base-url https://<host>/<slug> --out src/kn-types.ts   # token from KN_TOKEN
kn-sdk-types --schemas <dir> --out <file>
kn-sdk-types … --check                                                # exit 1 when <file> differs
```

`--token-env <NAME>` names another variable; a missing or empty token exits `2` before any
request. `--check` writes nothing and exits `1` when the file differs from the generation, so a
tenant application's CI fails on stale types. Exit `0` success, `1` a generation failure or a
stale file, `2` a usage error. It prints counts and names, never the token. It is TypeScript run by
Node 24's type stripping (erasable syntax only), so it runs from a kn-sdk-web checkout
(`pnpm --filter @kn/sdk types -- …`); Node does not strip types under `node_modules`, so a
consumer runs it through kn-cli (Phase 5, Bun) or the built JS of the npm publication (spec p1/11
Q4).

### Core's types

kn-sdk-web's `scripts/vendor-protocol.sh` also runs the generator over kn-protocol's
`schemas/config/types/` into `packages/sdk/src/generated/core.ts` (core's config types, with the
`CollectionTypes` members and the `$id` list of G10). A unit test runs it again and fails when the
committed file differs. kn-protocol's three hand-written record schemas `ui/ui-route.v1`,
`ui/ui-setup-category.v1` and `settings/setting-value.v1` are removed with their `@kn/protocol`
types (spec 08 → Publishing and versioning): kn-shell reads `UiRoutesRecord` and friends from
`@kn/sdk`. `ui/ui-route-target.v1` stays (the generated `ui-routes` type names it, G3).

## 2. Behavior to keep

The jobs of today's `@kelta/sdk`, as Kelta Next does them. Internal rules (kn-sdk-web unit tests)
and black-box rules (the server half) are both here; §6 says which is which.

| # | Rule | Reference |
|---|---|---|
| R1 | A client is made for one workspace (slug) and one origin, and adds the `/{slug}` prefix itself; a token from a provider (a session, or a fixed PAT) goes in `Authorization: Bearer` | `WEB/client/KeltaClient.ts:47-83` (`tenantSlug`, `tokenProvider`); spec p1/11 HTTP client |
| R2 | Reads retry transient failures (`503`, timeouts, network) a bounded number of times; writes never retry | `WEB/client/KeltaClient.ts:19-31`, `:75`; spec p1/11 (finding 10) |
| R3 | A `401` with a refreshable session refreshes once and resends once; a fixed token is never refreshed (H7) | `WEB/auth/TokenManager.ts:26-96` |
| R4 | List one collection with filters, multi-key sort, page number and size, sparse fieldsets and `include`; get one record with `include` and `fields` | `WEB/resources/ResourceClient.ts:27-80`, `WEB/query/QueryBuilder.ts:20-61` |
| R5 | Create, partial update and delete one record; an update carries `If-Match` when the caller has an `ETag` | `WEB/resources/ResourceClient.ts:86-160`; spec p1/11 |
| R6 | Every failure is one error type with status, code, detail, the error objects and the request id, classified for the UI (spec p1/11 → Errors) | `WEB/errors/index.ts:8-128` |
| R7 | Follow a list's `links.next` to read every page, bounded | `WEB/resources/ResourceClient.ts:27-52` (`pagination`); v0 `fetchAllPages` |
| R8 | A developer generates TypeScript types for every collection of their tenant with one command, authenticated, and regenerates after a schema change | `CLI/commands/sdk.ts:22-40`; `WEB/cli/generate-types.ts`, `WEB/cli/type-generator.ts:11-152` |
| R9 | The client runs outside the browser (scripts, CI, the CLI) with a PAT | `WEB/client/KeltaClient.ts` (axios, `tokenProvider`); `CLI/context.ts` |
| R10 | H1: requests send `Accept` and, with a body, `Content-Type` `application/vnd.api+json` without parameters | spec 40 rule 2, D2 |
| R11 | H3: a `2xx` body that is not a JSON:API document is `INVALID_RESPONSE`, never data; `204` is no data | spec 40 rules 1, 3 |
| R12 | H4: error objects keep `source.pointer`, `source.parameter` and `source.header`; no request header is ever in an `ApiError` | spec 40 rule 7; spec p1/11 finding 3 |
| R13 | H5: a link outside `/{slug}/api/` on the client's origin is refused before fetch; a followed link keeps its query | spec 40 D8, rule 10; spec p1/11 finding 3 |
| R14 | H6: an origin that is neither `https:` nor loopback `http:` is refused | spec p1/11 → Runtime config (the same rule for the issuer) |
| R15 | H8: `CLIENT_ID_UNSUPPORTED`, `TYPE_CONFLICT`, `ID_CONFLICT`, `406`, `415` classify as `other`; a `400` with `source.parameter` as `invalid-query` | spec 40 D10, C15 |
| R16 | The query builder writes only JSON:API families and implementation parameters; an `in` value with `,`, a duplicate sort key, plain `fields` or an all-lowercase implementation parameter is refused before fetch | spec 40 rule 2.3, A6; spec p1/08 R15 |
| R17 | `create` never sends `data.id`; `update` sends the URL's type and id; relationships are linkage with the target's type | spec 40 rule 6, A8–A10 |
| R18 | `related()` returns the included resource a relationship names, or `undefined`; `includedIndex` holds each `(type, id)` once | spec 40 rule 8 |
| R19 | K1, K5: `GET /api/collection-definitions` lists the active collections with `schema` and `schemaHash`, sorted by name, paged, with `filter[name]` | spec 08 → Handoffs (slice 10) |
| R20 | K3: a config type's collection schema equals its config type schema | spec 08 → Schema generation |
| R21 | K4: every collection schema validates against `collection-type-schema.v1` and compiles alone | kn-protocol#29 |
| R22 | K6: `schemaHash` is the SHA-256 of the canonical compact schema and changes exactly when the schema does | spec 08 → Canonical serialization |
| R23 | K7: every served record agrees with its collection's schema (attributes, relationships, nullability, values) | spec 40 → Resources, D6 |
| R24 | K8: a create built from the schema alone succeeds | spec 08 → Validator agreement |
| R25 | G1–G7: the generator's names and mapping | — (this spec) |
| R26 | G8: the same schemas give the same bytes; `--check` fails on a stale file | — |
| R27 | G9: no schema text leaves a comment or a literal | — |
| R28 | G10: core's shipped types are not repeated; a newer core schema fails with the upgrade message | — |
| R29 | `kn-sdk-types` reads the token only from the environment, prints no token, exits `0`/`1`/`2` | `CLI/commands/sdk.ts:22-40` |
| R30 | `generated/core.ts` equals the generator's output over the vendored kn-protocol schemas | spec 08 → Publishing |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Types come from the collection schemas (`collection-definitions`), not from a per-tenant OpenAPI document | yes (developer) | `core.query.openapi` is `later` (0 requests); spec 08 makes the schema the one source, so the SDK, the editors and the validator cannot disagree |
| C2 | No admin client: config types are collections, read and written with typed `records()`; other admin reads use `client.get` with `@kn/protocol` types | yes (developer) | same job, no second hand-written surface to drift (2 658 lines today) |
| C3 | Records stay JSON:API resources (`attributes`, `relationships`, `included`), not flattened objects | yes (developer) | spec 40: relationships are not attributes (D6); flattening loses linkage and `include` |
| C4 | No response validation library (Zod) at the boundary: H3's document check, the types, and the server-side conformance suite (spec 40) | no | the contract is checked where it is produced; a runtime schema per collection would ship tenant metadata to every browser |
| C5 | No discovery cache: the definitions list (K5) is read by the generator and by hooks through TanStack Query | no | one cache (TanStack Query) in the browser |
| C6 | React is its own entry (`@kn/sdk/react`); the core entry runs in Node | yes (developer) | scripts and the CLI must not install React |
| C7 | `ApiClient.put` removed; `fetchAllByKey` becomes `records().allByKey`; `useCollectionSchema` → `useCollectionDefinition`; `force` → `confirmDestructive` | yes (kn-shell, blocks) | spec 40 A12, A17, C19 |
| C8 | Slugless `/api/…` links are refused | yes | spec 40 D8 (links carry the slug) |
| C9 | `CLIENT_ID_UNSUPPORTED` (`403`) is not "access denied" | yes (UI) | it is a defect, not a permission |
| C10 | `collection-definitions` gains `schema`, `schemaHash` and a list route | yes (additive) | the generator's one read |
| C11 | The three hand-written record schemas leave kn-protocol; core's record types are generated | yes (`@kn/protocol` consumers) | spec 08 → Publishing |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `AdminClient` (collections, fields, picklists, layouts, flows, users, tenants, …) | C2; most of its endpoints are cut or merged in Phase 2 (p2 README → Cut or merged) | `WEB/admin/AdminClient.ts` |
| `listChildren`, `getChild` (sub-resource routes) | cut: a list filter on the reference field does it (p2 README → Cut or merged, slice 03) | `WEB/resources/ResourceClient.ts:166-200` |
| `update` as `PUT` | not a JSON:API method (spec 40 A12) | `WEB/resources/ResourceClient.ts:108` |
| Zod response schemas, `validation: true` | C4 | `WEB/validation/schemas.ts` |
| `discover()` and its TTL cache | C5 | `WEB/client/KeltaClient.ts:116-195` |
| OpenAPI parsing (`openapi-parser.ts`), `--no-requests`, `--no-responses` | C1; the output always has read, create and update types | `WEB/cli/openapi-parser.ts`, `WEB/cli/generate-types.ts:38-48` |
| The token passed as a CLI option or in a URL | R29 | — |
| OIDC token management in the SDK | the shell owns sign-in (spec p1/11 `src/auth/`); the SDK's seam is `ApiSession`; the CLI's sign-in is Phase 5 | `WEB/auth/TokenManager.ts` |

## 5. Open questions

Product calls only; the design calls are above.

- **Q1. The inventory row's decision.** `sdk.client` is `port` (reviewed). The jobs are kept, but
  the admin client and OpenAPI-based generation are cut (C1, C2). *Recommendation:* re-decide it
  `change`, `why`: "typed JSON:API records over the collection schemas (spec p2/10); config types
  replace the admin client". The row is left `port` in this PR.
- **Q2. Types without a live tenant.** A developer of a git-backed tenant (Guiding rule 10) may
  want types from the config repo in CI, with no tenant to call. The generator already reads
  schema files (`--schemas`). *Recommendation:* yes, later: `kn config schemas <tree> --out <dir>`
  writes the collection schemas of a config tree with kn-core's generator offline (the `kn`
  binary links kn-core), added with slice 20 (the tree format) or 37 (the git workflow). Phase 2
  generates against a dev tenant with a PAT, as `kn config plan` already needs one.

## 6. Test map

### Black-box (`acceptance/metadata-contract/tests/collection-schemas.spec.ts`, `forSlice('p2/10')`)

| Rule | Test |
|---|---|
| R19 | `› the definitions list holds every collection, sorted, with schema and schemaHash` |
| R19 | `› filter[name] and paging read the definitions list` |
| R20 | `› a config type's collection schema is its config type schema` |
| R21 | `› every collection schema is a collection type schema and compiles alone` |
| R19 (K2) | `› a tenant's own collection schema has no $id, package or natural key, and its lookup is a by-id reference` |
| R22 | `› schemaHash is the SHA-256 of the canonical compact schema` |
| R22 | `› schemaHash changes when a field is added, and only then` |
| R23 | `› every served record agrees with its collection schema` |
| R23 | `› a user collection's records agree with its schema, references as relationships` |
| R24 | `› a create built from the schema alone succeeds` |

### Internal (kn-sdk-web unit tests; Vitest)

| Rule | Test |
|---|---|
| R1, R9 | `http/client.test.ts › runs in Node with tokenSession` (a Vitest `node` environment project) |
| R2, R3 | `http/client.test.ts` v0 cases (kept); `› tokenSession's 401 calls unauthorized and never retries` |
| R10 | `http/client.test.ts › sends the JSON:API media type without parameters`, `› has no put` |
| R11 | `http/client.test.ts › a 2xx application/json body is INVALID_RESPONSE`, `› a 2xx object with errors is INVALID_RESPONSE`, `› a 2xx JSON array is INVALID_RESPONSE`, `› 204 is no data` |
| R12 | `http/errors.test.ts › keeps source.header`, `› an ApiError never holds the Authorization header` |
| R13 | `http/destination.test.ts › a slugless /api link is refused`, `› a link to another slug is refused`, `› a same-origin absolute link is reduced to its path and query` |
| R14 | `http/client.test.ts › refuses an http origin that is not loopback` |
| R15 | `http/errors.test.ts › classifies the spec 40 codes as other`, `› a 400 with source.parameter is invalid-query` |
| R16 | `query.test.ts › writes each family`, `› refuses an in value with a comma`, `› refuses a lowercase implementation parameter`, `› never writes plain fields` |
| R17 | `records.test.ts › create sends no id`, `› update sends the URL's type and id`, `› delete sends confirmDestructive` |
| R18 | `jsonapi.test.ts › related finds included resources`, `› includedIndex holds each resource once` |
| R4, R5, R7 | `records.test.ts › list, get, create, update, delete over the fake server`, `› pages follows next and stops at MAX_PAGES`, `› allByKey reads each row once while rows change` |
| R25 | `codegen/generate.test.ts › names`, `› a name collision fails`, `› the mapping table` (one fixture schema per row of G3), `› read, create and update shapes` |
| R25 | `codegen/compile.test.ts › the generated module type-checks against @kn/sdk` (`tsc` over the fixtures' output and a usage file with `@ts-expect-error` lines: a wrong relationship type, an unknown sort key, an immutable field in an update) |
| R26 | `codegen/generate.test.ts › the same schemas give the same bytes`; `codegen/cli.test.ts › --check exits 1 on a stale file` |
| R27 | `codegen/generate.test.ts › a description with */ stays in its comment`, `› an enum value with quotes and newlines is one literal` |
| R28 | `codegen/generate.test.ts › leaves out core's shipped types`, `› a newer core schema fails with the upgrade message` |
| R29 | `codegen/cli.test.ts › reads the token from KN_TOKEN`, `› a missing token exits 2 before any request`, `› never prints the token` |
| R30 | `generated/core.test.ts › core.ts is the generator's output over the vendored schemas` |
| C6 | `exports.test.ts › the main entry imports neither react nor node: modules` |

### Internal (kn-core)

| Rule | Test |
|---|---|
| K1, K3 | `core_authz::collection_definitions::tests::schema_is_the_generators` |
| K2 | `core_metadata::schema::tests::user_collection_schema` (no `$id`, no package, no audit property, a lookup as `x-kn-ref` `by: "id"`) |
| K5 | the route-table snapshot (the list route); spec 40's conformance suite covers its parameters |
| K6 | `core_authz::collection_definitions::tests::schema_hash_is_canonical_sha256` |

End to end: `acceptance/ui/` drives every page through the shell, which calls the API only through
`@kn/sdk`.

## 7. Contracts touched

- kn-protocol (kelta-io/kn-protocol#29): `schemas/metadata/collection-type-schema.v1.schema.json`
  (new); `config-type-schema.v1`'s `typeName` admits `_`; `collection-schema.v1` gains `schema`
  and `schemaHash`; `validate.mjs` step 10.
- kn-protocol, with the build: `GET /{slug}/api/collection-definitions` in `openapi/core/collections.yaml`
  beside spec 40's `collection-definitions` operations (`x-kn-caller: member`); the generated
  `$id` → type-name table of G3 (`generated/type-names.json`, from `generate-protocol-types.mjs`);
  the three record schemas removed (C11).
- No new error code.

## 8. Docs to update

- kn-sdk-web `CLAUDE.md` (package map: entries, `records`, `codegen`, `generated/`) and
  `.claude/docs/architecture.md`, `playbooks.md` (refresh the protocol types and core's types;
  run `kn-sdk-types`).
- kn-shell `CLAUDE.md` (imports from `@kn/sdk/react`; core types from `@kn/sdk`).
- kn-core `CLAUDE.md` / `.claude/docs/` (the collection schema on `collection-definitions`).
- `acceptance/metadata-contract/README.md` (the file, the rows, the vendored meta-schema).
- Inventory: `sdk.client` gets this spec's tests; this status line; `specs/p2/README.md` row 10.

## Handoffs

- **Slice 24 (field security):** a collection schema is a read path. A field the caller may not
  read is left out of its `schema` (and `schemaHash` is computed per caller's view), so generated
  types never name a hidden field.
- **Slice 14 (record authz):** K5's list holds only collections the caller may read.
- **Slice 29 (view runtime):** data sources read through `records()` and `query()`.
- **Slice 02 (realtime):** the provider invalidates `recordKeys`.
- **Phase 5 (kn-cli):** `kelta sdk types` calls `@kn/sdk/codegen` with the CLI's session; no second
  generator.
