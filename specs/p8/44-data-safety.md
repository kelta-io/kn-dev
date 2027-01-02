# P8.44 — Data safety: nothing lost

> **Status:** ⚪ Draft, for Craig's review.
> **Security slice:** every build slice touches listed paths (`kn-files/`, `kn-notify/`,
> `kn-identity/`, `core-authz`, `kn-core/…/migrate.rs`, `internal/`, the module host; §7), so each PR
> waits for Craig's review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-core/`, `kn-files/`, `kn-notify/`,
> `kn-identity/`, `kn-sdk-rust/` (`kn-nats`), `kn-protocol/`, `kn/`, `kn-shell/` (the setup bundle),
> `acceptance/`. **Five PRs, one per build slice (§1)** ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different one.
> **Reference:** none needed. Today's Kelta had an upgrade check (`ci/upgrade-seed.sh`,
> `ci/upgrade-verify.sh`), which 44b replaces. The rest is Kelta Next's own.
> **Source checked:** kn-dev `main` at `60066383d`, on 2027-01-01. §0 says what was tried on a local
> stack and what was only read.

**Depends on:** p1/02, p1/05, p2/31, p2/36, p4/03, p6/03, p6/04, p10/08, p10/13 (all built).
**From the plan:** step C1 of [ops/simplification](../ops/simplification.md) §15.

## 0. Why

Before a tenant's real data moves in, four things must be true: a restored backup is safe to use, an
upgrade does not stop the service, a test workspace cannot write to real people, and "erased" means
erased. None is true today.

