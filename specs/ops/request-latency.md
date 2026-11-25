# ops — Request latency on staging

> **Status:** ⚪ Draft. Parts A and B are built in the PR that adds this file. Part C is a design
> for Craig's review: no code until he answers §5.
> **Repos:** kn-dev (`kn-core/`) · **Extractor session:** none (a measurement, not a port) ·
> **Implementer session:** the PR that adds this file.
> **Reference:** none. No product behavior changes; no response body changes.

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

## 2. Behavior to keep

| # | Rule | Test |
|---|---|---|
| R1 | A page of `GET /{slug}/api/collection-definitions` is the same slice of the same list a full read returns, in either sort, with the same `meta.page.total`. | `authz_it::definitions_list_serves_each_schema` |
| R2 | Every filter, sort, sparse fieldset and error of that route answers as before. | same test |
| R3 | The manifest's body, `ETag` and status are unchanged by this spec's built parts. | `authz_it::the_ui_manifest_lists_what_the_caller_may_open` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| A | **The definitions list builds only the page it serves.** `core_metadata::collection_schema::definitions` reads the rows once (three reads, as `all` did); `Definitions::names` is the cheap list; `Definitions::build` makes one definition. The handler filters and pages on the names, commits, then builds the page. `all` stays for callers that want every definition. | faster: a request for ten names no longer builds 232 definitions | Building a definition (its schema, its hash, each field's operators) was the cost, and it ran for every collection before the filter and the page were applied. |
| B | **The manifest's phase timings log at `info`.** One `kn_ui_manifest` line per read with `routes`, `menus`, `components`, `slots`, `messages` and the phase times (`auth`, `load`, `row_reads`, `validate`, `admit`, `render`, `total`, in µs). It was a `debug` line, which staging does not emit. | no | The ~300 ms is not explained by reading the code or by a local run (about 100 ms in a debug build for a core-only tenant). The next staging run must say which phase it is before anyone builds a cache for it. |

## 4. Not ported / not done

| What | Why |
|---|---|
| Prepared schema `Resources` for `ui_manifest::conforming` | Measured 3.1 ms against 2.9 ms. Dropped. |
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
