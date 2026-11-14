# Acceptance suites

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Acceptance suites (`acceptance/`)

The black-box tests of Kelta Next (spec `specs/ops/acceptance-in-kn-dev.md`): one folder per
suite (`api`, `auth`, `authz`, `automation`, `config`, `edge`, `identity`, `metadata-contract`, `modules`, `platform`, `platform-modules`,
`ui`, `ui-runtime`), each its own
Playwright package (`package.json`, lockfile, `playwright.config.ts`, `README.md` with the env it
reads and its `## Inventory rows` table), plus `gate/` (the gate list, fixtures, verdict and
runner image; its `README.md` is the gate's manual). Every case runs on Kelta Next only; there is
no `@contract` tag and no reference stack (Guiding rule 1). A case of a later phase's slice
declares it with `forSlice('p2/05')` from its suite's `support/slices.ts`.

- A slice's black-box tests land in the slice's PR (or one right before it), with the suite
  README's inventory table and the gate list's `cases:` count: `node acceptance/gate/verdict.mjs
  counts` (with each gate suite `npm ci`-installed) prints the right numbers from `playwright test
  --list`. Rebase before you push: a parallel PR may have changed a count.
- `python3 inventory/gen/extract_acceptance.py --sync-features` reads the README tables into
  `inventory/sources/acceptance-tests.json` (ids `kn-dev:acceptance/<suite>/<test>`) and adds them
  to the rows' `tests`. kn-acceptance's retired reference suites are frozen in
  `inventory/sources/reference-tests.json` (`kn-acc:` ids).
- The `acceptance` workflow runs the gate tooling's tests, `verdict.mjs validate`, `verdict.mjs
  counts` (every Playwright entry's `cases:` in the gate list equals `playwright test --list` with
  `KN_PHASE=1`, `KN_SLICES` unset and the entry's grep) and `tsc --noEmit` in every suite on each
  change under `acceptance/`. Its `acceptance / Quality Gate` runs on every pull request (it passes
  when nothing under `acceptance/` changed) and is a required check beside `ci / Quality Gate`, so
  a drifted count cannot merge. The suites themselves run against a stack: locally on the test
  stack ([`stacks.md`](stacks.md)), or in the gate.
