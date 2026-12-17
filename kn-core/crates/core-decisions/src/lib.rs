//! Decision tables (kn-dev spec p10/05 R17-R25, R33): rows of conditions to outputs with a hit
//! policy. The evaluator is pure: a table is a function of its inputs and its definition, with no
//! clock, no database read and no randomness, so every pod gives the same answer. Each row's
//! `when` is a formula compiled by `core-formula` with the table's inputs as its schema and a
//! pure capability set (no `TODAY`, `NOW`, `LOOKUP`, `DECIDE`, `CONVERT`, `FXRATE`, `PRIORVALUE`).

mod definition;
mod evaluate;
mod tests_embedded;

pub use definition::{Definition, HitPolicy, Input, IoType, Limits, NoMatch, Output, Problem, Row, Table, TestCase};
pub use evaluate::{EvalError, Outcome, RowHit};
pub use tests_embedded::{TestFailure, run_tests};

#[cfg(test)]
mod tests;
