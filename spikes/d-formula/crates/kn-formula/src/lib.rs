//! `kn-formula` — the Kelta formula language, one implementation for the server (native) and
//! the browser (WASM, see `kn-formula-wasm`).
//!
//! Pipeline: [`parser::parse`] (text → arena [`Ast`]) → [`Program::compile`] (resolve functions,
//! check arities, emit stack-machine code with lazy `IF`/`AND`/`OR`/`BLANKVALUE`/`&&`/`||`) →
//! [`Program::run`] (no recursion). [`FormulaEvaluator`] adds the bounded compile cache.
//!
//! Semantics follow the Java and TS references except where they disagreed or were broken;
//! every such case is a numbered decision (D-xx) in `RESULT.md` and a marked vector.

pub mod ast;
pub mod builtins;
pub mod coerce;
pub mod env;
pub mod error;
pub mod evaluator;
pub mod parser;
pub mod program;
pub mod value;

pub use ast::{Ast, BinOp, Node, UnOp};
pub use env::Env;
pub use error::{ErrorKind, FormulaError, Result};
pub use evaluator::{FormulaEvaluator, NativeHost};
pub use program::{Host, NoHost, Program};
pub use value::{Fields, NoFields, Value};

/// Names of the built-in functions, in reference order.
pub fn builtin_names() -> Vec<&'static str> {
    builtins::ALL.iter().map(|b| b.name()).collect()
}

/// JSON in, JSON out — what the WASM boundary and the vector runner use.
pub fn evaluate_json(
    ev: &FormulaEvaluator,
    expression: &str,
    fields: &serde_json::Map<String, serde_json::Value>,
    env: &Env,
    host: &dyn Host,
) -> Result<serde_json::Value> {
    ev.evaluate(expression, fields, env, host)
        .map(|v| v.to_json())
}
