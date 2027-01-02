# P6.13 — Alerting wins, public ticker and catalog-backed target resolution (security)

> **Status:** ✅ Built and formally gate-tested (2027-01-02; [alerting gate evidence](../../reports/p6-alerting-gate.json), Alerting v0.4.0). Design approved by Craig on 2026-12-25. Tenant-specific history import remains part of Phase 7.
> **Amended 2026-12-27 (§7, security):** the three member routes act as the install's principal, not for the caller, so that a member signed in through a connected app can use them. §7 replaces what R2 and §3 (1) and (3) say about delegated caller access.
> **Repos:** kn-alerting, kn-dev (acceptance, inventory); protocol changes to module package only.
> **Extractor session:** migration-readiness extractor. Implementer: a separate session.
> **Reference:** `kelta-io/kelta` at `00540fe92cdcefaa7fc14b8271222197dbc1e1c8`, `kelta-worker/.../controller/{Win,Watch}Controller.java`, `repository/WinRepository.java`, and specs p6/01, p6/02, p4/13, p5/01.

## 1. Scope

`alerting.wins` and the target resolution job deliberately omitted from `alerting.watch-model`
(p6/01 §4): a member who found an eligible item in the tenant's catalog can watch it without
an administrator creating its alert target first. A member can record their success, see their
own history and opt a safe summary into a tenant's public recent-wins ticker. Migrated wins are
real history; preserve them. Generic module names and fields only.

## 2. Rules

| # | Rule | Source |
|---|---|---|
| R1 | A win has one member in the tenant, a nonblank summary of at most 280 Unicode characters, optional category, nonnegative quantity, claimedAt and optional target/watch/alert references. Public is false by default. Trim and reject overlong summaries with a field error (rather than silently truncating input). | WinController create; p2/40 |
| R2 | The server fixes the member to the signed-in person; a supplied different owner is refused. Every supplied relationship is a row in this tenant that the caller can read, and watch/alert belong to the member. If both are supplied, their target/watch relationships agree. Unknown, foreign or unreadable refs answer the same `404` as an unknown id. | WinController requireOwnWin; p2/25 |
| R3 | Members read only their own wins through normal record API owner scope. Staff use the ordinary wider object, field and owner-override grants. A guest cannot read the raw wins collection. | WinController list/get; p6/01 C7 |
| R4 | The public ticker is opt-in, newest first by claimedAt and id, with a validated limit (default 20, 1–100), only optional opted-in first-name display label, summary, category, quantity, claimedAt. No ids, email, private members, records, links, or other attributes. Public disclosure must be explicit in the write UI. A private win or revoked public consent does not appear on the next read; historical migrated wins retain original consent and label. | WinController recent/tickerWin |
| R5 | Per-target success statistics expose only count and last claimed time, computed for a known target in the tenant and never returning underlying records. For a public endpoint count only opted-in wins; for a permitted staff read use the underlying aggregate. | WinController stats; deliberate privacy refinement |
| R6 | Resolving `(source, externalId)` returns the existing target, exactly as p6/01; inactive returns `409 TARGET_INACTIVE`; unknown or unapproved catalog key answers `404`. Source and id immutable. No member gets target-edit or arbitrary promotion permissions. | WatchController resolveTarget; p6/01 R1/R2 |
| R7 | A tenant may turn on promotion for a source only with a trusted, tenant-owned catalog collection and immutable unique natural-key field. The module reads eligible existing catalog rows and their display fields under its install's exact consent. Neither the caller nor a remote URL can create catalog entries or dictate target names, metadata, category or active state. Unknown key never writes. Setting defaults off. | WatchController promotable source; p6/01 §4 revised |
| R8 | Resolve/create target under unique `(source, externalId)`; on conflict read the winner. Concurrent retries yield one legitimate target, no duplicate watches as part of resolution. Watch creation still goes through p6/01's normal record API, authenticated as member, with its member quota and all validations. Targets are provisioned only from the finite approved catalog and demand polling only follows active watches. A quota-rejected watch never activates new demand; existing target creation is independent and yields no member privileges. | p4/13 C6; p6/01 C2/C7 |
| R9 | A guest or token lacking member permission cannot promote or create a win. Public routes are bounded by the existing public route admission; disabled installs and other tenants never expose the tenant's wins or targets. | p4/06; p5/01 |

## 3. Design and contracts

