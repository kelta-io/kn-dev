# Area 8: outer surfaces, service split, tests/CI/process, feature scope

Repo read: `scratchpad/main` (HEAD 9f2b65e48). Sizes are git-tracked lines. "Non-test" is a script's
split on `#[cfg(test)]`, `tests`, `_it` and `it/`, so it is approximate. Savings are estimates; each
says how it was made. CI run history is from `gh run list` / `gh run view` (read-only), 2026-12-31.

## Ranking

| # | Finding | Verdict | Lines out (est.) | Effort | Risk |
|---|---|---|---|---|---|
| 1 | Behaviour suites run only in a gate that almost never passes; five nested phase lists | MERGE / DELETE | ~9–12k + most of the "align" work | M | low |
| 2 | Committed evidence and dead files | DELETE | ~290k | S | low |
| 3 | Four native modules are separate HTTP services but act as parts of core | MERGE | ~6–8k net | L | med |
| 3b | If 3 is refused: one shared native-module host | MERGE | ~2–2.5k net | S–M | low |
| 4 | One route is described in up to ~12 places | MERGE | ~15k generated + 2k reports | M | med |
| 5 | In-tree modules carry hand-bumped versions and copied manifests | DELETE | small; removes a per-slice step | S | low |
| 6 | Two JSON:API `ApiError` types in core | MERGE | ~400–600 | S | low |
| 7 | Acceptance suites copy their support code | MERGE | ~2–3k | M | low |
| 8 | CLI admin verbs hand-written beside a generated operation list | EXTEND EXISTING | ~1–2k | M | low |
| 9 | Spec status lines and companion files | DELETE / fix | docs only | S | low |

---

## 1. Acceptance: one list, run every night, instead of cumulative phase gates

**Verdict: MERGE the lists, DELETE the count ledger, move the run from "gate" to "nightly".**

**Evidence**
- The Playwright behaviour suites do not run on a PR, on a main push or nightly.
  `.github/workflows/acceptance.yml` runs gate-tool tests, `verdict validate`, case counts and a
  typecheck ("Nothing here needs a stack or a browser"). Only `acceptance/ui-runtime` runs nightly.
  The other suites run only through `gate.yml` (dispatch, or a change to `distribution.yaml`).
- `gate.yml`: 125 runs since 2026-11-02: **5 success, 83 failure, 36 cancelled, 1 running**. A
  passing p5 gate (run 52630593919) took four serial runs of about 5 h. Phases 3 and 4 were closed
  by owner decision without a passing gate (`closeout.json`).
- `nightly.yml`: **49 runs since 2026-11-17, 0 successes** (47 failure, 2 cancelled). The latest
  (12-31) failed only on three ui-runtime cases; the five before it also had red Rust shards, UI
  core benches or migration checks. Nobody is being told anything new by it. `ci.yml` on main is healthy by contrast:
  last 150 runs, 115 success, 23 cancelled, 12 failure.
- Gate lists nest: p1 8 suites/1,719 cases ⊂ p2 15/2,444 ⊂ p3 16/3,014 ⊂ p4 19/3,355 ⊂ p5 25/4,314
  (superset by suite id, checked by script). p1–p4 add nothing p5 does not run.
  p6, p8, p9 and p11 are separate small lists (500, 216, 357, 103 cases).
