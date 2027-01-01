# 2. The life of a configuration change (solution builder)

Repo read: origin/main at 5700f045f. Read only: nothing was built, run or tested. "VERIFIED" means read in code or in a
built spec, not observed running. Paths are relative to the repo root.

> **Correction by the lead reviewer, tested on a local stack at `5700f045f`.** Gap 1 does not hold for an ordinary object. Changing
> `idPrefix` is refused at plan with `409 IN_USE`, in `merge` and in `full` mode, because the built-in fields `createdAt`, `createdBy`,
> `updatedAt` and `updatedBy` are not in the tree; naming them is refused too (`ITEM_NOT_WRITABLE`). The table was untouched. What remains
> is an unclear error where the spec promises `immutable`. Gap 7 holds in part: a type change plans as `replace (destructive)` and holds a
> count it does not print, but `--allow-destructive` with a token is refused (`403 DESTRUCTIVE_NEEDS_SESSION`), so a person must approve it.

## (a) The answer in five lines

1. The engine is right: one plan/apply for CLI, git, packages, sandboxes and agents, atomic with its DDL, bound to a digest.
2. The path around it is not joined up. Sandbox, git, environments, reference data and approvals were each built alone, and no document walks a feature from a sandbox to production.
3. Four joints break an ordinary project: almost no value can differ per environment, a sandbox's "Save to git" can undo other people's merged work and carries the developer's email as `runAs`, some items cannot go through git at all, and the plan says nothing about existing rows.
4. Two edits destroy data with only the word "(destructive)": changing an immutable attribute such as `idPrefix` recreates the table, and a type change or rename drops the column.
5. The fix is mostly joining: mark environment fields, save from the sandbox's base commit, put data facts in the plan, allow seed data beside the tree, and write one runbook. No new subsystem is needed.

## (b) The journeys

### 1. A place to build

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Sandbox from production's configuration | `/setup/sandboxes` or `kelta sandbox create`: a child tenant, configuration copied by a plan/apply job. Quota by tier (0 on the lowest) | WORKS | specs/p6/03 |
| Local stack | `docker compose up --build --wait` compiles everything in release mode (16–28 min by its own doc). CI publishes images per commit, but the quick start does not pull them | PARTLY | .claude/docs/stacks.md; README |
| Load my repo into a local tenant | `kn config plan` then `apply --mode full`. No quick start for a solution builder says so | PARTLY (undocumented) | docs/config-repo.md; kn/src/config_export/ |
| Production-like data | A sandbox "holds no records"; no masked copy, sample set or seed folder outside a bundle. Searched: mask, anonymi, sample, demo, production data | MISSING | specs/p6/03; specs/p2/30:136 ("Masking is `later`") |
| Automation in a sandbox | Active flows and jobs are copied active and run there. Credentials arrive without secrets, but unauthenticated outbound calls are sent. Owner's decision | WORKS, document it | specs/p6/03 Q1 |
| Bring a sandbox up to date | Refresh makes it equal to the parent and deletes the sandbox's own changes. Nothing keeps them | PARTLY | specs/p6/03 C18 |

### 2. Making the change

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| UI, files, or agent | Setup pages; `kelta config apply <file>`; setup MCP server at `/admin`, which plans and drafts | WORKS | specs/p5/20, p8/06 |
| Unfinished drafts | Per type: views `published`, flows and lifecycles `active`, agent-made flows inactive. No draft of several items together | PARTLY | ui-views.json:65; specs/p3/02 C5 |
| Two people at once | Two sandboxes, then git. See step 3 for what goes wrong | PARTLY | – |
| Keep one feature's changes together | No such object. The state route counts changes since the last apply but does not list them; Save to git takes the whole tenant | MISSING | specs/p2/37 (`config/state`); specs/p3/15 |
| Try it | Test run of an inactive flow, report preview and check, document and form preview, formula check, decision-table evaluation, connector and credential tests | WORKS (by hand) | kn-core/docs/flows.md:164; kn-protocol/generated/agent-surface.json |

