//! The shared formula language engine (P2.16), compiled natively and for WASM.
//! Syntax trees and bytecode are private; consumers use opaque compiled handles.

mod ast;
mod builtins;
mod coerce;
mod context;
mod decimal;
mod engine;
mod env;
mod error;
#[cfg(any(test, feature = "conformance"))]
mod evaluator;
mod host;
mod json_number;
mod limits;
mod money;
mod money_fns;
mod parser;
mod program;
mod text;
mod types;
mod value;

#[cfg(any(test, feature = "conformance"))]
pub(crate) use env::Env;
#[cfg(any(test, feature = "conformance"))]
pub(crate) use error::ErrorKind;
#[cfg(any(test, feature = "conformance"))]
pub(crate) use error::{FormulaError, Result};
#[cfg(any(test, feature = "conformance"))]
pub(crate) use evaluator::{FormulaEvaluator, NativeHost};
#[cfg(any(test, feature = "conformance"))]
pub(crate) use program::NoHost;
#[cfg(any(test, feature = "conformance"))]
pub(crate) use value::Value;

#[cfg(test)]
mod test_java_port;
#[cfg(any(test, feature = "conformance"))]
mod test_vectors;
#[cfg(test)]
mod tests;

pub use engine::{
    CheckReport, CompiledFormula, Diagnostic, ENGINE_VERSION, Engine, Environment, EvaluationBudget, PRIOR_PREFIX,
    tzdb_version,
};
pub use host::{
    AsOf, CalendarCall, CalendarFn, Capabilities, DecideCall, DecideCatalog, DecideSignature, FormulaHost, HostAnswer,
    HostRef, LookupCall, LookupCatalog, LookupSignature, RELATED_UNAVAILABLE, Refusal, RelatedCatalog,
};
pub use limits::Limits;
pub use money::{Conversion, ConvertError, RateError, RateMatch, RateRow, convert_amount, resolve_rate};
pub use parser::position_of;
pub use types::{FieldSchema, FieldType, ValueType};

#[cfg(any(test, feature = "conformance"))]
fn builtin_names() -> Vec<&'static str> {
    // The frozen reference vectors name the 21 functions of the two references; the money
    // functions (spec p10/03) have their own vectors.
    builtins::ALL.iter().take(21).map(|builtin| builtin.name()).collect()
}

#[cfg(any(test, feature = "conformance"))]
fn evaluate_json(
    evaluator: &FormulaEvaluator,
    expression: &str,
    fields: &serde_json::Map<String, serde_json::Value>,
    env: &Env,
    host: &dyn program::Host,
) -> Result<serde_json::Value> {
    evaluator
        .evaluate(expression, fields, env, host)
        .map(|value| value.to_json())
}

/// Run the fixed, embedded language diagnostics in independent engine/cache state.
/// This accepts no expressions, ASTs, functions or user handles and returns bounded results.
#[cfg(feature = "conformance")]
pub fn conformance_self_test() -> ConformanceReport {
    test_vectors::self_test()
}

#[cfg(feature = "conformance")]
pub use test_vectors::{ConformanceFile, ConformanceReport};

pub use context::{FieldValues, ReadBudget};
