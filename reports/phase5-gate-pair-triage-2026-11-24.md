# Phase 5 gate pair, run 1 triage (2026-11-24)

Gate run [45286621949](https://github.com/kelta-io/kn-dev/actions/runs/45286621949) (dispatch
`phase=5 runs=2`), run 1 of the pair in both topologies: kn-dev `37d6a84c` (#814), platform pin
`da74ac49` plus kn-billing `v0.3.0`, distribution sha256 `638e968d…` in both. Nothing here is a
gate pass. Diagnostic 3 is [`phase5-gate-triage-2026-11-23.md`](phase5-gate-triage-2026-11-23.md)
(run 45204469079).

| Topology | Gate cases passed | Not passed | Secret scan | Diagnostic 3 |
|---|---|---|---|---|
| all-in-one | 2603 of 3081 | 478 (34 failed, 240 missing, 179 not run, 25 skipped) | clean | 2996 of 3082 |
| split | 3041 of 3085 | 44 (17 failed, 2 timed out, 25 skipped) | clean | 3102 of 3181 |

The all-in-one regression is one cause (A): the edge's tenant policy follower closed both kn
replicas for most of 00:55–01:08 UTC. Every suite that started in that window failed at its first
request: `kn-authz-runtime` and `kn-config` could not sign in (`gate-a@example.com could not sign
in … supervised: exit 1`), `kn-ui` failed its sign-in setup (179 cases not run), `kn-ui-runtime`
could not mint its PAT, and `kn-ui-runtime-admin` got `503` on 23 of 36 cases. That is 449 of the
478. Without A, all-in-one would have had 29 failures, all also in split.

## Cause groups

Counts are all-in-one / split.

| # | Cases | Cause | Side | Fix |
|---|---|---|---|---|
| A | 449 / 5 | The edge's tenant policy follower closes, and a failed backstop keeps it closed for 600 s (below). all-in-one: api 4, authz system-grants 1, authz-runtime 1, config 93, ui 180, ui-runtime 146, ui-runtime-admin 23, platform lost-event 1. split: authz-runtime 1, ui-runtime-admin recovery 3, platform lost-event 1. | product (kn-edge, kn-nats) | #825 (security), below |
| B | 20 / 20 | billing "the portal refuses a member with no Stripe customer…" expects the admin to have no Stripe customer yet, but the earlier case "a portal member lists and reads only their own subscription" subscribes the admin, which maps it to a customer. kn-billing then answers `200` and core refuses stripe-mock's host (`502 MODULE_ANSWER_REFUSED`); the 19 serial cases after it skip. This case order has always been wrong: diagnostic 3's G5 (no `KN_BILLING__MEMBER`) stopped the file at its first case. kn-billing v0.3.0 (#806) fixed G5. | test | #822 |
| C | 2 / 2 | entitlements "a plan's entitlement change reaches its members at the next maintenance run" (+1 serial skip): kn-billing's maintenance step 2 recomputes a member when `row.computedAt < plan.entitlementsChangedAt`, both cut to whole seconds (`records.rs` `seconds`, `jobs/maintenance.rs`). The row was computed at 01:45:06.17 and the plan changed at 01:45:06.42, so both are second 06 and the member is never recomputed, by this run or a later one. Also masked by G5 in diagnostic 3. | product (kn-billing) | kelta-io/kn-billing#12: `computedAt` and `entitlementsChangedAt` in milliseconds; then a release and pin (orchestrator) |
| D | 6 / 6 | mcp-config "an access step needs an approval" (+5 serial skips) plans `ownerScope: 'owner'`; `collections.v1` allows `NONE`, `PORTAL`, `ALL`, so the plan is `422 TREE_INVALID`. The case has had this value since #673; diagnostic 3's G7 failure earlier in the file hid it. | test | #822 |
| E | 1 / 0 | auth portal-sign-in "a portal caller renders only portal views": `GET /{slug}/oauth2/authorize` answered `503` after 1026 ms (03:00:46) on a loaded database. A `COMMIT` took 2.16 s and an advisory lock 1.16 s in the same second. Not in diagnostic 3. | undetermined | none: watch in the re-pair |
| S1 | 0 / 3 | conformance-notify and conformance-p5 (kn-notify, kn-mcp, kn-observability): `compose config failed`. #779 added `kn-alerting-conformance` and `kn-support-conformance` to `compose/modules.yaml` in profile `conformance`, with builds that read the `github_token` secret. The Phase 4/5 gate overlays reset that secret, so `COMPOSE_PROFILES=kit,conformance docker compose config` refuses the project: `service "kn-alerting-conformance" refers to undefined build secret github_token`. Only the native targets run `stack_config`, so the billing and stub targets still pass. | gate stack | #824 |
| S2 | 0 / 3 | ui-runtime builder "a record page starts from the generated view…" and "the builder edits a setup view…", ui-runtime-admin "the builder changes a setup view…": no `builder-canvas`. #781 (record pages) and #782 (setup views) draw these drafts on the live design surface (`useLiveDesign`: `Preview` plus `builder-outline`), whose Outline and Palette are toolbar tools hidden until opened; `builder-canvas` is only the classic canvas now. #781 updated its unit test, not the acceptance cases or spec p2/35. | test; product decision | [#829](https://github.com/kelta-io/kn-dev/pull/829): the cases open the Outline or Palette tool, spec p2/35 R4. [#832](https://github.com/kelta-io/kn-dev/pull/832) (Craig: "Yes, open Outline"): the Outline opens by default while the stage cannot draw |
| S3 | 0 / 2 | platform-modules "the monitoring pages are in the setup hub" (no `Requests` link) and "the relay page is on the setup hub…" (no `setup-item-kn-notify.email-relay`). Not #783 or #785: at 01:48:43 ui-runtime-admin's "safe mode recovers a broken admin view" set `core.setup` to `{"broken":true}` by SQL, the split edge was closed until about 01:51:49 (A), its reset and every `resetAdminUi` answered `503`, and `core.setup` stayed broken for the rest of the run. A broken `core.setup` drops the hub's `kn.setup-directory` but keeps the sidebar: cases that match sidebar route titles passed, `Requests` (the directory entry's name with its description) and `setup-item-*` did not. | test (after A) | [#833](https://github.com/kelta-io/kn-dev/pull/833): `breakViewBySql` puts the kept definition back in the case's `finally` while the row is still broken; #825 removes the 503 window |
| S4 | 0 / 1 | ui a11y "a crowded top bar keeps every link clear…": "Views links another element covers". The Views panel scrolls (`max-h-[60vh]`, about 13 rows at 1280x720) and the gate tenant holds about 70 collections; the case hit-tested links below the fold without scrolling them into view, and the 55 reported ids are exactly the end of the list. Nothing overlaps the panel (a `z-50` portal over the `z-20` header). Diagnostic 3 failed earlier in the case (the pre-popover locator #789 fixed). | test | [#828](https://github.com/kelta-io/kn-dev/pull/828): `scrollIntoView` before each link's check |
| S5 | 0 / 1 | ui generated-admin-workflows "a stale save is refused…": timed out (60 s). The save, its `409` and the conflict dialog passed; on `/setup-audit` no filtered read left the browser. #783 seeded the audit filters and labelled the type filter "Configuration type" (`kn-core/metadata/system/records/ui-views.json`), so `getByLabel(/^type$/i)` matched nothing. Deterministic on main. | test | [#830](https://github.com/kelta-io/kn-dev/pull/830): the label matches either name |
| S6 | 0 / 1 | auth password-recovery "a reset unlocks a locked-out user": the `400` is the first-password claim (`claimPassword`), not the reset. kn-identity ran the policy and history-hash calls, then `claim-link.redeem-failed`: the second check in `delivery/redeem.rs` applies the personal-data rule with the user's email and name, which refuses any 3+ character segment of them; test users are `acc-…` "Acceptance User", and `newPassword()`'s random tail holds `acc` or `user` about once in 1,500 (293 redeems this run). About 70% sure: the refusal reason is only in the audit event. | test | [#831](https://github.com/kelta-io/kn-dev/pull/831): `newPassword()` draws again on `/acc\|user/i` |

Totals: all-in-one 449 + 20 + 2 + 6 + 1 = 478; split 5 + 20 + 2 + 6 + 3 + 3 + 2 + 1 + 1 + 1 = 44.

All-in-one never reached most of `kn-config`, `kn-ui`, `kn-ui-runtime` and
`kn-ui-runtime-admin`, so S2–S5 probably fail there too. Only split shows those suites on this pin.

### A in detail

Evidence is from the containers' logs in the artifacts
`p5-gate-45286621949-1-all-in-one` and `-split`, compared with diagnostic 3's.

1. **#799 makes every full reload a burst.** `TenantPolicies::load_all`
   (`kn-edge-core/src/tenant_policies.rs`) runs on every `reloaded` delivery: the config backstop
   every `cache.backstop-ttl-seconds` (600 s), a NATS reconnect, a recreated consumer. It first
   closes every tenant (`follower_lost`), then refetches each tenant's document from core. Since
   #799 it fetches 8 at a time (`LOAD_CONCURRENCY`).
   - In diagnostic 3 (sequential) the backstop's 13 fetches took 30–60 ms each, 0.7 s in all, and
     no fetch timed out (no `tenant policy load failed` line in either replica).
   - In this run each 8-wide reload left 5–9 tenants with `no answer within 2000 ms`: 145 lines
     across the two all-in-one replicas and 46 on the split edge. In the same seconds every other
     in-process call to core timed out too: JWKS, settings layers, quota usage, connected apps.
     Core was saturated, not one tenant. Core's pool is `DATABASE_POOL_MAX` 10, shared with the
     API traffic and core's own config reload at the same moment, so pool waits are the likely
     bottleneck.
   - Each failed tenant stays closed while it is retried alone, about 28 s of backoff over 10
     attempts. The edge answers `503 SERVICE_UNAVAILABLE` (`PolicyUnavailable`) for it. That is the
     `503` of api (23:27, 23:28, 23:58, 00:08, each a backstop), lost-event (the reconnect at
     00:15:26, which failed `gate-a` at 00:15:28) and split authz-runtime (the reconnect the case
     forces, 12 failures at 00:54).
2. **A failed backstop closes the edge for a whole period.** At 00:55:20 kn-1's backstop failed:
   `config backstop reload failed; the next one retries`, `route table fetch failed:
   /internal/edge-routes: no answer within 2000 ms`. At 00:58:30 kn-2's failed (`settings source`).
   On any backstop error `ConfigSubscription::run` (`kn-sdk-rust/crates/kn-nats/src/config.rs`)
   calls the subscription's invalidation hook. For the edge that hook is `invalidate_authorization`
   (`kn-edge-core/src/startup.rs`), which runs `follower_lost` and closes every tenant. Then it
   sleeps a full period. Nothing else reopens the follower: tenant row events skip a follower that
   is not ready. So kn-1 refetched no tenant policy from 00:55:23 to 01:05:20, and kn-2 from 00:58:30
   to 01:08:30, exactly 600 s each. Core logged almost no tenant API request in that window. Split
   lost its edge the same way from 01:48:53 (ui-runtime-admin's recovery cases, 01:48–01:51).
   Spec p2/14 records this behaviour ("a failed backstop waits for its next tick"; gate p2-b10
   lost every tenant for one 600 s tick). Since #799, a backstop handler fails often enough to
   trigger it in a run.
3. **The gate's own sign-in does not retry.** `acceptance/gate/env.sh` `mint` and `pat` give up on
   the first failed answer, so one `503` loses a whole suite (240 `missing`). This only amplifies
   A; with A fixed it would not matter, and a retry would not have survived a 600 s closure.

Fix ([#825](https://github.com/kelta-io/kn-dev/pull/825), security: `kn-edge/`):

- **kn-nats.** A failed backstop retries after `events.subscribe.retry-ms` (5 s), as a failed
  delivery does, instead of after a full period. The hook still closes the follower at once, so
  nothing is served on old policy, but the follower reopens within seconds.
- **kn-edge.** `LOAD_CONCURRENCY` 8 → 2: about half the sequential reload time after a reconnect,
  without the burst that starved core.
- **Spec p2/14.** The "failed backstop waits for its next tick" sentence is amended.

Risk: authz-runtime's 5 s window after its forced reconnect may still be tight at 2 at a time
(diagnostic 3's sequential reload took 0.5–1.4 s per tenant there).

Recommended follow-up (a design call, not in #825): a periodic backstop should not close a
tenant whose installed document is at core's head. It could compare each tenant's generation with
`authz-head` and refetch only the tenants that are behind, keeping a reconnect and a gap
fail-closed. Spec p2/14 now says a `reloaded` delivery cannot tell its causes apart; the
subscription can, because it makes the backstop's delivery itself.

## PRs

| PR | Group | State on 2026-11-24 |
|---|---|---|
| [#826](https://github.com/kelta-io/kn-dev/pull/826), this update | — | merged; this update auto-merge |
| [#825](https://github.com/kelta-io/kn-dev/pull/825) | A (security) | open, waits for Craig's review |
| [#822](https://github.com/kelta-io/kn-dev/pull/822) | B, D (test) | merged |
| [#824](https://github.com/kelta-io/kn-dev/pull/824) | S1 (gate stack) | merged |
| [kelta-io/kn-billing#12](https://github.com/kelta-io/kn-billing/pull/12) | C | merged; then a kn-billing release and a pin (orchestrator) |
| [#828](https://github.com/kelta-io/kn-dev/pull/828) | S4 (test) | merged |
| [#829](https://github.com/kelta-io/kn-dev/pull/829) | S2 (test, spec p2/35) | merged |
| [#830](https://github.com/kelta-io/kn-dev/pull/830) | S5 (test) | merged |
| [#831](https://github.com/kelta-io/kn-dev/pull/831) | S6 (test) | merged |
| [#832](https://github.com/kelta-io/kn-dev/pull/832) | S2 (kn-shell: the Outline opens while the stage cannot draw) | merged |
| [#833](https://github.com/kelta-io/kn-dev/pull/833) | S3 (test) | open, auto-merge |

## Not fixed here

- E: a single `503` from the issuer under database load; watch it in the re-pair.
- The split edge's closed window (A) was the first failure behind S3 and ui-runtime-admin's
  recovery cases; #825 is its fix.
- Product questions raised by the S-group traces, for Craig (none blocks a fix):
  - S4: a Views panel of about 70 entries is a flat list in `60vh` (about 13 rows visible at
    720 px). Add a filter box or sections? The command palette already finds a view by name.
  - S5: the seeded audit filters carry English labels ("Configuration type", "Changed at") that
    bypass the `core.audit.*` translations. Drop `label` from the seed?

## Compared with diagnostic 3

- **Fixed since diagnostic 3:** 36 of all-in-one's 86 and 49 of split's 79 not-passed cases now
  pass: G1 (secret scan), G2–G4, G6, G7, G8, G10 and S1/S2.
- **New in this run:** A (#799), S1 (#779), S2 (#781, #782), S3, S6, E.
- **Exposed now that the cases before them pass:** B and C (behind G5 until kn-billing v0.3.0),
  D (behind G7 until #793).
- **Still failing:** lost-event (diagnostic 3's G9 is fixed by #794; this run's cause is A), S4
  (a11y, both runs' split).