### 3. Into git

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Save to git | Compares the whole export with the *current* base branch head; files the export lacks are removed. One rolling branch and PR per environment name | PARTLY | core-config-git/src/compare.rs, push.rs |
| Two sandboxes saving | Both default to environment `default`, so they share one save branch and the second gets `GIT_BRANCH_MOVED` | PARTLY | specs/p3/15 C7; setting `config.git.environment` |
| A colleague merged after my sandbox was copied | My save proposes to delete or revert their work. Only the PR diff shows it | MISSING (joint) | compare.rs: removed = managed file in head, not in export |
| Names from the sandbox | The copy rewrites unknown `runAs` and approver emails to the sandbox owner. Save to git writes those into the repo | MISSING (joint) | core-config/src/copy.rs; specs/p6/03 C11 |
| Workaround | On the CLI: branch at the commit the sandbox was copied from, `kn config pull`, commit, let git merge. Still carries `runAs`. Undocumented | BY HAND | kn/src/config_export |
| Is the diff readable? | Yes: one file per item, named by key, templates as sidecars. PDFs and images are base64, so not readable | WORKS | specs/p2/20 |
| PR checks | Plan per environment as a PR comment, with action, type, key and counts of steps | PARTLY | .github/workflows/config.yml |
| Automatic tests | Only decision tables have tests (`tests` in the item, run at save, plan, apply and by `kn config test decision-tables`). config.yml does not call that command. None for flows, rules, permissions or forms | PARTLY | kn-core/docs/config-types.md; specs/p2/37 |

### 4. To another environment

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Ids that differ | Files use natural keys; ids never appear | WORKS | specs/p2/20 |
| Values that differ | Overlay files `environments/e~<env>.json` are built, but the only value marked environment-specific is one CORS setting | MISSING (data, not code) | kn-edge/package/platform/setting-definitions.json:568; core-metadata/src/schema.rs:349 |
| Secrets | Never in the tree. Each environment's are typed once; changing a credential's binding property clears its secret | WORKS | specs/p3/05 C7 |
| Flow and job `runAs` | An email that must be an active user in the target, the same in every environment | BY HAND | specs/p3/02 D13 |
| Approval process naming a user | Cannot be planned: `REFERENCE_UNRESOLVED`, recorded as a known gap. Approvers by record field, reach or manager work | MISSING | specs/p2/31:444; approval-process.v1 (`x-kn-ref` to `users`); core-config/src/plan.rs:1491 |
| A process with `fieldUpdates` on a new collection | Needs two applies (known gap) | BY HAND | specs/p2/31:444 |
| A new or widened connected app | The workflow's token is refused, even with an approval: `CONNECTED_APP_NEEDS_SESSION`. Someone signed in must apply it | BY HAND | core-authz/src/hooks.rs:478–545; specs/p5/08 C3a |
| Order dev, test, production | `needs:` between calls of the reusable workflow | WORKS | specs/p2/37 |

**What travels and what does not**

| In the tree | Not in the tree: do it again in each environment | Deliberately local |
|---|---|---|
| Collections, fields, picklists, validation rules, lifecycles, seal rules, decision tables | Users, and who has which profile | Credential and connected-app secrets |
| Profiles and their system, object and field permissions | Org nodes, assignments, node domains, node setting values, entitlements | The six `config.git.*` settings |
| Flows, flow tools, scheduled jobs, approval processes | Calendars, calendar days and rules, cut-off rules, period schedules | Personal views, menus, settings and reports |
| APIs, connectors, egress hosts, credentials (name, type, non-secret properties), connected apps (no client id) | FX rates | `protected` and platform-exposed settings: platform admin sets them |
| OIDC providers, sign-in methods (tenant-wide) | Field definition sets (has `kelta config seed pull`) | Node-bound providers and methods |
| Message, document and form templates with assets; notification categories; channel providers | Every reference record in the tenant's own collections | Report shares |
| Views, routes, menus, themes, labels, record actions, list views (shared) | Legal holds, email suppressions | History and audit |
| Metrics, workspace reports, LLM models, prompts, recordings | Installed modules and their consent | |
| Settings (tenant and profile), quotas by member or node, retention and erasure rules, added currencies | **Installed bundles**: unedited bundle rows are not exported, and git does not say which bundle is needed | |
| Node types, node templates, reach relations, snapshot specs | **Deletions of packaged rows** (no tombstone, specs/p2/31 R43) | |

