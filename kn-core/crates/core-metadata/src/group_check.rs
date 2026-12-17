//! Group checks (kn-dev spec p10/02 R22): an invariant over the records one request wrote, run once
//! after the last write and before the commit, in the request's transaction. A balanced ledger
//! group (spec p10/04) is the first user. A check is data-free mechanism, registered explicitly in
//! `main()` (CLAUDE.md rule 6) beside the pipeline's other commit-time check
//! ([`crate::Pipeline::check_security_commit`]); no module registers one (spec p10/02 Q6).
//!
//! The atomic route and the flow tool `record.transaction` hand the checks the whole group once;
//! a single-record write hands them one entry, so a check is never skipped on the single route.
//! A check that refuses fails the whole request: the caller rolls the transaction back.

use std::sync::Arc;

use futures::future::BoxFuture;
use kn_db::TenantTx;

use crate::error::WriteError;

/// What a request did to one record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// A record was created.
    Add,
    /// A record was updated.
    Update,
    /// A record was deleted.
    Remove,
}

/// One record a request wrote, in the order the writes ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    /// The index of the operation that wrote it (`0` for a single-record write).
    pub operation: usize,
    /// The record's collection.
    pub collection: String,
    /// The record's id.
    pub id: String,
    /// What was done.
    pub change: Change,
}

/// A check's refusal: the error the request answers, at an operation's pointer when it names one.
#[derive(Debug)]
pub struct Refusal {
    /// The error, as a write's own would be.
    pub error: Box<WriteError>,
    /// The operation the refusal is about; `None` for the group as a whole.
    pub operation: Option<usize>,
}

impl Refusal {
    /// A refusal of the whole group.
    pub fn group(error: WriteError) -> Self {
        Self {
            error: Box::new(error),
            operation: None,
        }
    }

    /// A refusal that names the operation `index`.
    pub fn at(index: usize, error: WriteError) -> Self {
        Self {
            error: Box::new(error),
            operation: Some(index),
        }
    }
}

/// One invariant over a request's writes.
pub trait GroupCheck: Send + Sync + 'static {
    /// The check's name, for logs.
    fn name(&self) -> &'static str;

    /// Judges the group in the request's transaction `tx`, which holds every write of the request.
    /// Reads only: the check writes nothing.
    fn check<'a>(&'a self, tx: &'a mut TenantTx<'_>, touched: &'a [Touched]) -> BoxFuture<'a, Result<(), Refusal>>;
}

/// The registered checks, in a fixed order.
#[derive(Clone, Default)]
pub struct GroupChecks {
    checks: Arc<[Arc<dyn GroupCheck>]>,
}

impl std::fmt::Debug for GroupChecks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.checks.iter().map(|c| c.name())).finish()
    }
}

impl GroupChecks {
    /// The checks `checks`, run in this order. None is the default and this slice's wiring.
    pub fn new(checks: Vec<Arc<dyn GroupCheck>>) -> Self {
        Self { checks: checks.into() }
    }

    /// Whether no check is registered.
    pub fn is_empty(&self) -> bool {
        self.checks.is_empty()
    }

    /// The names of the registered checks, in order.
    pub fn names(&self) -> Vec<&'static str> {
        self.checks.iter().map(|check| check.name()).collect()
    }

    /// Runs every check once over `touched`, in order, stopping at the first refusal.
    ///
    /// # Errors
    /// The first check's refusal.
    pub async fn run(&self, tx: &mut TenantTx<'_>, touched: &[Touched]) -> Result<(), Refusal> {
        if touched.is_empty() {
            return Ok(());
        }
        for check in self.checks.iter() {
            check.check(tx, touched).await?;
        }
        Ok(())
    }
}
