# P2.37 — Git workflow

> **Status:** ✅ Built 2026-11-07: kelta-io/kn-protocol#135, kelta-io/kn-core#152, kelta-io/kn-shell#72 and kelta-io/kn-dev#376; its cases ran in the Phase 2 gate that passed on 2026-11-11 ([p2/39](39-source-candidate-gate.md)). Decisions recorded (Craig, 2026-11-06).
> **Repos:** kn-dev, kn-core, kn-shell, kn-protocol · **Extractor session:** spec extractor for
> slices 31, 36, 37, 2026-11-06 · **Implementer session:** unassigned; this extractor read the
> Java and must not implement this slice.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Trust the code at
> that SHA over any doc.
> **Audited Next sources (origin/main, 2026-11-06):** kn-core `c30839a`, kn-shell `94c8897`.

## 1. Scope

Inventory rows: none of its own. It does the job of environment promotion (a `later` inventory row) by
another route, and finishes metadata contract item 7.

A tenant's configuration lives in a git repository. A developer exports from a development
environment into a checkout and opens a pull request. CI plans on the pull request, applies on
merge per environment with that environment's PAT, and a scheduled plan catches drift. "Managed by
git" makes the UI read-only or warns. `acceptance/config/` holds the end-to-end cases.

Not here: the per-tenant git connector, "save to git", drift in the UI from a scheduled job
(Phase 3, Q4: spec p3/15). Phase 2 has no server-side git.

### What exists today

kn-dev's reusable workflows are `rust-ci.yml` and `ts-ci.yml`; `ci-template-selftest.yml` checks
them. `kn` has no `config` command. PATs act as their owner with the owner's current profile,
with a chosen expiry (p2/01); no `SERVICE` user exists, so a deploy PAT belongs to an ordinary
user. On `kn-runner` the Docker daemon is the node's and cannot see the checkout, so a bind mount
is empty (`CLAUDE.md` → Gate stacks).

## 2. Behavior to keep

The reference's jobs: export a tenant, compare it with an environment, move it between
environments, and let a second person approve (`PromotionController`, `MetadataPromotionService`,
`kelta metadata diff`, `apply`).

### A tenant's repository

| # | Rule | Reference / Next |
|---|---|---|
| R1 | A config repository holds the tree at a configured `path`: item files, sidecars, and one overlay per environment (`environments/e~<env>.json`). `config-tree.json` is not committed: every pull request would conflict on one hash list, and its hashes cannot be kept by hand. | D1 |
| R2 | `kn config pull --base-url U --checkout D --environment E` exports the whole tree and makes D's managed paths equal it: writes changed files, removes item and sidecar files the export lacks, replaces `environments/e~E.json`, keeps every other overlay and every file outside the managed paths. It writes no manifest. | p2/20 §Proposed API: 37 owns the managed checkout |
| R3 | `pull` refuses when D is not a git work tree, has uncommitted changes under `path`, or holds a symlink under it. It writes through the same handle-relative rules as p2/20 and is not atomic: git is the recovery, and an interrupted run leaves a dirty tree that `git checkout` restores. It is `git`-agnostic otherwise: it never commits or pushes. | p2/20 annex §5 |
| R4 | A value new to one overlay is not copied to the others. The next plan for that environment refuses with `OVERLAY_MISMATCH` (p2/31 R4), naming the item. | p2/31 R4 |

### The reusable workflow

