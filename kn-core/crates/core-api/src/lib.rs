//! The record API (spec p1/08): the JSON:API documents ([`jsonapi`]), the error envelope and its
//! wording ([`error`]), the write body ([`body`]), the `ETag` ([`etag`]), and the record routes
//! ([`records`], [`routes`]), generic over the [`records::Gate`] that verifies the caller and
//! runs the access stage (core-authz implements it).

pub mod body;
pub mod error;
pub mod etag;
pub mod jsonapi;
pub mod records;
pub mod routes;

#[cfg(test)]
mod testing;

pub use error::{ApiError, Context};
pub use records::{Gate, Operation, ReadDecision, ReadDecisions, RecordsState, read_decisions};
