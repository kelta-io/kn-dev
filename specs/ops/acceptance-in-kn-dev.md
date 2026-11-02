# ops — Acceptance suites in kn-dev; no compatibility with today's Kelta

> **Status:** 🟡 Cut over (2026-11-02): the suites run from kn-dev `acceptance/`; kn-acceptance is
> archived after Craig's OK (§7 step 8). Craig's decision of 2026-11-02, "drop java compat
> completely"; this spec records how it is carried out. Craig reviews it; every design call is in §5.
> **Repos:** kn-dev (this spec, `acceptance/`, the gate and inventory tooling, the docs);
> kn-acceptance (archived at the end, §7 step 8).
> **Reference:** no behavior is ported. The suites move from `kelta-io/kn-acceptance` at the
> cutover commit recorded in §8.

## 1. Scope

No inventory row changes its decision: this moves tests and retires a test category.

1. **No compatibility with today's Kelta** (Craig, 2026-11-02). Kelta Next's external contract
   is its own: the OpenAPI, AsyncAPI and JSON Schema in `kn-protocol` (CLAUDE.md rule 9). Each
   tenant's client apps, pollers and webhook senders are ported during that tenant's Phase 7
   move. Data migration stays (`kn-migrate-from-kelta`: metadata, records, users, password
   hashes, PATs): it imports data, it is not API compatibility. OIDC stays, as a standard.
2. So the `@contract` test category goes, and with it the reason for a separate test repo that
   runs today's Kelta. The Kelta Next suites and the gate tooling move into kn-dev, next to the
   stacks and the gate runner that already live here. kn-acceptance is archived.

## 2. What changes

| # | Piece | Before | After |
|---|---|---|---|
| A1 | CLAUDE.md rule 2 | "Compatible at the external contract only": a list of Java endpoints Kelta Next keeps | "No compatibility with today's Kelta": the contract is `kn-protocol`'s; tenants' clients are ported in Phase 7. The rule keeps its number, so references to rules 3–10 stay valid. |
| A2 | ROADMAP Guiding rule 1 | the same list | the same change; the Revised-2026-10-31 bullets, the Acceptance section, the Phase 0 item 5, the phase gate heading, Phase 7's per-tenant steps, Risks and Verification follow |
| A3 | The spec workflow (CLAUDE.md, ROADMAP → Specification approach, `specs/_template.md`, `specs/README.md`) | a test of the contract is tagged `@contract` and must pass on today's Kelta first | every slice test runs on Kelta Next only; the template's test map has no `@contract` row; a reviewed spec no longer needs tests green on today's Kelta |
| A4 | Inventory | 20 rows carry `contract: true`; `check.py` rule 3 needs a `@contract` test for them; `planned: <suite>/ @contract` notes; REPORT.md's contract section | no `contract` field; every `port`/`change` row needs a slice or an `untestable:` reason; the `planned: <suite>/ — …` form stays for reference notes only |
| A5 | Suites | kn-acceptance `kn/<suite>/` | kn-dev `acceptance/<suite>/` (§3) |
| A6 | Gate tooling | kn-acceptance `kn/gate/` | kn-dev `acceptance/gate/` |
| A7 | `@contract` cases | in kn-acceptance's reference suites (`api/`, `identity/`, `platform/`), run on both stacks; the gate ran them as `contract-api`, `contract-identity`, `contract-platform` | each case is ported into the Kelta Next suite of its area, dropped as a duplicate, or left in history for a later phase's slice (§4); the `contract-*` gate suites are gone |
| A8 | `distribution.yaml` | `gate.kn-acceptance: {repo, commit}` | gone: the gate's tests are the kn-dev commit the gate runs from |
| A9 | Gate preflight | requires the pinned kn-acceptance commit's `contract` check green (spec p1/12 R9), read with `KN_GATE_GH_TOKEN` | runs the gate tooling's tests and validates the gate list, in this checkout; R9 is retired |
| A10 | Today's Kelta in CI | `contract.yml` on every kn-acceptance PR, nightly `oracle-*.yml`, Harbor pull credentials | none, anywhere: no reference stack, no Harbor credential in kn-dev, no `contract` check |
| A11 | Parity report | reads `inventory/sources/acceptance-tests.json` at kn-acceptance `80171bb` | Phase 1's report is history: its mapping is frozen beside its gate result (§6) |

