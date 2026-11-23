# Phase 5 gate — diagnostic 3 triage (2026-11-23)

Gate run [45204469079](https://github.com/kelta-io/kn-dev/actions/runs/45204469079), both
topologies: distribution pinned at kn-dev `bb31b058` (#778), tests and images at `f7da59ca`,
all-in-one distribution sha256 `2702784d…`. Nothing here is a gate pass. Diagnostic 2 is
[`phase5-gate-triage-2026-11-22.md`](phase5-gate-triage-2026-11-22.md).

| Topology | Gate cases passed | Not passed | Secret scan |
|---|---|---|---|
| all-in-one | 2996 of 3082 | 86 (32 failed, 3 timed out, 51 skipped) | failed: 2 files (`kn-auth/results.json`, `run.log`) |
| split | 3102 of 3181 | 79 (25 failed, 3 timed out, 51 skipped) | failed: the same 2 files, the same cause |

The gate counts a skipped case as not passed. In each topology, six serial files turned 6 failures into 48 skips
(billing 20, entitlements 9, mcp-config 7, list-views 4, menus 4, mcp 4); three cases skip
themselves (G10).

## Secret scan

The leaked value is a Kelta authorization code (never quoted here). The credential capture
(`acceptance/support/credential-results.ts`) registers the `code` of every sign-in redirect as a
run secret. The failing case `jit-provisioning › create › the seat quota refuses a created user`
(G6) checked "no code" with `expect(run.code).toBeNull()`; Playwright's failure message printed the
received redirect, code included, into `kn-auth/results.json` and `run.log`. The same leak was in
diagnostic 2 and in this run's split topology.

Fix: [#788](https://github.com/kelta-io/kn-dev/pull/788) (merged). `expectNoCode(url)`
(`acceptance/support/no-code.ts`) never prints the URL; 34 checks in `auth` and `identity` use it,
and `acceptance/gate/test/no-code-print.test.mjs` refuses `expect(…code…).toBeNull()` there. The
allow-list is unchanged.

## Cause groups

Counts are all-in-one / split.

| # | Cases | Cause | Side | Fix |
|---|---|---|---|---|
| G1 | — / — | Secret scan (above). | test | #788 |
| G2 | 10 / 10 | #741 moved the app's views into a "Views" popover (`kn-shell/src/chrome/AppChrome.tsx`); tests looked for the links in the bar: ui home-nav 1, realtime 1, a11y 2; ui-runtime menus 1 + 4 skipped; automation approvals-ui "the menu counts…" 1. | test | #789: test ids `nav-views` / `nav-views-panel`, `openAppNav(page)`. |
| G3 | 10 / 10 | #740 record UX: activity is a collapsed `<details>` (record-history 3, approvals-ui timeline 1); the setup MFE answers `private, no-cache` with an ETag (setup-mfe 1); calendar chips read the collection label when there is no display field (list-views 1 + 4 skipped). | test | #790 |
| G4 | 8 / 7 | Phase 6 contract drift: `x-kn-state` (#768, api components 1); metadata-contract 5 (#746 meta-schema, the `egress-hosts` and `apis` types without builders, tenant-modules' computed attributes); authz profiles 1 (`KN_FILES__USE`, #739; kn has kn-files); ports 1 (kn-notify registry `version: 2`, #766). | test | #791 |
| G5 | 31 / 31 | modules billing 1 + 20, entitlements 1 + 9: the admin buyer needs `KN_BILLING__MEMBER`, which spec p4/12 C5 grants to no profile, and a built-in profile's system permissions cannot change (`core-authz/src/profiles.rs` `BuiltInProfiles`). Masked in diagnostic 2 by earlier serial failures. | **product decision** | none yet (below) |
| G6 | 3 / 2 | auth: jit "the seat quota refuses a created user": a JIT-created user skips `quota.max-users` (`PlatformWriter::runs_quota` in `core-metadata/src/actor.rs` answers false for `Purpose::Federation`; spec p5/07 C12 says it runs). password-recovery "only a recoverable user gets a link": raced the password-changed notice. portal-sign-in "a link is refused once the method is disabled": expected an `authMethod` the audit omits when the attempt named none (p5/10 C17). | product (1), test (2) | quota: #800 (security); #792 |
| G7 | 14 / 14 | platform-modules stale tests: cli-commands audit 1 (`audit platform --type tenant.created`, match `targetId`); mcp-config 1 + 7 (the consent case planned a type the consent opens); mcp 1 + 4 (a hidden-field filter is 403 `FORBIDDEN`, p2/24 rule 3). | test | #793 |
| G8 | 5 / 0 | all-in-one product and timing, below. | product (3), test (1), timing (1) | #796, #801, #799, #795 |
| G9 | 2 / 0 | platform lost-event: `RECOVER_CMD` returned when the restarted replica's container started, before it was healthy; round-robin DNS sent writes to it. config packages-page "a destructive plan needs an explicit tick": a 503 under load (probably `SCHEMA_BUSY`), not reproduced. | gate stack, flake | #794 (lost-event); packages-page none |
| G10 | 3 / 3 | Self-skipped cases count as not passed: sign-in-methods "an MFA rule no code serves is refused" skips itself since p5/05 was built; config-items "a delete of a package row…" (no core collection row on the gate tenant) and "a member without CUSTOMIZE_APPLICATION…" (the gate's member profile lacks `VIEW_SETUP`). All three also in diagnostic 2 and this run's split. | test, gate stack | #797 drops the MFA case (kn-auth 347 → 346). config-items: not fixed (below). |

| S1 | 0 / 1 | identity refresh "a tenant that leaves ACTIVE loses every grant": kn-core-2 answered `GET /{slug}/api/me` 404 0.75 s after the new tenant's create committed (16:20:39.4 → 16:20:40.155); the request had resolved its tenant and user (`kn.tenant.id`, `kn.user.id`), so the 404 comes after the tenant lookup, while core-2 had not caught up with the new tenant. Spec p2/14 answers `503` while a replica converges. | product (kn-core), undetermined | none yet: trace core-authz `signed_in`'s not-found paths on a second replica. |
| S2 | 0 / 1 | modules module-ui "(browser) a member's page that places no module component loads no module file": its install setup got `503 DATABASE_BUSY` on `POST /api/tenant-module-applies`, and `planAndApply` never retried it. | test | #798 |

Totals: all-in-one 10 + 10 + 8 + 31 + 3 + 14 + 5 + 2 + 3 = 86; split 10 + 10 + 7 + 31 + 2 + 14 + 3
+ 1 + 1 = 79. In split, G4 has no authz profiles case (split runs no kn-files), and G6 has no
password-recovery case.

### G8 in detail

| Case | Cause | Fix |
|---|---|---|
| modules module-routes "a ws route relays messages both ways…" | A request that misses the module-route table re-checks the tenant policy as an authenticated caller (p4/06 C9). The re-check was always `Kind::Http`, so a socket whose bearer rides in a `kn.bearer.` subprotocol entry looked anonymous, never drove a refresh (C6) and got 401. | #796 (kn-edge, security) |
| modules module-routes "an unknown module, route or method is 404…" | The anonymous POST `/hook` right after install raced the policy follower, a window the spec allows. | #795: poll until 202 (15 s). |
| platform-modules observability "another tenant's trace…", "no query string or token reaches…" | Traces merged: `kn-core/src/extensions/code.rs` held `span.enter()` across an `.await`, and kn's in-process edge entry span inherited it, so unrelated requests joined one trace. Tempo answered 422 (trace too large), which `kn-observability` `query/tempo.rs:452-456` maps to 404. | #801 (security): the edge entry span is a root (`parent: None`), and code.rs uses `.instrument(span)`. |
| authz-runtime "P2.14 paired replicas refuse observed loss…" | After a NATS reconnect, `TenantPolicies::load_all` (`kn-edge-core/src/tenant_policies.rs`) reloaded 11 tenants one after another, 0.5–1.4 s each on the loaded all-in-one core, past the case's 5 s window. | #799 (security): tenants load 8 at a time. |

## PRs

| PR | Group | State on 2026-11-23 |
|---|---|---|
| [#788](https://github.com/kelta-io/kn-dev/pull/788) | G1 secret scan | merged |
| [#789](https://github.com/kelta-io/kn-dev/pull/789) | G2 | merged |
| [#790](https://github.com/kelta-io/kn-dev/pull/790) | G3 | merged |
| [#791](https://github.com/kelta-io/kn-dev/pull/791) | G4 | merged |
| [#792](https://github.com/kelta-io/kn-dev/pull/792) | G6 (2 test cases) | merged |
| [#793](https://github.com/kelta-io/kn-dev/pull/793) | G7 | merged |
| [#794](https://github.com/kelta-io/kn-dev/pull/794) | G9 lost-event | merged |
| [#795](https://github.com/kelta-io/kn-dev/pull/795) | G8 module-routes `/hook` | merged |
| [#796](https://github.com/kelta-io/kn-dev/pull/796) | G8 module-routes socket (security) | merged |
| [#797](https://github.com/kelta-io/kn-dev/pull/797) | G10 MFA case | merged |
| [#798](https://github.com/kelta-io/kn-dev/pull/798) | S2 | open, auto-merge |
| [#799](https://github.com/kelta-io/kn-dev/pull/799) | G8 authz-runtime (security) | open, waits for review |
| [#800](https://github.com/kelta-io/kn-dev/pull/800) | G6 jit seat quota (security) | open, waits for review |
| [#801](https://github.com/kelta-io/kn-dev/pull/801) | G8 observability (security) | open, waits for review |

## Product decisions for Craig

1. **Billing buyer (G5, 31 cases).** Who holds `KN_BILLING__MEMBER`? Either kn-billing's package
   grants it to the built-in profiles (as kn-files does `KN_FILES__USE`), or the billing and
   entitlements suites buy as a custom-profile member. Spec p4/12 C5 grants it to no profile.
2. **Trace too large (G8).** `kn-observability` answers 404 when Tempo refuses a trace as too large
   (422). Keep 404, or answer a distinct error (for example 424 `TELEMETRY_ANSWER_TOO_LARGE`)?
3. **Menu counts behind Views (G2).** #741 hides p3/12 C10's waiting-on-me count inside the Views
   popover; the case now opens it. Should the count show on the closed button?
4. **List chips without a display field (G3).** Calendar, gallery and kanban chips all read the
   collection label when a collection has no display field. Fall back to the record id instead?
5. **`tenant.created` audit target (G7).** The row's `targetId` is the new tenant, `targetTenantId`
   is not; the cli case now matches `targetId`. Confirm that is the intended shape.
6. **packages-page 503 (G9).** Should the packages page retry a `503` with `Retry-After` on a
   destructive apply, as the other admin pages do?

## Not fixed here

- config-items' two self-skips (G10): the gate tenant has no `provenance=core` collection row, and
  the gate's member profile lacks `VIEW_SETUP`. Either the fixtures provide both, or the cases make
  their own; either is a gate-stack change for another session.
- #741 hardcodes the view name `customer-directory-tree` (`kn-shell/src/chrome/AppChrome.tsx`,
  `kn-shell/src/pages/blocks.tsx:38`), which reads like a rule 0/1 slip.
- About 98 `503`s on `/api/ui/manifest` in the all-in-one logs, all retried; no case failed on them.

## Compared with diagnostic 2

Diagnostic 2's all-in-one stopped in the fixtures (F1), so this is the first all-in-one case run.
Against diagnostic 2's split:

- **Still failing:** the secret leak (G1); auth 3 (G6); the sign-in-methods and config-items skips
  (G10); authz profiles, metadata-contract, billing and entitlements, cli, mcp-config, mcp.
- **New since diagnostic 2** (Phase 6 changes since `5728db4f`): ui and ui-runtime (#740, #741),
  api components (#768), metadata-contract builders (#746), ports (#766).
- **Split only:** S1 (identity refresh 404 on core-2) and S2 (module-ui busy apply).
- **All-in-one only:** module-routes, observability, lost-event, authz-runtime, and authz
  profiles' `KN_FILES__USE` (#739: kn links kn-files, the split stack runs none).
