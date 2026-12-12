# ops — Request latency on staging

> **Status:** ⚪ Draft. Parts A and B are built in the PR that adds this file; Parts D–G in the
> record-page requests PR; Parts H and I in the manifest-speed PR. Part C is a design for Craig's
> review: no code until he answers §5.
> **Repos:** kn-dev (`kn-core/`) · **Extractor session:** none (a measurement, not a port) ·
> **Implementer session:** the PR that adds this file.
> **Reference:** none. No product behavior changes. One response body changes: a definitions list
> item gains what the single read already had (Part E).

## 1. Scope

Inventory rows: none (performance of existing rows `ui-manifest`, `collection-definitions`).

Staging's slowest hot routes, from Grafana (Loki per-route latency, Tempo traces) and calls to
the `pebl-eor-lab` tenant on 2026-11-25:

| Route | Calls/h | Mean | p95 | Measured (core) |
|---|---|---|---|---|
| `GET /{slug}/api/ui/manifest` | 156 | 573 ms | 1.5 s | ~300 ms, a `304` as slow as a `200` |
| `GET /{slug}/api/collection-definitions` | 50 | 1.36 s | 3.6 s | ~820 ms, ~640 ms for `page[size]=10` |

What the measurements ruled out: CPU throttling (kn-core has no CPU limit; nodes at 2–4 %),
database speed (the largest table is 2 MB; one definitions call scans `collection` 5 times and
`field` 3 times, so no N+1), a debug build (the image is `--release`), and regex recompilation
(3.1 ms against 2.9 ms for 150 rows, measured and dropped). The `busy_ns` span attribute is not
CPU time: a transaction span can show 0.4 ms busy and 442 ms idle while the handler works.

Part B's log on staging, 2026-12-02 (56 manifest reads of `pebl-eor-lab`: 210 routes, 7 menus,
200 components, 193 slots, 1 713 messages), in ms:

| Phase | p50 | p90 | min |
|---|---|---|---|
| total | 316 | 928 | 184 |
| auth | 17 | 55 | 10 |
| load (of it, row reads) | 134 (104) | 232 (178) | 69 (50) |
| validate | 36 | 60 | 17 |
| admit | 54 | 68 | 31 |
| render | 66 | 123 | 32 |

The same phases are about a tenth of that in a local release build (Part G: the whole manifest
is 41–49 ms there). Postgres's `pg_stat_statements` puts the slowest reads at 15 ms (`component`,
200 rows with every descriptor column), 7 ms (`ui_route`) and 5 ms (`ui_slot_assignment`, the
field grants), so the reads are not the whole gap: pure CPU work (`validate` is only the schema
check of about 420 rows) runs ten times slower on staging. Part I is why.

## 2. Behavior to keep

