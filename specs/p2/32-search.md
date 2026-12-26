# P2.32 — Search

> **Current contract:** [P10/09 R11 and R19](../p10/09-wire-ids.md) register `six_` IDs for search-index status, using the collection’s stored UUID, and `sri_` IDs for reindex jobs and their linkage. The original collection and job UUID descriptions in §9.7 refer to those stored identities.

> **Status:** 🟢 Built in kn-protocol (#126), kn-sdk-web (#58), kn-shell (#57, #61, #63) and kn-core
> (#143, migration `0043_search.sql`, release v0.32.0). On a local all-in-one test stack on 2026-11-07,
> with `kn` patched to kn-core #143 and kn-sdk-rust v0.22.1 and kn-shell `91ac320`, every `@p2-32`
> case passed: `acceptance/api/tests/search.spec.ts` 19 of 19, `authz/tests/search-access.spec.ts`
> 8 of 8, `platform/tests/search-isolation.spec.ts` and the lost-event search check 2 of 2, and
> `ui/tests/end-user/search.spec.ts` with `ui/tests/admin/search-settings.spec.ts` 4 of 4, twice.
> §9.6's latency bar is not measured yet (accepted risk, §9.6). No gate run and no `kn` pin yet.
> **Repos:** kn-core, kn-protocol, kn-sdk-web, kn-shell, kn-dev · **Extractor session:** this
> session read the Java reference, so a different session implements this slice ·
> **Implementer session:** a different session, 2026-11-07 (§11)
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at
> that SHA over any doc. Spike k (`spikes/k-pg-search/RESULT.md`) measured today's production index.
> **Kelta Next read at:** kn-core `c30839a`, kn-sdk-rust `946226d`, kn-core PR 113 (`1caf7b3`), since merged (`479a88f`).

Paths: `W/` is `kelta-worker/src/main/java/io/kelta/worker`, `UI/` is `kelta-ui/app/src`.

## 1. Scope

Inventory rows: `core.search.full-text`, `core.search.search-settings`.

A signed-in caller searches every user collection of the tenant with one request and sees only
what the caller could read through the record API. A record the index lost is found and
repaired by a scheduled check, and is visible until it is: spike k found today's index holds 25.3 % of the records it should, with no
error line, and that cost more relevance than any ranking choice. This slice builds the search
work consumer, the index, `GET /{slug}/api/_search`, reindex and its status, the search settings,
the setup page, the results page, and record results in slice 22's command palette. It adds cases
to `acceptance/api`, `acceptance/authz`, `acceptance/platform` and `acceptance/ui`.

The Phase 2 table names kn-core and kn-shell. Rule 9 adds kn-protocol (the route contract), and
the shell reaches the API through kn-sdk-web.

### Dependencies and assumptions

Slice 14 is built. Slices 21 and 24 are drafts being closed, with the decisions Craig made on
2026-11-06 recorded below, and slice 22 is being specified in parallel. This spec depends on the
statements below and on nothing else in them. If an approved spec differs, change this spec first.

| # | Assumption | Holds today? | If it is false |
|---|---|---|---|
| A1 | **p2/14.** A collection's read decision comes from the access stage, and `ReadScope` is its only product. | Yes. `core_authz::read_scope` is the only caller of `ReadScope::from_access_stage`, and a test enforces it. | — |
| A2 | **p2/14.** The access stage returns a *constant* decision. `cedar_access` answers `from_access_stage(None, None)`, so no row predicate exists yet. Rows reach `ReadScope` with slice 25. | Yes, at `read_scope.rs`. The Phase 2 table's "row predicates" are unexercised until 25. | §9.4 already handles `rows`; only the test moves. |
| A3 | **p2/21.** A field descriptor gains `classification` (`pii`, `sensitive`, `secret`, or absent) and `encrypted`, and the user `fields` collection gains a server-only attribute. Storage's `UserField` exposes all three. | No. `fields` has `searchable` and `systemMaintained` but none of these; `FieldSpec.server_only` exists for system collections. | The attribute names change; the rules of §9.1 do not. |
| A4 | **p2/21, decided by Craig 2026-11-06.** `secret` implies server-only with no public override. Search excludes it under conditions 4 and 6 of §9.1 alike. | Decided; spec 21 is being closed. | — |
| A5 | **p2/21, decided by Craig 2026-11-06.** Content filters, sorts and aggregates over encrypted storage are refused until a separate index design is approved. A search match is a content filter, so condition 5 of §9.1 stands, and no blind index exists. | Decided; spec 21 is being closed. | An approved index design would be its own slice and would change condition 5 there, not here. |
| A6 | **p2/21 R9, R11.** Protecting a field in place calls this slice's purge in the same transaction (§9.5). 21 owns when a populated field may be protected at all, and R11 gives the apply to slice 31, which reaches the same hook. | Draft. | 21 must name another way to meet its R11 for the index. If 21 refuses to protect a populated field in place, `a field protected after indexing stops matching` moves to 21's transition. |
| A7 | **p2/24.** `ReadScope::fields()`, or its typed successor, answers the caller's readable fields for a collection, bound to the same metadata generation as the served definition. A hidden field is absent from it. | Draft. Today `fields` is always `None`. 24 proposes an opaque projection. | Only the name-to-field-id step of §9.4 changes. |
| A8 | **p2/24 R5, R8.** A hidden field cannot be a predicate, and a lost or stale compiled input refuses admission. Search meets R5 by never consulting the field (§9.4) and R8 by answering `503`, not an empty page. | Draft. | — |
| A9 | **p2/24, decided by Craig 2026-11-06.** Explicit field restrictions also bind a platform admin's ordinary record session. Search takes `ReadScope` as it comes and has no admin branch, so a restricted admin's search admits the same fields as any restricted caller. | Decided; spec 24 is being closed. | — |
| A10 | **p2/11.** `kn_nats::work` is on kn-sdk-rust `main`. The `events.consumer.*` settings came with kn-core PR 113. Search does not use that PR's `event_dead_letter` or `kn-core events dead` (§9.5). | Yes, both merged. | — |
| A11 | **p2/22.** The palette exists and accepts another result group. Today kn-shell has no palette and no use of `SearchBox` (grep of `src`, `mfe`, `packages`). | Being specified. | The palette group moves to the slice that builds the palette; the results page does not depend on it. |
| A12 | **p8/01 S1, S2, S4.** The index is on the data side, is written by a consumer, joins no `public` table to a data schema, and adds no control-plane write to a record's transaction. | Met in the platform database. §9.5, §9.7 and §9.8 write `public` job rows and `kn_data` in one transaction, which an external tenant database cannot do. | Phase 8 makes those writes ordered and idempotent: index first, job row after. A rerun is already safe. |
| A13 | **p2/21 R7.** `filter[text]` names no field, so search has no protected operation to refuse: a protected field is not consulted, and the `fields` editor shows `searchable` as inert. | Draft. | If 21 refuses `searchable: true` on a protected field at write time, only §9.1's "accepted and inert" sentence changes. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | One request searches every user collection of the tenant and returns hits from any of them, each naming its collection, its record and a label. | `W/controller/SearchController.java:65-118` |
| R2 | Hits come in rank order with a stable tie-break, so the same query on the same data gives the same order. | `W/service/SearchIndexService.java:91-99`; spike k §9 item 10 |
| R3 | A query shorter than the minimum length (3 characters, trimmed) answers `200` with no hits and runs no search. | `SearchController.java:39,80` |
| R4 | The page size defaults to 20 and is clamped to at most 100. | `SearchController.java:37-38,84` |
| R5 | A field is indexed when it is active and `searchable`. The collection's display field is indexed whether or not it is `searchable`. | `SearchIndexService.java:157-176`; `V88__add_search_index.sql` |
| R6 | System collections and inactive collections are not indexed. | `W/listener/SearchIndexListener.java:135-148`; `SearchIndexService.java:81-85` |
| R7 | A hit reaches the caller only when the caller may read its record, decided against the record's own collection. Hits the caller cannot read never take a place on the page. | `SearchController.java:88-102`; `W/interceptor/CerbosRecordAuthorizationAdvice.java:310-348` |
| R8 | A server-only value never enters the index or a hit. | `SearchIndexService.java:127-147` |
| R9 | Creating or updating a record updates its index entry. Deleting it removes the entry. | `SearchIndexListener.java:94-106` |
| R10 | Changing which fields of a collection are searchable, or its display field, brings the collection's index up to date with no operator step. | `W/listener/CollectionSchemaListener.java:125-127` |
| R11 | A field becoming unavailable to the index stops matching, and its existing index content goes. | `W/listener/FieldConfigEventPublisher.java:97-102,209-222` |
| R12 | Holders of `CUSTOMIZE_APPLICATION` read per-collection index counts, and start a reindex of one collection or of all. The start answers `202` at once. | `W/controller/SearchReindexController.java:24,39-103` |
| R13 | An event too large to carry its data still indexes its record. | `SearchIndexListener.java:114-133` |
| R14 | A tenant's search sees only that tenant's records. | `SearchIndexService.java:91-99`; spike k §11.8 |
| R15 | The palette opens with Cmd/Ctrl+K, searches after a 300 ms pause, groups hits by collection, opens the record on selection and links to a full results page. | `UI/shells/EndUserShell/GlobalSearch.tsx` |
| R16 | A results page at `/{slug}/app/search?q=<text>` searches on load and on typing, and groups hits by collection. | `UI/pages/app/GlobalSearchPage/GlobalSearchPage.tsx` |
| R17 | A setup page shows total and per-collection counts, with reindex for all and per collection. | `UI/pages/SearchSettingsPage/SearchSettingsPage.tsx` |
| R18 | A label is at most 500 characters. | `SearchIndexService.java:241-244` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The route is `GET /{slug}/api/_search?filter[text]=…&page[size]=…`. `q` and `limit` are refused (`400 INVALID_QUERY`): JSON:API 1.1 reserves all-lowercase names. A missing `filter[text]` is `400`, where today it is an empty answer. | yes | Rule 2; `kn_jsonapi::admit` refuses them. A missing filter is a client bug, not a short query. |
| C2 | Hits are JSON:API resources of the record's own `type` and `id`, with `attributes` holding only the display field when it is labelable (§9.1), `links.self`, and `meta.label`. `meta.total`, `rank`, `collectionId`, `collectionName` and `displayValue` go. | yes | Rule 2. `meta.total` only ever counted the page. A raw score explains nothing to a client. |
| C3 | No `page[number]` (`400`). Search gives the top page only, as today. | yes | Today's API has no offset either; the page is the job. |
| C4 | **The index is per field, not per record** (§9.3). A query consults only the fields the caller may read. | yes | Today's one document per record turns any hidden field into a yes/no oracle. Today excludes masked fields only, so a field a profile hides still matches. Rule R5 of 24 forbids that. |
| C5 | **Labels are read live** under the caller's scope; the index stores no display value. A display field that is not labelable (§9.1) or is empty gives the record id. | yes | Today's `display_value` is one shared plaintext copy, returned to every searcher. |
| C6 | Row predicates apply inside the search statement. There is no `MAX_SCANNED` (500) walk. | yes: a caller is not short of hits because others' records outrank theirs | Post-filtering a capped walk lets rows the caller cannot read crowd out rows they can, and tells the caller so. |
| C7 | **Left out:** `sensitive` and `secret` classifications, encrypted fields, computed fields, and every type whose catalog `search` is `none`. `pii` stays in (Q1). No setting can put them back. | yes | Phase 2 table row 21; a search index is a plaintext copy. |
| C8 | Reference fields are not indexed. Today's content builder writes the raw id. | yes | Spike k item 2: 51.2 % of a complete index held only a UUID. The target's title in this record's document would answer for a record the caller may not read, and go stale. See Q2. |
| C9 | **OR of terms, ranked.** The last term is a prefix when it has at least `search.query.min-prefix-length` characters; no other term is. Text and query split on every non-alphanumeric character. Non-ASCII is kept. | yes | Spike k items 4, 5, 8, 9: OR gives +0.410 nDCG@10 over AND, and AND finds nothing for 55.1 % of queries on a complete index. A one-letter prefix walks every lexeme of that letter. |
| C10 | **Tokenizing runs in Rust, not SQL.** Spike k's `regexp_replace(t, '[^[:alnum:]]+', ' ', 'g')` cannot be used: Kelta Next's databases have ctype `C` (spec p1/08 X10), where it deletes every non-ASCII letter. | no | Run on `postgres:15` with `--locale=C`: `Crème brûlée` became `Cr me br l e`, and `to_tsvector` left `École` and `école` as two lexemes. Rust's `char::is_alphanumeric` and `to_lowercase` are locale-free. |
| C11 | **Rank is `ts_rank(tsv, q, 1)` summed over the record's matched, admitted fields**, not spike k's SQL BM25 (Q3). | yes | BM25's statistics count rows and fields the caller cannot read, so hidden values would move the order of visible hits. `ts_rank` reads only the row it scores. |
| C12 | Indexing is a **work consumer that re-reads the record**. It reads no value from the event. A failure retries, then the record's id goes to `search_retry` for the background task to retry (§9.5). This amends spec p1/05 C18 for this consumer, which sends a dead message to `event_dead_letter`. | no | Today's listener catches every exception and acks, and spike k found the drops silent. Re-reading makes order irrelevant, so no `StaleFilter` is needed, and slim events need no second path (R13). Spike k item 1's first choice was a write in the record's transaction; p8/01 S2 and S4 and the Phase 2 table rule that out. |
| C13 | A search or index failure is an error (`503`), never an empty result. | yes | `SearchIndexService.search` returns `List.of()` on any exception, and the palette's `catch` returns `[]`: an outage looks like no matches. |
| C14 | Reindex is **durable and never empties the index first**. A job survives a restart and search keeps answering during it. | yes | Today's `@Async` run deletes the collection's rows first and dies with its pod. |
| C15 | `GET` of index status and `POST` of a reindex are JSON:API resources: `search-indexes`, `search-reindexes` (§9.7). | yes | Rule 2. |
| C16 | A check compares indexable records with the index **by id and by timestamp**, in both directions, shows the result per collection, alerts, and repairs per record (§9.8). | yes | Spike k item 1. Counts alone let an orphan cancel a missing record. |
| C17 | No display-field fallback through `name`, `title`, `label`, `subject`. | yes | Rule 1: that list is hardcoded schema guessing. A collection with no display field indexes its `searchable` fields and labels hits with the record id. |
| C18 | The catalog's `search` values get a meaning: `fulltext` stems with the tenant's configuration; `exact` uses `simple` and also keeps the value's alphanumerics as one lexeme (§9.2). `RICH_TEXT` indexes text nodes only. | yes | Spec p2/05 D13 left this to this slice. A phone number must match however it was typed. |
| C19 | The text-search configuration is a setting, default `english`. Rows store its name as `text`. | no | Spike k item 7, with one correction: a `regconfig` column would make `pg_upgrade` refuse the cluster. |
| C20 | `@@` runs under plain RLS. `ts_match_vq` is **not** marked LEAKPROOF (Q4, §9.6). | no | LEAKPROOF lets the shared GIN read every tenant's postings before RLS, which makes query time an oracle for words in other tenants. It would also need a superuser, and kn-core has none (`docs/schema.md`). |
| C21 | An over-long field value is cut at `search.index.max-field-bytes`, and a metric counts it. | no | A `tsvector` above 1 MB raises an error (the limit is on the output, not the input). Today such an error is swallowed and the whole record goes unindexed. |
| C22 | kn-core never logs, traces or stores the query text. The database must not either: every cluster serving search sets `log_parameter_max_length = 0`, and a startup check reports a different value (§9.6). | no | It is user data. Today's analytics capture is not kept (§4). `log_min_duration_statement` logs bind parameters in full by default, so a slow search would log its query and a slow index write its tokens. The setting is superuser-only, so kn-core cannot set it. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Analytics capture of each query (`captureSearch`) and spike k item 11's click capture | ROADMAP moves it to a `search.performed` platform event, which needs Phase 4's module events. No Phase 2 consumer exists, and a query text in an event is a new copy of user data. | `ROADMAP.md` → `SearchController → AnalyticsCaptureService`; → Platform events |
| Semantic search | `later` | row `ai.semantic-search` |
| MCP search tool | Phase 5; it calls this API | row `mcp.user-search-tools` |
| Masking exclusion | Masking is `later`. When it lands, a masked field joins §9.1's exclusions in that slice. | Phase 2 decisions Q1a; spec p2/24 §4 |
| `DELETE_SYSTEM_COLLECTION_INDEX` | Cleans up a bug of today's listener. System collections never enter this index (R6). | `SearchIndexService.java:73-79,422-426` |
| Palette "recent items" and navigation shortcuts | Slice 22 owns the palette over route rows. | Phase 2 table, slice 22 |
| `pg_search` | Fails the relevance criterion on production queries, kills streaming standbys, and its fix needs a commercial licence. | spike k verdict, §7, §8 |

## 5. Open questions

None open. Craig accepted every recommendation below on 2026-11-06; each stands as a decision.

- **Q1. Is a `pii` field searchable?** *Decided 2026-11-06: yes.* Finding a person by name or email is
  the main job of search, and Phase 2's table leaves out only `sensitive` and `secret`. Field-level
  security still hides a `pii` field per profile. The cost is that the index holds lexemes of
  personal data; it sits beside the record, under the same tenant isolation and backups. An admin
  who wants a field out marks it `sensitive` or clears `searchable`.
- **Q2. Should a record be findable by the title of the record it references?** *Decided 2026-11-06:
  no, not in Phase 2.* Indexing the target's display value puts the target's text in a document
  whose authorization is the source's, so a caller who cannot read the target could still probe
  it, and every target rename would rewrite its referrers. The cost is real: in today's largest
  tenant 72 % of rows have a lookup as their display field, and those records are findable only
  through their other `searchable` fields. The tenant can mark those fields searchable. The same
  call decides the label: a lookup display field labels a hit with the record id (§9.1), because
  resolving it would read the target under the source's authorization. Today's label is the raw
  id too, so nothing is lost.
- **Q3. Is the simpler ranking acceptable for Phase 2?** *Decided 2026-11-06: yes.* `ts_rank` on split
  text with a last-term prefix, the shape designed here, scored 0.789 nDCG@10 on spike k's
  production sample (0.795 without the prefix), against 0.890 for SQL BM25, and today's production
  search scores 0.043. BM25 needs a per-tenant statistics table no one has built or
  measured, which also counts values the caller cannot read. The `SearchBackend` trait keeps BM25
  addable later, per field, once it has been measured. Saying no adds that table and its
  write contention to this slice, and an accepted residual channel to the security review.
- **Q4. Is slower search acceptable in exchange for no cross-tenant timing signal?**
  *Decided 2026-11-06: yes, leave LEAKPROOF off.* Spike k measured 119 ms p50 under plain RLS and
  0.48 ms with `ts_match_vq` marked LEAKPROOF. The review measured what that speed buys an
  attacker, on `postgres:15` with kn-core's policy form, as a tenant holding none of the term: an
  absent term took 0.12 ms, one in 1,000 of another tenant's rows 0.61 ms, in 10,000 rows 2.62 ms,
  in 300,000 rows 20.9 ms. So any user could learn whether a word or prefix is common in another
  tenant, and within a tenant whether a hidden field holds it. Without LEAKPROOF the same terms
  took 32.8 ms and 31.6 ms: no signal. Detection over HTTP was not measured. The cost is palette
  latency near 120 ms on the largest tenant instead of under 25 ms. Saying no needs per-tenant
  GIN storage first, a design not yet measured (§9.6).

## 6. Test map

`A/` is `acceptance/`. Black-box cases are drafts in this PR, skipped until the stack has
`p2/32`. Internal rules are unit or integration tests the implementer writes in kn-core.

| Rule | Test | Where |
|---|---|---|
| R1, C2 | `A/api/tests/search.spec.ts › a hit is the record's own resource with a label` | Kelta Next suite |
| R2 | `A/api/tests/search.spec.ts › the same query gives the same order` | Kelta Next suite |
| R3 | `A/api/tests/search.spec.ts › a short query answers no hits` | Kelta Next suite |
| R4 | `A/api/tests/search.spec.ts › page size defaults and clamps` | Kelta Next suite |
| R5 | `A/api/tests/search.spec.ts › a searchable field and the display field match; another does not` | Kelta Next suite |
| R6 | `A/api/tests/search.spec.ts › system collections are not searched` | Kelta Next suite |
| R7, C6 | `A/authz/tests/search-access.spec.ts › a collection the caller cannot read gives no hits` | Kelta Next suite |
| R7, C6 | `kn_core::records_it::search::row_conditions_apply_inside_the_statement`; `::denied_rows_do_not_crowd_out_a_readable_row` (scopes from `ReadScope::testing_rows`). Slice 25's spec adds the black-box owner-scope case. | kn-core integration |
| R8, C7 | `A/authz/tests/search-access.spec.ts › protected fields never match`; `› a field protected after indexing stops matching` | Kelta Next suite |
| R8, C7 | `kn_core::records_it::search::indexer_selects_only_indexable_columns` | kn-core integration |
| R9 | `A/api/tests/search.spec.ts › an update and a delete reach the index` | Kelta Next suite |
| R9, C12 | `A/platform/tests/lost-event.spec.ts › the search index sees every committed create`. It runs only with `SEARCH_CHECK=1`, so the Phase 2 gate list must set that. | Kelta Next suite |
| R10 | `A/api/tests/search.spec.ts › turning searchable on finds existing records` | Kelta Next suite |
| R11, C4 | `A/api/tests/search.spec.ts › turning searchable off stops matches at once` | Kelta Next suite |
| R11 | `kn_core::records_it::search::purge_commits_with_the_definition_change`; `::indexer_racing_a_purge_writes_nothing_after_it` (the indexer holds its lock while the definition write starts); `::definition_write_locks_the_collection_before_ddl_and_purge`; `::indexer_racing_a_field_add_does_not_deadlock`; `::two_concurrent_field_creates_do_not_deadlock`; `::field_update_racing_a_collection_delete_does_not_deadlock`; `::a_definition_write_on_a_busy_collection_answers_503`; `::indexer_racing_a_unique_change_does_not_deadlock` | kn-core integration |
| R12, C15 | `A/api/tests/search.spec.ts › reindex is a resource an admin starts and reads` | Kelta Next suite |
| R12 | `A/authz/tests/search-access.spec.ts › index status and reindex need CUSTOMIZE_APPLICATION` | Kelta Next suite |
| R13 | `kn_core::records_it::search::a_slim_event_indexes_its_record` | kn-core integration |
| R14 | `A/platform/tests/search-isolation.spec.ts › a tenant never finds another tenant's record` | Kelta Next suite |
| R14 | `kn_core::records_it::search::catalog_policy_is_tenant_isolation`; `::an_unbound_transaction_sees_no_rows` | kn-core integration |
| R15 | `A/ui/tests/end-user/search.spec.ts › the palette finds a record and opens it` | Kelta Next suite |
| R16 | `A/ui/tests/end-user/search.spec.ts › the results page groups hits by collection` | Kelta Next suite |
| R17, C16 | `A/ui/tests/admin/search-settings.spec.ts › the page shows counts and starts a reindex` | Kelta Next suite |
| R18 | `core_search::tests::label_is_cut_at_the_setting` | kn-core unit |
| C1, C3 | `A/api/tests/search.spec.ts › today's parameters are refused` | Kelta Next suite |
| C4 | `A/authz/tests/search-access.spec.ts › a hidden field neither matches nor ranks` | Kelta Next suite |
| C4, A7 | `A/authz/tests/search-access.spec.ts › hiding a field takes effect with no reindex` | Kelta Next suite |
| C5 | `A/authz/tests/search-access.spec.ts › a hidden display field labels the hit with its id`; `› a protected display field labels the hit with its id`; `A/api/tests/search.spec.ts › a lookup display field labels the hit with its id` | Kelta Next suite |
| C8 | `A/api/tests/search.spec.ts › a reference id does not match` | Kelta Next suite |
| C9 | `A/api/tests/search.spec.ts › terms are ORed and ranked`; `› identifiers split on punctuation`; `› the last term is a prefix` | Kelta Next suite |
| C10 | `A/api/tests/search.spec.ts › non-ASCII text is found in any case` | Kelta Next suite |
| C11 | `kn_core::records_it::search::rank_reads_only_admitted_rows` | kn-core integration |
| C12 | `kn_core::records_it::search::a_failure_retries_then_records_the_id_without_values`; `::a_retry_row_failing_in_sql_is_retried_with_backoff_and_capped`; `::an_unparsable_message_stores_nothing`; `::an_unknown_tenant_on_the_last_delivery_acks`; `::events_out_of_order_end_on_the_latest_row` | kn-core integration |
| C13 | `kn_core::records_it::search::a_failed_query_is_503`; `A/ui/tests/end-user/search.spec.ts › a failed search says so` | kn-core; Kelta Next suite |
| C14 | `kn_core::records_it::search::reindex_resumes_after_a_crash`; `::search_answers_during_reindex`; `::reindex_removes_rows_of_deleted_records`; `::an_enqueue_during_a_job_restarts_its_pass`; `::an_enqueue_then_a_crash_still_restarts_the_pass`; `::a_record_failing_in_sql_does_not_stop_a_job`; `::purge_collection_clears_its_job_rows`; `::one_active_job_for_every_collection` | kn-core integration |
| C16 | `kn_core::records_it::search::coverage_finds_a_missing_stale_and_orphan_row`; `::coverage_feeds_ids_to_search_retry`; `::exact_rows_are_not_stale_against_the_text_config`; `::a_value_with_no_tokens_is_not_missing`; `::one_pod_runs_a_coverage_check`; `::a_new_collection_gets_a_coverage_row`; `::coverage_publishes_only_a_finished_walk`; `::coverage_removes_orphans_past_the_last_record`; `::coverage_leaves_a_capped_row` | kn-core integration |
| C17 | `A/api/tests/search.spec.ts › a collection with no display field labels hits with the id` | Kelta Next suite |
| C18 | `A/api/tests/search.spec.ts › an exact field matches however it was typed`; `core_search::tests::rich_text_indexes_text_nodes_only` | Kelta Next suite; kn-core unit |
| C19 | `kn_core::records_it::search::config_is_a_text_column` | kn-core integration |
| C20 | `kn_core::records_it::search::no_search_function_is_leakproof`; `::startup_reports_database_settings`; §9.6's latency bar | kn-core integration; operator |
| C21 | `kn_core::records_it::search::an_over_long_value_is_cut_and_counted` | kn-core integration |
| C22 | `kn_core::records_it::search::query_text_reaches_no_log_or_span`; `::startup_reports_database_settings` | kn-core integration |
| §9.1 | `core_search::tests::a_custom_type_on_uuid_storage_is_not_indexable`; `::labelable_is_false_for_each_excluded_kind`; `::a_multi_valued_field_indexes_each_element` | kn-core unit |
| §9.2 | `core_search::tests::tokens_are_normalized_and_keep_marks`; `::a_short_last_term_is_not_a_prefix`; `::punctuation_alone_gives_no_tokens` | kn-core unit |
| §9.5 | `kn_core::records_it::search::every_definition_change_keeps_or_purges` (one case per row of the table in §9.5) | kn-core integration |
| §9.6 | Latency and relevance check of §9.6, recorded in this spec before it says Built | operator, spike k's clone |

## 7. Contracts touched

`kn-protocol` first (rule 9):

- `openapi/core/search.yaml` (new): `GET /{slug}/api/_search`,
  `GET /{slug}/api/admin/search-indexes`, `POST /{slug}/api/admin/search-reindexes`,
  `GET /{slug}/api/admin/search-reindexes/{id}`. The generated operation and type-name lists.
- kn-core `metadata/system/platform/setting-definitions.json` and its seed: the `search.*` settings of §9.9. kn-protocol's copy holds only `export.*`, so it does not change.
- No event type. The consumer reads the existing `record` family. No AsyncAPI change.
- `errors.yaml`: no new code. `400 INVALID_QUERY` and `503 DATABASE_BUSY` exist.
- kn-core's `ui-routes` seed: the results page and the setup page. Their components join kn-shell's
  catalog and `metadata/system/records/components.json` together (spec p2/09's skew check).

## 8. Docs to update

- kn-core: `docs/query.md` (search section), `docs/schema.md` (`kn_data.search_document`,
  `search_reindex`, `search_coverage`, `search_retry`), `docs/events.md` (the consumer), `docs/runbooks/search.md` (new: coverage,
  failed records, why LEAKPROOF stays off), `CLAUDE.md` package map (`core-search`).
- kn-dev: `compose/infra.yaml` (`log_parameter_max_length=0` on `postgres`), the Phase 2 gate list when it lands (`SEARCH_CHECK=1`, so the lost-event case runs), `CLAUDE.md`
  (the consumer and the `search reindex` task in `kn serve`, `enqueue-search-reindex` in `kn
  migrate`), this status line, the rows' inventory notes, `specs/p2/README.md`, and spec p1/05 C18, which gains
  this consumer's exception (C12).
- kn-shell: `CLAUDE.md`, catalog entries. kn-sdk-web: the search client.
- homelab-argo: `log_parameter_max_length: "0"` in the CNPG parameters of every cluster serving
  search, staging first (C22). p8/01's DBA script carries the same line for external databases.

## 9. Design

### 9.1 What is indexed

A field is **indexable** when all of these hold. The rule is one function, used by the indexer, the
purge and the query, so they cannot disagree.

1. The field is active, of an active user collection (R5, R6).
2. It is `searchable`, or it is the collection's display field (R5).
3. Its field type's catalog `search` is `fulltext` or `exact`, and its storage type is `string` or
   `text`. Every seeded entry already pairs them so, and the storage check keeps a tenant's
   `CUSTOM_*` entry from indexing a reference, a number or JSON by setting `search` on it.
4. It is not server-only.
5. It is not `encrypted`.
6. Its classification is not `sensitive` or `secret`.

Conditions 4 to 6 are a security floor with no setting. They are the only reason a tenant admin
cannot make a protected value searchable, and `searchable: true` on such a field is accepted and
inert, so a later reclassification needs no second edit. The `fields` editor shows it as inert.

A display field is **labelable** for a caller when it is in `ReadScope::fields()`, meets conditions
4 to 6, has a storage type of `string`, `text`, `integer`, `decimal`, `float`, `boolean`, `date` or
`datetime`, and is single-valued (no `many` in its `storageConfig`). That is a separate function, because a number or
a date labels well and is not indexed. Anything else gives the record id: a hidden, protected,
`sensitive`, lookup, computed, multi-valued, JSON or geolocation display field. The same test decides `attributes`, so a hit
never carries what its label would not.

**How protected values stay out.**

| Path a value could take | Why it cannot |
|---|---|
| The indexer reads the record | It selects only indexable columns by name. A server-only, encrypted or `secret` column is never read into the process. |
| The event carries the value | The indexer takes only `tenantId`, `collectionName` and `recordId` from the event (C12). It never reads `data` or `previousData`. |
| A dead letter stores the message | The search consumer stores ids in its own `search_retry` and never the body (§9.5). It does not use `event_dead_letter`, whose `payload` is required. A body there would also breach p8/01 S2. |
| An encrypted value is indexed as ciphertext | Excluded by condition 5, so neither plaintext nor ciphertext is indexed. |
| A reference copies another record's text | Reference fields are `none` (C8). |
| A formula exposes a hidden input | Computed fields are `none`, so no formula output is indexed. |
| A stored label is returned | There is no stored label (C5). |
| A live label reads a protected display column | Only a labelable display field is read (above). An encrypted, server-only or `secret` display field gives the id, even though the hit matched another field. |
| The field was protected after it was indexed | The purge of §9.5, in the definition's transaction, and the query's admitted set the moment the definition is served. |
| A log or span records a value | Index errors carry ids and error classes only. The query text is never logged (C22). |

### 9.2 Tokenizing

Both index and query use one Rust function. It normalizes to NFC, lowercases with
`str::to_lowercase`, then splits on every character that is neither alphanumeric nor a Unicode mark,
so combining accents and Indic vowel signs stay inside their word. For an index value the tokens are joined by
spaces and passed to `to_tsvector`:

- `fulltext`: `to_tsvector($config::regconfig, $tokens)`, with `$config` the setting
  `search.text-config`.
- `exact`: `to_tsvector('simple', $tokens)`, with `config` stored as `simple`, plus one more lexeme, the value's alphanumerics
  concatenated. So `+1 (555) 010-9999` matches `555`, and matches `15550109999`.
- `RICH_TEXT` goes through an HTML text extractor first, so tag names and attribute values such as
  `href` are not indexed.

A multi-valued field (`MULTI_PICKLIST`) applies all of this to each element, and the tokens of all
elements form the one row; each element adds its own concatenated lexeme. A value is blank when no
element has a token.

A value is cut at `search.index.max-field-bytes` on a character boundary (C21).

For a query, the tokens are capped at `search.query.max-terms`, and the query is the tsquery
`'a' | 'b' | 'c':*`, built in Rust from tokens that hold only token characters, so no user character
can reach tsquery syntax. The last term takes `:*` only when it has at least
`search.query.min-prefix-length` characters, so `foo b` does not walk every `b` lexeme. It is bound
once and compiled twice, ORed: `to_tsquery($config::regconfig, $1) || to_tsquery('simple', $1)`, so
one query reaches stemmed `fulltext` rows and unstemmed `exact` rows. The concatenated form of the
query joins as one more term, so a phone number typed with spaces matches.

Three consequences, stated:

- Text with no tokens (punctuation alone) answers empty with no database work. The same function
  defines a blank value everywhere: an index value with no tokens is blank and has no row.
- A stop word is not dropped: the `simple` compile keeps it, so `the` as a last term also finds
  `theory`, which suits type-ahead.
- A partial word past its stem can miss until it is complete: `computi` does not match `computing`,
  whose lexeme is `comput`. Indexing unstemmed lexemes too would fix that at twice the lexemes and
  with stop words in every row. §9.6's relevance check measures this shape, which spike k did not:
  its `english || simple` OR is new here.

### 9.3 Storage

```sql
CREATE SCHEMA kn_data;
CREATE TABLE kn_data.search_document (
    id            uuid PRIMARY KEY,
    tenant_id     uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    record_id     uuid NOT NULL,
    field_id      uuid NOT NULL,
    config        text NOT NULL,
    tsv           tsvector NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL,
    UNIQUE (tenant_id, collection_id, record_id, field_id)
);
CREATE INDEX ix_search_document_field ON kn_data.search_document (tenant_id, field_id);
```

There is no GIN index on `tsv`: with LEAKPROOF off (C20) no plan can read one, so it would cost
writes only. RLS is enabled and forced with the one `tenant_isolation` policy. One row exists per indexable,
non-blank field value. Field ids are stable across renames, so a rename rewrites nothing.

**Why `kn_data`.** p8/01 names `kn_data` as the home of search documents, and S1 forbids a statement
joining a data schema to `public`. This table joins a user table in §9.4, so it cannot be in
`public`. It cannot be in `t_<hex>`: spec p1/07 keeps that schema to user tables, and reconcile
would report it. `migrate` creates schema `kn_data` in the platform database with this one table,
and `0006`'s default privileges already grant the app role `USAGE`. Phase 8's data-plane migration
creates the same table name, with `CHECK (tenant_id = …)` in place of the foreign key, so the SQL is
the same in both placements.

**Why per field.** A profile's hidden fields differ per caller, and one shared `tsvector` per record
cannot be narrowed at query time. Rechecking hits against readable columns would still rank with
hidden terms and spend a scan budget on them. One row per field makes a hidden field simply not
consulted, makes reclassifying one `DELETE … WHERE field_id = $1`, and gives `ts_rank` only what the
caller may see. The cost is more rows: at most one per searchable field per record.

The `SearchBackend` trait (`core-search`, spike k item 3) has `replace_record`, `remove_record`,
`purge_fields`, `purge_collection` and `query`. Every method takes a `TenantTx`. `query` takes a
`SearchPlan`, which can only be built from `(Collection, ReadScope)` pairs.

### 9.4 The query

Each step runs in the request's one `TenantTx`.

1. Negotiate with `Policy::new().filter().page()`, then refuse `page[number]`, any filter other
   than `filter[text]`, and a repeated `filter[text]`. Authenticate with the record gate. A caller
   with no user is `401`.
2. Trim the text. Below `search.query.min-length` answer `200` with empty `data`, with no database
   work. Above `search.query.max-length` is `400 INVALID_QUERY` on `filter[text]`.
3. For each active user collection, call the access stage for `read`. **Denied** drops the
   collection silently. **Unavailable** (no authorization snapshot) fails the request with `503`:
   dropping it would fabricate a narrower result.
4. Admitted fields of a collection are its indexable fields ∩ `ReadScope::fields()`, by id. A
   collection with none drops out. If none remain, answer empty.
5. Run the candidate statement. `$open` holds the admitted field ids of every collection whose scope
   `is_all()`. Each collection with row conditions gets its own branch, joined to its live table:

   ```sql
   WITH query AS (SELECT to_tsquery($config::regconfig, $1) || to_tsquery('simple', $1) AS q)
   SELECT collection_id, record_id, score FROM (
       SELECT d.collection_id, d.record_id, round(sum(ts_rank(d.tsv, query.q, 1))::numeric, 5) AS score
       FROM kn_data.search_document d, query
       WHERE d.field_id = ANY($open) AND d.tsv @@ query.q
       GROUP BY 1, 2
     UNION ALL
       SELECT d.collection_id, d.record_id, round(sum(ts_rank(d.tsv, query.q, 1))::numeric, 5)
       FROM kn_data.search_document d
       JOIN "t_…"."tickets" r ON r.id = d.record_id
       CROSS JOIN query
       WHERE d.field_id = ANY($tickets) AND d.tsv @@ query.q AND <the scope's conditions on r>
       GROUP BY 1, 2
   ) hits
   ORDER BY score DESC, collection_id, record_id
   LIMIT $candidates
   ```

   `$candidates` is the page size times `search.page.overfetch`, so step 6 can drop rows and still
   fill the page. The rounding keeps the order stable when a parallel plan sums in another order.

   The row conditions come from core-query's existing SQL builder (`Source`, `sql::build`), so they
   mean what they mean on a list. The tenant is RLS's: no tenant id is bound here.
6. For each collection among the candidates, one statement reads the labelable display column, or
   only `id` if there is none, `WHERE id = ANY($ids) AND <the scope's conditions>`, through a new
   `Engine` method beside `readable`. An id that does not come back is dropped: it was deleted
   within the consumer's lag, or its index row is an orphan that §9.8 removes. The page is cut to
   its size. This is also the second check of every hit.
7. Render: `type`, `id`, `attributes` with the display field if labelable, `links.self`,
   `meta.label`.

Because `ts_rank` reads only the row it scores, a visible hit's position depends only on its own
admitted field rows, and a denied row is never in a branch's result. Hits the caller cannot read
take no place on the page and leave no trace in the document.

**Residual channels, stated.** Latency is not constant, but with LEAKPROOF off (C20) the scan walks
only rows of the caller's tenant in admitted fields, so its cost does not depend on other tenants'
terms or on hidden fields. A row-conditioned branch does evaluate rows the caller cannot read, so
within one collection a query's cost can vary with their number; this slice makes no timing claim
there, as spec p2/24 makes none for formulas. Between a value's change and the consumer's run, a hit
can reflect the old value of a field the caller may read; its label is always live. Admission is
current at all times.

### 9.5 Keeping the index right

The consumer is `kn_nats::work` on `KELTA_RECORDS`, durable `kn-core-search-indexer`,
`Start::New`, subject `kelta.record.changed.>`, with `events.consumer.*`. It runs as a critical
background task of `kn-core` and of `kn`. For each message:

1. Check `X-Tenant-Id` against the envelope. A mismatch or an unparsable body is
   `WorkFailure::Permanent`. An unknown tenant retries.
2. Open a `TenantTx`. Read the definition with `load_by_name(tx, name, true)`, which holds the
   `collection` row `FOR SHARE`, so no definition change commits under this message. No collection,
   or a system or inactive one: ack.
3. Take `pg_advisory_xact_lock` on a hash of the collection and record ids, then read the row's
   indexable columns. Both events of a record serialize here, and `READ COMMITTED` (`TenantTx`'s
   level) means the later one reads the latest commit, so order does not matter. Handlers are
   idempotent, as `kn_nats::work` requires.
4. Row gone: remove the record's rows. Otherwise replace them. Commit, then ack.

The durable is created by `provision-streams` in `kn migrate`, so it exists before
`enqueue-search-reindex` runs and no event falls between them.

**Failures.** The body never leaves the stream. `search_retry` is a tenant table in `public` with
primary key `(tenant_id, collection_id, record_id)` and `error_class`, `attempts`, `next_attempt_at`,
`first_failed_at`: ids and an error class only. When deliveries run out, `WorkHandler::dead_letter`
reads the collection's id by the event's name, upserts one row, and acks; a collection that is gone
leaves nothing to retry. Each poll of §9.7's task first commits a claim: one `UPDATE` over up to
`search.reindex.batch-size` due rows, sorted by key and locked with `FOR UPDATE SKIP LOCKED`, raises
`attempts` and moves `next_attempt_at` by `search.retry.base-delay-seconds`, doubled per attempt and
capped at `search.retry.max-delay-seconds`. Because the count commits before the work, a record that
aborts its transaction cannot escape it. Then each claimed record runs steps 2 to 4 in **its own
transaction**, the collection's name found by `collection_id`, and a success deletes the row. So
recovery from an outage needs no human and no replay. A row at `search.retry.max-attempts` is capped:
it is no longer claimed, it stays, it is what `failedRecords` and the gauge
`kn.search.failed_records` count, and only a reindex pass over the record clears it. No `kn-core
events dead` replay applies: it republishes a message to every `KELTA_RECORDS` durable, and search
has nothing it should republish.

A message with no usable tenant stores nothing, because no `TenantTx` can be opened for it: an
unparsable body, a tenant mismatch, or an unknown tenant on its last delivery. The handler counts
`kn.search.unparsable`, logs the stream sequence and acks, and §9.8 finds any record it concerned.

**Definition changes.** Every write that runs DDL on a collection's table (field create, update and
delete, `set_unique`, `unique_constraints::apply`) or can change indexability follows one order:

1. `SELECT … FOR NO KEY UPDATE` on the `collection` row, under a `lock_timeout` of
   `metadata.ddl.lock-timeout-ms` set through a new kn-db helper. This replaces stage 1a's `FOR KEY
   SHARE` on the parent, so it comes before the tenant's DDL lock. A field update or delete today
   locks its own row first (`pipeline.rs`), which cycles with a collection delete, so the pipeline
   gains a pre-lock stage for `fields`: read `collectionId` unlocked, lock the collection, lock the
   field, and recheck `collectionId`. All writes then take the collection first. The lock conflicts
   with an indexer's `FOR SHARE` and does not block foreign-key checks on `collection`.
2. The DDL lock, DDL, then the purge or enqueue of the table below, through the hooks of
   `core_metadata::definitions`.
3. `bump_version`, and commit.

kn-core's `fields.rs` runs DDL first and bumps after, which deadlocks with an indexer that holds
`FOR SHARE` and reads the user table (reproduced: `deadlock detected`). Keeping stage 1a's `FOR KEY
SHARE` and adding `FOR UPDATE` after it deadlocks two concurrent field creates (reproduced), so this
lock replaces that one and is `NO KEY`. The lock waits for any indexer holding `FOR SHARE`, and any
later indexer waits for the commit and then reads the new rule, so nothing can write a purged field
back. The review reproduced one surviving row with purge-then-bump and none when the collection
row was locked first.

`FOR SHARE` lockers overtake a queued writer, so on a hot collection the wait has no natural end
(measured: 13.6 s behind overlapping 3 s holders). The `lock_timeout` bounds it: the write answers
`503 DATABASE_BUSY` and the client retries, so a schema change on the busiest collection can need a
retry.

| Change | Effect |
|---|---|
| A field stops being indexable: `searchable` off, display field moved, deactivated, deleted, type to a `none` type, made server-only, encrypted, `sensitive` or `secret` | `purge_fields` in the same transaction |
| A field becomes indexable | enqueue a reindex of the collection (a `search_reindex` row in the same transaction) |
| A field's type moves between `fulltext` and `exact` | enqueue a reindex |
| A tenant's `CUSTOM_*` field-type entry changes `search` (spec p2/05 allows it) | the `field-types` write locks each collection with a field of that type, in id order, then purges (to `none`) or enqueues a reindex (from `none`, or between `fulltext` and `exact`) |
| A collection is deleted or deactivated | `purge_collection` in the same transaction, which also deletes the collection's `search_retry` and `search_coverage` rows and its active jobs |
| A collection is reactivated | enqueue a reindex |

`search.text-config` is a setting, with no definition write to hook, and may change at tier or
platform scope for many tenants. So §9.8's check compares a `fulltext` row's `config` with the
tenant's current value, and a difference enqueues a reindex within one interval. Until that job
passes a row it may miss stemmed terms of the new configuration; the `simple` compile still reaches
it. The `config` column exists for this comparison.

For a tenant on an external database (Phase 8) the `FOR SHARE` lock does not cross databases. That
slice must rerun the purge after `events.consumer.handler-timeout-ms`. Admission is unaffected,
because step 4 of §9.4 reads the served definition.

**Bulk paths.** Every record write goes through the pipeline and so emits an event, bundles and
config apply included. A path that writes records another way, such as `kn-migrate-from-kelta`,
enqueues a reindex when it finishes. A restored external database does too (p8/01).

### 9.6 Latency without a superuser

Under RLS, `@@` is not leakproof, so the planner cannot use it as an index condition. Spike k
measured 119 ms p50 for 164,174 rows under plain RLS, and 0.48 ms with `ts_match_vq` marked
LEAKPROOF. On `postgres:15` with this table's shape the plan walks `ix_search_document_field` and
filters `@@`, so the per-field index limits the scan to admitted fields of the caller's tenant, and
the table needs no GIN index.

**LEAKPROOF stays off (Q4).** It reads the shared GIN before RLS, so query time reveals terms in
other tenants' rows and in hidden fields; §5 has the measurements. This also removes the superuser step: no init script line, nothing a dump or an upgrade can reset.
C22's log setting is the one operator requirement left. A test asserts that
no function search uses has `proleakproof` set by this slice's migrations.

Two alternatives are not taken. Spike k item 12's SECURITY DEFINER function, which it did not
measure, would read the same shared GIN and carry the same channel, and it steps outside rule 4's
one elevation. Per-tenant GIN storage (`search_document` partitioned by tenant) would give each
tenant its own postings, but pruning on an RLS predicate is unmeasured. It is the next design if
the bar below is missed, and it would be a spec change.

A `search database settings` startup check warns when `log_parameter_max_length` is not `0` (C22)
or when an operator has marked `ts_match_vq` or `ts_match_qv` LEAKPROOF. It does not gate readiness.

**Check before Built.** Spike k measured one `tsvector` per record, on a sample where 55 of 60
queries came from one agent-driven tenant, with one judge, no authorization replay and no
concurrency. This shape is new, so the implementer repeats the measurements on the clone, and this
spec records them:

| Measure | Bar | Source of the bar |
|---|---|---|
| p95 latency, one search, the 164,174-row tenant | ≤ 250 ms | this spec: about twice spike k's 119 ms p50 |
| p95 latency, same, 20 concurrent searches | reported | spike k did not measure it |
| nDCG@10 on the 54 judged queries, per-field sum of `ts_rank`, this query shape | ≥ 0.77, within 0.02 of spike k's `split_or_lastpfx` 0.789 | spike k §11.5 |
| A common term in that tenant (ranking every match) | reported; under `api.request-timeout-seconds` | spike k §3.1 |
| Five row-conditioned collections in one search (slice 25) | reported by slice 25's spec, which sets a branch cap if needed | §9.4 has one branch per scoped collection |

A miss is a spec change, not a local fix.

**Measured at Built (2026-11-07): not yet.** The implementer session ran without the spike k
clone, so the table above has no measured row. Accepted risk, for Craig's review: Built ships
on the functional suites, and the latency bar is checked on the clone before any tenant's
Phase 7 move relies on search. A miss still means per-tenant GIN storage, by a spec change.

### 9.7 Reindex and status

`search_reindex` is a tenant table in `public`: `id`, `tenant_id`, `collection_id` (NULL: every
user collection at start), `state` (`PENDING`, `RUNNING`, `DONE`, `FAILED`), `generation`,
`pass_generation`, `cursor_collection`, `cursor_record`, `indexed`, `attempts`, `lease_id`, `leased_until`,
`created_by`, `created_at`, `updated_at`, `finished_at`. It holds ids and counts only. One active
job per `(tenant_id, collection_id)` is enforced by a partial unique index with `NULLS NOT
DISTINCT`, so the all-collections job is unique too. A second enqueue finds the active job and adds
one to its `generation`; a `POST` answers `202` with that job. A pass saves `pass_generation` when it
starts, and a resumed pass keeps it. A pass that ends with `generation` above `pass_generation`
clears its cursor and runs again, because records it already passed may have become indexable.

A background task `search reindex` loops the tenants every `search.reindex.poll-seconds`, one
`TenantTx` each (rule 4). It claims a job with `FOR UPDATE SKIP LOCKED` and a lease of `search.reindex.lease-seconds`, which
each batch's commit renews, so the lease must exceed one batch. It handles
`search.reindex.batch-size` records per transaction by keyset on `id`, using §9.5's steps 2 to 4,
and saves the cursor in the same transaction, which checks `lease_id` so a pod past its lease writes
nothing. A crash resumes at the cursor when the lease ends. At the end of a collection it deletes,
in keyset batches, rows whose record no longer exists or whose field is not indexable, which a join
in `kn_data` allows, and writes the collection's `search_coverage` row. Nothing is deleted first, so
search keeps answering (C14). A SQL error aborts the batch's transaction, so a failed batch rolls back and reruns one record per
transaction, and a record that fails alone goes to `search_retry` while the job moves on: one bad
record cannot stop a job. After `search.reindex.max-attempts` batches fail even that way (a database
outage) the job is `FAILED`, with an error class, never a value. A job cancels nothing and a rerun is safe.

A `kn migrate` step, `enqueue-search-reindex`, adds one job per tenant that has user collections and
no finished job, because a new durable starts at "new" and existing records have no event.

Both routes need `CUSTOMIZE_APPLICATION`, checked by the access stage; others get `403 FORBIDDEN`.

- `GET /{slug}/api/admin/search-indexes`: one `search-indexes` resource per active user collection
  (`id` the collection's id), attributes `collection`, `indexableRecords`, `indexedRecords`,
  `missingRecords`, `staleRecords`, `orphanRecords`, `failedRecords`, `checkedAt`, and a to-one
  relationship `reindex` to the active `search-reindexes` job or null. `meta.totalIndexed`.
- `POST /{slug}/api/admin/search-reindexes`: a `search-reindexes` resource with optional attribute
  `collection`. An unknown or system collection is `422` at `/data/attributes/collection`. Answers
  `202` with the resource and `Content-Location`.
- `GET /{slug}/api/admin/search-reindexes/{id}`: the job. The setup page polls it.

### 9.8 Coverage

`search_coverage` is a tenant table in `public`, one row per user collection: `indexable`,
`indexed`, `missing`, `stale`, `orphan`, `checked_at`, then the walk's own `lease_id`,
`leased_until`, `cursor_record` and running counts, which replace the published ones only when the
walk ends, so readers never see a partial number.
§9.7's `GET` reads it, with `failedRecords` from `search_retry`. Every poll inserts a row for any
active user collection without one, so a new collection is covered. A row due after
`search.coverage.interval-seconds` is claimed by lease, as a job is, so one pod runs a check. The
check walks the collection by keyset, one `search.reindex.batch-size` transaction at a time, each
holding `FOR SHARE` on the collection as an indexer does, so a stale definition cannot delete a
fresh row. It saves its cursor and counts, and uses §9.2's function to decide what is blank. Its last
step is an open range past the final record, so an empty table and trailing orphans are reached:

- **Missing:** a record with a token in an indexable column and no index row.
- **Stale:** an index row older than its record's `updated_at`.
- **Orphan:** an index row whose record or field no longer qualifies.

Records written in the last `search.coverage.grace-seconds` are not counted, so lag is not a gap. A
job's own pass counts everything, since it just indexed them. Missing and stale ids go to `search_retry`, due at once, unless the id already has a capped row,
which stays capped; orphan rows are deleted in the walk, so repair is per record and
costs what is wrong. A `fulltext` row of another `config` enqueues a reindex instead (§9.5); `exact`
rows hold `simple` and never differ. That check runs once per walk, in the transaction that
publishes it, as two ranges on `ix_search_document_config` (kn-dev spec ops/db-query-load A1–A3); a
job's own pass does not run it, since the pass rewrote every row in the current `config`. `kn.search.coverage_missing` (gauge over the three kinds, no
tenant label, since tenants are unbounded) and a `warn` with the collection's id alert the operator.
So a consumer down longer than the stream's max age (`events.stream.kelta-records.max-age-ms`, 24 h
by default), a lost update and a lost delete are repaired by the next check, and a record that still
fails stays visible in `failedRecords`.

Metrics: `kn.search.indexed`, `kn.search.purged`, `kn.search.truncated`, `kn.search.unparsable`, `kn.search.failed_records`,
`kn.search.query_seconds`, `kn.search.coverage_missing`, and the existing `kn.events.consumer.*` for lag and dead letters.

### 9.9 Settings

Every one is a setting with a seeded default (rule 1). Scopes are `platform, tier, tenant` for
`search.text-config`, `search.query.min-length`, `search.page.default-size` and
`search.label.max-length`, and `platform` for the rest. Schema bounds hold the rules a value could
break: `min-length` and `min-prefix-length` at least 2, `max-size` at most 100 (R4), `label.max-length` at most 500 (R18). The route clamps `default-size` to `max-size`. No setting changes §9.1's floor.

| Key | Default | What |
|---|---|---|
| `search.text-config` | `english` | Text-search configuration, one of PostgreSQL's built-ins (schema enum) |
| `search.query.min-length` | 3 | R3 |
| `search.query.min-prefix-length` | 3 | C9 |
| `search.page.default-size` | 20 | R4 |
| `search.page.max-size` | 100 | R4 |
| `search.label.max-length` | 500 | R18 |
| `search.page.overfetch` | 2 | §9.4 candidates per page slot |
| `search.query.max-length` | 256 | Longest text; `400` past it |
| `search.query.max-terms` | 16 | Terms kept from one query |
| `search.index.max-field-bytes` | 262144 | C21 |
| `search.reindex.batch-size` | 500 | §9.7, today's page size |
| `search.reindex.poll-seconds` | 15 | §9.7 and failed-record retries; one idle transaction per tenant each poll |
| `search.reindex.max-attempts` | 5 | §9.7 |
| `search.reindex.lease-seconds` | 120 | §9.7, §9.8 |
| `search.retry.base-delay-seconds` | 30 | §9.5 |
| `search.retry.max-attempts` | 10 | §9.5 |
| `search.retry.max-delay-seconds` | 3600 | §9.5 |
| `search.coverage.interval-seconds` | 3600 | §9.8 |
| `search.coverage.grace-seconds` | 300 | §9.8 |

### 9.10 Shell

The palette's record group and the results page call `@kn/sdk`'s search client. The palette debounces
300 ms through `SearchBox`, and the server's empty answer to a short query is the rule, so the client
holds no copy of the minimum length. A failed search
shows an error line, never "no results" (C13). A hit opens through the record route by name, as
every page link does (`route-literal-dirs`). The results page is an end-user route, seeded in
`ui-routes`, on the `SearchBox` block. The search settings page is a setup page in the setup bundle
(design call 10), so non-admin browsers never load it.

Slice 32 is not on the Phase 2 list of security slices, but its route reads through `read_scope`, so
any PR touching `crates/core-authz/` is a security PR by rule 10. This spec asks for the reviewer
bot, as a security slice's does.

## 11. Built (implementer, 2026-11-07)

Design calls the spec left open, made while building:

- **Integration tests live in kn-core**, in `crates/kn-core/src/records_it/search.rs`. Only the core
  service holds the migrations and the definition hooks together, so the test map names
  `kn_core::records_it::search::…`.
- **Labels come from `Engine::labels`**, which reads the display column under the caller's read
  scope. Search does not read display values itself.
- **Admission uses core-api's `read_decision_in`.** It is the list gate run inside the search's
  own transaction, so the collection set and the candidate rows share one snapshot.
- **The definition write takes the lock first.** It locks the collection row `FOR NO KEY UPDATE`
  with kn-db's `TenantTx::lock_row_within` (kn-sdk-rust v0.22.1, `metadata.ddl.lock-timeout-ms`)
  before any DDL or purge. Validation rules keep their `KEY SHARE`.
- **A markup value is found by the field type's renderer.** A renderer of `rich_text` is indexed
  as its text.
- **The work tasks differ in how they fail.** The consumer `search indexer` is critical: readiness
  falls with it. The `search reindex` task (retries, jobs, coverage) is restartable.
- **Coverage runs one interval after a finished reindex pass.** It is not due at once.
- **A walk removes orphans in one statement per range.** The last range is open, so rows past the
  last record go too.
- **kn-shell's search page (`shell.search-results`) uses the test id `search-hit-{id}`.**
  kn-protocol's test-id pattern allows one trailing placeholder, and the record id is unique
  (kn-shell #63, which also checks the pattern in `catalog.mjs`).
- **The acceptance drafts changed in three places:**
  - Server-only is a property of the field type, not a field attribute.
  - Slice 21 refuses `searchable` on a protected field, and `secret` is fixed at creation. The
    protection cases therefore expect that refusal, and protect the display field after indexing.
  - The palette case waits for the shell before pressing the shortcut.
- **`compose/infra.yaml` and homelab staging (RZWare/homelab-argo#541) set
  `log_parameter_max_length=0`** (C22).

Accepted risks:

- §9.6's latency and ranking bars are not measured.
- kn-protocol's `package.v1.schema.json` already differed from kn-core's generated copy because of
  other open slices. kn-core #143 regenerates its own copy, but kn-protocol is not updated here.
- A database that applied migrations past 0043 before 0039–0042 land would need those applied
  out of order. kn-core's migrate decides whether that is allowed.
