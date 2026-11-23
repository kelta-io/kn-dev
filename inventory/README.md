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
| `gen/extract_acceptance.py` | reads each `../acceptance/<suite>/README.md`'s `## Inventory rows` table (`Test`, `Inventory rows`, optional `Tags`) into `sources/acceptance-tests.json` (`kn-dev:acceptance/<suite>/<test>` ids with their tags; see Acceptance suites); `--sync-features` adds them to rows' `tests` | generated |
| `sources/reference-tests.json` | the `kn-acc:<suite>/<test>` ids of kn-acceptance's retired reference suites of today's Kelta, read at kn-acceptance `fad5533` (`_meta_reference.json`) | frozen, never regenerated |
| `gen/parity.py` | the parity report of a phase gate: `../reports/p1-parity.md` from `features.yaml`, the frozen Phase 1 row mapping `../reports/p1-acceptance-tests.json`, `../reports/p1-gate.json` and the Phase 1 specs' §3 tables (see Parity report); `--phase n` for a later phase, per gate group from Phase 6; `--check` compares instead of writing | generated, never hand-edited output |
| `gen/test_parity.py` | `parity.py`'s tests (`python3 -m unittest discover -s inventory/gen -p 'test_*.py'`) | — |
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
  status: complete                  # from the reference status.md: complete | partial | stub | planned
  owns:                             # source item ids or glob patterns this feature owns; `!pattern` excludes
    - "endpoint:worker:* /api/list-views*"
    - "system-collection:list-views"
    - "ui-route:*/list-views*"
  usage: { requests30d: null, tenantsUsing: null, rowCount: null }   # aggregate only, no tenant identifiers
  docs: [".claude/docs/specs/_archive/…"]
  tests:                            # e2e/harness/golden/reference/acceptance tests of this feature
    - "e2e:list-views.spec.ts › …"
    - "kn-acc:api/tests/endpoints/list-views.spec.ts"   # a retired reference suite's test of today's Kelta
    - "kn-dev:acceptance/api/tests/list-views.spec.ts"   # an acceptance suite's test (Kelta Next)
  notes: |
    planned: slice p2/04 — the slice whose spec brings this row's tests
    planned: ui/ — a reference test of today's Kelta (informational)
    deferred: `include` on a list — Phase 2 (spec p1/08 C33)
```

**Notes lines.** `finding:` (collected into REPORT.md), `untestable: <why>`, `planned: …` (rule
3, below) and `deferred: <what> — <Phase n | slice pn/m> (<spec ref>)`: a part of the row that a
later phase or slice builds, from the spec that defers it. `deferred:` lines are report-only: the
parity report lists them under their row, and `check.py` warns on another form.

**No contract rows.** Until 2026-11-02 a row could be `contract: true` (outside code depended on
it, and `@contract` tests ran it on both stacks). Kelta Next keeps no compatibility with today's
Kelta (CLAUDE.md rule 2, spec ops/acceptance-in-kn-dev), so the field and its tests are gone: every
`port`/`change` row gets its Kelta Next tests from the slice spec that builds it. Telehealth and
LiveKit are not in the core (2026-10-31): every telehealth row targets `kn-telehealth` and owns its
own quotas, properties, audit events, NATS subjects and UI registry entries. Cutover is a
per-tenant migration gate, so a `later` row a tenant uses holds back only that tenant.

## Check rules

1. Every source item of an owned kind is owned by exactly one row (an unowned endpoint, route,
   table or system collection fails the check; a doubly-owned one warns).
2. Every row has a `decision`; `drop`, `later` and `change` rows have a `why`.
3. Every `port` / `change` row has a plan for its Kelta Next tests, or a `notes` line
   `untestable: <why>` saying why it cannot be tested black-box:
   a slice: a phase README's slice table (`specs/<phase>/README.md`, the "Inventory rows"
   column) or a slice spec's `Inventory rows:` line names it, or a `notes` line
   `planned: slice <phase>/<n>` does. A phase whose README lists no slices yet takes
   `planned: slice <phase>`.
4. `usage` holds aggregate counts only. Never a tenant id, slug, hostname or email.
5. Every row carries Craig's decision: `decisionSource: reviewed`.

| Mode | Rule 3 gap | Rule 5 gap | Use |
|---|---|---|---|
| `check.py` | warning | — | drafting |
| `check.py --reviewed` | error | error | inventory decided |

An acceptance suite table that names an unknown row is an error. A row the table names that does not
list the test under `tests` is a warning; `extract_acceptance.py --sync-features` fixes it. A
slice that names an unknown row is an error; a slice that names a `drop` or `later` row is a
warning.

## Acceptance suites

`extract_acceptance.py` reads the `## Inventory rows` table of every `acceptance/<suite>/README.md`
in this checkout (spec ops/acceptance-in-kn-dev):

| Source | Test id | What it tests |
|---|---|---|
| `acceptance/<suite>/README.md` (`sources/acceptance-tests.json`) | `kn-dev:acceptance/<suite>/<test>` | Kelta Next only: a slice's black-box tests, written from its spec |
| `sources/reference-tests.json` (frozen) | `kn-acc:<suite>/<test>` | today's Kelta: kn-acceptance's reference suites, retired with compatibility (Guiding rule 1) and readable in that repo's history |

`<test>` is the table's test cell: a spec path relative to the suite folder, optionally followed
by ` › <describe> › <title>`. An acceptance test never counts as reference coverage of today's
Kelta; the report counts the rows that list one on their own line. Rule 3 for those rows is met
by the slice that names them, as for any other row. A README below a suite folder is not read.

## Regenerate