- Each list hand-records `cases:`. 62 commits since 12-15 touched `acceptance/gate/*`; one new API
  case edits p1–p5 (PR #1312 moved kn-api 1050→1074 in all five).
- Tooling: `acceptance/gate/` 14.5k lines (`fixtures.sh` 1,072, `env.sh` 746, README 740), plus
  `scripts/gate.sh` 874, `gate_test.sh` 673, `distribution.py` 1,356 (+1,054 tests), and about 16
  `split.*` overlays (161 lines for `split.p4.gate`, 158 for `split.p6.gate`).

**What it costs.** 210 commits since 2026-12-15: 117 touch product source, **61 (29%) touch only
tests, gate, CI or contracts**, 32 (15%) only docs, specs or inventory. By reading subjects, about
45–50 of the 61 are "align fixtures / gate / pin / await readiness", bunched 12-24→12-31 before the
p5 gate. Since November the "only tests/gate/CI" share by week has stayed between 16% and 44%. That
is drift found late and repaid in bulk.

**Mechanism.** One `acceptance/suites.yaml`: suite id, config, tags (`topology`, `needs: [...]`).
No phase field, no counts. The runner discovers cases, and still fails on a skip or on zero cases.
- Nightly: all suites, all-in-one topology, at main HEAD, sharded. Extend `scripts/ui-runtime.sh`,
  which already does this for one suite.
- Weekly and before a release: the split stack, only for suites that can differ by topology
  (edge lifecycle, two replicas, module conformance, sign-in through the edge), not all 3,309 cases.
- Release gate = "last nightly and last split run were green at this commit".
- One full overlay per topology instead of per-phase overlays.
- First step, before anything else: get nightly green and keep it under the "red main is fixed
  first" rule. A second always-red job would be worse than none.

**Capability at risk.** Silent loss of cases, which the counts catch today. Keep a cheap guard: the
run reports its discovered count against the last green run and fails on a drop over a threshold,
with no hand-edited number. Keep the secret scan and fail-on-skip.

**Estimate.** p1–p4 lists, count checks, per-phase overlays, most of `env.sh`'s phase branches,
gate-list tests: 9–12k (judged from file sizes, not a trial edit). Adds ~500.
Effort M, risk low. Security path: partly (workflows). **Confidence: VERIFIED** for the run history,
nesting and schedule; **LIKELY** for the saving. I did not check that runner capacity allows a full
nightly; 5 h serial suggests 4–6 shards.

## 2. Committed evidence and dead files

**Verdict: DELETE**

- `reports/p5-gate.json` 174,143 lines, `p2-gate.json` 71,629, `p1-gate.json` 24,064: about 98% is
  `runs[].cases`. One commit added 174,143 lines for p5. `p1/p5/p2-acceptance-tests.json` add
  8,297/3,890/1,868. Keep a ~50-line summary (commit, image digests, totals, run URL, sha256 of the
  artifact); store the cases as a run artifact or release asset. `parity.yml` rebuilds the parity
  Markdown from these files, so it goes or reads the summary.
- `acceptance/milestones/` 8,315 lines: last touched 2026-11-08. `milestone.mjs` no longer exists;
  only `specs/p2/24-field-level-security.md:161` and `specs/p2/milestones/` mention it.
- `spikes/` and `acceptance-drafts/p8-01` are 1,003 lines together. Leave them: the draft belongs to
  unbuilt p8/01 and kn-edge's docs link a spike.
- `inventory/`: 432 rows. `status` is the *reference's* status, with mixed words (complete, partial,
  planned, stub, in-progress, done, green, built); `e2e:`, `kn-acc:`, `harness:` and `owns` point at
  a retired private repo. Keep id, decision, spec and why. `inventory/acceptance-tests.json` (4,191)
  is derived from suite READMEs.
- Byte-identical copies outside the symlink rule, 30,243 redundant lines in 28 groups (sha1, files
  ≥60 lines). Largest: core-wasm ↔ `kn-sdk-web/packages/extension` 9,632; `kn-protocol/ui/mcp-view`
  ↔ `packages/mcp-view/built` 5,539; module schemas in core-modules ↔ kn-protocol ↔ kn-jose 3,128;
  `kn-shell/mfe/setup` ↔ `src/views` 2,270; module schemas ↔ kn-routes 1,779; metadata-contract
  schemas 1,589. CLAUDE.md says "no vendored copies". Some may be needed (a mirror export, a cargo
  package); I did not check each.

**Capability at risk:** audit trail of a past gate. The artifact plus digest keeps it; check
retention, since workflow artifacts expire and release assets do not.
**Estimate:** ~284k from reports, ~8k milestones (counted). Effort S, risk low, security path no
(a few of the copied schemas are). **Confidence: VERIFIED** (sizes, dead script), **LIKELY** (copies).

## 3. Observability, files, MCP and notify: crates in core's process, not HTTP services

**Verdict: MERGE four of the seven deployables into core. KEEP edge apart. Identity: see below.**

**What the split is really used for.** It is real, not only tested: homelab staging runs one
Deployment per binary (`specs/ops/homelab-staging.md:16`, S11 deploys every green main commit).
Nothing is in production. All-in-one `kn` links every service already, **yet still calls the native
modules over loopback HTTP with a signed JWT** (spec p4/07 C14–C16; `core-modules/src/native.rs`, 594 lines).

