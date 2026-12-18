# P9.05 — Read surfaces

> **Status:** ✅ Built (implementation PR stacked on #1050 and #1048). §5 Q1–Q2 decided by Craig
> on 2026-12-13, as recommended; the reviewer bot's 22 findings are answered in §9. The tags,
> `root-write`, the probe and the surfaces are in kn-core and kn-protocol; §6's DB tests that are
> not yet written are named in the PR body. R19's probe is batched after the §6 timing miss
> (Craig, 2026-12-13; follow-up PR "batch the realtime reach probe").
> **Security slice:** it opens search, realtime, `_aggregate`, metrics, record history, collection
> definitions, view renders and shared list views to a caller bound below the root. Each decides
> what a provider's customer sees of another customer's data (CLAUDE.md rule 10; §8 lists the new
> security paths). Craig reviews this spec and the implementation PR.
> **Repos:** kn-core, kn-protocol (tags, the package's `treeScope`); tests in kn-dev
> `acceptance/org-tree/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow). It starts once slice 04
> is built (README → Order and waves, wave 4).
> **Reference:** none for the tree ([`README.md`](README.md)). The surfaces are Kelta Next's own and
> were read at `ef353d625`: search (spec p2/32, `core-search`), realtime (spec p2/02,
> `core-realtime`), `_aggregate` (spec p2/03, `core-query/src/aggregate.rs`), metrics (spec p8/09,
> `kn-core/src/metric_definitions.rs`), history (spec p2/30, `core-query/src/engine.rs`,
> `core-metadata/src/history`), list views (spec p2/28), view renders (spec p2/29) and collection
> definitions (spec p2/10). Search's shape was measured by spike 00 (Q6, S1 against S2:
> [`RESULT.md`](../../spikes/p9-00-closure-rls/RESULT.md), `results/round2-r3.md`).

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. A
**binding** is the `(node, assignment)` a credential carries (02 R25); a **root binding** is one
whose node is the tenant's root, a **non-root binding** any other. "03 R20", "04 R14" and the like
are slices 03's and 04's rules. A **surface** is one of the reads this slice opens. **Sees** means
the surface returns, counts, ranks, labels or delivers something derived from the record. The
fixture in the cases is 03's: root → A → {A1, A2}, root → B.

## 0. Why

Slice 03 scoped the record routes: list, count, get, include, and every write. Slice 04 tagged
every operation. The other reads a person needs are still `root-only`, with `until: p9/05`:

| Surface | Operation(s) at `ef353d625` | How it reads records today |
|---|---|---|
| Search | `GET /api/_search` | its own statement over `search_document`, restricted per collection by `record_id IN (<the list's filtered statement>)`, then a label re-read of each hit (`core-search/src/backend.rs:174-215`, `api.rs:307-334`) |
| Realtime | the `/ws/realtime` handshake | the hub checks each event's images in memory against the subscription's `ReadScope`, re-reads a record it cannot decide, and decides once per user (`core-realtime/src/hub.rs:712-843`) |
| `_aggregate` | `GET /api/{collection}/_aggregate` | the list's access stage, then one `GROUP BY` with `sql::narrow` (`core-query/src/aggregate.rs:431-500`) |
| Metrics | `GET /api/metric-definitions[/{name}[/results\|/drivers]]` | `Engine::aggregate` under the caller's read decision per collection, labels through `Engine::labels` (`kn-core/src/metric_definitions.rs`) |
| History | `GET /api/{collection}/_history`, `…/{id}/_history[/{version}]`, `…/{id}/_diff`, `POST …/{id}/_revert` | a user collection's versions after a `readable()` check of the live record; a system collection's through `Scoped`, which checks id exclusions only (`core-query/src/engine.rs:944-970, 1117-1139`) |
| Collection definitions | `GET /api/collection-definitions[/{name}]` | definitions only, no record data |
| View renders | `GET /api/ui-views/{name}/render` | the definition only; the view's sources run as the caller through the record, aggregate and metric routes (spec p2/29 C5) |
| List views | the generic `GET /api/list-views[/{id}]` (shared views); `/api/me/list-views` (personal, `self` since 04) | definitions only; no route runs a view (spec p2/28): the shell runs it through the record routes |
| Exports | none | kn-core has no record export (spec ops/ui-portability D9; `dataops.data-export` is `later`, spec p6/09) |

Most of these already read through `ReadScope` and the caller's `TenantTx`, so 03's reach condition
reaches them once they are opened. Three do not: realtime decides events it did not read (03
C12), history has a path that ignores row conditions, and shared list views sit in a `root`
collection. This slice opens each surface and makes each of those three sound.

## 1. Scope

Inventory row: `core.authz.org-reach` (stays `planned` after this slice; slice 06 finishes it,
→ §8).

- **The tags** of every `until: p9/05` operation (04 R5: this slice's PR removes `p9/05` from
  `pendingSlices`).
- **Search** at a node: the reach through the live record, no node on `search_document`.
- **Realtime** at a node: the socket, the per-binding decision and the reach probe at delivery;
  what a socket does when its binding or the tree changes under it.
- **`_aggregate` and metrics** at a node.
- **History** at a node: per-record history, and the system-collection path refused.
- **Collection definitions and view renders** at a node.
- **Shared list views** at a node: the system collection `list-views` takes a new `treeScope`,
  `root-write`.
- **Exports**: none exists; the rule a later export follows.

All of it is kn-core. Black-box cases go in `acceptance/org-tree/tests/read-surfaces.spec.ts` and
`realtime.spec.ts`, every case `forSlice('p9/05')`. They move no gate list (Phase 9's gate is slice
14).

### What this slice assumes about the slices beside it

Slices 06 (async and module surfaces) and 07 (delegated node administration) are specified at the
same time; 03 is being built. This spec depends on these points only. If a slice decides
otherwise, the slice built second adapts.

- **A1 (03).** A non-root binding's read of a `root` collection is refused in the access stage
  (`admit_collection`, step 7, through `read_scope`), not only in the record route handler. Then
  every surface that asks `read_decision_in` sees the collection as unreadable (R2). If 03 refuses
  it elsewhere, this slice moves the refusal into the access stage.
- **A2 (03).** A record event's images (`RecordChanged.data`, `previousData`) carry the record's
  `orgNode` whenever they carry an image: 03 C8 makes it a field of every record, and the
  pipeline's image is the record's served columns. If 03 leaves it out, this slice adds it to the
  images (R19 needs it). It is never masked: it is a system field.
- **A3 (06).** Slice 06 adds `orgNodeId` to the event envelope and the outbox. Realtime decides
  from the images, not the envelope: a move has two nodes and the envelope one. The two never
  disagree on a create or a delete. Search's indexer, its retries, reindex jobs and coverage walks
  stay root-labelled (03 R38) after 06: they write documents and serve none (R7).
- **A4 (07).** Slice 07 may open system collections (`users`, `org-nodes`, `org-assignments`) to
  node admins. R16 keeps their history refused at a node until 07 routes system-collection history
  through the row scope; 07 says so in its spec if it opens one.
- **A0 (03's rule texts).** Several of 03's rule rows on `main` hold only their tests, not their
  text (reviewer bot S9; a follow-up restores them). This spec relies on these statements of 03,
  as its → The shape, its C table and its test names say:
  - 03 R1: every request's `TenantTx` is bound to the caller's binding `(node, assignment)`; no
    constructor exists without a node.
  - 03 R20: `read_scope` adds a `Condition::Reach` for a `node` collection at a non-root binding
    (a node-id array up to K, a closure subquery above), intersected with the owner scope; a root
    binding adds none, so its `ReadScope::is_all()` stays true and a non-root one's is never true.
  - 03 R26: a record moves by a `PATCH` of `orgNode`, allowed when both the old and the new node
    are in the caller's reach.
  - 03 R36: core refuses a non-root binding's read of a `root` collection (`403
    ORG_NODE_NOT_ENFORCED`).
  - 03 R39: every request handler binds the caller (`scan::request_handlers_bind_the_caller`).
- **A5 (04).** The tags are 04's vocabulary. This slice needs no new scope. It does need one new
  `treeScope` value, which is 03's vocabulary, not 04's (R25, C4).

## 2. Behavior

**Reference** names the spec rule each one keeps or extends, or "—".

### Every surface

| # | Rule | Reference |
|---|---|---|
| R1 | **Every surface reads as the caller, at the caller's node.** Each runs in a `TenantTx` bound to the caller's binding (03 R1, R39) and reads records only through a `ReadScope` from `read_scope`, which carries 03's reach condition (03 R20) for the collection's `treeScope` and `treeReads`. No surface keeps a result, a reach set or a decision across requests, transactions or bindings. Today none does (spec p2/03 C12, p8/09 R7, p2/29 C5); this rule keeps it so. | 03 R20, C19 |
| R2 | **A `root` collection is unreadable at a node on every surface** (A1): search loads only user collections (`definition::load_all`), so it never searches one; no metric names one (a metric's collection is a user collection, p8/09 R5); a subscribe to it gets realtime's refusal frame for an unreadable collection (p2/02); `_aggregate` and history answer `403 ORG_NODE_NOT_ENFORCED` (03 R36); collection definitions leave it out (R23). | 03 R13, R36 |
| R3 | **The aggregate, metric and search statements are sent unnamed** for every binding (sqlx `persistent(false)`): `Engine::aggregate`, `Engine::readable` (R12's check, R20's re-read), the hierarchy walk's statements (its `truncated` probe included), the search branch statements and the search and metric label re-reads. This extends 03 R22's list and statement; a cached generic plan would freeze one reach's estimate for every other (spike 00 C8). | 03 R22 |
| R4 | **The tags.** Every operation 04 tagged `until: p9/05` takes the tag in → The tags, and this slice's PR removes `p9/05` from `tree-state.json`'s `pendingSlices` (04 R5). No new scope and no new owner: every operation is `core`'s, already in `enforcingOwners`. | 04 R2, R5 |

### Search

| # | Rule | Reference |
|---|---|---|
| R5 | **A hit is a record the caller could list.** At a node, `GET /api/_search` returns a hit only for a record that `GET /api/<collection>` would return to the same caller: in its reach for a `down` collection, in its reach or at an ancestor for `down-and-up`, and at the root for `tenant`. Per collection, the branch statement's `record_id IN (filtered_by(source, scope.conditions()))` and the label re-read carry the reach condition (p2/32 C6, C5), and the live table's reach policy applies under the bound node (03 R7). A record outside reach adds no hit, no rank and no label: rank reads only admitted rows (p2/32 C11), so an outside record cannot push a readable one off the page either. | p2/32 R7, C6, C11 |
| R6 | **A non-root scope always renders the restriction.** `branch_statement` adds the `record_id IN (…)` clause when `!scope.is_all()`; a non-root binding's scope is never `is_all()` (03 R20), so the clause is always there at a node. A root binding renders none, as today. | 03 R20 |
| R7 | **`search_document` carries no node.** A hit's reach is decided against the live record at query time (R5), so a node move (01 R11: closure rows only) and a record move (03 R26) change what search returns in the next transaction, with no reindex, no purge and no window in which a moved record still matches at its old node. The indexer, retries, reindex jobs and coverage walks are unchanged and stay root-labelled (03 R38): they write documents and serve none. `search_document`, `search_reindex`, `search_retry` and `search_coverage` stay on 03 R12's exception list, with the reason "read only through R5's restriction on the live table". | design call 1 (moves rewrite closure rows, never records) |
| R8 | **Search's admin routes stay `root-only`** (`/api/admin/search-indexes`, `/api/admin/search-reindexes[/{id}]`): they name every collection's index state. | 04 → The tags |

### `_aggregate` and metrics

| # | Rule | Reference |
|---|---|---|
| R9 | **`_aggregate` counts only reach.** At a node, `total`, every group's `count` and every measure are over the rows `GET /api/<collection>` would list to the caller with the same filters (p2/03 C16): `sql::narrow` adds the scope's reach condition. A hierarchy walk (`descendantOf`, `ancestorsOf`) is bound to `scope.conditions()` at each step (p2/42), so it walks only rows in reach. A time-bucketed answer fills its empty buckets the same way at every node. A reference key is the bare id (p2/03): no other table is read, and no label. An ancestor's answer includes its descendants' rows (design call 12). | p2/03 C16, p2/42, p2/43 |
| R10 | **Metric results and drivers count only reach.** At a node, every `Engine::aggregate` of `results` and `drivers` (current and previous range, each group, each driver) runs under the caller's one read decision per collection (p8/09 R12), so its values are R9's. A dimension's reference label is read under the target collection's scope at the same binding (p8/09 R14); a target outside reach falls back to the id, as a hidden target does today. Until slice 07 opens `users` to a node, every reference label to `users` (an owner or `createdBy` dimension) is the bare id at a node: `users` is `root` (A4). | p8/09 R12, R14 |
| R11 | **Metric definitions at a node** list and answer the metrics whose collection and fields the caller reads, decided at that binding (p8/09 R7). Every metric names a user collection (p8/09 R5), which is `node` or `tenant` (03 R13), so a profile that reads it at the root reads it at a node too; only the results differ (R10). A definition carries no record data, and its base filter is withheld as today (p8/09 R7). | p8/09 R7, R8 |

### History

| # | Rule | Reference |
|---|---|---|
| R12 | **Per-record history follows the live record, when a record or a node moves** (§5 Q1, decided). At a node, `GET /api/{collection}/{id}/_history`, `…/_history/{version}` and `…/_diff` answer only when the record is readable at the binding: `history_record`'s `readable()` check runs the scope's conditions, reach included, against the live table (p2/30 C9). Otherwise they answer `404`, as for a record the caller cannot list: a sibling's record, an ancestor's record of a `down` collection, a record moved out of reach, a deleted record. A readable record shows every version, those written before it moved into reach included, with fields projected by the caller's scope as today. | p2/30 C9 |
| R13 | **Collection history stays `root-only`.** `GET /api/{collection}/_history` needs an all-row read of the collection (p2/30 C15); a non-root binding's scope is never all-row (03 R20). It is tagged `root-only` with no `until` and the detail "needs an all-row read (spec p2/30 C15)", so the gate refuses it before the handler (04 R14) with `403 ORG_NODE_NOT_ENFORCED`, not the handler's `403 FORBIDDEN`. | p2/30 C15 |
| R14 | **`_revert` stays `root-only`.** System collections need the system path R16 refuses. Spec p10/11 R32 adds reverts for user collections with defined values, also at the root. Other user collections still answer `404` (p2/30 §4). | p2/30 §4; p10/11 R32 |
| R15 | **A version is never served outside its record's reach**: R12's check runs before any version query, in the same transaction, and the version read names the record id the check admitted. So a move that commits between them cannot serve a version: the check and the read see one snapshot. | p2/30 C9 |
| R16 | **System-collection history is refused at a node.** The system path (`Scoped`) checks the scope's id exclusions only, never its row conditions (`core-metadata/src/history.rs:407-450`). So every history route of a collection that is not a user collection answers `403 ORG_NODE_NOT_ENFORCED` to a non-root binding, whatever the collection's `treeScope` (a `root-write` collection included, R25), before any version is read. Slice 07 lifts this only by routing system-collection history through the row scope (A4). | p2/30; 03 R36 |

### Realtime

| # | Rule | Reference |
|---|---|---|
| R17 | **A non-root binding opens a socket.** The handshake is tagged `reach`. The socket is bound to its access token's binding (02 R32). A subscribe is decided as a list read at that binding (p2/02 C5), so a `root` collection gets the refusal frame (R2). A view watch (`view.subscribe`, `hub.rs:556`) is admitted as R24's render is at that binding: a view a render would answer `404 VIEW_NOT_FOUND` gets the watch's not-found frame. | 02 R32; p2/02 C5 |
| R18 | **One decision per event and binding.** The hub groups an event's targets by `(user, assignment)`, not by user, for the image check, the probe (R19) and the re-read (R20). One user's two sockets bound at A1 and at B each get their own decision. The scope recompute already groups by token (02 R32). | p2/02 → The per-event check |
| R19 | **Reach is decided at delivery, from the closure, never from a held set.** <br>• **The subscription holds no reach.** A subscribe at a non-root binding stores its `ReadScope` with the `Condition::Reach` taken out (`ReadScope::without_reach`), and a flag that reach applies (the collection is `node`). The node-id array that `read_scope` computed for the subscribe is dropped, so no event is ever decided against it (03 C19). `read_scope` asserts that `Reach` is a top-level conjunct, never inside `Any` or `Not`, so taking it out leaves the other conditions' meaning unchanged. <br>• **The probe.** For an event of a `node` collection with non-root targets, the event's nodes are the `orgNode` of `data`, and for `UPDATED` also of `previousData` (A2). One read statement per event reads the closure rows between the event's nodes and the distinct nodes of its non-root targets: `SELECT ancestor_id, descendant_id FROM org_node_closure WHERE tenant_id = $t AND ((ancestor_id = ANY($targets) AND descendant_id = ANY($event)) OR (ancestor_id = ANY($event) AND descendant_id = ANY($targets)))` (primary-key probes, at most `2 × targets × 2` rows). A target bound at S has an image in reach when a row `(S, E)` exists, or, for `down-and-up`, a row `(E, S)`. <br>• **The decision per image.** `eval::matches` takes the probe's answer for the image's reach: an image is admitted when it is in reach **and** the scope's other conditions match it in memory. A reach with no answer (no `orgNode` on the image, a failed probe) is undecidable, never satisfied. An `UPDATED` is delivered when `(reach(previous) ∧ rest(previous)) ∨ (reach(data) ∧ rest(data))`: a record leaving or entering the view is heard (p2/02), and an image that is in reach but fails the owner scope admits nothing. <br>• **Other scopes.** Root targets, `tenant` collections and `root-write` collections need no probe: no reach applies to them, and `personalField` and `readThrough` conditions are checked in memory as today. <br>• **Cost and limits.** The probe runs in a read `TenantTx` bound `NodeBinding::root("realtime-reach")` (03 R38; the closure is the tree's, read for many bindings at once), under the hub's existing `reads` permit and the re-read's timeout (rule 8). A timed-out or failed probe delivers nothing below the root for the events it covers and counts `Filtered::Error` for each of their targets there. Delivery stays sequential per replica (`hub.rs` `run_events`), so the budget is throughput: a replica keeps up with 1,000 probed events a second on spike 00's shape (→ §6 Timing). <br>• **Batching.** Decided (Craig, 2026-12-13): batch the probe after the §6 timing miss (one statement per event: p99 4.4 ms, 61 s behind after 60 s). When a replica takes an event off its record consumer, the events the consumer already holds behind it join it in one delivery batch, up to `realtime.delivery.max-batch-events` (platform, integer 1–1000, default 100; `1` turns batching off). A batch never waits for more events: it forms only from a backlog, so it adds no latency while the replica keeps up, and an event waits at most for the batch ahead of it; its time bound is its probe's, the transaction's timeouts. For each tenant of the batch, one probe statement, the one above, reads the closure rows between the union of the batch's events' nodes and the union of the nodes of their reach-holding targets (at most `2 × targets × nodes` rows). The probes run before any event of the batch is decided; then each event is decided and queued in the consumer's order, its targets read again then (so a scope recompute during the batch is seen; a reach binding that subscribed since the batch's probe ran gets a probe of its own for that event, never a decision without an answer), with its own re-reads (R20) finished before the next event's start, so each socket's events stay in commit order. Batching keeps the probe's meaning: whether a row `(S, E)` exists does not depend on what else the statement reads, so each event is decided exactly as alone, from the closure as its batch's probe reads it, after every event of the batch arrived and before any is delivered: at its delivery, never from a held set; the next batch reads afresh. An event that committed before a node move and is delivered after it is decided on the moved closure, as an unbatched event delivered late is (R21 (d)). An `UPDATED` still adds both images' nodes and is decided per image. A failed or timed-out probe delivers nothing below the root for its tenant's events of that batch (`Filtered::Error`); root targets, events that need no probe, other tenants' probes and later batches are unaffected. Each probe's span (`realtime.reach.probe`) counts the events it answers (`kn.realtime.events`). | 03 C12, C19; p2/02 |
| R20 | **An undecidable event is re-read at the subscriber's node, with reach read afresh.** A slim event (`payloadOmitted`), an image without `orgNode`, or a probe that failed, is undecidable: the hub re-reads the record by id as the subscriber, in a read `TenantTx` bound to the subscriber's binding (03 R1), with a `read_scope` computed in that transaction (so its reach is the closure as it is then, not the subscribe's), through `Engine::readable`. An undecidable `DELETED` is not delivered (as today). A failed re-read delivers nothing and counts `Filtered::Error`. | p2/02; 03 C19 |
| R21 | **What a socket does when its binding or the tree changes.** <br>(a) **A switch** (02 R19) revokes the old access tokens; the socket bound to one closes `4001` within the revocation bound (the hub's revocation sweep, p2/02). <br>(b) **Its assignment suspended or deleted, its node or an ancestor suspended**: `4001` (02 R32, through `kn.inval.principal` and `kn.inval.org-node`). <br>(c) **Its assignment's profile changes**: the subscriptions are re-scoped, as for any principal change (p2/02). <br>(d) **A node moves** (its own node, an ancestor, or a node of its subtree): the socket stays open, and the next event is decided on the moved closure (R19), whether or not the `kn.inval.org-node` recompute (02 C7) has arrived: the subscription holds no reach to go stale. <br>(e) **A record moves** (03 R26): the `UPDATED` goes to targets with the old node or the new node in reach; later events go only to the new node's. <br>(f) **The collection's `treeScope` or `treeReads` changes** (03 R17): its `ConfigChanged` suspends the tenant's sockets and re-scopes them before any later event is delivered (p2/02 → Scope changes while subscribed). | 02 R19, R32, C7; p2/02 |
| R22 | **The payload stays ids only** (p2/02 C2): `record.changed` names the collection, the change, the record id and the time. It carries no node. | p2/02 C2 |

### Collection definitions and view renders

| # | Rule | Reference |
|---|---|---|
| R23 | **Collection definitions at a node** (`self`). Today `definitions_once` lists every active collection behind one Cedar read of `collections` (`core-authz/src/collections.rs:806-832`); p2/10 K5's narrowing to readable collections is not built, and this slice does not build it. At a non-root binding the route adds one filter: a collection whose `treeScope` is `root` is left out of the list, and `GET /api/collection-definitions/{name}` answers it `404 COLLECTION_NOT_FOUND`, as an unknown one. The route's Cedar read of `collections` stays its gate and is a deliberate exception to A1: it serves definitions, not `collections` rows, so A1's refusal of the `root` collection `collections` does not apply to it. The per-caller view of fields is unchanged (p2/24 D2). A definition holds no record data. *Amended by p9/13 R4:* a `root` collection whose `GET /api/<name>` the tree table tags `subtree-admin` (`org-nodes`, `org-node-types`, `users`) is served to a node admin holding its read permission, `users` with 07 R17's fields only. | p2/10 K5, p2/24 D2 |
| R24 | **A view render at a node** (`self`) answers the stored definition only (p2/29 C5). Its admission is today's, plus one condition: a view of area `setup` is not admitted at a non-root binding and answers the same `404 VIEW_NOT_FOUND`, since setup is the root's (04 tags `/api/ui/safe/*` and the setup routes `root-only`). `app` and `portal` views are admitted as at the root. The view's sources run as the caller through the record, `_aggregate` and metric routes, so each is scoped by R1–R11. *Amended by p9/13 R2:* a `setup` view that is the target or chrome of a setup route the caller's manifest lists (07 R35's `nodeAdmin` rows) is admitted at a non-root binding. | p2/29 C5 |

### Shared list views

| # | Rule | Reference |
|---|---|---|
| R25 | **The provider's shared list views are read at every node, read-only** (§5 Q2, decided). The system collection `list-views` takes `treeScope: root-write` (R26). At a node, `GET /api/list-views` and `/{id}` serve its shared rows (`ownerId` null) of the collections the caller reads at that binding (`readThrough`, p2/28). `readThrough`'s set comes from the Cedar bundle (`decided.readable_collections`, `core-authz/src/read_scope.rs:56-66, 160-163`), which knows nothing of `treeScope`; so at a non-root binding `read_scope` takes every collection whose `treeScope` is `root` out of that set. A shared view of `users`, `profiles` or `org-nodes` is then not listed, its `GET` answers `404`, and its realtime events are not delivered. A create, update or delete through `/api/list-views` at a node answers `403 ORG_NODE_READ_ONLY` (03 C16), before any other check of the write. A personal view stays the caller's own through `/api/me/list-views` (04 Q1, `self`), at every binding. Running a view is the record routes', so its rows are 03's reach. | p2/28; 04 Q1 |
| R26 | **`treeScope: root-write`** is a fourth value of 03's vocabulary, for a system collection only. Every binding reads it under the profile's grants. Through the record routes only a root binding writes it; when the collection has a `personalField`, its personal routes (`/api/me/list-views`, `pipeline.for_owner`, `personal.rs:101-102`) still write the caller's own rows at every binding, with the personal field set. <br>• **App check.** The access stage refuses a non-root `create`, `update` or `delete` of a `root-write` collection with `403 ORG_NODE_READ_ONLY`. The personal routes do not pass through that check, so it never catches them. <br>• **DB check** (design call 3, defence in depth). A `root-write` table carries no `org_node_id` and no reach policy, and instead the restrictive policies `org_root_write_insert`, `_update` and `_delete` `TO <app role>` (a root binding runs as `kn_org_root`, 03's R3, so they never bind the root): `WITH CHECK` / `USING (<personal column> IS NOT NULL)` when the collection has a `personalField`, `(false)` when not. Reads are not restricted. `check_catalog`'s convention 8 accepts a table as `root-write` only with those three policies. <br>• It is a `TreeScoped` exception of 03 R12 with the reason "configuration with no node; shared rows written only by a root binding (spec p9/05 R26)". A user collection never takes it (`400 enum`, as `root`, 03 R13). 03 R29's rule that a reference or master-detail pair has equal tree settings binds user collections only; `list-views`'s master-detail to `collections` is a system pair. In this slice only `list-views` takes it; every other packaged system collection stays `root`. *Extended by p9/13 R3:* `ui-hierarchies` is `root-write` too. | 03 R12, R13 |

### Exports

| # | Rule | Reference |
|---|---|---|
| R27 | **No record export exists** in kn-core at `ef353d625` (spec ops/ui-portability D9; `dataops.data-export` is `later`, p6/09), so this slice builds none. A record export built later reads through the record list path at the requester's binding (R1), and its output is readable only by its requester at that binding. The bulk job results and documents are slice 06's surfaces. | p6/09 |

### The root

| # | Rule | Reference |
|---|---|---|
| R28 | **A root binding is unchanged on every surface** (03 R37): search, realtime, `_aggregate`, metrics, history, definitions, renders and list views answer exactly as before this slice. | 03 R37 |

### The tags

The review surface for Craig, as in 04: the implementer applies it to `kn-protocol/openapi/core/`
and `asyncapi/realtime.v1.yaml`, and `generated/tree-operations.json` follows.

| Operation | Tag | Rules |
|---|---|---|
| `GET /api/_search` | `reach` | R5–R7 |
| `GET /api/{collection}/_aggregate` | `reach` | R9 |
| `GET /api/metric-definitions/{name}/results`, `…/drivers` | `reach` | R10 |
| `GET /api/metric-definitions`, `…/{name}` | `self` | R11 |
| `GET /api/{collection}/{id}/_history`, `…/_history/{version}`, `…/_diff` | `reach` | R12, R15, R16 |
| `GET /api/{collection}/_history` | `root-only`, no `until`, detail "needs an all-row read (spec p2/30 C15)" | R13 |
| `POST /api/{collection}/{id}/_revert` | `root-only`, no `until`, detail "reverts system collections and collections with defined values (spec p10/11 R32)" | R14 |
| the realtime channel's handshake | `reach` | R17–R22 |
| `GET /api/collection-definitions`, `…/{name}` | `self` | R23 |
| `GET /api/ui-views/{name}/render` | `self` | R24 |

`self` fits R11, R23 and R24 as 04 R2 defines it: the answer is what the caller's own profile and
binding give them, and it never reads a record. Shared list views need no tag change: they are the
generic record routes, already `reach`; their collection's `treeScope` decides (R25).

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **No `search_document.org_node_id`.** README row 05 and design call 11 said search documents inherit the record's node. Search's existing restriction through the live table (R5) already carries the reach, so no document stores a node. | no | Spike 00 measured both shapes (Q6, round 3, `results/round2-r3.md`): today's shape S1 and a node-carrying copy S2 both meet their targets, and S1 is the faster one where most non-root callers sit: T-bal leaf p50 2.0 ms against 151 ms, T-skew mid-light 38 ms against 199 ms, T-bal mid 542 ms against 429 ms, T-skew mid-heavy 3,340 ms against 1,716 ms (both within the 3,446 ms bound; S1's mid-heavy p99 is 3,421 ms, under 1% headroom, `results/round2-r3.md:123`, so a regression there is a finding for Craig). S1 also has no copy to keep: a node move and a record move need no reindex and leave no window of stale reach (R7). |
| C2 | **Realtime decides reach from the closure at delivery** (R19), one statement per event (per batch of queued events since the §6 timing miss, R19 → Batching), not from the record (a re-read per subscriber) and not from a reach set held by the hub. 03 C12 left realtime refused until it had "its own check"; this is the check. | no | A re-read per binding costs one statement per subscribed customer on every event. A held reach set needs invalidating on every move (rule 3) and leaves a window after a move. The probe costs one statement per event, bounded by the targets, and reads the closure as it is (03 C19). |
| C3 | **Realtime groups by binding, not user** (R18). | no | One person holding assignments at two customers would otherwise get the first socket's verdict on both. |
| C4 | **`treeScope: root-write`** (R26), a value 03's vocabulary did not have, and `list-views` takes it (R25, §5 Q2, decided). | yes: `list-views` reads at a node | `tenant` cannot serve shared views: its table carries nodes and its policies refuse every non-root write, and `list_view` also holds personal rows written at every binding. `root` hides the provider's views from every node. A list view is configuration (a config type, in config trees and plans), which has no node (01 C4). |
| C5 | **Collection history and `_revert` stay `root-only` with no `until`** (R13, R14), not opened as 04's table expected. | no | Neither can answer a non-root binding anything today: one needs an all-row read, the other works only on system collections. Opening them as `reach` would only move the `403` into the handler. §5 Q1's other answer, not taken, would have opened collection history. |
| C6 | **03 R36's unit test list** loses "exports, list-view queries": neither is a route (§0). The implementation PR edits 03's spec line and the test. | no | The test cannot name routes that do not exist. |
| C7 | **The 03 cases "_aggregate is refused off the root"** and **"root collections are refused off the root"** (its `collection-definitions/{name}` line, now R23's `200`) expect `403` only while p9/05 is not built, and the 04 case "the open operations are exactly the expected set" adds this slice's operations once `pendingSlices` no longer lists `p9/05`. Both changed in this spec's PR. | no | The cases of the earlier slices must stay true when this one is built. |

## 4. Not in this slice

| Item | Where |
|---|---|
| A record export | `dataops.data-export`, `later` (R27) |
| Bulk job results, documents, flow runs, approvals, kn-files, kn-mcp, the audit log at a node | slice 06 |
| Shared list views authored at a node, for its subtree | not planned. It needs per-node configuration rows, which config trees, plans and sandboxes do not carry (01 C4); a node user keeps personal views (R25) |
| History of deleted records, and collection history, at a node | not planned: §5 Q1 decided that history follows the record (R13) |
| History of a system collection at a node | slice 07 if it opens one (A4, R16) |
| A node on `search_document` | not planned (C1) |
| A `filter[orgNode][under]` on search or `_aggregate` | not planned, as for lists (03 §4): a root caller switches to the node (design call 12) |
| Search relevance per node (a node's own documents ranked first) | not planned: rank is the text's |
| `GET /api/me/permissions` reflecting `treeScope` | 04 §4, unchanged |

## 5. Questions for Craig

Product calls only, each with a recommendation. Design calls are made above. **Both decided by
Craig on 2026-12-13, as recommended** ("Accept all eight", with p9/07 Q1–Q6).

1. **Q1 — When a record or a node moves, does the history move with it?** Two moves hand a
   record's past to new readers. A root or reseller caller moves a record from A1 to A2 (03 R26):
   with R12, A2's people then read every version of it, those written at A1 included (the values
   A1's people set, and who set them), and A1's people read none. A root caller moves node A2 from
   reseller A to reseller B (01 R11): B's people then read every version of A2's records, those A's
   staff wrote included. The other answer stamps each version with the node the record sat at when
   it was written and shows a version only where that node is in reach. That covers the record
   move (A2 sees the versions from the move on, A1 keeps its own) and opens collection history
   (deleted records) at a node, but not the node move: the versions are stamped A2, and A2 now sits
   under B. Covering the node move too would stamp the reseller as well, or freeze each version's
   ancestors. It needs a node column on `data_record_version`, its backfill, a reach policy and a
   rule per `treeReads`. **Recommendation: yes, history follows the record.** **Decided (Craig,
   2026-12-13): as recommended; history follows the record when a record or a node moves (R12).** Either move is a
   deliberate act by someone who reaches both sides, the record's current values move with it
   anyway, and it is how a record handed over keeps its trail. It is also the simpler build.
2. **Q2 — Do the provider's shared list views show at every node?** Shared list views ("Open
   tickets", "My team's deals") are configuration the provider authors at the root. With R25 every
   node reads them, read-only, for the collections it can read; their filters' constants are
   visible to every reader of the collection, as p2/28 already says for any reader. The other
   answer keeps them root-only, and a customer's people use personal views only. **Recommendation:
   yes, read-only at every node.** The views are the product's, a filter value that names one
   customer is the provider's to avoid (`docs/config-types.md` says so, §8), and running a view
   returns only reach. **Decided (Craig, 2026-12-13): as recommended; the provider's shared list
   views show read-only at every node (R25, R26).**

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/read-surfaces.spec.ts` and `realtime.spec.ts`,
tagged `forSlice('p9/05')`, on 03's fixture (`support/reach.ts`: one person holding System
Administrator at A and at A1) plus this slice's three collections with a searchable `name` and
history on (`support/surfaces.ts`). DB tests are `#[sqlx::test]` in the crate that owns the code.

| Rule | Test | Where |
|---|---|---|
| R1 | kn-core 03 R39's `scan::request_handlers_bind_the_caller`, extended to every handler of → The tags; DB `records_it::reach::surfaces_isolate_under_predicate_only` (search, `_aggregate`, metric results, per-record history under `predicate_only_tx` at A1: no row of A2, B or A) | kn-core unit; DB |
| R2 | case "root collections stay unreadable on every surface" (`_aggregate`, history, definitions); case `realtime.spec.ts` "a root collection is refused at subscribe" | black-box |
| R3 | kn-core DB `records_it::reach::surface_statements_are_unnamed` (no `pg_prepared_statements` row after a search, an aggregate, a metric result, a history check and a hierarchy walk at a node) | DB |
| R4 | kn-protocol `jsonapi-lint › tree › removing a pending slice fails its until` (04's, with the real `tree-state.json`); case `tagging.spec.ts` "the open operations are exactly the expected set" (C7) | kn-protocol test; black-box |
| R5 | cases "search finds only records in reach" (A: A, A1, A2; A1: A1 only; neither sees B or the root's), "search follows down-and-up and tenant collections" (A1 finds A's and the root's `up` records, not A2's; every node finds the `shared` record); kn-core DB `records_it::search::reach_is_inside_the_statement`, `out_of_reach_rows_do_not_crowd_out` | black-box; DB |
| R6 | kn-core `core_search::backend::tests::non_root_scope_renders_the_restriction` | kn-core unit |
| R7 | cases "a moved record leaves search at once" (no wait for the indexer), "a node move changes every surface's reach at once" (A2 moved under B: A loses A2's hits, counts and history in the next request, and has them again once A2 is back); kn-core DB `records_it::search::a_move_needs_no_reindex` (no `search_document` row changes on a node or record move) | black-box; DB |
| R8 | case `tagging.spec.ts` "every root-only operation is refused off the root" (04's sweep, from the table) | black-box |
| R9 | cases "_aggregate counts only reach" (A: 3, A1: 1, root: 5; `down-and-up` at A1: A1 + A + root), "an ancestor's aggregate rolls up its subtree"; kn-core DB `records_it::aggregate::hierarchy_walk_stays_in_reach`, `time_buckets_count_only_reach` | black-box; DB |
| R10 | case "metric results count only reach" (A1's total is its own, A's its subtree's; A1's drivers name only A1's rows); kn-core DB `records_it::metrics::drivers_count_only_reach`, `out_of_reach_label_is_the_id` | black-box; DB |
| R11 | case "metric definitions at a node answer as at the root" (a metric with a base filter: the filter is not served); kn-core DB `records_it::metrics::definitions_decided_at_the_binding` | black-box; DB |
| R12 | cases "record history at a node: in reach readable, sibling and ancestor 404", "history follows a moved record" (§5 Q1, decided) | black-box |
| R13 | case "collection history and revert are root-only" (`403 ORG_NODE_NOT_ENFORCED` at A; the root unchanged) | black-box |
| R14 | as R13 | black-box |
| R15 | kn-core DB `records_it::history_it::versions_read_in_the_checks_transaction` (the version query runs in the check's transaction, after it, naming the admitted id; a move committed between the check and the read is not seen) | DB |
| R16 | case "system history is refused at a node" (`/api/list-views/{id}/_history` at A); kn-core `core_api::records::tests::system_history_refused_off_root` | black-box; kn-core unit |
| R17 | case `realtime.spec.ts` "a socket at a node opens and subscribes"; kn-core DB `realtime::it::view_watch_follows_render_admission` (a setup view's watch at a node gets the not-found frame; the same user's root socket watches it) | black-box; DB |
| R18 | kn-core DB `realtime::it::one_user_two_bindings_decided_apart` | DB |
| R19 | cases `realtime.spec.ts` "a socket at A1 hears A1, not A2, B or A", "a socket at A hears its subtree", "down-and-up hears the ancestor", "a tenant collection is heard everywhere"; cases "out-of-reach updates and deletes are not heard", "a record moved in from B is heard"; kn-core `core_realtime::check::tests::reach_from_the_probe`, `update_admits_per_image` (reach in one image, owner scope in the other: nothing), `core_query::eval::tests::reach_without_an_answer_is_undecidable`, `core_authz::read_scope::tests::reach_is_a_top_level_conjunct`, `subscription_scope_holds_no_reach`; DB `realtime::it::probe_is_one_statement_per_event`, `no_probe_for_root_tenant_or_root_write`, `node_move_before_the_recompute_is_not_delivered` (A2 moved under B, the `kn.inval.org-node` recompute held back: an A2 event is not delivered to A); Batching: DB `realtime::it::a_node_move_partway_through_a_batch` (one batch's events on both sides of a move are decided on the closure its probe reads: neither is delivered at A), `a_mixed_batch_probes_only_its_probed_events` (one probe answers the batch's probed events; a `tenant` collection's event and the root socket's in the same batch are delivered without it), `a_failed_probe_fails_only_its_batch` (a batch of two whose probe times out delivers neither below the root, the root socket hears both, the next batch is delivered), `a_batch_keeps_each_sockets_order` (a record moved in and out within one batch: each socket hears its changes in commit order, the `UPDATED`s by previous ∨ data), kn-nats `next_held_takes_only_what_is_here` | black-box; kn-core unit; DB |
| R20 | kn-core DB `realtime::it::slim_event_rereads_at_the_subscribers_node`, `reread_reads_reach_afresh` (a node move between the subscribe and the re-read decides on the moved closure), `probe_failure_delivers_nothing`, `probe_timeout_delivers_nothing` | DB |
| R21 | (a) case `realtime.spec.ts` "a switch closes the old binding's socket" (needs `OIDC_SWITCH_*`); (b) case "a suspended assignment closes the socket"; (c) DB `realtime::it::profile_change_rescopes_a_node_socket`; (d) case "a node move changes what a socket hears, without closing it"; (e) case "a moved record is heard at both nodes, then only the new"; (f) DB `realtime::it::tree_settings_change_suspends_then_rescopes` | black-box; DB |
| R22 | kn-core `core_realtime::protocol::tests::record_changed_carries_no_node` | kn-core unit |
| R23 | case "collection definitions at a node leave root collections out"; kn-core `core_authz::collections::tests::definitions_drop_root_collections_off_root` | black-box; kn-core unit |
| R24 | case "a view render at a node answers the definition" (an `app` view renders at A; a `setup` view and an unknown one are `404 VIEW_NOT_FOUND`, not `403`) | black-box |
| R25 | cases "shared list views are read at a node, read-only" (§5 Q2, decided), "a shared view of a root collection is not served at a node" (no such view can be made through the API, since list views take user collections only, p2/28, and a user collection is never `root`: the case asserts that refusal, and the unit test covers the `readThrough` drop), "a personal list view at a node stays the caller's"; kn-core `core_authz::read_scope::tests::read_through_drops_root_collections_off_root` | black-box; kn-core unit |
| R26 | kn-core `core_metadata::tree_scope::tests::root_write_is_system_only`; `schema::tests::catalog` (`list_view` excepted with R26's reason); DB `records_it::reach::root_write_refuses_a_node_write` (a non-root shared-row insert, update and delete fail on the policies with the app check bypassed), `root_write_admits_personal_rows` (the personal routes write at a node); kn-db `testing::tests::check_catalog_names_every_violation` (a `root-write` table without its three policies) | kn-core unit; DB; kn-db |
| R27 | review: §0's table (no export route in `route_table`'s snapshot) | — |
| R28 | case "the root binding is unchanged on every surface"; kn-core's existing suites | black-box |
| C1 | as R5–R7 | — |
| C2 | as R19, R20 | — |
| C3 | as R18 | — |
| C4 | as R25, R26 | — |
| C5 | as R13, R14 | — |
| C6 | the implementation PR's diff (03's line and `non_root_refused_on_subresources`) | — |
| C7 | the three cases, in this spec's PR | black-box |

Timing: the realtime probe (R19) is timed against spike 00's data shape, 1,000 targets on 100
nodes, events offered at 1,000 a second for 60 s (`#[ignore]`d `realtime::it::probe_timing`, in the
nightly job), each an update whose two images name two nodes. The first version timed one probe
per event and failed: p99 4.4 ms and 61 s behind at the end (10.1 ms and 75 s on a loaded
laptop), since a probe in its own transaction costs about 2 ms at the median and the budget at
1,000 events a second is 1 ms. Decided (Craig, 2026-12-13): batch the probe after the §6 timing
miss (R19 → Batching). The test now probes as a replica's delivery does: the events offered while
a probe ran join the next one's batch, up to `realtime.delivery.max-batch-events`' default, one
statement per batch in its own root-bound read transaction. It reports the statement's p99, the
cost per event (a batch's time over its events), the batches' sizes, the wait from an event's
offer to its probe's answer, and the lag at the end. It fails on a wait p99 above 50 ms or a lag
of a second or more: a finding for Craig, not a silent pass. The 2 ms per-event probe p99 is no
longer the gate: with batching, a slower statement only makes the next batch larger, so the
budget is the throughput and the wait, as S5 states it. Measured after batching (laptop,
2026-12-13): 47,759 probes for 60,000 events (batch median 1, p99 3, max 21), statement p99
2.6 ms, cost per event p99 2.1 ms (median 0.87 ms), wait p99 5.5 ms (median 1.6 ms), 1.5 ms
behind at the end. The new label `realtime-reach` joins `scan::root_bindings`' list (03
R38) with R19's reason.

## 7. Contracts touched

- `kn-protocol/openapi/core/search.yaml`, `records.yaml`, `metrics.yaml`, `collections.yaml`,
  `views.yaml`, `asyncapi/realtime.v1.yaml`: the `x-kn-tree` values of → The tags, and each
  description gains its node sentence (R5, R9–R13, R17, R23, R24).
- `kn-protocol/schemas/tree/tree-state.json`: `pendingSlices` without `p9/05`.
- `kn-protocol/generated/tree-operations.json` and `reports/tree-parity.md`: regenerated.
- `kn-protocol/schemas/metadata/package.v1.schema.json` and `collection-definition.v1.schema.json`:
  `treeScope` gains `root-write` (system collections only, R26): the request enum for user
  collections excludes it, the response enum includes it (`list-views` is served at a node); `kn-core/metadata/system/collections/list-views.json`
  takes it; `generated/system-collection-trees.json` follows (04 R8).
- `kn-protocol/errors.yaml`: `ORG_NODE_READ_ONLY`'s description adds "a non-root write to a
  `root-write` collection" (R25); `ORG_NODE_NOT_ENFORCED`'s adds system-collection history (R16).
- `kn-protocol/asyncapi/realtime.v1.yaml`: the channel's description, the per-binding decision
  (R18); the message schemas are unchanged (R22).
- If A2 does not hold: `schemas/events/record-changed` images carry `orgNode`.

## 8. Docs to update

- `kn-core/CLAUDE.md`: core-search's and core-realtime's rows (the restriction at a node, the
  probe, the grouping), the metrics row, history's system path refused at a node.
- `kn-core/.claude/docs/realtime.md`: the per-binding decision, the probe, R21's table.
- `kn-core/docs/query.md` → Search, Aggregate, Metrics, History: one paragraph each on a node.
- `kn-core/docs/config-types.md` → List views: `root-write`, and that a shared view's filter
  constants are read at every node (§5 Q2, decided).
- `kn-core/docs/schema.md`: `list_view`'s exception; the search tables' reason (R7).
- `specs/p9/README.md`: row 05; design call 11's "search documents … inherit the record's node"
  replaced by C1; design call 5 gains `root-write` (R26).
- `specs/p9/03-data-plane-enforcement.md`: R13's vocabulary gains `root-write` (R26); R36's test
  list (C6); C12's "until slice 05" points here.
- `inventory/features.yaml` `core.authz.org-reach`: "p9/05 built: read surfaces" and this suite's
  two files (stays `planned` until slice 06).
- `acceptance/org-tree/README.md`: the new files and their environment.
- This status line.

**Security paths** (`.github/security-paths.yaml`, each with this spec):

- `/kn-core/crates/core-search/src/api.rs` and `backend.rs`: the restriction that keeps search in
  reach (R5, R6);
- `/kn-core/crates/kn-core/src/metric_definitions.rs` and `/kn-core/crates/core-query/src/metrics.rs`:
  the metric decision and labels (R10, R11);
- `/kn-core/crates/core-query/src/aggregate.rs` and `hierarchy.rs`: the aggregate statement and the
  walk bound to the scope (R9);
- `/kn-core/crates/core-metadata/src/history.rs` and `history/`: the system path R16 refuses and
  the version reads (R15);
- `/kn-core/metadata/system/collections/list-views.json`: its `treeScope` decides who reads shared
  views (R25);
- `core-realtime`, `core-authz` and `core-api/src/records.rs` are listed already;
  `tree-operations.json` is listed by 04's implementation PR;
- `/kn-core/crates/core-authz/src/collections.rs` is under `core-authz` already (R23's filter).

## 9. Reviewer bot

Security slice: the reviewer bot reviewed this spec and its cases on the spec's PR (#1041, at
`763aa3e49`): 2 blocking, 9 should-fix, 11 nits. Every finding was checked against the code; 21
are accepted (S9 in part), 1 is declined with its reason.

| # | Finding | Disposition |
|---|---|---|
| B1 | The hub stores the subscribe's `ReadScope` (`hub.rs:660`, `753`, `820-835`), whose `Reach::Nodes` array is a held reach set (03 C19); R19 never said what `eval` answers for `Reach` on an image, so delivery could fail open | **Accepted.** R19 rewritten: the subscription stores its scope without `Reach`; `eval` takes the probe's answer per image, a reach with no answer is undecidable; an `UPDATED` is admitted per image; `read_scope` asserts `Reach` is a top-level conjunct. R20's re-read computes `read_scope` afresh in its own transaction. R21(d) no longer depends on the recompute. Tests added (`reach_without_an_answer_is_undecidable`, `update_admits_per_image`, `subscription_scope_holds_no_reach`, `node_move_before_the_recompute_is_not_delivered`, `reread_reads_reach_afresh`). |
| B2 | `readThrough`'s set comes from Cedar (`read_scope.rs:56-66`, `160-163`; `runtime.rs:1150-1157`), which knows nothing of `treeScope`, so shared views of `root` collections are served at a node | **Accepted.** R25: at a non-root binding `read_scope` takes every `root` collection out of the `readThrough` set. Unit test `read_through_drops_root_collections_off_root`; case "a shared view of a root collection is not served at a node". |
| S1 | R23 misstated today's definitions list (every active collection, one Cedar gate, `collections.rs:806-832`) and A1 would refuse the route | **Accepted.** R23 states today's behavior, adds the non-root filter and `404` for a `root` collection, and names the route's gate a deliberate exception to A1. Unit test added. |
| S2 | C7 missed `surface.spec.ts`'s `collection-definitions/{name}` line | **Accepted.** Gated on `sliceBuilt('p9/05')` in this PR; C7 lists it. |
| S3 | R26 said only a root binding writes `list_view`, but the personal routes write it at every binding; no DB backstop | **Accepted.** R26 reworded (shared rows root-only, personal rows at every binding), the app check placed in the access stage (the personal pipeline does not pass it), and three restrictive write policies `org_root_write_*` `TO <app role>` added, with `check_catalog`'s convention 8 requiring them. Tests added. |
| S4 | Setup views render at a node while setup is `root-only`; `view.subscribe` opens with the handshake | **Accepted.** R24: a `setup` view answers `404 VIEW_NOT_FOUND` at a non-root binding. R17: a view watch is admitted as the render is. The case now renders an `app` view at A and checks a `setup` view's `404`; unit test for the watch. |
| S5 | Sequential delivery cannot hold a 2 ms-per-event p99 at 1,000 events/s; no timeout, permit or root-binding listing | **Accepted.** R19 names the `reads` permit, the re-read's timeout, `Filtered::Error` on a timeout, and states the budget as throughput. §6 Timing measures whether one replica keeps up; a miss leads to batching the probe. `realtime-reach` joins `scan::root_bindings`. The timing missed (p99 4.4 ms, 61 s behind); decided (Craig, 2026-12-13): batch the probe (R19 → Batching). |
| S6 | Q1 covered record moves only; the stated alternative does not cover a node move | **Accepted.** Q1 now covers node moves, and says the per-version stamp does not cover them. The recommendation is unchanged. |
| S7 | The drivers check was vacuous (no `timeField` is always `400`); the definitions metric had no filter; R24's case checked only a missing view | **Accepted.** The fixture collections gain `happenedAt` DATETIME, the metrics have a time field and an explicit range, drivers at A1 must answer `200` with only A1's value, the definitions metric has a base filter whose constant must not be served, and R24's case renders. |
| S8 | Realtime negatives covered only `CREATED` | **Accepted.** Cases "out-of-reach updates and deletes are not heard" and "a record moved in from B is heard"; unit test `update_admits_per_image`. |
| S9 | 03's rule rows on `main` hold their tests, not their text, for many rules this spec cites | **Accepted in part.** A0 quotes the five 03 statements this spec relies on. Restoring 03's texts is outside row 05; it is reported as a follow-up for Craig. |
| N1 | R3 left out `Engine::readable` and the hierarchy's statements | **Accepted.** R3 lists them; the R3 test covers a history check and a hierarchy walk. |
| N2 | R15's test retested R12 | **Accepted.** R15 states the one-snapshot order; the test is `versions_read_in_the_checks_transaction`. |
| N3 | R2's search clause is vacuous; the case had no search assertion | **Accepted.** R2 says search loads only user collections; the test map no longer claims search. |
| N4 | `tree-operations.json` is not yet a security path | **Accepted.** §8 says 04's implementation PR lists it. |
| N5 | `tagging.spec.ts` switches on `pendingSlices`, `surface.spec.ts` on `sliceBuilt` | **Declined.** They test different things. The sweep compares the contract table in the checkout, so it follows that table's `pendingSlices`. The surface case calls the stack, so it follows what the stack has built (`KN_SLICES`). One switch would make one of them wrong whenever the checkout and the stack differ. |
| N6 | Reference labels to `users` are bare ids at a node until 07 | **Accepted.** Stated in R10. |
| N7 | R19 defined only `node` collections | **Accepted.** R19 → Other scopes covers `tenant` and `root-write`. |
| N8 | §7 named "the collection schema" vaguely; the request and response enums differ | **Accepted.** §7 names `collection-definition.v1.schema.json` and both enums. |
| N9 | C1 should give S1's mid-heavy margin | **Accepted.** C1 gives the 3,421 ms p99 against the 3,446 ms bound. |
| N10 | R1's new scan duplicated 03 R39's | **Accepted.** R1 extends `scan::request_handlers_bind_the_caller`. |
| N11 | `list-views`' master-detail to the `root` collection `collections` would fail 03 R29 | **Accepted.** R26 says 03 R29 binds user collections only. |