| # | Rule | Test |
|---|---|---|
| R1 | A page of `GET /{slug}/api/collection-definitions` is the same slice of the same list a full read returns, in either sort, with the same `meta.page.total`. | `authz_it::definitions_list_serves_each_schema` |
| R2 | Every filter, sort, sparse fieldset and error of that route answers as before. | same test |
| R3 | The manifest's body, `ETag` and status are unchanged by this spec's built parts. | `authz_it::the_ui_manifest_lists_what_the_caller_may_open` |
| R4 | `GET /{slug}/api/collection-definitions/{name}`'s `ETag` stays the SHA-256 of the served document, computed after authorization and projection: it changes when a field, a related list, a grant or the tenant's `formula.time-zone` does, and an unchanged read answers `304`. | `authz_it::definition_reads::the_definition_tag_follows_every_input` |
| R5 | `/api/me/permissions` (and `/api/me?include=permissions`) reports for each collection and action exactly what `decide(..).allows()` answers. | `core-authz` `compiler::tests::allowed_all_equals_one_decision_each` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| A | **The definitions list builds only the page it serves.** `core_metadata::collection_schema::definitions` reads the rows once (three reads, as `all` did); `Definitions::names` is the cheap list; `Definitions::build` makes one definition. The handler filters and pages on the names, commits, then builds the page (Part E now reads only the page too). `all` stays for callers that want every definition. | faster: a request for ten names no longer builds 232 definitions | Building a definition (its schema, its hash, each field's operators) was the cost, and it ran for every collection before the filter and the page were applied. |
| B | **The manifest's phase timings log at `info`.** One `kn_ui_manifest` line per read with `routes`, `menus`, `components`, `slots`, `messages` and the phase times (`auth`, `load`, `row_reads`, `validate`, `admit`, `render`, `total`, in µs). It was a `debug` line, which staging does not emit. | no | The ~300 ms is not explained by reading the code or by a local run (about 100 ms in a debug build for a core-only tenant). The next staging run must say which phase it is before anyone builds a cache for it. |
| D | **A related list costs two reads, not one per reference.** `collection_schema::related_lists` reads the referencing fields, then their collections in one read (`store::find_ids`); it read each child collection by id, 159 reads for a collection 159 others look up. | faster: a definition `304` of such a collection, 49 ms to 17 ms locally (G) | The reads were sequential round trips. |
| E | **A definitions list item is the single read's resource.** One function (`collections::served_definition`) builds both: `relatedLists` (the caller's readable reverse references), the p2/24 D2 projection, `formulaTimeZone`, and the `collection` and served `fieldRecords` (in field order; a field the view hides is no included resource). The list reads the active `collections` rows, filters and pages on the names, then reads only the page (`ActiveCollections::load`: its fields, its user definitions and the fields that reference it, a fixed number of reads) and loads the access model once for the page. Both read the access model only when a definition has a related list (it decides only which show). The list keeps no `ETag`. | yes: list items gain `relatedLists` and `formulaTimeZone`; a page of 10 names, 180 ms to 39 ms locally (G) | The UI core batches the definitions a step needs as `filter[name][in]=…`, and the list read every `fields` row of the tenant (~45 ms of CPU on 160 collections of 40 fields). |
| F | **`/api/me/permissions` decides every collection in one batch.** `Compiled::allowed_all` builds and validates the request entities once for all collections (one resource entity each) instead of once per decision (four per collection); a refused batch falls back to one decision each. The route no longer reads the access model it then discarded when a bundle answers. | faster: `/api/me?include=permissions`, 56 ms to 17 ms locally (G) | Cedar's entity validation was ~70 % of the request. |
| G | **A timing test.** `authz_it::request_cpu::record_page_metadata_reads` (`#[ignore]`d) provisions 160 collections of 40 fields with lookups and a profile with grants, and prints the median of each route for an admin and a member. Release build, local Postgres in Docker, admin medians before → after D–F: definition `200` 58 → 17 ms, its `304` 49 → 17 ms (a collection 159 others look up; one no one looks up 12 → 10 ms), a list page of 10 180 → 39 ms, `/api/me?include=permissions` 56 → 17 ms, the manifest 58 → 41 ms (not changed; its ~6 ms of CPU is the same, the rest is ~20 sequential reads). | no | Measure, don't guess. |
| H | **The manifest does less per read.** (1) The `collections` and `components` rows are read with only the fields the manifest uses (`store::list_fields` with `ui_manifest::COLLECTION_FIELDS`, `COMPONENT_FIELDS`); a component's schemas, renderers, events and test ids are never sent or parsed. An unknown field name is an error, so a rename cannot read as absent. (2) The row schemas are prepared once with their `$ref` resources and pattern cache (`ui_manifest::RowSchema`), not copied per call. (3) The stamp is hashed from a canonical text written with the skipped members left out (`stamp_in_place`), not from a deep copy of the 247 KB document, and `kn_jsonapi::render_owned` renders a document without copying it again. | no: body, `ETag` and status unchanged (R3) | Each was a copy or a read of data the manifest drops. Locally (G, same machine, before → after) the admin manifest is 49 → 48 ms and the member's 40 → 34 ms; on staging each saved microsecond is about ten (Part I). |
| I | **kn-core and `kn` use mimalloc** (spec p1/10 Q13, follow-up 13). `#[global_allocator]` in each binary's `main`. The bench: one pass of the manifest's JSON work (serialize, parse and copy a 250 KB document) in a static musl build, `rust:1.99.1-alpine`: musl's malloc 2.5 ms on one thread and **106 ms with 8 threads at once**; mimalloc 0.84 ms and 1.19 ms; jemalloc 1.08 ms and 1.15 ms. musl's malloc takes one lock per allocation, so concurrent requests on the multi-threaded runtime queue on it: that is the tenfold gap between staging and a local (glibc or macOS) build. mimalloc is fastest on one thread, ties jemalloc under contention, and builds from C alone (jemalloc needs `make`). The workspace takes mimalloc's v2 line (`features = ["v2"]`): with the crate's default v3 (3.3.2) a split kn-core replica died with SIGSEGV in `mi_free` during a Phase 5 local gate run (2026-12-12). | faster everywhere | Every route allocates; the manifest only made it visible. The other split binaries (kn-identity, kn-edge, kn-notify, kn-files, kn-mcp, kn-observability) make the same choice in their own PRs (security paths). |

## 4. Not ported / not done

| What | Why |
|---|---|
| Prepared schema `Resources` for `ui_manifest::conforming` | Measured 3.1 ms against 2.9 ms locally and dropped; built in Part H once staging showed the phase at 36 ms. |
| Reading the field grants for the manifest | `access::load` reads every field grant (about 2 900 rows, 5 ms) and the manifest needs only collection reads. A collection-only load is an authorization change (core-authz); not in Part H. |
| Memoizing a system collection's schema and hash on the registry | About 10–15 ms for a full list; Part A removes most of the need. Dropped. |
| Response compression at the edge | `Accept-Encoding: gzip, br` is ignored; the manifest is 247 KB and the full definitions list 1.69 MB. Not in this slice (kn-edge is a security path with its own spec); recorded here so it is not lost. |
| The 100–200 ms the edge spends before the manifest request reaches core | Seen on `core.api.manifest` only; other routes show ~2 ms. The `cacheable` response profile only sets headers. Cause unknown. |

