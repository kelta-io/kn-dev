//! The test edge: a test-only proxy that stands in for slice p1/10's edge in the Kelta Next
//! test stack (spec p1/09a §6). It is never deployed and never listed in `distribution.yaml`.
//!
//! It does the identity part of the slice 10 handoff (spec p1/09a → What other slices get →
//! Slice 10) and the API part a black-box suite needs:
//!
//! - routes `{issuer path}/{slug}/…` to kn-identity with the issuer path removed, RFC 8414's
//!   `/.well-known/oauth-authorization-server{issuer path}/{slug}` to kn-identity's
//!   `/{slug}/.well-known/oauth-authorization-server`, and `/{slug}/api/…` to kn-core unchanged
//!   ([`route`]); every other path, `/internal/**` first, answers `404` and is never forwarded;
//! - resolves the slug from core's `GET /internal/tenants`; an unknown or not routable slug
//!   answers `404` before any upstream call ([`tenants`]);
//! - removes client identity, forwarding and hop-by-hop headers ([`strip`]);
//! - verifies kn-identity's access tokens on `POST {issuer path}/{slug}/claim-links` and on core
//!   requests that carry `Authorization` ([`bearer`], keys from [`jwks`]);
//! - signs a fresh `Kn-Assertion` per forwarded request ([`assertion`]).
//!
//! It does not do PATs, revocation, principals, route checks, CORS or rate limits: slice 10's
//! edge does. See `README.md`.

pub mod app;
pub mod assertion;
pub mod bearer;
pub mod config;
pub mod errors;
pub mod jwks;
pub mod route;
pub mod strip;
pub mod tenants;
pub mod upstream;
