# ops — Creating a tenant with fewer statements and fewer rows

> **Status:** 🟡 Built, in review (2026-12-29): Parts A, B and C. A cost change, not a port.
> **Repos:** kn-dev (`kn-core/`, `kn-sdk-rust/crates/kn-outbox`) · **Extractor session:** none ·
> **Implementer session:** the session that wrote this spec.
> **Reference:** none. Part A changes `core-metadata/src/store.rs`, `core-metadata/src/pipeline.rs`
> and `core-authz/`, security paths (`.github/security-paths.yaml`): the PR waits for Craig's review.

## 1. Scope

Inventory rows: none. Creating a tenant installs the core package into it (spec p1/03 → Loader
contract). Today that copies every package row into the tenant, one row at a time, and each row
costs a store write, a provenance row, a history version and an event.

The core package holds 3,317 records. The largest types:

| Type | Records | Raw SQL that names the table |
|---|---|---|
| `ui-messages` | 2,059 | 3 production readers |
| `event-types` | 270 | yes |
| `components` | 226 | yes |
| `ui-routes` | 164 | yes |
| `currencies` | 159 | yes |
| `ui-views` | 145 | yes |
| the other 19 types | 294 | mostly (`permissions` and `profiles` in many places) |

Definition rows (`collections`, `fields`) come on top of these.

Measured before the change (`tenancy::it::provision_cost`, a local Postgres on a loaded laptop): one
tenant takes **29,985 statements** and about **18–19 seconds** once warm.

| Statement | Runs |
|---|---|
| events into `outbox` | 5,512 |
| `record_version` inserts | 5,508 |
| lookups of a collection's row id | 5,508 |
| `package_resource` inserts | 3,473 |
| `ui_message` inserts (the distribution modules' included) | 2,212 |
| `authz_revision` updates, and reads | 2,187 each |
| `field` inserts | 1,912 |

After Parts A and B, on the same machine: **203 statements** and about **0.95 seconds**. With Part C:
**200 statements**, about **0.53 seconds**, and 5 tenant events instead of 5,512.

The slice has three parts:

- **Part A.** A tenant holds no copy of a package row it never changed. This spec turns it on for
  `ui-messages`.
- **Part B.** The rows a tenant still gets are written in batches.
- **Part C.** Creating a tenant emits no event per installed row.

## 2. Behavior to keep

| # | Rule | Source |
|---|---|---|
| R1 | The install and the tenant's creation are one transaction: a failure leaves nothing. | p1/03 → Loader contract; p1/06 |
| R2 | Every read of a tenant's `ui-messages` (record routes, list filters, sorts, counts and pages, the catalog, sign-in copy, config items, export, plan) answers the same rows and content as with copies. | p2/41 → Copy; p2/08 |
| R3 | A tenant edits, deletes and resets a packaged row as before, with the same checks, permissions and errors. | p2/41; p5/02 |
| R4 | An upgrade updates a row the tenant left alone, keeps an edited row, never re-creates a deleted one, and records a tenant's own row of the same key as `ADOPTED`. | p1/03 → Provenance contract |
| R5 | A tenant sees only its own rows and the package's. No tenant's edit reaches another tenant. | root rule 4 |
| R6 | A second row with the natural key of a packaged row answers `409` at the key. | p1/03 |
| R7 | Each installed row has the content, provenance hash and first version (`field_ids` included) it has today, except the rows Part A leaves out. | p1/03 C4 |
| R8 | Every event goes through the outbox, in the write's transaction, in the order of the writes. | p1/05 |

## 3. Deliberate changes

### Part A: a row the tenant never changed stays in the package

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| A1 | A collection may declare `packageRows: "shared"`. `ui-messages` does. The core package and the distribution modules' packages then write its records once, to the platform table `ui_message_packaged`, in `migrate`. A module installed by one tenant still writes that tenant's rows. | no | One copy per platform, not per tenant |
| A2 | The view `ui_message_live` (`security_invoker`) is the tenant's rows, and each packaged row of a package the tenant has installed that is **untouched**: no `package_resource` row for its package, type and natural key, and no tenant row of that key. Reads use the view, writes use the table. | no | One definition of the fallback, in one place |
| A3 | "Untouched" is stored as the absence of provenance, so nothing is written for it. A provenance row with no tenant row still means the tenant deleted it. | no | R4's rule needs no new state |
| A4 | An untouched row's `id` is `packaged_id(collection, key)`, the same in every tenant. `ui_message`'s primary key becomes `(tenant_id, id)`. | the id of an unedited message changes once | The id must survive the first edit |
| A5 | The first update or delete of an untouched row first copies it into the tenant in the same transaction: the row, its provenance (`CREATED`, the packaged hash) and version 1 (`CREATED`, `SYSTEM`). The write then runs as it does today. Two concurrent first edits serialize on the provenance row's unique key. | no | The pipeline's locks, hooks and history stay as they are |
| A6 | An untouched row has no history: `_history` is empty until the first edit. | yes: one version fewer | There was no write |
| A7 | A config read gives an untouched row the provenance it would have had: its package, `CREATED`, not modified. | no | R2 |
| A8 | The loader leaves an untouched row alone. It removes a tenant's copy, its provenance and its versions when the copy is `CREATED`, unmodified, and every version of it was written by the platform (`SYSTEM`). Edited rows (also one edited and put back) and adopted rows stay. | the ids, as A4 | Moves existing tenants in the same release |
| A9 | A package update of an untouched row emits no `ConfigChanged`. The manifest's `messagesVersion` hashes the catalog, so an open shell picks it up at its next manifest check. | a message update may show up to `ui.manifest.recheck-seconds` later | p2/41 R9 and R11 already allow this for a SQL edit |
| A10 | An untouched message the package no longer ships disappears with that release. Before, the tenant kept its copy as an orphan. An edited one still stays. | yes, for a key nothing reads any more | There is no copy to keep |
| A11 | A tenant that deleted a packaged message and then created its own under the same key gets the packaged text back when it deletes its own. Before, that happened at the next package release. | yes | The create already gives up the deletion's record (p2/31 R42) |

This amends p1/03 C26 for a collection that declares `packageRows: "shared"`: its unedited rows are
shared. There is still no system tenant, and no tenant writes a shared row.

The other types keep their copies. Their tables are read by raw SQL in more places, and some are
targets of foreign keys. Each can move later by declaring the attribute, adding its table and view,
and moving its raw readers.

### Part B: batched writes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| B1 | The install uses the collection row ids its definitions step already has. It looks none up per version. | no | One lookup per row today |
| B2 | Definition rows, package records and their provenance are inserted with multi-row statements, at most 1,000 rows each. | no | |
| B3 | A created row's version is written as version 1, in batches, with no `MAX(version_number)`. An updated row still reads it. | no | A new row has a new id, so it has no earlier version |
| B4 | The install's events are enqueued in batches, in write order, and the authorization revision advances once per install. | no | R8 |

### Part C: a new tenant's install emits no event per row

Craig approved this on 2026-12-29 (§5 Q1). It amends p1/03's Loader contract, step 4, and p1/05 C25.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The install in the transaction that creates the tenant emits no `ConfigChanged` per row. Its history versions stay. | no | No process holds a row of a tenant that did not exist |
| C2 | Two events still announce the tenant: `tenants` (its create) and one `authz-generations`. The rows provisioning writes itself, such as the first admin, keep theirs. | no | Each process loads the tenant on these |
| C3 | An install into a tenant that already has a package emits every row's event, as before. The path without events refuses such a tenant. | no | Processes hold its rows |

## 4. Not ported

Nothing.

## 5. Open questions

For Craig.

- **Q1. May a new tenant's install stop emitting one `ConfigChanged` per row?** **Yes** (Craig,
  2026-12-29): Part C. No
  consumer in kn-core, kn-edge, kn-identity, kn-mcp, kn-notify, kn-files or kn-observability needs
  them for a tenant created in the same transaction (from reading the code, not from a test).
  Two events must stay: the `tenants` event and the one `authz-generations` event. An upgrade of
  an existing tenant must keep its row events, with real ids and parents.
  `kn.config.reload` is not a substitute: several handlers rebuild every tenant on it.
  *Recommendation:* yes, for a tenant created in the same transaction only. It amends p1/03 C4 and
  C16 and p1/05 C25 and C27.
