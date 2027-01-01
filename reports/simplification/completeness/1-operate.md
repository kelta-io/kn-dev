# Journey review 1: the platform operator

Read at `5700f045f` (2027-01-01). Code and documents were read; nothing was built, run or measured.
Verdicts: WORKS (I read the code path), PARTLY, MISSING, BY HAND, UNBUILT SPEC.

## (a) The answer in five lines

1. **Inside one running installation the parts are strong**: role checks, outbox, readiness, most key rotations, audit chain, provisioning. Operating it over time is not a finished product.
2. **The operator's life cycle is open at both ends.** There is no production install artefact or guide, and no way to export or delete a whole tenant.
3. **The two most dangerous days have no procedure**: an upgrade with real data, and a restore. No platform release has been cut, no N → N+1 test exists, and no restore runbook exists.
4. **The worst problems are at joints.** After a restore, kn-files' sweep deletes attachments whose objects are not back yet. Once `migrate` has run, an old pod that restarts cannot become ready. NATS state has one replica, and losing NATS closes authorization for every tenant.
5. Most fixes join what exists (an install folder, one restore command, one upgrade test, one rules file). Three need real design: tenant deletion and export, cross-tenant support access, and idle-tenant job cost.

## (b) The journeys

### Journey 1. First production install

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Choose a version | Pick a commit whose images exist. Platform tags are designed, but `git tag -l 'platform/*'` is empty | PARTLY | `release.yml`, `distribution.yaml` (no `platform.version`) |
| Get the images | Packages are private according to the staging spec, although the repository is public | BY HAND | `specs/ops/homelab-staging.md` S10 |
| Deploy artefact | Compose only, and it says "Dev only". No chart, kustomization or Terraform in the repository | MISSING | `compose.split.yaml` header; `find` for those files |
| Reuse staging | The shape is reusable (job order, waves, readiness paths, secret list, network policy). The manifests are in a private repository; `staging-deploy.yml` only copies images and rewrites digests there | PARTLY | `homelab-staging.md` S1–S15 |
| Install guide | `README.md` says not to run it in production. "Platform operators" are sent to agent guides | MISSING | `README.md`, `docs/README.md` |
| Roles, database, extension | SQL is documented, and `migrate` refuses a weaker shape. The CNPG example omits `kn_org_root`, which `migrate` requires | WORKS, one doc error | `kn-core/docs/schema.md`; `kn-db/src/migrate.rs:333` |
| Postgres version | Gate and compose use 15, staging uses 18. The spec says neither is evidence for the other | PARTLY | `homelab-staging.md` C10 |
| NATS | `migrate` creates streams and buckets. The specs say "replicas 3 in production", but no code sets it and there is no setting | PARTLY | `p1/09a:808`, `p1/09b:423`; `kn-nats/src/streams.rs:193`, `buckets.rs:61`, `store/kv.rs:97` |
| Object store | S3-compatible. A store without conditional writes is refused, which is good | WORKS | `homelab-staging.md` |
| `kn migrate`, `kn bootstrap` | First tenant, first platform admin, forced password change or claim link | WORKS | `kn/src/cli.rs` |
| First-hour settings | After bootstrap: app origin in the sign-in client and CORS, `platform.public-base-url`, `edge.trusted-proxies`. Missing ones appear later as unrelated errors (no sign-in, `MODULE_SIGNING_UNAVAILABLE`, all clients sharing the ingress address) | BY HAND | `scripts/stack-origin.sh`; its header says it is a dev and test setup step |
| Editing platform settings | The API accepts platform values. The settings screen reads and writes only `tenant` scope | API only | `mfe/setup/src/blocks/config/settings.ts:48,68` |
| Rate limits | Unlimited by default. A finite limit needs a C extension in Postgres, so ordinary managed Postgres cannot use it | PARTLY | `clock-provider/README.md`; `p2/18-clock-source-contract.md` §6 |
| Topology, sizing, HA | Two topologies exist. No guidance on when to use which, replicas, connections or failover. Inventory row planned | MISSING | `platform-ops.ha-failover-docs` |

