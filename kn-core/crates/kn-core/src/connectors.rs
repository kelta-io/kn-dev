//! Vendor connectors in kn-core (kn-dev spec p10/16): the adapters of `core_connectors`' call
//! function. A security path (`.github/security-paths.yaml`).
//!
//! - [`store`]: [`core_connectors::call::Store`] over `TenantTx` (R11, R12, R18, R31, R32, R33):
//!   the claim, the conditional finish, the limits and the vendor's pause, each one short
//!   transaction, with the request events through the outbox (R27).
//! - [`inbound`]: the signed receiver's decision in one `TenantTx` (R22, R23): store the event,
//!   match it by external reference, move the request, keep an orphan.
//!
//! Every statement runs in a `TenantTx`; the labelled root bindings are listed in
//! `core_connectors::scan::ROOT_BINDING_SITES` and in this crate's scan test (R39).

pub mod doors;
pub mod flow_tool;
pub mod inbound;
pub mod jobs;
pub mod oauth2;
pub mod receiver;
pub mod refused;
pub mod registry;
pub mod run_cancel;
pub mod runtime;
pub mod sender;
pub mod store;

/// The event types of R27 (`connector-request.*`), subjects `kelta.event.<tenantId>.connector-request.<kind>` on KELTA_EVENTS.
pub const REQUEST_CREATED: &str = "connector-request.created";
/// Every status change.
pub const REQUEST_UPDATED: &str = "connector-request.updated";
/// A terminal status.
pub const REQUEST_COMPLETED: &str = "connector-request.completed";

/// The queue kind of one attempt of an asynchronous call or one poll (R15).
pub const ATTEMPT_KIND: &str = "connector.attempt";
