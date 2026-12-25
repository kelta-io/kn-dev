# Production gate readiness and remaining work

> Evidence snapshot, 2026-12-25. Gate exit and inventory completion are distinct. Refresh this report when a new formal pair, release pin or migration receipt is recorded.

The current candidate `distribution.yaml` is Phase 9, platform commit `fd39cc7c120be4aa631b38600d9f09648469f2ca`. Its [distribution validation](https://github.com/kelta-io/kn-dev/actions/runs/51798145965) and [main CI](https://github.com/kelta-io/kn-dev/actions/runs/51798146106) passed. Formal release and tenant exit evidence remains as listed below. Do not publish a phase as passed on the strength of an inventory status or a CI build alone. The independently reviewed Phase 5 convergence release `ac0e17dc4acf7f3b660a0395f2714e80f0554e50` has a complete [green main CI and image set](https://github.com/kelta-io/kn-dev/actions/runs/51853671846). The verified [replacement pin](https://github.com/kelta-io/kn-dev/pull/1163) is green and awaits release-config approval; the formal pair remains open.

## Phase exit matrix

| Phase | Recorded state | Remaining production gate evidence |
|---|---|---|
| 0 Foundations | Nine foundation inventory rows complete; synthetic spike decisions recorded in [p0](../specs/p0/README.md). Historical isolated restore healthy; additional approved capacity is needed for a fresh restored copy. | Complete or explicitly disposition production halves b (authorization decision table), c (real script/Intl behavior), k (search relevance/languages), l (ID conversion bloat/WAL). The selected search and ID fallbacks remain in effect. |
| 1 Walking skeleton | Formal pass recorded in [p1-gate.json](p1-gate.json) with parity evidence. | Rerun cumulatively in Phase 5 on the current release. |
| 2 Core breadth | Formal pass recorded in [p2-gate.json](p2-gate.json) with parity evidence. | Rerun cumulatively in Phase 5, including later additions that qualify for the checked list. Resolve partial feature rows below. |
| 3 Automation | Closed by maintainer decision without formal passing pair ([history](../docs/history.md)). | The cumulative Phase 5 suite must exercise the open regressions and current automation coverage. |
| 4 Module host and SDKs | Closed by maintainer decision on 2026-11-15 without a formal passing pair ([history](../docs/history.md)). | Cumulative Phase 5 modules and conformance; maintainers’ closure remains recorded. |
| 5 Platform modules | Open. The [formal pair 51817758897](https://github.com/kelta-io/kn-dev/actions/runs/51817758897) failed in both first-run fixtures after the earlier [refresh-client correction](https://github.com/kelta-io/kn-dev/pull/1144). No acceptance suite ran. The [authorization convergence fix 1150](https://github.com/kelta-io/kn-dev/pull/1150) passed 153 fast precheck cases and six targeted local regressions, including real SQL/NATS races, received independent review, and merged. Its [main image build and CI](https://github.com/kelta-io/kn-dev/actions/runs/51853671846) passed. | [Exact distribution pin 1163](https://github.com/kelta-io/kn-dev/pull/1163) passed registry and stack provenance validation and hosted CI. Approve and merge the pin, then run two fresh consecutive runs on both topologies, merge the official gate report and parity mapping. The existing fixture and suite assertions all remain required. |
| 6 Tenant modules | Open; independently gated groups listed in [p6.yaml](../acceptance/gate/p6.yaml). | Following a matching Phase 5 pass, run formal groups alerting, sandboxes, files, support (needs files), API calls, campaigns, bulk jobs. Add reviewed document coverage when needed. New pilot slices [13](../specs/p6/13-alerting-wins-target-resolution.md) and [16](../specs/p6/16-billing-external-return.md) have CI-green module PRs ([alerting 0.3.0](https://github.com/kelta-io/kn-alerting/pull/6), [billing 0.6.0](https://github.com/kelta-io/kn-billing/pull/17)) awaiting independent review. [Eleven new alerting acceptance cases](https://github.com/kelta-io/kn-dev/pull/1153) have green CI and are disabled until the matching release pin and gate selection change. [14](../specs/p6/14-browser-push-alerting.md) has CI-green [key foundation](https://github.com/kelta-io/kn-dev/pull/1157), [protected registry](https://github.com/kelta-io/kn-dev/pull/1160) and [guarded transport](https://github.com/kelta-io/kn-dev/pull/1162) increments awaiting sequential security reviews. Signed enrollment, reviewed provider origins, queue/alerting integration and pinned black-box delivery remain open. [15](../specs/p6/15-privacy-projections-public-media.md) has a CI-green [public-media design](https://github.com/kelta-io/kn-dev/pull/1158) awaiting a public image representation decision, implementation and pinned acceptance. |
| 7 Migration | Open. [Converter and acceptance design](../specs/p7/01-tenant-converter.md) approved, independent review [evidence package](phase7-security-review-readiness-2026-12-25.md) prepared. [Source-contract PR 1152](https://github.com/kelta-io/kn-dev/pull/1152) passed CI, received independent review and merged. The [combined encrypted synthetic rehearsal PR 1154](https://github.com/kelta-io/kn-dev/pull/1154) passed 32 source cases, eight mapper tests, six physical target cases, one integrated identity target case, two target regressions, seven schema/security checks and 153 fast precheck cases on the reviewed main base. Hosted CI is being corrected to reuse the exact test binary already built by Rust CI. [Authorization crosswalk and acceptance design 1161](https://github.com/kelta-io/kn-dev/pull/1161) is CI-green and awaits its remaining mapping decisions. | Complete the remaining real-source mappers, independent target verification and synthetic acceptance across both topologies. Obtain approved isolated storage for a fresh restored-copy rehearsal, actual app and operator e2e, independent identity/edge ASVS L2 review and prove operations/restore/alerts, final freeze, route change and rollback. |
| 8 Enhancements | Open. [p8.yaml](../acceptance/gate/p8.yaml) holds MCP views and transport groups. | Execute both groups; complete or explicitly approve proposed exclusion for the previous-version transport case, add currently not-gated p8/05–07 and p8/09 and applicable remaining slices. |
| 9 Organization tree | Historical [49474144777](https://github.com/kelta-io/kn-dev/actions/runs/49474144777) passed both topology pairs, exit open under [p9/14 R4](../specs/p9/14-gate.md). | Repeat or bind the Phase 9 pair and passing Phase 5 report to the same Phase 5 platform hash. Generate parity/isolation claim reports from accepted evidence. |
| 10 Later capabilities | Open, substantial implementation and partials in [p10](../specs/p10/README.md); no checked `p10.yaml` list. | Define checked complete group coverage and fixtures for services and providers (LLM, connectors, KMS, extraction, notifications and audit/cutoffs); validate tagged suite counts, pin Phase 10, run official topology pairs and reconcile remaining partial/planned rows. |

## Release and pilot sequence

1. The independently reviewed Phase 5 fix and its exact main image set are green. Approve and merge [the verified distribution pin](https://github.com/kelta-io/kn-dev/pull/1163). Dispatch Phase 5 with `runs=2` on `kelta-large`; collect both topology results. Phase 5 opens the formal exit evidence for module groups and migration.
2. Run Phase 6 modules and applicable build versions (alerting, files, support, sandbox dependencies for the pilot) and any additional dependencies required by discovery. Run remaining Phase 6 groups and the Phase 8 and Phase 9 gates against their matching release evidence. Keep per-group and per-platform-hash reports independent.
3. Complete Phase 7 mapping and client adapters. The existing restored copy has a verified historical Flyway V227 sequence with all 67 expected entries matching the tagged deployed legacy source, zero mismatches and zero failures. The pilot census confirms alerting, billing, browser notification devices, external ingest, support/files, sandbox relationships, credential/identity, metadata and user data. The current clone is old, and measured node capacity requires additional approved isolated restore storage. Restore a fresh copy before current rehearsal.
4. Complete source and target record counts/digests, login/PAT/client credentials, profiles and cross-tenant authorization, module and attachment integrity, application and operator e2e, isolated mail/Stripe/push/provider stand-ins and poller history/demand/heartbeat. The staged HTTP adapter passed 276 local poller tests; its ordinary deployment rollout completed and five pollers were ready in legacy mode (pilot-specific link retained in private operational evidence). [Billing 0.6](https://github.com/kelta-io/kn-billing/pull/17) is CI-green and in independent security review; its seven new black-box and 53 conformance cases await the matching module pin. [Alerting 0.3](https://github.com/kelta-io/kn-alerting/pull/6) is CI-green and its eleven new [acceptance cases](https://github.com/kelta-io/kn-dev/pull/1153) are staged for the matching release. The pilot client stack has CI-green staged portal sign-in, watch/win management, billing, consented public reports, comments and browser-key re-enrollment adapters, including the full application verification workflow. The standalone ingest and projection modules have green hosted tests and unpublished image smoke builds. Independent authentication review, actual provider integration, public media, module installation/configuration and pinned staging integration remain pending. Rerun all applicable security and feature gates after implementation changes.
5. Perform the independent external review and resolve findings with evidence. The [operations dashboard](https://grafana.rzware.com/d/kelta-next-migration-health) and [runbook](https://github.com/RZWare/homelab-argo/blob/main/kelta-next-staging/migration-operations.md) are provisioned via [infrastructure PR 592](https://github.com/RZWare/homelab-argo/pull/592). All eight dashboard queries returned staging data, the dashboard is mounted and Argo reported synced and healthy. Actual restore measurement, isolated target pin, alert thresholds/receiver test and cutover/rollback sign-off remain required.

## Inventory coverage

These are raw inventory-row counts from the resolved historical inventory and row-owner files. Labels such as complete, done or green belong to individual feature records and do not certify a production phase.

| Phase | Rows | complete | done | green | partial | planned | in-progress |
|---|---:|---:|---:|---:|---:|---:|---:|
| 0 | 9 | 9 | 0 | 0 | 0 | 0 | 0 |
| 1 | 42 | 42 | 0 | 0 | 0 | 0 | 0 |
| 2 | 52 | 47 | 0 | 0 | 5 | 0 | 0 |
| 3 | 19 | 17 | 0 | 0 | 2 | 0 | 0 |
| 4 | 11 | 5 | 0 | 0 | 6 | 0 | 0 |
| 5 | 45 | 44 | 0 | 0 | 1 | 0 | 0 |
| 6 | 43 | 32 | 0 | 0 | 11 | 0 | 0 |
| 7 | 2 | 0 | 0 | 0 | 0 | 2 | 0 |
| 8 | 27 | 19 | 0 | 0 | 6 | 2 | 0 |
| 9 | 12 | 8 | 0 | 0 | 0 | 2 | 2 |
| 10 | 71 | 37 | 4 | 3 | 20 | 5 | 2 |

### Unfinished inventory rows

The following rows are the currently labeled partial, planned or in-progress feature work. Existing specs define the precise mapping and tests. Feature work newly identified by pilot source inspection remains separately tracked by approved p6/13–16 and P7.01 until their mapper/update PRs land.

| Phase | Feature ID | Feature | Status |
|---|---|---|---|
| 2 | `core.authz.owner-scope` | Owner-scoped collections | partial |
| 2 | `core.ui-meta.page-builder` | Page builder (custom UI pages) | partial |
| 2 | `core.ui-meta.page-render` | Page render contract and per-page authorization | partial |
| 2 | `core.ui-meta.custom-pages-app` | Custom pages in the end-user app | partial |
| 2 | `edge.rate-limiting` | Rate limits, daily API quota, public-traffic hardening | partial |
| 3 | `core.approvals.processes` | Approval process definitions | partial |
| 3 | `core.approvals.runtime` | Approval submit / approve / reject / recall + record locking | partial |
| 4 | `core.modules.registry` | Installed modules: list, enable, disable, health, uninstall | partial |
| 4 | `core.modules.invocation` | Module invocation: remote actions, hooks, routes, webhooks, async tasks, credential reads | partial |
| 4 | `core.modules.event-delivery` | Module event delivery and dead letter | partial |
| 4 | `billing.plans-checkout` | Billing plans, checkout and customer portal | partial |
| 4 | `billing.entitlements-passes` | Entitlements and passes | partial |
| 4 | `billing.stripe-webhook` | Stripe webhook processing | partial |
| 5 | `cli.distribution` | CLI binaries, downloads service and self-update | partial |
| 6 | `alerting.member-watches` | Member watch API (self-scoped) | partial |
| 6 | `alerting.availability-matcher` | Availability matcher and alert fanout | partial |
| 6 | `support.mailbox-admin` | Support mailboxes: admin, access grants, secret rotation | partial |
| 6 | `support.inbound-ingest` | Inbound mail ingest (SES / HMAC webhook, sanitizer) | partial |
| 6 | `support.console` | Support console: threads, replies, assignment | partial |
| 6 | `support.sla-escalation` | SLA escalation sweep and escalation contacts | partial |
| 6 | `support.auto-reply` | Reply templates and auto-reply policy | partial |
| 6 | `environments.sandboxes` | Sandbox environments: create, clone, refresh, archive | partial |
| 6 | `external-data.call-api` | Call-API flow action (idempotent) | partial |
| 6 | `shell.ui-portability` | UI portability contract (one UI on web, desktop and native from the same metadata) | partial |
| 6 | `shell.ui-core` | Shared Rust UI core (kn-ui-core: metadata plus data in, a platform-neutral render tree out) | partial |
| 7 | `platform-ops.ha-failover-docs` | HA / failover runbooks (RTO / RPO) | planned |
| 7 | `platform-ops.scheduled-backups` | Scheduled backups | planned |
| 8 | `core.query.metrics` | Metrics: named measures of a collection, queried by name with range, grain, breakdown, comparison and drivers | partial |
| 8 | `core.tenancy.cell-routing` | Cell-based tenant routing | planned |
| 8 | `core.ui-meta.quick-actions` | Quick actions on records | partial |
| 8 | `core.modules.marketplace` | Module marketplace ("Kelta Exchange") | planned |
| 8 | `mcp.oauth-discovery` | OAuth sign-in for MCP clients (protected-resource metadata, client ID metadata documents, resource-bound tokens) | partial |
| 8 | `mcp.view-app` | MCP view app: Kelta views drawn inside the agent's client (MCP Apps) | partial |
| 8 | `shell.pwa-native` | PWA and native (Capacitor) shell | partial |
| 8 | `shell.native-apple` | Native Apple app (one SwiftUI app for iPhone, iPad and Mac over kn-ui-core) | partial |
| 9 | `core.authz.org-reach` | Org reach: RLS and read scope limit every surface to the active node's subtree | planned |
| 9 | `core.tenancy.org-node-quotas` | Quotas, rate-limit shares and usage metering per org node, rolled up the tree | in-progress |
| 9 | `billing.org-node-plans` | kn-billing plans and entitlements sold to org nodes | planned |
| 9 | `shell.org-console` | Provider console: org tree browser, usage per node, assignments, org switcher | in-progress |
| 10 | `core.flows.record-transition` | Lifecycles (record-transition) | partial |
| 10 | `core.metadata.money-type` | MONEY (money-type) | in-progress |
| 10 | `core.formula.money` | MONEY (money) | in-progress |
| 10 | `core.calculations.runs` | Calculation runs (runs) | partial |
| 10 | `core.calculations.kinds` | Calculation runs (kinds) | partial |
| 10 | `core.calculations.replay` | Calculation runs (replay) | partial |
| 10 | `core.metadata.snapshot-specs` | Data snapshots (snapshot-specs) | planned |
| 10 | `core.api.data-snapshots` | Data snapshots (data-snapshots) | planned |
| 10 | `core.flows.snapshot-capture` | Data snapshots (snapshot-capture) | planned |
| 10 | `core.api.wire-ids` | Wire ids (wire-ids) | partial |
| 10 | `core.protocol.id-register` | Wire ids (id-register) | partial |
| 10 | `notify.channels` | Notification channels (channels) | partial |
| 10 | `notify.preferences` | Notification channels (preferences) | partial |
| 10 | `notify.deliveries` | Notification channels (deliveries) | partial |
| 10 | `identity.upstream-broker` | Federated sign-in through one upstream OIDC broker (upstream-broker) | partial |
| 10 | `analytics.extraction-schemas` | Analytics extraction (extraction-schemas) | partial |
| 10 | `analytics.extraction-role` | Analytics extraction (extraction-role) | partial |
| 10 | `analytics.extraction-health` | Analytics extraction (extraction-health) | planned |
| 10 | `core.formula.calendar` | Calendars and cutoffs (calendar) | planned |
| 10 | `core.audit.actor-kinds` | Audit actor kinds | partial |
| 10 | `core.metadata.defined-fields` | Schema-driven dynamic fields (DEFINED_VALUES, definition sets) | partial |
| 10 | `core.ui.defined-values-control` | The kn.defined-values control | partial |
| 10 | `analytics.extraction-schemas` | Declared, classified, versioned analytics schemas | partial |
| 10 | `analytics.extraction-role` | Read-only extraction role and grants | partial |
| 10 | `core.flows.llm-step` | LLM step (llm.complete) | partial |
| 10 | `core.flows.llm-models` | LLM step (models) | partial |
| 10 | `core.flows.llm-prompts` | LLM step (prompts) | partial |

## Evidence hygiene

Run production acceptance against fresh fixture environments. Keep actual tenant records, credentials, private migration manifests and identifiers inside authorized restoration/target environments. Only aggregate test counts, sanitized errors, applicable rule IDs, immutable release commitments and verdicts go into committed evidence. Maintain separate report files per gate/group/platform and row-owned inventory updates so independent worktrees never have to edit a shared status table at the same time.
