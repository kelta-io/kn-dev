//! The Pingora adapter of the edge (spec p1/10 → Pingora, M10).
//!
//! Every decision lives in [`kn_edge_core`]: this crate turns a Pingora session into a
//! [`kn_edge_core::RequestHead`], asks [`kn_edge_core::Edge::decide`], and carries out the
//! [`kn_edge_core::Decision`] it gets (a reply, a forward or the health hand-off). It owns the
//! listeners, the PROXY wrapper, the downstream deadlines and the upstream pool, and nothing
//! else. Pingora types never leave this crate.
//!
//! This is the skeleton the adapter is built on; the crate compiles against the fork
//! (`kelta-io/pingora`, tag `0.9.0-kn.2`, `docs/pingora.md`).
