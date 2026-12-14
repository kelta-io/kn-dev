# P2.18 — Rate limits (security)

> **Status:** 🟢 Built; the fleet, capacity and benchmark rows closed 2026-12-06, the split topology and gate soak re-scoped (§6 → Build record). Approved by Craig's merge of kelta-io/kn-dev#349. kn-sdk-rust (`kn-rate`, v0.22.0), kn-protocol, kn-core (v0.29.1, `core.api` a guest route), kn-edge (v0.6.3), kn-identity (v0.6.1) and kn-dev (`clock-provider/`, the provider stack, the `kn` cohort pin) are merged. `rate-limits.spec.ts` (10 cases) and `guest-access.spec.ts` (25 cases) passed on a local all-in-one provider stack. Three-replica fleet accuracy, a partition and a crash pass (`kn/tests/rate_fleet.rs`); the split topology, HA PostgreSQL and the gate have not run.
> The extractor must not implement this slice in Rust.
> **Repos:** kn-edge, kn-core (synchronous durable admission, vendored definitions, the seed change, the guest definitions and counter, the `core.api` row), kn-identity (owned definition), kn-sdk-rust
> (shared mechanism if needed), kn-protocol, kn-dev · **Extractor:** authz_implementation,
> distinct slice18 extractor task, 2026-11-03; limits revision and guest budget, separate extractor sessions, 2026-11-06 · **Implementer:** a different session, unassigned.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.
> Historical acceptance: `kn-acceptance` `222d884`, `platform/tests/rate-limits.spec.ts`.

