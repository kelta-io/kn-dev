# Spike (h): drop Redis — RESULT

**Verdict: PASS.** Valkey is not needed. Details are in [Numbers](#numbers).

- **Sessions.** NATS KV sessions work: create, read, refresh with CAS, revoke, and "sign out
  everywhere". A read takes 0.19 ms p50 and a touch 0.24 ms (c=1). NATS **2.10 has no per-key
  TTL**, so idle expiry uses one bucket per idle class, and `max_age` slides on every touch. The
  NATS 2.11 per-key TTL also works; both were measured.
- **Revocation.** A KV watch carries a revocation to 3 other processes in **p50 0.32 ms and p99
  0.44 ms** (100/s). A burst of 2 000 lands within p99 6.5 ms. A cold edge loads 100 000 markers
  in 0.58 s.
- **Rate limits.** GCRA (governor) plus demand-weighted shares from a 1 s KV heartbeat keep each
  tenant within **±10 % of its budget**: the worst 1-minute window across 3 edge replicas
  (70/20/10 split) is **-3.5 % .. +0.5 %**. That holds through joins, a graceful leave, a
  `kill -9` and a 15 s NATS outage. Every check passes (9 synced scenarios, 48 windows). A static
  1/N split misses by up to -32 %, and an in-memory limiter per replica by up to +65 %.
- **Run 1 found three real bugs before the run that passed.** They were the failure modes this
  spike exists to find, and §3–§4 describe the fixes: a stalled watch after a NATS restart,
  shares summing above 1 during an outage, and saved burst leaking on share changes. Run 1 had
  2 FAIL rows (+16.6 % during the outage, -31.6 % on a burst). Run 2, with the fixes, has none.

Reference: today's Kelta at `ef88109646df22b979fea913a0791732a4f6e0df` (read-only snapshot).
Everything ran on one shared host against one NATS container (`kn-spike-h-nats`, file store,
random loopback port). The container was removed after each run. The numbers below are from
run 2, unless they are marked run 1.

---

## 1. Redis-use inventory (today) and replacement

Rates: there was no production access, so the per-request counts below come from the code.
Today one authenticated gateway request costs **5 Redis round trips** (an auth-code JWT:
`user:revoked`, `user-identity`, user window, tenant window, daily counter) or **6** (a PAT:
`pat:revoked`, `pat`, `pat-usage`, both windows, daily counter). The replacement uses
**0 on the request path**. Each edge replica adds 1 KV put/s, plus watch deliveries.

| # | Service | Key pattern | What it does | TTL | Ops | Consistency need | Redis down today | Kelta Next |
|---|---|---|---|---|---|---|---|---|
| 1 | gateway | `ratelimit:<tenant>:tenant` | tenant fixed window, `max(1,(apiCallsPerDay/288)*5)` per **5 min** (default 1 735); Lua INCR, EXPIRE only on a new window (the 2026-07-11 lockout fix) | 300 s | 1 EVAL per auth'd request, +1 GETEXPIRE on a 429 | approximate fleet-wide; never lock out | fail open (no limit), WARN | governor GCRA slice per replica; share from the usage sync (§4); no network on the request path |
| 2 | gateway | `ratelimit:<tenant>:user:<username>` | per-user window, `round(0.9 × tenant)`, checked **first**; a reject does not spend the tenant budget | 300 s | 1 EVAL per auth'd request (skipped when share ≥ 1) | approximate | fail open | same, key `u:<tenant>:<user>`; synced only while active |
| 3 | gateway | `ratelimit:ip:<prefix>:<ip>` | unauth'd public prefixes (`ip-paths`, longest prefix, per-minute) | 60 s | 1 EVAL per matching request | approximate | fail open | same, key `ip:<prefix>:<ip>`; exempt CIDRs unchanged (in-process list) |
| 4 | kelta-auth | `authratelimit:ip:<prefix>:<ip>` | portal / federation / password-reset prefixes, the same Lua | 60 s | 1 EVAL per matching request | approximate | fail open | same library in kn-identity, its own cluster bucket |
| 5 | kelta-ai | `ai-ratelimit:<tenant>:<minute>` | per-tenant fixed 1-min window (`requests-per-minute`, default 60) | 120 s | INCR (+EXPIRE) per AI request | approximate | fail open | same library, key `ai:<tenant>` |
| 6 | gateway → worker | `api-calls-daily:<tenant>:<yyyy-MM-dd>` | metering for the Governor Limits page (not enforced) | 48 h | fire-and-forget INCR per allowed request; worker GET on page view | eventually consistent | increments lost silently | in-process counters, batched to Postgres (ROADMAP: quota counters → Postgres) |
| 7 | gateway → worker | `pat-usage:<sha256>` | per-PAT request count shown on `GET /api/me/tokens` | 400 d, set once | fire-and-forget INCR per PAT request | eventually consistent | lost silently | same batch → `user_api_token` counter column |
| 8 | worker → gateway | `pat:<sha256>` | PAT metadata cache: written at mint (TTL = expiry), re-cached on a miss through `/api/me/tokens/validate`, deleted on revoke | to expiry / 90 d | GET per PAT request | stale OK only because #9 runs first | the GET has no error handler: PAT requests 5xx (by code reading). The grace cache covers a *worker* outage only | `moka` positive cache in the edge (TTL ≤ 5 min), loaded from the source of truth, evicted by the revocation watch (§3) |
| 9 | worker → gateway | `pat:revoked:<sha256>` | revocation marker, checked before anything | 366 d | GET per PAT request; SET on revoke | **instant** | GET errors 5xx (fail closed by accident); the worker write is best effort | `kn_revocations` KV `pat.<sha256>`, pushed to every edge by a watch, checked in memory. The marker only has to outlive the positive cache, so `max_age` is 2 h |
| 10 | worker → gateway | `user:revoked:<tenant>:<user>` | deactivated/deleted user: JWTs with `iat ≤ marker` rejected | 2 h (> 1 h access token) | GET per JWT request | **instant** | fail open (`user_revocation_unchecked`); the write is best effort (ERROR) | same bucket, `user.<tenant>.<user>`, the same `iat` rule (unit-tested) |
| 11 | worker | `revoked_token:<tokenId>` | connected-app token revoke | 1 h | SET on revoke | — | — | **written, never read**: no gateway check exists. The spec must enforce it (jti in the same view) or drop it |
| 12 | gateway | `user-identity:<tenant>:<email>` | userId/profile lookup for auth-code JWTs (`sub` = email) | 5 min, **no invalidation** | GET per such request, SET on a miss | today stale ≤ 5 min | the GET has no error handler: 5xx (by code reading) | `moka` + NATS invalidation on `users` changes + flush on reconnect + TTL backstop: staleness about 0.3 ms instead of up to 5 min (§5) |
| 13 | gateway | `health:check` | Redis health indicator (not in readiness) | — | per health probe | — | health DOWN | drop |
| 14 | kelta-auth | `kelta:auth:session:*` (Spring Session indexed: session hash, expiry keys, principal index, keyspace notifications via `CONFIG SET`) | HTTP sessions: saved authorization request, login, MFA, federation, OIDC `SessionRegistry` (`sid`) | 30 min idle, 8 h signed in | read + save per session-using request (several commands) | **read-your-writes across replicas** (login on pod A, callback on pod B) | kelta-auth cannot start; every session page fails | KV buckets `…_anon` / `…_user` (§2): CAS on revision, a new key on sign-in, the per-user listing by subject filter, no keyspace notifications |
| 15 | kelta-auth | `kelta:auth:sso:<uuid>` | SSO session record from `POST /auth/session` | 8 h | SET / DEL | — | 500 on create | **never read** (`SessionService.getSession` has no caller): drop, or fold into #14 |
| 16 | kelta-auth | `botchallenge:used:<challenge>` | ALTCHA replay claim, SETNX | 600 s | 1 per solved challenge | **exactly once** fleet-wide | fail **closed** (deliberate) | KV `create` (atomic create-if-absent; the spike's CAS test shows the conflict) in a bucket with `max_age` = challenge TTL; still fail closed |
| 17 | worker | `credential:oauth:state:<state>` | OAuth credential-connect state, GETDEL on callback | 10 min | 1 SET + 1 GETDEL per connect | single use | connect fails | KV bucket (`max_age` 10 min), `entry` + `delete_expect_revision`; or a signed, expiring state (no store) |
| 18 | worker | `cerbos:policy-seed-lock`, `cerbos:policy-seed:done:<build>` | fleet lock for Cerbos seeding | 5 min / 30 d | per pod start | one seeder | every pod seeds (harmless) | disappears with Cedar (spike b); a Postgres advisory lock if a one-time job needs one |
| 19 | kelta-ai → worker | `ai-tokens-monthly:<tenant>:<yyyy-MM>` | AI token quota; INCRBY per call, mirrored into Postgres; read first for the limit | 45 d | INCRBY + EXPIRE per AI call; GET per check | quota | falls back to the DB on error. **Latent bug**: after a Redis restart mid-month the first INCRBY recreates the key from 0, and reads then return the partial count, not the DB total | Postgres only, batched |
| — | Svix | its own Redis | — | — | — | — | — | leaves with Svix (kn-webhooks) |

Not Redis, already in-process (no change needed): `GatewayCacheManager` (Caffeine: slug,
governor limits, IP allowlist, domains, guest profile, system-collection responses, NATS
refresh), PAT grace cache, last-used throttle, `UnknownRegistrationCache`. OAuth2
authorizations and consents are JDBC (Postgres). kelta-mcp uses no Redis.

Reference doc drift found (the reference was not modified): `status.md` claims "multi-level
includes (Redis-cached)" and "Caffeine→Redis cache with NATS invalidation". No Redis include
cache exists. The `RateLimitFilter` Javadoc says `apiCallsPerDay / 1440` per minute, but the
code uses `(d / 288) * 5` per 5 minutes.

---

## 2. Sessions in NATS KV

`crates/kn-edge-state/src/sessions.rs`.

- **TTL.** NATS 2.10 rejects nothing and supports no per-key TTL. `ttl-probe` shows that a
  bucket with `limit_markers` is refused client-side ("limit markers not supported"), and that
  a `Nats-TTL` header on a normal bucket is **silently ignored** (the key outlives it). So on
  2.10: **one bucket per idle class** (`max_age` 30 min anonymous, 8 h signed in, history 1).
  `max_age` counts from a key's newest message, so a touch (CAS re-put) slides the expiry. This
  was verified: alive 2 s after a touch with a 3 s age, gone 3.6 s after it.
  On 2.11 (`allow_msg_ttl`) one bucket with per-write `Nats-TTL` works. A 2 s key was gone at
  3.5 s while a 30 s key survived, and **watchers receive a `Purge` marker on expiry**. On 2.11
  a TTL header on a bucket without `allow_msg_ttl` is rejected (error 10166) instead of ignored.
- **Fixation.** Sign-in writes a new key and deletes the anonymous one.
- **Per-user listing without an index.** A signed-in key is `u.<tenant>.<user>.<sid>`. "Sessions of
  user X" is an ordered headers-only consumer on `u.<tenant>.<user>.*` (`DeliverLastPerSubject`).
  Its creation reply carries the match count. No index keys, no keyspace notifications.
- **Concurrent writers.** A touch is CAS on the revision read. A stale revision returns
  `Conflict` (tested).

---

## 3. Revocation via KV watch

`revocation.rs`. One bucket (`max_age` 2 h). The writer puts `pat.<sha256>` /
`user.<tenant>.<user>` = `{revoked_at_ms}`. Each edge runs a `RevocationView`: a
`watch_with_history(">")` replay (last value per key), then live changes into a `HashMap`,
then resume from the last revision after any error **and on every reconnect**. Because 2.10
sends no event on `max_age` expiry, entries also expire locally from `revoked_at_ms`.

Run 1 found why the reconnect rule is needed. After a NATS restart the client reconnects at
once, but the ordered consumer behind a KV watch is gone. async-nats recreates it only after
missed idle heartbeats, and the watch never reports an error. Markers acked in that gap reached
the views about 9 s late (p90 8.9 s). The view now recreates its watch from the last revision
on every reconnect.

---

## 4. Rate limiting without a shared counter

`ratelimit/{policy,limiter,cluster,mod}.rs`.

- **Semantics kept** (unit-tested against the reference formulas): tenant window budget, user
  window `round(0.9 × tenant)` floored at 1 and skipped when not tighter, user checked first
  (a user reject does not spend the tenant budget), `ip-paths` longest prefix with today's
  parse rules, exempt CIDRs (bare host = /32 or /128, IPv4-mapped IPv6, invalid entries
  skipped), and `Retry-After` from the real wait.
- **Algorithm.** Fixed window → **GCRA**, `rate = budget / window`, plus a burst. The burst is a
  spec decision: `window` reproduces today's "whole window at once"; the steady scenarios use
  10 s.
- **governor with a moving share.** A governor quota is fixed at construction, so each replica's
  limiter holds the *whole* limit in cells (`K` ≤ 1000 per request), and a request costs
  `ceil(K / share)`. The sustained rate is `rate × share`, the burst splits with the share, and
  a share change keeps the GCRA state.
  **Capacity conservation:** a share change moves the refill rate, never saved requests:
  `cells' = cells × old/new`, capped at the bucket. A rise drains cells, so an idle replica that
  turns busy gets no burst the tenant does not have. A drop needs more cells than governor can
  add, so the limiter is rebuilt full and drained to the target. Run 1 used a drain-only guard
  (rises > 1.5×). It leaked capacity one way on a noisy share: drops hit full buckets and rises
  hit empty ones, so a 5.78/s tenant ran at -4..-9.5 %. A new limiter starts drained when peers
  report the key busy.
- **No lockout by construction.** governor consumes only on a positive decision. The unit test
  `rejections_do_not_extend_the_wait` hammers at 100× for 10 min: the accepted count equals the
  budget (±1 %), and a request passes one emission interval after the hammering stops.
- **Membership + sync.** Every replica puts `edge.<id>` once a second (bucket `kn_edge_<cluster>`):
  a heartbeat with its EWMA (α 0.3) **offered** rate per active key. Every replica watches
  `edge.*`. A peer is live while heartbeats arrive (3 s). A graceful leave deletes the key.
  Share = `(d_i + ε) / (Σd + Nε)`, with `ε = 5 % × Σd / N` and `1/N` when the key is idle.
  A replica's **own** `d_i` is the echo of its own heartbeat from the watch, not its local
  counter, so every replica computes from the same numbers and the shares sum to 1.
- **Partition rules.** Peers are never expired while this replica is disconnected, for 3 s after
  it reconnects, or while the watch has not echoed this replica's own heartbeat within 3 s.
  Shares then freeze instead of every replica concluding it is alone and granting N×. The watch
  is recreated on every reconnect, and also when the echo is older than 2.5 s while connected.
  Run 1 had only the first two rules and used local demand for `d_i`. Two bugs showed up:
  - During the outage each replica mixed fresh own demand with frozen peer demand. The shares
    summed to 1.05–1.09.
  - About 5 s after NATS returned, the watch was still stalled (see §3), so peers expired.
    Every replica took a share of 1.0 for 5 s (+45 %), and the 70–100 s span read **+16.6 %**.

---

## 5. Caches: moka + NATS invalidation

`cache.rs`. A read-through `moka` cache (TTL backstop). Invalidation is published on
`kn.inval.<cache>.<key>` after the commit (core NATS; the outbox in production). **Every
reconnect flushes the cache**, because core-NATS messages sent while disconnected are lost.

---

## Numbers

All numbers are from run 2. The tables are in `results/`; `results/raw/` holds the per-replica
logs and is not kept in git.

### Rate limits: budget accuracy

Setup: each scenario runs 3 edge processes (4 at a time in join/leave) with Poisson arrivals,
split 70/20/10 across the replicas.

- `tbig` has 1 728 000 calls/day, so 30 000 per 5 min (100/s).
- `tsmall` has 100 000 calls/day, today's default, so 1 735 per 5 min (5.78/s).
- The burst is 10 s of rate, except in the burst scenario, where it is the whole window.

Error = (accepted − ideal) / budget in the window. **Ideal** is what one central GCRA would admit
for the same per-second arrivals. It starts full, refills at the rate and holds at most the
burst. The table shows the worst 1-minute window after a 1-minute warm-up.

| scenario | tbig | tsmall | other checks |
|---|---|---|---|
| overload 2×, sync | -0.3 % | -1.2 % | |
| near 1.2×, sync | +0.2 % | -2.7 % | |
| under 0.8×, sync | 0.0 % | -3.5 % | (accepted vs offered) |
| per-user + per-IP + exempt, sync | | | user hammering at 3× tenant: 5 399 of 5 400/min (-0.0 %); quiet users 0 rejected; tenant total -2.8 %; `/api/webhooks` per-IP at 4×: +0.3 %; exempt CIDR at 6×: 0 rejected |
| lockout regression 10×, sync | | +0.3 % | trickle after the hammering: 16 of 16 accepted at once (no lockout) |
| burst = window, from idle, sync | | | 3× window in 2 s: 1 628 vs ideal 1 747 (-6.7 %); steady 2× after it (50–100 s): -1.4 % |
| join 60 s, leave 120 s, `kill -9` 180 s, join 240 s | -0.7 % | -1.4 % | |
| NATS down 70–85 s + demand shift at 75 s | -0.1 % | 0.0 % | 70–100 s span: 3 001 vs 3 000 (+0.0 %) |
| NATS down 70–85 s, steady 1.5× | -0.1 % | -0.6 % | |
| *baseline:* static 1/N, overload 2× | -13.9 % | -15.9 % | |
| *baseline:* static 1/N, near 1.2× | -31.9 % | -29.3 % | |
| *baseline:* local (in-memory per replica), overload 2× | +60.9 % | +65.2 % | burst: +87.6 % |

Per second (`tbig`, whole fleet, budget 100/s):

- **Graceful leave:** no visible dip (99–101/s). The deleted key removes the peer at once.
- **`kill -9`:** 78/s and 76/s for 2 s (-23 %), until the 3 s member TTL expires the dead
  replica. Then 99–105/s.
- **Join (t=60, t=240):** single seconds at +8 % (t=63) and +13 % (t=246) while the shares
  re-converge.
- **Outage with a demand shift:** the shares stay frozen, so the fleet admits 83–103/s (mean
  93/s) while r3's frozen share is below its new demand. For 4 s after the reconnect it admits +10..+28 %,
  spending capacity saved during the outage. The 30 s total is on budget.
- **Steady outage:** flat at 95–106/s.

A change to the reporter, for the record: run 2 first compared against `min(offered,
rate × span)`. That flagged the after-burst window at +11.4 %. With a window-sized burst,
however, the buckets refill during the pause before it, and an ideal limiter admits +12.8 % in
that span. Only 4 of 48 windows differ by more than 0.5 % between the two references.

### Revocation propagation (writer → 3 listeners, KV watch)

| load | received | p50 | p90 | p99 | max | writer put → ack p50 |
|---|---|---|---|---|---|---|
| paced 100/s, 3 000 markers | 9 000 / 9 000 | 0.32 ms | 0.38 ms | 0.44 ms | 0.82 ms | 0.26 ms |
| burst 2 000, 64 in flight | 6 000 / 6 000 | 3.03 ms | 4.35 ms | 6.54 ms | 7.14 ms | 2.95 ms |

Cold start: 100 000 markers load in 574–583 ms per listener (writing them took 2.9 s). Run 1
measured the same paced test at p99 2.6 ms, because the shared host was noisier.

### Session operations (µs; 10 000 sessions stored)

| op | 2.10, c=1 p50 / p99 | 2.10, c=32 p50 / p99 (ops/s) | 2.11 per-key TTL, c=1 p50 / p99 |
|---|---|---|---|
| create (anonymous) | 203 / 298 | 1 113 / 2 396 (27 044) | 217 / 276 |
| sign-in (new key + delete anonymous) | 455 / 623 | 1 725 / 3 161 (17 137) | 484 / 561 |
| read | 187 / 265 | 543 / 1 632 (49 459) | 187 / 250 |
| touch (CAS, slides expiry) | 237 / 333 | 1 213 / 2 423 (23 986) | 243 / 303 |
| revoke (delete) | 243 / 343 | 710 / 1 158 (43 892) | 212 / 275 |
| list a user's sessions | 1 334 / 3 258 | 54 607 / 65 342 (591) | 1 389 / 3 937 |
| sign out everywhere (list + delete) | 2 417 / 5 270 | 72 224 / 82 949 (454) | 2 437 / 3 665 |

There were 0 errors. A stale revision gets a CAS conflict, and a revoked session reads back
absent. A listing creates a consumer, so it is cheap alone but tops out at about 600/s under
contention.

### Caches (moka + NATS invalidation)

The writer commits a new version every 200 ms for 30 s. The readers poll every 1 ms, with a
TTL of 2 s.

| reader | staleness p50 / p99 / max | loads for 151 versions |
|---|---|---|
| with invalidation (×2) | 2 / 3 / 3 ms | 152 |
| TTL only | 1 000 / 2 000 / 2 001 ms | 17 |

---

## Failure modes

**NATS killed (`kill -9`) for 15 s and restarted** (file store), with every component under load:

| component | behavior |
|---|---|
| sessions (read + touch at 100/s, 1 s timeout) | Ops failed from 26 ms after the kill: 966 timeouts out of 11 424 ops. The first success came 101 ms after restart. Ops already in flight failed up to 1.08 s after it. **All 200 sessions were readable afterwards**, so no acknowledged write was lost. 13 touches after recovery got a CAS conflict, most likely ghost writes: the touch timed out at the client, but the server had applied it. So session pages fail during an outage (as today: kelta-auth cannot start without Redis), and they recover within about 0.1 s. |
| revocation | The edges keep enforcing the set they hold in memory. Writes block. The writer retried every 100 ms (a stand-in for the outbox), and its pending marker reached all 3 views 16.0 s after its first attempt, about 1 s after NATS returned. All 1 600 markers reached every view, and every other marker took p99 0.78 ms. Each view recreated its watch once, on reconnect. **Run 1, without that, delivered markers acked just after the restart about 9 s late.** |
| rate limits | No fail-open. Heartbeat puts fail (16 per replica) and the shares freeze. Steady load stays flat, and a shift during the outage under-admits until the reconnect (above). The watch was recreated on reconnect, so the echo watchdog never had to fire (`watch_restarts 0`). **Run 1, without the echo rules, gave every replica a share of 1.0 for 5 s after the restart (+45 %).** |
| caches | Invalidations sent while disconnected are lost (31 commits). Staleness stays bounded by the TTL (max 1.8 s with a 2 s TTL), and the cache is flushed on reconnect. |

Today, by contrast (from the code): the rate limiters fail open. The PAT and identity lookups
have no error handler, so they 5xx. User-revocation checks fail open, and kelta-auth cannot
start.

Not tested: an edge starting while NATS is down, a NATS cluster (R3) or a leader change,
network latency between hosts, more than 4 edge replicas, and a soak longer than 5 minutes.

---

## What the edge and identity slice specs must decide

**Identity (sessions, revocation writes)**

1. **NATS version.** On 2.10, use one bucket per idle class, as measured here. On 2.11+, use one
   bucket with per-key TTL, which also tells watchers about expiry. Latency is the same. Pin the
   server version either way: on 2.10 the TTL header is ignored silently.
2. **Session layout.** Signed-in key `u.<tenant>.<user>.<sid>`, anonymous key `a.<sid>`, and a
   cookie that holds only the sid. Sign-in writes a new key (no fixation). Decide what the
   session may hold (authorization request, MFA and federation state, OIDC `sid`) and set a size
   cap below the NATS `max_payload`.
3. **Touch policy.** Each touch is a write (0.24 ms). Throttle it, for example to once per 1/10 of
   the idle TTL. On a CAS conflict, re-read and retry once (ghost writes happen).
4. **Keep listing off hot paths.** "Sessions of user X" creates a consumer per call (55 ms p50
   and about 600/s under contention). Use it only for deactivation and sign-out-everywhere.
5. **Replication.** Sessions and revocations need R3 in production. This spike ran R1 only, so
   measure the latency at R3.
6. **Revocation contract.** Writes go through the outbox (spike j). Keys are `pat.<sha256>` and
   `user.<tenant>.<user>` with `revoked_at`, plus the `iat ≤ revoked_at` rule. The bucket
   `max_age` must be at least the access-token lifetime (1 h) and at least the edge's PAT
   positive-cache TTL. 2 h covers both.
7. **Dead state from today.** The connected-app `revoked_token:` write is never read. Either
   enforce it (a jti in the same view) or drop it. Drop `kelta:auth:sso:` (never read).
8. **Single-use stores.** Keep the bot-challenge replay claim, which fails closed: use KV
   `create` in a bucket whose `max_age` is the challenge TTL. For the OAuth credential state,
   choose between KV with a delete on the expected revision and a signed, stateless state.

**Edge (rate limits, caches, revocation view)**

9. **Burst.** Use GCRA with `rate = budget / window`. Choose the burst. A whole window (today's
   semantics) lets a tenant spend 5 minutes of budget in one second, and a split limiter strands
   part of it at idle replicas (-6.7 % in the burst test). The recommendation is a burst of
   seconds (10 s here).
10. **Headers.** `Retry-After` is the real GCRA wait. `X-RateLimit-Remaining` covers only this
    replica's slice, so specify that it is approximate.
11. **Split parameters.** Sync every 1 s, member TTL 3 s, EWMA α 0.3, ε 5 %, with capacity
    conservation and the echo-based partition rules. Accept the costs: a crash means about 2 s at
    -23 %, and a join about 1 s at +10 %.
12. **Key cardinality.** Every heartbeat carries every active key. Per-user and per-IP keys can
    make it large. Options: sync only keys above a demand threshold and give the others 1/N;
    evict idle limiters (TTI); and cap the heartbeat size. Never tested at scale.
13. **Small slices.** At N replicas, a 5.78/s tenant gets about 2/N requests per second per replica.
    It stayed within -3.5 % at N=3. At N ≥ 10, consider consistent routing per tenant or a
    minimum share.
14. **Readiness.** Decide whether an edge serves before its revocation view has synced (0.58 s
    for 100 000 markers) and what it does if NATS is down at start. Decide how long the edge may
    stay disconnected before PAT requests outside the positive cache fail closed.
15. **Caches.** Use `moka` read-through with invalidations on `kn.inval.<cache>.<key>` from the
    outbox, a flush on every reconnect, and a TTL backstop. The identity cache needs a
    `users`-change invalidation; today it has none, so entries are up to 5 min stale.
16. **Metering.** Move `api-calls-daily` and `pat-usage` to in-process counters, batched to
    Postgres. The AI monthly token quota uses Postgres only. That also removes today's
    under-count after a Redis restart.

---

## Files

- `crates/kn-edge-state/src/`: `sessions.rs`, `revocation.rs`, `cache.rs`, `conn.rs`, `error.rs`,
  `stats.rs`, and `ratelimit/{policy,limiter,cluster,mod}.rs`. 14 unit tests, including today's
  budget formulas, user-before-tenant, exempt CIDRs, no lockout, capacity conservation and
  `Retry-After`.
- `crates/kn-spike-h/src/main.rs`: the harness subcommands (benches, listeners, edge replicas,
  reports).
- `run-suite.sh` runs everything (~15 min; select phases with `KN_PHASES`).
  `scripts/up.sh` and `scripts/down.sh` start and remove the NATS container. `scripts/report.sh`
  rebuilds the rate-limit tables from the raw logs. `scripts/gen-plans.py` writes `plans/*.json`.
- `results/`: `ratelimit.md`, `verdicts.txt`, `sessions.md`, `revocation.md`, `cache.md`,
  `outage.md`, `probe.txt`, `tests.txt`, `summary.txt` and `run.log`.

Toolchain: Rust 1.99.1 (`rust-toolchain.toml`), edition 2024, `unsafe_code = "forbid"`,
async-nats 0.51, governor 0.10.4 and moka 0.12.16. Images: `nats:2.10-alpine` (2.10.29) and
`nats:2.11-alpine` (2.11.17), pinned by digest in `scripts/up.sh` and `run-suite.sh`.