**What it costs**
- Boundary code in the four crates (wiring, config, cli, main, migrate, package, core client,
  conformance tests): **8,310 non-test lines** by file count (notify's `core_client.rs` at 1,765
  includes some tests). For observability that is ~1.4k of 6.6k.
- Internal contracts: 21 OpenAPI files, 2,886 lines, ~50 operations; `schemas/internal` 31 files,
  6,453 lines. `kn-core/src/internal*` 2,528 lines, plus internal routes in core-authz and others.
- Per service: an image, a Dockerfile, a migrate job, readiness ordering, conformance inputs,
  overlay entries, and a class of "await readiness" fixes.

**Why the recorded reasons are weak**
- *Isolation.* All services use one database and one role, `kn_app` (`compose.split.yaml:45`,
  `compose/overlays/split.p5.yaml:28`). In the compose split stack the long-running observability,
  mcp and files containers are each given `KN_INTERNAL_TOKEN` and the master `KELTA_ENCRYPTION_KEY`
  (`split.p5.yaml:27-37`, used at :90, :102, :118). Spec p5/17 C28 records the shared token as an
  accepted risk. A compromise of one is close to a compromise of core. (I did not read the staging
  manifests' secrets.)
- *Data ownership.* notify reads core tables directly (`kn-notify/.../channels.rs:205,230,276`,
  `destinations.rs:276`, `notifications/api.rs:923`, `retention.rs:97`) while fetching templates,
  settings and tenants over HTTP. The boundary exists and is also bypassed.
- *Independence.* files, mcp and observability already depend on the `kn-core` crate for
  `module_seed` and migrate; notify also on core-api, core-vault, core-protection, core-catalogs.
  All ship as one distribution version.
- *"One protocol for every module"* (p4/07 C14). Good for out-of-tree modules, and the conformance
  stub, billing, alerting, support and campaigns still prove it. First-party code need not pay for it.

**Mechanism.** Each becomes a crate implementing a small trait core calls for routes, actions, jobs
and ports: the same dispatch point where `native` is chosen today, with a function call in place of
sign → HTTP → verify. The caller's identity still crosses as a typed value, so handlers keep their
checks. Resulting processes:
1. `kn-edge` (own process, no database, own signing key).
2. `kn-core` with files, observability, mcp, notify. Role flag `kn serve --only notify-worker` if
   delivery must scale or be egress-restricted separately.
3. `kn-identity` while it has a real boundary.

One image (`kn`) with role flags replaces most of the service images; all-in-one already proves it links.

**Per service**
- *observability*: 6.6k non-test, stateless, nine GET routes over Tempo/Loki/Prometheus. Strongest
  case. Keep `query/render.rs` and `scope.rs` intact: the single place that adds the tenant matcher.
- *files*: 9.9k. Calls core for settings, record access and the store credential; all become direct.
- *mcp*: 18.1k, stateless. Its essential property is acting through the public API as the caller
  with a delegated, consented token. **Keep that** (call the edge, or an in-process router with the
  same authorization); drop only the process. Do last.
- *notify*: 19.8k. Lease worker and SMTP give a real reason for a separate *role*, not a separate
  protocol. It has two integration paths now (edge-direct routes with their own principal read, and
  module calls from core, plus `/internal/**` reads back). Merging leaves one.
- *identity*: 61.5k. The JWK set and hash key are a real boundary, but it also holds core's field
  key and the same DB role, and core reads `identity.grant`/`identity.grant_token`
  (`core-identity-data/src/browser_enrollment.rs:93-94`). Its core clients are ~4.5k lines. Either
  make the boundary real (own role, no field key, no cross-schema reads) or merge it. I recommend
  making it real, in a separate decision; do not bundle it here.

**Capability at risk.** Independent scaling and fault isolation (a panic or memory leak in MCP or
files now shares core's process). Kept by role flags on the one image. Needs care: upload streaming
limits, per-area concurrency caps, and graceful shutdown inside one process.

**Estimate.** Of 8,310 boundary lines, ~5–6k go (settings and route tables stay); notify, files and
module-only internal routes, schemas and `native.rs` arms ~2–3k; adds ~700. Net 6–8k, plus four
images, four migrate jobs and most overlay entries. Ratio judged, not trialled.
Effort L (observability alone S–M, a good pilot), risk medium, **security path yes**.
**Confidence: VERIFIED** for costs and shared credentials; **LIKELY** for the saving.

### 3b. Fallback: one native-module host crate

If the services stay, remove the copies. Normalised line match, non-test:

| File | obs↔files | obs↔mcp | files↔mcp | Lines each |
|---|---|---|---|---|
| `config.rs` | 98% | 86% | 88% | 343–470 |
| `cli.rs` | 96% | 92% | – | 168–213 |
| `wiring.rs` | 79% | 80% | 56% | 370–595 |

`CoreTenants`, `forward`, `Slot`, `module_task`, `ModuleParts`, `BuildError`, `config_task` exist in
all three `wiring.rs`. notify's `cli.rs` is ~74–79% the same. Move them to `kn-module` as a `host`
module. ~2.5–3k out, ~500 in. Effort S–M, risk low, security path yes. **VERIFIED.** Skip if 3 is accepted.

## 4. One description per route

**Verdict: MERGE the tags and generated registers; KEEP fail-closed tagging.**

**Registers today for one core route**
1. OpenAPI operation with up to three access tags: `x-kn-caller` (468 uses), `x-kn-agent` (463),
   `x-kn-tree` (502).
2. Edge registry `kn-core/metadata/system/routes.json` (own `permission`, auth, body cap), or a
   module's `package/routes.json`/`module-routes.json`.
3. The axum router, its `route_table.snap`, and the handler's permission check.
4. Generated from the OpenAPI by `jsonapi-lint.mjs`: `jsonapi-operations.json` (8,948 lines, 408
   ops), `agent-operations.json` (6,168, 438 ops), `tree-operations.json` (5,819, 484 ops). Three
   projections of one walk.
5. `agent-surface.json` (5,826): the union of agent-operations and system-collection-agents.
6. `agent-tools.json` (30,526): the one register that is embedded at runtime by kn-mcp, core and the CLI.
7. `reports/agent-parity.md` (974) and `tree-parity.md` (1,081), regenerated in every route PR. Docs
   point people at them; no code reads them but their own diff check.
8. A vendored copy, `acceptance/api/conformance/operations.json`.

Access can be stated five times (`routes.json` permission, `x-kn-caller`, `x-kn-agent.gate`,
`x-kn-tree.scope`, handler). PR #1312 (one slice) touched ~245 files, six of them generated operation
files.

**What a developer edits by hand for one route:** OpenAPI + three tags, edge route entry if the
prefix is new, router, handler check, acceptance case and its counts (finding 1). A hand-written MCP
tool adds `servers::ADDRESSES` (`servers.rs:36`), `parts::needs` (`parts.rs:118`), the CLAIMS table,
a metrics label, and docs pages.

**Mechanism**
- One tag, `x-kn-access: { permission, tree, agent }`. `caller` is derived: in code it is used only
  by the lint and contract tests, and it tracks the other two closely. `agent` may be omitted only
  where the answer is forced: all 60 `platform` operations are `never` today. Otherwise a missing
  tag still fails the lint.
- One `operations.json` from one script, holding the union of fields; consumers select. Keep
  `agent-tools.json` (argument schemas, different content) and one `system-collections.json`.
- Delete the two parity reports, `agent-surface.json` and the vendored copy.
- Check `routes.json` `permission` against the tag by test, or generate it.

**Do not** generate handler permission checks from the tag. The handler is the enforcement and the
tag is the claim; a test comparing them is worth having.

**Capability at risk:** tree enforcement in both edge and core reads `tree-operations.json`; the
merged file must keep that data exactly and keep refusing unknown operations.
**Estimate:** ~15k generated, ~2k reports, ~300–400 script lines (counted files less one merged file
of ~10–12k). Hand-written code barely shrinks; the gain is fewer places to edit and review.
Effort M, risk medium, **security path yes**. **Confidence: VERIFIED** (registers, sizes);
**LIKELY** that `caller` is derivable in every case.

## 5. In-tree modules should not have their own versions

**Verdict: DELETE the manual bump and copied manifests.**

kn-mcp's version is typed in three files, all `1.37.0`: `kn-mcp/crates/kn-mcp/Cargo.toml:4`,
`kn-protocol/modules/kn-mcp/kn-module.json:4`,
`acceptance/modules/conformance/inputs/kn-mcp/kn-module.json:4`. Any tool, toolset or view change
needs a bump: 15 commits to the manifest since 12-17. `distribution.md:79` requires the conformance
copies to equal kn-protocol's byte for byte, so they can simply be read from there. CLAUDE.md already
says services have no versions of their own; the native modules are the exception.

**Mechanism.** Stamp the module version from the platform build; read manifests in place. Keep
explicit versions for out-of-tree modules. **Risk:** core stores registered module versions and plans
upgrades by them; a per-commit version would register many. Use the content digest to skip a no-op
registration. Tenant consent for kn-mcp must be re-asked only when permissions change, not on each
version: check before doing it. Effort S, risk low, security path yes (kn-mcp, module host).
**Confidence: VERIFIED** (bumps), **LIKELY** (fix). Moot for modules folded in by finding 3.

## 6. Two `ApiError` types in core

**Verdict: MERGE into `core_api::ApiError`.**

`core-api/src/error.rs:160` (832-line file, holds typed `ErrorObject`) and
`core-authz/src/error.rs:28` (578 lines, holds raw `Value`) both hold status + errors + retry-after,
both define `field_error` and both render through kn-jsonapi. core-authz converts from the other
(`impl From<core_api::ApiError>`), and there are 26 `From` impls between error types in core. The
difference is accidental: crate history. Move the type down to `kn-jsonapi` (or a small core crate)
so both depend on it. Services already share `kn-jsonapi` for envelopes (identity 18 files, notify 7,
files 2), so there is **no wider envelope problem**. ~400–600 out (half of core-authz's file plus
conversions). Effort S, risk low, security path yes. **Confidence: VERIFIED** (both read),
**LIKELY** (saving).

## 7. Acceptance support code

**Verdict: MERGE into one `acceptance/support` package.**

Suites are separate npm packages with their own lockfiles, so helpers are copied and then diverge:
`slices.ts` identical in 16 suites; `run-secrets.ts` 7 copies, 5 variants; `api.ts` 7 copies, 7
variants (156–316 lines, 1,611 total); `browser.ts` 5 (633); `sign-in.ts` 3 (1,686); `org-tree.ts` 2
(436/442); `mcp-oauth.ts` 2 (895); `mcp.ts` 2 (766). Each login or fixture change is repeated, which
feeds the "align fixtures" commits. ~2–3k out of ~7k duplicated-by-name lines (compared by file name and hash, not by function). Effort M, risk low, security path no.
**Confidence: VERIFIED** (copies), **GUESS** (saving).

## 8. CLI admin verbs

**Verdict: EXTEND the generated operation list; no new framework.**

`kn-cli` commands are 7,013 lines plus 4,548 of tests; the verbs for users, tenants, quotas, tokens,
audit and flow runs are hand-written. The CLI already embeds `agent-tools.json`, only for `approve`,
and already has `kelta api` for raw calls. A generic `kelta op <name> --arg` over the same file would
cover simple verbs. Keep hand-written: `config` (1,370), `mcp` (959), auth (1,051), `records`.
~1–2k out. Effort M, risk low, security path partly. **Confidence: LIKELY.** Low priority: the
commands work, and named verbs are nicer to use.

## 9. Spec housekeeping

Stale or contradictory status lines (read in the specs, compared with code and gate history):
- p2/07 says implementation is pending; kn-notify is built and deployed. p2/06, 09a, 10, 12, 13, 15,
  03, 40 say a gate or pin is still owed; the p2 gate passed 2026-11-11 and p5's on 2026-12-30.
- p2/29 "Not Built: no gate run"; p5/04, 06, 07, 10 "Spec reviewed" though built; p5/20 carries both
  built and reviewed marks; p4/15 likewise. p9/README and p6/README say draft while slices are built.
- ops/homelab-staging "Building" though it deploys; ops/monorepo "In progress".
- `docs/documentation-workflow.md` says the repo is private; CLAUDE.md says kn-dev is public.
- 23 specs say in their header that part of them has not run on a stack or gate (p8/25–32, p10/02, 13, 15
  among them). Finding 1 would settle these.

Superseded and still standing: p4/16 replaces p4/08 and p4/14 and parts of p4/09 and p5/17 C21, C22,
C26; p10/18 replaces p2/21 Annex C; p2/18 replaced ROADMAP's NATS-KV rate design; p8/06 amends p8/04
and 05; ROADMAP still has "repo per module" text. About 130 of ~284 spec files mention
"supersede" or "amend" (text match). Companion files: p2/18 has 7, p2/17 4, p2/20 3.

**Recommendation:** derive status from one table, or drop "gate remains" wording; fold a superseding
spec's text into the old one, then delete the old. **Confidence: VERIFIED** for the lines named.

---

## KEEP APART

- **kn-edge as its own process.** Internet-facing, holds the assertion key, no database, no core
  crate dependency. The one clean boundary.
- **The HTTP module protocol for out-of-tree modules** (billing, alerting, support, campaigns).
  These are not linked natively, so there are not two paths for them. The two paths exist only for
  in-tree native modules (finding 3).
- **The document renderer** is a wasm guest inside core, not a service. Nothing to merge.
- **Generated operation tools vs hand-written record and schema tools in kn-mcp.** Operation tools
  need only a tag, which is the right design. The others add behaviour a route does not have.
- **Member and admin MCP addresses.** Separate consent is the point.
- **Tree check in both edge and core**, from one source file: deliberate defence in depth.
- **PR CI**: affected set, pass markers, one Quality Gate. It works; main is mostly green.
- **Per-service `settings.rs`**: only 13–32% similar. Different content, not copies.

---

## Scope flags (the owner decides; none of this is a recommendation to cut)

**Built, with no recorded tenant use**
- p6/08 campaigns and p6/09 bulk jobs: `specs/p6/README.md` says no tenant due to move uses them yet.
- Phase 10, 20 slices: README says each answers a gap a large multi-product tenant *would* hit.
  Ledger, calculation runs, data snapshots, decision tables, customer-managed keys, analytics
  extraction, vendor connectors, wire ids, dynamic fields, LLM step, upstream OIDC broker, legal hold,
  audit store. Twelve (02, 03, 06, 07, 09–14, 17, 20) are partly built or unproven on a stack.
- Built although marked `later`: `notify.push` (1 tenant, 2 devices), `dataops.csv-import` (0
  requests in 30 days).
- kn-mcp supports two MCP protocol generations (`transport.rs`, 4,003 lines). If current clients all
  speak the newer one, dropping the older could be a good cut. I did not check which clients need it.

**Approved but not built: cheapest place to change course**
- p11/04 builder, p11/05 paper and files, p11/06 delivery, p11/07 everywhere. These overlap the form,
  template and report builders, so hold them until the lead settles that design.
- p6/13, p6/14 R17–R19, p6/18 part B, p8/39 notices, p8/01 tenant database, p10/20 part 2, rest of
  p10/07, documents e-signature, mailing and quote acceptance.
- p6/16 status says pending, yet `p6.yaml` gates its suite.

**Inventory decisions:** 61 rows `later`, mostly unbuilt as intended; 32 `drop`. `analytics.reports`
was dropped 2026-11-17 and reversed 2026-12-30.

**Environment gap:** staging runs PostgreSQL 18, CI and the gate 15 (`homelab-staging.md:66`). Pick one.

---

## Suggested order

1. Finding 2 (delete; no behaviour change).
2. Get nightly green, then finding 1. It is the safety net for everything else.
3. Observability in-process as a pilot for finding 3; then files, notify, mcp.
4. Finding 4 after 3, since 3 removes some routes and registers.
5. Findings 5–9 as they are touched.

## Not looked at

- kn-apple, and the code of the four out-of-tree modules (not in this checkout).
- `kn-protocol/ui` and its conformance files (443k lines), kn-sdk-web's `sdk` and `blocks` packages
  and the MCP view app beyond their sizes: assumed covered by the UI areas.
- kn-identity and kn-edge internals beyond their clients, config and boundaries.
- The staging manifests and secrets, and actual resource use per service.
- Root causes of the nightly Rust shard failures; only job names, plus the 12-31 log lines.
- Test harness overlap between Rust services: I listed the harnesses but did not compare them.
- Whether the older MCP protocol generation has live clients, and the full reasoning in p8/12.
- Nothing was built or run; no saving here was proved by a trial edit.
