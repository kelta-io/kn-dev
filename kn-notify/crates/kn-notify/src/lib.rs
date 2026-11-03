//! Tenant email delivery (approved kn-dev spec p2/07).
//!
//! Templates are read fresh from Core; queued mail content remains in tenant-scoped storage.
pub mod core_client;
pub mod delivery;
pub mod locale;
pub mod settings;
pub mod smtp;
pub mod store;
pub mod template;

pub mod admission;
pub mod api;
pub mod config;
pub mod email_log;
pub mod metrics;
pub mod migrate;
pub mod queue;
pub mod worker;
