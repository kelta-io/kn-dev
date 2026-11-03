//! Shared native/WASM resource limits.
use serde::{Deserialize, Serialize};

use crate::error::{ErrorKind, FormulaError, Result};

/// Effective tenant formula limits, bounded by the engine's portable hard maximums.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
    /// UTF-8 bytes accepted before tokenization.
    pub max_expression_bytes: u32,
    /// Parenthesis and function-call nesting levels.
    pub max_nesting: u32,
    /// VM instruction and work budget for one evaluation.
    pub max_evaluation_steps: u32,
    /// Generated result/intermediate text bytes for one evaluation.
    pub max_output_bytes: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_expression_bytes: 65_536,
            max_nesting: 512,
            max_evaluation_steps: 1_000_000,
            max_output_bytes: 1_048_576,
        }
    }
}

impl Limits {
    pub(crate) fn validate(self) -> Result<Self> {
        if !(1..=1_048_576).contains(&self.max_expression_bytes)
            || !(1..=512).contains(&self.max_nesting)
            || !(1..=10_000_000).contains(&self.max_evaluation_steps)
            || !(1..=16_777_216).contains(&self.max_output_bytes)
        {
            return Err(exceeded());
        }
        Ok(self)
    }
}

pub(crate) fn exceeded() -> FormulaError {
    FormulaError::new(ErrorKind::Limit, "Formula resource limit exceeded")
}

pub(crate) struct Budget {
    steps: u32,
    output: u32,
}

impl Budget {
    pub(crate) fn new(limits: Limits) -> Result<Self> {
        let limits = limits.validate()?;
        Ok(Self {
            steps: limits.max_evaluation_steps,
            output: limits.max_output_bytes,
        })
    }

    pub(crate) fn remaining_steps(&self) -> u32 {
        self.steps
    }
    pub(crate) fn remaining_output(&self) -> u32 {
        self.output
    }

    pub(crate) fn work(&mut self, count: usize) -> Result<()> {
        let count = u32::try_from(count).map_err(|_| exceeded())?;
        self.steps = self.steps.checked_sub(count).ok_or_else(exceeded)?;
        Ok(())
    }

    pub(crate) fn output(&mut self, count: usize) -> Result<()> {
        let count = u32::try_from(count).map_err(|_| exceeded())?;
        self.output = self.output.checked_sub(count).ok_or_else(exceeded)?;
        Ok(())
    }
}