Read the reference from a fresh clone or a git worktree of kelta `main` (never edit a shared
checkout); the extractors take the SHA from `git rev-parse HEAD`, or from a `.ref-sha` file in a
plain snapshot.

```bash
python3 inventory/gen/extract_backend.py  --ref <kelta checkout> --out inventory/sources/
python3 inventory/gen/extract_frontend.py --ref <kelta checkout> --out inventory/sources/
python3 inventory/gen/extract_acceptance.py --sync-features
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

## Parity report

`parity.py --phase n` reports every inventory row through phase n and visible changes from all
specs through that phase. It reads that phase's frozen `reports/p<n>-acceptance-tests.json`,
`p<n>-acceptance-meta.json` and `p<n>-gate.json`, and writes `p<n>-parity.md`. Later phases require
the exact kn-dev acceptance commit and mapping; missing inputs never fall back to Phase 1.
The default remains phase 1, with its historical report byte-stable. CI checks every committed
phase gate/report and rejects an orphan report. Its errors name the selected phase (parity v3,
spec p3/16 C7: Phase 3 reads and writes only its own `p3-*` files). Phase 2's passing report is
`reports/p2-parity.md` (gate 42879191033, 2026-11-11; spec p2/39 → 9. The gate result). Phase 3
has no report: Craig closed it on 2026-11-12 without a passing gate run, and its rows turn green
with Phase 4's report (spec p3/16 §9).

**Parity v6** (`--phase 6`, spec p6/11 C13, C14) is not cumulative, as Phase 6's list is not: it
reports the `target.phase: 6` rows and the visible changes of `specs/p6/` only, and links
`reports/p5-parity.md` for the rows through Phase 5. Its inputs are `acceptance/gate/p6.yaml`,
every committed `reports/p6-<group>-gate.json` (one per gate group, `verdict.mjs merge --group`),
and the mapping `reports/p6-acceptance-tests.json` / `p6-acceptance-meta.json`, frozen again at
each group's exit (not needed before the first). A group report whose hash is not its group's
current hash (`acceptance/gate/lib/list.mjs` `groupHash`: the list's `phase` and `env`, the group,
its entries without `timeout`, the exclusions that touch them) is stale: bad input, naming the
group. A row's groups are those whose entries run its mapped tests: a reported group's gate cases
(`case.suite` among its entries), or, for a group without a report, its slices' `Inventory rows`
in `specs/p6/`. A row is **pending** (with the group's name) while one of its groups has no passed
report, red when an exited group's case did not pass, green when every group exited green.

- `--exit-groups` (CI) checks each committed group's exit: its report passed, its `needs` passed at
  their current hashes, and Q1 (Craig, 2026-11-23): a committed passed `reports/p5-gate.json` on the
  same platform, `scripts/distribution.py` `platform_hash(data, root, 5)` of both results'
  `distribution.yaml`, each found in git history by the sha256 the result records (the same
  `platform.commit` and digest of every image the Phase 5 stack runs). No row of an exited group
  may be red.
- `--exit` also closes Phase 6: every group exited, and no Phase 6 row is pending, red or untested.

```bash
python3 inventory/gen/parity.py --phase 6                       # writes reports/p6-parity.md
python3 inventory/gen/parity.py --phase 6 --check --exit-groups # what CI runs once a group exited
python3 inventory/gen/parity.py --phase 6 --check --exit        # Phase 6 closes
```

A phase ends with a parity report (spec p1/12 → Parity report v1), committed with the gate result
it reads: `reports/p1-gate.json` (`acceptance/gate/verdict.mjs merge` of the gate runs, from the
gate workflow's `p1-gate-<run id>-<attempt>` artifact), the row mapping of the gate's commit, and
`reports/p1-parity.md`, generated. Phase 1's mapping is frozen as
`reports/p1-acceptance-tests.json` and `reports/p1-acceptance-meta.json` (`extract_acceptance.py`'s
output at kn-acceptance `80171bb`, the commit the Phase 1 gate ran; spec ops/acceptance-in-kn-dev D7):

```bash
python3 inventory/gen/parity.py                 # writes reports/p1-parity.md
python3 inventory/gen/parity.py --check --exit  # what CI runs
```

It holds the run (distribution, commits, workflow runs, run verdicts, image digests), the cases
per suite, topology and run with the exclusions, one state per topology for each Phase 1 row, the
`deferred:` lines, and every §3 row of a Phase 1 spec whose "Visible to a client?" cell starts
with "yes". A gate case maps to a row when the `## Inventory rows` table of its suite README names
the row and the case's file (every case of it) or its file and title path. A row is **green** when
gate cases map to it and every one passed in each run, **red** when one did not (or is missing
from a run), **untestable** when none maps to it and an `untestable:` note says why, and
**untested** otherwise.

CI (`.github/workflows/parity.yml`, job `parity`) runs `parity.py`'s tests and, for every committed
`reports/p<n>-gate.json`, `parity.py --phase n --check --exit`: it fails when the report differs from
what `parity.py` generates (a hand edit), when the gate did not pass, when the row mapping is not
from the commit whose tests the gate ran (the result's `commits.knAcceptance` in the Phase 1
record, else `commits.knDev`), or when any row through the selected phase is red or untested.
Without a gate result, its `reports/p<n>-parity.md` must not exist. A phase with group reports
(`reports/p<n>-<group>-gate.json`, phase 6 on) runs `--check --exit-groups` instead, and has no
`reports/p<n>-gate.json`; its parity report likewise needs at least one group report. The job
checks out the full history, which Q1's lookup of each `distribution.yaml` reads.