- **Q2. Which type moves to shared rows next?** *Recommendation:* decide after Part A has run on
  staging.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, B1–B4 | `tenancy::it::provision_cost::a_new_tenant_takes_a_bounded_number_of_statements` | kn-core DB test |
| R7 | `tenancy::it::provision_cost::installed_rows_history_and_provenance_are_unchanged` | kn-core DB test |
| R8, B4 | `kn_outbox::it::a_batch_keeps_its_order` | kn-outbox DB test |
| R2, A2, A7 | `authz_it::shared_package_rows::reads_answer_the_packaged_row` | kn-core DB test |
| R3, A4–A6 | `authz_it::shared_package_rows::the_first_edit_copies_the_row_once` ; `…::a_deleted_packaged_row_stays_deleted` ; `…::a_reset_restores_the_packaged_text` | kn-core DB test |
| A5 | `authz_it::shared_package_rows::two_first_edits_serialize` | kn-core DB test |
| R4, A8, A9 | `authz_it::shared_package_rows::an_upgrade_follows_the_provenance_rule` ; `…::an_unedited_copy_is_removed_once` | kn-core DB test |
| R5, A1 | `authz_it::shared_package_rows::the_first_edit_copies_the_row_once` ; `…::tenants_only_read_the_shared_rows` | kn-core DB test |
| C1–C3 | `tenancy::it::provision_cost::a_new_tenant_emits_no_event_per_row` ; `authz_it::lifecycle_builds::a_new_tenant_is_served_from_its_two_events` | kn-core DB test |
| R6 | `authz_it::shared_package_rows::a_packaged_key_is_taken` | kn-core DB test |
| A1, A3 | `authz_it::shared_package_rows::{reads_answer_the_packaged_row, a_refused_first_edit_copies_nothing}` | kn-core DB test |

## 7. Contracts touched

`kn-protocol` `schemas/metadata/package.v1` (generated): the collection attribute `packageRows`.

## 8. Docs to update

`kn-core/CLAUDE.md` (the loader, the cost of a tenant in a test), `kn-core/docs/metadata-package.md`
(provenance of a shared row), `kn-sdk-rust/CLAUDE.md` (`kn-outbox`'s batch enqueue), p1/03 (C26),
p2/41 (Direct database updates), `kn-core/docs/schema.md`, `kn-core/docs/runbooks/admin-recovery.md`,
this status line.