A joint to note: an in-tree item can need a not-in-tree row. A scheduled job names a calendar by key (scheduled-jobs.json:140), so an apply refuses `reference` until someone loads the calendar.

### 5. Against real data in production

"Plan" is what a person sees in the CLI, the PR comment or the page. Row counts exist only on drops, only inside
`plan.json` (core-authz/src/config_plan.rs:1413); no screen or comment prints them (kn/src/config_export/plan.rs:248; PlanView.tsx).

| Change | Plan shows | What happens to existing rows | Verdict |
|---|---|---|---|
| Add a required field | create, no warning | Blank rows stay and stay editable; only creates and explicit nulls are refused | PARTLY |
| Change a field's type or target | replace (destructive) | **Column dropped and re-added: every value lost.** No conversion | PARTLY |
| Rename a field or collection | a delete and an unrelated create | **Data dropped.** Names are the keys; change only the display name | PARTLY |
| Delete a field or collection with data | delete (destructive) | Dropped in the apply; `IN_USE` if referenced; no trash or export | PARTLY |
| Change `idPrefix` or another immutable collection attribute | replace (destructive) | **Refused when tested (see the correction above).** Read as: table dropped and recreated. The spec says it must fail as immutable (specs/p10/09 R7); core-config/src/plan.rs:456 and :892 plan a replace | WRONG |
| Narrow a picklist | update | Stored values stay, no count. If a lifecycle uses the option: `IN_USE` at apply | PARTLY |
| Add unique or a range key | update | Duplicates fail the whole apply, atomically. The runbook says to find overlaps with hand-written SQL | PARTLY |
| Add a validation rule | create | Judged at each row's next edit, so every edit of an old bad row is refused until fixed. No count | PARTLY |
| Change a formula | update | Computed on read: nothing to backfill | WORKS |
| Change a derived field | update | Old rows keep old values; re-send the source with a bulk job (specs/p8/16 Q2) | BY HAND |
| Add or change a rollup | update | All parents recomputed inside the apply, holding a lock on the child table (core-metadata rollups.rs:763), within a 120 s deadline only the platform can raise | PARTLY |
| Remove a lifecycle state in use | update | `409 IN_USE` with a count, at apply, not at plan | PARTLY |
| Edit a flow with runs in progress | update | A run keeps the version it started with. Same for started forms | WORKS |
| Tighten permissions | an access entry (destructive) | Needs an approval; effective after the apply | WORKS |
| Edit one decision-table row | access (destructive) | Needs a human approval for every row edit | ROUGH |
| Ship a data change with the config change | – | No step exists. Bundle `seed/` inserts only. Bulk jobs (with dry run) are in the record UI and API, with no `kelta` command | MISSING |

