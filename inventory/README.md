# Feature inventory

The index of everything today's Kelta does, and the definition of done for Kelta Next: the
parity report counts green inventory rows, not only passing tests. Background:
`ROADMAP.md` → Specification approach.

## Conflict-free row ownership

`features.yaml` is the legacy inventory. New features live in `rows/<feature-id>.yaml` as a single YAML mapping with the same schema. For an existing row, run `python3 inventory/gen/feature_rows.py <feature-id>` from current main to copy the complete row into its own file, then edit that file. The row file supersedes the matching legacy row. The parity generator, acceptance synchronizer, and project catalog use the merged view. Do not edit the legacy row after promotion. Existing duplicate legacy IDs are retained until their owners reconcile them; they cannot be promoted ambiguously. Changes to distinct features now use distinct files. Coordinate changes to the same feature ID. A worktree rebasing across a promotion should move its legacy edits into the promoted file.

## Layout

| Path | What | Written by |
|---|---|---|
| `features.yaml` | the legacy inventory: one row per feature, owning source items of today's Kelta by id or pattern | curated |
| `gen/extract_acceptance.py` | reads each `../acceptance/<suite>/README.md`'s `## Inventory rows` table (`Test`, `Inventory rows`, optional `Tags`) into `sources/acceptance-tests.json` (`kn-dev:acceptance/<suite>/<test>` ids with their tags; see Acceptance suites); `--sync-features` adds them to owned row files' `tests` | generated |
| `gen/parity.py` | the parity report of a phase gate: `../reports/p1-parity.md` from `features.yaml`, the frozen Phase 1 row mapping `../reports/p1-acceptance-tests.json`, `../reports/p1-gate.json` and the Phase 1 specs' §3 tables (see Parity report); `--phase n` for a later phase, per gate group from Phase 6; `--check` compares instead of writing | generated, never hand-edited output |
| `gen/isolation.py` | the org-tree isolation report (spec p9/14 C11, R32–R37): `generate` writes `../reports/org-tree-isolation.md` from `../reports/p9-gate.json`, `generate --release <version>` writes `../reports/releases/<version>/org-tree-isolation.md` from that folder's `p9-gate.json`; `--check` regenerates every committed one; `lint --listing <file>…` checks the claims catalog `../acceptance/org-tree/isolation.yaml` (see Isolation report) | generated, never hand-edited output |
| `gen/test_isolation.py` | `isolation.py`'s tests | — |
| `gen/official_execution.py` | stdlib-only verification of a gate run's official execution receipt (Phase 2+), used by `acceptance/gate` | — |
| `gen/test_parity.py` | `parity.py`'s tests (`python3 -m unittest discover -s inventory/gen -p 'test_*.py'`) | — |

