//! Vendor connectors, the pure part (kn-dev spec p10/16). No database, no HTTP: kn-core supplies
//! the adapters ([`call::Store`], [`call::Sender`]) and the routes.
//!
//! - [`status`] (R18): the request's states and the forward-only moves.
//! - [`errors`] (R16): the error names and their static `cause`.
//! - [`retry`] (R14): the policy, the backoff with jitter and `Retry-After`.
//! - [`record`] (R17): the allowlisted exchange, its classification check and truncation.
//! - [`idempotency`] (R12): the key, the input hash and the replay decision.
//! - [`double`] (R35): the test double's data.
//! - [`inbound`] (R22, R23): the pointers, the status map, the match decision.
//! - [`limits`] (R31, R33): the windows and the vendor's pause.
//! - [`config`] (R1, R2, R13, R14, R17): the connector item and its save checks.
//! - [`call`] (R11): the call function in its order.
//! - [`metrics`] (R41), [`scan`] (R39).

pub mod call;
pub mod config;
pub mod double;
pub mod errors;
pub mod idempotency;
pub mod inbound;
pub mod limits;
pub mod metrics;
pub mod record;
pub mod retry;
pub mod scan;
pub mod status;
