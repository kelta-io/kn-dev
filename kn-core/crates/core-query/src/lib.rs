//! The record query engine (spec p1/08): the list grammar, its SQL over the definition, the
//! pagination, `GET` by id or display field, the write paths over the spec p1/03 pipeline, the
//! cascade of a delete and the mapping of database errors. `core-api` renders its answers.
//! A caller's [`ReadScope`] narrows every read; [`eval`] evaluates its conditions in memory
//! (spec p2/02). [`include`] reads compound documents' related records and [`aggregate`] counts
//! and measures groups (spec p2/03).

pub mod aggregate;
pub mod cascade;
pub mod constraint;
pub mod cursor;
pub mod engine;
pub mod error;
pub mod eval;
pub mod get;
pub mod grammar;
pub mod hierarchy;
pub mod include;
pub mod metrics;
pub mod operator;
pub mod pagination;
pub mod report;
pub mod running;
pub mod scope;
pub mod sql;

#[cfg(test)]
mod testing;

pub use engine::{
    Ahead, CollectionSnapshotSource, Definition, DeleteOptions, DiffTarget, Engine, Fresh, HistoryRecord, Listed,
    MetadataSnapshot, Resolved, VersionPage, etag, served,
};
pub use error::{EngineError, QueryError};
pub use grammar::{Condition, ListQuery, QueryField, Reach, SortKey, Typed};
pub use operator::Operator;
pub use pagination::{Page, PageLimits};
pub use scope::ReadScope;