### Journey 2. Platform upgrade with real data

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Cut a release | Requires a passed gate, then tags the commit and images and opens a PR. Never used for a platform version | PARTLY | `release.yml` |
| Know what changed | No release notes, migration list or "needs attention" list | MISSING | searched `CHANGELOG`, `release notes` |
| Run migrations | One advisory lock, 10 s lock timeout, no statement timeout, one transaction each, checksums | WORKS | `kn-db/src/migrate.rs:342-358` |
| Large tables | Some migrations rewrite whole tables, set NOT NULL and build plain indexes in one transaction. No migration uses `CONCURRENTLY` | PARTLY | `0138_p9_06_audit_node.sql`, `0310_audit_store.sql`; grep over `*/migrations/*.sql` |
| Update each tenant | One transaction per tenant, in sequence. A tenant already done is skipped on retry. Tenant edits are kept and reported | WORKS | `core-metadata/src/loader.rs:1421-1522` |
| One tenant fails | The others finish, but `package_state` is not written, so **no new pod becomes ready for anyone** | PARTLY | `loader.rs`; `kn-core/src/startup.rs:59-72` |
| Two versions at once | Running old pods continue. **An old pod that restarts after `migrate` stays not ready**, because its package hash differs | PARTLY | `startup.rs:65-69`; `p1/03` Q20 |
| Create a tenant during rollout | An old pod answers `503 PACKAGE_NOT_CURRENT` | WORKS (temporary) | `core-tenancy/src/provision.rs:32` |
| Roll back | Run the old release's `migrate`, then the old pods. This works only when every migration was additive, and nothing states whether it was | BY HAND | `p1/02` C16, C20 |
| Test N → N+1 | The spec defers it "once kn has a second release". The inventory row says `complete` and cites scripts that are not here | MISSING | `p1/02` R20; `platform-ops.upgrade-check` |
| API compatibility | 180-day sunset policy, headers, lint and a metric for customer app APIs | WORKS | `kn-protocol/docs/app-profile.md` |
| Supported versions | Only the next release gets fixes | ROUGH | `SECURITY.md` |

**Before the first real customer.** The "no expand/contract" practice is written into at least nine
migrations and several specs. It must end on a named date, with a rule, a lint and a test (gap 2).

### Journey 3. Backup, restore, disaster recovery

Searched: backup, restore, point-in-time, PITR, RPO, RTO, disaster, rehearsal, incarnation.

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Back up the database | Left to the operator, with no instruction. Row planned | MISSING | `platform-ops.scheduled-backups` |
| Restore the database | Only after-steps exist, spread over runbooks: `kn erasure reapply`, "restore the database" | PARTLY | `runbooks/erasure.md`, `runbooks/rate-admission.md` |
| Invalidate old credentials | The spec requires a quiet restore, a new "incarnation" and no readiness until then. I found no command or runbook | UNBUILT SPEC | `p2/17:212-216`; `kn-core/docs/identity-security.md` |
| Rate ledger after restore | Point-in-time restore is declared unproved; the operator must create a new authority | BY HAND | `p2/18-clock-source-contract.md` |
| NATS loss | Streams and buckets can be recreated. Sessions and pending sign-ins are lost. Revocation markers are also there (loss effect is an inference) | PARTLY | `kn-identity/.../store/kv.rs` |
| Object store against database | **The sweep compares up to 100 stored rows per tenant per run, every 15 minutes. "Not found" or a different ETag marks the attachment for deletion.** Restoring the database before the objects, or to an empty bucket, deletes attachment rows | PARTLY, dangerous | `kn-files/src/sweep.rs:245-281` |
| Objects newer than the database | No row points to them. The store interface has no list call, so they stay for ever | MISSING | `kn-files/src/store.rs` |
| Master keys | Old keys must be kept while backups use them. Nothing says to back keys up separately or to test that | PARTLY | `runbooks/field-keys.md` |
| Restore one tenant | No. Record history and config revert cover small mistakes. Node offboarding says its export is "not a backup" | MISSING | `p9/12:220` |
| RPO, RTO, rehearsal | None. ROADMAP Phase 7 asks for a rehearsal: pending | MISSING | `specs/p7/README.md` |

