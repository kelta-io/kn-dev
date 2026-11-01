# Feature inventory

The index of everything today's Kelta does, and the definition of done for Kelta Next: the
parity report counts green inventory rows, not only passing tests. Background:
`ROADMAP.md` → Specification approach.

## Layout

| Path | What | Written by |
|---|---|---|
| `gen/extract_backend.py` | extracts backend lists (endpoints, system collections, flow handlers, jobs, NATS subjects, properties, tables, error codes, MCP tools, catalogs) | generated, never hand-edited output |
| `gen/extract_frontend.py` | extracts UI routes, setup entries, UI registries, i18n, e2e tests, harness tests, router goldens, CLI commands, SDK exports, status rows, docs, test ids | generated |
| `gen/check.py` | joins `features.yaml` with `sources/` and reports unowned items, rows without a decision, rows without tests | — |
| `sources/<kind>.json` | one JSON array per kind; every item has a stable `id` | the extractors |
| `features.yaml` | the inventory: one row per feature, owning source items by id or pattern | curated |
| `gen/usage.py` | fills `usage.requests30d` from production request counts (Mimir, aggregate per endpoint template) and writes `usage/` | generated |
| `gen/rowcounts.py` | fills `usage.rowCount` and `usage.tenantsUsing` from production table counts (aggregate per table) and writes `usage/rowcounts.json` | generated |
| `gen/extract_acceptance.py` | reads each kn-acceptance suite README's `## Inventory rows` table into `sources/acceptance-tests.json` (`kn-acc:<suite>/<test>` ids); `--sync-features` adds them to rows' `tests` | generated |
| `gen/bootstrap_features.py` | one-time script that drafted the first `features.yaml`; kept for provenance, never re-run | — |

## Row schema (`features.yaml`)

```yaml
- id: records.list-views            # stable, area-prefixed
  name: Saved list views
  area: records                     # see areas below
  decision: port                    # port | change | drop | later
  decisionSource: reviewed          # draft (machine-proposed) | reviewed (Craig decided)
  why: ""                           # required for drop / later / change
  target: { repo: kn-core, phase: 2 }
  status: complete                  # from the reference status.md: complete | partial | stub | planned
  owns:                             # source item ids or glob patterns this feature owns
    - "endpoint:worker:* /api/list-views*"
    - "system-collection:list-views"
    - "ui-route:*/list-views*"
  usage: { requests30d: null, tenantsUsing: null, rowCount: null }   # aggregate only, no tenant identifiers
  docs: [".claude/docs/specs/_archive/…"]
  tests:                            # acceptance coverage, by e2e/harness test id or kn-acceptance id
    - "e2e:list-views.spec.ts › …"
    - "kn-acc:api/tests/endpoints/list-views.spec.ts"
  notes: |
    planned: ui/ — what the missing test will check (until the Phase 0 gate)
```

## Check rules

1. Every source item of an owned kind is owned by exactly one row (an unowned endpoint, route,
   table or system collection fails the check; a doubly-owned one warns).
2. Every row has a `decision`; `drop`, `later` and `change` rows have a `why`.
3. Every `port` / `change` row has at least one test, or a `notes` line `untestable: <why>`
   saying why it cannot be tested black-box. Until the Phase 0 gate, a `notes` line
   `planned: <suite>/ — <what>` naming the kn-acceptance suite that will cover it also counts.
4. `usage` holds aggregate counts only. Never a tenant id, slug, hostname or email.
5. Every row carries Craig's decision: `decisionSource: reviewed`.

| Mode | Rule 3 gap | Rule 5 gap | Use |
|---|---|---|---|
| `check.py` | warning | — | drafting |
| `check.py --reviewed` | error (a planned suite counts) | error | inventory decided |
| `check.py --strict` | error (a planned suite does not count) | error | Phase 0 gate |

A kn-acceptance table that names an unknown row is an error. A row the table names that does not
list the test under `tests` is a warning; `extract_acceptance.py --sync-features` fixes it.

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