1. Package `kn_alerting_wins` (`writableBy: module`, ownerField `member`, ownerScope `ALL`, ownerScopeReads true), optional lookups target/watch/alert with set-null on deletion so a win remains as historical success. `member` references active users; deleting a user follows existing retention/erasure policy (p10/08), not an invented retention period. `claimantLabel` is a module-written first-name label; public UI separately asks for displaying it (default absent). `claimedAt` server clock when omitted, imported timestamp through converter. `isPublic` default false. Member reads own records; module writes only by authorized routes, preventing client forging provenance or directly widening public consent. Add required route permission `KN_ALERTING__WIN` and member grants in package (explicit install consent, no admin grade). `POST /{slug}/modules/kn-alerting/wins` JSON:API `data.type=wins`; `PATCH /wins/*/publications` changes only opt-in/label for caller's win; `GET /api/kn_alerting_wins` is owner-scoped generic read. A dual-token route (p5/01 C22, `actsFor: caller`, `principal: true`) resolves relationships using delegated caller access and writes as its narrowly consented principal, with caller id taken from verified claim. `member`/`claimantLabel`/tenant/other attributes disallowed on external create/patch. No broad change to core grants. Re-read owner immediately before update and enforce `If-Match` where applicable; concurrent withdrawal safe. Existing generic record API field grants hide claimant label from unauthorized staff.
2. Public `GET /{slug}/modules/kn-alerting/recent-wins?limit=...` returns `{data:{type:"recent-wins",id:"recent",attributes:{items:[...]}}}`; items have exactly the five R4 keys, no underlying id, total or arbitrary filter/sort/include. Explicit module grant read on only needed fields; route uses install principal in tenant scope and a fixed query `isPublic=true`. Never pass caller query through to records API except bounded limit. Public `GET /win-stats?source=...&externalId=...` fixed natural-key target and aggregate public wins only, `404` for absent/private/inactive target. Public routes default disabled in module settings, requiring tenant consent to publication and configured edge budgets. The render treats summaries/labels as plain text. No direct guest raw record read, no reusing owner's read scope for public across-member projections, no cache past withdrawal. Nonpublic stats remain generic aggregates with staff grants.
3. Prefer operator-synchronized catalog pre-seeding where feasible (normal record API). For on-demand resolution, tenant-managed bounded settings map source → catalog collection and approved fields external id, display name, optional category, eligibility. Validate collection is data; id field is immutable unique and typed string; fields readable under approved install grant. The module manifest needs an install-time exact catalog object/field grant; if current module consent cannot parameterize a tenant catalog, supply a small tenant-owned module using the same target API instead of weakening generic module consent. Do not accept a client-named collection or field. No external host lookups. Expose required `POST /target-resolutions` with `KN_ALERTING__RESOLVE_TARGET`, verified member, `data.type=target-resolutions`, attributes `{source,externalId}` only. Read trusted catalog eligibility and create target as module only if approved. Existing inactive target cannot be resurrected by user. Return `200` target UUID for resolution or `201` created. Then member submits p6/01 watch, which enforces quota, owner and channels. Admission caps/bounds per source and tenant use existing module route budgets. Avoid separate reservation or multi-resource transaction: finite trusted catalog eliminates arbitrary residual targets and demand is watch-driven. Seed an operator job to synchronize eligibility changes and retire inactive source items. Already active targets remain resolvable by `source/externalId` under current member grants with or without configured promotion.
4. Migration maps old wins, `member_id`, target/watch/alert references, category, summary, quantity, consent/claimant label and claimedAt through reviewed ID map. Invalid ownership refs or unsupported fields are blocking dispositions. Do not replay publication side effects; verified counts and ticker visible subset. Use `ownerScope` and package schema upgrade plan; widen manifest only for exact new operations and public route, reviewed consent and prior module version in upgrade gate.

## 4. Review decisions

Craig approved the recommended designs on 2026-12-25. Both decisions are approved as recommended.

- Q1: accept explicit first-name opt-in separate from public summary for new wins, preserve imported public labels as originally consented? Recommend yes. Public per-target count only opted-in wins; authenticated staff aggregate retains all.
- Q2: accept catalog-backed resolution instead of client-supplied metadata and separate watch create with existing quota? Recommend yes. If a catalog cannot be placed under an exact declared consent, operator-preseed it or build a tenant-owned integration module; no broad manifest grant.
- Q3: approve the win public route and target resolution admission budgets and data grant widening on module install. Existing edge rate caps are baseline; add module-level limits only if measured gate needs it.

## 5. Test map and gate

| Rules | Proposed executable tests |
|---|---|
| R1/R2/R3 | `acceptance/tenant-modules/kn-alerting/wins-target-resolution.spec.ts`: member create/list, blank/overlength/invalid quantity, owner injection, mismatch target/watch/alert, other tenant/unreadable refs, unauthorized member get/list, staff read with exact grant, guest raw read denied; module fixture tests for route dual-token write and fields. |
| R4/R5/R9 | Same suite: default private, opted-in public returns five exact fields and no ids, label opt-in, withdrawal immediately removes, bounded recent limit, private excluded from public stats, tenant/disabled module separation, public URL with forged credentials stays public, no unrestricted filters; conformance route tests for projection and permissions. |
| R6/R7/R8/R9 | `acceptance/tenant-modules/kn-alerting/wins-target-resolution.spec.ts`: existing active target, inactive rejection, off/unknown/ineligible source, no user metadata spoof, wrong catalog/tenant/ref and malformed key, concurrent create converges once, caller lacking permission, quota refusal leaves no extra watch or demand, eligible future target appears after sync, cross-tenant route denial. |
| R1–R9 | Production migration acceptance synthetic fixtures plus isolated clone counts, mapped refs and public subset; fresh both-topology Phase 6 alerting group pair on exact updated platform + module pin. Add suite identities/counts to actual acceptance/gate list after implementation. |

