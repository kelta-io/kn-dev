# Acceptance suites

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Acceptance suites (`acceptance/`)

The black-box tests of Kelta Next (spec `specs/ops/acceptance-in-kn-dev.md`): one folder per
suite (`api`, `auth`, `authz`, `automation`, `config`, `edge`, `identity`, `metadata-contract`, `modules`, `org-tree`, `platform`,
`platform-modules`, `tenant-modules`, `ui`, `ui-runtime`), each its own
Playwright package (`package.json`, lockfile, `playwright.config.ts`, `README.md` with the env it
reads and its `## Inventory rows` table), plus `gate/` (the gate list, fixtures, verdict and
runner image; its `README.md` is the gate's manual). Every case runs on Kelta Next only; there is
no `@contract` tag and no reference stack (Guiding rule 1). A case of a later phase's slice
declares it with `forSlice('p2/05')` from its suite's `support/slices.ts`. The Phase 5 suites
`auth` and `platform-modules` are gate suites from `acceptance/gate/p5.yaml` (spec p5/23); no
earlier gate list names them. `tenant-modules` (Phase 6, one folder per tenant module:
`kn-alerting/`, `kn-support/`, `kn-campaigns/`) runs each module's cases against the real module
beside the stack; `acceptance/gate/p6.yaml` gates it (entries `kn-alerting`, `kn-support` and
`kn-campaigns`, fixture `kn-tenant-modules`, spec p6/11). `org-tree` (Phase 9) is the gate suite
of `acceptance/gate/p9.yaml` (spec p9/14: nine entries by slice family, fixture `kn-org-tree`,
`wholePhase`, so every `@p9-` case of any folder must be selected once); its claims catalog
`isolation.yaml` is linted against the suite's listing in CI (`inventory/gen/isolation.py lint`), and
its secrets go through `support/run-secrets.ts` into the run's dynamic-secret inventory. `platform-modules`' kn-files cases (`tests/files.spec.ts`,
`forSlice('p6/04')`) run on a Phase 6 test stack, whose store is MinIO, after
`acceptance/gate/fixtures.sh` with `KN_PHASE=6` (`stacks.md` → Phase 6 overlays); they change
platform settings, so run that file alone (`--workers=1`). The p8/07 cases (`auth`'s
`tests/mcp-oauth.spec.ts` and `platform-modules`' `tests/mcp.spec.ts › OAuth`, `forSlice('p8/07')`)
sign in with URL clients whose metadata documents the client document host `client-docs.test`
serves (`compose/overlays/p8.test.yaml`, layered last on a Phase 5 or 6 test stack; `stacks.md` → Phase 8
test overlay); run them with `KN_PHASE=8 KN_SLICES=p8/07`, never beside another kn-mcp suite: they
disable tenant A's kn-mcp install and turn URL clients off. `p8.yaml` gates them (below). They are of
a later phase than `p5.yaml`, so its gate cases do not move, but its `cases:` for `kn-auth` and
`kn-platform-modules` counts them (`cases:` is everything `--list` names, later-phase cases
included). The p8/08 cases (`platform-modules`' `tests/mcp-view.spec.ts` and
`tests/mcp-view-ui.spec.ts`, `forSlice('p8/08')`) need no Phase 8 overlay; `mcp-view-ui` drives a
test MCP Apps host (`support/mcp-view-host.ts`) in Chromium, and `p5.yaml` counts them the same way. So do the p8/10 cases (`platform-modules`' `tests/mcp-saved-views.spec.ts` and
`tests/mcp-saved-views-ui.spec.ts`, and `api`'s `tests/views/agent-views.spec.ts`, `forSlice('p8/10')`);
`mcp-saved-views.spec.ts`'s delegated case uses the module fixture (`support/delegated.ts`).
The p8 MCP cases (`platform-modules`' `@p8-05` to `@p8-12`, `@p8-17` and `@p8-37`, and `auth`'s
`@p8-07`) are `acceptance/gate/p8.yaml`'s (groups `mcp-views`, `mcp-transport`, `mcp-operations`,
`mcp-admin` and `mcp-oauth`), which CI's acceptance job validates and counts at `KN_PHASE=8`. CI
never runs them: only a dispatched Phase 8 gate does (`gate.md`), and none has passed yet. So a PR
that changes what they assert also runs them on a local all-in-one Phase 5 test stack with
`compose/overlays/p8.test.yaml`, through
`gate/env.sh kn-platform-modules` with `KN_PHASE=8` and one worker (kn-dev spec p8/08 §10 → The
black-box run). Each run of `mcp-view.spec.ts` or the `P5.14` describe of `mcp.spec.ts` is serial, so
a failure there skips the rest of its file: select by tag.

- `quickstart` (spec ops/dev-quickstart) is no gate suite: it runs `./dev` on a fresh clone, and the
  website's command in an empty folder, and signs in. Only with `KN_QUICKSTART=1`, and it skips until
  the commands are built.
- `operate` (spec p8/44) is no gate suite either: it upgrades, rolls back and restores stacks of its
  own, from published images. Only with `KN_OPERATE=1`; its README names the two commits it needs.
- A slice's black-box tests land in the slice's PR (or one right before it), with the suite
  README's inventory table and the gate list's `cases:` count: `node acceptance/gate/verdict.mjs
  counts` (with each gate suite `npm ci`-installed) prints the right numbers from `playwright test
  --list`. Rebase before you push: a parallel PR may have changed a count.
- A `503` with `Retry-After` is the platform refusing an attempt while a replica converges
  (`DATABASE_BUSY`, an admission that is busy); the attempt changed nothing. Setup and helper calls
  retry it after its `Retry-After` within a bounded window (the fixtures, #433; `config`'s `call`,
  `platform-modules`' `whileBusy`, `modules`' `whileBusy` in `planAndApply`, `auth`'s `claimPassword`); the call a case asserts on retries
  it only when the case does not expect a `503`. Any other refusal fails at once.
- A code redemption with the shell's client (`kelta-platform`, a refresh-cookie client) sends the
  app's `Origin` (`auth`'s `appOrigin()`), as a browser does: kn-identity refuses a cookie client's
  token request without a listed one.
- A case never prints a value the run registered as a secret: a failed `expect(x)` prints `x`. A
  sign-in's client redirect holds a code the credential capture registers, so "no code" is
  `expectNoCode(url)` (`acceptance/support/no-code.ts`), never `expect(url).toBeNull()`; the gate
  tooling's `no-code-print.test.mjs` refuses the latter in `auth` and `identity`.
- `python3 inventory/gen/extract_acceptance.py --sync-features` reads the README tables into
  `inventory/sources/acceptance-tests.json` (ids `kn-dev:acceptance/<suite>/<test>`) and adds them
  to the rows' `tests`. The `kn-acc:` ids of kn-acceptance's retired reference suites stay in the
  rows as history; their list left the tree with the reference extracts (2026-12-08).
- The `acceptance` workflow runs the gate tooling's tests, `verdict.mjs validate`, `verdict.mjs
  counts` (every Playwright entry's `cases:` in each gate list equals `playwright test --list` at
  that list's `KN_PHASE`, `KN_SLICES` unset and the entry's grep) and `tsc --noEmit` in every suite.
  `ci.yml` calls it as its `acceptance` job on each change under `acceptance/`, and its result is
  one of `Quality Gate`'s needs, so a drifted count cannot merge. There is no separate required
  check. The suites themselves run against a stack: locally on the test
  stack ([`stacks.md`](stacks.md)), or in the gate. `ui-runtime` also runs every night on main's
  images ([`ci.md`](ci.md) → `UI runtime`); run a part of it the same way with
  `KN_IMAGE=… KN_SHELL_IMAGE=… scripts/ui-runtime.sh <part>`.
