# P10.04 — Ledger: append-only entries, balanced groups, derived balances and gapless numbers

> **Status:** 🟢 Built (2026-12-16): the ledger attribute, guards, postings, reversals, balance checks, the seal-rule refusal, the number series (scope, `assignWhen`, gapless retention, `SERIES_SCOPES_EXCEEDED`, `NUMBER_NOT_NEXT`), `runningBalance`, the money aggregate result and the flow tools `ledger.post` and `ledger.reverse` (`records_it::ledger`, `records_it::number_series`, `authz_it::record_tools::ledger_tools_post_and_reverse_in_a_step`, `core_query::aggregate::tests::a_money_measure_is_a_money_object`). Deviations: the test map names the tests that exist (R28 and R29 in `records_it::number_series`; R19 `ledger.post` in `authz_it` and `acceptance/automation › ledger-tools.spec.ts`); the flow tools' `Ledger.*` names are the five of `kn-core` `record_tools::posting::NAMES`, and any other refusal keeps its `Record.*` name; `ledger.reverse` answers `reversed` (the group it reversed) beside the posting's members. Security slice by path: it changes `core-metadata/src/pipeline.rs`,
> `kn-sdk-rust/crates/kn-db/src/ddl.rs`, `core-query` and adds table guards that bind the platform's
> own roles (`.github/security-paths.yaml`). Craig reviews the spec.
> **Repos:** kn-protocol, kn-core (`core-model`, `core-metadata`, `core-storage`, `core-query`,
> `core-config`, `core-flows`), kn-sdk-rust (`kn-db`), kn-sdk-web (generated types, setup page),
> kn-dev (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has no ledger. This spec reads Kelta Next's own
> record pipeline and counters (`core-metadata/src/{pipeline,rollups}.rs`, `kn-core/migrations/0039_rollup_auto_number.sql`,
> spec p2/27) at `origin/main` `2112f4cbd`. Gap G06 of the customer plan names the need.

"Spec pN/NN" names another slice and its terms are used as defined there: p2/27 (rollups and
auto-number, whose counter this spec extends), p2/47 (seal rules: see "How this relates to seal rules"
below), p2/48 (range keys), p10/02 (atomic multi-record writes: this spec **depends on it** for the
group commit and names only what it needs from it), p10/03 (MONEY: every amount here), p9/03 (tree
scope).

## 1. Scope

Inventory rows: new `core.metadata.ledger`, `core.formula.number-series`.

**The jobs.** A tenant keeps books of record: what a customer owes, what was deposited and used, a
leave balance, the cost of a benefit. Four properties make a balance trustworthy and none can be
had from an ordinary collection: an entry is **never edited or deleted** (a mistake is answered by a
contrary entry); entries that belong together are **committed together or not at all, and add up**
(debit and credit); a balance is **derived** from the entries, never typed; and a legal document
number (an invoice number per legal entity) has **no gaps**, even when a write fails and under
concurrent issue. Today a tenant fakes each with hooks and a seal, and a hook cannot stop another
writer, an update by a platform path or a failed write that burned a number.

**What exists** (read, `origin/main` `2112f4cbd`):

- `AUTO_NUMBER` is a per-field counter row, `UPDATE auto_number_counter SET last_value = last_value + 1`,
  taken at stage 9 and held to commit, so a rolled-back write returns its number and concurrent
  creates queue (p2/27, `0039_rollup_auto_number.sql`; 60 parallel creates got 1-60 once each). It
  is **per field**, not per key or node; it numbers **on create only** ("an update never assigns a
  number"); a deleted record's number is never reused, so a deletion leaves a gap.
- Rollups keep exact live sums of master-detail children (p2/27) and `_aggregate` sums any filtered
  set in one `GROUP BY` (`core-query/src/aggregate.rs`).
- Seal rules (p2/47, draft) refuse changes by the stored state, with an audited override.
- A write is one transaction per request; there is no route that commits several records together
  (p2/27: "a multi-record write route does not exist"). p10/02 adds one.
- `MONEY` does not exist yet; p10/03 adds it.

**What this slice makes work.**

1. **A ledger collection:** a collection whose definition carries a `ledger` attribute. Its entries are
   append-only, enforced by Postgres as well as the pipeline (R1–R6).
2. **Balanced entry groups:** entries are posted in groups, each group sums to zero per currency,
   committed atomically (R7–R13).
3. **Idempotent posting and reversal by contra entry** (R14–R19).
4. **Derived balances** per account and dimension, and running balances (R20–R23).
5. **Number series:** `AUTO_NUMBER` extended with a scope (a field or the org node) and a deferred
   assignment, so a number is given at the moment a document is issued, per legal entity, with no
   gaps (R24–R32).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/ledger.spec.ts` and
`acceptance/api/tests/number-series.spec.ts` (new).

### How this relates to seal rules (p2/47)

A seal rule is a tenant's **configured** protection: it names a state, allows some fields, and can be
overridden by a permission whose use is audited. A ledger's append-only is the **kind's invariant**:
no condition, no allowed field, no override, no actor exempt (the platform's own roles included, by
trigger, R2). The two never overlap on one collection: a seal rule on a ledger collection is
`400 ledgerSealRule` (it would suggest an override that does not exist), and a collection with a
seal rule cannot become a ledger (`400 ledgerSealRule` at the `ledger` attribute). For records that
are **not** entries (an invoice document that is editable as a draft and sealed once issued) use a
seal rule and a number series (R26), and post the money to a ledger from a flow. This spec adds
nothing to the seal pipeline stage, and p2/47's `RECORD_SEALED` is never raised here: a ledger answers
`409 LEDGER_APPEND_ONLY`.

## 2. Behavior

### The ledger attribute and append-only

| # | Rule |
|---|---|
| R1 | A user collection has an optional closed attribute `ledger` (kn-protocol `schemas/metadata/ledger.v1.schema.json`, beside `uniqueConstraints`): `{account, amount, effectiveDate, dimensions}`. `account` names a single-valued `STRING`, `PICKLIST` or `LOOKUP` field (the account of the entry); `amount` names a required `MONEY` field (p10/03; variable currency allowed, `min`/`max` unset); `effectiveDate` names a required `DATE` field (the date the entry counts from, which may differ from the posting time); `dimensions` is 0–4 more single-valued `STRING`, `PICKLIST` or `LOOKUP` fields that, with the account and the currency, key a balance (a party, a leave type, a cost centre). The names are distinct fields of the collection (`x-kn-ref` `within: self`, `onDelete: restrict`: `409 IN_USE`). A system collection takes none (`400 systemCollection`). Setting `ledger` on a collection that holds records is `409 LEDGER_NOT_EMPTY`, because existing rows cannot be balanced into groups after the fact. Once set, `ledger` cannot be changed or removed while the collection holds entries (`400 immutable`). |
| R2 | **Append-only is enforced by Postgres.** The DDL session that sets `ledger` (`TenantTx::ddl`, p1/07 Q4) installs, on the table, a `BEFORE UPDATE OR DELETE OR TRUNCATE` trigger that raises SQLSTATE `P0001` with a fixed message, and a deferrable constraint trigger for balance (R9). One new `DdlOp` (`CreateLedgerGuards { table }`, with the matching drop) renders both in `kn-db` (a security path); the trigger functions are created once by a kn-core migration. No role is exempt: the trigger fires for the application role and for `kn_platform` alike. Dropping the table (a collection delete, R6) is the only way entries disappear. |
| R3 | The pipeline refuses the same operations earlier, with an answer a client can read: `PATCH` and `DELETE` of an entry, a bulk update or delete, a cascade delete or clear that would touch one, an import with `update` semantics, the flow tools `record.update` and `record.delete`: `409 LEDGER_APPEND_ONLY` (`meta`: `collection`, no record values), at admission, before the field stages and before any approval lock, seal or field check. Platform writers are refused too (no `Actor::Platform` exemption: R2 would raise anyway). The SQLSTATE `P0001` of the trigger is mapped to the same code, so a missed path is a `409`, not a 500. |
| R4 | **System fields.** Setting `ledger` adds six platform-maintained fields, like the audit stamps: `entryGroup` (the group's id, UUIDv7, assigned by the posting, R10), `line` (INTEGER, the entry's position in its group, from 1), `postingKey` (STRING ≤ 100, the posting's idempotency key, R14), `entryGroupHash` (STRING, the content hash of R14), `postedAt` (DATETIME, the transaction time of the write) and `reverses` (a `LOOKUP` to the same collection, set only by a reversal, R16). Their names are reserved: a tenant field of one of those names makes `400 reservedField` on the field write or on the `ledger` attribute. A write of one by a caller is `400 systemMaintained` (p2/05). They are served like any attribute, are filterable and sortable, and are immutable by R2. |
| R5 | **References out of a ledger never null or cascade.** A `LOOKUP` or `MASTER_DETAIL` field on a ledger collection takes the delete rule `restrict` (today's `on_delete` maps `LOOKUP` to `SET NULL` and `MASTER_DETAIL` to `CASCADE`, `core-storage/src/plan.rs:on_delete`; both would update or delete a ledger row). Deleting the target answers `409 IN_USE`, `meta.dependants` naming the ledger collection. `plan.rs` takes the collection's ledger flag. A `MASTER_DETAIL` from a ledger entry to a parent is allowed (the parent is the document the entries belong to). |
| R6 | **Deleting the collection** drops the table (an ordinary collection delete; a definition change is a security-grade write that needs `CUSTOMIZE_APPLICATION`, and in a config plan a destructive step with the signed approval, p2/37 R10). A tenant that must keep the books keeps the collection. An org node that holds entries cannot be deleted (p9/03 R30 already refuses a node that holds any record of a `node` collection: `409 IN_USE`); a node is suspended or offboarded, never deleted, to keep its books (to confirm against p9/12's offboarding, which may remove records). The retention and erasure rules (p10/08) must not delete entries: personal data does not belong in an entry (R33). |

### Groups

| # | Rule |
|---|---|
| R7 | **An entry** is a record of the ledger collection with at least `account`, `amount` and `effectiveDate`; any other tenant fields (a description, a reference to the invoice, a dimension) are ordinary fields, free on create and, like everything, immutable after. `amount` is signed: the platform names no side (a tenant's convention is positive for a debit, negative for a credit). `amount` of zero is `400 ledgerZeroAmount` at the amount's pointer. |
| R8 | **A group** is the entries with one `entryGroup` and `postingKey`: 2 to `ledger.max-group-entries` entries (setting, platform and tenant scope, seeded 200; `400 maxItems`), **all at one org node** (`400 ledgerGroupNode`: a group split across nodes would show each node only its own half) and all in one collection. A group balances: for **each currency** present, the signed sum of its `amount` minor units is zero. A cross-currency movement posts two groups, or one group whose each currency's lines sum to zero through a clearing account. |
| R9 | **Balance is enforced twice.** (1) The ledger registers a `GroupCheck` (p10/02 R22: it runs after the last operation and before commit, in the request's transaction, on every write path, a single-record write included, with the list of records touched) that sums per currency and answers `409 LEDGER_UNBALANCED`, `meta`: `group` (the posting key), `imbalance` (a list of `{currency, amount}` money objects, the non-zero sums); the whole request rolls back. (2) A deferrable constraint trigger (`INITIALLY DEFERRED`) on the table recomputes the group's per-currency sums at commit and raises when non-zero; a pipeline bug cannot commit an unbalanced group. A single create outside a group posting is a group of one: `409 LEDGER_UNBALANCED` (a one-line group of zero is already `ledgerZeroAmount`). The trigger's SQLSTATE maps to the same code. |
| R10 | **Posting.** A group is posted by `POST /api/{ledger}/_postings`: a JSON:API resource of type `ledger-postings` with attributes `postingKey` (required) and `entries` (a list of the entries' attributes, in order), answering `201` with the posting resource (`id` the new `entryGroup`; attributes `postingKey`, `entryIds` in order; relationship-free) and a `Location` of `GET /api/{ledger}?filter[entryGroup]=<id>`. It builds one p10/02 atomic request (`POST /api/operations`, one `add` per entry) and runs it: every entry goes through the ordinary record pipeline (authorization, field security, validation, rules, rollups, events, history: **everything an entry create does**) in **one** `TenantTx`, with R9's group check, p10/02's limits (`atomic.max-operations`, `atomic.max-written-rows`, `atomic.deadline-ms`) and its per-operation error pointers (translated for this route to `/data/attributes/entries/<i>/...`). The same effect is available as a hand-written `POST /api/operations` (or the `record.transaction` flow tool, p10/02 R25) whose `add` operations on the ledger share a `postingKey`: they form one group, and every route ends in one code path. `ledger.post` is the flow tool for the first form (`kn-core/metadata/system/records/flow-tools.json`, errors `Ledger.Unbalanced`, `Ledger.Invalid`, `Ledger.KeyConflict`, `Ledger.Busy`). |
| R11 | **Authorization is the entries'.** The caller needs `create` on the ledger collection; there is no separate posting permission. A caller who cannot create one of the entries (a field it may not set, an account the profile does not reach) has the whole posting refused with that entry's error and its index (`/data/attributes/entries/<i>/...`). Reads are ordinary record reads (profile, field security, owner scope, reach, p9/03). |
| R12 | **Rules and rollups run per entry** and see the group as written so far; a rule that must judge the whole group is a module concern or a flow ahead of the posting. A rollup over entries (p2/27, `ROLLUP_SUMMARY_MONEY` of p10/03) is recomputed once per parent after the group, as the cascade does (`p2/27` "Cascade"), not per entry. |
| R13 | **Cost.** A posting holds one transaction for up to `ledger.max-group-entries` creates plus one deferred sum; the groups of different keys do not contend, except through series numbers (R30) and rollup parents (p2/27 hot-parent note). `api.request-timeout-seconds` bounds it. |

### Idempotency and reversal

| # | Rule |
|---|---|
| R14 | **`postingKey` makes a posting idempotent by business key.** (p10/02's `Idempotency-Key` makes one *request* retry-safe for one principal; `postingKey` makes one *posting* unique for the ledger whatever the principal or transport, so two systems cannot post the same payment. The two are independent and may be used together.) It is unique per ledger **at one node** (a unique index `(postingKey, line)` with `org_node_id` leading, scope `node` as p2/05's keys), so two nodes may use the same key and a key reveals nothing across nodes. A posting whose key already exists with the **same content** (a hash of the canonical entries without system fields, stored on every entry as `entryGroupHash`) answers `200` with the existing posting, no new rows, no events. The same key with different content is `409 LEDGER_KEY_CONFLICT` (`meta.group`: the key). Two concurrent first posts of one key: the loser's unique violation rolls its transaction back and the route re-reads once in a new one (replay or conflict). A key is never reused for another content. |
| R15 | The key is the **client's** and is a free string (an order id, a payment reference, a generated UUID); the platform never invents it. A posting without one is `400 required` at `/data/attributes/postingKey`. |
| R16 | **A correction is a reversal.** `POST /api/{ledger}/_reversals`, resource type `ledger-reversals`, attributes `group` (the `entryGroup` to reverse), `postingKey`, `effectiveDate` (default: the original group's, per entry), and optional `reason` (a tenant-visible text on every contra entry, only if the collection has a field named `reason`: not required). The platform builds the contra entries itself: for each entry of the group, in order, the same `account`, dimensions, currency, **negated** amount, `reverses` the entry, and every other tenant field copied except those marked not copyable by the tenant's own flow (the platform copies all non-system fields; a tenant that needs different values reverses by posting a new group). The client cannot set `reverses`. Answers `201` with the `ledger-reversals` resource (`id` the new group, `entryIds`, `group` the reversed group). Idempotent by `postingKey` (R14). |
| R17 | **A group is reversed whole and once.** A partial reversal does not exist (R16 builds every contra entry). A unique partial index on `reverses` (`WHERE reverses IS NOT NULL`) allows one reversal per entry: reversing a group that was already reversed is `409 LEDGER_ALREADY_REVERSED` (`meta.group`, the reversing group). Reversing a reversal group is allowed (it re-instates the original effect: new entries, a new `reverses` pointing at the reversal's entries) and is itself reversible once. The target group must exist at the caller's node and reach (`404` otherwise, so a group of another node reads as missing). |
| R18 | A reversal is a group like any other: balanced by construction (each currency's sums negate), numbered by the same series, evented, rolled up. The original entries are untouched (R2), and their `reverses` stays null. The reversing group's entries read `reverses = <original entry id>`, so the books show both. |
| R19 | **Events.** Every entry emits `record.created` through the transactional outbox in the posting's transaction (CLAUDE.md rule 8), so a crash between commit and publish loses nothing; entries of a group are published in `line` order. No other ledger event type is added. A replay (R14) emits nothing. |

### Balances

| # | Rule |
|---|---|
| R20 | **A balance is never stored.** It is the sum of `amount` over the entries that match, by currency, answered by the existing `GET /api/{ledger}/_aggregate`: `groupBy=<account>,<dimension...>,<amount>.currency&sumOf=<amount>&filter[<effectiveDate>][lte]=<date>` gives the balance of every account and dimension as of a date, in one `GROUP BY` in the read snapshot (p10/03 R25, R28: currency-closed, exact). No new route or table. Reads honour the caller's profile, field security, owner scope and reach (a node's balance counts the entries it reads). A balance as of a *posting time* (what was known at a moment) is `filter[postedAt][lte]`. |
| R21 | **Indexes.** Setting `ledger` creates a btree index `(account, <dimensions...>, amount_currency, effective_date)` (the DDL session, name `le_<table>`; the platform's `no_<t>` org-node index already exists) so the balance query is an index range, and the group index `(entry_group, line)`. The balance of an account over millions of entries is an index-ordered sum; the cost is per matched row, not per tenant. Hot balance reads that must be O(1) are a rollup onto a parent record (R12, p2/27), which is exact and maintained. |
| R22 | **Running balance.** `GET /api/{ledger}?...&runningBalance=true` adds `meta.runningBalance` (a money object) to each entry: the sum of the amounts of the entries that match the request's filter, in the fixed total order `(effectiveDate, postedAt, entryGroup, line)`, up to and including that entry. The request must be currency-closed (p10/03 R25) and **must not carry a `sort`** other than that order (`400 INVALID_QUERY`), and filters that narrow to one account and dimension set (the running balance of a mixed set is a sum of unlike things, so `400 ledgerRunningScope` when the filter does not pin `account` and every dimension with `eq`). The statement is one window over the filtered set; the set is bounded by `ledger.running-balance.max-rows` (seeded 50 000; over it `400 ledgerRunningTooLarge`, narrow by date). A statement from a date is an `_aggregate` opening balance (R20) plus the page. |
| R23 | **Ordering is deterministic from stored data**: `(effectiveDate, postedAt, entryGroup, line)` depends on stored values only. `postedAt` is the transaction's start time: a transaction that began earlier and committed later sorts earlier, so a running balance over a still-open period can change when a slower transaction commits; the sums by date (R20) cannot. Closed periods are protected by what the tenant already has: a validation rule on `effectiveDate` against a period record, or a seal on that record (p2/47). |

### Number series (gapless numbers per scope)

The numbering of invoices, credit notes, payment references and statements is the fifth property;
it does not require a ledger and is built by **extending `AUTO_NUMBER`**, so entries and documents
share one counter mechanism.

| # | Rule |
|---|---|
| R24 | The `autoNumber` attribute (kn-protocol `schemas/metadata/auto-number.v1.schema.json`) gains three optional members: `scope`, `assignWhen`, `gapless`. All three absent is today's behaviour exactly (a field-wide counter, assigned on create, gap-free against rollback, deletions leave a gap). |
| R25 | **`scope`** is `{"field": "<name>"}` (a single-valued `STRING`, `PICKLIST` or `LOOKUP` field of the collection) or `{"node": true}` (the record's org node). One counter row exists **per scope value**: `auto_number_counter` gains `scope_key text NOT NULL` in its primary key `(tenant_id, field_id, scope_key)`; `''` is the unscoped counter (a scope value is never empty: an empty or null scope value at assignment is `400 seriesScopeRequired` at the scope field's pointer). The scope key is the field's value as text (a `LOOKUP`'s record id, lower-case). Numbering restarts at `startValue` for each scope value. A scope field is immutable on a record that holds a number (`400 immutable`): moving a numbered document to another series would put it in two. |
| R26 | **`assignWhen`** is a BOOLEAN formula over the record (p2/16 language, p2/26 compile rules; `PRIORVALUE`, `LOOKUP` and `DECIDE` are refused in it). Absent: the number is assigned at create, as today. Present: the field is null on create and **assigned by the first write after which `assignWhen` is true and the field is still null**, at stage 9 (after validation, rules and quota, so a refused write takes none), in the write's transaction. This is how a document gets its legal number when it is **issued** (`assignWhen: status = "issued"`), not while it is a draft: drafts never consume numbers, so deleting a draft cannot leave a gap. An assigned number is never cleared and never reassigned: a condition that later turns false does not unassign. |
| R27 | **`gapless: true`** adds the guarantees a legal number needs and makes a violation impossible by refusal: (a) a record that holds a number cannot be deleted, by the API, a cascade or a flow: `409 NUMBER_RETAINED` (`meta.field`); a tenant voids a document by status, not by deleting it. (b) The counter row is never deleted while its field exists, and its deletion with the field is the only way a series ends. (c) `startValue` and `scope` are immutable on the field (as `startValue` already is, p2/27). (d) A platform write may not supply a number (p2/27 allows it for a one-time import: with `gapless: true` the import path sets the counter to the highest imported number in the same transaction and refuses a number below the counter, `409 NUMBER_NOT_NEXT`). Without `gapless`, none of (a)–(d). |
| R28 | **Allocation.** At assignment the pipeline runs one statement: `INSERT INTO auto_number_counter (tenant_id, field_id, scope_key, last_value) VALUES ($t, $f, $s, $start) ON CONFLICT (tenant_id, field_id, scope_key) DO UPDATE SET last_value = auto_number_counter.last_value + 1 RETURNING last_value`. A first number of a scope inserts `startValue`; the next takes the row lock and adds one. The lock is held to commit, so concurrent issues of one series queue and a rolled-back write returns its number: two concurrent first inserts of one scope serialise on the unique index, the loser re-evaluating after the winner commits (or inserting after it rolls back). **There is no gap and no duplicate** under rollback, crash and concurrency; numbers follow commit order within a scope. |
| R29 | **Several series in one write** (a group of documents, a posting with numbered entries, p10/02's atomic writes) take their counters in sorted order of `(field id, scope key)`, so two such writes cannot deadlock on each other. A deadlock that remains (a counter against another lock) answers `503 DATABASE_BUSY` and nothing commits, as for any busy answer (p2/27 "Lock order"). |
| R30 | **Cost and bounds.** Issues of one series serialise from stage 9 to commit: a few statements; a series of invoices per legal entity is low volume. Throughput of one series is bounded by one transaction's latency; this is what "no gaps" costs, and the setup page says so. The number of counter rows is bounded: `records.auto-number.max-scopes-per-field` (setting, platform and tenant, seeded 10 000); past it the assignment is `409 SERIES_SCOPES_EXCEEDED` (a scope field that holds a free-text value is a design error to be told early). |
| R31 | **Format.** The stored value stays `prefix` + zero-padded number (p2/27). A legal display number that includes the scope (an entity code, a year) is a **formula field** concatenating the scope field and the number, so the series stays a pure counter and a change of display needs no renumbering. `prefix` and `padding` may change and apply to later numbers only. |
| R32 | **A ledger entry may carry a series too** (a statement number per account owner: `scope: {"field": "<account>"}`), with no special rule: `autoNumber` is an ordinary field of an entry, assigned at the group's creation. |

### What an entry must not hold

| # | Rule |
|---|---|
| R33 | An entry is financial fact, kept for the books; it is **never erased** (R2). A personal attribute (a name, an address) therefore must not live on it: the entry holds an id of the party (a `LOOKUP` to a record that erasure may anonymise, p10/08), and the setup page for a ledger collection warns when a field is marked `classification: pii` (`400 ledgerPii` on the field write: a `pii` or `sensitive` field cannot be added to a ledger collection, and `ledger` cannot be set on a collection that has one). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A collection `ledger` attribute with six reserved system fields and the routes `_postings`, `_reversals`. | yes | The primitive. A "kind" is an attribute because collections are user data and `kind` already means `config`/`data`/`log` for system collections. |
| C2 | Append-only and balance are enforced by Postgres triggers (`DdlOp::CreateLedgerGuards`), not only the pipeline. | no (the `409`) | A ledger must hold against a pipeline bug, a platform path or a future writer. Same philosophy as range keys (p2/48 R7). |
| C3 | `AUTO_NUMBER` gains `scope`, `assignWhen`, `gapless`; `auto_number_counter` gains `scope_key`. Today's rule "an update never assigns a number" is relaxed when `assignWhen` is set. | yes (additive) | A number given at issue and per entity is the job; p2/27's counter already has the locking property. |
| C4 | Reference delete rules on a ledger collection are `restrict` (R5). | yes | A `SET NULL` or `CASCADE` would update or delete an entry. |
| C5 | New codes: `LEDGER_APPEND_ONLY`, `LEDGER_UNBALANCED`, `LEDGER_KEY_CONFLICT`, `LEDGER_ALREADY_REVERSED`, `LEDGER_NOT_EMPTY`, `NUMBER_RETAINED`, `NUMBER_NOT_NEXT`, `SERIES_SCOPES_EXCEEDED` (409); `ledgerZeroAmount`, `ledgerGroupNode`, `ledgerSealRule`, `ledgerPii`, `ledgerRunningScope`, `ledgerRunningTooLarge`, `reservedField`, `seriesScopeRequired` (400). New settings `ledger.max-group-entries`, `ledger.running-balance.max-rows`, `records.auto-number.max-scopes-per-field`. Flow tools `ledger.post`, `ledger.reverse` (errors named `Ledger.*`). | yes | One code per refusal a client can act on. |
| C6 | `plan.rs` `on_delete` takes the ledger flag; `kn-db` gains `CreateLedgerGuards` and the matching drop. | no | R2, R5. |

## 4. Not ported

Nothing. Not in this slice, by design: a chart of accounts or a trial balance report (accounts are a
field; a tenant defines the account collection and views); multi-ledger consolidation; posting
periods and period close as a platform concept (R23 points to a record, a validation rule and a seal);
foreign-exchange revaluation (a flow over p10/03's `money.convert`); accounting-system export (a
module); a ledger entry approval (stage the posting as a record with a lifecycle, p10/01, approve it,
then post it from a flow with `ledger.post`).

## 5. Open questions

For Craig. Each has my recommendation.

1. **Attribute on a collection, or a separate "ledger" resource type?** R1 makes it an attribute of an
   ordinary collection, so entries get fields, views, rules, rollups, reach and history for free.
   *Recommend the attribute.* The cost is six reserved field names.
2. **Series: extend `AUTO_NUMBER`, or a new `number-series` config type?** R24 extends the field
   attribute (one counter mechanism, no new surface). A config type would let several collections
   share one series (an invoice and a credit note drawing from the same numbers). *Recommend
   extending the field now*; a shared series, if a tenant needs one, is a later `series` reference on
   the attribute (`scope` and the counter key already generalise to it).
3. **A ledger entry per org node or tenant-wide?** R8 puts a group at one node, and a node's balance
   counts only what it reads. A legal entity is a node (p9/01). *Recommend as written*; a tenant-wide
   book is a collection with `treeScope: tenant`, written at the root.
4. **Reversal copies every non-system field** (R16). *Recommend yes*; a tenant that wants different
   values on a correction posts a new group, which is the same thing the reversal is.
5. **Should an entry delete be possible for an operator in an emergency** (a posting into the wrong
   tenant, a test)? R2 says no, for every role. *Recommend no*: the emergency path is dropping the
   collection in a sandbox, or a reversal. A break-glass delete would make the guarantee a promise
   again.
6. **Running balance's window bound.** R22 is a read-time window over a bounded set. If a statement
   view needs paging over millions of rows, store a periodic balance snapshot (an entry-like record
   per account and period). *Recommend deferring* until a tenant's volume shows it.
7. **A posting needs `POST /api/operations` to exist.** R9 and R10 rely on p10/02 (its `GroupCheck`, R22, and the atomic route). If p10/02 changes either name, only the registration and the route's internals change.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `ledger.spec.ts › the ledger attribute: fields, types, distinct names, system collection, non-empty collection` | `acceptance/api` (black-box) |
| R2 | `kn_db::ddl::tests::ledger_guard_golden_sql`; `records_it::ledger::raw_sql_update_delete_truncate_are_refused_for_every_role` (app role and `kn_platform`) | kn-sdk-rust unit; kn-core DB test |
| R3 | `ledger.spec.ts › PATCH, DELETE, bulk, cascade and flow tools are LEDGER_APPEND_ONLY`; `core_metadata::pipeline::tests::ledger_refusal_runs_first` | black-box; kn-core unit |
| R4 | `ledger.spec.ts › the system fields are served and reserved`; `› a caller cannot set reverses or entryGroup` | black-box |
| R5, C4 | `ledger.spec.ts › deleting a referenced parent is IN_USE`; `core_storage::plan::tests::ledger_references_restrict` | black-box; kn-core unit |
| R6 | `ledger.spec.ts › a collection delete is a destructive plan step`; `› a node with entries is not deletable` | black-box |
| R7, R8 | `ledger.spec.ts › zero amount, group size, one node per group, one collection` | black-box |
| R9 | `ledger.spec.ts › an unbalanced group is 409 and nothing is stored, per currency`; `records_it::ledger::deferred_trigger_catches_an_unbalanced_commit` (a write that skips the pipeline check) | black-box; kn-core DB test |
| R10, R11 | `ledger.spec.ts › _postings commits the group with rules, rollups and events; an entry the caller may not create refuses the whole posting`; `acceptance/automation › ledger-tools.spec.ts`; `authz_it::record_tools::ledger_tools_post_and_reverse_in_a_step` | black-box |
| R12 | `records_it::ledger::rollup_recomputed_once_per_group` | kn-core DB test |
| R13 | `records_it::ledger::max_group_entries_setting` | kn-core DB test |
| R14, R15 | `ledger.spec.ts › same key and content replays with 200 and no new rows; same key, other content is LEDGER_KEY_CONFLICT; two nodes may reuse a key`; `records_it::ledger::concurrent_first_posts_of_one_key` | black-box; kn-core DB test |
| R16–R18 | `ledger.spec.ts › _reversals builds negated contra entries; a second reversal is LEDGER_ALREADY_REVERSED; a reversal can be reversed; another node's group is 404` | black-box |
| R19 | `records_it::ledger::events_in_line_order_in_the_outbox`; `› a replay emits nothing` | kn-core DB test |
| R20, R21 | `ledger.spec.ts › balances by account, dimension and currency as of a date`; `core_query::aggregate::tests::a_money_measure_is_a_money_object` | black-box; kn-core unit |
| R22, R23 | `ledger.spec.ts › running balance: ordering, pinning errors, bound`; `core_query::tests::running_window_is_one_statement` | black-box; kn-core unit |
| R24, R25 | `number-series.spec.ts › scope by field and by node: independent counters; empty scope is 400; a numbered record's scope is immutable` | black-box |
| R26 | `number-series.spec.ts › a draft takes no number, the issuing write takes the next, a later change of status never reassigns`; `core_metadata::auto_number::tests::assign_when_on_update` | black-box; kn-core unit |
| R27 | `number-series.spec.ts › gapless: a numbered record cannot be deleted by API, cascade or flow (NUMBER_RETAINED); NUMBER_NOT_NEXT on an import` | black-box |
| R28 | `records_it::number_series::no_gap_no_duplicate_under_rollback_and_60_concurrent_issues` (60 writers across 3 scopes, a third of them rolled back after stage 9) | kn-core DB test |
| R29 | `records_it::number_series::two_series_in_sorted_order_do_not_deadlock` | kn-core DB test |
| R30 | `number-series.spec.ts › SERIES_SCOPES_EXCEEDED`; the setup page help text (`acceptance/ui`) | black-box |
| R31, R32 | `number-series.spec.ts › a formula joins scope and number`; `ledger.spec.ts › an entry with a series` | black-box |
| R33 | `ledger.spec.ts › a pii field cannot be added to a ledger collection` | black-box |
| C2 | `core_storage::reconcile::tests::ledger_guards_are_created_and_orphans_reported` | kn-core unit |

Every rule above and every change in §3 has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/metadata/ledger.v1.schema.json` (new); `auto-number.v1.schema.json` (`scope`,
`assignWhen`, `gapless`); `collection-definition.v1`, `collection-schema.v1`, `schemas/config/types/collections.v1`
(the attribute); `openapi/core/records.yaml` (`/api/{collection}/_postings`, `_reversals`, the
`runningBalance` query parameter, `ledger-postings` and `ledger-reversals`); `errors.yaml` (§3 C5);
the `flow-tools` records `ledger.post`, `ledger.reverse`; the generated types and agent tools
(`pnpm generate`). kn-core: a migration (`auto_number_counter.scope_key`, the trigger functions, two
settings seeds); the kernel declaration (`core-model/src/kernel.rs`), `core-storage`
(`plan.rs`, `definition.rs`, reconcile), `core-metadata` (a `ledger.rs` beside `unique_constraints.rs`,
the pipeline admission, `auto_number` allocation), `core-query` (the window), `core-flows` (the two
tools). kn-sdk-rust: `kn-db` (`ddl.rs`: `CreateLedgerGuards`). kn-sdk-web: generated types; the
collection setup editor is schema-driven (p2/19), the implementer confirms the attribute appears
with its help text.

## 8. Docs to update

`kn-core/docs/schema.md` (guards, indexes, `scope_key`), `config-types.md`, `errors.md`, `query.md`,
`flows.md`, `events.md`; `kn-core/CLAUDE.md` package map; `kn-protocol/README.md`; `specs/p2/27-rollup-auto-number.md`
(status note: extended by p10/04); `inventory/features.yaml` (two rows); `specs/README.md` index; this
status line. A **security PR** (`kn-db/src/ddl.rs`, `pipeline.rs`, `core-query`), so it waits for
Craig's review.