### Journey 4. Observability and incident response

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Logs, traces, metrics | OTLP from every service, with a written contract and about 200 metrics | WORKS | `kn-protocol/docs/telemetry.md` |
| Health | Liveness runs no checks; readiness waits for startup tasks | WORKS | `kn-core/src/startup.rs` |
| Tenant-facing logs and dashboards | Built | WORKS | p5/17, p5/18 |
| Operator dashboards, alerts, SLOs | No rule file, dashboard or SLO in the repository. Alert ideas are prose in four runbooks. A readiness report mentions one private staging dashboard, and says alert thresholds and receiver tests are still open | MISSING | searched alert, SLO, pager, Prometheus rule; `reports/production-gate-readiness-2026-12-25.md` |
| Outbox and event failures | Depth and age metrics, `kn outbox dead`, `kn events dead` | WORKS | `runbooks/outbox.md` |
| Stuck or dead jobs | Needs SQL as `kn_platform`. I found no queue depth or failure metric; only retention has a counter | BY HAND | `runbooks/jobs.md`; grep of counters in `core-jobs`, `kn-jobs` |
| Feature runbooks | 21 in kn-core, plus edge, notify, identity and observability pages | WORKS | `kn-core/docs/runbooks/` |
| Infrastructure runbooks | None for database full or failed over, NATS lost, failed upgrade, restore, identity or edge down | MISSING | same folder |
| NATS outage | Authorization closes for every tenant until the follower recovers. Safe, but it makes NATS a single point of failure | WORKS, undocumented | `core-authz/src/runtime.rs:348,452` |
| Noisy neighbour | Ten requests and two jobs at once per tenant, quotas, statement timeouts | PARTLY: no rate limits without the extension | `kn-core/CLAUDE.md` → Tenant request concurrency |
| Usage per tenant | Quota usage per tenant by API. No cross-tenant list of database size, job time or errors | PARTLY | `/api/admin/tenants/{id}/settings` |
| Idle cost | 34 seeded jobs make about **8,325 runs per tenant per day**, used or not. Each writes a run row and a queue row | PARTLY | `job-types.json`; `core-jobs/src/scheduler.rs:304` |
| Retention | Starts as a dry run for job runs, flow runs, audit, history and others, so those tables grow until someone arms it | PARTLY | `setting-definitions.json`, `*.dry-run` |

### Journey 5. Running many tenants

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Create | Screen, CLI and API; one transaction | WORKS | `Tenants.tsx`; p1/06 C1 |
| First admin's access | Claim link, by command or mail | WORKS | `claim-links.md` |
| Change edition | Free-text box. Tiers have an API, but I found no screen or CLI for them | PARTLY | `Tenants.tsx`; `p5/21:189` |
| Suspend, resume | Works. Users see "not found", the same as an unknown address. No notice page or end date | WORKS, ROUGH | p1/06 C3 |
| Look at one tenant | No detail page: usage, jobs, modules, domains and failures are separate or absent | MISSING | `Tenants.tsx` is one table |
| Export everything | Separate config, list, audit and node exports. Node export excludes the root | MISSING | p9/12 |
| Delete | `DECOMMISSIONED` is final and keeps all data and the slug. Archived sandboxes do the same. Files are not purged | MISSING | `core-tenancy/src/lifecycle.rs:2`; p1/06:79; p6/04:298 |
| Move region or cluster | No. A database per tenant is an approved spec, with placement fixed for life | UNBUILT SPEC | p8/01 |
| Meter and bill tenants | Billing serves a tenant selling to its own customers. "The platform has no Stripe account" | MISSING | p4/12:86 |
| Provider console | For a provider inside one tenant, over its org nodes. Not for the operator over tenants | WORKS for its purpose | p9/13 |
| Support a tenant's user | Impersonation works inside one tenant only. The operator must be invited as a user | MISSING across tenants | p10/14 R55 |