## C. Design: answer a `304` without rebuilding the manifest

Today `GET /{slug}/api/ui/manifest` reads every input and builds the document, and only then
compares its `ETag` with `If-None-Match` (`kn-core/docs/ui-routes.md` → The manifest). A `304` costs
what a `200` costs. The shell asks often and the answer is usually unchanged.

**The rule that makes a cache safe** (root `CLAUDE.md` rule 3): a cache of configuration is
changed only inside a `ConfigChanged` handler fed by NATS. So the cache holds nothing a handler
did not invalidate.

**Design.** Each pod keeps, per tenant, a `manifest head`: a counter that every `ConfigChanged`
(and every `reloaded`) naming a manifest input moves, and per user a counter that
`kn.inval.principal.<userId>` moves. A cached entry is `{tenant head, user head, ETag, body}` for
one `(tenant, user)`, in a bounded LRU. A request authenticates, then:

1. reads both heads **before** touching a row;
2. on a hit (both heads equal the entry's): answers `304` if `If-None-Match` matches the entry's
   `ETag`, else answers the cached body;
3. on a miss: builds as today, and stores the entry with the heads read in step 1 (never later
   ones), so a change during the build leaves an entry that the next request finds stale.

Same-pod read-after-write uses the writer's echo, as the other registries do; other pods learn
from NATS, the same moment their shells get `manifest.changed`.

**The risk is the input list.** `core_realtime::manifest_input` names what sends
`manifest.changed`, and it is not the whole input set of the handler: the handler also reads
`setting-values` (the theme setting, `config.managed-by-git`), the caller's personal menu, the
installs' stored routes, the process's module UI indexes (registry and isolated), the caller's
profile and type, safe-mode eligibility, and view admission. A missed input serves a stale route
table until the next move of a head. The manifest is presentation (every route and API check
stands), but a stale `moduleBundles` or a route a caller just lost is a visible defect.

**Test that the list is complete.** A generated test: for each table the handler's reads touch
(found from the statements, not written by hand), one write through the pipeline moves the head,
and a test that fails when the handler reads a collection `manifest_head_input` does not name.
Same shape as the scans in `core-authz/src/field_access/scans.rs`.

## 5. Open questions

For Craig.

**Q1. Build Part C?** *Recommendation: not yet.* Part B's log first: if the phase that costs the
time is one a cache cannot avoid (the database reads, the first build per user), Part C saves
little, and a smaller fix (one query instead of eight, or a cheaper stamp) is the better PR. If it
is the build or the stamp, Part C is worth its risk. Decide after one staging run with Part B.
*Update 2026-12-02:* the run (§1) shows every phase about ten times its local cost, which is the
allocator (Part I), not the design. Decide after a staging run with Parts H and I.

**Q2. Where does Part C's head live?** *Recommendation: a new `core-events`-fed registry in
`kn-core`, not in core-authz.* core-authz is a security path and reads the heads; the writer of
the heads should not be in it.

**Q3. Compress at the edge?** *Recommendation: yes, as its own slice* (kn-edge, security path):
247 KB and 1.69 MB responses go out uncompressed.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `authz_it::definitions_list_serves_each_schema` (a middle page equals the slice of the full list, both sorts, and the total) | `kn-core` DB test |
| R3 | `authz_it::the_ui_manifest_lists_what_the_caller_may_open` | `kn-core` DB test |
| A | `collections::it` definition tests, `authz_it::definitions_list_serves_each_schema` | `kn-core` DB tests |
| B | none: a log line; its fields are checked by compiling | — |
| R4 | `authz_it::definition_reads::the_definition_tag_follows_every_input` | `kn-core` DB test |
| R5, F | `compiler::tests::allowed_all_equals_one_decision_each` (owner-scoped, plain and system collections, every caller type, delegated, inactive, foreign callers, an unknown collection) | `core-authz` unit test |
| D, E | `authz_it::definition_reads::a_list_item_is_the_single_read` (an admin and a member with a hidden field and an unreadable related list; a page of one), `authz_it::the_definition_lists_reverse_references_the_caller_may_read` | `kn-core` DB tests |
| G | `authz_it::request_cpu::record_page_metadata_reads` (ignored; a timing run) | `kn-core` DB test |
| H | R3's test (the same body, `ETag` and status through the narrowed reads); `ui_manifest::tests::the_stamp_in_place_equals_the_copied_stamp`, `a_malformed_route_row_does_not_stop_the_manifest` | `kn-core` DB test, `core-api` unit tests |
| I | none: a bench, recorded in Part I; Part B's staging log is the check | — |
