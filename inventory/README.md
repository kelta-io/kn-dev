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
| `gen/bootstrap_features.py` | one-time script that drafted the first `features.yaml`; kept for provenance, never re-run | — |

## Row schema (`features.yaml`)

```yaml
- id: records.list-views            # stable, area-prefixed
  name: Saved list views
  area: records                     # see areas below
  decision: port                    # port | change | drop | later
  why: ""                           # required for drop / later / change
  target: { repo: kn-core, phase: 2 }
  status: complete                  # from the reference status.md: complete | partial | stub | planned
  owns:                             # source item ids or glob patterns this feature owns
    - "endpoint:worker:* /api/list-views*"
    - "system-collection:list-views"
    - "ui-route:*/list-views*"
  usage: { requests30d: null, tenantsUsing: null }   # aggregate only, no tenant identifiers
  docs: [".claude/docs/specs/_archive/…"]
  tests:                            # acceptance coverage, by e2e/harness test id or kn-acceptance id
    - "e2e:list-views.spec.ts › …"
  notes: ""
```

## Check rules

1. Every source item of an owned kind is owned by exactly one row (an unowned endpoint, route,
   table or system collection fails the check; a doubly-owned one warns).
2. Every row has a `decision`; `drop`, `later` and `change` rows have a `why`.
3. Every `port` / `change` row has at least one test, or a `notes` line saying why it cannot be
   tested black-box.
4. `usage` holds aggregate counts only. Never a tenant id, slug, hostname or email.

## Regenerate

```bash
python3 inventory/gen/extract_backend.py  --ref <kelta checkout> --out inventory/sources/
python3 inventory/gen/extract_frontend.py --ref <kelta checkout> --out inventory/sources/
python3 inventory/gen/check.py
# usage: save the Mimir result of
#   sum by (job, method, uri) (increase(http_server_requests_count[30d]))
# to a file, then
python3 inventory/gen/usage.py --mimir-json <file>
```

The reference SHA each run used is recorded in `sources/_meta_*.json`.