## 3. Layout

```
acceptance/
  README.md            the suites, how they run, the test ids, how a slice adds tests
  api/ authz/ edge/ identity/ metadata-contract/ platform/ ui/
                       today's kn/<suite>/, moved as they are (metadata-contract/ once
                       kn-acceptance#48 merges), plus the ported cases of §4
  gate/                today's kn/gate/: the gate list, schemas, verdict, fixtures, env, the
                       secret scan, the loopback, the runner image, their tests
```

- **One package per suite, as today.** Each suite keeps its `package.json` and lockfile, so the
  move changes no dependency and the runner image installs exactly what it installs now. One
  npm workspace for all of `acceptance/` was considered: it would change every lockfile and the
  runner image's install step at the moment the tests move, for no gain in what is tested.
  Merging them later is an ordinary dependency PR.
- **Case ids are paths from the kn-dev root**: `acceptance/api/tests/records.spec.ts › …`. The
  gate list's `dir` values are `acceptance/<suite>`; `verdict.mjs --root` defaults to the kn-dev
  root (`acceptance/gate/../..`), as it defaulted to kn-acceptance's root.
- **No top-level `kn/` prefix.** It only existed to tell Kelta Next suites from reference
  suites; there are no reference suites in kn-dev. (`kn/` in kn-dev is the all-in-one binary.)
- **CI:** `.github/workflows/acceptance.yml` on every change under `acceptance/`: the gate
  tooling's tests (`npm test`), `verdict.mjs validate`, `verdict.mjs counts` (the gate list's
  `cases` against `playwright test --list`), and `tsc --noEmit` in every suite. It needs no
  stack. Its skip-passes job `acceptance / Quality Gate` is a required check beside
  `ci / Quality Gate` (D10, revised 2026-11-02).
- New tests go to kn-dev from the cutover on. A kn-acceptance PR open at the cutover is ported
  into kn-dev and closed (§8).

## 4. The `@contract` cases

Each `@contract` case is decided by one rule, in this order:

1. **An equivalent Kelta Next test exists** (same job, same assertion, in a Kelta Next suite):
   the case is dropped.
2. **The job is Kelta Next's, and a Phase 1 or Phase 2 slice owns it**: the case is ported into
   the suite of its area (records, `/api/me`, errors → `acceptance/api`; tokens, tenant
   resolution, PATs → `acceptance/edge`; OIDC → `acceptance/identity`; tenant isolation and
   realtime → `acceptance/platform`). The tag goes, and so does every `E2E_STACK` branch: the
   case asserts Kelta Next's shape only. The support code it needs moves with it, into the
   suite's `support/`. A Phase 2 case is tagged for its slice (`forSlice('p2/<nn>')`), so it
   skips below `KN_PHASE=2` like that slice's other cases; that slice's spec owns it from then on.
3. **The job belongs to a later phase** (portal and magic-link sign-in, OIDC federation, the SES
   feedback webhook: Phase 5; the availability poller subject: Phase 6): the case is not ported.
   Its shape is today's, which no longer binds Kelta Next, and it needs pieces no Kelta Next
   stack runs (Keycloak, Mailpit, a poller). The slice spec of that phase designs the job and
   writes its tests. The case stays readable in kn-acceptance's history, and its `kn-acc:` id
   stays in the inventory row as a pointer to today's behavior.

The result, case by case, is §8's table. A ported case is a plain Kelta Next case: it counts in
its suite's `cases` in the gate list, under the later-phase rule (spec p1/12 §9) like every
other case.

## 5. Design calls

