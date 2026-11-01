# Feature inventory

The index of everything today's Kelta does, and the definition of done for Kelta Next: the
parity report counts green inventory rows, not only passing tests. Background:
`ROADMAP.md` → Specification approach.

## Layout

| Path | What | Written by |
|---|---|---|
| `gen/extract_backend.py` | extracts backend lists (endpoints, system collections, flow handlers, jobs, NATS subjects, properties, tables, error codes, MCP tools, catalogs) | generated, never hand-edited output |
| `gen/extract_frontend.py` | extracts UI routes, setup entries, UI registries, i18n, e2e tests, harness tests, router goldens, CLI commands, SDK exports, status rows, docs, test ids | generated |
| `gen/check.py` | joins `features.yaml` with `sources/` and `../specs/`, and reports unowned items, rows without a decision, rows without a test plan | — |
| `sources/<kind>.json` | one JSON array per kind; every item has a stable `id` | the extractors |
| `features.yaml` | the inventory: one row per feature, owning source items by id or pattern | curated |
| `gen/usage.py` | fills `usage.requests30d` from production request counts (Mimir, aggregate per endpoint template) and writes `usage/` | generated |
| `gen/rowcounts.py` | fills `usage.rowCount` and `usage.tenantsUsing` from production table counts (aggregate per table) and writes `usage/rowcounts.json` | generated |
| `gen/extract_acceptance.py` | reads each kn-acceptance suite README's `## Inventory rows` table (`Test`, `Inventory rows`, optional `Tags`) into `sources/acceptance-tests.json` (`kn-acc:<suite>/<test>` ids with their tags; see Acceptance suites); `--sync-features` adds them to rows' `tests` | generated |
| `gen/bootstrap_features.py` | one-time script that drafted the first `features.yaml`; kept for provenance, never re-run | — |

## Row schema (`features.yaml`)

```yaml
- id: records.list-views            # stable, area-prefixed
  name: Saved list views
  area: records                     # see areas below
  decision: port                    # port | change | drop | later
  decisionSource: reviewed          # draft (machine-proposed) | reviewed (Craig decided)
  why: ""                           # required for drop / later / change
  target: { repo: kn-core, phase: 2 }   # phase may be null on a later row (built when a tenant needs it)
  contract: true                    # optional: outside code depends on it; only @contract tests gate it
  status: complete                  # from the reference status.md: complete | partial | stub | planned
  owns:                             # source item ids or glob patterns this feature owns; `!pattern` excludes
    - "endpoint:worker:* /api/list-views*"
    - "system-collection:list-views"
    - "ui-route:*/list-views*"
  usage: { requests30d: null, tenantsUsing: null, rowCount: null }   # aggregate only, no tenant identifiers
  docs: [".claude/docs/specs/_archive/…"]
  tests:                            # e2e/harness/golden/kn-acceptance tests of this feature
    - "e2e:list-views.spec.ts › …"
    - "kn-acc:api/tests/endpoints/list-views.spec.ts"
    - "kn-acc:kn/api/tests/list-views.spec.ts"   # a Kelta Next suite's test
  notes: |
    planned: api/ @contract — what the contract test will check (contract rows, until the Phase 0 gate)
    planned: slice p2/04 — the slice whose spec brings this row's tests (other rows)
    planned: ui/ — a reference test of today's Kelta (informational)
```

**Contract rows.** A row is `contract: true` when code outside Kelta depends on it and Kelta Next
keeps it unchanged (decided 2026-10-31): JSON:API record CRUD and its query grammar on tenant
collections; OIDC discovery, auth code + PKCE and refresh; PAT auth; magic-link and portal sign-in;
OIDC federation with JIT provisioning; tenant resolution by slug; `/api/me`; realtime
record-change events; pass-through of module routes at `/api/modules/{id}/...`; the inbound
Stripe and SES webhook URLs; and the NATS subject external availability pollers publish to
(`kelta.availability.event.*` and its JSON body). Telehealth and LiveKit are not in the core or the
contract (2026-10-31): every telehealth row targets `kn-telehealth` and owns its own quotas,
properties, audit events, NATS subjects and UI registry entries. Only kn-acceptance tests tagged `@contract` gate both
stacks. Every other test in a top-level kn-acceptance suite describes today's Kelta; Kelta
Next's tests for every other row come with the slice spec that builds it, in a Kelta Next suite
under kn-acceptance `kn/` (see Acceptance suites). Cutover is a
per-tenant migration gate, so a `later` row a tenant uses holds back only that tenant.