**Retired 2026-12-08.** The lists extracted from today's Kelta (`sources/<kind>.json`: its
endpoints, collections, properties, tables, UI routes, tests), its production usage aggregates
(`usage/`, and each row's `usage`), the extractors, `check.py` and its `REPORT.md` were taken out
of the tree before the repository went public: they describe a private codebase and its
production. They stay in history at [`50de55f98`](https://github.com/kelta-io/kn-dev/tree/50de55f98e807901284f59a1371b0b34274abd72/inventory).
A row's `owns` patterns and `kn-acc:`/`e2e:` test ids still name those items, as history.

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

**Notes lines.** `finding:` (a finding about today's Kelta, history), `untestable: <why>`,
`planned: …` (rule 2, below) and `deferred: <what> — <Phase n | slice pn/m> (<spec ref>)`: a part
of the row that a later phase or slice builds, from the spec that defers it. `deferred:` lines are
report-only: the parity report lists them under their row.

**No contract rows.** Until 2026-11-02 a row could be `contract: true` (outside code depended on
it, and `@contract` tests ran it on both stacks). Kelta Next keeps no compatibility with today's
Kelta (CLAUDE.md rule 2, spec ops/acceptance-in-kn-dev), so the field and its tests are gone: every
`port`/`change` row gets its Kelta Next tests from the slice spec that builds it. Telehealth and
LiveKit are not in the core (2026-10-31): every telehealth row targets `kn-telehealth` and owns its
own quotas, properties, audit events, NATS subjects and UI registry entries. Cutover is a
per-tenant migration gate, so a `later` row a tenant uses holds back only that tenant.

## Row rules

1. Every row has a `decision`; `drop`, `later` and `change` rows have a `why`.
2. Every `port` / `change` row has a plan for its Kelta Next tests, or a `notes` line
   `untestable: <why>` saying why it cannot be tested black-box: a phase README's slice table
   (`specs/<phase>/README.md`, the "Inventory rows" column) or a slice spec's `Inventory rows:`
   line names it, or a `notes` line `planned: slice <phase>/<n>` does.
3. Every row carries Craig's decision: `decisionSource: reviewed`.
4. Nothing tenant-specific: never a tenant id, slug, hostname or email.

A row an acceptance suite's table names but that does not list the test under `tests` is fixed by
`extract_acceptance.py --sync-features`.

## Acceptance suites

`extract_acceptance.py` reads the `## Inventory rows` table of every `acceptance/<suite>/README.md`
in this checkout (spec ops/acceptance-in-kn-dev):

| Source | Test id | What it tests |
|---|---|---|
| `acceptance/<suite>/README.md` (`sources/acceptance-tests.json`) | `kn-dev:acceptance/<suite>/<test>` | Kelta Next only: a slice's black-box tests, written from its spec |
| a row's `tests` (history) | `kn-acc:<suite>/<test>` | today's Kelta: kn-acceptance's reference suites, retired with compatibility (Guiding rule 1) |

`<test>` is the table's test cell: a spec path relative to the suite folder, optionally followed
by ` › <describe> › <title>`. An acceptance test never counts as reference coverage of today's
Kelta; the report counts the rows that list one on their own line. Rule 3 for those rows is met
by the slice that names them, as for any other row. A README below a suite folder is not read.

## Regenerate

```bash
python3 inventory/gen/extract_acceptance.py --sync-features
```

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

The explicit earlier-phase rows in `specs/p6/phase5-coverage.json` (spec p6/11 C15) use the
passing Phase 5 pair matching the newest committed Phase 6 group’s platform hash when no Phase 6
group covers the row. The generator reads the mapping from the exact Phase 5 tests commit and
checks its list and sealed pairs. The report links that proof; no required Phase 6 case is displaced.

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

**Phase 5 evidence per platform hash** (spec p9/14 C18). A Phase 5 pass is `reports/p5-gate.json`
or, for a later platform's pass beside it, `reports/p5-gate-<the first 12 hex of its phase-5
platform hash>.json` (a name that is not its own hash is bad input). Each exit that needs Phase 5,
a Phase 6 group's and Phase 9's, finds the committed passing report of its own phase-5 platform
hash, so the two never compete for one file. CI's orphan check accepts only that one suffixed form.

**Parity v9** (`--phase 9`, spec p9/14 R10, C12) is not cumulative and not grouped: Phase 9's list
is one list. It reports the 12 `target.phase: 9` rows and the visible changes of `specs/p9/` only,
links `reports/p5-parity.md` for the rows through Phase 5, and reads `reports/p9-gate.json` (a
group result is bad input) with the mapping `reports/p9-acceptance-tests.json` /
`p9-acceptance-meta.json`, frozen at the exit. It reads `acceptance/gate/p9.yaml` as the evidence's
tests commit holds it (`git show <commits.knDev>:…`), never the working tree's, and refuses runs of
a list of another hash, so a later count change does not invalidate the exit. It never reads
`reports/releases/`. `--exit` also needs a committed passing Phase 5 report of the same phase-5
platform hash (R4); `--exit-groups` is refused.

```bash
python3 inventory/gen/parity.py --phase 9                       # writes reports/p9-parity.md
python3 inventory/gen/parity.py --phase 9 --check --exit        # Phase 9 exits
```

## Isolation report

`isolation.py` (spec p9/14 C11) turns Phase 9's gate evidence into `reports/org-tree-isolation.md`,
the report a customer reads: what is isolated, the escalation attempts, sessions, how, and what is
not claimed, each claim with the cases that prove it on both topologies. The claims are data, the
catalog `acceptance/org-tree/isolation.yaml` with its schema `isolation.schema.json` (C10): a new
surface is a new list item and claim, not code.

- **`lint --listing <file>…`** (R33, the `acceptance` workflow's `isolation claims` job): the working
  catalog against its schema and closed lists (every surface, attempt and session item has one
  claim; a surface claim has a `sibling-blind` and an `ancestor-sees` case, or `rootOnly` and a
  `refused` case), every case id against the `playwright test --list --reporter=json` listing at
  `KN_PHASE=9` and against `acceptance/gate/p9.yaml` (an entry selects it and no exclusion drops
  it), and every `reach`, `self` or `subtree-admin` operation of
  `kn-protocol/generated/tree-operations.json` named by a claim or a `notClaimed` entry.
- **`generate [--release <version>]`** (R34, R35) refuses a result that is not a passed, ungrouped
  Phase 9 gate. It reads the list, the catalog and its schema at the evidence's tests commit and
  `tree-operations.json` at its platform commit (found from the result's `distribution.sha256`),
  refuses the operations file when the two commits' copies differ, and refuses a list hash other
  than the bound runs'. Every claim's case must be a passed gate case of each bound run (the pair
  `gate_runs` binds, not a failed attempt of the same workflow run). The report names no id, host or
  email of the run: only case ids, outcomes, commits and the workflow runs. The same inputs give
  the same bytes.
- **`--check`** (R36, the `parity` workflow) regenerates the exit's report and every
  `reports/releases/<version>/` report from its own committed `p9-gate.json`, and fails on a
  difference, a report without its evidence or evidence without its report. A catalog edit after a
  run leaves it green: each report reads the catalog at its own tests commit.
- **Releases** (R37): from Phase 9's exit on, `release.yml` needs a passing Phase 9 pair on the
  release commit and commits its result and report under `reports/releases/<version>/`. The exit's
  files do not change.

```bash
python3 inventory/gen/isolation.py lint --listing org-tree-list.json   # the catalog
python3 inventory/gen/isolation.py generate                            # reports/org-tree-isolation.md
python3 inventory/gen/isolation.py --check                             # what CI runs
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
