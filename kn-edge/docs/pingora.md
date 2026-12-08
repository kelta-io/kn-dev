# Pingora: the fork, its patches and the fallback

Spec p1/10 → Pingora (spike i). Pingora is an adapter only (M10): every decision lives in
`kn-edge-core`, which has no Pingora dependency. A Pingora change replaces `crates/kn-edge`,
nothing else.

## The fork

| | |
|---|---|
| Repository | [`kelta-io/pingora`](https://github.com/kelta-io/pingora) |
| Tag | `0.9.0-kn.4` (base: Pingora `0.9.0`) |
| Fork PRs | kelta-io/pingora#1 (patches (a)–(d), tags `0.9.0-kn.1`, `0.9.0-kn.2`), kelta-io/pingora#2 (patch (e), tag `0.9.0-kn.3`), kelta-io/pingora#3 (patch (f), tag `0.9.0-kn.4`) |
| Crates | `pingora-core`, `-proxy`, `-http`, `-error` `0.9`, default features off, no TLS (Traefik terminates TLS) |

Every Pingora crate in the tree comes from the fork through `[patch.crates-io]` in the
workspace root. `[patch]` applies only in a workspace root, so kn-dev's `kn` carries the same
table. CI's `Pingora fork` job fails unless `cargo tree -i pingora-core` shows the fork's
source. The same job fails if `kn-edge-core` depends on any Pingora crate. There is no tokio
cap: patch (a) carries the tokio 1.54 fix.

## Patches

| | File | Change | Upstream | Test |
|---|---|---|---|---|
| (a) | `pingora-core/src/protocols/l4/stream.rs` | `BufStream` read capacity `1`, not `0`: tokio 1.54 panics on every accepted connection with `0` (M1) | cloudflare/pingora#1059, cloudflare/pingora#1060 | `smoke::proxies_one_request` |
| (b) | `pingora-core/src/protocols/http/v1/common.rs` | `MAX_HEADER_SIZE` 65536, so a head over 64 KiB is refused before buffering | — | `proxy_it::head_over_64_kib_is_refused_before_buffering` |
| (c) | `pingora-core/src/protocols/http/v1/server.rs` | refuses `Content-Length` with `Transfer-Encoding`, any `Transfer-Encoding` other than one final `chunked`, and a bare LF in the head (`InvalidHTTPHeader` → `400`). Pingora's head rewrite otherwise hides them from the edge's framing check | — | `proxy_it::smuggling_corpus` |
| (d) | `pingora-core/Cargo.toml` | `flate2` on its pure-Rust `rust_backend` instead of `zlib-ng`: no cmake and no C build at compile time, which suits the static musl build (fork PR kelta-io/pingora#1, second commit; tag `0.9.0-kn.2`) | — | CI's `ci / Rust` job builds without cmake |
| (e) | `pingora-proxy/src/proxy_trait.rs`, `pingora-proxy/src/lib.rs`; `pingora-core/src/protocols/http/server.rs`, `v1/server.rs`, `subrequest/server.rs` | `ProxyHttp::early_error_response(session, status, error)`: `handle_new_request` calls it instead of writing Pingora's bare `400` (a head it cannot read or validate: a malformed line, the 64 KiB cap, the framing check of (c), several `Host` headers, userinfo, an absolute-form authority that differs from `Host`) or `405` (`CONNECT`). The default writes the old response. `ServerSession::req_header_opt()` returns the header when one was parsed, without panicking. The adapter answers `Edge::early_reply` (fork PR kelta-io/pingora#2; tag `0.9.0-kn.3`) | — | fork: `pingora-proxy` `tests::early_error_response_*`; kn-edge: `proxy_it::early_refusals_are_edge_errors`, `connect_is_405_with_the_envelope_and_closes`, `head_over_64_kib_is_refused_before_buffering`, `smuggling_corpus` |
| (f) | `pingora-proxy/src/proxy_h1.rs` (`proxy_handle_upstream`) | the WebSocket upgrade race (M2): the upstream half of the duplex loop could read the `101` before it consumed the request's own end of body, `HttpTask::Body(None, true)`; `send_body_to1` then set `request_done`, and because `was_upgraded()` was already true the loop also set `response_done` (`:331` in 0.9.0) and returned with the tunnel live, so the downstream half saw the pipe closed (`:611`) and the connection was reset. After an upgrade a pre-upgrade `Body` task is still written but no longer ends the request side: only `UpgradedBody(_, true)` or a closed pipe ends it (fork PR kelta-io/pingora#3; tag `0.9.0-kn.4`) | to file (draft below) | fork: `pingora-proxy` `proxy_h1::tests::pre_upgrade_end_of_body_after_101_keeps_the_tunnel_open` (fails without the change); kn-edge: `proxy_it::ws_burst_2000_no_resets` |

Every patch's test runs on every CI run (`crates/kn-edge/tests/`).

## Patch policy

- Every patch lives in the fork, tagged `0.9.0-kn.<n>` per patched release. Each patch gets an
  upstream PR or issue. The fork is dropped once upstream releases every patch.
- A Pingora bump rebases the fork onto the new release. It merges only with
  `proxy_it::smuggling_corpus` and `smoke::proxies_one_request` green.
- `deny.toml` ignores five advisories in the fork's tree. Each needs a fork tag to clear.
  - zstd and zstd-safe (RUSTSEC-2026-0391, -0398, -0403): through `pingora-cache`, which the
    edge never enables.
  - `derivative` (RUSTSEC-2024-0388): build time only.
  - `unsafe-libyaml` (RUSTSEC-2024-0449): kn-edge never loads a Pingora YAML file.

  Remove each ignore with the bump that clears it.

## Risks (spike i)

| # | Risk | Mitigation |
|---|---|---|
| M1 | tokio 1.54 panics in `pingora-core` 0.9.0 | patch (a); the real server runs on every CI run (`smoke::proxies_one_request`) |
| M2 | WebSocket upgrade race | patch (f); only `ws` routes allow an upgrade, every other route denies it; `proxy_it::ws_burst_2000_no_resets` opens 2,000 sockets in one burst through the real listener on every CI run and fails on any reset (burst result below) |
| M3 | no PROXY on plaintext listeners | the adapter's own accept loop reads PROXY on the raw socket (`proxy_protocol.rs`, `ppp`): trust decided before any read, a header timeout (`proxy_protocol::tests::*`, `proxy_it::proxy_listener_forwards_the_public_scheme`) |
| M4 | kubelet probes cannot send PROXY | the health listener (`smoke::proxies_one_request`) |
| M5 | client disconnects logged at ERROR | `suppress_error_log` once the edge counted the error in `kn_edge_downstream_closed_total` or `kn_edge_downstream_timeout_total` (`proxy_it::client_disconnect_logs_no_error`); one residual below |
| M6 | fixed shutdown timing | no Pingora `Server` runs: the adapter's accept loop is a kn-service `Intake`, so kn-service's drain delay and deadline drive it (`shutdown_it::*`). `ServerConf`'s grace fields are set to `0` and are inert |
| M7 | h2 upstream needs `Host` before `set_raw_path` | `Host` set before the path; `ws` uses h1 upstream |
| M8 | ~58 KiB per long-lived connection | the connection cap; the allocator is each binary's choice (Q13) |
| M9 | CPU grows with threads | `KN_EDGE_THREADS` |
| M10 | pre-1.0 API churn | Pingora only in the adapter |

## How the adapter uses Pingora

- `pingora_proxy::http_proxy(&Arc<ServerConf>, EdgeProxy)` builds the `HttpProxy`; the adapter
  calls `HttpServerApp::process_new_http` itself for each request of a connection, and
  `http_cleanup` when it stops. No `Server`, no `Service`, no listener of Pingora's.
- `ServerConf` in code: `threads = 1` (the upstream pool size is
  `upstream_keepalive_pool_size × threads`), `upstream_keepalive_pool_size =
  KN_EDGE_UPSTREAM_POOL_MAX`, `max_retries = 2` (the first attempt and one retry).
- Per request: `ServerSession::new_http1`, `set_keepalive(Some(0))` (Pingora's header read is
  unbounded; the adapter's head deadline bounds it), `set_read_timeout` = body-read idle,
  `set_write_timeout` = write idle, and the connection's peer and PROXY source as the connection
  user context (`on_connection_reuse`).
- Early refusals (patch (e)): `EdgeProxy::early_error_response` turns what Pingora refused
  before any other hook into an `Edge::early_reply` (spec p1/10 → Responses → Edge errors):
  - `CONNECT`: `405` `METHOD_NOT_ALLOWED`, no `Allow`.
  - A head over the 64 KiB cap: `431` `REQUEST_HEADERS_TOO_LARGE` with the
    `edge.request.max-header-bytes` limit. Pingora reports it as one more `InvalidHTTPHeader`,
    so the adapter tells it apart by Pingora's message (`"Request header larger than …"`);
    `proxy_it::head_over_64_kib_is_refused_before_buffering` fails if a bump changes it.
  - Any other head: `400`, in the pipeline's order. A parsed head that fails a framing rule is
    `BAD_REQUEST`; one whose target is not origin-form (an absolute-form authority that differs
    from `Host`) is `INVALID_PATH`; the rest (no parsed head, several `Host` headers, …) is
    `BAD_REQUEST`.

  Each answer carries the `api` profile, `X-Request-Id` and `Connection: close`, never `Server`,
  and the connection closes. `Content-Type` is `application/vnd.api+json` on an API path or with no parsed
  head, else it follows the parsed head's `Accept` (spec p2/40 A24); `meta.path` is
  its target without the query, or empty when no head was parsed. A malformed or oversized head
  is a `request.refused` security event.
- Upstream: `HttpPeer` on a resolved address (async DNS, cached 10 s), the plan's timeouts,
  `HttpUpstreamRequestPolicy::deny_upgrades()` on every non-`ws` route, the pooled connection's
  idle timeout from `edge.upstream.idle-timeout-ms`.
- `ws` routes (kn-dev spec p2/02 E8): the peer's policy is `HttpUpstreamRequestPolicy::standard()`,
  so Pingora tunnels after core's `101`. The upstream read timeout is the route's idle timeout
  (`edge.upstream.ws-idle-timeout-ms`), and `request_filter` sets the same on the downstream
  session, so each direction ends after that long without a byte. `response_filter` leaves a
  `101`'s headers alone but removes its `Kn-*` ones and adds `X-Request-Id`.

## Residuals

Behaviours of Pingora 0.9 the adapter cannot change without a fork patch. None is a security
gap; each is a candidate patch.

| | Behaviour | Where | Effect | Candidate patch |
|---|---|---|---|---|
| R1 | A client that closes after sending part of its request head is logged at `ERROR` ("Fail to proxy … while reading request headers") before any hook runs | `pingora-proxy/src/lib.rs` `handle_new_request` | log noise only (M5 covers every disconnect after the head) | log at `debug`, or hand the error to a hook |
| R2 | After an upstream body write fails (write timeout), Pingora still waits for an early upstream response ("send error, draining read buf") | `pingora-proxy/src/proxy_h1.rs` | the `504` comes when the response timeout passes too, not at the write timeout (`proxy_it::write_timeout_is_504`) | end the request on `WriteTimedout` before the response started |
| R4 | Pingora percent-encodes a raw control byte in the request target before the edge sees it (`a\x01b` arrives as `a%01b`) | `pingora-http` | path hygiene still refuses it (`400` `INVALID_PATH`), but the error's `meta.path` shows the encoded form | refuse instead of encoding |

| R5 | On a `ws` route the wait for core's handshake response is bounded by the route's idle timeout (1 h), not by `edge.upstream.read-timeout-ms`: Pingora applies one upstream read timeout to the whole request | `pingora-proxy/src/proxy_h1.rs` (`proxy_1to1` sets `client_session.read_timeout` once) | a core replica that accepts the connection and never answers holds the client until the idle timeout; core answers handshakes at once, and its readiness takes a stuck replica out of the pool | a separate head timeout for upgrade requests |

R3 is closed: `CONNECT` and the heads Pingora refused with its own bare `400` and `Server:
Pingora` reach the adapter through patch (e) (`0.9.0-kn.3`) and get the edge's envelope (below).

## Fallback (axum + hyper, 1–2 weeks)

Switch the adapter when any of these holds:

- the M2 burst test still shows resets with the patch, and the first `ws` route is due;
- a Pingora security release breaks the smoke test, and no pin or patch restores it within one
  sprint;
- Pingora cannot run under kn-service's shutdown token (M6);
- a Pingora security advisory has no fixed release, and the fork cannot carry a fix within 14
  days;
- a tokio advisory is fixed only in a tokio release Pingora cannot run on, and the fork cannot
  restore it within 14 days.

Record the decision here. Because of M10, the switch replaces only the adapter.

## The M2 burst (kn-dev spec p2/02 E8)

`proxy_it::ws_burst_2000_no_resets` opens 2,000 WebSocket handshakes at once through the real
listener (4 worker threads) to a stub core that answers `101` and echoes, then sends one message
on each tunnel at once and one after 700 ms (the spike's resets came within ~600 ms of opening),
and fails on any reset, early close or wrong echo.

| Pingora | Runs | Sockets that failed |
|---|---|---|
| `0.9.0-kn.3` (no patch (f)) | 3 | 1 of 6,000 (`echo 1: UnexpectedEof`: the tunnel closed after the `101`) |
| `0.9.0-kn.4` (patch (f)) | 10 locally, plus every CI run | 0 of 20,000 |

So the fallback trigger (resets with the patch while the first `ws` route is due) does not hold.

## Upstream issue (to file)

Not filed yet: post it to cloudflare/pingora with a repro (kn-dev [`spikes/i-pingora-edge`](https://github.com/kelta-io/kn-dev/tree/50de55f98e807901284f59a1371b0b34274abd72/spikes/i-pingora-edge)'s
`bare-pingora`, or the fork's unit test).

> **Title:** HTTP/1 proxy: an upgraded (WebSocket) connection is closed when the 101 is read
> before the request's end-of-body task
>
> **Version:** 0.9.0 (and `main` at the time of writing: the code is unchanged).
>
> **What happens.** Under a burst of WebSocket connections through `HttpProxy`, 0.05–0.45 % of the
> tunnels (2–9 of 2,000) are reset within ~600 ms of opening ("Connection reset without closing
> handshake"). It never happens direct to the origin, also with h2c off and with the first
> message delayed. With debug logs, each drop lines up with `waiting for permit … "try_reserve()
> body pipe for upstream" … Closed), upstream closed true` (`proxy_h1.rs:611`): the upstream half
> of the duplex loop has already returned.
>
> **Why.** In `proxy_handle_upstream` (`pingora-proxy/src/proxy_h1.rs`) the `select!` can read the
> `101` (`read_response_task`) before it consumes the request's own end of body,
> `HttpTask::Body(None, true)`, from the pipe. When the `Body(None, true)` is consumed after the
> `101`, `send_body_to1` returns `true`, so `request_done` is set, and because
> `client_session.was_upgraded()` is already true the loop also sets `response_done` (`:331`,
> "An upgraded request is terminated when either side is done") and exits while the tunnel is
> live. The downstream half then finds the task pipe closed and the connection ends.
>
> **Fix.** After an upgrade, a `Body` task (the request as it was before the upgrade) must not end
> the request side; only `UpgradedBody(_, true)` (or a closed pipe) should. For example:
>
> ```rust
> let pre_upgrade_body =
>     client_session.was_upgraded() && matches!(body, Some(HttpTask::Body(..)));
> match send_body_to1(client_session, body).await {
>     Ok(send_done) => {
>         if pre_upgrade_body {
>             continue;
>         }
>         request_done = send_done;
>         …
> ```
>
> A unit test that forces the order (the `101` first, then `Body(None, true)`, then upgraded
> bytes) fails before the change and passes after it; a 2,000-connection burst then shows no
> reset in 20,000 connections.

## Decisions

- 2026-11-02 (kn-dev spec p2/02): Pingora stays. Patch (f) removes the M2 resets (burst above),
  so the axum + hyper fallback is not taken.