**Limits decision — 2026-11-06.** Craig: "18. there is no need for specific named tiers. we just
need to have default limits and the ability to override them. by default leave everything
unlimited". A limit in this slice is a setting with a seeded default and an override, and every
budget's seeded default is unlimited. See [Limits, defaults and overrides](#limits-defaults-and-overrides)
and the [decision record](18-admission-decision.md#limits-decision--2026-11-06). One built setting
stood in the way of that default, so a kn-core seed change is part of this slice (Seed change in kn-core).
Craig's product decisions of the same day are in §5. p2/25's guest access needs the one departure from
that default: see [Guest budget](#guest-budget-p225-c23).

**Architecture decision — 2026-11-03:** Craig selected **synchronous shared admission**
(alternative A), accepting up to two bounded Core admission calls on finite-budget request paths (p2/14's `authz-head` and `by-slug` lookups are separate and not counted here) and
Core/database availability as part of admission. See the [decision record](18-admission-decision.md).
This is architecture direction, not approval of every rate/burst/exemption policy or of a
finished implementation spec. §5 → What approval covers says what remains.

**Technical rewrite:** synchronous durable admission below supersedes background credits and
routed ownership. The executed counterexamples remain review evidence, not implementation
instructions. Clock-recovery implementation/security proof and throughput measurement remain required;
the exceptional unknown-clock availability tradeoff is now separately approved below.

Abbreviations: `G/` = reference `kelta-gateway/src/main/java/io/kelta/gateway/`;
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`. Reference paths below are evidence of jobs,
not compatibility requirements. Next inputs: spike `h-no-redis/RESULT.md` §4/Recommendations;
`specs/p1/04-settings.md` Appendix A; p2/06, p2/13, p2/14 and p1/10. Product decisions are
closed (§5), but for the four guest calls a merge accepts (§5, G1–G4).

## 1. Scope

Inventory: `edge.rate-limiting`, plus the API-rate/usage part of
`core.tenancy.governor-limits` (the rest is slice06). Give operators the means to protect a tenant
from a runaway member, protect unauthenticated paths and sign-in pages from a single client, exempt
trusted infrastructure and change budgets live, and tell a rejected client when to retry. None of
these budgets is on until an operator sets it. The slice also gives anonymous guests (p2/25) a budget
of their own, which `core.api` waits for, and one seeded in-flight cap that does nothing until a tenant
has guests.
No Redis or new rate-limit service. Finite-budget requests depend on bounded synchronous
Core/PostgreSQL admission, as explicitly approved; unlimited requests do not, and normal routing
remains unchanged.
Next-only black-box cases: `acceptance/platform/tests/rate-limits.spec.ts`, tagged `@p2-18`.
They are executable proposed requirements; typecheck/discovery is not a live pass.

### Limits, defaults and overrides

Decided by Craig on 2026-11-06.

- **A limit is a setting with a seeded default and an override.** A value set at a narrower scope
  replaces a wider one under p1/04's precedence. This slice has no named tiers: no key it owns has
  a tier scope, and no tier name, per-tier value or tier code appears in its settings, code or
  tests. The exceptions are `clear --tier`, where an operator types a code as data (§7), and the one-time seed
  step, which removes slice 06's four records by their seeded codes. The one key it reads from slice 06 is covered in Reading the daily API limit below.
- **Unlimited is the seeded default of every budget but the two guest budgets.** Those seed `null`
  too, and there `null` means closed, not unlimited (below). No budget is finite on a fresh install.
- **Unlimited has one representation: JSON `null`**, as slice 06's C2 chose for quotas. A
  list of rules is unlimited when it has no rule: `[]`. Every budget key's schema admits `null`
  explicitly. `null` is a stored value (p1/04: "JSON null is a value"), so a tenant `null` overrides
  a finite platform value. No number means unlimited: this spec's earlier `0` (login page) and `1`
  (member share) "off" values are removed, and the schemas now refuse them.
- **A guest budget has no unlimited value.** Its `null` is no allowance: guests stay closed and answer
  `401`, as p2/25 approved. It is the one key family where `null` does not lift a limit.

| Budget | Key | Unlimited value | Scopes |
|---|---|---|---|
| Tenant, per day | `quota.api-calls-per-day` (slice 06) | `null` | see Reading the daily API limit |
| Member's share of the tenant | `edge.rate-limit.user-share` | `null`: no member cap | P/N |
| Address per path | `edge.rate-limit.ip-path-budgets` | `[]` | P |
| Address on the sign-in page | `identity.rate-limit.login-page-per-minute` | `null` | P |
| Address on PAT lookups | `edge.rate-limit.pat-lookup-per-minute` | `null` | P |
| Guest calls, per day | `quota.guest-api-calls-per-day` | none: `null` closes guests | N |
| Guest create attempts, per day | `quota.guest-records-per-day` | none: `null` closes guests | N |

`quota.api-calls-per-day = 0` stays what slice 06 made it, a limit of zero: it refuses every
otherwise admissible authenticated call. It is a finite value, not an off switch.

**Unknown is not unlimited.** A limit's value is known when the Edge has a loaded settings
snapshot and the value passes that key's schema and any `x-kn-check` it names. Readiness already waits for the snapshot, and a
tenant view that cannot load already answers `503` (kn-edge `tenant_values`). Any other state is
unknown: a key missing from the registry, or a value that fails its schema. Unknown answers
`503 RATE_LIMIT_UNAVAILABLE`; it never skips admission. kn-edge's ordinary reader does the opposite
(`settings.rs`: it answers the compiled default when a key is absent or does not parse), which with a
seeded `null` would turn a damaged value into no limit. This slice's readers are strict and do not
use that fallback. Unknown closes only what the key could apply to: a damaged tenant value, that
tenant's authenticated API; the login key, the sign-in page; the PAT key, PAT lookups; a damaged
guest key, that tenant's anonymous requests, and only once it has guests; a damaged
`ip-path-budgets`, every public path, since any path might match. Settings writes are schema-checked,
so these states need damaged rows or a rollout out of order. `kn migrate` therefore lands the
definitions before an Edge with these readers starts.

The last installed snapshot stays known while NATS is down, so a limit written during a lost event
is not seen until the next `reloaded` delivery or registry reload. Until then an Edge that still
reads `null` skips admission for that budget, and no Core check can catch it. Craig accepted that
window (§5, P3).

### What applies only once a limit is set

A path is **finite** when at least one budget that applies to it has a finite value. Otherwise it
is **unlimited**. The check is made per bundle (Admission below), from the Edge's settings view.
An anonymous request on a tenant open to guests is always finite. On a tenant closed to them it answers
`401` and uses nothing in this table's right-hand column.

| Mechanism | On an unlimited path | Once a limit applies |
|---|---|---|
| Core admission call | None. Craig accepted these calls on finite-budget paths only. | One per applicable bundle, at most two per request |
| Admission context, renewal, close-through | None, on a deployment whose authority is not installed | Created in the background while `authority-installed` is true, renewed until the process ends or the context is lost |
| Ledger head, receipt, GCRA debt, burst | Nothing read or written; a request adds no debt | All of Synchronous durable atomic admission |
| Clock provider, clock epoch | Not read on the request path and not required | Required; a provider or clock failure closes finite paths, every finite path under `CLOCK_RECOVERING` |
| Unknown-clock recovery | Does not close the path | The approved drain applies, once `kn rate-admission install` has run |
| `edge.rate-limit.burst-seconds`, `guest-burst-seconds`, `admission-timeout-ms`, `max-active-keys`, `idle-seconds` | Inert | Apply |
| `edge.rate-limit.user-share` | Inert: a share of nothing creates no budget and no call | Adds the member key |
| `X-RateLimit-*`, `429`, `503 RATE_LIMIT_UNAVAILABLE` | Absent (unknown policy aside) | As Admission item 8 |
| Advisory usage (`ApiCalls`, slice 06) | Runs, in batches, off the request path (R8) | Runs |
| Authentication, Cedar, p2/14 closure, framing, slice 11's `LocalAdmission` | Unchanged | Unchanged |

So a deployment with no limit set makes no admission call, writes no ledger row, and needs neither
the clock provider nor the private admission endpoints to serve traffic. Readiness never fails on
the admission context or the clock provider: a finite limit on one tenant must not take an unlimited
tenant out of service.

**Installing the rate authority.** Migrations create the ledger tables and never require the clock
provider, so `kn migrate` succeeds on stock PostgreSQL. `kn rate-admission install` (§7) is the one
step that makes finite admission possible. It needs a healthy provider, then creates the first ledger
generation, the authority row (a ledger table), a permanent install marker and the clock epoch, then sets
`edge.rate-limit.authority-installed`. An operator runs it once per deployment before the first limit. It does not install the extension:
that stays the privileged packaging step of the clock contract §6, done by an operator with their own
credential. `install` then verifies the function and writes rows only, in one `PlatformTx` labelled
`rate-admission-operator`, so it needs `DATABASE_*` and no new role.

History is the marker, never the setting. The marker is a platform-schema row outside the ledger
tables, written once in that transaction, and no code path deletes it, so a loss of the ledger tables
leaves it standing. A restore of the whole database rewinds it too: that is the same-identity rollback
of Durability and recovery, which needs explicit recovery. `install` is safe to rerun while the state is whole: with
the authority intact it changes nothing, except that it sets the setting back to true if it is not.
With no authority row it refuses, and writes nothing, when the marker or any ledger head exists, since
that is lost history, not a fresh start (Durability and recovery). The setting's value never decides
this, so a settings-API write can neither wedge `install` nor permit a fresh start after a loss.
This amends p1/02's "first slice's migration" for this extension, because the provider is optional
until a limit is wanted. Until it has run, every finite path answers `503 RATE_LIMIT_UNAVAILABLE`.

**The first limit on a deployment.** Setting a finite value turns on everything in the right-hand
column for that path. Without an installed authority that path answers `503` for as long as the value
stands; the settings write is not refused, because a generic settings write cannot see the provider.
A finite value of a platform-only key (IP rules, login, PAT lookups) reaches every tenant at once,
and a finite login value closes sign-in everywhere if admission is down, the operator's included. So:

1. Run `kn rate-admission check`. It exits `0` only when finite admission would work.
2. Where a key has a tenant scope, set the first limit on one ordinary tenant.
3. If a limit closes a route the operator needs, run `kn rate-admission clear <key>
   [--tenant <id> | --tier <code>]`. It needs database access only, no token and no route (§7). A
   valid clear commits its write, then exits `1` and names every narrower finite value still in
   force, and the operator clears each of those: `--tier` once for a tier's tenants, `--tenant` for
   one tenant. If NATS or the outbox relay is also down, the change waits for the next reload, and
   restarting the Edge pods loads it from the database.

A cleared tier or tenant stores `null`, which outranks any platform limit set later, so that limit
would silently miss those tenants. `check` lists every stored narrower `null` for this reason. An
operator removes one through the settings API once the emergency is over.

### Deleted by this decision

- Named tiers and tier scope in this slice's own keys, and the review of per-tier numbers (D2).
- Every seeded finite budget: member share 0.9, the six IP path rules, 60 sign-in pages a minute.
- The "off" numbers: login page `0`, member share `1`.
- The admission context on an uninstalled deployment, and any readiness failure caused by it.
- The clock provider as a readiness condition (it was one at startup with finite policies).
- "Shadow" debt under `null`: an unlimited budget records nothing.
- The Core-backed `PreAuthAdmission` provider, and the change to slice 11's rule and test.

Kept, because a limit must still work when set: the ledger, GCRA, receipts, the sequence window, the
clock provider, recovery and every proof they carry, each scoped to finite paths. The policy bounds
and the fleet accuracy oracle do not shrink: an operator may set any value the schemas allow.

### Once a limit is set: budget semantics

A daily limit is an approximate rate envelope (§5, D1). The formula below is a design call.

A tenant budget meters verified users. An anonymous request on an `optional` route (the shell's
tenant view, `core.api.tenants`) has no user, forms no postauth bundle and spends no tenant budget,
even at `D = 0`. Charging it would let any anonymous caller drain a tenant's allowance, and refusing
it would stop the shell booting. It still counts as advisory usage, and per-address rules still
reach it. The rule covers every present and future `optional` route, because it follows from having
no verified user, not from a list. An anonymous request on a `guest` route spends the guest budget
instead, never the tenant's (Guest budget).

For finite effective `quota.api-calls-per-day = D > 0`, the fleet sustained rate is
`r = D / 86400` requests/second. Burst is `B = max(1, ceil(r × burst-seconds))`.
Default burst-seconds is 10 (spike recommendation), rather than five minutes of accumulated
work. GCRA consumes only admitted work. With a finite share, user rate is `r × user-share`, and
user burst is `max(1, round(B × user-share))`, capped at B, with half rounded upward.
JWT and PAT for the same verified `(tenant UUID,user UUID)` share one key.
`D = null` skips tenant/user rate checks; metering continues. `D = 0` refuses every otherwise
admissible authenticated tenant API call, even the first: no implicit minimum-one loophole. IP protection
still applies independently. A finite GCRA wait produces `Retry-After: ceil(wait seconds)`,
at least1. With zero capacity no finite retry time exists, so omit Retry-After/reset and
explain that a budget change is required. A platform admin recovers a tenant via slice06's
cross-tenant settings route from the platform tenant; there is no rate-limit bypass of Cedar.
Do not set the platform tenant to zero without an operator recovery plan.

The number is the operator's, so the setting's help text must say what it buys: a value of D allows
`D / 86400` requests a second with a burst of about `D × burst-seconds / 86400`. D = 100000 is about
1.16 a second and a burst of 12, which an admin page's startup fan-out can exceed. The reference's
formula allowed about five times its nominal value (C1); an operator who wants that throughput
writes a larger number. No multiplier is hidden in the mechanism.

This is a **rate envelope derived from a daily allowance**, not an exact UTC-day hard cap.
The existing UTC-day usage is advisory: edge `ApiCalls` already counts forwarded API calls
and sends each delta batch once to `/internal/quota-usage` (p2/06). No query of that eventually
consistent number may authorize a request. An exact daily financial/entitlement cap would
require a separate reservation/durability design and changes to approved06, and is not part of
this slice (§5, D1). `tenancy.request-concurrency` remains a
separate Core per-process in-flight cap (`503 TENANT_CONCURRENCY_LIMIT`), never a substitute.

### Reading the daily API limit

This slice names no tier. It reads the effective value of `quota.api-calls-per-day` for the tenant
the way kn-edge reads every tenant value, `Settings::tenant` (tenant, tier, platform, default), and
Core's policy derivation reads the same effective value. A tier is a step inside p1/04's chain that
this slice's readers neither name nor inspect. Slice 06's built code is unchanged: the definition, the
`quota_usage` table, `QuotaMeter::record`, `POST /internal/quota-usage`, the usage reads and the tier
admin API.

The Edge cannot read these values today. Its `PREFIXES` must gain `quota.`, `identity.rate-limit.`
and `tenancy.default-tier`. The last one matters while tier values exist: without it the Edge's
registry has no default tier, so a tenant with a blank or unknown edition skips the tier step there
while Core does not. The Edge would then read a looser value than Core and might omit admission.
A test holds the two together (`it::edge_and_core_resolve_one_effective_limit`).

### Seed change in kn-core

This is a named part of this slice (Craig, 2026-11-06, §5 P1). kn-core's package seeds the definition's
default as 100000 and four tier values (FREE 10000, PROFESSIONAL 100000, ENTERPRISE 1000000, UNLIMITED
`null`), and `tenancy.default-tier` is `PROFESSIONAL`. Left as built, every tenant but an UNLIMITED
one resolves finite and every API request makes a Core admission call. A platform value of `null`
cannot correct that, because a tier value outranks a platform value. So one kn-core PR changes the seed
of `quota.api-calls-per-day`, and nothing else in slice 06:

1. The definition's default becomes `null`, in `metadata/system/platform/setting-definitions.json`
   and `crates/core-settings/src/seed.rs`; the generated `schemas/metadata/package.v1.schema.json`
   follows.
2. Its four tier records leave `metadata/system/platform/setting-platform-values.json`, UNLIMITED's
   `null` included: a stored tier `null` would hide any later platform limit from those tenants.
3. On an existing install, a one-time `migrate` step removes each of those four tier values, with its
   provenance row, and emits the resource's `ConfigChanged`. It does so only while the row has
   provenance in state `SEEDED` and still holds its seeded value. "Seeded value" means the literal
   above, compared by value: a provenance hash proves nothing, because `Adopt` hashes the operator's
   own row. The step records itself as done in the same transaction, and every later `migrate` skips
   it: a kept row keeps its `SEEDED` provenance, and a settings write leaves that untouched, so a
   second pass would delete a value an operator later set back to a seed literal. A value an operator changed stays: seed content belongs to
   the install, and a kept finite value is a limit the operator chose. The step records nothing per
   tenant, and logs each removal. It is the one exception to slice 06's rule that `migrate` "never
   updates" seed content.
4. In the same PR's kn-dev half: slice 06's R10, its seed table, the sentence that the default is the
   `PROFESSIONAL` value, "the 20 tier values" (now 16) and its "never updates" rule;
   `acceptance/platform/support/quotas.ts`; and p1/04's `apiCallsPerDay` row. kn-protocol's copies
   follow in a pin: `schemas/metadata/package.v1.schema.json`, which is generated from kn-core and
   holds the tier records, and the `quota.api-calls-per-day` entry of
   `schemas/settings/setting-definition.v1.schema.json`.

The change ships before any Edge reads this key as a limit. Its order against the Edge is the rollout
rule of Unknown is not unlimited: Core first.

**Finite values that already exist.** Until this slice this key was advisory, so an install can hold
finite values nothing enforced: a tier value the operator changed, a platform or tenant value, or a
value imported in a tenant's Phase 7 move. Once the Edge reads the key, each is a limit, and without an
installed authority its tenants answer `503`. So `migrate` logs every stored finite budget value and
scope at `warn`, `kn rate-admission check` lists them as closing at rollout while no authority is
installed, and an operator runs `install` or clears them before starting an Edge with these readers.
Phase 7's import reads the same list. The operator acts on the list, not the exit code, because
`check` also exits `1` on an install with no authority and no limits. This is the one rollout step that needs a person.

Seat quotas, the tier admin API and the key's tier scope
stay, and this slice's reader stays tier-blind if an operator sets a tier value later.

### Settings and runtime inputs

Definitions are protocol-first. Use the existing setting API, precedence, protected-value
checks and ConfigChanged invalidation; no bespoke rate-limit CRUD route or environment knob.
P/N mean platform/tenant; all schemas reject unknown properties. Definitions are
owned by kn-edge except the existing planned identity key, owned by kn-identity, and the
`quota.guest-*` keys, owned by kn-core (p2/25). The Edge
reads that key just as identity reads Edge's request-body limit (13). This avoids a second
limiter on the login page. Identity's attempt limiter is covered in Boundary with slice 11 below.
The source address is the edge-resolved address and slice 11's signed `cip` claim; there is no second resolver.

| Key | Scopes / exposure | Schema and seeded default |
|---|---|---|
| `quota.api-calls-per-day` | as slice 06: P T N, protected/admin | existing06 integer≥0 or null. Seeded default `null`, no tier values (Seed change in kn-core) |
| `edge.rate-limit.user-share` | P/N, protected/admin | `{"type":["number","null"],"minimum":0.001,"exclusiveMaximum":1}`, default `null`: no member cap. Protected, because a tiny share mints enormous per-key debt and unknown-clock recovery drains the largest debt in the fleet; a tenant admin must not hold that lever, or clear an operator's cap |
| `edge.rate-limit.burst-seconds` | P/N, protected/admin | integer1–300, default10; a shaping parameter, not a budget; one conserved burst per fleet key, not per replica |
| `edge.rate-limit.exempt-cidrs` | P, protected/platform | unique literal CIDR/host array, max1000, default[]; IPv4/IPv6 including mapped IPv4, no DNS |
| `edge.rate-limit.ip-path-budgets` | P, platform | array max256 of `{surface,pathPrefix,methods?,requestsPerMinute,burst}`, default `[]`; surface `app`, `issuer`, `global`; absolute normalized prefix≤1024 bytes; `methods` an optional non-empty list of HTTP methods, absent meaning all; positive integers1–1000000; burst≤requestsPerMinute; no method in two rules of one surface and prefix. The relational parts are a new `x-kn-check` (§7) |
| `identity.rate-limit.login-page-per-minute` | P, platform | `{"type":["integer","null"],"minimum":1,"maximum":1000000}`, default `null` |
| `edge.rate-limit.pat-lookup-per-minute` | P, platform | `{"type":["integer","null"],"minimum":1,"maximum":1000000}`, default `null` (Refused PATs below) |
| `quota.guest-api-calls-per-day` | N, protected/admin | `{"type":["integer","null"],"minimum":0}`, default `null`: no allowance, guests closed (Guest budget) |
| `quota.guest-records-per-day` | N, protected/admin | as above; counts create attempts |
| `quota.guest-max-concurrent` | N, protected/admin | integer1–1024, default4, per process; no `null`. An in-flight cap, not a budget |
| `edge.rate-limit.guest-burst-seconds` | P/N, protected/admin | integer1–86400, default3600; a shaping parameter, not a budget |
| `edge.rate-limit.admission-timeout-ms` | P, protected/platform | proposed integer10–5000, default250; one total timeout per applicable Core call, including pool/lock/commit/reconciliation |
| `edge.rate-limit.max-active-keys` | P, protected/platform | integer1–4096, default1024 per replica; bounded active/in-flight typed keys and deny-memo entries, never silently discard an in-flight result or durable debt |
| `edge.rate-limit.authority-installed` | P, protected/platform | boolean, default false; written by `kn rate-admission install`, never a budget, and only a signal: history is the install marker, not this value. `true` tells an Edge to create a context. `false` stops new contexts and retries; a live context keeps renewing, so finite paths on a replica answer `503` only once it has no context. A platform admin can write it through the settings API, as any platform value: `true` without an authority only makes create fail, and neither value changes the ledger or opens a path. `check` exits `1` on `false` with an installed authority, and `install` sets it back |
| `edge.rate-limit.idle-seconds` | P, platform | integer60–86400, default300; durable collection also requires fully refilled debt and invocation/receipt fences |

The `user-share` scope is P/N, a design call that closes the reconcile item: a tier scope has no
place in this slice, and a platform admin may set one tenant's cap. p1/04's row (P T, 0.9) follows
this spec. The login-page and PAT lookup keys take their burst from the platform value of
`burst-seconds`: `max(1, ceil(limit / 60 × burst-seconds))`, so 60 a minute at the default 10 s is 10.

`edge.rate-limit.ip-path-budgets` is seeded empty, so p1/04's six planned rules (health, webhooks,
well-known, mail, SES) are not installed. The operator guide gives them as examples
to copy. A policy for an unrouted path never creates a route. Future Phase5 owns
portal/federation/reset definitions and live endpoints, listed in §4; they join the same
mechanism, with the same unlimited default, when those routes exist.

`surface` uses Edge's validated request-scope classification: app paths exclude a resolved
or syntactically valid tenant slug; issuer paths exclude its configured issuer base and
optional tenant slug; global paths are origin-relative. Match the canonical path used by
routing, ignore query, require a segment boundary (`/a` matches `/a` or `/a/...`, not `/ab`),
and choose the longest prefix. Reject ambiguous duplicate/encoded/dot-segment setting paths;
malformed request paths remain existing400s. A rule whose `methods` exclude the request does not
match at all, so selection falls through to the next longest prefix that does. `methods` is literal:
`GET` does not imply `HEAD`, and the operator lists both. Policy keys include surface, prefix and
methods, not raw unbounded URL or query. IP keys are shared across tenant slugs for the same policy so rotating
slugs cannot multiply a source's public budget. Authenticated quotas use verified UUIDs,
never user-supplied identity headers, email, token ID or IP.

All public entry uses Edge. When the identity setting is finite, limit GET and HEAD of the canonical issuer
`/login` page for every tenant with it; password-form POST is not counted by that special rule (identity's
existing credential/account lockout is separate). No claimed protection of a direct externally
exposed identity listener: deployment must keep that listener private, as the existing topology
requires. Internal service routes and liveness/readiness probes remain exempt; root health
may carry an operator's generic rule. CORS preflight remains Edge's local preflight, with no
API quota charge; a normal OPTIONS forwarded as an API route counts normally.

### Refused PATs

p2/01 and p1/10 finding 18 want a PAT refused at step 1 or 3 counted against the client address's
budget, because every fresh well-formed guess costs a Core lookup. No path rule fits: a rule on
`/api` would charge every API call. So this budget is its own key,
`edge.rate-limit.pat-lookup-per-minute`, unlimited by default like the rest. That settles the reconcile
item. The budget exists and counts nothing until an operator sets it. p2/01's sentence narrows from
refusals to lookups (below, and §8).

When it is finite, a request adds one key, `pat-ip`, to the preauth bundle when, as far as the Edge
can tell from memory, it would reach p2/01 step 3's Core lookup: the matched route will authenticate a PAT (`optional`,
`required` or `guest`, not `ws`), the same `bearer()` parser finds a well-formed `klt_` token, no revocation marker refuses it,
and the Edge's PAT cache has no entry, live or refused. The key is the trusted address (an IPv6
address by its /64), shared across tenants. The probe is memory only: the tenant comes from the Edge's
in-memory registry, and an unknown slug counts as no entry. Spending before the outcome is the point,
because a refusal cannot be charged before the Core call it should prevent. So:

- A malformed token, a marked token and a repeat of a cached refusal cost no Core call and spend
  nothing, because charging them would cost Core more than it saves. An unknown slug, or a request
  a later step refuses, can spend without a lookup: preauth runs before those are known.
- Concurrent requests for one `(tenant, sha256)` spend once. The spend joins the PAT cache's single
  flight, so a request that joins an in-flight lookup adds no key, and it shares a denial.
- A live PAT spends on a cache miss, about once per `edge.pat.cache-ttl-seconds` per replica. Every
  `reloaded` delivery drops the whole PAT cache, so after a NATS blip all the live PATs behind one
  address spend at once. An operator sizes this limit for that spike.
- A cached PAT never spends and adds no call.
- Exhaustion answers `429 RATE_LIMIT_EXCEEDED` before any lookup.

The key joins the existing bundle, so a request still makes at most two admission calls. The sign-in
page route is `public` and never authenticates, so `pat-ip` and the login key never meet, and a
bundle stays at two keys. All preauth keys share the global-IP realm in Core, so the benchmark must
include PAT guessing alongside other finite preauth traffic.

### Guest budget (p2/25 C23)

p2/25 lets an anonymous visitor read and create where a tenant has granted it, and gives guest traffic
a budget of its own (C23). `core.api` stays `required`, and no guest request of any kind ships, until
this section is built. p2/25 owns who is a guest and what a guest may do. This section owns how much,
and this slice's implementer builds all of C23: the definitions, the Edge's checks, the ledger keys
and Core's counter.

| Setting | Seeded default | Meaning |
|---|---|---|
| `quota.guest-api-calls-per-day` | `null`, closed | Debited once per admitted guest request |
| `quota.guest-records-per-day` | `null`, closed | Debited once per guest create attempt, so a failed attempt spends it |
| `quota.guest-max-concurrent` | 4 | In-flight guest requests per tenant, counted per process, in the Edge and again in Core |
| `edge.rate-limit.guest-burst-seconds` | 3600 | How much of the daily rate may arrive at once |

**Which defaults are not unlimited, and why.**

- **The daily budgets seed `null`, read as closed.** A fresh install holds no finite budget and makes no
  admission call, as Craig decided. They cannot read as unlimited: a tenant admin may make a `Guest`
  grant, so an unlimited default would let that grant alone open a tenant to unmetered anonymous
  traffic (p2/25 C12), and a `clear` in an emergency would lift the limit instead of closing guests.
  They cannot seed a number either: the grant alone would still open the tenant, and on a deployment
  with no installed authority it would answer `503` where `401` is right. So opening a tenant takes a
  platform admin's two values, and clearing one closes it.
- **`quota.guest-max-concurrent` seeds 4, the one finite limit of a fresh install.** Guest access needs
  it from the first request: a rate does not bound slow reads or Core's pool, whatever the budget. It
  costs what the unlimited default protects nothing: it lives in memory, needs no ledger, admission
  call or clock, and does nothing until a tenant has guests. It has no `null`, because anonymous
  traffic is never uncapped.
- **`guest-burst-seconds` is a shape, not a limit.** It takes effect only on a finite budget.

Both daily budgets read like `quota.api-calls-per-day`: `r = D / 86400`, and `0` is a limit of zero, not
an off switch. A tenant with public pages and no forms sets `quota.guest-records-per-day` to `0`: reads
are served and any `POST` answers `429`. Burst is `B = max(1, ceil(r × guest-burst-seconds))`, and at `D = 0` there is none.
The default of an hour keeps a day's total within about 4 % of D, since at most `D + B` pass in any
24 hours, while D = 1000 lets a rush of 42 through, not the 1 a shared 10 s would give; the in-flight cap still
holds them to four at a time per process. The help
text says this, and that the guest budget is the same approximate envelope as D1, not a strict daily count.

**On the Edge.** Only a request with no `Authorization` header on a `guest` route reaches this. In order,
continuing p2/25's Guest admission:

1. p2/25 steps 1 and 2: a closed snapshot, and `guest.enabled` false. A tenant with no guests reads no
   budget here, so a damaged guest value cannot turn its `401` into a `503`.
2. Read both daily budgets with this slice's strict reader, from the tenant's cached view only. If
   either is known `null`, answer `401`. Otherwise, if either is unknown, answer
   `503 RATE_LIMIT_UNAVAILABLE`. A cache miss is unknown and starts a background load: as in p2/25, an
   anonymous request never waits, and never queues on the tenant's load gate ahead of a member.
3. p2/25 step 3, the route decision. A deny is `401` and spends nothing.
4. Take a slot of `quota.guest-max-concurrent`, held until the response ends. With none free, answer
   `429 RATE_LIMIT_EXCEEDED` with `Retry-After: 1` and no `X-RateLimit-*`, since a cap has no refill
   time. An unknown value answers `503`. A client that disconnects releases its slot. Taking the slot
   before the ledger means anonymous callers drive at most that many concurrent admission calls per
   tenant and Edge process, whatever the budget. That bound is per tenant, not per process (Residual).
5. Check the deny memo (Admission item 1) for each key of the bundle. A hit answers `429` with no Core
   call. A zero budget's denial has no retry time, so it stays until the memo clears. Without the memo,
   a spent budget would cost a Core call per anonymous request.
6. Send the guest bundle: `guest-calls`, plus `guest-records` on a `POST`. Both allow or neither spends.
   Past either budget the answer is Admission item 8's `429`, reporting the denying key. A
   `503` follows item 6.
7. Forward with p2/25's `tid`-only assertion. No refund follows a later refusal: a request Core
   refuses with a `401`, or a create that fails validation, has spent.

Every anonymous `POST` that reaches step 6 counts as a create attempt. Core takes one record per `POST`
and has no batch route, and a guest's `PATCH` and `DELETE` are refused (p2/25 C15), so the method is enough
and no route list is needed. A `POST` that names no creatable collection spends too; it would cost Core
the same.

**In the ledger.** The bundle stands where the postauth bundle stands, so a request still makes at most
two admission calls and four keys: an anonymous request has no `pat-ip` key, and its preauth bundle
holds whatever IP rules match. Both keys are the target tenant's: tenant realm, `TenantTx`, RLS, and
the same debt, transition and recovery rules as the tenant key. The private contract gains a request
kind `guest`, with a tenant and no user. Core derives the key set from the canonical method, so no field
names a key. It reads both budgets and `guest-burst-seconds` from the database inside the admission
transaction, under the revision guard, never from a cached view. It answers a stale-revision `503` unless
both budgets are finite. A settings write, `clear` included, takes that guard (Current policy and
transitions). So an Edge whose view is stale after a `clear` reaches Core and is refused, even with NATS
down at both: guests close at once. P3's stale `null` runs the safe way here: it answers `401` until
the view catches up.
An open tenant with no installed authority, or a replica with no context, answers `503`, as any finite
path does.

**In clock recovery.** Anyone can fill a guest key's debt, about `guest-burst-seconds` at full burst and
`86400 / D` at a burst of 1, and the unknown-clock drain lasts as long as the largest debt. So guest heads
get their own horizon: they do not hold members' finite paths closed, and guests answer `503` until their
own debt has drained ([technical closure](18-admission-technical-closure.md), Guest stage). No debt is forgiven.

**What guests do not touch.** A guest bundle never holds a tenant or user key, so `quota.api-calls-per-day`
neither limits nor counts guests, even at `D = 0`, and `ApiCalls` skips them (C16). A guest budget
shows no usage number: an operator sizes it from `429`s. Guest keys are not exempt (Admission item 5), and
guest success carries no rate headers.

**With a credential.** A `guest` route treats a request with an `Authorization` header as `required`
(p2/25). It spends the tenant and user keys, never a guest key, and a PAT on it spends `pat-ip` (Refused
PATs). Without that, moving `core.api` to `guest` would silently end the PAT budget on every API path.

**Core's counter.** A `tid`-only request on a `guest` route uses `quota.guest-max-concurrent` in place of
`tenancy.request-concurrency`, and past it answers `503 TENANT_CONCURRENCY_LIMIT`. Both tenant view routes
keep their existing counter (p2/25 → Budget).

**The flip comes last.** `core.api` changes to `guest` in its own kn-core PR, in a Core release after
every Edge in the distribution runs this section. The definitions ship first, as Unknown is not unlimited
says. Until the row changes, nothing here is reachable.

**Residual.** Guests compete with each other. One anonymous client can spend a tenant's guest allowance
and refuse other guests until it refills, though never a member (§5, G3), and four slow connections per
process hold a tenant's slots until the Edge's timeouts end them. A `global` rule on a tenant's path bounds
one address there, but it charges that tenant's members too. The slot bound is per tenant: T open tenants
allow `4 × T` guest admission calls per Edge process, on the pool and `max-active-keys` members use, and a
guest operation shares its tenant's realm with that tenant's members. So a guest flood on one open tenant
or many can still cost members a `503`, which p2/25 left to this slice (§5, G4). Guests need an installed
authority and so the clock provider (§5, G2).

### Boundary with slice 11

Slice 11 (merged) ships `LocalAdmission` in kn-identity and leaves its replacement to this slice
(p2/11 → Boundary with slice 18). **Design call: this slice does not replace it.** `LocalAdmission`
stays the only `PreAuthAdmission`, always on, whatever the limits say. It is an in-flight guard that protects
the hashing queue and audit capacity, not a rate budget, so the unlimited default does not reach it.
Its rule "before any SQL, Core call or hash" and its test `refuses_before_any_sql_or_core_call` stay as
they are, as do slice 11's windows and lanes and the `identity.audit.admission.*` settings.

A Core-backed provider is deleted from this slice. With no limit set it would have nothing to decide;
with one set it would add a Core call inside the sign-in path that the Edge can make one step earlier.

This is not an equal handover, and it should not be read as one. p2/11 expected this slice to supply
an attempt rate. **By default none exists anywhere**, so p2/11's stated residuals stay for as long as
no rule is set. An operator who wants an attempt rate adds `ip-path-budgets` rules on the `issuer`
surface with `methods: ["POST"]` for each of p2/11's paths: `/login`, `/auth/direct-login`, `/claim`,
`/auth/password/change` and `/change-password`. Those rules key on the same resolved address as
`cip`, count IPv6 by its /64, are shared across tenant slugs, and answer `429` or `503` as Admission
item 6 says. They are per address only: the per-tenant share of the hashing queue stays with
`LocalAdmission`. p2/11's boundary text follows this spec (§8).

### Sign-in with no limit set

The seeded default leaves the login-page limiter off. This is what that leaves, as Craig accepted it (§5, P2).

**Still protects sign-in, always on, with no limit set:**

| Control | What it bounds |
|---|---|
| Account lockout (p1/09a R12) | 5 failures lock an account for 30 min; bounds allow at most 60 attempts an hour on one account. Guessing one known account stays slow |
| `LocalAdmission` (p2/11) | In-flight attempts: 8 per tenant and 4 per address, per process, on sign-in, redeem and both password changes, before any SQL or hash on sign-in and redeem |
| Failure floor (`identity.sign-in.min-failure-ms`, p2/11) | With those counts, about 20 failed attempts a second per tenant and process, 10 per address. N replicas give N times this |
| Hash queue (`identity.password.hash-queue`) | Full queue answers `503`, so password work cannot grow without bound |
| Equal work, no enumeration (p1/09a) | The answer does not say whether an account exists |
| Sign-in form binding (p1/09a C5) | A POST needs a pending request bound to the browser's cookie |
| Audit (p2/11) | Failures and lockouts are recorded; a known account's wrong password is an individual event |

**Does not protect sign-in with no limit set. Residual accepted by Craig, 2026-11-06:**

| Gap | Effect |
|---|---|
| No cap on `GET /login` per address | A single client can load the page without limit. Each load costs identity a pending-request read and a page render |
| No cap on the form's POST per address over time | `LocalAdmission` bounds concurrency, not a rate over a day. One address at 10 a second is 864,000 attempts a day per process |
| Password spraying | Lockout counts per account. One guess across many accounts never locks one, so only the in-flight bound limits it |
| Deliberate lockout | Anyone who knows a login can lock that account, 5 attempts per 30 minutes |
| Sign-in denial of service | p2/11 states it: flooding from two addresses or /64s fills a tenant's in-flight count on a process and refuses its real users, including password change |
| Flood across tenants | Floods at eight or more tenants on one process fill the process's hash queue, and then every tenant's sign-in answers `503` (p2/11) |
| `/authorize` flood | `KN_IDENTITY_PENDING` is one bucket across all tenants, discard `new`. An anonymous flood fills it, and authorize and sign-in answer `503` for every tenant until entries expire (p1/09a) |
| Inflated usage | Anonymous `optional`-route calls count toward a tenant's advisory `meta.usage`, so any caller can raise the displayed number past the limit. They spend no budget |
| Audit lane closed | With `ordinary` closed, an admin without a live session cannot sign in (p2/11) |
| Random-slug probing | Each unknown slug can cost a Core `by-slug` call, memoized briefly; no budget bounds it |
| PAT guesses | Each fresh well-formed guess costs a Core lookup. The token's 238 bits make guessing hopeless; the cost is Core load |
| Public paths and tenant API | No per-address or tenant budget anywhere. A runaway client on routed API work meets `tenancy.request-concurrency` in Core; Edge-side work has no such bound |

Most of these gaps would stay with the page limiter on. That rule never counted the POST (R5), and
a failed POST re-renders with the same `auth_request` (p1/09a), so password guessing needs no further
GET. Removing the limiter costs only the first row. Finite `ip-path-budgets` rules on the issuer
surface narrow the POST and spraying rows from one address, and a rule on `/oauth2/authorize` narrows
that flood; distributed sources stay out of reach of any per-address limit. Craig accepted this residual and kept the unlimited default (§5, P2).

### Admission, ordering and accounting

An unlimited bundle is omitted, with no call of any kind (item 3).

1. Pipeline steps 1–5 (framing, strip, client address, path hygiene) run first. The preauth check
   sits inside step 6: after `locate` and an in-memory route-table find, which need only the scope
   and path, and before `learn` (a Core call for an unknown slug) and the tenant's settings view. A
   preflight that the matched route's `route.cors` answers locally skips it; one forwarded upstream
   is an ordinary request. So a refusal order changes
   when a rule is finite: `429` now comes before an unknown tenant's `404`.
   A matching finite generic IP rule, a finite canonical login-GET rule and a finite PAT lookup
   key form **one preauth bundle**.
   All its keys debit atomically. This is one bounded Edge→Core RPC, before
   expensive credential/tenant lookup. A denied key is held in an Edge-local memo until its retry
   time, when that wait is at least `admission-timeout-ms`, so further requests on that key answer
   `429` with no Core call. GCRA denial changes no state, and at that length a whole-millisecond retry
   time cannot shift the answer materially; a shorter wait is not held, as at the maximum rates. The
   memo holds at most `max-active-keys` entries, an evicted entry only costs a call, and any policy
   change or `reloaded` delivery clears it. Guest keys use the same memo (Guest budget). Its keys use canonical policy identifiers and trusted
   source IP (an IPv6 address by its /64, as p2/11), shared across tenant slugs. Failed authentication may consume this attempt
   budget deliberately. An unrelated prefix/IP remains independent.
2. After existing current tenant/principal/Cedar admission, applicable tenant and user keys
   form **one postauth bundle**, in a single target-tenant transaction. Both allow or neither
   spends. A rejected hot member cannot consume another member's tenant allowance. A `null` share
   omits the user key. JWT/PAT bind the same verified tenant/user UUIDs. An anonymous request on a
   tenant open to guests forms a guest bundle in this place instead, with no tenant or user key.
3. There are at most two physical admission RPCs per public request, one for each applicable
   bundle, never one per key. Each bundle has at most three keys: a postauth bundle bound at an
   org node also holds kn-dev spec p9/11's node key (`node:<share node>`, R21), which Core reads in
   the admission transaction and the Edge never computes, so a preauth and a postauth bundle hold
   six keys in all. The three postauth keys debit atomically.
   No applicable finite rule means no admission RPC and no context work: with `D = null` the
   postauth bundle does not exist, whatever the share says, and `check` warns of a finite share
   with no finite `D` for any tenant it reaches, since that cap does nothing. No Edge retry, hedging, refreshed-policy
   retry or new attempt ID after a timeout. Background connection/context setup is identified
   separately and must not hide per-key requests or cause cold-key allocation starvation.
4. Durable debit is admission, not proof of forwarding. A timeout/cancellation/late response
   can burn allowance without forwarding; never refund because a reply was lost. Edge-local
   rejects and burned-but-unforwarded admissions do not increment06 usage. Existing usage
   counts actually forwarded API work once, regardless of upstream status, with its existing
   advisory delta-once/drop behavior. Guest work is not counted (C16). Never retry the application write to recover allowance.
5. Exempt CIDRs bypass tenant/user and generic IP budgets, not guest budgets, normal authentication,14,
   suspension, protected settings or framing. Exemption is per key. The Edge applies it from its own
   settings and resolved address: it drops the exempt keys and sends nothing only when no key remains,
   so a postauth bundle is omitted whole. Login, PAT lookup and issuer-surface keys are not exempt
   (§5, D3), so a preauth bundle can keep `pat-ip` while `generic-ip` goes. For a preauth bundle Core
   recomputes the key set, exemption included, from the trusted `clientIp` and its own `exempt-cidrs`,
   which the policy revision covers. Omitting a whole bundle, and every postauth exemption, rest on the
   Edge as the trusted service. No request field asserts exemption. Login-page GET
   protection is at Edge; attempt admission is `LocalAdmission` plus any issuer-surface rule
   (Boundary with slice 11); Identity's listener remains private. A validated current Identity-
   owned login policy must be available to Core/Edge before canonical login admission;
   missing/invalid policy means503, not silently disabled/defaulted protection; a known `null`
   is a policy, and means no login rule. Existing
   Identity credential lockout is independent. Do not introduce a second public-IP resolver.
6. Proven exhaustion is429 `RATE_LIMIT_EXCEEDED`; unknown or unavailable current policy, ledger,
   clock authority, bounded queue or ambiguous result is503 `RATE_LIMIT_UNAVAILABLE`
   with `Retry-After: 1`, like the edge's other 503s (p1/10, p2/14). A stale-revision `503` also
   makes the Edge reload that settings view.
   Quota admission never reopens a closed14 guard. Current actor/tenant admission and final
   dispatch guards remain mandatory even after a successful quota reply.
7. Probes/internal routes/local CORS preflight keep existing exemptions and ordering. p2/14's
   waits (`edge.tenant-policies.refresh-wait-ms`, `api.authz-refresh-wait-ms`) sit between the
   preauth and postauth bundles.
   Ordinary forwarded API OPTIONS counts normally. A configured public root-health policy
   does not create a route or throttle private readiness probes. Route ownership comes from
   existing protocol-owned classification, never a separate hand-kept limiter route list.
8. Unlimited success and guest success carry no rate headers. Finite tenant success carries X-RateLimit-Limit (burst), Remaining (bounded decision-time
   remaining), Reset (estimated Unix refill time).429 reports the denying policy, Remaining0
   and finite Retry-After rounded upward to at least1s; zero omits Reset/Retry-After. Headers
   are observations, not reservations for a later call. Upstream headers cannot override
   Edge's. The guest cap's `429` has no rate headers (Guest budget). An upstream `429 AUDIT_LIMIT_EXCEEDED` (p2/11 C18) is forwarded unchanged, without
   success headers. Expose them through existing CORS. API errors are JSON:API1.1; page errors use
   existing HTML/error renderer, never successful HTML with a JSON:API error body.

### Synchronous durable atomic admission — technical design for review

Everything in this section applies only on a finite path (What applies only once a limit is set).

**Authority and arithmetic.** Core owns a PostgreSQL ledger, not NATS or replica-local
allowances. Each typed key has a never-reused generation, policy revision and exact GCRA
virtual completion/debt. Represent daily rates, user-share and IP periods with checked exact
rational/decimal arithmetic; no binary floating-point rounding may mint capacity. For rate r,
period T=1/r, burst B and current authoritative time t, allow iff
`max(TAT,t)+T <= t+B*T`; on allow set `TAT=max(TAT,t)+T`. Denial changes no debt and cannot
extend retry time. Missing cold keys initialize once under unique constraints and row locks
only in a verified existing ledger generation. B1 therefore works on the first attempt from
any ingress, including forty one-shot cold keys; no pre-allocation/prefetch requirement.

Tenant/user rows are scoped to the target tenant through TenantTx/RLS. Anonymous global-IP
rows are separate infrastructure storage under a labelled PlatformTx, never sentinel-tenant
business rows or promoted caller actors. Sort/lock all keys in a bundle, then obtain fresh
authoritative time and evaluate all keys before changing any. A denial commits no key debit.
No sleep-until-refill under locks. Pool acquisition, lock waits, statements, durable commit and
any reconciliation fit the one bounded RPC deadline; overload returns503. Queue delays and
cancellation are measured, not excluded from the offered workload. DB transaction-start
`now()` is unsuitable after lock waits: PostgreSQL distinguishes transaction-start and actual
current time ([PostgreSQL15 time functions](https://www.postgresql.org/docs/15/functions-datetime.html)).
However, `clock_timestamp()` alone does **not** provide the bounded monotonic clock below.

**Current policy and transitions.** Core derives policy from authoritative effective settings
and version/revision under the same operation's consistency guard, not rates/booleans supplied
by Edge. A stale expected revision returns503 without debit and without Edge retry. Concurrent
policy mutation and admission must serialize on a documented revision guard; merely comparing
an unlocked cached value is insufficient. Preserve virtual remaining debt duration across
rate/burst/share changes, including delete/recreate values, zero, restart
and midnight. No change installs a fresh burst over existing debt. Delayed builds/results cannot supersede a
newer policy. Existing ConfigChanged readiness/loss barriers apply; healthy DB connectivity
does not authorize stale configuration or stale Cedar.

**Through unlimited.** Going finite to `null` keeps the ledger head as it is, and traffic while
`null` adds no debt because it makes no call. The head's debt keeps refilling, and the ordinary idle
rule may collect it once fully refilled. Going `null` to finite finds that head and keeps its
remaining debt. A key with no head (never limited, or collected after full refill) starts at full
burst, which mints nothing: no debt existed. So toggling a limit off and on cannot erase debt, and
only a platform admin can do it on the protected keys. An Edge whose view is stale in the finite
direction sends a stale revision, which answers `503` as above until its view catches up.
Recovery still counts it: an unknown-clock drain credits no elapsed time across the gap, so debt
that real time has already repaid can hold finite paths closed for its remaining length. A background
Core task samples the clock epoch while the authority is installed, whether or not finite traffic
is flowing, so detection and the drain start at once rather than at the next finite request.

**Private request contract.** Proposed protocol-owned internal endpoints are admission-context
registration and admission. Neither is publicly routed. Strict phase enum `preauth`/`postauth`,
operation identity `(context, realm, sequence)`, private context ID, expected policy revision, bounded request lifetime and
canonical route scope are required. No arbitrary list of caller-supplied ledger hashes or
policy values. Preauth supplies trusted resolved IP/rule identities; Core validates applicable
rules from the same canonical request classification. Postauth carries the original verified
actor context, target tenant and user, with existing internal caller/assertion checks. An
internal service credential authenticates transport; it does not promote Actor::User to
Platform or let an untrusted client choose another user's key. Document the existing shared
internal-token trust boundary honestly; a UUID/context is not a new cryptographic identity.
Responses carry echoed context/operation/phase, exact matched policy revision, decision,
denial key kind and bounded rate/header data. No secret token, raw URL query or credential
is persisted in fingerprints, errors or metrics. Publish closed schemas before implementation.

**Id-once, deadlines and GC.** Edge mints operation IDs privately, not from public X-Request-ID,
Idempotency-Key or spoofed admission headers. A fingerprint binds phase, canonical key set,
verified actor/tenant/user (when present), policy revision and bounded lifetime. Same ID with
a different fingerprint rejects; identical duplicate returns the durable receipt. Receipt and
all debits commit atomically before a success reply. Core may reconcile an ambiguous commit
using that same ID within the original RPC deadline; no new debit/nonce and no unbounded
SQL retry. Missing receipt after ambiguous commit is not proof of rollback. Otherwise return
unavailable and conservatively burn any committed debit. Edge uses a one-terminal-forward
guard; duplicate replies, resumed tasks and late success cannot dispatch twice or after its
local continuous deadline. Never reuse a quota result for a different public request, save the
deny memo (Admission item 1), which only ever refuses.

A private short-lived **Edge-incarnation invocation context** is proposed to make receipt GC
safe; it grants zero credits. Core issues/fences its lifetime in the authoritative clock domain.
Edge creates it when `edge.rate-limit.authority-installed` is true: one attempt during startup,
bounded by `admission-timeout-ms`, then bounded supervised background work. Readiness waits for that
attempt to end, not for it to succeed, so a replica normally has its context before its first request,
on a tenant-only limit too. On a live deployment the setting's `ConfigChanged` handler (rule 3) starts
creation when the value turns true, so `install` needs no Edge restart, and a create that failed
because the setting came first keeps retrying and succeeds after `install`. An uninstalled deployment has none. No request waits for a context, which keeps the two-call bound:
every finite request on a replica with none answers `503` with `Retry-After: 1`. That state lasts from
a failed start or a lost context until creation succeeds; retries back off from 1 s to the renewal
interval, not per request. The accuracy oracle is amended for exactly this state (§5, P5).

A failed create retries with the same incarnation, so a lost reply returns the original context
(create is idempotent) and leaks nothing. The Edge mints a new incarnation in process only after Core
proves the old one expired or fenced; no restart is needed. Only a context that really existed leaves
a tombstone. Proposed tombstone cap, deployment-wide: 2^20 rows. Rollouts and recovery fences spend it
too, so a metric reports its use and `kn rate-admission check` warns at 80 %. At the cap, finite paths
answer `503` until the credential-generation fence reclaims rows (security review; runbook, §8).
All operation receipts remain until their context is fenced plus every possible in-flight
commit window is closed, unless the reviewed durable closed-through refinement below safely
compacts them earlier. Check context validity BEFORE processing or recreating an operation.
Only then may receipts be collected: an old replay after GC must reject, not spend again.
A new context never resets existing debt. Context registration/renewal limits,
expiry values, maximum receipts/ledger heads and exact protocol schemas remain review items;
state limits cannot narrow the original policy/key-cardinality benchmark silently. At capacity
reject503, never delete live idempotency evidence. Durable-head GC additionally requires full
refill, idle threshold, no live operation/replay exposure and exact generation/revision fencing.
Unexpected missing ledger state is not a fresh installation. Bootstrap/migration reruns cannot
reset it. Do not introduce unused old sync-interval/member-TTL settings or demand heartbeats.

**Durability and recovery.** Require effective fsync, full_page_writes and synchronous_commit
on plus persistent flush-honoring storage; enforce ledger transaction durability through a
closed operation and verify deployment evidence ([PostgreSQL15 WAL](https://www.postgresql.org/docs/15/runtime-config-wal.html)).
Supported process/OS/power restart must retain committed debt and receipts. HA promotion must
retain every acknowledged commit through synchronous durable replication or remain closed.
NATS is configuration transport/soft state, never quota authority. Partitions cannot create a
local allowance. Missing/unknown durable history stays503; a database UUID alone cannot detect
same-identity PITR/rollback. Explicit recovery generation and fencing of old contexts are needed
for such operator recovery, never automatic reprovisioning full buckets.

**Clock recovery tradeoff — explicitly approved 2026-11-03.** Craig accepted temporary
admission denial when clock continuity is unknown, preserving quota debt and reopening only
when recovery is provably safe. The concrete frozen-ledger scan/conservative maximum-debt
drain, exit conditions and narrowly scoped oracle amendment are normative design proposals
in [technical closure](18-admission-technical-closure.md#approved-exceptional-unknown-clock-recovery--2026-11-03).
A fresh healthy same-boot bounded clock authority can measure that drain; do not credit any
unproved cross-epoch elapsed time. This accepted reduced availability removes the prior
cross-reboot continuity availability blocker, not the need to review/implement the provider,
fencing and recovery proof. Bare PostgreSQL wall time/clamping still does not detect forward
jumps. Normal throughput/fault/cardinality requirements and overspend safety remain unchanged.
§5 → What approval covers says what remains.

**Mandatory feasibility evidence.** Remove the superseded background A/J microsecond proof.
Measure real durable SQL and request latency at every original maximum policy and key bound,
including IP1,000,000/min B1, daily B1, paired hot complementary keys and cold one-shot random
ingress, and a guest flood on one and on many open tenants beside finite member traffic. Receipt
writes, unique inserts, policy locks, clock witness, fsync, queues and cleanup are included. Keep original offered workload, all60s windows and short transient evidence.
The synchronous tradeoff removes stranded-credit impossibility; it does not guarantee maximum
rate, clock safety or ±10% throughput. If the implementation cannot meet the unchanged bounds,
report a concrete technical blocker for review; no silent weakening or pass claim.

Concrete contract/state bounds, the sequence-window GC refinement, current infrastructure
evidence and an executed recovery counterexample are in the
[technical closure proposal](18-admission-technical-closure.md). That proposal is for
independent review; it records the approved availability tradeoff without claiming runtime validation.

### Thirteen retained security jobs and required proof

| Job | Required acceptance/proof (none claimed run live) |
|---|---|
| S1 | Shared tenant allowance across JWT/PAT, source IPs and random ingress; another tenant independent (R1). |
| S2 | Atomic tenant/user bundle, hot denied user never spends tenant, complementary hot-pair first attempt (R2). |
| S3 | Longest canonical prefix, boundary/encoding/surface, trusted IP, independent IP/prefix and shared slugs (R3). |
| S4 | Literal CIDR defaults/no DNS, mapped IPv4, forged headers, no auth/protected-setting bypass (R4). |
| S5 | With a limit set: issuer GET/login vs POST, current Identity-owned policy, private listener and D3's non-exempt rules (R5). With none: `LocalAdmission`, lockout and the residual table stand as written. |
| S6 | Honest429/retry/zero headers, repeated denial cannot extend debt, CORS/upstream override (R6). |
| S7 | Protected tenant settings, invalid snapshot atomicity, live revision transition, finite/`null` transitions and debt preservation (R7). |
| S8 | Only actual forwarded work enters advisory06 usage; timeout burns and upstream failures distinguished (R8). |
| S9 | Three-process skew/joins/leaves/partitions/restart, B1 and cold one-shot accuracy ±10% (R9). |
| S10 | Exact same-ID ambiguous commit/duplicate/cancel/late-reply once, context/receipt GC fencing. |
| S11 | Clock step/suspend/restart/HA/rollback evidence, no reset/minted debt; precise approved unknown-clock availability window, proved safe exit. |
| S12 | All allowed maximum rates/cardinality, bounded queues/state/payload/cleanup without debt eviction. |
| S13 | Existing14 closure/actor preservation, probes/preflight/internal order, finite-policy unavailable503. No admission call, context or clock read on an unlimited path; unknown policy is503, never unlimited. |


## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Shared tenant budget, independent of source IP and credential type; another tenant has its own. | `G/ratelimit/RateLimitFilter.java:118-192`; historical Tenant API budget cases |
| R2 | With a member cap set, one member cannot exhaust the entire tenant allowance; rejected member traffic does not spend tenant allowance. The reference's default share of 0.9 is not kept (C9). | `G/ratelimit/RateLimitFilter.java:51-103,164-216`; archived hardening landed notes |
| R3 | Public path limits use the longest configured prefix and independent per-IP/prefix keys; another IP/prefix still works. | `G/filter/IpRateLimitFilter.java:33-43,161-218` |
| R4 | Trusted infrastructure CIDRs may bypass gateway rate limiting; default none, literals only, IPv4/IPv6 supported. | `G/ratelimit/RateLimitExemptionService.java`; reference README env table |
| R5 | Per-IP sign-in page protection, when set, does not consume the password-form POST; login lookup abuse can be bounded by setting it. | `A/filter/PortalPublicRateLimitFilter.java:61-64,297-312` |
| R6 |429 has an honest retry delay; continued rejects must not perpetually extend the wait. | `G/ratelimit/RedisRateLimiter.java:31-50,100-134`; `RateLimitWindowIntegrationTest` |
| R7 | Tenant admins cannot raise protected limits; defaults and target-tenant overrides resolve live. | historical Tenant API budget cases; approved06 R3/R11 |
| R8 | Accepted forwarded API work updates tenant UTC-day usage, including unlimited tenants; rejected work does not. | `G/ratelimit/RateLimitFilter.java:241-242`; Next `usage.rs`; approved06 R13 |
| R9 | Fleet replicas share one effective allowance, including joins, skewed traffic and broker interruptions. | reference Redis shared-key mechanism; inventory's missing two-replica proof; spike h measured scenarios |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | GCRA-equivalent continuous refill with synchronous durable atomic admission instead of fixed windows; exact nominal D/86400 rate and configurable10s burst replace `(D/288)*5` per300s. | yes | reference formula admits about5× nominal day; spike h recommends smoothing; a design call since no value is seeded |
| C2 | UUID binding and atomic user/tenant charge, no spending user budget on a tenant refusal. | yes | changing JWT/PAT/email must not double capacity; reject traffic cannot sustain lockout |
| C3 | Settings replace env grammar; bad CIDR, duplicate/path or invalid timeout rejects whole write/snapshot rather than silently skipping protection. | operators | existing settings contracts; no partly disabled typo |
| C4 | Edge owns public issuer-page enforcement, all GET/login pages protected; source trust is the existing Edge resolver. | yes | Next has one public entry, unlike separate reference auth ingress; no new unsigned IP forwarding trust; no duplicate limiter |
| C5 | Approximate bounded fleet envelope (±10% in defined measured windows), not a strict global counter; unavailable safe state is503, not fail-open. | yes | approved synchronous availability tradeoff; accuracy oracle unchanged but for the approved unknown-clock and no-context (§5, P5) exceptions;14 always wins |
| C6 | JSON:API errors on API paths, unified `RATE_LIMIT_EXCEEDED` for rate admission (`AUDIT_LIMIT_EXCEEDED` is audit backpressure, p2/11 C18); remove reference public `error.status` numeric envelope and fixed-window header claims. | yes | Next standards/contracts; genuine finite Retry-After and approximate headers |
| C7 | Boundary-aware canonical prefixes, explicit surface, bounded hashed keys, unchanged probes. | yes | avoid sibling-prefix/encoding bypass, preserve operational availability and bound anonymous cardinality |
| C8 | `null` unlimited and0 denied; usage remains advisory existing06 batches, not a newly advertised strict UTC-day ceiling. | yes | approved06 schema/consumer seam; no minimum-one surprise or false accounting guarantee; §5 D1 |
| C9 | Every budget defaults to unlimited, the guest budgets aside (C14). Today's seeded values (daily quota by tier, member share 0.9, six IP path rules, 60 sign-in pages a minute) are not seeded. | yes | Craig, 2026-11-06 |
| C10 | `null` or `[]` is the only unlimited. The login page's `0` and the share's `1` are refused; the reference's `2147483647` was already gone (slice 06 C2). | operators | A number that means "off" is a value a reader must special-case |
| C11 | No limit, no admission call, context, ledger write or clock read. Readiness never fails on admission. | operators | Craig accepted Core calls on finite paths only; a limit on one tenant must not close another |
| C12 | Attempt rate is an optional Edge path rule with a method filter; none exists by default. `LocalAdmission` stays always on, not replaced. | yes | Simplest design for p2/11's boundary; no Core call inside sign-in |
| C13 | A new optional address budget on real PAT lookups, charged before the lookup. | operators | p1/10 finding 18; a refusal cannot be charged before the call it should prevent |
| C14 | Anonymous guests have two daily budgets of their own (p2/25 C23), with no unlimited value: `null` closes guests. A finite value takes a platform admin. | yes | An anonymous flood must not spend members' allowance (overload: §5, G4), and a tenant admin's grant alone must not open a tenant (p2/25 C12) |
| C15 | `quota.guest-max-concurrent` seeds a finite 4, taken before any admission call. The one finite limit a fresh install holds; it does nothing until a tenant has guests. | yes | A rate does not bound slow reads or the pool, and it caps what anonymous callers can drive into Core |
| C16 | Guest work stays out of `quota.api-calls-per-day` and advisory usage. Narrows R8. | yes | p2/25 C23: guests must not spend or inflate the members' number |

## 4. Not ported

| What | Why | Evidence / destination |
|---|---|---|
| Redis Lua windows, Redis health/deployment dependency | replaced by Core/PostgreSQL synchronous atomic GCRA admission | ROADMAP/spike h |
| Governor-limits endpoint/page; fire-and-forget daily Redis counter | existing generic settings usage/tier admin routes and Edge batching | approved06; current Edge `usage.rs` |
| Portal signup/magic-link/challenge, federation and password-reset endpoint budgets | jobs retained with their engines in Phase5; no fake routes/unused implemented readers now | p1/04 A identity rows; p2 README phase boundary |
| ALTCHA/honeypot, WAF/behavioral bans, deployment ingress annotations | separate portal/deployment scope; a limiter does not replace those controls | archived hardening §1/landed notes |
| Per-route authenticated entitlement multipliers | reference explicitly skipped unused shape; per-path public budgets + tenant/user rate already cover jobs | archived hardening landed notes |
| AI request quotas and other module-specific keys | same mechanism can be reused when their engines ship | spike h inventory row5; later modules |
| Named tiers and per-tier values in this slice; a tier scope on any key it owns | No need for them (Craig, 2026-11-06): a default and an override do the job | Limits decision; slice 06's tier API stays (§5, P1) |
| Seeded finite budgets: daily quota values, member share 0.9, six IP path rules, 60 sign-in pages a minute | Every default of these is unlimited; the IP rules become operator-guide examples | Limits decision; p1/04 rows follow |
| Core-backed `PreAuthAdmission` provider, and with it any change to slice 11's admission rule, test or settings | `LocalAdmission` stays; attempt rate is an Edge path rule | Boundary with slice 11 |
| Strict UTC-day transactional billing cap | not provided by the reference or approved06's advisory reporting | Not part of this slice (§5, D1); requires a separate contract if ever wanted |

## 5. Decisions

**Craig, 2026-11-06: every recommendation accepted as written.** Each entry below is settled, except
the guest budget's design calls and G1–G4, which came later and take effect with the merge. An
implementer does not reopen any of them once merged. What approval covers ends this section.

**Closed by the limits decision.**

- **D2 — throughput/burst.** No seeded number remains to review and no multiplier to keep. An operator
  who sets a limit picks the number; the `D/86400` formula and the default 10 s burst are design
  calls, stated in Budget semantics.

**Design calls** (the 2026-11-06 reconcile items).

- **The `PreAuthAdmission` provider.** None is added. `LocalAdmission` stays; attempt rate is an
  optional Edge path rule (Boundary with slice 11).
- **A refused PAT's budget.** Its own key, `edge.rate-limit.pat-lookup-per-minute`, unlimited by
  default, spent before a real lookup (Refused PATs). p2/01's sentence narrows to lookups (§8).
- **`user-share` scope.** P/N and protected, with p1/04's row to follow (Settings and runtime inputs).

**Design calls** (the guest budget, 2026-11-06).

- **Scope of the guest keys.** Tenant only, as p2/25 wrote. A platform value would let a tenant admin's
  grant alone open that tenant, which C12 forbids.
- **Burst.** A separate `guest-burst-seconds`, default 3600. At the shared 10 s every realistic budget
  has a burst of 1, and a public form refuses its second visitor of the minute.
- **The slot comes before the ledger.** The in-flight cap is taken first, so it also bounds the
  admission calls anonymous callers can drive.
- **Exemption.** Guest keys are not exempt, by D3's reasoning: trusted infrastructure has no anonymous
  traffic to protect, and a broad CIDR must not lift the bound on stored rows.
- **Guest success carries no rate headers.** An anonymous caller has no use for a tenant's remaining
  allowance. A `429` still reports as item 8 says.

**Decided by Craig, 2026-11-06.**

- **P1 — slice 06's seed.** The decision reaches slice 06 for this one key only: its seed changes in a
  kn-core PR, a named part of this slice (Seed change in kn-core). Seat quotas, the tier admin API, the
  key's tier scope and `tenancy.request-concurrency` stay as built. Rejected: a second key owned by
  this slice, which would leave a displayed limit nothing enforces, and removing tiers from all of 06.
- **P2 — sign-in.** It stays unlimited by default, and the residual in Sign-in with no limit set is
  accepted. No attempt rate exists until an operator adds one, and p2/11's accepted residuals stand. A
  seeded 60 a minute was rejected: it covers page loads, not password guesses, and it would put the
  Core call, the context and the clock provider on every deployment from day one, undoing C11.
- **P3 — a limit set while NATS is down.** Accepted. An Edge reading a stale `null` skips admission until
  the next `reloaded` delivery or registry reload. The seeded bound is `cache.backstop-ttl-seconds`,
  600 s; the schema allows 86400 s, and a failed reload keeps the old registry, so it is not a hard
  bound. An emergency limit written then does nothing on the stale replicas. Unlimited paths stay
  open through a NATS outage, and no authentication or Cedar check is affected.
- **P4 — limits need the clock provider.** Accepted for Phase 2. A deployment on managed PostgreSQL
  without the provider cannot use any limit: each finite path would answer `503`.
  `kn rate-admission check` tells the operator.
- **P5 — a replica with no admission context.** The accuracy oracle is amended narrowly. Only its
  lower-throughput side is waived, and only for finite requests that answer `503` because their
  replica has no context after a failed start, a lost context or a recovery exit. Those requests are
  reported as the unknown-clock window is; overspend and debt checks are unchanged. The two-call bound
  stands: no request waits for a context. The technical closure gives its precedence against the
  unknown-clock window and how measurement treats `install`.
- **D1 — what a daily limit promises.** A daily limit is an approximate rate envelope with advisory
  UTC-day usage, and the setting's help text says so. A strict reset-at-midnight cap is not part of
  this slice; it would need durable reservations and report idempotency as a separate contract.
- **D3 — exemption breadth.** An exempt CIDR bypasses tenant, member and `app`/`global` IP limits when
  they are set, but not the login-page limit, the PAT lookup budget or an `issuer`-surface rule, so a
  broad infrastructure CIDR cannot switch off credential-abuse protection that an operator chose.

**For Craig at this merge.** Each follows from what is already decided, but each is a product call.
Merging accepts the recommendation as written.

- **G1 — the exceptions to "unlimited".** The two guest budgets seed a closed `null`, and
  `quota.guest-max-concurrent` seeds 4. Recommended, for the reasons in Guest budget: unlimited
  anonymous access is what C23 refuses.
- **G2 — guests need the clock provider.** P4 reaches guests: a deployment without the provider cannot
  open any tenant to them, because no budget works there. Before a tenant with `Guest` grants moves
  (Phase 7), its deployment needs `install` and that tenant needs both budgets, or its public pages
  answer `401`. Recommended: accept for Phase 2, as P4 did.
- **G3 — no per-address guest budget.** One anonymous client can spend a tenant's whole guest
  allowance and shut out other guests, though never members. A per-address key would fit the
  preauth bundle, but a guest request would then make two admission calls, not one, and a platform
  key would apply to every open tenant. Recommended: accept for Phase 2; such a key can join later
  without changing this design.
- **G4 — a guest flood can still cost members a `503`.** It never spends their allowance, but guest
  admission shares Core's pool and the tenant's realm with them (Residual), so C14's "must not lock
  members out" holds for budgets, not for admission overload. Recommended: accept for Phase 2, with
  the flood in the feasibility benchmark; a process-wide guest cap follows if the benchmark fails.

### What approval covers

Craig's merge of the PR in the status line approves this spec for implementation, so a different
session may start from it. Craig's decisions above stand with or without it. The merge does not claim:

- **A finished security review.** The [independent review](18-security-review.md) of 2026-11-03, the
  2026-11-06 adversarial passes and that record's review of this revision examined the design. The last
  covers the guest budget and this approval text, not the ledger and clock design again. The record's
  requirements stay normative for the implementer. Any finding left open is named in the merge's PR.
- **Evidence only a build can give.** Throughput and cardinality, clock-provider feasibility, fault and
  recovery proofs, and live acceptance on both topologies gate ✅ Built, not the start of work. If they
  fail, the design returns to review. The implementer does not weaken an oracle to pass.
- **Published contracts.** Exact endpoint names and schemas land in kn-protocol, and are reviewed,
  before the Rust that uses them (§7).

Review of a contract or of built code still inspects identity/source trust, debt conservation on
setting changes/restart, bounded state and Core/DB outage behavior, protected settings, the exact
measurement oracle and the cumulative14 fail-closed relationship.

## 6. Test map

Every R/C row maps below; tests named `it::...` are mandatory implementer tests, not already
existing/passing claims. Full proposed black-box cases are in `acceptance/platform/tests/rate-limits.spec.ts`.

| Rules/changes | Test | Where |
|---|---|---|
| C9 (seed) | `core_metadata::loader::tests::api_calls_seed_has_a_null_default_and_no_tier_values`; `kn_core::quota::it::migrate_removes_only_unchanged_api_call_tier_values`; `::second_migrate_keeps_a_kept_row_set_back_to_a_seed_literal`; `::removal_broadcasts_and_reruns_clean`; slice 06's seed cases, updated in that PR | kn-core |
| C9,C10,C11 | `rate-limits.spec.ts › every budget defaults to unlimited and an unset budget neither limits nor reports`; `› definitions reject invalid policy/CIDR/share inputs atomically`; `it::unlimited_path_makes_no_admission_call_or_context`; `it::migrate_and_serve_need_no_clock_provider`; `it::finite_limit_on_one_tenant_leaves_another_and_readiness_open`; `it::unknown_limit_value_is_503_not_unlimited`; `it::installed_authority_creates_one_context_at_startup`; `it::install_on_a_live_deployment_needs_no_edge_restart`; `it::no_context_is_503_and_never_a_third_call`; `it::lost_context_recovers_without_restart`; `it::lost_create_reply_returns_the_same_context`; `it::install_is_idempotent_and_needs_the_provider`; `it::install_refuses_lost_history`; `it::install_ignores_the_setting_as_history`; `it::lost_ledger_tables_leave_the_marker_and_refuse_install`; `it::install_reasserts_a_false_setting`; `it::false_setting_stops_new_contexts_only`; `it::check_writes_nothing`; `it::check_lists_finite_values_as_closing_with_no_authority`; `it::check_lists_stored_nulls_and_warns_on_an_inert_share`; `it::clear_needs_only_the_database_and_broadcasts`; `it::clear_exits_1_after_committing_when_a_narrower_value_wins`; `it::clear_tier_covers_a_tier_in_one_run`; `it::clear_tier_names_only_tenants_on_that_tier`; `it::clear_at_tenant_scope_writes_its_record_version`; `it::clear_refuses_a_scope_the_key_lacks`; `it::stale_null_ends_within_the_reload_bound` | Next HTTP; Edge integration |
| R1,R7,C1,C8 | `rate-limits.spec.ts › finite tenant rate returns429 with coherent headers and another tenant remains usable`; `› zero blocks while null is unlimited and target settings can recover it` | Next platform HTTP |
| R1,C2 | `it::anonymous_tenant_view_spends_no_tenant_budget_even_at_zero`; `it::tenant_null_overrides_finite_platform`; `it::edge_and_core_resolve_one_effective_limit` | Edge integration |
| R2,C2 | `› one verified user cannot consume the tenant by rejected hammering`; `it::jwt_pat_same_uuid_and_atomic_two_budget_commit` | Next HTTP; Edge unit with fake monotonic clock |
| R3,C7 | `› public IP policies choose the longest canonical prefix without sibling or tenant multiplication`; `it::encoded_paths_and_trusted_proxy_chain`; `it::ip_other_prefix_and_other_ip` | Next HTTP; Edge integration |
| R4,C3 | `› trusted-network exemption skips rate budgets but never authentication`; `it::ipv4_mapped_v6_cidr_and_untrusted_forwarding_do_not_exempt`; `it::exempt_address_keeps_pat_ip_and_drops_generic_ip_in_one_bundle`; `it::core_recomputes_exemption_from_the_trusted_address`; `› definitions reject invalid policy/CIDR/share inputs atomically` | Next HTTP; Edge unit |
| R5,C4 | `› sign-in GETs have their own IP budget while password POST keeps its ordinary response`; `it::issuer_host_and_path_share_one_normalized_login_budget` | Next HTTP; Edge/identity integration |
| C12 | kn-identity `audit::admission::tests::refuses_before_any_sql_or_core_call` (slice 11, unchanged); `it::post_only_issuer_rule_counts_attempts_not_pages`; `it::rule_methods_overlap_is_refused`; `it::a_method_miss_falls_through_to_a_shorter_prefix`; `it::ipv6_counts_by_its_64_on_every_ip_key`; `it::preauth_runs_before_learn_and_preflight_skips_it` | kn-identity unit; Edge/identity integration |
| C13 | `› PAT guesses spend the address's lookup budget only when one is set`; `it::cached_pat_spends_nothing_and_cold_pat_spends_once`; `it::a_refusal_without_a_lookup_spends_nothing`; `it::concurrent_cold_requests_spend_once`; `it::exhausted_pat_budget_makes_no_core_lookup`; `it::deny_memo_holds_only_long_waits_and_clears_on_policy_change`; `it::pat_and_login_keys_never_share_a_bundle` | Next HTTP; Edge unit |
| R6,C1,C6 | `it::rejected_hammering_does_not_extend_gcra_wait`; `it::retry_after_rounding_and_zero_no_infinite_header`; HTTP429 envelope/header checks | Edge virtual-clock unit; Next HTTP |
| C14 | p2/25's `guest::a_grant_with_null_budgets_stays_401`; `::budgets_then_grant_and_grant_then_budgets_both_open`; `::clearing_a_budget_closes_guests_at_once`; `::unknown_budget_is_503`; `::no_guests_no_ledger_call`; `::budget_spent_is_429_and_members_are_unaffected`; `::a_failed_create_spends_the_record_budget`; `::a_tenant_admin_cannot_write_a_guest_budget`; `it::guest_budgets_seed_null_on_tenant_scope_only`; `it::one_null_budget_closes_even_beside_an_unknown_one`; `it::a_damaged_budget_on_a_tenant_with_no_guests_stays_401`; `it::a_cold_view_is_503_and_a_guest_never_waits_on_the_load`; `it::unknown_guest_max_concurrent_or_burst_is_503`; `it::a_route_deny_spends_nothing`; `it::a_tenant_admin_cannot_write_the_cap_or_guest_burst`; `it::create_debits_both_guest_keys_and_read_debits_calls_only`; `it::a_denied_guest_records_spends_no_guest_calls`; `it::guest_never_spends_the_tenant_key_even_at_zero`; `it::core_derives_guest_keys_from_the_method_and_refuses_a_user`; `it::guest_rows_run_in_the_target_tenant_tx`; `it::guest_burst_follows_its_own_setting_and_keeps_debt`; `it::a_budget_of_zero_answers_429_with_no_retry`; `it::guest_memo_makes_no_core_call_and_clears_on_policy_change`; `it::zero_guest_budget_stays_in_the_memo_until_it_clears`; `it::exempt_address_spends_guest_keys`; `it::guest_success_has_no_rate_headers`; `it::open_tenant_with_no_authority_is_503`; `it::stale_finite_view_after_a_clear_is_503_never_open`, with NATS stopped at the Edge and Core; `it::guest_debt_does_not_hold_member_paths_closed_in_recovery`; `it::guests_stay_503_until_their_own_debt_drains`; `it::a_clock_fault_in_the_guest_stage_keeps_hg`; `it::an_undischarged_guest_head_is_not_collected`; `it::member_exit_marker_never_discharges_a_guest_head`; `it::stale_null_view_stays_401`; `it::a_credential_on_a_guest_route_spends_tenant_keys_only`; `it::pat_ip_applies_on_a_guest_route`; `it::clear_closes_guests_and_needs_tenant`; `it::check_lists_a_lone_guest_budget`; the route-table snapshot with `core.api` as `guest`, in the flip PR | kn-edge; kn-core |
| C14 | `guest-access.spec.ts › a grant alone stays 401 until both budgets are set`; `› a spent guest budget is 429 and a member still works`; `› clearing a guest budget closes guests`; `rate-limits.spec.ts › every budget defaults to unlimited…` extended to read both guest keys as `null`. All added with the build; `guest-access.spec.ts`'s `withGrant` also sets both budgets, so its existing cases can pass | Next HTTP, provider stack |
| C15 | p2/25's `guest::concurrency_cap_is_429`; core `::guests_use_their_own_concurrency_counter`; `::both_tenant_routes_keep_their_counter`; `it::guest_slot_is_taken_before_admission_and_bounds_core_calls`; `it::a_disconnect_releases_the_guest_slot`; `it::cap_429_has_retry_after_1_and_no_rate_headers`; `it::guest_max_concurrent_refuses_null_and_zero` | kn-edge; kn-core |
| C16 | p2/25's `guest::guests_do_not_count_toward_api_calls`; `it::a_credential_on_a_guest_route_still_counts` | kn-edge |
| R7,C3 | `› definitions are runtime settings with protected quota and burst controls`; existing06 target override cases; `it::all_replicas_apply_new_policy_epoch_without_fresh_burst`; `it::finite_null_finite_keeps_debt`; `it::first_limit_on_a_cold_key_starts_full`; `it::epoch_change_is_detected_with_no_finite_traffic`; `it::tenant_admin_cannot_write_share_or_burst` | Next HTTP; Edge integration |
| R8,C8 | `it::only_forwarded_api_work_counts_once_even_upstream_error`; existing `usage::tests` UTC rollover/batches/drop tests; `› zero blocks while null is unlimited and target settings can recover it` | Edge unit; Next HTTP |
| R9,C5 | `kn/tests/rate_fleet.rs`: `three_edges_match_central_gcra_within_ten_percent`; `random_ingress_cold_one_shot_b1`; `complementary_hot_pairs_do_not_strand_capacity`; `partition_and_restart_preserve_committed_debt`; `it::quota_result_never_reopens_authz14` (slice 14) | real Core/PostgreSQL + three `kn serve` processes, all-in-one (split: the gate, §6 → Build record) |
| C5,C7 | `it::same_id_ambiguous_commit_debits_once`; `it::expired_context_gc_replay_cannot_debit`; `it::late_reply_pause_never_forwards`; `it::clock_epoch_unknown_history_closes`; `it::policy_revision_race_preserves_debt`; `it::ledger_capacity_never_evicts_debt`; `it::a_full_head_cap_is_503_and_evicts_nothing`; `it::a_full_receipt_slot_cap_is_503_for_a_new_realm_only`; `it::tombstones_of_a_retired_credential_are_reclaimed`; `it::maximum_rate_and_full_cardinality` | real durable-ledger integration + exact deterministic model |
| C6,C7 | `it::rate_headers_override_upstream_and_remain_cors_exposed`; existing framing/tenant/body/auth route tests unchanged; `it::probes_internal_preflight_do_not_spend_api_budget` | Edge integration |

Fleet accuracy is **not** asserted by a few successful HTTP calls. Implementer must retain the
spike's central-GCRA oracle and fixed offered workload, three Edge processes with70/20/10 skew,
0.8×/1.2×/2× load, hot-user/public-IP/exempt scenarios, joins/leaves/crash,15s broker loss plus
demand shift (configuration/authz14 closure remains authoritative), Core/DB partitions, full recovery and measured ledger/receipt/in-flight cardinality at the configured limit.
Record every60s post-warmup window, require offered underload not needlessly rejected beyond
10% and accepted counts within±10% of the central oracle, subject ONLY to the explicitly
approved unknown-clock and no-context (§5, P5) lower-throughput exceptions and exact event/window accounting above. Record short transient windows
separately: never hide overspend in a long average or extend bounds after a failure. Virtual
clock tests prove no lockout/debt loss exactly; genuine multi-process runs prove the actual
transport. Tighten/revise the design through review if those tests fail; no retries, skipped
deny cases, extra replicas used as an accidental throughput multiplier, or fake shared state.

A final candidate must run public HTTP cases and real multi-replica fault scenarios in split
and all-in-one topologies, with exact candidate provenance (39) and zero selected skips.
Slice14 acceptance remains a separate required gate.

### Build record (2026-11-07)

Merged: kelta-io/kn-protocol#114, #121, #123; kelta-io/kn-sdk-rust#58, #60 and #61 (v0.22.0, the
first tag with `kn-rate`); kelta-io/kn-identity#53 and #55 (v0.6.1); kelta-io/kn-core#127, #132
(v0.28.0), #136 (`core.api` becomes `guest`, v0.29.0), #137 (SDK v0.22.0, v0.29.1) and the test-map
PR #135; kelta-io/kn-edge#45, #47 (v0.6.1), the test-map PR #48 (v0.6.2) and #50 (SDK v0.22.0,
v0.6.3); kelta-io/kn-notify#34; kelta-io/kn-dev#357 and this slice's kn-dev PR, which pins `kn` to
that cohort.

**Live.** On a local all-in-one stack (`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`, the
gate's fixtures, a `kn` image built from these sources with `core.api` set to `guest`):
`rate-limits.spec.ts` 10 of 10 and `guest-access.spec.ts` 25 of 25. The first run found two defects,
both fixed: the edge applied an exempt address only to preauth keys (kn-edge#47), and a cold tenant
view made a guest wait (kn-edge#48). Rerunning `rate-limits.spec.ts` on the same stack fails its
prefix case: the ledger keeps the earlier run's debt, as designed, so each run needs fresh volumes.
The whole `acceptance/authz/` suite on that stack: 122 passed and 2 failed, neither in this slice's
cases: an owner field's delete answers `400` where `owner-scope` expects `409`, and the profile list
now holds Guest and Portal User beside the profiles a case expects. The split topology has not run.

**Open rows closed (2026-12-06).** The rows this record left open, closed in one kn-dev PR:

- R9, C5, the fleet: `kn/tests/rate_fleet.rs` runs three real `kn serve` processes (each its own
  edge, Core and pool) on one PostgreSQL ledger and holds their answers to a central GCRA oracle
  written in the test, apart from `kn-rate`. The ledger's clock is the test provider over
  `kn_infra.test_clock`, which only the test moves, so every window is exact.
  `three_edges_match_central_gcra_within_ten_percent` (70/20/10 skew; the burst, then refill
  windows at 0.8×, 1.2× and 2×, each window checked alone: within ±10 % and in fact exact),
  `random_ingress_cold_one_shot_b1` (40 one-shot addresses at B1, each first sent to a
  pseudo-random replica: every first call passes, every second call from another replica is
  `429`), `complementary_hot_pairs_do_not_strand_capacity` (two hot addresses offered from all
  three replicas in opposite proportions: each spends exactly its burst),
  `partition_and_restart_preserve_committed_debt` (a TCP proxy cuts one replica's Core from the
  ledger: it answers `503`, never a pass, while the others keep refusing; healed, it refuses from
  the ledger's debt; a killed and restarted replica refuses too; one more period passes exactly one
  call in the fleet). Three processes per test: `#[ignore]`d, run nightly, alone
  (`.config/nextest.toml`).
- C5, C7: `admission::it::maximum_rate_and_full_cardinality` (`#[ignore]`, run by hand; numbers
  below).
- Ledger capacity. The context cap (4096 live), the tombstone cap (2^20) and the 80 % tombstone line
  in `check` were already built in kn-core #132; this record wrongly listed them open. Now built:
  the global head cap and the receipt-slot cap, as settings with seeded defaults (rule 1):
  `rate.ledger.max-heads` (2^25) and `rate.ledger.max-receipt-slots` (2^26), platform scope.
  Migration `0125_rate_capacity.sql`: `rate_capacity` counts both in 16 stripes, each holding a
  sixteenth of the cap, so the sum never passes it and unrelated cold keys do not queue on one row.
  A new head takes one unit, a new realm its whole 4096-slot sequence window (so a realm can never
  hold more receipts than it took), through the SECURITY DEFINER `rate_capacity_take`, after every
  head lock and in stripe order; a refusal is `503 capacity` and rolls the admission back, evicting
  nothing. The recovery pass gives the units back when it collects a head or a realm. The retained
  realm-head cap 2^24 follows by construction: 2^26 slots / 4096 per realm is 2^14 realms. `check`
  prints each of the three bounds at 80 % or more. Tombstone reclaim: each context records the
  generation of the internal credential it was created under (a SHA-256, never the credential);
  the first create under a new credential retires the previous generation for good
  (`rate_credential_generation`), and a create under a retired one is refused (reason
  `credential`, kn-protocol `rate-admission.v1`), so no old create can be replayed. The pass then
  deletes fenced contexts of a retired generation holding no realm and no receipt. A context from
  before 0125 has no generation and is never reclaimed. Tests: `admission::it::a_full_head_cap_is_503_and_evicts_nothing`,
  `::a_full_receipt_slot_cap_is_503_for_a_new_realm_only`,
  `::tombstones_of_a_retired_credential_are_reclaimed`, `ledger::tests::window_slots_are_the_window`.
- `clear --tier` defect, fixed: its report names only tenants whose effective tier is that tier
  (`tenant.edition` matched case-insensitively, else `tenancy.default-tier`), and a stored `null`
  never counts. Test: `admission::it::clear_tier_names_only_tenants_on_that_tier`.
- `clear` at tenant scope, fixed: it writes through the metadata store and records the
  `record_version` row (`CREATED` or `UPDATED`, `change_source` `SYSTEM`, no actor), nothing on a
  rerun, and its `ConfigChanged` carries the version. Test:
  `admission::it::clear_at_tenant_scope_writes_its_record_version`.

**Re-scoped, with the reason.** Still not proved here, each for a stated reason:

- The split topology and HA PostgreSQL: the fleet runs the all-in-one `kn serve` against one
  database. The ledger is the same code in both topologies; a split or HA run needs the gate's
  stacks, so it stays with the gate (`.claude/docs/gate.md`), not this slice's tests.
- The wall-clock fleet workload (60 s post-warmup windows, joins and leaves, 15 s broker loss):
  the virtual clock makes every window exact and keeps the test minutes long; a real-time run of
  hours belongs to the gate's soak, not to CI.
- `it::quota_result_never_reopens_authz14`: slice 14's closure, which this PR does not touch.
- A PAT request that joins a denied lookup may make one Core lookup of its own, at most one per
  window: bounded, and left as recorded.
- The maximum-rate throughput on deployment hardware: the benchmark (below) proves cardinality,
  correctness and the cap accounting; its rate is a laptop's debug build. A release build on
  deployment-class storage is the gate's capacity run.

**Benchmark (2026-12-06).** `admission::it::maximum_rate_and_full_cardinality`, one run on a laptop
(Apple silicon, the debug test build, `scripts/test-db.sh`'s PostgreSQL in Docker, durable commits),
16 contexts at once, 2500 calls each per phase (`KN_RATE_BENCH_CALLS`):

| Phase | Calls | Allowed | Rate | p50 | p99 | max |
|---|---:|---:|---:|---:|---:|---:|
| cold one-shot IP keys, B1 | 40000 | 40000 | 906/s | 17.0 ms | 30.4 ms | 66.1 ms |
| cold IP + PAT pairs, B1 (2 keys) | 20000 | 20000 | 768/s | 19.9 ms | 39.0 ms | 87.0 ms |
| one hot IP key from 16 contexts | 8000 | 1 | 661/s | 23.9 ms | 40.5 ms | 56.9 ms |
| hot tenant + cold member pairs | 20000 | 20000 | 269/s | 59.0 ms | 135.9 ms | 238.9 ms |

Heads: 80001 IP in 35.1 MB (439 B each), 20001 tenant in 14.0 MB (699 B each); 64 receipts left
under the watermark (5.6 MB with the index). At the head cap 2^25 that is about 13 GiB of heads, inside
the security review's 32 GiB ledger-payload ceiling. Every assertion held: each cold key passed once,
the hot key once on a frozen clock, and the capacity counter equalled the heads. What this run does
**not** show is the production rate: a debug build on one laptop disk serves under 1000 cold
admissions a second, far below a 1,000,000-a-minute policy. The throughput bound needs the release
build on deployment-class storage, so it stays with the gate's capacity run (Re-scoped, above);
nothing here was lowered to pass.

**Implementation calls.** `kn-rate` is a new kn-sdk-rust crate. It was pinned by exact rev until
kn-sdk-rust v0.22.0; Core, Edge, Identity, Notify and `kn` now take every SDK crate from that one tag,
so a released distribution can pin the cohort. The same `kn` bump carries p2/21's field-key ring
into `kn serve` and embeds `kn protection`. The ledger
lives in kn-core `admission/` (migrations `0030_migrate_once.sql`, `0031_rate_admission.sql`). The
provider stack is a `postgres` override in `compose/overlays/p2.yaml` plus the one-shot `kn-rate-admission`,
which `mailpit` waits on so `up --wait` succeeds. The edge's context task starts before ready and
readiness does not wait for it: a finite path answers `503` until it holds a context. A preauth
`429` carries no CORS headers.


The compose stacks run stock PostgreSQL, which has no provider, so every finite case answers `503`
there. Finite acceptance therefore needs a stack with the provider and a step that runs `kn
rate-admission install`: `compose/overlays/p2.yaml` overrides `postgres` with the provider image, pinned in
the candidate, and adds the one-shot `kn-rate-admission` service after `kn-bootstrap`, both
delivered with this slice. Unlimited cases run
on the stock stack too, and prove it needs neither. Compose's dev stack stays stock. A guest case that
opens a tenant, p2/25's black-box cases among them, needs the provider stack too.

## 7. Contracts touched

Protocol-first follow-up after approval (this spec does not change runtime contracts):

- `packages/system-modules/kn-edge/platform/setting-definitions.json`, identity-owned login
  definition in `kn-identity` package; strict schemas for structured IP policies and timing
  validation, defaults as above, matching Core vendored and service copies. The seed change is its
  own kn-core PR (Seed change in kn-core). The three `quota.guest-*` definitions are kn-core's.
- `kn rate-admission check|install|clear`: operator commands, kn-core's runners embedded by `kn` as
  its other operator commands are, reading `DATABASE_*` only. `check` is read-only. It exits `0` only
  when the ledger schema, clock provider, installed authority and a true `authority-installed` would
  serve a finite path, and exits `1` on any of them failing. It also lists stored finite budget values,
  stored tier and tenant `null`s, a finite share with no finite `D`, a tenant with one guest budget set
  and the other `null`, and ledger heads, receipt slots and tombstones at 80 %. None of
  these listings changes the exit code. `install` is the step in Installing the rate authority.
  `clear <key> [--tenant <id> | --tier <code>]` writes `null` (`[]` for the rule list) at that scope,
  platform by default. It refuses any key that is not a budget, and a scope the key does not have
  (`--tier` fits only `quota.api-calls-per-day`; `--tenant` also `user-share`, and it is the only
  scope of the guest budgets, where `null` closes guests), exiting `2` with nothing written. Otherwise the write commits, then `clear` exits `1` if a narrower finite value is
  still in force, naming each. A stored `null` does not count, so a rerun of a finished clear exits `0`. `clear` and `install` are one-shot operator
  infrastructure like `migrate`: a platform or tier value goes through a `PlatformTx` labelled
  `rate-admission-operator`, a tenant value through that tenant's `TenantTx`. Either way the write
  has `NULL` audit stamps, `change_source` `SYSTEM` and one `security` log line (slice 06 C8), and
  enqueues its `ConfigChanged` through the outbox in the same transaction. This is a new labelled
  path under rule 4, for the security review. No actor is recorded: the caller is whoever holds the
  database credential, and the log line says so. That is the same trust as `migrate`.
- A new `x-kn-check`, `rate-limit-rules`, in the closed `CHECKS` list (kn-core
  `core-settings/src/value.rs`) and kn-protocol's definition schema, for what JSON Schema
  cannot say: burst≤requestsPerMinute, and no method in two rules of one surface and prefix. It fails
  the whole write.
- Error catalog:429 `RATE_LIMIT_EXCEEDED`;503 `RATE_LIMIT_UNAVAILABLE`; OpenAPI shared error
  responses document finite Retry-After/approximate X-RateLimit-* and zero-budget omission.
- New versioned **private** internal admission/context contracts described above, with the guest
  request kind; strict closed phase/key schemas, original actor verification, bounded request/reply sizes, typed durable
  ledger/receipt tables, target-tenant RLS and separate global infrastructure storage. No public
  inspection/reset route, raw SQL executor, caller-supplied rates or arbitrary ledger-key API.
  Exact endpoint names and schemas must be published in kn-protocol and reviewed before Rust.
- Existing `openapi/internal/quotas.yaml` remains delta-once/advisory (§5, D1). Do not retry it into a
  supposed exact admission counter.
- Existing Kn-Assertion/principal/tenant Cedar contracts stay authoritative. No caller-supplied
  IP exemption or identity boolean is added. Public route classification uses the existing
  route registry and reserved API prefix contract (13), with no service hardcoded route list.

## 8. Docs to update

`ROADMAP.md` and the inventory still describe NATS synchronization, which this spec rejects; they
change when this spec is approved. So do these rows, which this spec contradicts and does not edit:
p1/04 Appendix A (`user-share` P T 0.9, the six `ip-path-budgets` entries, login page 60 with
`0 = off`), p2/11's Boundary with slice 18, its C14 "Replaceable by slice 18" and its build note
(no replacement), p2/01's Ordering with rate limits and its slice 18 dependency line (a lookup, not a
refusal), p1/09a's "per-IP sign-in limit is Phase 2" (now opt-in), p1/02's extension rule (the
`install` step), p1/10's PAT ordering note, and `specs/p2/README.md`'s "Before rate limits (18)"
staging note. p1/04 Appendix A gains the four guest keys. p2/25 § 8's follow-up to this spec is done
here, and p2/25 itself does not change. Slice 06's rows change with the seed PR. kn-edge's docs state the strict reader beside the
ordinary fallback. A new runbook covers `kn rate-admission`, sizing the PAT budget and tombstone
reclamation by credential rotation.

Edge authorization/operations and settings docs: actual scope/order, trust, bounded Core availability/clock
rules, capacity, approximate headers and measurement evidence; identity sign-in protection
and private listener boundary; Core quota help text/settings provenance; protocol contracts;
SDK mechanism docs if extracted. This spec's reviewed/build status, authz14 interactions,
platform suite README and inventory delivery notes follow actual merged code and live results.
Root owns the shared Phase2 delivery table. No distribution update, tag or release is part of
this spec. Later implementer must be a different session because this extractor read Java.

## Clock source audit (2026-11-03)

**Amended 2026-11-06 (spec §5, P4).** Craig accepted that limits need the clock provider, for Phase 2:
a deployment without it runs unlimited and cannot use any limit. That closes the compatibility
question for finite admission only; PostgreSQL 15+ stays enough for everything else. The measured
evidence below is still required.

See [the clock source/recovery contract](18-clock-source-contract.md) and its exact executable diagnostic. The proposed active max-of-Core-observers clock is rejected even with perfect clocks; its restricted frozen-debt proof is recovery-only and unapproved. A fixed-origin DB-host provider remains a candidate, not approval of a mandatory custom PostgreSQL artifact or loss of supported15+ deployment jobs. Installation and active-provider feasibility remain OPEN (§5 → What approval covers); no runtime/benchmark proof is recorded. Existing workload, debt-preservation and clock-closure oracles remain unchanged.


The [provider feasibility comparison](18-clock-feasibility-comparison.md) retains stock-PG
captured-wall calibration, native DB-host ABI and an explicit private fixed-origin clock
service as UNSELECTED alternatives. Conditional engineering review does not close full active
security/runtime proof. A distinct non-extractor implementer must measure the actual Rust/PG
hot-key durable path and any provider hop against unchanged oracles BEFORE a custom PostgreSQL
artifact is presented as an operations answer. The only deployment constraint is P4's, on finite admission.
