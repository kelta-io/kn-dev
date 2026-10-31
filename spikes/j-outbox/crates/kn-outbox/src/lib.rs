//! Spike (j): transactional outbox relayed to NATS JetStream, plus a job queue on the same
//! `FOR UPDATE SKIP LOCKED` mechanism (`kn_db::queue`).

pub mod envelope;
pub mod error;
pub mod jobs;
pub mod outbox;
pub mod relay;
pub mod schema;
pub mod streams;

pub use error::{Error, Result};
