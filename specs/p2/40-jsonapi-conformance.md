# P2.40 — JSON:API 1.1 conformance

> **Current contract:** Current resource linkage and caller IDs follow [P10/09 R14–R23 and R33](../p10/09-wire-ids.md). In particular, the aggregate `collection` relationship must serve its target `col_` wire ID and `/api/me` must serve the caller’s `usr_` ID. The current principal adds the profile fields of [P8/27](../p8/27-workspace-home-notifications.md) and organization relationships of [P9/02 R27](../p9/02-assignments-and-tokens.md).

> **Status:** 🟡 Built (releases cut), not yet pinned in `distribution.yaml` (2026-11-02; → §9 As built) (security: kn-core authz paths (`/api/me`, the platform tenant API), kn-identity, kn-edge's error answers, kn-sdk-web `packages/sdk/src/http/**`)
> **Repos:** kn-sdk-rust (new crate `kn-jsonapi`); kn-core; kn-identity; kn-edge; kn-protocol
> (OpenAPI, the JSON:API document schema, the lint); kn-sdk-web and kn-shell (the callers of
> the changed routes); kn-dev (`acceptance/api/`, the conformance suite) · **Extractor
> session:** subagent of kn-dev orchestrator session, 2026-11-02 · **Implementer session:** p2/40
> implementer (a session of its own, started by the orchestrator), 2026-11-02
> **Reference:** [JSON:API 1.1](https://jsonapi.org/format/1.1/) (final, 2022-09-30). Today's
> Kelta is not a reference here: compatibility with it was dropped (Craig, 2026-11-02).

Terms: **the spec** is JSON:API 1.1; **an API route** is any route under `/api/**` or
`/{slug}/api/**`, plus kn-identity's two JSON:API routes (→ Scope); **the layer** is
`kn-jsonapi`'s negotiation layer (→ Design). "Spec p1/08" is the record CRUD slice; its terms
(served field, write body, list grammar, error envelope) are used as defined there.

## 1. Scope

Inventory rows: none of its own. It re-checks the Phase 1 rows `core.query.record-crud`,
`core.query.list-query` and `core.query.error-envelope` (green; their tests change with this
slice) and every Phase 2 row whose slice adds an API route.

**The requirement** (Craig, 2026-11-02, verbatim): "make sure we are still following JSON:API
100%". The agent guide's rule 2 (kelta-io/kn-dev#131) makes it the rule: every HTTP API under
`/api/**` and `/{slug}/api/**` follows JSON:API 1.1 exactly. Shapes another standard mandates are
outside it: OIDC and OAuth 2.0 endpoints, JWKS, health and actuator probes, the realtime socket
(AsyncAPI), static UI files.

**What this slice does.**

1. **Audit** (§ Audit): every built API route (kn-core, kn-identity, kn-edge at `main` on
   2026-11-02) and every API route the Phase 2 specs define, against the spec. Result: **every
   one of kn-core's 37 built API routes** breaks at least one MUST, through four shared gaps
   (G1–G4) and route-level faults (A1–A25); so do the edge's refusals on API paths and
   kn-identity's two JSON:API routes. Ten operations in the Phase 2 specs (p2/01, p2/04, p2/08,
   p2/09a: S1–S9) are specified non-conformant; this PR corrects those specs.
2. **One implementation** (`kn-jsonapi` in kn-sdk-rust): media-type negotiation, query-parameter
   admission, document and error builders, link building. Today the error envelope alone has six
   renderers (core-api, core-authz, core-settings, kn-identity's `web.rs` and `claim.rs`, the
   edge); after this slice each service calls the crate (spec p1/10 Q11's "shared renderer").
3. **The fixes** to built code (§ Fixes), and the redesign of the non-resource endpoints as
   resources (§ Non-resource endpoints).
4. **A conformance suite** (§ Conformance suite) that runs generic checks against every API
   operation kn-protocol's OpenAPI lists, so every later route is checked without a test of its
   own; and **a kn-protocol lint** (§ The lint) that refuses an OpenAPI operation that is not
   JSON:API.

Wave 1: it needs only Phase 1, and the Phase 2 slices that add routes (01, 04, 08, 09a first)
build on its crate. Every later slice's routes are conformant by the definition of done
(p2 README).

**Scope of "API route".** `/api/**` and `/{slug}/api/**` on every service, and kn-identity's
`POST {issuer}/{slug}/claim-links` and `POST {issuer}/{slug}/auth/password/change`, which are
JSON:API documents today on the issuer base (design call D1; rule 2 names them, Q2 decided). Not in scope: `/internal/**` (never
reaches a client; plain JSON, kn-protocol `openapi/internal/`), the OIDC and OAuth routes,
`/auth/direct-login` (test only, OAuth-style), `/claim` (an HTML form), `/actuator/**`, `/ws/**`,
`/robots.txt`, `/ui/**`.

## Audit

Method: the route-table snapshots (kn-core `crates/kn-core/src/snapshots/kn_core__routes__tests__route_table.snap`,
kn-identity `crates/kn-identity/src/snapshots/kn_identity__routes__tests__route_table.snap`), the
edge's registry (`crates/kn-edge-core/package/routes.json`, `docs/routes.md`), the handlers, and
kn-protocol's OpenAPI, at kn-core `e3d25b9`, kn-identity `4f1a515`, kn-edge `cd1be4e`,
kn-protocol `5c12778`. No live stack: every finding below is read off the code that writes the
answer, with its file.

### Shared gaps (every API route)

| # | Spec rule broken | Where | Routes |
|---|---|---|---|
| G1 | **Responses are not always `application/vnd.api+json`** ("Servers MUST send all JSON:API data in response documents with the header `Content-Type: application/vnd.api+json`"). core-api answers `application/json` unless `Accept` names the JSON:API type (spec p1/08 R35, C31), records and the core fallbacks (`404`, `405`, `413`) included; the edge does the same for its refusals; `/api/me/*` and `/api/collections/{name}/schema` always answer `application/json` (`axum::Json`). | core-api `jsonapi.rs::wants_json_api`, `error.rs::Context::media_type`; core-authz `error.rs::json`; kn-edge-core `errors.rs::wants_json_api` | the 10 record routes, the core fallbacks, `/api/me/identity`, `/api/me/permissions`, `/api/collections/{name}/schema`, every edge refusal |
| G2 | **No media-type parameter rules.** A request `Content-Type: application/vnd.api+json` with a parameter other than `ext` or `profile` must be `415`; an `Accept` whose every JSON:API instance carries such a parameter must be `406`; an unsupported `ext` is `415`/`406`. core-api accepts any `application/json` or `application/*+json` with parameters ignored (R33) and never answers `406` (C31); core-authz, core-settings and kn-identity read the body without looking at `Content-Type` at all. | core-api `body.rs::content_type`; no check in core-authz, core-settings, kn-identity | all 37 core API routes, kn-identity's 2 |
| G3 | **Query parameters are not admitted by the spec's rules.** An all-lowercase name that is not a JSON:API parameter (`foo`, `from`, `to`), or one the endpoint does not support (`include`, `sort`, `page[…]` where unsupported), must be `400`. Only the record list refuses `include`; every other parameter is ignored everywhere, and core-authz and core-settings ignore `include` and `sort` too. | core-query `grammar.rs::parse` (ignores unknown names); core-authz `Query<HashMap>`; core-settings `Query<HashMap>` | every `GET` (17 routes) |
| G4 | **Six error renderers, two shapes of `source`.** Query errors carry `source.pointer` `/data/attributes/<f>` beside `source.parameter` (spec p1/08 C14): a pointer must reference the request document, and a `GET` has none. The renderers also disagree on `meta.path` and `meta.setting`. | core-query `error.rs::QueryError::at`; the six renderers above | every `400 INVALID_QUERY` |

### Route-level faults

Built routes (kn-core unless named). ✗ = a MUST of the spec; (S) = a SHOULD this slice adopts
because the rule's "exactly" leaves no reason not to.

| # | Route | Fault | Fix |
|---|---|---|---|
| A1 | `GET /api/{collection}` (and `GET /api/tenants`, `GET /api/admin/tenants`) | ✗ top-level member `metadata` (a copy of `meta`): not a member the spec defines, and an implementation may not add top-level members | drop `metadata` |
| A2 | `GET /api/{collection}` | ✗ pagination links are `/api/…` without the tenant slug: a path-absolute reference, so a client resolving `links.next` against `https://host/<slug>/api/x` reaches `https://host/api/x`, the edge's `404` | links are `/{slug}/api/…` (→ Links) |
| A3 | `GET /api/admin/tenants` | ✗ links are built by `format!` with raw `[`, `]` and unencoded filter values: not a URI-reference (RFC 3986 §3.4) and open to injection of further parameters | the crate's link builder (percent-encoded) |
| A4 | record resources (list, get, create, update, revert, `_define`'s `included`) | ✗ every reference field is both an attribute and a relationship ("a resource can not have an attribute and relationship with the same name"); so are `createdBy` and `updatedBy` | a reference field is a relationship only (→ Resources) |
| A5 | `GET /api/{collection}`, `GET /api/{collection}/{id}` with `fields[t]` | ✗ the audit attributes (`createdAt`, `createdBy`, `updatedAt`, `updatedBy`) are added to every sparse fieldset ("MUST NOT include additional fields") | only the named fields |
| A6 | the list grammar | ✗ plain `fields` (no type) is accepted: `fields` is a reserved family whose members are `fields[TYPE]` | `400` `INVALID_QUERY` `source.parameter` `fields` |
| A7 | `POST /api/{collection}`, `PATCH /api/{collection}/{id}` | ✗ the flat body (`{"name": …}`, no `data`) is accepted (R20); a request document must be a resource object | only `{"data": {…}}`; else `400` |
| A8 | `POST /api/{collection}` | ✗ `data.type` is not checked ("MUST return 409 Conflict when … the resource object's type is not among the type(s) that constitute the collection"); a client `data.id` is ignored ("MUST return 403 Forbidden in response to an unsupported request to create a resource with a client-generated ID") | `409` `TYPE_CONFLICT`; `403` `CLIENT_ID_UNSUPPORTED` |
| A9 | `PATCH /api/{collection}/{id}` | ✗ `data.type` and `data.id` are not checked against the URL (`409`); a missing `data.id` is accepted | `409` `TYPE_CONFLICT` / `ID_CONFLICT`; missing `id` `400` |
| A10 | writes with relationships | ✗ `data.relationships.<f>.data` `{"id"}` without `type` is accepted: linkage must be a resource identifier object (`type` and `id`) | `400` at `/data/relationships/<f>/data`; a `type` other than the field's target is `400` too |
| A11 | `POST /api/{collection}` | (S) `201` without `Location` | `Location` = `data.links.self` |
| A12 | `PUT /api/{collection}/{id}`, `PUT /api/tenants/{id}` | ✗ not a JSON:API method: an update is `PATCH` | the routes go; `405` with `Allow` |
| A13 | `GET /api/{collection}/{id}/_diff` | ✗ `from` and `to` are all-lowercase implementation parameters (an implementation-specific name must contain a character outside `a-z`) | `fromVersion`, `toVersion` |
| A14 | `POST /api/{collection}/{id}/_revert` | ✗ `201`/`200` must carry the created resource; the request creates a `metadata-reverts` resource and the answer is the record (another type) | `201` with the `metadata-reverts` resource, the record included (→ Non-resource endpoints) |
| A15 | `_history`, `_history/{version}` | (S) `collectionId`, `recordId`, `changedBy` are foreign keys as attributes ("SHOULD NOT appear as attributes") | relationships `collection`, `record`, `changedBy` |
| A16 | `POST /api/collections/_define` | ✗ the request's type is `collection-definitions`, the answer's primary data a `collections` resource; `included` fields are not linked from the primary data (full linkage) | the `collection-definitions` resource (→ Non-resource endpoints) |
| A17 | `GET /api/collections/{name}/schema` | ✗ plain JSON, no document | `GET /api/collection-definitions/{name}` |
| A18 | `GET /api/me/identity`, `GET /api/me/permissions` | ✗ plain JSON, no document (spec p1/06 kept today's shape for compatibility, now dropped) | the `principals` resource and its `permissions` (→ `/api/me`) |
| A19 | `POST /api/admin/tenants`, `PATCH /api/admin/tenants/{id}`, `POST /api/admin/platform-admins` | ✗ a wrong `data.type` answers `400` (must be `409`); `PATCH` ignores `data.id`; (S) the creates send no `Location` | as A8, A9, A11 |
| A20 | `PUT`/`DELETE /api/admin/settings/{key}/tenant`, `…/tiers/{tier}`, `…/platform` | ✗ `PUT` is not JSON:API; the request writes a `setting-values` resource and the answer is an `effective-settings` resource; `DELETE` answers `200` with a resource ("200 OK … if a deletion request is successful and the server responds with only top-level meta data") | the `setting-values` resource API (→ Settings) |
| A21 | `GET /api/me/settings`, `GET /api/admin/settings` | ✗ (G3) `sort`, `include`, `page[…]` and unknown names ignored | `400` |
| A22 | kn-identity `POST /{slug}/auth/password/change` | ✗ `204` to a `POST` without a client-generated id (`204` is allowed only with one) | `201` with the `password-changes` resource |
| A23 | kn-identity `POST /{slug}/claim-links` | (S) no `Location`; it has no read URL by design (the link is shown once) | stays without `Location`: the SHOULD's exception, written in the OpenAPI |
| A25 | `DELETE`/`PATCH /api/{collection}/{id}` on `collections` and `fields` | ✗ `?force=true` (spec p1/07's confirmation of a destructive change) is an all-lowercase implementation parameter | `confirmDestructive=true` |
| A24 | kn-edge, any refusal on an API path (`401`, `403`, `404`, `405`, `413`, `414`, `431`, `502`–`504`), and the tenantless `/api/**` handler | ✗ G1: `application/json` unless `Accept` names JSON:API | always `application/vnd.api+json` |

What already conforms (kept): `DELETE` answers `204` with no body; `404` for a missing record;
`403` for a read-only collection; `400` per field with `source.pointer`; error `status` as a
string; `page[number]`/`page[size]` with `prev`/`next` `null` at the ends; core's `400` on
`include` (until slice 03 serves it); `filter[…]` as a family; the settings and tenant documents
of core-authz and core-settings are `application/vnd.api+json` with `type`/`id` resources.

### Specified routes (Phase 2 specs)

| # | Spec | Route | Fault | Corrected in this PR |
|---|---|---|---|---|
| S1 | p2/01 | `POST /api/me/tokens`, `POST /api/admin/users/{userId}/tokens` | ✗ step 1: a body of another type answers `400`, must be `409`; (S) no `Location`; (S) `createdBy` an attribute | p2/01 Self-service API: `409` `TYPE_CONFLICT`, `Location`, `createdBy` a relationship |
| S2 | p2/01 | `GET /api/me/tokens`, `GET /api/admin/users/{userId}/tokens` | (S) `createdBy` an attribute | as S1 |
| S3 | p2/04 | `GET /api/me/permissions` | ✗ "the shape is the external contract's, unchanged": plain JSON | p2/04 `/api/me/permissions`: the `principal-permissions` resource (this slice) |
| S4 | p2/08 | `GET /api/admin/config/types/{type}/schema` | ✗ `application/schema+json` under `/api` | p2/08 API: the `schema` attribute of `GET /api/admin/config/types/{type}` |
| S5 | p2/08 | `GET /api/admin/config/graph` | ✗ `data` is an object with no `type` or `id` | the `config-graphs` singleton |
| S6 | p2/08 | `GET /api/admin/config/impact?type=&key=&direction=&depth=` | ✗ `data` without `type`/`id`; four all-lowercase implementation parameters | `GET /api/admin/config/types/{type}/items/{key}/dependants` and `…/dependencies`, `maxDepth` |
| S7 | p2/08 | `GET /api/collections/{name}/schema` (C12, additive) | ✗ as A17 | additions go to `collection-definitions` |
| S8 | p2/09a | `GET /api/ui/manifest` | ✗ D12 "plain JSON" | the `ui-manifests` singleton with `routes` and `setupCategories` included |
| S9 | p2/08 | `GET /api/admin/config/types/{type}/items` | ✗ `config-items` has an attribute named `type`; `meta` per p1/08 R8 | attribute `configType`; `meta.page` |

p2/02 (realtime) defines no API route (the socket is AsyncAPI); p2/05 removes the
unique-constraint endpoints (an attribute of `collections`), which conforms.

### kn-protocol

| # | File | Fault |
|---|---|---|
| P1 | `openapi/core/me.yaml` | both operations `application/json`, no document schema (A18) |
| P2 | `openapi/core/collections.yaml` | `/schema` `application/json` (A17); `_define`'s answer `collections` (A16) |
| P3 | `openapi/core/records.yaml` | every response also `application/json`; the write body `application/json`; "never `406`"; `PUT`; `from`/`to`; `metadata` (A1, A7, A12, A13) |
| P4 | `openapi/core/settings.yaml` | `PUT` and `DELETE`-with-a-resource write paths (A20) |
| P5 | `openapi/identity/account.yaml` | `204` (A22) |
| P6 | `openapi/core/tokens.yaml` | `400` on a type mismatch (S1) |
| P7 | `schemas/jsonapi/` | only the error document; no schema of a JSON:API document, so no operation can say "this is a resource document" |
| P9 | `schemas/config/config-graph.v1.schema.json` | `configItemAttributes.type` (S9); the graph and impact documents without `type`/`id` (S5, S6) |
| P8 | — | no check that an `/api` operation is JSON:API: a plain-JSON operation passes `npm run check` |

`platform-admin.yaml`, `admin.yaml` (claim links) and `tokens.yaml` otherwise declare
`application/vnd.api+json` only.

## Design

### The rule, as checks

Every API route, every answer:

1. **Media type.** Every response with a body is `Content-Type: application/vnd.api+json`, with
   no parameter (no extension or profile is applied). `204` has no body and no `Content-Type`.
2. **Negotiation first.** Before authentication, routing to a handler, or reading the body, in
   this order (the layer):
   1. `Accept`: if it holds at least one `application/vnd.api+json` instance and every such
      instance has a parameter other than `ext` or `profile`, or an `ext` this route does not
      support (Phase 2: none), → `406` `NOT_ACCEPTABLE`, `source.header` `Accept`. Any other
      `Accept` (absent, `*/*`, `application/json`, a JSON:API instance with no parameter or only
      `profile`) proceeds; the answer is still `application/vnd.api+json`.
   2. `Content-Type`, on a request with a body (`POST`, `PATCH`): it must be
      `application/vnd.api+json`, its only parameters `ext` (supported values only: none in
      Phase 2) and `profile` (ignored). Anything else, a missing header included, → `415`
      `UNSUPPORTED_MEDIA_TYPE`, `source.header` `Content-Type`. `application/json` is refused
      (D2).
   3. Query parameters: each name must be a JSON:API family the route admits (`include`,
      `fields[TYPE]`, `sort`, `page[number]`, `page[size]`, `filter[…]`) or an
      implementation parameter the route declares (each contains a character outside `a-z`).
      Anything else → `400` `INVALID_QUERY`, `source.parameter` the name as sent. A route that
      does not paginate refuses `page[…]`; one that does not sort refuses `sort`; one that serves
      no relationships refuses `include`.
3. **Documents.** Top level: `data` or `errors` (never both), optional `meta`, `links`,
   `included` (only with `data`), and `jsonapi` = `{"version": "1.1"}` on every document. No
   other top-level member.
4. **Resources.** `type`, `id` (strings), `attributes`, `relationships`, `links`, `meta`. No
   attribute or relationship named `type` or `id`; no name both an attribute and a relationship;
   no object inside an attribute value with a `links` or `relationships` member (D7). Every
   resource has `links.self`, except the UI manifest's `ui-module-bundles` (spec p4/08) and
   `ui-isolated-modules` (spec p4/14): each is a view of an install, not an addressable record,
   so it has no `links`. Its `links` may hold other members (`history`, say): each is a
   legal member name whose value is a string link under rule 5.
5. **Links** (→ Links): strings, path-absolute references with the tenant slug
   (`/{slug}/api/…`), percent-encoded.
6. **Writes.** A body is `{"data": <resource object>}`. `POST` to a collection: `data.type` must
   be the collection's type (`409` `TYPE_CONFLICT`); a `data.id` is `403`
   `CLIENT_ID_UNSUPPORTED` (no route takes client ids in Phase 2); success `201` with the
   resource and `Location` equal to its `links.self` (except A23). `PATCH`: `data.type` and
   `data.id` must equal the URL's (`409` `TYPE_CONFLICT` / `ID_CONFLICT`); missing `id` `400`;
   success `200` with the resource. `DELETE`: `204`. The type and id checks run before field
   validation and before any write.
7. **Errors.** `{"errors": [...]}` with, per object, `status` (string, the response's status
   for a single error), `code`, `title`, `detail`, optional `source` with exactly one of
   `pointer` (a JSON Pointer into the request document; body errors only), `parameter` (query
   errors), `header` (`406`, `415`, `401` on `Authorization`), and `meta` (`requestId`; `path`
   when no `source`). No other member.
8. **Compound documents.** Where `include` is served (slice 03, and the singletons below):
   full linkage, each `(type, id)` once across `data` and `included`, nothing unrequested when
   `include` is sent. A route MAY include by default when `include` is absent (`_revert`,
   `/api/ui/manifest`, `collection-definitions`).
9. **Sparse fieldsets.** `fields[TYPE]` limits every resource of `TYPE` in `data` and
   `included` to exactly the named attributes and relationships; `type`, `id`, `links` and
   `meta` stay. An unknown name is `400` `INVALID_QUERY`, `source.parameter` `fields[TYPE]`.
10. **Pagination.** A paged collection has `links.self`, `first`, `last`, `prev`, `next`
    (`prev`/`next` `null` at the ends) and `meta.page` (`number`, `size`, `total`,
    `totalPages`; D5). Each link repeats every other parameter of the request. A keyset list,
    which has no count (the config audit, p2/19 D4), carries the same five links and
    `meta.page.size` only (kn-protocol `document.schema.json` `keysetPageMeta`).

### Design calls

- **D1. kn-identity's two JSON:API routes are in scope.** `claim-links` and
  `auth/password/change` already send JSON:API documents on the issuer base; they follow the rule
  in full rather than half. They stay on the issuer base (CORS and the issuer's cookie scope
  need them there); rule 2's scope sentence names them (Q2, decided by Craig 2026-11-02; the
  agent guide's wording is updated with the kn-acceptance move, spec ops/acceptance-in-kn-dev). The OAuth-style
  `auth/direct-login` is test only and keeps the OAuth error shape.
- **D2. One request media type.** `application/json` and other `+json` types are `415` on
  writes. Accepting them is not forbidden by the spec, but it kept a second body form alive (the
  flat body, A7), and one type is one rule for every client. The callers that send
  `application/json` to an API route change in this slice (§8).
- **D3. Negotiation before authentication.** The layer runs first in each service's router
  (`kn_service::Routes` adds it to every `/api` and JSON:API route), so `406`, `415` and the
  query check answer the same way for every caller and are testable with any token. They leak
  nothing: a route's admitted parameters are in the public OpenAPI.
- **D4. Every unknown parameter is `400`,** the implementation-shaped names (`fooBar`) included,
  though the spec lets a server ignore those: a typo should fail loudly, and one rule is
  simpler.
- **D5. Paging metadata under `meta.page`.** `meta.totalCount`, `currentPage`, `pageSize`,
  `totalPages`, `requestedPageSize`, `pageSizeClamped` (spec p1/08 R8–R10) become
  `meta.page.{number, size, total, totalPages, requestedSize, clamped}`. The spec does not
  name these; one nested object keeps the top level small and matches the `page` family.
- **D6. Reference fields are relationships only.** The id is in `relationships.<f>.data.id`;
  the attribute goes (A4). `createdBy` and `updatedBy` are relationships to `users`. Writing a
  reference field as an attribute is `400` at `/data/attributes/<f>` ("`<f>` is a relationship").
  Filters and sort keep naming the field (`filter[owner]`, `sort=owner`).
- **D7. Reserved names inside data.** The spec forbids a `links` or `relationships` member in
  any object inside an attribute value. Field names already refuse `relationships`
  (`RESERVED_FIELD_NAMES`); `links` joins them, and collection names refuse both (a collection
  name is a member name in `/api/me/permissions`' maps). A JSON-typed field value or config
  `content` holding such a member is refused on write: `400` `reservedMember` at its pointer.
  The member-name character rules apply to the document's structure (top level, resource
  members, attribute and relationship names, `meta` and error members), not to keys inside an
  attribute value, which are data (JSON Schema's `$schema`, a JSON field's own keys).
- **D8. Links are path-absolute with the slug.** `/{slug}/api/…`, never relative to `/api`
  (A2) and never absolute with a host: the edge's public origin is not known to core, and a
  path-absolute reference resolves correctly on both topologies. Built only by `kn-jsonapi`'s
  link builder (percent-encoding RFC 3986 `query` characters, brackets included).
- **D9. Atomic Operations by extension.** Built in spec p10/02 (`core.query.atomic-operations`):
  it is `POST /api/operations` with the official extension
  `ext="https://jsonapi.org/ext/atomic"`; the layer's per-route `ext` allowlist admits it there
  and only there (`415`/`406` elsewhere), and responses carry the `ext` parameter. No profile is
  defined in Phase 2; a client's `profile` parameter is ignored, as the spec allows.
- **D10. Codes.** New codes in `errors.yaml`: `NOT_ACCEPTABLE` (`406`, `Not Acceptable`,
  `The Accept header allows no supported JSON:API media type`), `TYPE_CONFLICT` (`409`,
  `Resource type '<sent>' does not match '<expected>'`), `ID_CONFLICT` (`409`,
  `Resource id '<sent>' does not match '<url id>'`), `CLIENT_ID_UNSUPPORTED` (`403`,
  `Client-generated ids are not supported`). `UNSUPPORTED_MEDIA_TYPE`'s detail names the rule
  broken (`Content-Type must be application/vnd.api+json`, `… without parameters other than ext
  or profile`, `Unsupported extension '<uri>'`).

### `kn-jsonapi` (kn-sdk-rust)

One crate, no I/O:

- `Negotiate`: a tower layer with a per-route policy (`ext` allowlist, admitted families,
  declared implementation parameters, whether the route takes a body). It answers rule 2's
  `406`/`415`/`400` itself.
- `Document`, `Resource`, `Identifier`, `Relationship`, `Links`, `ErrorObject`: serde types whose
  constructors enforce rules 3, 4 and 7 (no `metadata`, no attribute named `type`, one source
  kind). Types generated from kn-protocol's JSON:API schema (P7) where they can be.
- `LinkBuilder`: `/{slug}/api/…` plus percent-encoded parameters (rule 5, D8), pagination links
  (rule 10).
- `QueryParams`: the families parsed (`fields[TYPE]` into sets, `page[…]`, `sort`, `include`
  paths), the input of core-query's grammar.
- `Rendered`: an `IntoResponse` that sets the media type and `jsonapi`; the one renderer of
  error documents (`meta.requestId`, `meta.path`), used by core, kn-identity and the edge
  (kn-edge renders bytes for Pingora: the crate exposes `to_bytes` beside `IntoResponse`).

kn-core's `WORDING` table stays core's (the details are core's text); core-api's `jsonapi.rs`
and `error.rs`, core-authz's `error.rs` and core-settings' `ApiError` become thin callers.

### Resources

- **Record resources.** `type` = collection name, `id`, `attributes` = every served non-reference
  field, `relationships` = every reference field plus `createdBy`, `updatedBy` (D6), `links.self`
  `/{slug}/api/<collection>/<id>`. The ETag stays the header of a single-resource answer.
- **`record-versions`** (A15): attributes `versionNumber`, `changeType`, `changeSource`,
  `changedFields`, `snapshot`, `createdAt`; relationships `collection` (`collections`), `record`
  (the record's type), `changedBy` (`users`).
- **Lists** (A1, D5): `{"jsonapi", "data", "meta": {"page": {…}}, "links": {self, first, last,
  prev, next}}`.

### Non-resource endpoints

Each endpoint that answered plain JSON or a typeless `data` becomes a resource. A **singleton**
is a resource reached by a fixed URL; its `id` is stable for what it describes.

- **`/api/me`** (A18). `GET /api/me` answers the `principals` resource of the caller: `id` =
  user id, attributes `email`, `displayName`, `userType`, `status`, `platformAdmin`;
  relationships `user` (`users`), `profile` (`profiles`, `null` without one), `tenant`
  (`tenants`), `permissions` (`principal-permissions`, `links.related` `/{slug}/api/me/permissions`).
  `include=permissions` returns both in one answer (the shell's boot: one call, spec p1/11 boot
  step 6). `GET /api/me/permissions` answers the `principal-permissions` resource: `id` = user id,
  attributes `systemPermissions`, `objectPermissions`, `fieldPermissions` (the maps of spec
  p1/06 R23 and p2/04, unchanged in content). `/api/me/identity` goes: it answers `404` (Q1, decided). The rules of spec
  p1/06 R22–R28 hold for the content; `403` without `API_ACCESS` and no `401` loop in boot stay.
- **`collection-definitions`** (A16, A17, S7). One resource type for the wizard's write and the
  schema read: `id` = the collection's `name`. `POST /api/collection-definitions` (was
  `POST /api/collections/_define`) takes `{"data": {"type": "collection-definitions",
  "attributes": <collection-definition.v1>}}` and answers `201`, `Location`
  `/{slug}/api/collection-definitions/<name>`, `data` the definition (attributes =
  `collection-schema.v1`'s members), relationships `collection` (`collections`) and `fields`
  (to-many `fields`), both included by default. `GET /api/collection-definitions/{name}` (was
  `GET /api/collections/{name}/schema`) answers the same resource without `included` unless asked.
  p2/08 C12's `kind` and `tenancy` are attributes here. The `_define` reserved segment and route
  go; `collection-definitions` joins the reserved collection names.
- **`_revert`** (A14). `POST /api/{collection}/{id}/_revert` with `{"data": {"type":
  "metadata-reverts", "attributes": {"version": n}}}` answers `201` with the `metadata-reverts`
  resource (`id` = the new version's id, attributes `version`, `newVersion`, relationship
  `record`), the record included by default with `meta.etag` (the value the `ETag` header used to
  carry); no `Location` (no read URL: A23's exception). The shell's revert reads the record from
  `included`.
- **Settings** (A20). Reads stay (`effective-settings`, rule 2's query check added); each
  `effective-settings` resource gets relationship `values` (to-many `setting-values`, the stored
  values of its chain). Writes become the `setting-values` resource API under
  `/api/admin/setting-values`: `GET` (the values the caller may see, `filter[key]`,
  `filter[scope]`) and `GET …/{id}` (each value's `links.self`); `POST` (attributes `key`, `scope` `tenant|tier|platform`, `tier`
  for `tier`, `value`) → `201` + `Location`; a value already stored for that key and scope is
  `409` `CONFLICT` with `meta.id`; `PATCH /api/admin/setting-values/{id}` (`value` only) → `200`;
  `DELETE /api/admin/setting-values/{id}` → `204`. Every check of spec p1/04 (scope allowed,
  permission per scope, platform admin for `tier` and `platform`, schema validation) runs as
  today, in the same order after rule 2 and 6. The six `/api/admin/settings/{key}/…` write routes
  go. The generic record routes of the `setting-values` collection keep their Phase 1 behavior.
  A caller's own values are `/api/me/setting-values`, the same shape without `scope` (spec p2/23
  C1, kn-protocol `own-setting-value.v1`).
- **Config graph and impact** (S5, S6; p2/08). `GET /api/admin/config/graph` answers the
  `config-graphs` singleton (`id` `current`, attributes `nodes`, `edges`, `order`, `deferred`,
  `cycles`, `nodeCount`, `edgeCount`, `hasCycle`; `filter[type]` as specified). The impact query
  becomes two collection reads of `config-items`: `GET
  /api/admin/config/types/{type}/items/{key}/dependants` and `…/dependencies`, parameter
  `maxDepth` (≥ 1, default unlimited); each item has `meta.distance` and, at distance 1,
  `meta.edges` (the edges to it: `path`, `onDelete`, `required`, `missing`); top-level
  `meta.found` (false for a key no item has, with `data: []`) and `meta.transitiveCount`. A
  `{key}` is one path segment, percent-encoded.
- **Config type schemas** (S4; p2/08). `GET /api/admin/config/types/{type}` answers the
  `config-types` resource with the schema in attribute `schema` (the JSON value; `schemaHash`
  keeps its definition over the canonical compact form, which a client recomputes from the
  value). The `/schema` route goes. The schema's `$schema`, `$id` and `$defs` keys are data
  (D7).
- **UI manifest** (S8; p2/09a). `GET /api/ui/manifest` answers the `ui-manifests` singleton
  (`id` = the caller's user id), relationships `routes` (to-many `ui-routes`, in p2/09a's order)
  and `setupCategories` (to-many `ui-setup-categories`), both included by default; each included
  resource has p2/09a's members as attributes, `links.self` its record URL. Later slices add
  relationships (catalog, menus, theme) the same way.
- **Password change** (A22). `POST {issuer}/{slug}/auth/password/change` answers `201` with the
  `password-changes` resource (`id` UUIDv7, attribute `changedAt`), no `Location` (A23's
  exception), `Cache-Control: no-store`.

## Fixes

The implementation work, by repo, in merge order:

1. **kn-protocol.** `schemas/jsonapi/document.schema.json` (JSON:API 1.1 top level, resource,
   identifier, relationship, links; `$defs` `resourceDocument`, `collectionDocument`,
   `errorDocument`); every `/api` operation of `openapi/core/*.yaml`, `account.yaml` and
   `admin.yaml` per § Design (P1–P6), each with `x-kn-caller` (→ Conformance suite); `errors.yaml`
   (D10); `scripts/jsonapi-lint.mjs` in `npm run check` (→ The lint) and its operations list
   `generated/jsonapi-operations.json`.
2. **kn-sdk-rust.** `kn-jsonapi` (→ above); `kn-service::Routes` adds `Negotiate` per route from
   a declared policy (a route without a policy on an `/api` path fails the route-table test).
3. **kn-core.** G1–G4, A1–A21 and A25 through the crate; the route-table snapshot changes (A12, A16,
   A17, A18, A20 routes out, `collection-definitions`, `/api/me`, `setting-values` in); core's
   `routes.json` and the edge route rows for the moved paths; `RESERVED_FIELD_NAMES` gains
   `links` (D7).
4. **kn-identity.** The two routes through the crate (G2, A22, A23).
5. **kn-edge.** The error answers through the crate, always `application/vnd.api+json` (A24).
6. **kn-sdk-web, kn-shell.** `@kn/sdk`'s HTTP layer (security path) sends `application/vnd.api+json`
   only, reads relationships for reference fields, `meta.page`, `/api/me` with
   `include=permissions`, `collection-definitions`, `setting-values`, `_revert`'s `included`.
7. **kn-dev `acceptance/`.** The conformance suite (written with this spec) and every existing case the
   changes touch (§6).

## Conformance suite

**Where:** `acceptance/api/` (the move of kn-acceptance into kn-dev has not landed at this
spec's date; it moves with the folder). Files:

| File | What |
|---|---|
| `support/jsonapi.ts` | the checker: pure functions over a response (status, headers, parsed body) that list every violation of rules 1–10 with its rule id; no network |
| `conformance/operations.json` | kn-protocol's `generated/jsonapi-operations.json`, vendored with its commit: each API operation's method, path template, `operationId`, `x-kn-caller`, request body (yes/no), admitted families and parameters, success status |
| `tests/jsonapi-conformance.spec.ts` | the checker's own cases (no stack) and the generic checks per operation (below), all `forSlice('p2/40')` |

**Path parameters** are resolved by name from the stack (`{collection}`: a collection the suite
defines; `{id}`: a record of it, or the first `id` of the parent list; `{name}`, `{type}`,
`{key}`, `{userId}`, `{version}`, `{tier}` by their reads). An operation with a parameter the
suite cannot resolve **fails** (`every listed operation is probed`), so a new route forces its
resolver.

**Callers:** `x-kn-caller` `member`, `admin` or `platform` picks the token (`MEMBER_TOKEN`,
`API_TOKEN`, `PLATFORM_TOKEN`; the gate's fixtures set all three).

**Generic checks, per operation** (C = conformance case):

| # | Check | Ops |
|---|---|---|
| C1 | the answer to a valid request is `application/vnd.api+json` and a valid document (rules 1, 3, 4, 5, 7) | every `GET`; writes on the suite's own collection |
| C2 | `Accept: application/vnd.api+json; charset=utf-8` → `406`, error document, `source.header` `Accept` | every op |
| C3 | `Accept: application/vnd.api+json; profile="https://example.com/p"` and `Accept: */*` are not `406` | every op |
| C4 | `Content-Type: application/json`, `application/vnd.api+json; charset=utf-8`, `application/vnd.api+json; ext="https://example.com/x"` and none → `415`, `source.header` `Content-Type` | every op with a body |
| C5 | `?foo=1` and `?fooBar=1` → `400`, `source.parameter` the name | every op |
| C6 | `include`, `sort`, `page[size]` → `400` where the op does not admit them | every op not admitting them |
| C7 | `fields[<type>]=<first attribute>` → every resource of `<type>` has exactly that field (rule 9) | every `GET` with `fields` admitted |
| C8 | every link in the answer resolves (against the request URL) under `/{slug}/api/` and a `GET` of it answers a valid document; `next` then `prev` returns the first page | every paged `GET` (with `page[size]=1`) |
| C9 | a `POST` of `data.type` `conformance-wrong-type` → `409` `TYPE_CONFLICT`; with `data.id` → `403` `CLIENT_ID_UNSUPPORTED` | every create op |
| C10 | a `PATCH` with a wrong `data.type` → `409`; a wrong `data.id` → `409`; no `data.id` → `400` | every `PATCH` op |
| C11 | a `PUT` or `TRACE` on a listed path → `405` error document with `Allow` | every listed path |
| C12 | a `201` has `Location` equal to `data.links.self`, unless the op declares `x-kn-no-location` | the suite's own creates (a record, a collection definition, a setting value) |
| C13 | an included resource is linked from `data` (full linkage) and appears once | every op that includes by default; the record list with `include` from slice 03 |

C9 and C10 change nothing: the type and id checks precede every write (rule 6).

**The checker's own cases** (no stack): a conforming resource, list, compound and error document
pass; each of these fails with its rule id: `metadata` at the top level; `data` with `errors`;
`included` without `data`; an attribute named `id`; a name both an attribute and a relationship;
`links` inside an attribute value; a resource without `type`; a relationship without `data`,
`links` or `meta`; an error with an unknown member; two `source` kinds; a numeric `status`; a
relative `/api/…` link; a `[` in a link; a wrong `Content-Type`; a duplicate included resource; an
included resource no one links.

## The lint

`kn-protocol` `scripts/jsonapi-lint.mjs`, part of `npm run check` (CI runs it on every PR). For
every operation under `/api/**` and every operation tagged `x-kn-jsonapi: true` (the two
kn-identity routes):

- request and response content types: `application/vnd.api+json` only; `204` without content;
- each response schema `$ref`s or `allOf`s `schemas/jsonapi/document.schema.json`'s
  `resourceDocument`, `collectionDocument` or `errorDocument`; every `4xx`/`5xx` response the
  error document;
- methods `GET`, `POST`, `PATCH`, `DELETE` only;
- every query parameter a JSON:API family or a name with a character outside `a-z`;
- `x-kn-caller` set; a `201` declares `Location` unless `x-kn-no-location` says why;
- then it writes `generated/jsonapi-operations.json` (`--check` compares, as `check:types`).

A failure names the file, path, method and rule.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every answer of an API route with a body is `Content-Type: application/vnd.api+json` | JSON:API 1.1 → Content Negotiation → Server Responsibilities |
| R2 | An `Accept` whose every JSON:API instance has a parameter other than `ext`/`profile`, or an unsupported `ext`, is `406` | ibid. |
| R3 | A body whose `Content-Type` is not `application/vnd.api+json` with at most `ext` (supported) and `profile` is `415` (D2) | ibid.; D2 |
| R4 | An unknown, unsupported or malformed query parameter is `400` with `source.parameter` (D4) | → Query Parameters; D4 |
| R5 | A document has `data` xor `errors`, no member outside the spec's, `jsonapi.version` `1.1`, `included` only with `data` | → Document Structure → Top Level |
| R6 | A resource has `type`, `id`, `links.self`; no field named `type`/`id`; no field both attribute and relationship; no `links`/`relationships` inside an attribute value | → Resource Objects |
| R7 | A reference field is a relationship whose `data` is a resource identifier or `null` | → Relationships; D6 |
| R8 | `fields[TYPE]` returns exactly the named fields | → Sparse Fieldsets |
| R9 | Pagination links are valid URI-references that reach the same collection's pages | → Pagination; D8 |
| R10 | A create of the wrong type is `409`; with a client id `403`; success `201` with the resource and `Location` | → Creating Resources |
| R11 | An update whose type or id differs from the URL is `409`; success `200` with the resource | → Updating Resources |
| R12 | A delete is `204` with no body | → Deleting Resources |
| R13 | Error objects carry only spec members; `source` has one of `pointer` (body), `parameter` (query), `header` | → Errors |
| R14 | Compound documents have full linkage and no duplicates; nothing unrequested when `include` is sent | → Compound Documents |
| R15 | A route serving no relationships refuses `include`; one with no sort refuses `sort`; one with no paging refuses `page[…]` | → Inclusion, Sorting, Pagination |

## 3. Deliberate changes

Changes against Kelta Next's own Phase 1 (there is no other reference). All are visible to a
client; the callers in kn-sdk-web, kn-shell and kn-dev `acceptance/` change in this slice.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Responses always `application/vnd.api+json` (spec p1/08 R35, C31 gone) | yes | R1 |
| C2 | `406` and `415` per the parameter rules; `application/json` writes `415` (p1/08 R33 gone) | yes | R2, R3, D2 |
| C3 | Unknown query parameters `400` | yes | R4, D4 |
| C4 | `metadata` gone; paging metadata under `meta.page` | yes | R5, D5 |
| C5 | Links carry the slug, are percent-encoded, add `first`/`last` | yes | R9, D8 |
| C6 | Reference fields and `createdBy`/`updatedBy` are relationships only | yes | R6, R7, D6 |
| C7 | Sparse fieldsets no longer add audit fields; plain `fields` is `400` | yes | R8 |
| C8 | Flat write bodies `400`; type, id and client-id checks | yes | R10, R11 |
| C9 | `PUT` on records and tenants `405` | yes | R11 |
| C10 | `_diff`'s `from`/`to` become `fromVersion`/`toVersion` | yes | R4 |
| C11 | `_revert` answers `201` `metadata-reverts` with the record included | yes | R10 |
| C12 | `/api/me` and `/api/me/permissions` as resources; `/api/me/identity` gone (Q1, decided) | yes | R5, R6 |
| C13 | `collection-definitions` replaces `_define` and `/schema` | yes | R10, R5 |
| C14 | Settings writes through `/api/admin/setting-values` | yes | R10–R12 |
| C15 | Query errors carry `source.parameter` only (p1/08 C14's pointer gone); the field is `meta.field` | yes | R13 |
| C16 | Password change answers `201` `password-changes` | yes | R10 |
| C17 | `links` is a reserved field name; collection names refuse `links` and `relationships`; JSON values with those members are refused | yes, on write | R6, D7 |
| C18 | `jsonapi: {"version": "1.1"}` on every document | yes, additive | R5 |
| C19 | `?force=true` becomes `?confirmDestructive=true` | yes | R4 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The `application/json` answer mode (p1/08 R35) | compatibility with today's Kelta, dropped | Craig, 2026-11-02 |
| The flat write body (p1/08 R20) | not a JSON:API document | R10 |
| `PUT` updates | not a JSON:API method | R11 |

## 5. Open questions

Product calls for Craig. Both are decided (Craig, 2026-11-02); the design calls are made above.

- **Q1. `/api/me` paths.** `GET /api/me` (the caller as a `principals` resource, `include=permissions`)
  and `GET /api/me/permissions` (its permissions resource); `/api/me/identity` goes.
  *Recommendation:* yes. With compatibility dropped nothing needs the old path, and one resource
  with its related permissions is the JSON:API shape of "who am I and what may I do".
  **Decided (Craig, 2026-11-02): yes, as recommended.**
- **Q2. Rule 2's scope sentence names kn-identity's two JSON:API routes** (D1), which are on the
  issuer base, not under `/api`. *Recommendation:* yes: they are JSON APIs no other standard
  defines, and leaving them half-conformant would need a second rule.
  **Decided (Craig, 2026-11-02): yes, as recommended.** The agent guide's rule 2 wording comes
  with the kn-acceptance move (spec ops/acceptance-in-kn-dev).

## 6. Test map

### Black-box (`acceptance/api/`, Kelta Next only, `forSlice('p2/40')`)

| Rule | Test |
|---|---|
| R1, R5, R6, R13 | `jsonapi-conformance.spec.ts › C1 every listed GET answers a JSON:API document` |
| R2 | `› C2 an Accept with a foreign parameter is 406`, `› C3 profile and wildcard Accept are served` |
| R3, C2 | `› C4 a body that is not application/vnd.api+json is 415` |
| R4, C3, C10 | `› C5 an unknown query parameter is 400` |
| R15 | `› C6 an unsupported family is 400` |
| R8, C7 | `› C7 fields[TYPE] returns exactly the named fields` |
| R9, C4, C5 | `› C8 pagination links resolve to the same collection` |
| R10, C8 | `› C9 a create of the wrong type is 409 and a client id 403` |
| R11, C8 | `› C10 an update of the wrong type or id is 409` |
| R11, C9 | `› C11 an unlisted method is 405 with Allow` |
| R10 | `› C12 a 201 has Location equal to links.self` |
| R14 | `› C13 included resources are linked and unique` |
| every rule's detection | `› the checker` (no stack: each fault of § Conformance suite fails with its rule id) |
| coverage | `› every listed operation is probed` |
| R7, C6 | `records.spec.ts › a reference field is a relationship only` (changed case) |
| R12 | `records.spec.ts`'s delete cases (kept) |
| C11 | `records.spec.ts › _revert answers a metadata-reverts resource with the record` (replaces `› _revert answers the new ETag`) |
| C12 | `me.spec.ts › /api/me is the caller and includes its permissions`, `› /api/me/permissions is the principal-permissions resource`, `› /api/me/identity is gone` |
| C13 | `collection-wizard.spec.ts`, `collection-schema.spec.ts` (paths and shapes) |
| C12 (callers) | Every case that reads the caller through `GET /api/me/identity` moves to `GET /api/me` (`data.id`, `data.attributes.email`) in the build PR, not before: until then they test the built Phase 1 route. Today: kn/api `me.spec.ts` (the `403` loop), `caller-identity.spec.ts`, `tenants.spec.ts`, `support/records.ts`; kn/identity `support/identity.ts › identityOf`, `oidc.spec.ts`; kn/edge `pat.spec.ts`, `headers.spec.ts`, `route-check.spec.ts`; kn/gate `fixtures.sh` and its stub test; `conformance/operations.json` (regenerated from kn-protocol) |
| C14 | kn/platform `settings` cases (paths and shapes) |
| C15 | `list-query.spec.ts › a query error names its parameter` |
| C16 | kn/identity `password-change` cases (`201`) |
| C17 | `fields.spec.ts › links and relationships are reserved names` |
| C19 | `collections.spec.ts`, `fields.spec.ts` destructive-change cases (`confirmDestructive`) |
| A24 | kn/edge `› an edge refusal is a JSON:API document whatever Accept says` |

### Internal (unit tests)

| Rule | Test | Repo |
|---|---|---|
| R1–R4 | `kn_jsonapi::negotiate::tests::{accept_rules, content_type_rules, query_admission}` | kn-sdk-rust |
| R5, R6, R13 | `kn_jsonapi::document::tests::{top_level_members, resource_names, error_sources}` | kn-sdk-rust |
| R9 | `kn_jsonapi::links::tests::{slug_and_encoding, page_links}` | kn-sdk-rust |
| route policy | `kn_service::routes::tests::api_routes_have_a_policy` | kn-sdk-rust |
| R6, R7 | `core_metadata::resource::tests::references_are_relationships_only` (replaces `served_fields_and_references`) | kn-core |
| R10, R11 | `core_api::body::tests::{type_and_id_conflicts, flat_body_refused}` | kn-core |
| A24 | `kn_edge_core::errors::tests::always_json_api` | kn-edge |
| the lint | `scripts/jsonapi-lint.test.mjs` (a plain-JSON op, a `PUT`, a lowercase parameter, a missing `Location` each fail) | kn-protocol |

## 7. Contracts touched

kn-protocol: `schemas/jsonapi/document.schema.json` (new); `errors.yaml` (D10); every `/api`
operation (§ Fixes 1); `schemas/core/me-identity.v1` becomes `principal.v1` attributes and
`me-permissions.v1` the `principal-permissions` attributes; `collection-schema.v1` the
`collection-definitions` attributes; `public-api/api-prefixes.yaml` if a prefix changes (none:
every moved route stays core's); `scripts/jsonapi-lint.mjs`, `generated/jsonapi-operations.json`.

### Contradictions with other specs

| # | Spec | Says | Now |
|---|---|---|---|
| X1 | p1/08 R8, R10 | `metadata`; flat paging `meta`; links relative to `/api` | C4, C5 |
| X2 | p1/08 R20, R33, R35, C31 | flat body; any JSON write type; `application/json` answers; never `406` | C2, C8 |
| X3 | p1/08 C14 | query errors also carry `source.pointer` | C15 |
| X4 | p1/08 R7 | a reference twice (attribute and relationship) | C6 |
| X5 | p1/06 R22–R25 | `/api/me/*` plain JSON, the external contract | C12 (contract dropped by rule 2, kelta-io/kn-dev#131) |
| X6 | p1/07 Wizard API contract, C20 | `POST /api/collections/_define`; `/schema` plain JSON | C13 |
| X7 | p1/04 settings API | `PUT …/{key}/{scope}` writes | C14 |
| X8 | p1/09b password change | `204` | C16 |
| X9 | p1/10 Edge errors | `application/json` unless `Accept` names JSON:API | A24 |

The Phase 1 specs stay as built history; this table is where the change is recorded. The Phase 2
specs are corrected in this PR (S1–S8).

## 8. Docs to update

- kn-dev: this status line; `specs/p2/README.md` (the row is added with this spec); the agent
  guide's rule 2 text (kelta-io/kn-dev#131) links this spec for the checks.
- kn-sdk-rust: `CLAUDE.md` (the crate); kn-core, kn-identity, kn-edge: `CLAUDE.md` and
  `.claude/docs/` where they describe the envelope, the media type or the moved routes; kn-edge
  `docs/routes.md` (nothing about matching changes; the error media type does).
- kn-protocol `README.md` (the document schema, the lint, the operations list).
- kn-dev `acceptance/metadata-contract/` (p2/08's suite: the moved routes, `configType`, the vendored
  `config-graph.v1`).
- `acceptance/api/README.md` (the suite, its env, its inventory rows); every helper that
  sends `application/json` to an API route (`acceptance/platform/support/settings.ts`,
  `acceptance/platform/support/events.ts`, `acceptance/authz/support/authz.ts`, `acceptance/edge/support/edge.ts`,
  `acceptance/api/support/records.ts`, `acceptance/gate/env.sh`, `acceptance/gate/fixtures.sh`; the OAuth calls keep
  theirs); kn-dev `scripts/stack-origin.sh` (settings writes).

## 9. As built

Built 2026-11-02 by the implementer session (not the extractor). Releases:

- kn-sdk-rust v0.12.1: `kn-jsonapi` (kn-sdk-rust#22, #23).
- kn-protocol#36: the document schema, the operations list, the lint.
- kn-core 0.21.0 (kn-core#43) and 0.24.1 (kn-core#48: the setting-values filters).
- kn-identity 0.5.0 (kn-identity#20).
- kn-edge 0.1.8 (kn-edge#12; every later tag carries it).
- `@kn/sdk` 0.3.0 (kn-sdk-web#10, #11).
- kn-shell 0.3.0 (kn-shell#18): boot reads `GET /api/me?include=permissions`, `@kn/sdk` 0.3.0,
  the setup bundle on `collection-definitions` and `fieldType`.
- kn-dev `acceptance/` (kn-dev#152): the conformance suite, the moved callers, the A24 edge case.
- kn-dev `kn/` (kn-dev#164): kn-core v0.24.1, kn-identity v0.5.3, kn-edge v0.3.1, kn-sdk-rust
  v0.15.0. The dev stack's `KN_DEV_SHELL_REF` default and `distribution.yaml` move with the next
  `distribution.py pin`.

Design calls made while building (the spec left them open):

- **`fields.type` is `fieldType`.** The `fields` collection's attribute named `type` cannot be a
  JSON:API attribute (rule 4). The field is `fieldType`, its column stays `type`, and the
  immutable list and `docs/system-collections.md` follow. `collection-schema.v1` and
  `collection-definition.v1` keep `fields[].type`: there it is a member of an attribute value,
  not an attribute. A database loaded before the rename gets the new field from the metadata
  loader; the old `type` row is deactivated, with no migration.
- **`collection-definitions` relationships are `collection` and `fieldRecords`.** `fields` is
  already an attribute (the definition's fields), and an attribute and a relationship cannot
  share a name. `fieldRecords` links the `fields` records in field order.
- **`_revert`'s resource id** is `{recordId}:{newVersion}`: stable, and unique per revert.
- **`GET /api/admin/platform-admins/{id}`** is added, so each grant's `links.self` resolves.
  The grant body keeps `granteeTenantId` and `granteeUserId` as attributes (kn-protocol's
  `platform-admin.yaml`): the grantee lives in another tenant, which no relationship of this
  tenant's API can name.
- **`effective-settings` → `values`** carries only `links.related`
  (`/{slug}/api/admin/setting-values?filter[key]=<key>`), no linkage: the linkage would cost
  a read per setting on every list.
- **`setting-values` ids** are the stored row's or record's UUIDv7. A lookup tries the platform
  table first, then the tenant's records; another tenant's value is `404`. Filters, as
  kn-protocol declares them: `filter[key]` and `filter[scope]` on the values list,
  `filter[key][in]` (and `filter[category][eq]` on the admin list) on the `effective-settings`
  lists; any other is `400`.
- **A `DELETE` of a setting value already gone is `404`** (it was an idempotent `204`): the
  resource is addressed by id now.
- **A `setting-values` `POST` reads its body before the permission check**: the key and scope
  that decide the permission come from the body. Negotiation still runs first.
- **Negotiation precedes the access checks everywhere** (D3), so a write to a read-only
  collection without a JSON:API body is `415`, not `403 READ_ONLY_COLLECTION`.
- **A relationship the collection does not define is ignored**, as an unknown attribute is
  (spec p1/03 R17); a known reference with the wrong linkage is `400` at its pointer.
- **kn-identity:** a missing `data.type` is `400` at `/data/type`; only a different one is
  `409`. The claim route's `503` code is `SERVICE_UNAVAILABLE`. The negotiation layer's own
  `406`/`415` answers carry no CORS headers (the layer answers before the handler).