**Tried** means seen on a local stack: the published `kn` images of commits `79d413912` (the "old
release") and `dc46fe57e` (the "new release"), with Postgres and NATS. **Read** means read in the code only.

| # | Observation | How checked | Where |
|---|---|---|---|
| E1 | **The files clean-up deletes attachments whose object is missing.** Every 15 minutes it compares up to 100 stored attachments of each tenant with the object store. One that is missing, or has another `ETag`, is marked `DELETING`, and a later run deletes the row. After a restore in which the store lags the database, or a store copied with new `ETag`s, good attachments are lost for ever. Published public photos are unpublished the same way. | read; the test `sweep::it::a_changed_object_is_marked` expects it | `kn-files/…/src/sweep.rs` `compare`; `public_media_sweep.rs` `published` |
| E2 | **An erasure is forgotten by a restore.** `kn erasure reapply` reads the list of erased records from the database that was just restored. An erasure made after the backup is not in it, so the person's data comes back and nothing says so. It also skips erased users. | read | `kn-core/…/kn-core/src/erasure_cli.rs` `TOMBSTONES`, line 81 |
| E3 | **Nothing finishes a restore.** Old sign-in links must be made worthless by giving each tenant a new security number (its *incarnation*). Only a test does that; the docs call it "an operational prerequisite". There is no restore runbook. | read | `kn-core/docs/identity-security.md` F02/F03; `authz_it/identity_security.rs` |
| E4 | **An upgrade stops the service while every pod says it is ready.** When `migrate` adds a system collection, each old pod that is still running refuses to load any tenant's permissions, because it does not know the new one. Signed-in requests then answer `503` after 5 seconds, and readiness stays `200`. This is new: the plan does not have it. | **tried**: `/api/me`, `/api/collections` and `/api/users` went from `200` to `503` within 3 seconds of `migrate`; the new test `upgrade.spec.ts` fails there too | `kn-core/crates/core-authz/src/loader.rs:374` |
| E5 | **A rollback does not work.** The old release's `migrate` puts the old package back but leaves the new collection active, so old pods stay "not ready". Hiding that one row made the same pod ready in 4 seconds. Also new. | **tried** | same |
| E6 | **An old pod that restarts after `migrate` never becomes ready.** It wants the installed package to be exactly its own. | **tried** (`metadata behind: run kn migrate`) | `kn-core/…/kn-core/src/startup.rs` `check_package` |
| E7 | The same pod is also kept out when the new release adds a subject to a stream, because the check wants the same set. | read | `kn-sdk-rust/crates/kn-nats/src/streams.rs` `check`, `buckets.rs` `check` |
| E8 | **One tenant whose package fails keeps every new pod out.** `migrate` records the new package only when no tenant failed. | read | `core-metadata/src/loader.rs` `Loader::run` |
| E9 | **No release is tagged, and no test upgrades one release to the next.** The inventory row for it says `complete`, but names scripts this repository does not have. | read | `git tag -l 'platform/*'`: none; `platform-ops.upgrade-check` |
| E10 | **NATS state has one copy and no setting for more.** An operator can set three by hand on a cluster. Streams keep it, but every `migrate` puts five sign-in buckets (challenges, codes, pending, sessions, tickets) back to one. | **tried** on three NATS servers | `kn-identity/…/src/store/kv.rs`; no setting in `setting-definitions.json` |
| E11 | **A sandbox can mail real people.** kn-notify does not know what a sandbox is, and a sandbox runs its parent's flows (p6/03 Q1). With the platform's relay, which needs no secret of the tenant, the mail goes out. | read | no mention in `kn-notify/`; core already serves `parentTenantId` (`core-tenancy/src/reads.rs:25`) |
| E12 | **Erased values stay in data snapshots.** The function that removes them exists and only tests call it. Calculation inputs hold whole records and have no such function. | read | `data_snapshots.rs:174` `redact`; `0301_calculations.sql` `calculation_subject_input.document` |
| E13 | **Clean-ups are off, and nothing says so.** 13 of the 16 `dry-run` settings are `true` in a new installation, so those jobs only count. The erasure report still names their time limit as the end of the data. It also names the wrong limit for exports, and leaves out snapshots, calculations, LLM calls, bulk results and connector logs. | read; settings counted by script | `core-metadata/src/erasure.rs` `surfaces` (a fixed text) |
| E14 | **Anonymizing a user is written three times.** Only the erasure request does all of it. A purge of an org node and an expired signup leave audit entries readable, write no tombstone and keep stored report data. The signup also leaves the username and phone. | read | `erasure_jobs.rs` `erase_users`; `org_lifecycle/purge.rs`; `internal/portal_signups.rs` `anonymize_expired` |
| E15 | **Any module package can ship a flow**, and the consent screen does not mention it. A flow may name the user it runs as. Without one, a flow on record changes acts as whoever made the change, so a module can do more than the admin agreed to. | read | `flows.json` `moduleWrite: user` (p8/25); `core-modules/src/plan.rs` has no rule for flows |
| E16 | The config plan counts the values a dropped field or collection holds, and neither the CLI nor the setup page shows it. Making a field required gives no warning. | counts read; required **tried** | `config_plan.rs` `annotate_counts`; `kn/src/config_export/plan.rs` `summary`; `PlanView.tsx` |
| E17 | The recovery runbook names `kn ui reset` and `kn config refresh`. The all-in-one binary answers "unrecognized subcommand". | **tried** | `kn-core/docs/runbooks/admin-recovery.md`; `kn/src/cli.rs` |

**What the plan had differently.** O3 is half of the problem: E4 and E5 hit pods that never restart. O4:
only the sign-in buckets lose a hand-set count, not all state. "A field becomes required": records
without a value keep working, also when another field is edited; what fails is a new record without
it, and clearing it. O1's "many objects": one missing object is already deleted, so the
fix is not a threshold. Nothing from the plan's list turned out to be fixed already.

## 1. Scope

Each build slice lands alone, in this order. Each is one PR with its own `forSlice` id.

| Slice | What an operator or admin gets | Plan rows | Gate suites |
|---|---|---|---|
| **44a Restore** | A missing file is reported, never deleted. One runbook and one command finish a restore. The runbooks' commands exist. | O1, O8 | `platform-modules`, new `operate` |
| **44b Upgrade** | Old pods serve during an upgrade and after a rollback. One broken tenant does not block the rest. A test proves it every night. NATS keeps as many copies as a setting says. | O2, O3, O4 | new `operate` |
| **44c Sandbox mail** | A sandbox writes only to its own members. | G5 | `auth` |
| **44d Erasure and clean-up** | Erasing a person reaches every copy. The report is true. One page shows each clean-up, what would go, and a button to turn it on. | G6, G7, D1 | `api`, `ui` |
| **44e Warnings** | A module's flows are in its consent. A config plan says how much data goes. Making a field required says how many records lack a value. | G13 and the plan's two warnings | `modules`, `config`, `ui` |

Inventory rows: `platform-ops.upgrade-check` (from `complete` to `planned`: E9),
`platform-ops.scheduled-backups`, `files.attachments`, `environments.sandboxes`, `core.erasure.anonymize`,
`core.erasure.subject-request`, `core.retention.policies`, `notify.channels`,
`core.modules.install-plan`, `core.storage.schema-migrations`, `cli.metadata-commands`.

**Left out:** O5 (production manifests, guide, alert rules), O6 (export or delete a whole tenant), O7
(idle jobs), O9 (secret rotation, support access), and F1 (one declaration for every tenant table;
R25's list is its first part and moves into it).

## 2. Rules

### 44a Restore

| # | Rule |
|---|---|
| R1 | **A file is never deleted because the store says it is missing or different.** The clean-up's compare step sets `objectState` on the attachment: `missing` or `different`, with the time. The row stays `STORED`. When a later compare finds the right object, the state is cleared. |
| R2 | A download link for such an attachment is `409 ATTACHMENT_UNAVAILABLE` with `meta.reason` `missing` or `different`, so changed content is still never served. A person can delete the attachment as today. Listing it shows `objectState`. |
| R3 | A published public photo whose object is missing or different is withheld in the same way, not unpublished, and is served again when the object is back. |
| R4 | The job's output gains `missing` and `different`. A run that finds any logs one error line with the two counts, and the gauge `files_objects_unavailable{reason}` carries the total for an alert. The steps for gone parents, expired uploads and rows a person deleted stay as they are. |
| R5 | **`kn erasure export --out <file>`** writes every erasure tombstone of every tenant to a new file (mode `0600`): tenant, collection, record id, mode, erased field names, time. No values. It needs only `DATABASE_*`, and works on a database that is being given up or on a scratch copy of the newest backup. |
| R6 | **`kn erasure reapply --from <file>`** first adds the file's tombstones that the database lacks, then erases again as today. It no longer skips `users`: it runs R24's function. Without `--from` it reads the database only, and says that erasures made after the backup are not covered. |
| R7 | **`kn restore finish`** makes a restored database safe to serve. It takes `--erasures <file>` or `--no-newer-erasures`, and exits `2` without one of them, so nobody skips the step by not knowing it. It exits `1` and changes nothing while another session of the platform is connected to the database, or when the installed package is not its own ("run `kn migrate` first"). |
| R8 | It then does these steps, prints a count for each, and can be run again after a failure: (1) a new incarnation for every tenant; (2) R6; (3) ends every sign-in session and refresh token; (4) empties every stream and bucket the platform declares, because they describe a later time than the database (sequence numbers go on); (5) puts an installed rate-limit authority in its existing `RECOVERING` state; (6) writes the platform audit event `platform.restored` with the counts. |
| R9 | It ends by printing what it cannot know: access tokens (PATs) revoked, and users or grants removed, after the backup are active again, and where to look for them. |
| R10 | **The runbook `kn-core/docs/runbooks/restore.md`** covers: what to back up (Postgres with point-in-time recovery, the object store with versions, the encryption key, the identity hash key, the signing keys; not NATS), how to keep an erasure export beside each backup, the order (stop every pod, restore every database to one time, restore the store to that time or later, `kn migrate`, `kn restore finish`, start), what is lost, and what to check. A module with its own database is restored to the same time. |
| R11 | `kn ui reset` and `kn config refresh` exist in the all-in-one binary with kn-core's own code. A test parses every `kn …` command in every runbook with the real command definitions of the binary the runbook names. |

### 44b Upgrade

| # | Rule |
|---|---|
| R12 | **A pod leaves out what a newer release added.** An active system collection that this binary does not know is skipped with its grants, and logged once. Every other collection of the tenant works. The unknown one answers `404`, as it has no route here. A *user* collection that cannot be resolved still closes as today. |
| R13 | **`package_state` keeps the packages it went through, in order.** `migrate` adds its package's hash at the end. When the hash is already in the list, this is a rollback, and the entries after it are removed. A pod is ready when its own hash is in the list. A hash that is not in the list means "run `migrate`", as now. |
| R14 | The stream and bucket checks accept more than the binary declares: extra subjects, a longer age, a larger size, more copies. Less is refused, as now. |
| R15 | **A rollback is: run the older release's `migrate`, then start its pods.** Both work after any upgrade whose migrations follow Q5's rule. |
| R16 | **A tenant whose package fails.** `migrate` goes on with the other tenants, names each failed tenant with its error, and exits `1`; old pods keep serving everyone (R12, R13). To go on without that tenant, an operator suspends it and runs `migrate` again: a `SUSPENDED` tenant that fails is a warning and blocks nothing. It cannot be made `ACTIVE` until a `migrate` has installed its package (the existing `503 PACKAGE_NOT_CURRENT`). |
| R17 | **The upgrade test** (suite `acceptance/operate`) runs: previous release with data → new `migrate` → requests to the old pod → restart it → new pod → data is still there → a write → old `migrate` → old pod → that write is there. "Previous release" is the newest `platform/v*` tag's image, else the image `distribution.yaml` pinned before the current one. It runs nightly, and by dispatch for a chosen pair. |
| R18 | The first platform release is tagged with `release.yml` as it is, on the first pin whose gate passes after 44b. From then on each tenant-facing deploy is a tag. |
| R19 | **One setting for copies:** `events.replicas` (platform; `1`, `3` or `5`; default `1`). `kn migrate` and `kn streams sync` apply it to every stream and bucket of every service, kn-identity's too. When the cluster has too few servers, the command exits `1`, names the setting and changes nothing. Nothing else ever lowers a count. |

### 44c Sandbox mail

| # | Rule |
|---|---|
| R20 | **One setting says who may be written to:** `notify.delivery.mode` (platform, tenant). `live`: everybody. `members`: only active users of this tenant. `capture`: nobody; the log shows what would have gone. The default is `live`, and in a sandbox `members`. A sandbox's value is never copied or refreshed from its parent. |
| R21 | It is checked when a message is about to leave, in each worker that sends one (mail, SMS, chat, push), so no caller can go round it and a changed mode also covers what is already queued. The in-app inbox stays inside the platform and is not affected. In `members`, mail needs an address and SMS a number that belongs to an `ACTIVE` user of the tenant; push goes to members only, as now; a chat channel is not a member. |
| R22 | A held message ends `SUPPRESSED` with the reason `delivery-mode`, and the delivery log shows it. A flow step sees the same answer as for any suppressed message. |
| R23 | Mail that lets a person sign in (`kn-identity`'s invitations, resets and codes) always goes out: somebody in the sandbox asked for it by hand. When core cannot say whether a tenant is a sandbox, the message waits and is tried again, as in any outage. |

### 44d Erasure and clean-up

| # | Rule |
|---|---|
| R24 | **One function anonymizes a user.** The erasure request, the org-node purge, the expired signup and R6 call it. It clears email, username, names and phone, makes the audit entries unreadable (`audit_chain` redaction), writes the tombstone, forgets stored report data and emits `user.anonymized`. A scan test allows no other SQL that clears those columns. |
| R25 | **One list names every store that holds copies of record values**, as data beside the erasure code: its tables, whether an erasure clears it now or a clean-up ends it, and which clean-up. A test reads the migrations of every service and fails for a table with a `jsonb`, `bytea` or free-text column that is in neither this list nor a short list of exceptions with reasons. |
| R26 | An erasure clears at once each store that can be found by record id: today's ones, and data snapshot items and calculation inputs (if Q1 keeps them). A cleared snapshot item keeps its key and digest (p10/07 R27). The other stores end with their clean-up. |
| R27 | **The report is built from that list, never from fixed text.** For each kept store it gives `retainedBy` (the setting), `cleanup` (the job type), `armed` and `retainedUntil`. When the clean-up is off, the state is `kept`, `armed` is `false` and `retainedUntil` is `null`: nobody is promised a date that will not come. |
| R28 | **Each clean-up describes itself.** A job type that deletes by age has `cleanup: {deletes, windowSetting, switchSetting}` in its seeded row, in module packages too. A test requires it for every setting whose key ends in `dry-run`. |
| R29 | `GET /api/admin/clean-ups` lists them: name, what it deletes, the window, `armed`, whether the switch is guarded, and the last run's time and `matched`, `deleted` and `remaining` counts. It is read-only, needs `VIEW_SETUP`, and reads the job types, the settings and the job runs. Nothing new is stored. |
| R30 | **The page Setup → Clean-ups** shows each one in words: "Off. 12,400 rows are older than 90 days and would go", or "On. 310 rows went last night". "Turn on" shows the count, then writes the existing switch setting. A clean-up that has not counted yet offers "Count now", and can be turned on only after a count. A guarded switch keeps its rule: a signed-in session, never a PAT. |
| R31 | The erasure request's page and the retention policies page say "n clean-ups are off" with a link, when a store they name depends on one. |

### 44e Warnings

| # | Rule |
|---|---|
| R32 | **A flow in a module package never names a user.** A `runAs` in it is the plan blocker `PACKAGE_FLOW_RUN_AS`. So a packaged flow whose trigger needs one (a schedule, a webhook) arrives turned off, and the admin who turns it on chooses the user. |
| R33 | **The consent lists the rest.** It gains `flows`: for each packaged flow its name, trigger, the collection or event it listens to, the tools it uses, whether it starts turned on, and that it acts as the person who caused it. In an upgrade, a new flow, another trigger or another tool is widening, so it needs consent again. The platform's own packages, installed by `migrate`, are not affected. |
| R34 | **A plan shows what it already counts.** The CLI's summary (so the pull request comment too) and the setup page's plan show the stored values beside each drop: `delete fields invoice.note (destructive): drops 1,204 values`. |
| R35 | **A field that becomes required.** A config plan's `meta` gains `requiredViolations`: for each field step that turns `required` on, how many records have no value: `{type, key, count, complete}`, bounded by the existing setting `config.plan.condition-check-max-records`. It informs and never blocks. The CLI and the plan page show it. |
| R36 | The field panel in Setup shows the same before it saves, with a filtered list request: "212 records have no value. They stay as they are. New records must have one." |

## 3. Deliberate changes

| # | Change | Why |
|---|---|---|
| C1 | Amends p6/04 C12 step 4: a missing or different object no longer removes the attachment (R1). | It was a safety net against changed content. Withholding gives the same safety and can be undone; deletion cannot. |
| C2 | Amends p10/08 R40: the tombstones in the restored database are not enough; the export travels outside it (R5, R6). | A backup cannot know what came after it. |
| C3 | Amends p1/02 C16 and R20: "my package is installed" becomes "my package was installed on the way here" (R13). | Schema checks already accept a newer one. |
| C4 | Amends p6/03 Q1: copied automation still runs in a sandbox, but its messages reach members only (R20). | The decision weighed calls that need a secret. Platform mail needs none. |
| C5 | Amends p10/08 R26 and R39 (R27), and p10/07 R27's missing caller (R26). | The report must be true. |
| C6 | Amends p8/25's `moduleWrite: user` on flows with two limits (R32, R33), as p6/01 C9 did for validation rules. | p4/03 C7 refused flows because they run as people. |

**Not chosen.** *A threshold for "many missing objects"*: any number is a guess, and below it files are still
lost. *A new clean-up engine or a new table of runs*: job types, settings and job runs hold all of it.
*An automatic suspension of a failed tenant*: see Q4. *A quiet mode in the database that holds pods back
after a restore*: a restored database cannot tell that it was restored, so the order in the runbook
and R7's refusal do that job.

## 4. Not ported

`ci/upgrade-seed.sh` and `ci/upgrade-verify.sh` tested one version step of the Java platform. R17
replaces them with a test that also restarts, rolls back and reads during the upgrade.

## 5. Open questions

- **Q1. Calculation runs and data snapshots: keep or remove?** (plan Q9) *Remove both*, unless the
  out-of-tree module will adopt calculation runs or you want reports "as of" a date. Nothing in the platform
  uses them. If they go, R26 shrinks to today's stores. If they stay, 44d calls the snapshot function
  that exists and adds the same for calculation inputs.
- **Q2. Must this step and step C2 be finished before any tenant's real data moves in?** (plan Q14)
  *Yes for 44a to 44d.* 44e can follow: it prevents surprises, not loss.
- **Q3. Should clean-ups be on in a new installation?** *No, as today.* A first look at the count belongs to a
  person, and R27 and R31 now say when one is off. The other choice is to turn on the pure logs (job runs,
  flow runs, mail log) from the start.
- **Q4. A tenant's package fails during an upgrade. Who closes that tenant?** *A person* (R16): the
  upgrade stops, everybody keeps working on the old pods, and the operator decides. The other choice is
  that `migrate` suspends the tenant itself, so the upgrade goes on at the cost of one tenant's outage.
- **Q5. When must a migration stop breaking the previous release?** (plan Q17) *On the day the first
  tenant's data is imported.* Until then R17's test reports a break and blocks nothing. From that day it
  blocks a release, and a check refuses a migration that drops or renames in one step.
- **Q6. May a sandbox ever write to people outside it?** *Yes, when its admin sets `live`* in a signed-in
  session. The change is audited like every setting. The other choice is that only the platform's operator may.

## 6. Test map

`operate` is the new suite `acceptance/operate/`: it starts its own stacks, is no gate suite and runs only
with `KN_OPERATE=1`. The other acceptance cases are `forSlice('p8/44a')` to `forSlice('p8/44e')`.

| Rule | Test | Where |
|---|---|---|
| R1, R4 | `kn_files::sweep::it::{a_missing_object_is_reported_and_kept, a_different_object_is_reported_and_kept, an_object_that_returns_clears_the_state}` (replace `a_changed_object_is_marked`) | kn-files DB |
| R2 | `files-store-loss.spec.ts › a file the store lost is kept and says so`; `kn_files::api::it::an_unavailable_attachment_gives_no_link` | platform-modules; kn-files DB |
| R3 | `kn_files::public_media_sweep::it::a_missing_derivative_is_withheld_not_revoked` | kn-files DB |
| R5, R6 | `restore.spec.ts › an erasure made after the backup is made again`; `kn_core::erasure::cli::it::{export_holds_no_value, reapply_from_a_file_adds_its_tombstones, reapply_covers_users}` | operate; kn-core DB |
| R7 | `restore.spec.ts › finish refuses without an answer about newer erasures`, `› finish refuses while a pod is connected` | operate |
| R8 | `restore.spec.ts › after finish, an old session has ended and sign-in works`; `kn_core::restore::it::{each_step_can_run_again, a_new_incarnation_for_every_tenant, streams_are_emptied_and_numbers_go_on}` | operate; kn-core DB |
| R9, R10 | `restore.spec.ts › the runbook's commands, in its order, bring a restored stack up` | operate |
| R11 | `kn/tests/runbooks.rs › every_command_in_a_runbook_parses` | kn |
| R12 | `upgrade.spec.ts › the old pod answers signed-in requests after the new migrate`; `core_authz::loader::it::an_unknown_system_collection_is_left_out_with_its_grants` | operate; kn-core DB |
| R13 | `upgrade.spec.ts › an old pod that restarts becomes ready`; `kn_core::startup::tests::{an_installed_then_passed_package_is_ready, a_package_never_installed_is_not}` | operate; kn-core DB |
| R14 | `kn_nats::streams::tests::{extra_subjects_are_accepted, a_missing_subject_is_refused}`, the same two for buckets | kn-sdk-rust |
| R15, R17 | `upgrade.spec.ts › data written before is there after`, `› a rollback serves, with what the new release wrote` | operate |
| R16 | `core_metadata::loader::it::{a_failed_tenant_is_named_and_stops_the_install, a_suspended_tenant_that_fails_is_a_warning}`; `core_tenancy::it::a_tenant_behind_cannot_be_activated` | kn-core DB |
| R18 | `git tag -l 'platform/v*'` lists one; the PR that closes 44b links it | by hand |
| R19 | `replicas.spec.ts › every stream and bucket follows the setting, also after migrate`, `› too few servers changes nothing` | operate |
| R20–R23 | `sandbox-delivery.spec.ts › a sandbox's mail to somebody outside is held, and the log says why`, `› a member gets theirs`, `› an invitation still goes out`, `› the parent's own mode is not copied`; `kn_notify::delivery_mode::tests::*` (one per channel and mode) | auth; kn-notify unit |
| R24 | `kn_core::users::anonymize::it::{purge_redacts_the_audit, expired_signup_clears_every_personal_field, each_caller_leaves_a_tombstone}`; the scan `only_one_place_clears_a_user` | kn-core DB |
| R25 | `kn_core::erasure::stores::tests::every_table_with_values_is_declared` | kn-core unit |
| R26 | `erasure-copies.spec.ts › an erased value leaves the data snapshots too` (goes if Q1 removes them) | api |
| R27 | `erasure-copies.spec.ts › the report does not promise a date for a clean-up that is off` | api |
| R28, R29 | `clean-ups.spec.ts › every clean-up is listed with its switch and its last count`, `› a reader without setup access is refused`; `core_jobs::tests::every_dry_run_switch_has_its_clean_up` | api; kn-core unit |
| R30, R31 | `clean-ups.spec.ts › a clean-up is turned on after its count is shown` | ui |
| R32, R33 | `packaged-flows.spec.ts › a packaged flow that names a user is a blocker`, `› the consent lists a packaged flow`, `› an upgrade that adds a flow needs consent again` | modules |
| R34 | `plan-warnings.spec.ts › the CLI prints how many values a drop removes`; `PlanView.test.tsx › shows the count beside a drop` | config; setup unit |
| R35 | `plan-warnings.spec.ts › a field that becomes required counts the records without a value` | config |
| R36 | `FieldDialog.test.tsx › says how many records lack a value before it saves` | setup unit |

## 7. Contracts touched

- **44a:** kn-files' OpenAPI (`objectState`, `ATTACHMENT_UNAVAILABLE`) and its sweep's output schema; audit catalog:
  `platform.restored`. Security paths: `kn-files/`, its package.
- **44b:** `package_state` (one migration), setting `events.replicas`. Security paths: `core-authz/`,
  `kn-core/…/migrate.rs`, `kn-identity/`, listed `kn-nats` files.
- **44c:** setting `notify.delivery.mode`, the suppression reason `delivery-mode`, `sandboxes.excluded-settings`
  gains the key. Security path: `kn-notify/`.
- **44d:** `surfaces` in the erasure request's schema, `cleanup` in `job-types`, `GET /api/admin/clean-ups`, one
  route and menu entry. Security paths: `core-authz/`, `internal/`, the seeded routes.
- **44e:** `tenant-module-plan.v1` (`consent.flows`, `PACKAGE_FLOW_RUN_AS`), `config-plan.v1`
  (`meta.requiredViolations`). Security path: the module host.

**For the implementer.** Until the first tenant moves, no step needs a two-release migration. Start 44b with
R17's test and watch it fail on E4; it will probably show more of the same kind. Two
published images on an empty volume are enough to run it on a laptop.

## 8. Docs to update

`kn-core/docs/runbooks/` (new `restore.md`; `erasure.md` → Restore; `admin-recovery.md`; `jobs.md`),
`kn-core/docs/identity-security.md` (F02/F03), `.claude/docs/kn-binary.md`, `.claude/docs/distribution.md`,
`.claude/docs/stacks.md`, `kn-files/CLAUDE.md`, `kn-notify/CLAUDE.md`, `kn-core/docs/metadata-package.md`
(`cleanup`), `acceptance/README.md` and each suite's `README.md`, the specs index, this status line.
