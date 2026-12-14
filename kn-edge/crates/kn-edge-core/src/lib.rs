//! kn-edge-core: the edge's whole request pipeline, without Pingora (spec p1/10, M10).
//!
//! Everything the edge decides lives here and is tested without a socket: tenant resolution,
//! route matching and path hygiene, credentials (access tokens, the JWKS cache, the revocation
//! view), the principal cache, the Cedar route check, the `Kn-Assertion` signer, the stripped and
//! set headers, the client address, the response-header profiles, CORS, limits and timeouts, the
//! edge's error envelope, the registries with their config handlers (rule 3), the internal
//! clients, the metric names and the security events. No Pingora type appears in this crate's
//! API or its dependency tree; CI checks `cargo tree -p kn-edge-core -e normal`.
//!
//! # The seam
//!
//! The adapter (the `kn-edge` crate, Pingora) owns sockets, HTTP/1.1 parsing, the PROXY wrapper,
//! the upstream pool and streaming. For each request it builds a [`RequestHead`] and asks
//! [`Edge::decide`]:
//!
//! - [`Decision::Health`]: hand the request to kn-service's health router
//!   (`IntakeContext::health`). Health and info answer before readiness and ahead of the route
//!   table.
//! - [`Decision::Reply`]: write the [`Reply`] (status, headers, body) and close the connection
//!   when [`Reply::close`] is set. Edge errors, `robots.txt`, `405` with `Allow`, CORS preflights.
//! - [`Decision::Forward`]: forward under the [`ForwardPlan`]: the upstream address (the
//!   client's `Host` is kept), the request headers to remove and to set (the assertion,
//!   `X-Request-Id`, `X-Forwarded-*`), the body limit, the connect/read/write/idle timeouts, the
//!   upgrade denial, the retry rule and the response-side edits. After the response, the
//!   adapter calls [`Edge::record_response`].
//!
//! When the upstream answers, [`Edge::on_upstream_response`] says whether to pass the response
//! with the plan's [`ResponseEdits`] or to refuse it (a `101` on a route that denies upgrades is
//! a `502`). Transport failures (refused, reset, timeouts, a chunked body over the limit) become
//! replies through [`Edge::failure_reply`]. A request Pingora refuses before any filter runs (a
//! head it cannot parse or validate, one over its cap, `CONNECT`) is answered with
//! [`Edge::early_reply`], so no answer of the edge is Pingora's bare one. The listener-level settings (connection cap,
//! keep-alive, downstream deadlines, PROXY senders) come from [`Edge::listener_settings`], read
//! for each accepted connection.
//!
//! The registries (route table, tenants, policies, JWKS, principal cache, settings, revocation
//! view) belong to [`Edge`]. They change only in the handlers of [`Edge::dispatcher`] and the
//! principal invalidation consumer, never on the request path (rule 3). [`startup::register`]
//! adds the startup tasks of spec p1/10 (Startup, readiness and shutdown) and the background
//! tasks to a `kn_service::Service`.

pub mod admission;
pub mod assertion;
pub mod audit;
pub mod authz;
pub mod bootstrap;
pub mod cache;
pub mod client_ip;
pub mod clients;
pub mod cors;
pub mod credential;
pub mod errors;
pub mod forward;
pub mod framing;
pub mod guest;
pub mod headers;
pub mod health;
pub mod hosts;
pub mod jwks;
pub mod jwt;
pub mod limits;
pub mod metrics;
pub mod pat;
pub mod pipeline;
pub mod principal;
pub mod registry;
pub mod resource;
pub mod revocation;
pub mod routing;
pub mod settings;
pub mod startup;
pub mod strip;
pub mod tenant;
pub mod tenant_policies;
pub mod tls;
pub mod trace;
pub mod tree_guard;
pub mod upgrade;
pub mod usage;

/// Test fixtures for this crate and the adapter's integration tests (feature `testing`): fakes of
/// core, kn-identity's keys and the settings layers, an access-token issuer, the edge builder and
/// HTTP stubs of core's and kn-identity's internal APIs. Every value is fake; every key is
/// generated at run time.
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use pipeline::{
    Decision, EarlyHead, EarlyRefusal, Edge, EdgeOptions, Failure, ForwardPlan, ListenerSettings, Phase, Reply,
    RequestHead, ResponseEdits, Stamp, UpstreamTimeouts, UpstreamVerdict,
};