## Check rules

1. Every source item of an owned kind is owned by exactly one row (an unowned endpoint, route,
   table or system collection fails the check; a doubly-owned one warns).
2. Every row has a `decision`; `drop`, `later` and `change` rows have a `why`.
3. Every `port` / `change` row has a plan for its Kelta Next tests, or a `notes` line
   `untestable: <why>` saying why it cannot be tested black-box:
   - a `contract: true` row needs a kn-acceptance test tagged `@contract` in its `tests`. Until
     the Phase 0 gate, a `notes` line `planned: <suite>/ @contract — <what>` also counts.
   - any other row needs a slice: a phase README's slice table (`specs/<phase>/README.md`, the
     "Inventory rows" column) or a slice spec's `Inventory rows:` line names it, or a `notes`
     line `planned: slice <phase>/<n>` does. A phase whose README lists no slices yet takes
     `planned: slice <phase>`.
4. `usage` holds aggregate counts only. Never a tenant id, slug, hostname or email.
5. Every row carries Craig's decision: `decisionSource: reviewed`.

| Mode | Rule 3 gap | Rule 5 gap | Use |
|---|---|---|---|
| `check.py` | warning | — | drafting |
| `check.py --reviewed` | error (a planned contract test counts) | error | inventory decided |
| `check.py --strict` | error (a planned contract test does not count) | error | Phase 0 gate |

A kn-acceptance table that names an unknown row is an error. A row the table names that does not
list the test under `tests` is a warning; `extract_acceptance.py --sync-features` fixes it. A
slice that names an unknown row is an error; a slice that names a `drop` or `later` row is a
warning.

## Acceptance suites

`extract_acceptance.py` reads the `## Inventory rows` table of two kinds of kn-acceptance suite
README (ROADMAP → Acceptance):

| README | Suite | Test id | What it tests |
|---|---|---|---|
| `<suite>/README.md` | `api`, `platform`, … | `kn-acc:<suite>/<test>` | today's Kelta (reference suites), plus the `@contract` tests that gate both stacks |
| `kn/<suite>/README.md` | `kn/api`, `kn/platform`, … | `kn-acc:kn/<suite>/<test>` | Kelta Next only: a slice's black-box tests, written from its spec |

`<test>` is the table's test cell: a spec path relative to the suite folder, optionally followed
by ` › <describe> › <title>`. A Kelta Next suite's test is never `@contract` and never counts as
reference coverage of today's Kelta; the report counts the rows that list one on their own line.
Rule 3 for those rows is met by the slice that names them, as for any other non-contract row.
Only `kn/` is read one level deeper; a README anywhere else below a suite folder is not read.

## Regenerate

Read the reference from a fresh clone or a git worktree of kelta `main` (never edit a shared
checkout); the extractors take the SHA from `git rev-parse HEAD`, or from a `.ref-sha` file in a
plain snapshot.

```bash
python3 inventory/gen/extract_backend.py  --ref <kelta checkout> --out inventory/sources/
python3 inventory/gen/extract_frontend.py --ref <kelta checkout> --out inventory/sources/
python3 inventory/gen/extract_acceptance.py --ref <kn-acceptance checkout> --out inventory/sources/ --sync-features
python3 inventory/gen/check.py --reviewed
# usage: save the Mimir result of
#   sum by (job, method, uri) (increase(http_server_requests_count[30d]))
# to a file (Mimir is `svc/mimir:8080` in `observability`; the Prometheus API is under
# /prometheus/api/v1/query), then
python3 inventory/gen/usage.py --mimir-json <file>
# row counts: run the generated read-only SQL as a superuser on the control-plane database
python3 inventory/gen/rowcounts.py --print-sql > counts.sql
psql -d <control-plane db> -At -f counts.sql > counts.json
python3 inventory/gen/rowcounts.py --counts-json counts.json
```

The reference SHA each run used is recorded in `sources/_meta_*.json`.
