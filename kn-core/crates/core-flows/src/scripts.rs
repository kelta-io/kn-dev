//! The scripts of a flow (kn-dev spec p8/42): where `script.run` tasks write their JavaScript, and
//! R4's size. Pure: compiling a script is kn-core's, in its sandbox.

use serde_json::{Value, json};

use crate::{Problem, each_task, parameters};

/// The script step's `flow-tools` key.
pub const KEY: &str = "script.run";
/// `wasm.script.max-source-bytes`.
pub const MAX_SOURCE_BYTES: &str = "wasm.script.max-source-bytes";

/// Every script a definition writes, at any depth, with the pointer of its `source`.
pub fn sources(definition: &Value) -> Vec<(String, String)> {
    let mut found = Vec::new();
    each_task(definition, &mut |at, tool, state| {
        if tool == KEY
            && let Some(source) = state.pointer("/parameters/source").and_then(Value::as_str)
        {
            found.push((format!("{at}/parameters/source"), source.to_owned()));
        }
    });
    found
}

/// A problem of the script at `pointer` (`FLOW_PARAMETERS_INVALID`, `meta.constraint`
/// `constraint`).
pub fn problem(pointer: &str, constraint: &str, message: impl Into<String>) -> Problem {
    parameters::problem(pointer, constraint, message)
}

/// R4: a script longer than `limit` bytes of UTF-8.
pub fn too_long(pointer: &str, source: &str, limit: u64) -> Option<Problem> {
    (source.len() as u64 > limit).then(|| {
        let mut problem = problem(
            pointer,
            "maxBytes",
            format!("The script is {} bytes; the limit is {limit}", source.len()),
        );
        problem.meta.insert("limit".into(), json!(limit));
        problem.meta.insert("setting".into(), json!(MAX_SOURCE_BYTES));
        problem
    })
}
