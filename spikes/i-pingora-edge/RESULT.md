# Spike (i): Pingora as the `kn-edge` proxy

**Verdict: PASS with three conditions.** Pingora 0.9.0 meets the pass criterion "WebSocket +
SSE pass-through, PROXY protocol, graceful reload under load". The axum + hyper fallback is not
triggered. `kn-edge` can be built on Pingora if its slice spec takes on these three conditions:

1. **Pin tokio.** Pingora 0.9.0 panics on every accepted connection with tokio 1.54 (§5.1).
   The spike pins `tokio = "=1.53.0"`.
2. **Fix the WebSocket reset.** Under a connect burst, 0.05–0.45 % of proxied WebSocket
   connections are reset in their first ~600 ms. The same thing happens with a bare Pingora
   proxy that has no filters. It never happens direct to the upstream. The cause is likely a
   race in Pingora's HTTP/1 upgrade loop (§5.2). It must be fixed upstream, or patched
   locally, before `kn-edge` ships.
3. **Terminate realtime WebSockets outside the Pingora proxy path.** Pingora proxies; it does
   not terminate WebSockets. The reference gateway terminates `/ws/realtime` (presence and the
   record bridge) itself, so `kn-edge` needs a second, in-process axum listener for that, or
   a separate service (§7).

| Criterion item | Result | Evidence |
|---|---|---|
| WebSocket pass-through (upgrade, both directions, close, server push) | **PASS**, with the reset defect (condition 2) | `tests/streaming.rs`; 2,000 concurrent connections in `bench.sh` |
| SSE pass-through without buffering | **PASS** | edge adds 1.6 ms TTFB and 115 µs per event at p50; no event held > 0.6 ms |
| PROXY protocol v1/v2, trusted vs untrusted source | **PASS** (our own wrapper; Pingora has no plaintext hook, §5.3) | `tests/proxy_protocol.rs` |
| Graceful reload under load | **PASS** for short requests; long-lived connections are cut once per reload and all reconnect | §3: 0 failed of 115,200 requests across two upgrades |
| HTTP/1.1 and HTTP/2 (h2c) to clients; h1 and h2c upstreams | **PASS** | 50 concurrent streams on one h2 connection, both upstream protocols |
| Upstream timeouts enforced | **PASS** | read timeout 500 ms gives 504 in 0.5 s; connect timeout 300 ms gives 504 in 309 ms |
| Large bodies streamed | **PASS** | 3 × 96 MiB through the edge; peak RSS grew 2 MiB |
| Raw path and query byte-for-byte | **PASS** | brackets, `%2F`, `%00`, `%25252C`, `+` all reach the upstream unchanged |
| Route table hot swap without restart | **PASS** | swap observed after 117 ms (100 ms poll); in-flight request keeps its old route; bad table rejected |

Stack: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`. Pingora 0.9.0 (`proxy` feature),
tokio 1.53.0 (pinned), axum 0.8.9, hyper 1, `jsonwebtoken` 11.1.0 (`rust_crypto`), `ppp` 2.3.0,
`arc-swap`. All 23 tests pass and clippy is clean.

All numbers come from one shared host (load average 4.5–6 during the runs). The load generator,
the upstreams and the edge ran on that host together. The CPU-per-request numbers are reliable.
The absolute latencies include host scheduling noise; re-measure them on a quiet node (§8).

## Re-run

```bash
cd spikes/i-pingora-edge
export CARGO_BUILD_JOBS=6
~/.cargo/bin/cargo test --workspace            # 23 tests, ~15 s after the build
~/.cargo/bin/cargo build --release --workspace
bash scripts/bench.sh                          # ~90 s, writes out/bench.json
bash scripts/reload.sh upgrade                 # 30 s each; writes out/reload-<mode>.json
bash scripts/reload.sh restart
bash scripts/reload.sh baseline
```

Everything binds 127.0.0.1 on random free ports. The tests use 127.0.0.2 as the untrusted
source address.

## 1. What was built

```
crates/kn-edge-spike   the edge (lib + bin), plus `mint` (JWT minting) and `bare-pingora`
                       (Pingora with no filters, the baseline)
crates/upstreams       axum test upstreams: echo, slow, SSE, upload/download, WS echo and
                       broadcast, and a raw HTTP/1 recorder that returns the request head verbatim
