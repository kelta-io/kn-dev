//! The generic metadata framework of spec p1/03: the validator, the write pipeline, metadata
//! history, provenance and the core package loader. Every system collection, kernel or package,
//! goes through the same code; nothing here names a collection except the kernel's own tables.

pub mod actor;
pub mod checks;
pub mod error;
pub mod guards;
pub mod history;
pub mod hooks;
pub mod loader;
pub mod messages;
pub mod natural_key;
pub mod pipeline;
pub mod provenance;
pub mod store;
pub mod validate;

#[cfg(test)]
mod testing;

pub use actor::Actor;
pub use error::{FieldError, WriteError};
pub use hooks::{HookContext, Hooks, HooksBuilder};
pub use pipeline::{Pipeline, Request, Written};
pub use store::{Record, Tx};
