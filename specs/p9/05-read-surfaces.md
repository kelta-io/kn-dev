# P9.05 — Read surfaces

> **Status:** ⚪ Draft. §5 Q1–Q2 are open for Craig. No code, no contract and no passing test
> exists.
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
- **A5 (04).** The tags are 04's vocabulary. This slice needs no new scope. It does need one new
  `treeScope` value, which is 03's vocabulary, not 04's (R25, C4).

## 2. Behavior

**Reference** names the spec rule each one keeps or extends, or "—".

### Every surface

| # | Rule | Reference |
|---|---|---|
| R1 | **Every surface reads as the caller, at the caller's node.** Each runs in a `TenantTx` bound to the caller's binding (03 R1, R39) and reads records only through a `ReadScope` from `read_scope`, which carries 03's reach condition (03 R20) for the collection's `treeScope` and `treeReads`. No surface keeps a result, a reach set or a decision across requests, transactions or bindings. Today none does (spec p2/03 C12, p8/09 R7, p2/29 C5); this rule keeps it so. | 03 R20, C19 |
| R2 | **A `root` collection is unreadable at a node on every surface** (A1): search leaves it out of the collections it searches; no metric names one (a metric's collection is a user collection, p8/09 R5); a subscribe to it gets realtime's refusal frame for an unreadable collection (p2/02); `_aggregate` and history answer `403 ORG_NODE_NOT_ENFORCED` (03 R36); collection definitions leave it out (R23). | 03 R13, R36 |
| R3 | **The aggregate, metric and search statements are sent unnamed** for every binding (sqlx `persistent(false)`): `Engine::aggregate`, the search branch statements and the search and metric label re-reads. This extends 03 R22's list and statement; a cached generic plan would freeze one reach's estimate for every other (spike 00 C8). | 03 R22 |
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
| R10 | **Metric results and drivers count only reach.** At a node, every `Engine::aggregate` of `results` and `drivers` (current and previous range, each group, each driver) runs under the caller's one read decision per collection (p8/09 R12), so its values are R9's. A dimension's reference label is read under the target collection's scope at the same binding (p8/09 R14); a target outside reach falls back to the id, as a hidden target does today. | p8/09 R12, R14 |
| R11 | **Metric definitions at a node** list and answer the metrics whose collection and fields the caller reads, decided at that binding (p8/09 R7). Every metric names a user collection (p8/09 R5), which is `node` or `tenant` (03 R13), so a profile that reads it at the root reads it at a node too; only the results differ (R10). A definition carries no record data, and its base filter is withheld as today (p8/09 R7). | p8/09 R7, R8 |

### History

| # | Rule | Reference |
|---|---|---|
| R12 | **Per-record history follows the live record** (§5 Q1). At a node, `GET /api/{collection}/{id}/_history`, `…/_history/{version}` and `…/_diff` answer only when the record is readable at the binding: `history_record`'s `readable()` check runs the scope's conditions, reach included, against the live table (p2/30 C9). Otherwise they answer `404`, as for a record the caller cannot list: a sibling's record, an ancestor's record of a `down` collection, a record moved out of reach, a deleted record. A readable record shows every version, those written before it moved into reach included, with fields projected by the caller's scope as today. | p2/30 C9 |
| R13 | **Collection history stays `root-only`.** `GET /api/{collection}/_history` needs an all-row read of the collection (p2/30 C15); a non-root binding's scope is never all-row (03 R20). It is tagged `root-only` with no `until` and the detail "needs an all-row read (spec p2/30 C15)", so the gate refuses it before the handler (04 R14) with `403 ORG_NODE_NOT_ENFORCED`, not the handler's `403 FORBIDDEN`. | p2/30 C15 |
| R14 | **`_revert` stays `root-only`.** A user collection's revert answers `404` (p2/30 §4); a system collection's needs the system path R16 refuses. Tagged `root-only`, no `until`, detail "reverts system collections only (spec p2/30 §4)". | p2/30 §4 |
| R15 | **A version is never served outside its record's reach**: R12's check runs before any version query, in the same transaction, and the version read names the record id the check admitted. | p2/30 C9 |
| R16 | **System-collection history is refused at a node.** The system path (`Scoped`) checks the scope's id exclusions only, never its row conditions (`core-metadata/src/history.rs:407-450`). So every history route of a collection that is not a user collection answers `403 ORG_NODE_NOT_ENFORCED` to a non-root binding, whatever the collection's `treeScope` (a `root-write` collection included, R25), before any version is read. Slice 07 lifts this only by routing system-collection history through the row scope (A4). | p2/30; 03 R36 |

### Realtime

| # | Rule | Reference |
|---|---|---|
| R17 | **A non-root binding opens a socket.** The handshake is tagged `reach`. The socket is bound to its access token's binding (02 R32). A subscribe is decided as a list read at that binding (p2/02 C5), so a `root` collection gets the refusal frame (R2). | 02 R32; p2/02 C5 |
| R18 | **One decision per event and binding.** The hub groups an event's targets by `(user, assignment)`, not by user, for the image check, the probe (R19) and the re-read (R20). One user's two sockets bound at A1 and at B each get their own decision. The scope recompute already groups by token (02 R32). | p2/02 → The per-event check |
| R19 | **Reach is decided at delivery, from the closure.** For an event of a `node` collection with images: the event's nodes are the `orgNode` of `data`, and for `UPDATED` also of `previousData` (A2). One read statement per event, in a read `TenantTx` labelled `NodeBinding::root("realtime-reach")` (03 R38), reads the closure rows between the event's nodes and the distinct nodes of the event's non-root targets: `SELECT ancestor_id, descendant_id FROM org_node_closure WHERE tenant_id = $t AND ((ancestor_id = ANY($targets) AND descendant_id = ANY($event)) OR (ancestor_id = ANY($event) AND descendant_id = ANY($targets)))` (primary-key probes, at most `2 × targets × 2` rows). A target bound at S has an image in reach when a row `(S, E)` exists, or, for `down-and-up`, a row `(E, S)`. That is the value of 03's `Reach` condition for that image; the scope's other conditions are evaluated in memory as today, and an `UPDATED` is delivered when the old or the new image is admitted (a record leaving or entering the view, p2/02). Root targets and `tenant` collections need no probe. The hub never keeps a reach set: each event reads the closure as it is then. | 03 C12; p2/02 |
| R20 | **An event without images is re-read at the subscriber's node.** A slim event (`payloadOmitted`), or one whose image lacks `orgNode`, is undecidable: the hub re-reads the record by id as the subscriber, in a read `TenantTx` bound to the subscriber's binding (03 R1), with the subscription's scope (`Engine::readable`), as it does today for other undecidable events. An undecidable `DELETED` is not delivered (as today). A failed probe or re-read delivers nothing and counts as an error (`Filtered::Error`). | p2/02 |
| R21 | **What a socket does when its binding or the tree changes.** <br>(a) **A switch** (02 R19) revokes the old access tokens; the socket bound to one closes `4001` within the revocation bound (the hub's revocation sweep, p2/02). <br>(b) **Its assignment suspended or deleted, its node or an ancestor suspended**: `4001` (02 R32, through `kn.inval.principal` and `kn.inval.org-node`). <br>(c) **Its assignment's profile changes**: the subscriptions are re-scoped, as for any principal change (p2/02). <br>(d) **A node moves** (its own node, an ancestor, or a node of its subtree): the socket stays open, and the next event is decided on the moved closure (R19). The `kn.inval.org-node` recompute (02 C7) still runs; it changes nothing a probe decides. <br>(e) **A record moves** (03 R26): the `UPDATED` goes to targets with the old node or the new node in reach; later events go only to the new node's. <br>(f) **The collection's `treeScope` or `treeReads` changes** (03 R17): its `ConfigChanged` suspends the tenant's sockets and re-scopes them before any later event is delivered (p2/02 → Scope changes while subscribed). | 02 R19, R32, C7; p2/02 |
| R22 | **The payload stays ids only** (p2/02 C2): `record.changed` names the collection, the change, the record id and the time. It carries no node. | p2/02 C2 |

### Collection definitions and view renders

| # | Rule | Reference |
|---|---|---|
| R23 | **Collection definitions at a node** (`self`). `GET /api/collection-definitions` lists the collections the caller may see at its binding (the set its list serves today, p2/10 K5), so `root` collections are left out; `GET /api/collection-definitions/{name}` answers a `root` collection with `404 COLLECTION_NOT_FOUND`, as an unknown one. The per-caller view of fields is unchanged (p2/24 D2). A definition holds no record data. | p2/10 K5, p2/24 D2 |
| R24 | **A view render at a node** (`self`) answers the stored definition only (p2/29 C5): its admission and its `404 VIEW_NOT_FOUND` are unchanged. The view's sources run as the caller through the record, `_aggregate` and metric routes, so each is scoped by R1–R11. | p2/29 C5 |

### Shared list views

| # | Rule | Reference |
|---|---|---|
| R25 | **The provider's shared list views are read at every node, read-only** (§5 Q2). The system collection `list-views` takes `treeScope: root-write` (R26). At a node, `GET /api/list-views` and `/{id}` serve its shared rows (`ownerId` null) of the collections the caller reads at that binding (`readThrough`, p2/28), as at the root. A create, update or delete through `/api/list-views` at a node answers `403 ORG_NODE_READ_ONLY` (03 C16), before any other check of the write. A personal view stays the caller's own through `/api/me/list-views` (04 Q1, `self`), at every binding. Running a view is the record routes', so its rows are 03's reach. | p2/28; 04 Q1 |
| R26 | **`treeScope: root-write`** is a fourth value of 03's vocabulary, for a system collection only. Every binding reads it under the profile's grants; only a root binding writes it. Its table carries no `org_node_id` and no reach policy: it is a `TreeScoped` exception of 03 R12 with the reason "configuration with no node; written only by a root binding (spec p9/05 R26)". Core refuses a non-root write in the access stage. A user collection never takes it (`400 enum`, as `root`, 03 R13). In this slice only `list-views` takes it; every other packaged system collection stays `root`. | 03 R12, R13 |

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
| `POST /api/{collection}/{id}/_revert` | `root-only`, no `until`, detail "reverts system collections only (spec p2/30 §4)" | R14 |
| the realtime channel's handshake | `reach` | R17–R22 |
| `GET /api/collection-definitions`, `…/{name}` | `self` | R23 |
| `GET /api/ui-views/{name}/render` | `self` | R24 |

`self` fits R11, R23 and R24 as 04 R2 defines it: the answer is what the caller's own profile and
binding give them, and it never reads a record. Shared list views need no tag change: they are the
generic record routes, already `reach`; their collection's `treeScope` decides (R25).

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **No `search_document.org_node_id`.** README row 05 and design call 11 said search documents inherit the record's node. Search's existing restriction through the live table (R5) already carries the reach, so no document stores a node. | no | Spike 00 measured both shapes (Q6, round 3, `results/round2-r3.md`): today's shape S1 and a node-carrying copy S2 both meet their targets, and S1 is the faster one where most non-root callers sit: T-bal leaf p50 2.0 ms against 151 ms, T-skew mid-light 38 ms against 199 ms, T-bal mid 542 ms against 429 ms, T-skew mid-heavy 3,340 ms against 1,716 ms (both within the 3,446 ms bound). S1 also has no copy to keep: a node move and a record move need no reindex and leave no window of stale reach (R7). |
| C2 | **Realtime decides reach from the closure at delivery** (R19), one statement per event, not from the record (a re-read per subscriber) and not from a reach set held by the hub. 03 C12 left realtime refused until it had "its own check"; this is the check. | no | A re-read per binding costs one statement per subscribed customer on every event. A held reach set needs invalidating on every move (rule 3) and leaves a window after a move. The probe costs one statement per event, bounded by the targets, and reads the closure as it is (03 C19). |
| C3 | **Realtime groups by binding, not user** (R18). | no | One person holding assignments at two customers would otherwise get the first socket's verdict on both. |
| C4 | **`treeScope: root-write`** (R26), a value 03's vocabulary did not have, and `list-views` takes it (R25, §5 Q2). | yes: `list-views` reads at a node | `tenant` cannot serve shared views: its table carries nodes and its policies refuse every non-root write, and `list_view` also holds personal rows written at every binding. `root` hides the provider's views from every node. A list view is configuration (a config type, in config trees and plans), which has no node (01 C4). |
| C5 | **Collection history and `_revert` stay `root-only` with no `until`** (R13, R14), not opened as 04's table expected. | no | Neither can answer a non-root binding anything today: one needs an all-row read, the other works only on system collections. Opening them as `reach` would only move the `403` into the handler. §5 Q1's other answer would open collection history. |
| C6 | **03 R36's unit test list** loses "exports, list-view queries": neither is a route (§0). The implementation PR edits 03's spec line and the test. | no | The test cannot name routes that do not exist. |
| C7 | **The 03 case "_aggregate is refused off the root"** expects `403` only while p9/05 is not built, and the 04 case "the open operations are exactly the expected set" adds this slice's operations once `pendingSlices` no longer lists `p9/05`. Both changed in this spec's PR. | no | The cases of the earlier slices must stay true when this one is built. |

## 4. Not in this slice

| Item | Where |
|---|---|
| A record export | `dataops.data-export`, `later` (R27) |
| Bulk job results, documents, flow runs, approvals, kn-files, kn-mcp, the audit log at a node | slice 06 |
| Shared list views authored at a node, for its subtree | not planned. It needs per-node configuration rows, which config trees, plans and sandboxes do not carry (01 C4); a node user keeps personal views (R25) |
| History of deleted records, and collection history, at a node | not with §5 Q1's recommendation (R13). Its other answer builds it |
| History of a system collection at a node | slice 07 if it opens one (A4, R16) |
| A node on `search_document` | not planned (C1) |
| A `filter[orgNode][under]` on search or `_aggregate` | not planned, as for lists (03 §4): a root caller switches to the node (design call 12) |
| Search relevance per node (a node's own documents ranked first) | not planned: rank is the text's |
| `GET /api/me/permissions` reflecting `treeScope` | 04 §4, unchanged |

## 5. Questions for Craig

Product calls only, each with a recommendation. Design calls are made above.

1. **Q1 — When a record moves to another customer, does its history move with it?** A root or
   reseller caller moves a record from A1 to A2 (03 R26). With R12, A2's people then read every
   version of it, those written at A1 included (the values A1's people set, and who set them), and
   A1's people read none. The other answer stamps each version with the node the record sat at
   when it was written and shows a version only where that node is in reach: A2 sees the versions
   from the move on, A1 keeps seeing its own, and collection history (deleted records) opens at a
   node. That needs a node column on `data_record_version`, its backfill, a reach policy and a
   rule per `treeReads`. **Recommendation: yes, history follows the record.** A move is a
   deliberate act by someone who reaches both customers, the record's current values move with it
   anyway, and it is how a record handed over keeps its trail. It is also the simpler build.
2. **Q2 — Do the provider's shared list views show at every node?** Shared list views ("Open
   tickets", "My team's deals") are configuration the provider authors at the root. With R25 every
   node reads them, read-only, for the collections it can read; their filters' constants are
   visible to every reader of the collection, as p2/28 already says for any reader. The other
   answer keeps them root-only, and a customer's people use personal views only. **Recommendation:
   yes, read-only at every node.** The views are the product's, a filter value that names one
   customer is the provider's to avoid (`docs/config-types.md` says so, §8), and running a view
   returns only reach.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/read-surfaces.spec.ts` and `realtime.spec.ts`,
tagged `forSlice('p9/05')`, on 03's fixture (`support/reach.ts`: one person holding System
Administrator at A and at A1) plus this slice's three collections with a searchable `name` and
history on (`support/surfaces.ts`). DB tests are `#[sqlx::test]` in the crate that owns the code.

| Rule | Test | Where |
|---|---|---|
| R1 | kn-core `scan::surfaces_bind_the_caller` (every handler of → The tags opens its transaction with the caller's binding); DB `records_it::reach::surfaces_isolate_under_predicate_only` (search, `_aggregate`, metric results, per-record history under `predicate_only_tx` at A1: no row of A2, B or A) | kn-core unit; DB |
| R2 | case "root collections stay unreadable on every surface" (search, `_aggregate`, history, definitions); case `realtime.spec.ts` "a root collection is refused at subscribe" | black-box |
| R3 | kn-core DB `records_it::reach::surface_statements_are_unnamed` (no `pg_prepared_statements` row after a search, an aggregate and a metric result at a node) | DB |
| R4 | kn-protocol `jsonapi-lint › tree › removing a pending slice fails its until` (04's, with the real `tree-state.json`); case `tagging.spec.ts` "the open operations are exactly the expected set" (C7) | kn-protocol test; black-box |
| R5 | cases "search finds only records in reach" (A: A, A1, A2; A1: A1 only; neither sees B or the root's), "search follows down-and-up and tenant collections" (A1 finds A's and the root's `up` records, not A2's; every node finds the `shared` record); kn-core DB `records_it::search::reach_is_inside_the_statement`, `out_of_reach_rows_do_not_crowd_out` | black-box; DB |
| R6 | kn-core `core_search::backend::tests::non_root_scope_renders_the_restriction` | kn-core unit |
| R7 | cases "a moved record leaves search at once" (no wait for the indexer), "a node move changes every surface's reach at once" (A2 moved under B: A loses A2's hits, counts and history in the next request, and has them again once A2 is back); kn-core DB `records_it::search::a_move_needs_no_reindex` (no `search_document` row changes on a node or record move) | black-box; DB |
| R8 | case `tagging.spec.ts` "every root-only operation is refused off the root" (04's sweep, from the table) | black-box |
| R9 | cases "_aggregate counts only reach" (A: 3, A1: 1, root: 5; `down-and-up` at A1: A1 + A + root), "an ancestor's aggregate rolls up its subtree"; kn-core DB `records_it::aggregate::hierarchy_walk_stays_in_reach`, `time_buckets_count_only_reach` | black-box; DB |
| R10 | case "metric results count only reach" (A1's total is its own, A's its subtree's); kn-core DB `records_it::metrics::drivers_count_only_reach`, `out_of_reach_label_is_the_id` | black-box; DB |
| R11 | case "metric definitions at a node answer as at the root" (no base filter served); kn-core DB `records_it::metrics::definitions_decided_at_the_binding` | black-box; DB |
| R12 | cases "record history at a node: in reach readable, sibling and ancestor 404", "history follows a moved record" (§5 Q1 as recommended) | black-box |
| R13 | case "collection history and revert are root-only" (`403 ORG_NODE_NOT_ENFORCED` at A; the root unchanged) | black-box |
| R14 | as R13 | black-box |
| R15 | kn-core DB `records_it::history::version_read_follows_the_check` (a record moved out of reach between two requests: the second is `404`, no version served) | DB |
| R16 | case "system history is refused at a node" (`/api/list-views/{id}/_history` at A); kn-core `core_api::records::tests::system_history_refused_off_root` | black-box; kn-core unit |
| R17 | case `realtime.spec.ts` "a socket at a node opens and subscribes" | black-box |
| R18 | kn-core DB `realtime::it::one_user_two_bindings_decided_apart` | DB |
| R19 | cases `realtime.spec.ts` "a socket at A1 hears A1, not A2, B or A", "a socket at A hears its subtree", "down-and-up hears the ancestor", "a tenant collection is heard everywhere"; kn-core `core_realtime::check::tests::reach_from_the_probe`, DB `realtime::it::probe_is_one_statement_per_event`, `no_probe_for_root_or_tenant` | black-box; kn-core unit; DB |
| R20 | kn-core DB `realtime::it::slim_event_rereads_at_the_subscribers_node`, `probe_failure_delivers_nothing` | DB |
| R21 | (a) case `realtime.spec.ts` "a switch closes the old binding's socket" (needs `OIDC_SWITCH_*`); (b) case "a suspended assignment closes the socket"; (c) DB `realtime::it::profile_change_rescopes_a_node_socket`; (d) case "a node move changes what a socket hears, without closing it"; (e) case "a moved record is heard at both nodes, then only the new"; (f) DB `realtime::it::tree_settings_change_suspends_then_rescopes` | black-box; DB |
| R22 | kn-core `core_realtime::protocol::tests::record_changed_carries_no_node` | kn-core unit |
| R23 | case "collection definitions at a node leave root collections out" | black-box |
| R24 | case "a view render at a node answers the definition" (an unknown view is `404 VIEW_NOT_FOUND`, not `403`) | black-box |
| R25 | cases "shared list views are read at a node, read-only" (§5 Q2 as recommended), "a personal list view at a node stays the caller's" | black-box |
| R26 | kn-core `core_metadata::tree_scope::tests::root_write_is_system_only`; `schema::tests::catalog` (`list_view` excepted with R26's reason); DB `records_it::reach::root_write_refuses_a_node_write` | kn-core unit; DB |
| R27 | review: §0's table (no export route in `route_table`'s snapshot) | — |
| R28 | case "the root binding is unchanged on every surface"; kn-core's existing suites | black-box |
| C1 | as R5–R7 | — |
| C2 | as R19, R20 | — |
| C3 | as R18 | — |
| C4 | as R25, R26 | — |
| C5 | as R13, R14 | — |
| C6 | the implementation PR's diff (03's line and `non_root_refused_on_subresources`) | — |
| C7 | the two cases, in this spec's PR | black-box |

Timing: the realtime probe (R19) is timed once against spike 00's data shape, 1,000 targets on 100
nodes and one event per millisecond (`#[ignore]`d `realtime::it::probe_timing`, in the nightly
job). A p99 above 2 ms per event is a finding for Craig, not a silent pass.

## 7. Contracts touched

- `kn-protocol/openapi/core/search.yaml`, `records.yaml`, `metrics.yaml`, `collections.yaml`,
  `views.yaml`, `asyncapi/realtime.v1.yaml`: the `x-kn-tree` values of → The tags, and each
  description gains its node sentence (R5, R9–R13, R17, R23, R24).
- `kn-protocol/schemas/tree/tree-state.json`: `pendingSlices` without `p9/05`.
- `kn-protocol/generated/tree-operations.json` and `reports/tree-parity.md`: regenerated.
- `kn-protocol/schemas/metadata/package.v1.schema.json` and the collection schema: `treeScope`
  gains `root-write` (system collections only, R26); `kn-core/metadata/system/collections/list-views.json`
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
  constants are read at every node (§5 Q2).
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
- `core-realtime`, `core-authz`, `core-api/src/records.rs` and `tree-operations.json` are listed
  already.

## 9. Reviewer bot

Security slice: the reviewer bot reviews this spec and its cases on the spec's PR. Its findings and
their dispositions are recorded here.
