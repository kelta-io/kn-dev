//! Immutable, lazy field-data seam shared by native snapshots and the browser adapter.
use std::borrow::Cow;

use serde_json::{Map, Value as Json};

use crate::engine::Diagnostic;
use crate::limits::Budget;

/// Read-only remaining capacity for checking conversions before allocation.
#[derive(Clone, Copy)]
pub struct ReadBudget<'a> {
    budget: &'a Budget,
}

impl<'a> ReadBudget<'a> {
    pub(crate) fn new(budget: &'a Budget) -> Self {
        Self { budget }
    }

    /// Reject a conversion that exceeds the remaining VM/data work capacity.
    pub fn check_work(self, count: usize) -> Result<(), Diagnostic> {
        if count > self.budget.remaining_steps() as usize {
            return Err(limit());
        }
        Ok(())
    }

    /// Enforce the portable hard bound on opaque JSON traversal before cloning nested data.
    pub fn check_depth(self, depth: usize) -> Result<(), Diagnostic> {
        if depth > 512 {
            return Err(limit());
        }
        Ok(())
    }

    /// Reject a conversion that exceeds remaining generated/intermediate bytes.
    pub fn check_output(self, count: usize) -> Result<(), Diagnostic> {
        if count > self.budget.remaining_output() as usize {
            return Err(limit());
        }
        Ok(())
    }
}

fn limit() -> Diagnostic {
    Diagnostic {
        code: "LIMIT".into(),
        message: "Formula resource limit exceeded".into(),
        position: None,
    }
}

/// One immutable record snapshot, read only when an instruction needs a field.
/// Implementations must not perform DB/RPC lookups or invoke source accessors. This is a
/// field-data seam, not a language function or extension registration interface.
pub trait FieldValues {
    /// Return an own data value, or None for a missing own property. Check the supplied
    /// capacity before conversion/cloning. Reader failures are redacted by the engine.
    fn read<'a>(&'a self, name: &str, budget: ReadBudget<'_>) -> Result<Option<Cow<'a, Json>>, Diagnostic>;
}

impl FieldValues for Map<String, Json> {
    fn read<'a>(&'a self, name: &str, _budget: ReadBudget<'_>) -> Result<Option<Cow<'a, Json>>, Diagnostic> {
        Ok(self.get(name).map(Cow::Borrowed))
    }
}