| # | Rule | Reference / Next |
|---|---|---|
| R5 | `.github/workflows/config.yml` is reusable, with `operation` (`plan`, `apply`, `drift`), `environment`, `path`, `base-url`, `kn-image` (by digest), `runner`, and the secret `KN_API_TOKEN`. Every job and step has a timeout. The binary comes out of the image with `docker create` and `docker cp`, since a bind mount would be empty on `kn-runner`. | `CLAUDE.md` → CI; rule 8 |
| R6 | `plan`: runs from the trusted default-branch workflow by `workflow_run` after a pull request's checks, never from the pull request's own workflow file: its first step stops unless `workflow_run.head_repository` equals the repository, since `workflow_run` receives secrets even for a fork. It finds the pull request from the head SHA (`workflow_run.pull_requests` can be empty), checks out the head as data, runs `kn config plan --mode full --detailed-exitcode` for each environment the caller lists, posts one comment per environment (updated in place) with counts, keys, destructive steps and the access section, and sets a commit status `config plan / <environment>` on the head SHA with `statuses: write`: success on exit `0` or `3`, failure on `1`. That status is the required check. A same-repo pull request's own workflow could post it falsely, which skips only this preview: R7 still plans and stops. It uses the read-only plan PAT (R10), and the tree is only read: `kn` runs nothing from it and refuses symlinks. Values are in neither the comment nor the plan artifact, kept 7 days. A plan is a preview for review, not the approval (R7). | README row 37; p2/20: secret-free config can still be confidential |
| R7 | `apply`: on a push to the default branch, for each environment in order, two jobs with `concurrency` per environment, `cancel-in-progress: false`. `plan` makes the plan and writes it to the job summary. `apply` needs `plan` and runs in a GitHub Environment, so required reviewers approve after seeing the plan that will run (four eyes), and it sends that exact digest: a target that moved in between is `PLAN_STALE`, and the run stops. A destructive plan, which is any delete, reset, replace or access change (p2/31 R18), stops at `plan`. A person runs `kn config approve --digest H` on the same commit (p2/31 R50) and starts `workflow_dispatch` with the required input `plan-digest`, checked against `^[0-9a-f]{64}$`, from the stopped run and `allow-destructive: true`, in that same protected Environment; a digest that differs from a fresh plan refuses the run. So an environment with no reviewers applies only non-destructive plans unattended. A UI-created item under `warn` shows as a destructive delete at the next merge: the fix is `kn config pull` and a pull request, or that approval. | Four-eyes MPS:155-157 becomes review; reference bug 15: approval bound to content |
| R8 | `drift`: on a schedule, plans against the default branch's head for each environment. Exit `3` fails the run with the plan's keys in the job summary. GitHub's failed-run notice is the alert, with no issue created. | Guiding rule 10: drift is a non-empty plan |
| R9 | A failed apply stops the following environments. It is fixed forward with a new commit. A `git revert` and merge is the undo; a dropped column stays dropped. | p2/31 C6 |
| R10 | Two PATs per environment, passed as `KN_API_TOKEN`, never as an argument. The plan PAT's owner holds `API_ACCESS`, `VIEW_SETUP` and a grant-reading permission only, so it cannot apply; that permission is in practice `VIEW_ALL_DATA`, which reads records, so the plan PAT is sensitive too. The apply PAT's owner holds what p2/31 R11 needs to apply: `API_ACCESS`, `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS` or `MODIFY_ALL_DATA` for the grant types, and the exact `writePermission` of each setting it writes, `MANAGE_USERS` for identity and PAT settings: in practice a System Administrator. Every GitHub Environment holding either is limited to the default branch, so a pull request's own workflow cannot read it. That policy is the control and a setup step of the runbook. R11's selftest cannot see it, and the first step of the trusted workflows reads it through the API and stops if it is open, which detects a mistake and prevents nothing. A fork's head is refused by R6's first step. | p2/01; rule 5 |
| R11 | `ci-template-selftest.yml` checks the new workflow: every job and step has a timeout, actionlint passes, no `pull_request_target`, R6's fork stop is the first step, no secret reaches a pull request's own workflow, the destructive path needs `workflow_dispatch`, `plan-digest` and `allow-destructive`. | `CLAUDE.md` → CI |

### Managed by git (Q3)