## 6. Docs

Update p6 README/inventory rows and `kn-alerting` package/README; document generic catalog grant configuration, accepted wire shapes, privacy, migration and operator jobs. Add the gate report only after checks run. No source member names, tokens, live catalog or tenant-specific code in committed fixtures.

kn-dev pins 0.4.0. The Phase 6 alerting group selects 88 cases: the 11 P6/13 cases (`KN_ALERTING_P6_13=1`), §7's 7 (`KN_ALERTING_MEMBER_ROUTES=1`) and 70 of p6/01 and p6/02, with 45 conformance passes. The upgrade case runs from 0.3.1 (p6/02, As built). The actual paired Phase 6 runs remain required. The tenant must explicitly grant the member profile read access to the wins collection; package profile grants cover the two route permissions only. Catalog synchronization/retirement and the client publication consent UI remain deployment integration work.

## 7. Amendment: member routes serve connected-app members (security)

**Problem.** `wins`, `win-publications` and `target-resolutions` declared `actsFor: caller`. The edge refuses such a route to every user token issued through a connected app (`app-stream`, spec p5/08 C17), and portal members sign in only through a connected app. The members these routes were built for always got `403`. The edge rule is right and stays: an app's token must not make a module act with the user's own authority. The routes did not need that authority.

| # | Rule |
|---|---|
| A1 | The three routes declare neither `actsFor` nor `principal`. They keep `auth: required`, their permission, methods, timeouts and body caps. Each call carries one token, the install principal's. The edge and core still check the caller, `API_ACCESS` and the route's permission. |
| A2 | The member is the signed caller claim: `caller.sub` with `userType` `INTERNAL` or `PORTAL`. No claim, or any other type (`SERVICE` included), is `403 MEMBER_REQUIRED` before any platform request. No body, path or query value names a member. |
| A3 | The module reads the member's own `users` row, only `status` and `firstName`, by the id of the claim. A missing row or a status other than `ACTIVE` is `403 MEMBER_REQUIRED`. |
| A4 | **The module is now the owner check.** A principal's read is not owner-scoped (spec p6/02 C7b), so every watch, alert and win reached through a caller-supplied id must have `member` equal to the claim, and so must the watch an alert belongs to. A row with another member, or none, answers the same `404 NOT_FOUND` as an unknown id, and nothing is written. The check runs on the row that was read, before its data is used. A publication's update stays an `If-Match` write on the version that was checked. |
| A5 | A target has no owner, so any target of the tenant may be referenced by its id. `target-resolutions` answers for every target of the tenant: `200` active, `409 TARGET_INACTIVE` inactive. The route permission is the grant. A caller's object or row grants on `kn_alerting_targets` no longer narrow these two answers, which give away only an id for a natural key the caller already sent. Reading a target, and creating a watch on it, still go through the records API under the member's own grants and quota. |
| A6 | **Consent.** `permissions.delegated` goes away entirely. `users.firstName` stops being hidden from the install, for the opted-in label (R4). Nothing else widens. An upgrade shows both changes. |

**Rejected.** Admitting `app` tokens on acting routes: it weakens p5/08 C17 for every module. A second set of routes for apps: two authorities for one job. Direct member writes to `kn_alerting_wins`: a client could then forge the label and the publication state (§3 (1)).

**Tests.**

| Rules | Tests |
|---|---|
| A1, A6 | kn-alerting `package_shapes::win_and_resolution_routes_and_profile_grants_are_exact`, `contracts::manifest_declares_nothing_it_does_not_use` |
| A2, A3 | kn-alerting `wins_routes::a_caller_that_is_not_a_member_is_refused_before_any_request`, `::an_inactive_or_missing_member_is_refused` |
| A4 | kn-alerting `wins_routes::foreign_rows_answer_as_unknown_ids_and_write_nothing`, `::cross_owner_publication_denied_and_stale_write_is_conflict` |
| A1–A5 | `acceptance/tenant-modules/kn-alerting/member-routes.spec.ts`: a portal member with an app-issued token records, publishes and withdraws a win and resolves a target; another member's watch, alert and win are `404`; a machine token is `403 MEMBER_REQUIRED` |

The cases need kn-alerting 0.4.0. They run with `KN_ALERTING_MEMBER_ROUTES=1`. The gate sets `1` since kn-dev pins 0.4.0.