crates/loadgen         `spike-i-load` (HTTP/1 + WS + SSE load, JSON report) and `bare-hyper`
                       (a plain hyper reverse proxy, the fallback baseline)
scripts/               bench.sh, reload.sh, lib.sh
```

The edge is 1,681 lines (lib + main), plus 47 lines for the two helper binaries. The tests are
1,002 lines.

**Filter chain.** `request_filter` runs the reference gateway's order:

1. Strip the 16 identity headers (the reference strip list).
2. Resolve the client IP.
3. Serve root endpoints (`/`, `/robots.txt`).
4. Custom domain: `Host` → tenant slug.
5. Slug: taken from the first path segment, on raw bytes. Reserved segments are excluded.
6. Tenant resolution: the URL wins; otherwise an `X-Tenant-ID` / `X-Tenant-Slug` claim, which
   the JWT must confirm. `X-Tenant-*` is always stripped.
7. Rate limit: stub (spike h).
8. Route lookup: 404 `route_not_found`.
9. JWT on `required` routes: 401 with a code.
10. Route authorization: Cedar stub (spike b).
11. Header transform: in `upstream_request_filter`.

Errors use the JSON:API envelope. The JWT verifier takes a `kid` to choose the key, and the
`alg` must match the key. This stops HS/ES confusion (tested). It checks `exp` with 30 s leeway
and the tenant claim, and refuses refresh tokens. PATs (`klt_`) return a stub error until
spike (h) settles revocation.

**Configuration.** There is one typed bootstrap config (`KN_EDGE_CONFIG`, JSON). The edge
refuses to start if it is invalid. Tenants, domains and routes are in a separate route table.
The table is held in an `ArcSwap` and replaced only by `RouteStore::on_config_changed`. That
mirrors the config-broadcast rule: a file poll stands in for the NATS feed. A bad table is
rejected and the old one keeps serving.

**Per route:**
- upstream address;
- protocol (h1 or h2c);
- auth (`required` or `public`);
- kind (`http`, `sse` or `ws`);
- connect, read and write timeouts.

Kind sets the idle defaults: SSE 300 s, WS 3,600 s. Every upstream call has a timeout.

## 2. Criterion results

### 2.1 WebSocket pass-through: PASS (with defect)

`websocket_bidirectional_through_proxy` checks these, through the slug path:
- the 101 upgrade;
- 10 text messages and one 1 MiB binary message echoed;
- the close handshake propagates;
- a broadcast from one client reaches another client through the proxy.

Round-trip time over 100 round trips (debug build):

| Path | RTT p50 | RTT p99 |
|---|---|---|
| direct | 120 µs | 146 µs |
| through the edge | 326–400 µs | 434 µs |

Under load (release): 2,000 concurrent WebSocket clients, each sending one message per second,
plus 500 SSE readers and 2,000 req/s. WS RTT was 320 µs p50 and 4,419 µs p99. 1 connection of
2,001 was reset (§5.2).

### 2.2 SSE without buffering: PASS

The test sends 40 events, 50 ms apart. For each event it records arrival time minus the
upstream's send stamp (same clock):

| | TTFB | per-event p50 | per-event max |
|---|---|---|---|
| direct | 1.46 ms | 121 µs | 283 µs |
| through the edge | 3.10 ms | 236 µs | 548 µs |

No event was batched. The tests also cover:
- an authenticated AI-chat style stream (`required` route, kind `sse`);
- SSE over an h2 downstream stream, with the first event in < 100 ms.

The load runs held 500 SSE streams for 15 s (bench) and 200 for 30 s (reload baseline) with no
SSE drop.

### 2.3 PROXY protocol: PASS

Pingora runs its PROXY hook (`PreTlsProcess`) only on TLS endpoints. For plaintext from
Traefik, the spike wraps the HTTP app in its own `ServerApp` (`EdgeApp`). That wrapper:
1. reads the header with exact framing (`ppp` parses it);
2. sets the client address on the stream's socket digest;
3. hands the stream to Pingora's HTTP app, looping for keep-alive reuse.

Tested, from a trusted source (127.0.0.1):
- v1: the client IP becomes the PROXY source.
- v2 IPv6: the address holds across 3 keep-alive requests.
- When the PROXY source is itself a trusted proxy, the `X-Forwarded-For` walk applies.
- v2 LOCAL (proxy health check) keeps the socket peer.
- A missing header, a malformed header, or a silent peer are each refused. The silent peer is
  closed after `proxy_header_timeout_ms`.
- h2c after a v2 header works.

From an untrusted source (127.0.0.2):
- With policy `direct`, a PROXY header is refused before any byte reaches the upstream.
- A plain request is served with client IP = socket peer, and `X-Forwarded-For` is ignored.
- Policy `refuse` closes every untrusted connection.

### 2.4 Other items: PASS

- **HTTP/2:** 50 concurrent streams on one h2c connection, to both an h1 route and an h2c
  route. Each upstream saw the expected protocol and the injected headers.
- **Timeouts:**
  - `/api/slow` has a 500 ms read timeout. Against a 3 s upstream it returns 504
    `upstream_timeout` inside the asserted 0.45–1.5 s window. A request under the limit passes.
  - A black-holed TEST-NET upstream with a 300 ms connect timeout returns 504 in 309 ms.
  - A closed port returns 502 `upstream_unavailable` at once.
- **Large bodies:** 2 × 96 MiB uploads (2.7 s, debug) and one 96 MiB download (2.2 s). Every
  byte was verified by FNV hash. Edge peak RSS went from 17,408 to 19,456 KiB.
- **Raw request target:** five cases reach a raw HTTP/1 recorder byte-for-byte, including
  `filter[name][eq]=a%20b`, `a%2Fb/c%2F%2Fd`, `%5B…%5D=%E2%82%AC`, `%25252C&b=%00` and `q=a+b%2Bc`.
  The slug is stripped from the raw bytes; the path is never decoded and re-encoded.

## 3. Graceful reload under load

Load per run, 30 s:
- 4,000 req/s of short GETs on 32 workers. Half reuse keep-alive connections; half open a new
  connection per request.
- Every 300th request takes 1.5 s, so some are in flight across each reload.
- 200 WebSocket clients, each echoing every 250 ms.
- 200 SSE readers, one event per 200 ms.

The edge config was: 4 threads, `grace_period_seconds: 5`, `graceful_shutdown_timeout_seconds: 3`.
The client retries a request once if a reused keep-alive connection was closed under it
(counted as "stale").

Modes:
- **upgrade:** Pingora graceful upgrade, twice (at 7.5 s and 18 s). Start the new process with
  `-u`; it takes the listening sockets over `upgrade_sock`; then send SIGQUIT to the old one.
- **restart:** SIGTERM the old process, then start a new process once the port is free.
- **baseline:** the same load with no reload.

| | baseline | upgrade (2×) | restart |
|---|---|---|---|
| short requests OK | 114,816 | 114,816 | 114,592 |
| 1.5 s requests OK | 384 | 384 | 384 |
| failed requests | 0 | **0** (an earlier run: 1) | 0 |
| connect errors | 0 | **0** | **224** |
| stale keep-alive, retried OK | 0 | 15 (earlier run: 13) | 0 |
| HTTP p50 / p99 | 819 / 2,209 µs | 684 / 2,051 µs | 817 / 2,367 µs |
| WS opened / dropped | 200 / 0 | 602 / 402 | 401 / 201 |
| WS message timeouts | 0 | 0 | 0 |
| SSE opened / dropped | 200 / 0 | 600 / 400 | 400 / 200 |
| SSE events | 29,720 | 29,852 | 29,829 |
| old process exits after signal | — | 10.07 s, 10.06 s | 5.09 s |

What the upgrade timeline shows (`out/reload-upgrade-conns.tsv` gives per-process connection
counts every 0.5 s):

1. **0–5 s after SIGQUIT:** both processes accept on the shared socket. Pingora's
   `CLOSE_TIMEOUT` is 5 s and is hardcoded. New connections go to either process.
2. **At +5 s:** the old process stops accepting and closes its idle keep-alive connections.
   7–8 clients per upgrade had just sent a request on such a connection. Each was retried on a
   new connection and succeeded. The one failed request in the earlier run fell in the same
   window. **A client or Traefik retry on a stale keep-alive connection is required.**
3. **+5 s to +10 s:** the old process holds only long-lived connections: 400 (200 WS +
   200 SSE). It sleeps `grace_period_seconds`.
4. **At +10 s:** the old process exits and cuts all 400. Every client reconnected to the new
   process within about 1 s.

The 402 WS drops are 2 × 200 at the exits plus 2 early resets from §5.2.

Restart differs from upgrade in two ways:
- SIGTERM closes the listener at once. The 80 ms until the new process bound cost 224 connect
  errors.
- The old process then drains for the grace period and exits. Its keep-alive clients moved
  over with 0 stale retries, so Pingora appears to stop keep-alive reuse on SIGTERM.

Conclusions:
- In-place upgrade with fd transfer gives zero failed short requests and zero connect errors.
- No reload keeps an established WebSocket or SSE connection; no proxy can hand one to another
  process. Long-lived connections end when the old process exits. The only choice is when
  that happens (grace period) and whether the client is told first (§7).

## 4. Performance

Setup: release build; the edge on 4 threads; 32 keep-alive connections; 5,000 req/s for 10 s
unless noted.

| Case | p50 | p99 | edge CPU / req | edge cores |
|---|---|---|---|---|
| direct to upstream | 174 µs | 303 µs | — | — |
| edge, public route | 766 µs | 1,114 µs | 126 µs | 0.62 |
| edge, HS256 JWT | 1,026 µs | 1,489 µs | 167 µs | 0.82 |
| edge, ES256 JWT | 3,243 µs | 4,323 µs | 426 µs | 2.08 |
| edge, new TCP connection per request (2,000 req/s) | 410 µs | 973 µs | 211 µs | 0.41 |
| direct, max throughput (64 conns) | 275 µs | 512 µs | — | 210,990 req/s |
| edge, max throughput (64 conns) | 1,369 µs | 2,215 µs | 81 µs | 3.76 → 46,376 req/s |

- **Added latency** on this host: +0.59 ms p50 and +0.81 ms p99 at 5,000 req/s. The edge
  spends only 126 µs of CPU per request, so most of the added time is wake-up and scheduling
  on a loaded host.
- **CPU baseline.** The comparison below used the same load at 5,000 req/s, for 5 s, with no
  filters:

  | Proxy | 1 thread | 2 threads | 4 threads | 8 threads |
  |---|---|---|---|---|
  | bare Pingora | 64–70 µs | 82–86 µs | 97–103 µs | 119–133 µs |
  | bare hyper | 49 µs | — | 65 µs | — |

  - Pingora costs 1.3–1.6× hyper at the same thread count.
  - More threads cost more CPU per request at a fixed rate.
  - Work stealing on or off makes no consistent difference.
  - The `kn-edge` filters add about 25 µs per request over bare Pingora.
- **JWT.** HS256 adds 41 µs per request. ES256 adds about 300 µs per request with the pure-Rust
  `p256` backend (`rust_crypto`). The reference signs RS256 (`RSAKey` in
  `AuthorizationServerConfig`); RS256 was not measured.
- **Memory:**
  - Idle RSS is 7.4 MiB with 12 threads.
  - Holding 2,000 WS + 500 SSE connections plus 2,000 req/s, peak RSS was 160 MiB. That is
    **about 58 KiB per long-lived proxied connection** (downstream and upstream sockets).
  - The downstream L4 read buffer barely changes this: 58 KiB at 64 KiB (default) and 16 KiB,
    53 KiB at 4 KiB. Most of the cost is per-session state and the upstream side.
  - RSS stayed at 160 MiB after the connections closed: glibc malloc keeps the pages.
- **Upstream pooling works:** 32 established upstream connections and no TIME_WAIT under
  keep-alive load.

## 5. Pingora maturity findings

1. **tokio 1.54 breaks Pingora 0.9.0 at runtime (blocker without a pin).**
   - tokio 1.54 asserts that `BufReader::with_capacity` gets a capacity > 0.
   - `pingora-core` 0.9.0 builds `BufStream::with_capacity(0, 0, ..)` for every L4 stream
     (`protocols/l4/stream.rs:549`).
   - So every accepted connection panics with "capacity must be greater than zero".
   - `pingora-core` depends on `tokio = "1"`, so a plain `cargo update` pulls in the break.
     It compiles cleanly and fails only when traffic arrives.
2. **WebSocket reset race (must fix).**
   - Symptom: 0.05–0.45 % of WebSocket connections (2–9 of 2,000) close with "Connection reset
     without closing handshake" within ~600 ms of opening, during a connect burst.
   - It happens through `bare-pingora` too, with h2c off, and when the first message is
     delayed. It never happens direct to the upstream.
   - Three 2,000-connection runs at debug log level had 23 drops. The log has exactly 23
     lines `waiting for permit
     Err(… "try_reserve() body pipe for upstream" … Closed), upstream closed true`
     (`proxy_h1.rs:611`). The one drop traced by client port lines up with its line. That line
     means the upstream half of the duplex loop has already returned.
   - Likely cause, from reading the code:
     - The upstream half can read the 101 before it consumes the request's own end-of-body
       task, `HttpTask::Body(None, true)`.
     - `send_body_to1` then sets `request_done`.
     - Because `was_upgraded()` is now true, the loop also sets `response_done`
       (`proxy_h1.rs:331`) and exits while the tunnel is live.
   - Action: report it upstream with the `bare-pingora` repro. The local fix is small: after an
     upgrade, end the loop only on `UpgradedBody(_, true)`. It could be carried as a
     `[patch.crates-io]`.
3. **No PROXY protocol for plaintext listeners.** We wrote it: 288 lines including tests, using
   `ppp`. Pingora's `L4Stream::try_peek` is `read_exact` + rewind, so peeking 12 bytes on a
   silent client blocks. The wrapper peeks only after the trust decision and under
   `proxy_header_timeout_ms`. So an untrusted direct client must send 12 bytes within that
   time (3 s default) or be closed.
4. **Pingora logs client disconnects at ERROR.**
   - When an SSE client disconnects, Pingora logs `Fail to proxy: Downstream ConnectionClosed …
     Prematurely before response body is complete` at ERROR: 200 lines per run here. Override
     `ProxyHttp::suppress_error_log` for downstream-closed errors.
   - The new process in an upgrade logs `No incoming socket transfer` at ERROR while it waits
     for the old one.
5. **Fixed shutdown timing.**
   - `CLOSE_TIMEOUT` (5 s, both processes accept) is a constant.
   - The default `grace_period_seconds` is 300 s. The old process always sleeps the full grace
     period, even when it has no connections left.
   - The accept-side handshake timeout is a hardcoded 60 s (`services/listening.rs:234`).
6. **H2 upstream detail.** On an h2 downstream request there is no `Host` header.
   `RequestHeader::set_raw_path` drops the URI authority, so h2c upstream requests fail with
   "no authority for H2 upstream request". The fix is to set `Host` before rewriting the path.
   There is no RFC 8441 (WebSocket over h2): WebSocket routes are forced to h1 upstream. An
   upgrade on an h2 upstream session is an explicit error in `proxy_h2.rs`.
7. **CPU** is 1.3–1.6× a hand-rolled hyper proxy (§4). It is fine for our traffic; it is not
   free.
8. **API and release cadence.**
   - Pre-1.0: 0.1 → 0.9.0 is 12 releases. Each minor release may break the API.
   - The docs are thin for anything beyond the examples (custom `ServerApp`, socket digests,
     upgrade semantics). Questions were answered by reading the source.
   - The proxy itself is solid. Pooling, timeouts, h2c, streaming and raw paths all worked first
     time.

## 6. Fallback cost (axum + hyper)

`crates/loadgen/src/bin/bare-hyper.rs` is a 45-line hyper reverse proxy. It is about 35 % cheaper
on CPU than Pingora. To reach parity it still needs these:

| Needed in the fallback | Size |
|---|---|
| WebSocket upgrade forwarding (`hyper::upgrade::on` on both sides + bidirectional copy, idle timeouts) | small–medium |
| PROXY protocol | the same 288 lines as now |
| Graceful drain (stop accept, `Connection: close`, drain timer) | small |
| fd-transfer upgrade | large, and needs `unsafe`/`nix` work; only needed for in-place upgrade (unneeded on Kubernetes, §7) |
| Raw-path preservation | small; hyper keeps the target |
| Upstream pooling with per-route connect, read and write timeouts | medium; `hyper-util`'s legacy client has no per-request read timeout |
| h2c upstream, error mapping, keep-alive reuse rules | medium |
| Owning the correctness of all of the above | ongoing |

Estimate: 1–2 weeks to rebuild what Pingora gave for free, plus ongoing upkeep. On Kubernetes
the fallback is viable, because fd-transfer upgrade is not needed. Keep it as the plan B if the
WebSocket race (§5.2) cannot be fixed or patched.

## 7. What the `kn-edge` slice spec must decide

**Topology and trust**
1. **TLS.** The roadmap terminates TLS at Traefik, which sends PROXY to the edge. Keep that,
   or terminate TLS in the edge? If the edge terminates TLS, use Pingora's built-in TLS PROXY
   hook instead of our wrapper.
2. **PROXY per listener.** Make PROXY mandatory on the public listener. Use a separate
   listener without PROXY for health checks and metrics, so kubelet probes work.
3. **Two trust lists.** One list says who may send PROXY headers (Traefik pods). The other says
   which hops are believed in `X-Forwarded-For`. The spike uses one list for both.
4. **Untrusted-peer policy.** Choose `direct` or `refuse`. Recommendation: `refuse` on the
   public listener.

**Reload and long-lived connections**
5. **Reload model.** On Kubernetes the edge is replaced by a rolling update, not upgraded in
   place. So SIGTERM handling matters, and fd transfer does not:
   - flip readiness;
   - wait in `preStop` until endpoints update;
   - then SIGTERM (this avoids the 224 connect errors in §3);
   - drain for the grace period.
   Decide whether fd-transfer upgrade is supported at all.
6. **Grace period vs stream length.** Set the grace period against the longest legitimate AI
   SSE stream, and set `terminationGracePeriodSeconds` to match.
7. **Reconnect contract.** WebSocket and SSE clients must reconnect with jitter and resume:
   - SSE: `Last-Event-ID`.
   - WS: resubscribe.
   Decide whether the upstream or the edge tells clients before the cut (WS close 1012, an SSE
   `retry:` hint). The edge cannot inject a WS frame into a proxied byte stream safely, so that
   job belongs to the upstreams.
8. **Stale keep-alive retry.** Traefik must retry idempotent requests on a closed keep-alive
   connection, or the edge must send `Connection: close` well before it closes connections.

**Routes and timeouts**
9. **Per-route timeouts and idle timeouts** for `http`, `sse` and `ws`, and their defaults.
10. **Route-table feed.** The NATS subject and payload, and the swap semantics. The spike swaps
    atomically and rejects a bad table while keeping the old one.

**Realtime**
11. **Where `/ws/realtime` is terminated.** The reference gateway terminates `/ws/realtime`
    (presence, `RealtimeBridge`, chat fan-out) itself. Choose:
    - a second in-process listener (axum on the same runtime), or
    - a separate realtime service behind a Pingora `ws` route.

**Auth**
12. **JWT algorithm and crypto backend.** The reference signs RS256. Measure RS256 verify cost.
    Consider `aws_lc_rs` and a short-lived verified-token cache. ES256 on `rust_crypto` costs
    300 µs per request.
13. **PAT and revocation** (spike h), **rate limits** (spike h), **Cedar route check**
    (spike b). The filter slots exist.

**Capacity and operations**
14. **Memory budget.** At ~58 KiB per long-lived connection, 10,000 connections need about
    570 MiB. Set:
    - a per-pod connection cap;
    - the allocator (jemalloc or mimalloc, so RSS returns to the OS);
    - `threads` per pod: fewer threads cost less CPU per request.
15. **Dependency guard.** Keep tokio pinned until Pingora fixes §5.1. Add a Renovate rule and
    a smoke test that proxies one request, because a compile-only CI misses the panic.
16. **Pingora upstream issue** for §5.2, and the decision to carry a patch meanwhile.
17. **Error-log policy.** Suppress downstream-closed errors so ERROR stays meaningful.

## 8. Limits of this spike

- One shared host. Absolute latency numbers are noisy; CPU per request and the reload counts are
  not. Re-measure latency on a quiet node before setting SLOs.
- No TLS anywhere. Traefik and its PROXY sender were not in the loop: hand-built v1/v2 headers
  stand in for it.
- The route table is fed by a file poll, not NATS.
- Rate limits, PAT and Cedar are stubs. RS256 was not measured.
- Reload was tested on one host with fd transfer and naive restart. A Kubernetes rolling update
  with readiness and `preStop` was not tested.
