# P2.18 — Rate limits (security)

> **Status:** ⚪ Draft for Craig and independent security review. Merged as a draft at Craig's request on 2026-11-06: not approved, do not implement from it. No implementation approval;
> no live acceptance result. The extractor must not implement this slice in Rust.
> **Repos:** kn-edge, kn-core (synchronous durable admission + vendored definitions), kn-identity (owned definition, `PreAuthAdmission` provider), kn-sdk-rust
> (shared mechanism if needed), kn-protocol, kn-dev · **Extractor:** authz_implementation,
> distinct slice18 extractor task, 2026-11-03 · **Implementer:** a different session, unassigned.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.
> Historical acceptance: `kn-acceptance` `222d884`, `platform/tests/rate-limits.spec.ts`.

**Architecture decision — 2026-11-03:** Craig selected **synchronous shared admission**
(alternative A), accepting up to two bounded Core admission calls on finite-budget request paths (p2/14's `authz-head` and `by-slug` lookups are separate and not counted here) and
Core/database availability as part of admission. See the [decision record](18-admission-decision.md).
This is architecture direction, not approval of every rate/burst/exemption policy or of a
finished implementation spec. D1–D3, complete contracts, independent security review and
actual throughput/fault proofs remain outstanding.

**Technical rewrite:** synchronous durable admission below supersedes background credits and
routed ownership. The executed counterexamples remain review evidence, not implementation
instructions. D1–D3 remain unapproved. Clock-recovery implementation/security proof and throughput measurement remain required;
the exceptional unknown-clock availability tradeoff is now separately approved below.

Abbreviations: `G/` = reference `kelta-gateway/src/main/java/io/kelta/gateway/`;
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`. Reference paths below are evidence of jobs,
not compatibility requirements. Next inputs: spike `h-no-redis/RESULT.md` §4/Recommendations;
`specs/p1/04-settings.md` Appendix A; p2/06, p2/13, p2/14 and p1/10. Proposed design/product
choices below require the reviews in §5 before an implementer starts.

## 1. Scope

Inventory: `edge.rate-limiting`, plus the API-rate/usage part of
`core.tenancy.governor-limits` (the rest is slice06). Protect a tenant from a runaway member,
protect unauthenticated paths and sign-in pages from a single client, let operators exempt
trusted infrastructure and change budgets live, and tell a rejected client when to retry.
No Redis or new rate-limit service. Finite-budget requests depend on bounded synchronous
Core/PostgreSQL admission, as explicitly approved; normal routing remains unchanged.
Next-only black-box cases: `acceptance/platform/tests/rate-limits.spec.ts`, tagged `@p2-18`.
They are executable proposed requirements; typecheck/discovery is not a live pass.

### Budget semantics (recommended; D1/D2 need Craig)

For finite effective `quota.api-calls-per-day = D > 0`, the fleet sustained rate is
`r = D / 86400` requests/second. Burst is `B = max(1, ceil(r × burst-seconds))`.
Default burst-seconds is 10 (spike recommendation), rather than five minutes of accumulated
work. GCRA consumes only admitted work. User rate is `r × user-share`, and user burst is
`max(1, round(B × user-share))`, capped at B, with half rounded upward; share1 disables the
extra user check. JWT and PAT for the same verified `(tenant UUID,user UUID)` share one key.
`D = null` skips tenant/user rate checks; metering continues. `D = 0` refuses every otherwise
admissible tenant API call, even the first: no implicit minimum-one loophole. IP protection
still applies independently. A finite GCRA wait produces `Retry-After: ceil(wait seconds)`,
at least1. With zero capacity no finite retry time exists, so omit Retry-After/reset and
explain that a budget change is required. A platform admin recovers a tenant via slice06's
cross-tenant settings route from the platform tenant; there is no rate-limit bypass of Cedar.
Do not set the platform tenant to zero without an operator recovery plan.

This is a **rate envelope derived from a daily allowance**, not an exact UTC-day hard cap.
The existing UTC-day usage is advisory: edge `ApiCalls` already counts forwarded API calls
and sends each delta batch once to `/internal/quota-usage` (p2/06). No query of that eventually
consistent number may authorize a request. An exact daily financial/entitlement cap would
require a separate reservation/durability design and changes to approved06; D1 asks Craig
explicitly rather than silently promising it. `tenancy.request-concurrency` remains a
separate Core per-process in-flight cap (`503 TENANT_CONCURRENCY_LIMIT`), never a substitute.

### Settings and runtime inputs

Definitions are protocol-first. Use the existing setting API, precedence, protected-value
checks and ConfigChanged invalidation; no bespoke rate-limit CRUD route or environment knob.
P/T/N mean platform/tier/tenant; all schemas reject unknown properties. Definitions are
owned by kn-edge except the existing planned identity key, owned by kn-identity. The Edge
reads that key just as identity reads Edge's request-body limit (13). This avoids a second
limiter on the login page. Identity's attempt limiter is covered in Boundary with slice 11 below.
The source address is the edge-resolved address and slice 11's signed `cip` claim; there is no second resolver.

| Key | Scopes / exposure | Schema and seeded default |
|---|---|---|
| `quota.api-calls-per-day` | P/T/N, protected/admin | existing06 integer≥0 or null; existing tier defaults unchanged |
| `edge.rate-limit.user-share` | P/N, admin | number >0 and ≤1, default0.9; tenant may tighten or disable the extra member cap, never increase the tenant rate |
| `edge.rate-limit.burst-seconds` | P/T/N, protected/admin | integer1–300, default10; one conserved burst per fleet key, not per replica |
| `edge.rate-limit.exempt-cidrs` | P, protected/platform | unique literal CIDR/host array, max1000, default[]; IPv4/IPv6 including mapped IPv4, no DNS |
| `edge.rate-limit.ip-path-budgets` | P, platform | array max256 of `{surface,pathPrefix,requestsPerMinute,burst}`; surface `app`, `issuer`, `global`; absolute normalized prefix≤1024 bytes; positive integers1–1000000; burst≤requestsPerMinute; unique surface/prefix |
| `identity.rate-limit.login-page-per-minute` | P, platform | integer0–1000000, default60; 0 disables only this GET/login rule; burst=min(limit,10) when enabled |
| `edge.rate-limit.admission-timeout-ms` | P, protected/platform | proposed integer10–5000, default250; one total timeout per applicable Core call, including pool/lock/commit/reconciliation |
| `edge.rate-limit.max-active-keys` | P, protected/platform | integer1–4096, default1024 per replica; bounded active/in-flight typed keys, never silently discard an in-flight result or durable debt |
| `edge.rate-limit.idle-seconds` | P, platform | integer60–86400, default300; durable collection also requires fully refilled debt and invocation/receipt fences |

IP defaults retain planned p1/04 jobs: global `/actuator/health` 100/min burst10;
app `/api/modules/webhooks`300/10, `/api/modules/.well-known`120/10, `/api/webhooks`300/10,
`/api/webhooks/mail`600/10, `/api/webhooks/ses`600/10. Later module/webhook readers are not
implemented here; a policy for an unrouted path never creates a route. Explicit empty list
turns off just these generic IP rules. Future Phase5 owns portal/federation/reset definitions
and live endpoints, listed in §4; they join the same mechanism when those routes exist.

`surface` uses Edge's validated request-scope classification: app paths exclude a resolved
or syntactically valid tenant slug; issuer paths exclude its configured issuer base and
optional tenant slug; global paths are origin-relative. Match the canonical path used by
routing, ignore query, require a segment boundary (`/a` matches `/a` or `/a/...`, not `/ab`),
and choose the longest prefix. Reject ambiguous duplicate/encoded/dot-segment setting paths;
malformed request paths remain existing400s. Policy keys include surface + prefix, not raw
unbounded URL or query. IP keys are shared across tenant slugs for the same policy so rotating
slugs cannot multiply a source's public budget. Authenticated quotas use verified UUIDs,
never user-supplied identity headers, email, token ID or IP.

All public entry uses Edge. Limit GET of the canonical issuer `/login` page for every tenant
with the identity setting; password-form POST is not counted by that special rule (identity's
existing credential/account lockout is separate). No claimed protection of a direct externally
exposed identity listener: deployment must keep that listener private, as the existing topology
requires. Internal service routes and liveness/readiness probes remain exempt; root health
may use its default generic policy. CORS preflight remains Edge's local preflight, with no
API quota charge; a normal OPTIONS forwarded as an API route counts normally.

### Boundary with slice 11

Slice 11 (merged) ships `LocalAdmission` in kn-identity and leaves its replacement to this slice
(p2/11 → Boundary with slice 18). This slice provides another `PreAuthAdmission` in `main()`, at the
same point in the sign-in, password and claim-link paths. It then owns the attempt rate, the
`429`-or-`503` answer and the fate of the `identity.audit.admission.*` settings. It keys on the
signed `cip` claim, counts an IPv6 address by its /64 and keeps a per-tenant share of the hashing
queue. Slice 11's windows and lanes stay. A Core-backed provider cannot meet p2/11's "before any
SQL, Core call or hash" rule, so that rule and its test `refuses_before_any_sql_or_core_call` change
with the replacement. The design of this provider is open (§5).

### Admission, ordering and accounting

1. Existing framing/path normalization and trust-aware client-IP resolution run first.
   A matching generic IP rule and canonical login-GET rule form **one preauth bundle**.
   Both rules debit atomically if both apply. This is one bounded Edge→Core RPC, before
   expensive credential/tenant lookup. Its keys use canonical policy identifiers and trusted
   source IP (an IPv6 address by its /64, as p2/11), shared across tenant slugs. Failed authentication may consume this attempt
   budget deliberately. An unrelated prefix/IP remains independent.
2. After existing current tenant/principal/Cedar admission, applicable tenant and user keys
   form **one postauth bundle**, in a single target-tenant transaction. Both allow or neither
   spends. A rejected hot member cannot consume another member's tenant allowance. Share1
   omits the extra user key. JWT/PAT bind the same verified tenant/user UUIDs.
3. There are at most two physical admission RPCs per public request, one for each applicable
   bundle, never one per key. Each bundle has at most two keys (four total per request).
   No applicable finite rule means no admission RPC. No Edge retry, hedging, refreshed-policy
   retry or new attempt ID after a timeout. Background connection/context setup is identified
   separately and must not hide per-key requests or cause cold-key allocation starvation.
4. Durable debit is admission, not proof of forwarding. A timeout/cancellation/late response
   can burn allowance without forwarding; never refund because a reply was lost. Edge-local
   rejects and burned-but-unforwarded admissions do not increment06 usage. Existing usage
   counts actually forwarded API work once, regardless of upstream status, with its existing
   advisory delta-once/drop behavior. Never retry the application write to recover allowance.
5. Exempt CIDRs bypass tenant/user and generic IP budgets, not normal authentication,14,
   suspension, protected settings or framing. Login exemption remains D3. Login-page GET
   protection is at Edge; attempt admission is the `PreAuthAdmission` provider (Boundary with
   slice 11); Identity's listener remains private. A validated current Identity-
   owned login policy must be available to Core/Edge before canonical login admission;
   missing/invalid policy means503, not silently disabled/defaulted protection. Existing
   Identity credential lockout is independent. Do not introduce a second public-IP resolver.
6. Proven exhaustion is429 `RATE_LIMIT_EXCEEDED`; unavailable current policy, ledger,
   clock authority, bounded queue or ambiguous result is503 `RATE_LIMIT_UNAVAILABLE`
   with `Retry-After: 1`, like the edge's other 503s (p1/10, p2/14).
   Quota admission never reopens a closed14 guard. Current actor/tenant admission and final
   dispatch guards remain mandatory even after a successful quota reply.
7. Probes/internal routes/local CORS preflight keep existing exemptions and ordering. p2/14's
   waits (`edge.tenant-policies.refresh-wait-ms`, `api.authz-refresh-wait-ms`) sit between the
   preauth and postauth bundles.
   Ordinary forwarded API OPTIONS counts normally. A configured public root-health policy
   does not create a route or throttle private readiness probes. Route ownership comes from
   existing protocol-owned classification, never a separate hand-kept limiter route list.
8. Finite tenant success carries X-RateLimit-Limit (burst), Remaining (bounded decision-time
   remaining), Reset (estimated Unix refill time).429 reports the denying policy, Remaining0
   and finite Retry-After rounded upward to at least1s; zero omits Reset/Retry-After. Headers
   are observations, not reservations for a later call. Upstream headers cannot override
   Edge's. An upstream `429 AUDIT_LIMIT_EXCEEDED` (p2/11 C18) is forwarded unchanged, without
   success headers. Expose them through existing CORS. API errors are JSON:API1.1; page errors use
   existing HTML/error renderer, never successful HTML with a JSON:API error body.

### Synchronous durable atomic admission — technical design for review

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
rate/burst/share changes, including delete/recreate values, zero/null shadow state, restart
and midnight. No change installs a fresh burst. Delayed builds/results cannot supersede a
newer policy. Existing ConfigChanged readiness/loss barriers apply; healthy DB connectivity
does not authorize stale configuration or stale Cedar.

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
local continuous deadline. Never reuse a quota result for a different public request.

A private short-lived **Edge-incarnation invocation context** is proposed to make receipt GC
safe; it grants zero credits. Core issues/fences its lifetime in the authoritative clock domain;
Edge obtains/renews it during bounded supervised startup/background work, before readiness.
All operation receipts remain until their context is fenced plus every possible in-flight
commit window is closed, unless the reviewed durable closed-through refinement below safely
compacts them earlier. Check context validity BEFORE processing or recreating an operation.
Only then may receipts be collected: an old replay after GC must reject, not spend again.
Restart creates a new context, never resets existing debt. Context registration/renewal limits,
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
D1–D3, independent security review and full spec approval remain outstanding.

**Mandatory feasibility evidence.** Remove the superseded background A/J microsecond proof.
Measure real durable SQL and request latency at every original maximum policy and key bound,
including IP1,000,000/min B1, daily B1, paired hot complementary keys and cold one-shot random
ingress. Receipt writes, unique inserts, policy locks, clock witness, fsync, queues and cleanup
are included. Keep original offered workload, all60s windows and short transient evidence.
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
| S5 | Issuer GET/login vs POST, current Identity-owned policy, private listener and D3 breadth (R5). |
| S6 | Honest429/retry/zero headers, repeated denial cannot extend debt, CORS/upstream override (R6). |
| S7 | Protected tier/tenant settings, invalid snapshot atomicity, live revision transition and debt preservation (R7). |
| S8 | Only actual forwarded work enters advisory06 usage; timeout burns and upstream failures distinguished (R8). |
| S9 | Three-process skew/joins/leaves/partitions/restart, B1 and cold one-shot accuracy ±10% (R9). |
| S10 | Exact same-ID ambiguous commit/duplicate/cancel/late-reply once, context/receipt GC fencing. |
| S11 | Clock step/suspend/restart/HA/rollback evidence, no reset/minted debt; precise approved unknown-clock availability window, proved safe exit. |
| S12 | All allowed maximum rates/cardinality, bounded queues/state/payload/cleanup without debt eviction. |
| S13 | Existing14 closure/actor preservation, probes/preflight/internal order, finite-policy unavailable503. |


## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Shared tenant budget, independent of source IP and credential type; another tenant has its own. | `G/ratelimit/RateLimitFilter.java:118-192`; historical Tenant API budget cases |
| R2 | One member cannot exhaust the entire tenant allowance; rejected member traffic does not spend tenant allowance; default share0.9, share1 disables extra cap. | `G/ratelimit/RateLimitFilter.java:51-103,164-216`; archived hardening landed notes |
| R3 | Public path limits use the longest configured prefix and independent per-IP/prefix keys; another IP/prefix still works. | `G/filter/IpRateLimitFilter.java:33-43,161-218` |
| R4 | Trusted infrastructure CIDRs may bypass gateway rate limiting; default none, literals only, IPv4/IPv6 supported. | `G/ratelimit/RateLimitExemptionService.java`; reference README env table |
| R5 | Per-IP sign-in page protection does not consume the password-form POST; login lookup abuse is bounded. | `A/filter/PortalPublicRateLimitFilter.java:61-64,297-312` |
| R6 |429 has an honest retry delay; continued rejects must not perpetually extend the wait. | `G/ratelimit/RedisRateLimiter.java:31-50,100-134`; `RateLimitWindowIntegrationTest` |
| R7 | Tenant admins cannot raise protected plan quotas; tier defaults and target-tenant overrides resolve live. | historical Tenant API budget cases; approved06 R1/R3/R11 |
| R8 | Accepted forwarded API work updates tenant UTC-day usage, including unlimited tenants; rejected work does not. | `G/ratelimit/RateLimitFilter.java:241-242`; Next `usage.rs`; approved06 R13 |
| R9 | Fleet replicas share one effective allowance, including joins, skewed traffic and broker interruptions. | reference Redis shared-key mechanism; inventory's missing two-replica proof; spike h measured scenarios |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | GCRA-equivalent continuous refill with synchronous durable atomic admission instead of fixed windows; exact nominal D/86400 rate and configurable10s burst replace `(D/288)*5` per300s. | yes | reference formula admits about5× nominal day; spike h recommends smoothing; D1/D2 need approval |
| C2 | UUID binding and atomic user/tenant charge, no spending user budget on a tenant refusal. | yes | changing JWT/PAT/email must not double capacity; reject traffic cannot sustain lockout |
| C3 | Settings replace env grammar; bad CIDR, duplicate/path or invalid timeout rejects whole write/snapshot rather than silently skipping protection. | operators | existing settings contracts; no partly disabled typo |
| C4 | Edge owns public issuer-page enforcement, all GET/login pages protected; source trust is the existing Edge resolver. | yes | Next has one public entry, unlike separate reference auth ingress; no new unsigned IP forwarding trust; no duplicate limiter |
| C5 | Approximate bounded fleet envelope (±10% in defined measured windows), not a strict global counter; unavailable safe state is503, not fail-open. | yes | approved synchronous availability tradeoff; unchanged accuracy oracle;14 always wins |
| C6 | JSON:API errors on API paths, unified `RATE_LIMIT_EXCEEDED` for rate admission (`AUDIT_LIMIT_EXCEEDED` is audit backpressure, p2/11 C18); remove reference public `error.status` numeric envelope and fixed-window header claims. | yes | Next standards/contracts; genuine finite Retry-After and approximate headers |
| C7 | Boundary-aware canonical prefixes, explicit surface, bounded hashed keys, unchanged probes. | yes | avoid sibling-prefix/encoding bypass, preserve operational availability and bound anonymous cardinality |
| C8 | `null` unlimited and0 denied; usage remains advisory existing06 batches, not a newly advertised strict UTC-day ceiling. | yes | approved06 schema/consumer seam; no minimum-one surprise or false accounting guarantee; D1 |

## 4. Not ported

| What | Why | Evidence / destination |
|---|---|---|
| Redis Lua windows, Redis health/deployment dependency | replaced by Core/PostgreSQL synchronous atomic GCRA admission | ROADMAP/spike h |
| Governor-limits endpoint/page; fire-and-forget daily Redis counter | existing generic settings usage/tier admin routes and Edge batching | approved06; current Edge `usage.rs` |
| Portal signup/magic-link/challenge, federation and password-reset endpoint budgets | jobs retained with their engines in Phase5; no fake routes/unused implemented readers now | p1/04 A identity rows; p2 README phase boundary |
| ALTCHA/honeypot, WAF/behavioral bans, deployment ingress annotations | separate portal/deployment scope; a limiter does not replace those controls | archived hardening §1/landed notes |
| Per-route authenticated entitlement multipliers | reference explicitly skipped unused shape; per-path public budgets + tenant/user rate already cover jobs | archived hardening landed notes |
| AI request quotas and other module-specific keys | same mechanism can be reused when their engines ship | spike h inventory row5; later modules |
| Strict UTC-day transactional billing cap | not provided by the reference or approved06's advisory reporting | D1 explicitly asks product scope; requires separate contract if chosen |

## 5. Open questions — Craig, after reviewing this draft

These are product decisions, not implementer permission to choose silently. Recommend:

- **Open from the 2026-11-06 reconcile.** Design calls this draft has not settled yet:
  - the `PreAuthAdmission` provider (Boundary with slice 11);
  - a PAT refused at step 1 or 3 must count against the client address's budget (p2/01, p1/10), but
    no rule here covers tenant API paths, so either seed one or amend p2/01;
  - `user-share` scope differs from p1/04 (P/N here, P T there): make it deliberate or align p1/04.

- **D1 — allowance meaning.** Keep approved06's approximate rate envelope with advisory UTC-day
  usage, and describe it honestly in quota/help text. A strict reset-at-midnight hard cap is a
  different product promise and requires durable reservations/report idempotency before code.
  Confirm whether that stricter promise is required now.
- **D2 — throughput/burst.** Correct the reference5× formula to nominalD/day and default10s
  burst, with protected tier/tenant override up to300s for bulk integrations. This changes
  observable throughput and requires reviewing tier values against real integration needs.
  For PROFESSIONAL's current100000/day, this means about1.16/s and a12-call burst instead of
  reference1735 calls per5min. Measure normal admin-page startup fan-out and bulk jobs before
  choosing values; the proposal must not silently break those user jobs.
  Alternative: temporarily preserve5× throughput via explicit seeded quota values, never an
  unexplained multiplier. Confirm recommended nominal rate/default burst.
- **D3 — exemption breadth.** Preserve gateway tenant/user/public-IP exemptions but keep the
  login-page limiter non-exempt, so a broad infrastructure CIDR cannot disable sign-in abuse
  protection. This is narrower than an exemption for every budget; confirm the distinction.

[Independent Next-only review](18-security-review.md) records concrete trust/fencing/provider
requirements and a future adversarial test map; approval remains pending its unresolved evidence.
Independent security review must inspect identity/source trust, debt conservation on setting
changes/restart, bounded state and Core/DB outage behavior, protected settings, the exact
measurement oracle and the cumulative14 fail-closed relationship. No merge as approved, no Rust
implementation and no acceptance claim before Craig's spec approval and that review resolve.

## 6. Test map

Every R/C row maps below; tests named `it::...` are mandatory implementer tests, not already
existing/passing claims. Full proposed black-box cases are in `acceptance/platform/tests/rate-limits.spec.ts`.

| Rules/changes | Test | Where |
|---|---|---|
| R1,R7,C1,C8 | `rate-limits.spec.ts › finite tenant rate returns429 with coherent headers and another tenant remains usable`; `› zero blocks while null is unlimited and target settings can recover it` | Next platform HTTP |
| R2,C2 | `› one verified user cannot consume the tenant by rejected hammering`; `it::jwt_pat_same_uuid_and_atomic_two_budget_commit` | Next HTTP; Edge unit with fake monotonic clock |
| R3,C7 | `› public IP policies choose the longest canonical prefix without sibling or tenant multiplication`; `it::encoded_paths_and_trusted_proxy_chain`; `it::ip_other_prefix_and_other_ip` | Next HTTP; Edge integration |
| R4,C3 | `› trusted-network exemption skips rate budgets but never authentication`; `it::ipv4_mapped_v6_cidr_and_untrusted_forwarding_do_not_exempt`; `› definitions reject invalid policy/CIDR/share inputs atomically` | Next HTTP; Edge unit |
| R5,C4 | `› sign-in GETs have their own IP budget while password POST keeps its ordinary response`; `it::issuer_host_and_path_share_one_normalized_login_budget` | Next HTTP; Edge/identity integration |
| R6,C1,C6 | `it::rejected_hammering_does_not_extend_gcra_wait`; `it::retry_after_rounding_and_zero_no_infinite_header`; HTTP429 envelope/header checks | Edge virtual-clock unit; Next HTTP |
| R7,C3 | `› definitions are runtime settings with protected quota and burst controls`; existing06 tier/target override cases; `it::all_replicas_apply_new_policy_epoch_without_fresh_burst` | Next HTTP; Edge integration |
| R8,C8 | `it::only_forwarded_api_work_counts_once_even_upstream_error`; existing `usage::tests` UTC rollover/batches/drop tests; `› zero blocks while null is unlimited and target settings can recover it` | Edge unit; Next HTTP |
| R9,C5 | `it::three_edges_match_central_gcra_within_ten_percent`; `it::random_ingress_cold_one_shot_b1`; `it::complementary_hot_pairs_do_not_strand_capacity`; `it::partition_and_restart_preserve_committed_debt`; `it::quota_result_never_reopens_authz14` | real Core/PostgreSQL + three production Edge processes, both topologies |
| C5,C7 | `it::same_id_ambiguous_commit_debits_once`; `it::expired_context_gc_replay_cannot_debit`; `it::late_reply_pause_never_forwards`; `it::clock_epoch_unknown_history_closes`; `it::policy_revision_race_preserves_debt`; `it::ledger_capacity_never_evicts_debt`; `it::maximum_rate_and_full_cardinality` | real durable-ledger integration + exact deterministic model |
| C6,C7 | `it::rate_headers_override_upstream_and_remain_cors_exposed`; existing framing/tenant/body/auth route tests unchanged; `it::probes_internal_preflight_do_not_spend_api_budget` | Edge integration |

Fleet accuracy is **not** asserted by a few successful HTTP calls. Implementer must retain the
spike's central-GCRA oracle and fixed offered workload, three Edge processes with70/20/10 skew,
0.8×/1.2×/2× load, hot-user/public-IP/exempt scenarios, joins/leaves/crash,15s broker loss plus
demand shift (configuration/authz14 closure remains authoritative), Core/DB partitions, full recovery and measured ledger/receipt/in-flight cardinality at the configured limit.
Record every60s post-warmup window, require offered underload not needlessly rejected beyond
10% and accepted counts within±10% of the central oracle, subject ONLY to the explicitly
approved unknown-clock lower-throughput exception and exact event/window accounting above. Record short transient windows
separately: never hide overspend in a long average or extend bounds after a failure. Virtual
clock tests prove no lockout/debt loss exactly; genuine multi-process runs prove the actual
transport. Tighten/revise the design through review if those tests fail; no retries, skipped
deny cases, extra replicas used as an accidental throughput multiplier, or fake shared state.

A final candidate must run public HTTP cases and real multi-replica fault scenarios in split
and all-in-one topologies, with exact candidate provenance (39) and zero selected skips.
Draft/extracted tests have not run live.14 acceptance remains a separate required gate.

## 7. Contracts touched

Protocol-first follow-up after approval (this draft does not change runtime contracts):

- `packages/system-modules/kn-edge/platform/setting-definitions.json`, identity-owned login
  definition in `kn-identity` package; strict schemas for structured IP policies and timing
  validation, defaults as above, matching Core vendored and service copies.
- Error catalog:429 `RATE_LIMIT_EXCEEDED`;503 `RATE_LIMIT_UNAVAILABLE`; OpenAPI shared error
  responses document finite Retry-After/approximate X-RateLimit-* and zero-budget omission.
- New versioned **private** internal admission/context contracts described above; strict closed
  phase/key schemas, original actor verification, bounded request/reply sizes, typed durable
  ledger/receipt tables, target-tenant RLS and separate global infrastructure storage. No public
  inspection/reset route, raw SQL executor, caller-supplied rates or arbitrary ledger-key API.
  Exact endpoint names and schemas must be published in kn-protocol and reviewed before Rust.
- Existing `openapi/internal/quotas.yaml` remains delta-once/advisory. A D1 strict-cap decision
  must revise it explicitly; do not retry it into a supposed exact admission counter.
- Existing Kn-Assertion/principal/tenant Cedar contracts stay authoritative. No caller-supplied
  IP exemption or identity boolean is added. Public route classification uses the existing
  route registry and reserved API prefix contract (13), with no service hardcoded route list.

## 8. Docs to update

`ROADMAP.md` and the inventory still describe NATS synchronization, which this draft rejects; they
change when this spec is approved.

Edge authorization/operations and settings docs: actual scope/order, trust, bounded Core availability/clock
rules, capacity, approximate headers and measurement evidence; identity sign-in protection
and private listener boundary; Core quota help text/settings provenance; protocol contracts;
SDK mechanism docs if extracted. This spec's reviewed/build status, authz14 interactions,
platform suite README and inventory delivery notes follow actual merged code and live results.
Root owns the shared Phase2 delivery table. No distribution update, tag or release is part of
this draft. Later implementer must be a different session because this extractor read Java.

## Clock source audit (2026-11-03)

See [the clock source/recovery contract](18-clock-source-contract.md) and its exact executable diagnostic. The proposed active max-of-Core-observers clock is rejected even with perfect clocks; its restricted frozen-debt proof is recovery-only and unapproved. A fixed-origin DB-host provider remains a candidate, not approval of a mandatory custom PostgreSQL artifact or loss of supported15+ deployment jobs. Compatibility/installation, active-provider feasibility and independent security review remain OPEN; no runtime/benchmark proof or product D1–D3 approval is recorded. Existing workload, debt-preservation and clock-closure oracles remain unchanged.


The [provider feasibility comparison](18-clock-feasibility-comparison.md) retains stock-PG
captured-wall calibration, native DB-host ABI and an explicit private fixed-origin clock
service as UNSELECTED alternatives. Conditional engineering review does not close full active
security/runtime proof. A distinct non-extractor implementer must measure the actual Rust/PG
hot-key durable path and any provider hop against unchanged oracles BEFORE a custom PostgreSQL
artifact is presented as an operations answer. No D1–D3 approval or deployment constraint is
introduced here.
