# <Phase>.<n> — <slice title>

> **Status:** ⚪ Draft | 🟡 Spec reviewed | 🔵 Building | ✅ Built (<PR link>)
> **Repos:** <kn-…> · **Extractor session:** <link> · **Implementer session:** <link>
> **Reference:** `kelta-io/kelta` at `<sha>` — trust the code at that SHA over any doc.

## 1. Scope

Inventory rows: `<feature-id>`, `<feature-id>`, …

One paragraph: what this slice makes work, and the gate suites it moves.

**Reuses.** One line per resource, screen or job this slice adds: the generic path it uses (system collection, config type,
personal rows, job resource, shared UI core list or form), or why none fits.

## 2. Behavior to keep

Numbered rules. Each is one testable statement about observable behavior, with the reference
code it came from.

| # | Rule | Reference |
|---|---|---|
| R1 | <e.g. `POST /api/collections` with a duplicate name answers `409` `DUPLICATE_COLLECTION`> | `kelta-worker/…/CollectionController.java:120` |
| R2 | … | … |

Cover: invariants, validation and its error codes, limits and clamps, ordering, idempotency,
permissions, tenant isolation, events published, edge cases (empty, max, unicode, concurrent).

## 3. Deliberate changes

Where Kelta Next differs from the reference on purpose (per `ROADMAP.md`): settings instead of
properties, catalog entries instead of enums, Cedar instead of Cerbos, outbox, … Each with the
reason and whether it is visible black-box.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | … | no | … |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| … | … | prod usage, status.md, issue |

A reference bug fixed here instead of kept is a behavior change: list it in §3 as well, and it
goes into the parity report.

## 5. Open questions

For Craig. Each with the extractor's recommendation.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `acceptance/api/tests/records/filter.spec.ts › IN operator` | Kelta Next suite (black-box) |
| R2 | `acceptance/api/tests/collections/create.spec.ts › duplicate name` | Kelta Next suite (black-box) |
| R3 | `core-query::filters::clamps_page_size` | `kn-core` unit test (internal rule) |

Every rule from §2 and every change from §3 appears here. Each test is a Kelta Next suite case
(`acceptance/<suite>/…`, black-box) or a unit test in the repo (internal rule). Every test runs
on Kelta Next only.

## 7. Contracts touched

`kn-protocol` files added or changed (OpenAPI paths, schemas, event types).

## 8. Docs to update

Repo `CLAUDE.md` / `.claude/docs/` files, inventory rows turned green, this status line.
