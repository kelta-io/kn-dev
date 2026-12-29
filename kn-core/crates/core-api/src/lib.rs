//! The record API (spec p1/08): the JSON:API documents ([`jsonapi`]), the error envelope and its
//! wording ([`error`]), the write body ([`body`]), the `ETag` ([`etag`]), and the record routes
//! ([`records`], [`routes`]), generic over the [`records::Gate`] that verifies the caller and
//! runs the access stage (core-authz implements it); and the shell's manifest document
//! ([`ui_manifest`], spec p2/09a), which core-authz serves.

mod assigned;
pub use assigned::AssigneeAccess;
pub mod atomic;
pub mod body;
pub mod error;
pub mod etag;
pub mod export;
pub mod extension;
pub mod field_gate;
pub mod jsonapi;
pub mod openapi;
pub mod record_meta;
pub mod record_scope;
pub mod records;
mod related;
pub mod routes;
pub mod ui_manifest;

#[cfg(test)]
mod testing;

pub use error::{ApiError, Context};
pub use records::{
    AggregateRead, Gate, Operation, ReadDecision, ReadDecisions, RecordsState, aggregate_read, read_decision_in,
    read_decisions,
};

pub mod formulas;

pub mod calendars;
pub mod decisions;
pub mod formula_checks;
