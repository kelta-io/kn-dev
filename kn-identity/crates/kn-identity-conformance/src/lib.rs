//! Test only: the OpenID Foundation conformance harness of kn-identity (spec p1/09a Q2).
//!
//! kn-identity's CI cannot fetch kn-dev, so it cannot build the all-in-one `kn` binary or the
//! edge. This crate's binary, `kn-identity-conformance`, stands in for both on a throwaway
//! Docker network (`conformance/run.sh`):
//!
//! - `migrate`, `bootstrap` and `client-secret` call the same kn-core and kn-identity-admin code
//!   as `kn migrate`, `kn bootstrap` and `kn identity-client-secret` ([`cli`]);
//! - `seed-clients` writes `identity.clients` straight into core's settings tables, because
//!   kn-core does not install a module's setting definitions yet ([`seed`]; test code only);
//! - `serve` runs kn-core's and kn-identity's services in one process, wired as `kn serve` wires
//!   them, behind [`edge`]: an in-process TLS test edge that signs each forwarded request's
//!   `Kn-Assertion` with a per-process [`kn_service::assertion::testing::TestSigner`]
//!   ([`serve`]).
//!
//! Never deployed: no image is built from it, and nothing but `conformance/run.sh` runs it. See
//! `.claude/docs/conformance.md`.

pub mod cli;
pub mod edge;
pub mod seed;
pub mod serve;

#[cfg(test)]
mod testing;
