//! Plan and apply (spec p2/31): one engine compares a config tree (spec p2/20) with a tenant's
//! live configuration, lists what would change in dependency order, and applies that list in one
//! transaction through the same pipeline as the UI.
//!
//! - [`tree`]: accepting a sealed or authored tree, before and after admission (R1–R6).
//! - [`resolve`]: an item's desired form by attribute class (R12).
//! - [`plan`]: the comparison, the step order, consent flags and the digests (R10–R28).
//! - [`run`]: the steps through the pipeline and the convergence pass (R33, R37).
//!
//! This crate holds no HTTP and no authorization: `core-authz`'s `config_plan` is the coordinator
//! that admits a caller, takes the locks in the universal order and calls these.

pub mod bundle;
pub mod digest;
pub mod plan;
pub mod resolve;
pub mod run;
#[cfg(test)]
mod testing;
pub mod tree;

pub use plan::{Action, Plan, PlanError, Step, compute};
pub use tree::{Desired, Mode, Received, TreeLimits};