| # | Call | Why |
|---|---|---|
| D1 | `acceptance/` keeps one package per suite (§3) | a pure move; a workspace is a separate dependency change |
| D2 | Case ids rooted at the kn-dev root (`acceptance/<suite>/…`) | unambiguous next to the Phase 1 record's `kn/<suite>/…` and `api/…` ids, and a path a reader can open |
| D3 | Later-phase `@contract` cases are not ported (§4 rule 3) | with compatibility dropped they pin a shape nothing requires; the phase's spec designs the job and writes its tests |
| D4 | The runner image is built from the kn-dev root with `acceptance/gate/Dockerfile`; its context is only `acceptance/` (`Dockerfile.dockerignore`); its tag is `kn-gate-runner:<first 12 of the tree hash of acceptance/>` | the image changes only when the tests change; nothing else of kn-dev enters it |
| D5 | The gate's tests are the kn-dev commit the gate runs from: `meta.json` records `commits.knDev` only, and `merge` needs both runs of a job on one `distribution.yaml` sha256 and one kn-dev commit | one commit now pins the platform, the stacks and the tests; a separate pin could drift |
| D6 | The preflight checks the gate tooling and the list in this checkout (A9) | there is no `contract` check to read, and no other repository: `KN_GATE_GH_TOKEN` and kn-acceptance's deploy key become unused |
| D7 | Phase 1's parity inputs are frozen as history: the row mapping moves to `reports/p1-acceptance-tests.json` and `reports/p1-acceptance-meta.json`, beside `reports/p1-gate.json` | the mapping must match the commit the gate ran (`80171bb`); `inventory/sources/acceptance-tests.json` is regenerated from kn-dev's suites from now on |
| D8 | Test ids: `kn-dev:acceptance/<suite>/<test>` for kn-dev's suites; today's `kn-acc:<suite>/<test>` ids of the Java suites stay, resolved from a frozen `inventory/sources/reference-tests.json` | the prefix names the repository, as `kn-acc:` did; the Java ids are pointers to today's behavior, like `e2e:` and `harness:` ids, and have no Kelta Next counterpart |
| D9 | CLAUDE.md rule 2 and ROADMAP Guiding rule 1 are replaced, not deleted | the other rule numbers are cited across every `kn-*` repo |
| D10 | `acceptance.yml` reports the required check `acceptance / Quality Gate`, a skip-passes job like `ci / Quality Gate` (revised 2026-11-02; first: not required) | three spec PRs added cases without the gate list's counts and merged green; `verdict.mjs counts` now fails such a PR, and only a required check stops it merging |
| D11 | Phase 2 specs already written keep their designs; each place a shape was kept only because it was external contract is marked "compat dropped (Craig 2026-11-02): revisit before build" | the review pass redesigns; this change only records where |

## 6. Gate, distribution and parity

- **Gate list** (`acceptance/gate/p1.yaml`): every `dir` becomes `acceptance/<suite>`; every
  exclusion pattern follows; the `contract-*` suites and their `E2E_STACK` env are removed, and
  so are the exclusions of the later-phase `@contract` cases (not ported); each suite's `cases`
  is recounted, and the header's per-suite table with it.
- **`gate.sh`:** no kn-acceptance checkout (`KN_GATE_WORK`, `KN_GATE_ACCEPTANCE_DIR` and
  `KN_GATE_GH_TOKEN` go); the suites are `$ROOT/acceptance`; `preflight` = `distribution.py
  check`, then `npm ci && npm test && node verdict.mjs validate` in `acceptance/gate`; `prepare`
  builds the runner image (D4); `meta.json` records `commits.knDev` (D5); in the runner container
  every `kn/gate/…` path becomes `acceptance/gate/…`. `gate_test.sh` follows: the contract-check
  cases go, a case checks the preflight runs the tooling tests.