### Journey 6. Security operations

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Rotate field and vault keys | Jobs, CLI, optional KMS, runbook | WORKS | `runbooks/field-keys.md` |
| Rotate module, grant and audit signing keys | Automatic; an emergency path for the module and grant rings | WORKS | `runbooks/module-signing.md` |
| Rotate edge assertion and identity signing keys | Documented; identity needs three restarts | BY HAND | `kn-edge/docs/operations.md`; `kn-identity/.claude/docs/keys.md` |
| Rotate `KN_INTERNAL_TOKEN` | One value, no second value accepted. All processes must change together | PARTLY | `runbooks/rate-admission.md:104`; no "previous" name found |
| Rotate `KN_IDENTITY_HASH_KEY` | One value. Changing it invalidates app secrets, client secrets and recovery codes | PARTLY | `connected-apps.md:192`, `mfa.md:82` |
| Certificates | Custom domains are ordered and renewed by a job. The platform's own certificate is the ingress's | WORKS | `runbooks/custom-domains.md` |
| Patching | `cargo deny` runs in CI jobs; images pinned by digest. No dependency bot, image scan, SBOM or signature found | PARTLY | `.github/workflows` |
| Audit | Tamper-evident chain, verify, redact, export | WORKS | `runbooks/audit-capacity.md` |
| Access review | Platform admins are listed by API only. No periodic review list | PARTLY | `platform-admin.yaml:246` |
| Recover the last admin | Guard against removing the last one; bootstrap reset; MFA reset | WORKS | `kn bootstrap`, `kn identity-mfa-reset` |
| Recover a broken admin UI | The runbook says to use `kn ui reset` and `kn config refresh` on all-in-one. **The `kn` command list has neither** | PARTLY | `admin-recovery.md:18,139`; `kn/src/cli.rs`; `kn/src/config_export.rs` |
| External review | Independent ASVS L2 review required before the first real tenant: pending | MISSING | `reports/phase7-security-review-readiness-2026-12-25.md` |

## (c) Gaps, ranked

