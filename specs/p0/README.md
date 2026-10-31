# Phase 0 — Foundations + oracle

Steps and gate: `ROADMAP.md` → Phases → Phase 0.

## Spikes

Each spike is a time-boxed experiment in `kn-dev/spikes/<letter>-<slug>/` (its own cargo
workspace, pinned `rust-toolchain.toml`). It ends with a `RESULT.md`: pass/fail against the
criterion below, the measured numbers, and the decision (keep the design, or switch to the
fallback). A "no" changes the design before Phase 1 starts.

| # | Spike | Pass criterion | Fallback | Result |
|---|---|---|---|---|
| a | dynamic SQL + `TenantTx` RLS | RLS suite green, no sentinel path | — (blocking) | ✅ PASS — 47 checks direct + PgBouncer tx mode; binding +38 µs p50; forces explicit `tenant_id` predicate, fail-closed platform role, per-tx `statement_timeout` ([RESULT](../../spikes/a-tenant-tx/RESULT.md)) |
| b | Cedar replaces Cerbos | same allow/deny as the `CerbosGeneratedPolicyIT` goldens + prod profiles; CEL rules translate or run in the post-check; partial evaluation yields a SQL predicate for owner scope + sharing | Cerbos sidecar behind the same `core-authz` trait | 🟡 synthetic half PASS — 49,176/49,430 rows agree with a real Cerbos 0.40 PDP, all 254 diffs explained (mostly reference bugs); 96/96 goldens; 38/50 CEL shapes → Cedar, 8 via `cel` post-check; partial eval → SQL matched 18/18 list queries; 53 µs p50 vs 4.5 ms local Cerbos; prod-profile half pending a prod clone ([RESULT](../../spikes/b-cedar/RESULT.md)) |
| c | wasmtime + javy | every prod script gives the same output as GraalVM; p99 cold start < 5 ms | `rquickjs` in-process | 🟡 synthetic half PARTIAL — all 38 repo scripts give today's outcome (33 exact, 5 syntax errors same class); corpus 533: 452 exact, 20 wording, 3 memory-cap wording, 58 explained (34 deliberate, 19 `Intl`, 4 missing QuickJS features, 1 promise timing); cold start p99 0.28–0.79 ms vs GraalVM 4.3 ms; limits stop cleanly; gap = no `Intl` in QuickJS; prod half (does any script use `Intl`/locales?) pending a prod clone ([RESULT](../../spikes/c-wasm-scripts/RESULT.md)) |
| d | formula WASM | passes the `@kelta/formula` vectors and the server evaluator's tests | — (blocking) | ✅ PASS — one crate, native + WASM: TS 230/230, Java 136/136 (+37 ported tests), 91 probes; TS and Java differ in 23 behaviors (table + choices); WASM 518 KB gz full / 245 KB bare; 18 decisions for the `core-formula` spec ([RESULT](../../spikes/d-formula/RESULT.md)) |
| e | OIDC provider skeleton | OIDF basic + config profiles pass | extend timebox (Rust stays) | ✅ PASS — local OIDF suite 5.3.4: basic plan 30 PASSED / 0 WARNING / 0 FAILURE / 1 SKIPPED / 4 REVIEW (all 4 pages checked correct), config plan 1/1; 3 modules need dynamic registration (not offered today); RS256 via `aws-lc-rs`, byte-identical to today's Nimbus signer and accepted by Spring `NimbusJwtDecoder`; `rsa` ruled out (RUSTSEC-2023-0071) and `openidconnect` pulls it in; ES256 not the default (verify 2.6× slower at the edge); 13 decisions for 09a ([RESULT](../../spikes/e-oidc-skeleton/RESULT.md)) |
| f | `samael` SP | SP- and IdP-initiated SSO + SLO against Keycloak | SAML lands last | — |
| g | compatibility | decrypt today's AES-GCM ciphertexts; verify `{bcrypt}` hashes | — (blocking) | ✅ PASS — 53 formats inventoried, 47 vector-checked (rest: no crypto, dropped at cutover, or SAML → f); open: `rsa` RUSTSEC-2023-0071 for OIDC RS256 ([RESULT](../../spikes/g-crypto-compat/RESULT.md)) |
| h | drop Redis | NATS KV sessions + revocation watch; GCRA + KV sync within ±10 % across 3 replicas | Valkey | ✅ PASS — 3 replicas at 70/20/10 load: every 1-min window −3.5 % to +0.5 % of budget across 9 scenarios / 48 windows (joins, graceful leave, `kill -9`, 15 s NATS outage); revocation fan-out p99 0.44 ms, cold edge loads 100k markers in 0.58 s; sessions read 0.19 ms p50; no acknowledged session lost, limiter never fails open; run 1 found 3 bugs (watch stall after NATS restart, full budget per replica during the stall, burst moved on share change), all fixed; NATS 2.10 ignores per-key TTL (bucket per idle class; 2.11 works); 16 spec decisions ([RESULT](../../spikes/h-no-redis/RESULT.md)) |
| i | Pingora edge | WebSocket + SSE pass-through, PROXY protocol, graceful reload under load | axum + hyper proxy | ✅ PASS with 3 conditions — Pingora 0.9.0: WS + SSE pass-through, PROXY v1/v2 (own 288-line wrapper), 2 in-place upgrades with 0/115,200 failed requests; +0.59 ms p50 / 126 µs CPU per request; conditions: pin tokio `=1.53.0` (1.54 panics on accept), fix a 0.05–0.45 % WebSocket reset under connect bursts (Pingora upgrade race), terminate `/ws/realtime` in a separate axum listener; 17 spec decisions ([RESULT](../../spikes/i-pingora-edge/RESULT.md)) |
| j | outbox | 1k writes/s, relay lag p99 < 100 ms, no lost event under `kill -9` | — (blocking) | — |
| k | `pg_search` | beats `tsvector` relevance on a prod-clone sample, RLS holds, CNPG image builds | `tsvector` | — |
| l | ids | cost of `varchar(36)` → `uuid` on a prod clone | keep `varchar(36)` | — |

Spikes that need production data (parts of b, c, k, l) run their synthetic half first; the
production half needs a restored prod clone and waits for Craig.