| # | Rule | Reference / Next |
|---|---|---|
| R12 | Setting `config.managed-by-git`, tenant scope, `off` (default), `warn`, `block`; `writePermission: CUSTOMIZE_APPLICATION`, exposure `client`. | Decisions Q3 |
| R13 | `block`: a stage 1a access hook on every config type refuses a create, update or delete by `Actor::User` with `403 CONFIG_MANAGED_BY_GIT` unless the write carries p2/31's apply value. It covers every path through the pipeline: resource routes, `_define`, `setting-values`, history revert, nested writes. | Decisions Q3; `CollectionPermission` shows the hook form |
| R14 | Exempt: `Actor::Platform` (migrate, package installs), `Actor::PlatformAdmin`, an item with a non-null `x-kn-personal` field (a user's saved view is not config), and a value of a `local` setting definition, which no apply can write (spec p3/15 C2). | p2/08 Tree membership |
| R15 | While the setting is `block`, a bundle is refused at plan and apply with `403 CONFIG_MANAGED_BY_GIT`: a bundle's content reaches such a tenant through its repository. | D2 |
| R16 | The setting is itself a config value, and a guard setting (p2/31 R49): a PAT alone cannot write it unless a person approved that plan; p2/31 §5's accepted limit applies to a PAT whose owner holds `MANAGE_USERS`. While `block`, only apply or a platform admin can change it (R17). A session admin can run such an apply from a laptop: apply cannot tell CI from a person (D2), so that change is visible in `config-applies`, not prevented. | Decisions Q3 |
| R17 | Break-glass: a platform admin, on a signed-in session (p2/31 R49), writes the value through `/tenants/{id}/setting-values`, the existing route, with history and audit. | p1/04 |
| R18 | `GET /api/ui/manifest` carries the mode. Setup pages show `block` as read-only with a banner naming the repository's job, and `warn` as a banner. The hook, not the UI, is the control. | README row 37; p2/09a |
| R19 | `GET /api/admin/config/state` is a singleton: `{mode, lastApply, changesSinceApply}`. `lastApply` is the latest `config-applies` row with `outcome: applied`; `changesSinceApply` counts `record_version` rows of config types with `change_source <> 'APPLY'` since it. `warn` shows this as the drift, without computing a tree. | Decisions Q3 "shows the drift" |
| R20 | A tenant with no apply yet has `lastApply: null` and `changesSinceApply: null`. | Next |

### Staging

| # | Rule | Reference / Next |
|---|---|---|
| R21 | kn-dev holds a sample tree in `samples/staging-tree/`, and a workflow calling `config.yml` applies it to staging's sample tenant on each pin, then runs `drift`. Base URL and PAT are repository configuration, never in a file (rule 0). The sample tenant is `block`. | README → Staging |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Pull requests replace promotions, approvals and four-eyes. | yes | The reference's approval was not bound to content (bug 15), and a null creator passed (bug 16). A PR approves a commit |
| C2 | Overlays make per-environment values explicit; a promotion copied them. | yes | Guiding rule 10 |
| C3 | No manifest in git. | yes | D1 |
| C4 | No server-side git in Phase 2. | yes | Q4 |
| C5 | Drift compares a head with an environment, for any environment; the reference compared a sandbox with its parent. | yes | Every environment drifts |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `/api/promotions/**`, `/api/environments/{id}/diff` | C1, C5 | `later`, Decisions Q1 |
| Sandbox clone and refresh | Phase 6 | p2/20 §4 |
| Selective promotion | A sealed partial tree in `merge` mode does it; the workflow does not expose it | p2/31 R2 |
| Remote push with a vault PAT | CI holds the PAT | Q4 |

## 5. Decisions

No open questions.

**Q1. May CI ever apply a destructive plan on merge?** **Decided (Craig, 2026-11-06), as recommended.** No. A merge never drops data. A
destructive plan stops, and a person runs the protected `workflow_dispatch` (R7). Not chosen: a
label on the pull request, cheaper and approved by the same reviewer, because the approval then
predates the plan that runs against production.

**Q2. Who can undo `block`?** **Decided (Craig, 2026-11-06), as recommended.** A merged change to the setting, or a platform admin (R16, R17). A
tenant admin cannot switch it off in the UI, so a broken pipeline needs an operator. Not chosen:
letting a tenant admin switch it off, which makes `block` advice, not a control.

## 6. Test map

Draft cases are in `acceptance/config/tests/git-workflow.spec.ts` and `managed-by-git.spec.ts`,
tagged `forSlice('p2/37')`.

| Rule | Test | Where |
|---|---|---|
| R1, R2, R4 | `tests/git-workflow.spec.ts › pull makes a checkout equal the export and keeps other overlays`, `› a new overlay value is refused elsewhere` | black-box |
| R3 | `tests/git-workflow.spec.ts › pull refuses a dirty checkout`, `› pull refuses a symlink`; `kn config_export::pull::tests::pull_owns_items_sidecars_and_one_overlay`, `::writes_and_removes_below_the_handle` | black-box, unit |
| R5, R6, R7, R8, R9, R10, R11, C1, C5 | `.github/scripts/selftest-config.sh` (stubbed `kn`, every branch of `config.yml`) | kn-dev CI |
| R6, R8 | `tests/git-workflow.spec.ts › an applied head plans empty`, `› a UI edit is drift` | black-box |
| R12, R13 | `tests/managed-by-git.spec.ts › block refuses a config write`, `› block refuses a delete and a revert`, `› off and warn allow it` | black-box |
| R13 | `tests/managed-by-git.spec.ts › apply still works under block` | black-box |
| R14 | `tests/managed-by-git.spec.ts › a personal item is exempt`; `core-authz hooks::tests::managed_by_git_platform_actors_are_exempt` | black-box, unit |
| R15 | `tests/managed-by-git.spec.ts › a bundle is refused under block` | black-box |
| R16, R17 | `tests/managed-by-git.spec.ts › a tenant admin cannot leave block`, `› a platform admin can` | black-box |
| R18 | `kn-shell` unit tests for the banner and read-only state; UI case when the setup pages land | unit |
| R19, R20 | `tests/managed-by-git.spec.ts › state counts changes since the last apply` | black-box |
| R21 | `specs/ops/homelab-staging.md` §6 V11 (`.github/workflows/config-staging.yml`) | ops |

## 7. Contracts touched

kn-protocol: the `config-state` resource in `openapi/core/config-plans.yaml`, error
`CONFIG_MANAGED_BY_GIT`, the manifest's `managedByGit` member, the setting definition. kn-core: the
hook, the route. kn-shell: banner and read-only state. kn-dev: `kn config pull`,
`.github/workflows/config.yml`, `.github/scripts/selftest-config.sh`, `samples/staging-tree/`.

## 8. Docs to update

kn-dev `CLAUDE.md` (CI, `kn config`), `acceptance/config/README.md`, a `docs/config-repo.md`
how-to, `specs/ops/homelab-staging.md` §6, this status line.

## Design calls

- **D1. The tree in git has no manifest.** A manifest lists every file's hash and every annotation,
  so two pull requests would conflict and a hand edit would invalidate it. p2/31 R1 therefore
  accepts an authored tree and derives what the manifest would say. Bundles and exports stay
  sealed, where hashes protect a file in transit. There is no `kn config fmt`: a hand-edited
  file that is not canonical plans correctly, and the next `pull` rewrites it.
- **D2. Under `block`, a bundle is refused.** Its content would not be in the repository, so the
  next `drift` would plan to delete it. Applying a tree from a laptop is still possible with a
  PAT and is visible in `config-applies`; apply cannot tell CI from a person.
