//! The shared formula language engine (P2.16), compiled natively and for WASM.
//! Syntax trees and bytecode are private; consumers use opaque compiled handles.

mod ast;
mod builtins;
mod coerce;
mod decimal;
mod engine;
mod env;
mod error;
#[cfg(test)]
mod evaluator;
mod limits;
mod parser;
mod program;
mod text;
mod types;
mod value;

#[cfg(test)]
pub(crate) use env::Env;
#[cfg(test)]
pub(crate) use error::ErrorKind;
#[cfg(test)]
pub(crate) use error::{FormulaError, Result};
#[cfg(test)]
pub(crate) use evaluator::{FormulaEvaluator, NativeHost};
#[cfg(test)]
pub(crate) use program::NoHost;
#[cfg(test)]
pub(crate) use value::Value;

#[cfg(test)]
mod test_java_port;
#[cfg(test)]
mod test_vectors;

pub use engine::{CheckReport, CompiledFormula, Diagnostic, ENGINE_VERSION, Engine, Environment, tzdb_version};
pub use limits::Limits;
pub use types::{FieldSchema, FieldType, ValueType};

#[cfg(test)]
fn builtin_names() -> Vec<&'static str> {
    builtins::ALL.iter().map(|builtin| builtin.name()).collect()
}

#[cfg(test)]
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
