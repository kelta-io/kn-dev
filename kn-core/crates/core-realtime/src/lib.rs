//! The realtime socket (spec p2/02 → Core): `GET /{slug}/ws/realtime` behind the edge, with the
//! subprotocol `kn.realtime.v1`.
//!
//! - [`protocol`]: the messages, their codes and texts, the close codes.
//! - [`registry`]: the replica's sockets, the connection limits and the routing index.
//! - [`check`]: the per-event check of a subscription's read scope, in memory.
//! - [`socket`]: the send queue (a full queue becomes one `resync`), liveness, the message rate.
//! - [`Realtime`]: the handshake, each socket's task, the record-event consumer (one ordered
//!   broadcast consumer on `KELTA_RECORDS` per replica), the scope recompute (only in the
//!   `ConfigChanged` and `kn.inval.principal` handlers, rule 3), expiry and revocation (`4001`),
//!   shutdown (`1012`) and the metrics.
//!
//! Every authorization decision is the record API's: a subscribe runs
//! [`core_api::read_decisions`], the list path's read decision, and the per-event check
//! evaluates its read scope (spec p2/02 → Every read path).

pub mod check;
pub mod protocol;
pub mod registry;
pub mod settings;
pub mod socket;
pub mod watches;

mod consumer;
mod hub;
mod metrics;

pub use hub::{PROBE_SPAN, Parts, ROUTE_PATH, Realtime, manifest_input};
pub use registry::{Limits, Refused};