- **`gate.yml`:** no `KN_GATE_GH_TOKEN`; the `report` job needs no deploy key (it merges with
  this checkout's `verdict.mjs`). `KN_GATE_DEPLOY_KEYS` stays for kn-shell and kn-sdk-web
  (`distribution.py check`); its kn-acceptance line is unused.
- **`distribution.yaml`:** `gate: {playwright}` only. The schema drops `gate.kn-acceptance`;
  `distribution.py pin` drops `--set kn-acceptance` and the lookup of kn-acceptance's `main`;
  `check` compares `gate.playwright` with the `@playwright/test` every `acceptance/*/` package
  installs, read from this checkout. The pin PR that drops the key triggers `gate.yml`.
- **Gate result schema:** `meta.commits.knAcceptance` becomes optional, so the Phase 1 record
  stays valid; `merge` compares `knDev`.
- **Parity:** `parity.py` reads the frozen Phase 1 mapping (D7) and compares its `refSha` with
  the gate's `knAcceptance` commit when the result has one, else with `knDev`.
  `reports/p1-parity.md` is regenerated; the one changed line is the mapping's path in its
  header. `extract_acceptance.py` reads `acceptance/*/README.md` in this checkout and writes
  `kn-dev:` ids; a script rewrites every `kn-acc:kn/<suite>/…` id in `features.yaml` to
  `kn-dev:acceptance/<suite>/…`; `check.py` knows the `reference-tests` kind (D8).

## 7. Steps

1. This spec (kn-dev PR, auto-merge). p2/01 Q1 is answered by rule 2 as revised.
2. **Compatibility dropped in the docs** (kn-dev PR): A1–A3; the p2 README's gate line; the
   "compat dropped" marks of D11 in `specs/p2/` 01, 02, 04, 05, 08, 09a.
3. **Contract out of the inventory** (kn-dev PR): A4. `check.py`'s REPORT.md is regenerated.
4. **Wait for kn-acceptance's open PRs** at the time of writing to finish: #49 (later-phase rule,
   slice tags), #48 (slice p2/08's `kn/metadata-contract/`), and the contract-parallel PR (closed
   unmerged). Then record kn-acceptance `main` as the cutover commit (§8).
5. **Copy** (kn-dev PR): `kn/**` at the cutover commit to `acceptance/**`, unchanged, and
   `acceptance.yml`. The PR body records the cutover commit. The gate still runs kn-acceptance's.
6. **Switch** (kn-dev PR): §4's ports and drops; §6 (gate list, `gate.sh`, `gate_test.sh`,
   `gate.yml`, `distribution.yaml` and its schema and tool, the parity freeze, the id rewrite);
   spec p1/12 without `@contract` and with the new paths; every doc's path to the suites by
   script (CLAUDE.md's CI, Test stack, Gate runner and `distribution.yaml` sections, ROADMAP's
   Repos, `specs/README.md`, the p1 and p2 specs, `inventory/README.md`).
7. **Verify:** kn-dev CI green (`ci / Quality Gate`, `acceptance`, `distribution`, `parity`,
   `gate_test.sh`); `scripts/gate.sh pair` with `KN_GATE_LOCAL_IMAGES=1` on both topologies,
   every gate case passing in both runs; the `gate.yml` run the switch's merge starts passes.
8. **Archive** (after Craig confirms): kn-acceptance's README points to kn-dev, then
   `gh api -X PATCH repos/kelta-io/kn-acceptance -F archived=true`. Craig deletes the unused
   secrets: `KN_GATE_GH_TOKEN` and the kn-acceptance line of `KN_GATE_DEPLOY_KEYS` (kn-dev), and
   kn-acceptance's deploy key.

**Rollback.** Until step 8, kn-acceptance is untouched: reverting step 6's PR puts the gate back
on its pinned commit. After step 8, `archived=false` unarchives the repository. Steps 2 and 3 are
docs and tooling and revert on their own.

**Elsewhere.** kn-identity, kn-shell, kn-sdk-web and kn-protocol mention kn-acceptance in their
docs; each repo updates its mentions in its next docs PR.

## 8. Cutover record

- Cutover commit: kn-acceptance `main` at `fad5533c41dd3137b9aeffc349b56e112ae79c2e`
  (2026-11-02, after #48 and #49; the contract-parallel PR closed unmerged).
- kn-acceptance PRs open at the cutover: #8 (`identity/` `@contract` cases on a Keycloak contract
  stack): obsolete with compatibility, not ported; closed. Merged after the cutover: #50
  (the JSON:API 1.1 conformance suite, spec p2/40, kn-acceptance `2c8c343`), ported into
  `acceptance/api/` (`conformance/operations.json`, `support/jsonapi.ts`,
  `tests/jsonapi-conformance.spec.ts`; 67 cases, all `forSlice('p2/40')`). No other kn-acceptance
  commit followed the cutover.