### 6 to 8. Drift, undo, approval

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Notice a direct production edit | CI `drift` names keys. The daily job and the git page give counts only | PARTLY | specs/p2/37; specs/p3/15 |
| Merge a hotfix back | `kn config pull` and a PR, or production's Save to git | WORKS | docs/config-repo.md |
| A hotfix nobody merged back | The next merge reverts it. A plain update (a view, a flow body) is not destructive, so it goes through unattended | PARTLY | specs/p2/31 R18 |
| Forbid direct edits | `config.managed-by-git: block`; a platform admin is the break-glass. It also refuses bundles | WORKS | specs/p2/37 |
| Partial failure | One transaction: all or nothing. Changed since the plan: `PLAN_STALE` | WORKS | specs/p2/31 R30 |
| Undo an apply | `git revert` and merge, or `_revert` one item at a time in the UI. A dropped column's data is gone | PARTLY | docs/config-repo.md:102 |
| Who changed what | History and diff per item, setup audit page and `kelta audit config`, apply log with apply id and approver | WORKS | specs/p2/30; kn-protocol/openapi/core/config-audit.yaml |
| Who may apply to production | GitHub Environment reviewers, plus a config approval for destructive plans. Anyone with the setup permission may edit directly unless `block` | PARTLY | docs/config-repo.md; specs/p2/31 R50 |
| Three approvals | The PR (people review); config approval (lets a token apply one digest); operation plan (a person releases their agent's action). Different jobs, explained nowhere together | WORKS, undocumented | specs/p8/06, p5/15 |
| Four eyes without git | Not built; ROADMAP.md:305 names it | MISSING (accept) | specs/p2/31:153 |

### 9 and 10. Removing and reusing

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Remove a feature | Delete its files; a full plan deletes them; `IN_USE` catches what still refers. You must know which files | PARTLY | specs/p2/31 |
| Reuse across tenants | `kn config bundle pack`, then install on the packages page with a plan. Seeds insert once | WORKS | specs/p2/36 |
| Upgrade a customised bundle | Tenant edits kept, dropped unedited items deleted. A kept item is not told that the bundle has newer content | PARTLY | specs/p2/36 |
| Uninstall a bundle | Not built, by decision | MISSING (accept) | specs/p2/36 C5 |
| Same bundle on a newer platform | Refused when the schema of a type it holds changed, so it must be packed again | PARTLY | core-config/src/tree.rs:251; samples/README.md |

## (c) Ranked gaps

| # | Gap | Importance | Smallest fix | Size | Security path | Confidence |
|---|---|---|---|---|---|---|
| 1 | **Not confirmed when tested, see the correction above.** Changing `idPrefix` (or any immutable collection attribute) in git drops the table | ROUGH after the test (unclear error) | Refuse a `replace` of a collection at plan; add the missing test | S | no | VERIFIED in code, not run |
| 2 | Overlays hold one value. API base URLs, credential properties, egress hosts, LLM models, OIDC issuers, app redirect URIs, connector mode and `runAs` are the same everywhere | SERIOUS (blocks dev, test, production with integrations) | `"environment": true` on those fields and regenerate schemas. Egress host is a key, so it needs its own answer | M | some definitions are: check | VERIFIED |
| 3 | Save to git from a sandbox can remove others' merged work and writes the developer's email into `runAs` and approvers | SERIOUS | Record the base commit on the sandbox; commit on top of it and let git merge; keep the repo's value for rebound fields; default the environment name to the sandbox's | M | yes (`core-config-git`, `core-authz`) | VERIFIED in code; effect not run |
| 4 | An approval process that names a user cannot be planned | SERIOUS | Treat a `users` reference like `runAs`: check it at apply, not in the graph. With gap 2, an overlay value | S | core-authz part: yes | VERIFIED |
| 5 | The plan is silent about existing rows, and hides the counts it has | SERIOUS | First print the drop counts in the CLI, PR comment and PlanView (S). Then extend the existing `conditionViolations` scan to blanks in a required field, duplicates, rule failures, options and states in use, rollup size (M) | S + M | yes (`core-authz`) | VERIFIED |
| 6 | No data step with a change, and reference data is rebuilt by hand | SERIOUS | Allow the bundle's `seed/` folder beside a repo tree; add `kelta bulk-jobs`; document expand, fill, contract | M | yes (apply) | VERIFIED |
| 7 | Type change and rename lose data, with no safe path offered | SERIOUS | Label the step "loses N values" and name the safe way: new field, fill, switch, remove. Flag a delete and create of the same type as a probable rename | S | no | VERIFIED |
| 8 | An environment's prerequisites are not listed: bundles, modules, secrets, users, calendars | SERIOUS | A `requires` block in the repo (the bundle format has one) and a "missing here" list in the plan | M | yes | VERIFIED |
| 9 | No automatic tests except decision tables, and CI does not run those | SERIOUS | Call the command in config.yml (S). Then an embedded `tests` list for validation rules and lifecycle guards (M). For flows, a documented test run in the test environment | S + M | workflow file: yes | VERIFIED |
| 10 | A rollup on a large table can never be applied: 120 s limit, lock on the child | SERIOUS at scale | Fill by a background job after the commit, with a "filling" state | M | no | VERIFIED in code; no timing measured |
| 11 | Connected apps cannot go through the workflow | ROUGH | Accept and document; say so at plan, not at apply | S | yes | VERIFIED |
| 12 | An unmerged production hotfix is overwritten unattended | ROUGH | Stop, or mark, a step whose item changed in the target since the last apply (the count exists). Show keys in the drift result | S | yes | VERIFIED |
| 13 | No one-step undo | ROUGH | "Plan the reverse of apply N" from history's apply id; dropped data stays lost and the plan says so | M | yes | LIKELY feasible |
| 14 | Refresh discards work; a sandbox starts with no data | ROUGH | Document git as the way to keep work; let create take a seed folder (gap 6). Do not build a masked production copy now | S | yes | VERIFIED |
| 15 | Bundles break on a platform schema change; no "newer content" flag | ROUGH | Compare by compatibility, not hash equality, or re-pack on release | M | no | VERIFIED |
| 16 | The path is undocumented: sandboxes, feature branches, three approvals, two CLIs (`kn config` for whole trees, `kelta config` for items), local start | SERIOUS for its size | One page, "From idea to production", linked from the sandbox, git and packages pages; the quick start pulls published images | S | no | VERIFIED |

**Accept and only document:** four eyes inside the platform (drop the ROADMAP row: the PR does this), bundle uninstall, automation running in sandboxes, secrets by hand, GitHub as the only host, formulas needing no backfill.

## The smallest set that makes one path

1. **Stop data loss:** gaps 1 and 7, and the S half of 5. Small, and first.
2. **Make promotion true:** gaps 2, 3 and 4. Without these, a project with one integration and two developers does not work.
3. **Make data part of the change:** the M half of 5, then 6 and 8.
4. **Write the page:** gap 16, with the in-tree table above as its checklist.

Everything else can wait for the first real tenant.

### The ideal feature flow, from existing parts

A "feature" should be **a git branch and a sandbox**, not a new object. The git branch is the change set.

1. *New feature* on the sandbox page: creates the sandbox, records the repo commit it came from, names the branch, loads seed data. (Sandbox job, plus base commit and seed.)
2. Build by page, file or agent. The sandbox page lists what changed since the copy. (The state route already counts it.)
3. *Save to git* commits only those changes on the recorded commit and opens one PR per feature. Git merges; conflicts are in item files.
4. The PR shows, for test and production: what changes, which rows are affected, what is missing there. Decision-table and rule tests run.
5. Merge applies to test, then production behind a reviewer. A destructive plan asks for its approval, as now.
6. Data goes with it: seed rows in the same PR; large fills as a bulk job named in the PR. Removing the old field is a second, later PR.
7. Close the feature: archive the sandbox. Undo is the reverse plan of that apply.

In the UI this is one **Changes** area joining today's git, sandboxes, packages, audit and apply-log pages, which are separate.

## (d) What is complete: do not touch

- One plan/apply engine, atomic with DDL, digest-bound, refusing stale plans, with access changes listed apart.
- Files by natural key that round-trip exactly; secrets never in the tree; overlay code that only lacks marked fields.
- `IN_USE` protection; flow runs and forms pinned to their version; lifecycle states protected by a count.
- History, diff and revert per item; setup audit; apply log with approver.
- `managed-by-git` modes; config approvals bound to one digest and used once, the approver's rights rechecked.
- Bundle provenance that keeps tenant edits; sandboxes as child tenants with no copied users, records or secrets.
- Decision-table tests: the pattern to extend.

## (e) What I did not look at

- Nothing was run: the `idPrefix` table drop, the Save to git deletion and the rollup limit come from code. Test the first before quoting it.
- Whether an export or sandbox copy of a tenant that *already holds* a process naming a user fails as a whole: LIKELY from plan.rs:1491, not confirmed.
- Whether a saved sandbox also proposes removing sign-in method files (excluded from the copy, specs/p6/03 C10): LIKELY.
- Module packages (code), platform upgrades, backup and restore, the native app, accessibility of the setup pages, and the setup pages' usability in detail.
- The reference product's promotion feature beyond what the specs quote. Performance figures: none were measured.
