# Pingora: the fork, its patches and the fallback

Spec p1/10 → Pingora (spike i). Pingora is an adapter only (M10): every decision lives in
`kn-edge-core`, which has no Pingora dependency. A Pingora change replaces `crates/kn-edge`,
nothing else.

## The fork

| | |
|---|---|
| Repository | [`kelta-io/pingora`](https://github.com/kelta-io/pingora) |
| Tag | `0.9.0-kn.2` (base: Pingora `0.9.0`) |
| Fork PR | kelta-io/pingora#1 |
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

The adapter tests (`proxy_it::*`, `smoke::*`) come with the adapter.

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
| M2 | WebSocket upgrade race | no `ws` route in Phase 1; the table refuses `kind` `ws`; every other route denies upgrades |
| M3 | no PROXY on plaintext listeners | the PROXY wrapper in the adapter, trust decided before the peek, a header timeout |
| M4 | kubelet probes cannot send PROXY | the health listener |
| M5 | client disconnects logged at ERROR | suppressed and counted in `kn_edge_downstream_closed_total` |
| M6 | fixed shutdown timing | `grace_period_seconds` = drain delay; `graceful_shutdown_timeout_seconds` = deadline − drain delay |
| M7 | h2 upstream needs `Host` before `set_raw_path` | `Host` set before the path; `ws` uses h1 upstream |
| M8 | ~58 KiB per long-lived connection | the connection cap; the allocator is each binary's choice (Q13) |
| M9 | CPU grows with threads | `KN_EDGE_THREADS` |
| M10 | pre-1.0 API churn | Pingora only in the adapter |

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

## Decisions

None recorded yet.