- The 144 `@contract` cases at the cutover: 89 ported, 47 dropped (a Kelta Next case of the same
  job exists), 8 later (not ported; their rows carry `planned: slice …`).

| `@contract` source (kn-acceptance) | Decision (§4) | Where now |
|---|---|---|
| `api/tests/endpoints/apps-me.spec.ts` | 6 port, 1 drop | `acceptance/api/tests/me.spec.ts` |
| `api/tests/errors/validation.spec.ts` | 13 port, 4 drop | `acceptance/api/tests/validation.spec.ts` |
| `api/tests/records/record-crud.spec.ts` | 13 port, 11 drop | `acceptance/api/tests/record-crud.spec.ts` |
| `api/tests/user-collection-storage.spec.ts` | 1 port, the rest drop | `acceptance/api/tests/record-crud.spec.ts` |
| `api/tests/records/list-query.spec.ts` | 20 port, 4 drop | `acceptance/api/tests/list-query.spec.ts` |
| `api/tests/records/include.spec.ts` | 4 port (`forSlice('p2/03')`) | `acceptance/api/tests/include.spec.ts` |
| `api/tests/extended-field-types.spec.ts` | 10 port (`forSlice('p2/05')`), 1 drop | `acceptance/api/tests/field-type-records.spec.ts` |
| `platform/tests/tenant-isolation.spec.ts` | 1 port, 3 drop | `acceptance/api/tests/records.spec.ts` |
| `api/tests/endpoints/oidc.spec.ts`, `identity/tests/sign-in.spec.ts` | port or drop per case | `acceptance/identity/tests/oidc.spec.ts` |
| `api/tests/endpoints/oidc-sessions.spec.ts` | port or drop per case | `acceptance/identity/tests/refresh.spec.ts`, `sign-out.spec.ts`, `revocation.spec.ts` |
| `platform/tests/presence.spec.ts` | 3 port (`forSlice('p2/02')`) | `acceptance/platform/tests/realtime.spec.ts` |
| `api/tests/edge/jwt.spec.ts`, `edge/tenant-resolution.spec.ts`, `edge/pat.spec.ts` | drop | `acceptance/edge/`, `acceptance/api/tests/pats.spec.ts` |
| `identity/tests/portal.spec.ts` (4), `identity/tests/oidc-federation.spec.ts` (2) | later | rows `identity.headless-portal-auth`, `identity.oidc-federation`: `planned: slice p5` |
| `api/tests/endpoints/config-webhooks.spec.ts` (1, SES) | later | `notify.ses-feedback`: `planned: slice p5` |
| `api/tests/messaging/availability-event.spec.ts` (1) | later | `alerting.availability-matcher`: `planned: slice p6` |

Identity: 18 ported into 10 Kelta Next tests (several former cases share one); api: 68;
platform: 3. The api README's "Cases ported from the retired `@contract` suites" lists what each
port left out.

Gate cases per run after the switch: the gate list counts 608 (all-in-one) / 609 (split); Phase 1
was 655 / 656 with the 110 `@contract` cases, of which the Phase 1 ones now count in the
Kelta Next suites.

## 9. Test map

| What | Test | Where |
|---|---|---|
| The gate reads its suites from this checkout and no kn-acceptance commit | `scripts/gate_test.sh` | kn-dev `distribution` workflow |
| The preflight runs the tooling tests and validates the list | `scripts/gate_test.sh` | kn-dev `distribution` workflow |
| `distribution.yaml` has no kn-acceptance pin; `check` reads the Playwright version from `acceptance/` | `scripts/test_distribution.py` | kn-dev `distribution` workflow |
| Phase 1's report is unchanged but for its mapping's path | `parity.py --check --exit`, `inventory/gen/test_parity.py` | kn-dev `parity` workflow |
| The gate tooling, the list, its counts and the suites' types | `npm test`, `verdict.mjs validate`, `verdict.mjs counts`, `tsc --noEmit` | kn-dev `acceptance` workflow |
| The moved and ported cases pass on both topologies | `scripts/gate.sh pair` (local images), the `gate.yml` run | kn-dev |