| # | Gap | Importance | Smallest fix | Size | Security path | Confidence |
|---|---|---|---|---|---|---|
| 1 | **No restore procedure, and the files sweep destroys data after a restore in the wrong order** | BLOCKER | One restore runbook and one command, `kn restore-finish`, that holds readiness, rotates the incarnation, runs the erasure reapply and syncs streams. The sweep stops and reports when many objects are missing, and never deletes a stored row on "not found" alone. Rehearse nightly | M | yes | VERIFIED sweep; LIKELY that no incarnation command exists |
| 2 | **Upgrades with real data are unproved** | BLOCKER | Cut releases now. Test seed on the previous release → migrate → old pod restarts → new pods → roll back. Fix the cut-off date for two-step changes, and lint migrations for rewrites and blocking indexes. Generate release notes from the migration list and the contract diff | M | partly | VERIFIED |
| 3 | **Old pods cannot restart after `migrate`; one failed tenant stops the whole rollout** | SERIOUS | Let an old pod accept a newer installed package, as the schema check already accepts newer migrations. Record a failed tenant, keep only that tenant closed, and let the others go | S–M | no | VERIFIED |
| 4 | **A tenant cannot be deleted or exported whole** | BLOCKER for a customer contract that requires it | Extend p9/12's offboarding (plan, export, wait, purge, receipt) to the tenant root, adding its schema, files, KV entries, credentials and sandboxes. No second mechanism | L | yes | VERIFIED |
| 5 | **NATS state has one replica, and NATS down means every tenant closed** | SERIOUS | One bootstrap or platform setting for replicas, applied to streams and buckets and checked at startup. Bucket updates now send a whole new config, so a count set by hand could be lost | S | yes (identity) | VERIFIED no setting; LIKELY loss on update |
| 6 | **No production install artefact or guide** | SERIOUS | Publish staging's shape as one generic folder here and make staging use it. Add one guide with a first-hour checklist, and have `kn` report unset required settings | M | partly | VERIFIED |
| 7 | **No alerts, operator dashboard or SLOs; jobs are blind** | SERIOUS | One rules file and one dashboard built from the runbook tables. Add job depth, age and failure metrics and `kn jobs dead`, in the shape of `kn outbox dead` | M | no | VERIFIED files; LIKELY job metrics |
| 8 | **Idle tenants cost about 8,325 job runs a day, and retention is off** | SERIOUS at many tenants | Queue the five every-minute sweeps only when there is work. Arm retention of operational logs by default; keep the dry run for business data | M | partly | VERIFIED counts; load not measured |
| 9 | **No support access across tenants** | SERIOUS | A grant the tenant's admin gives, time-limited and read-only by default, that reuses impersonation's banner and audit | M | yes | VERIFIED |
| 10 | **Two shared secrets have no overlap rotation** | SERIOUS | Accept a current and a previous value for both, as the field key ring does. One page that lists every key, owner, interval and effect | S–M | yes | VERIFIED |
| 11 | **The all-in-one binary lacks the documented recovery commands** | SERIOUS, cheap | Link `ui reset` and `config refresh` into `kn`; test that each runbook command parses | S | no | VERIFIED |
| 12 | Operator screens are one table | ROUGH | A tenant detail page that joins usage, jobs, modules, domains and status; platform scope in the settings screen; a platform admins list | M | partly | VERIFIED |
| 13 | Rate limits need a Postgres C extension | ROUGH | Say so at the top of the install guide. The plan should decide whether a simpler limiter at the edge is enough | S to document | yes | VERIFIED |
| 14 | No image scan, SBOM, signature or dependency bot | ROUGH | Nightly advisory check and image scan; sign at release | S | yes (`.github`) | LIKELY |
| 15 | The inventory says `complete` for work not here (`upgrade-check`, `deploy-rollback`) | ROUGH, misleading | Correct the rows | S | no | VERIFIED |
| 16 | Documents conflict: PreSync against Sync hooks; CNPG example without `kn_org_root`; Postgres 15 against 18 | ROUGH | Correct two documents; run the gate on the version production will use | S | no | VERIFIED |
| 17 | A public readiness report links one private dashboard host (the lead reviewer found one, no IP address) | ROUGH, breaks rule 0 | Remove the link | S | no | VERIFIED |

**Accept and only document**

- Moving a tenant between regions. Offer a new tenant plus config import and data import, with an outage.
- Restoring one tenant to a point in time. Document: restore a copy of the cluster, then copy records back. Do not build it before a customer needs it.
- Billing tenants. Use an external system; provide only a usage export (small, and it helps gap 12).
- The platform's own certificate: the ingress owns it.

**Suggested order:** 11, 15, 16 and 17 in days; then 1, 2, 3 and 5 before any real data; then 6, 7 and 10 before a second installation; 4 and 9 before a customer contract; 8 before about a hundred tenants (my guess, not measured).

## (d) What is complete and should be left alone

- `migrate`: refuses a weak role shape, holds one lock, checks checksums, can be repeated.
- The package loader keeps a tenant's edits and reports each decision.
- The outbox, its dead-letter commands and the event rebuild.
- Startup, readiness and shutdown order.
- Field, vault, module, grant and audit key rotation, with runbooks.
- Custom domain certificates.
- The tamper-evident audit log, its verification and redaction.
- Tenant creation in one transaction; the last-admin guard; the bootstrap reset.
- Erasure reapply after a restore. It is the right pattern for gap 1.
- The telemetry contract, and the tenant's own logs and dashboards.
- The public API deprecation policy.
- Digest-pinned distribution and recorded gate evidence.
- Feature-level runbooks.

## (e) What I did not look at

- The private staging manifests, its backups and its dashboard.
- The separate module repositories (billing, alerting, support, campaigns), except for specs here.
- Anything running. No timing, load, failover or restore was tried. Job counts come from seeded schedules.
- Whether losing the revocation bucket lets a revoked token work again until it expires (inference only).
- Whether the NATS client resets a replica count set by hand when a bucket is updated.
- Apple app and MCP operations; cost of the model and mail providers.
- Every one of the 247 migrations. I searched them by pattern and read the largest rewrites.
