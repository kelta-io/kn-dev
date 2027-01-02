//! The engine's `script` interface (kn-dev spec p8/42): the cases it shares with kn-core
//! (`kn-protocol/wit/vectors/script.json`), and what a script cannot do. Build the guests first
//! (`scripts/build-wasm-guests.sh`).

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

use std::sync::LazyLock;

use kn_js_engine_host::sandbox::engine::exports::kn::extension::script::{ScriptError, Thrown};
use kn_js_engine_host::sandbox::{self, Host, Level, Options, Sandbox};
use serde_json::{Value, json};

static ENGINE: LazyLock<Sandbox> =
    LazyLock::new(|| Sandbox::new(&sandbox::artifact("kn-js-engine.wasm").unwrap()).unwrap());

fn compile(source: &str) -> (Result<Vec<u8>, ScriptError>, Host) {
    let mut store = ENGINE.store(Options::default()).unwrap();
    let engine = ENGINE.engine(&mut store).unwrap();
    let answer = engine.kn_extension_script().call_compile(&mut store, source).unwrap();
    (answer, store.into_data())
}

fn run(source: &str, input: &str) -> (Result<String, ScriptError>, Host) {
    let code = match compile(source) {
        (Ok(code), _) => code,
        (Err(error), host) => return (Err(error), host),
    };
    let mut store = ENGINE.store(Options::default()).unwrap();
    let engine = ENGINE.engine(&mut store).unwrap();
    let answer = engine.kn_extension_script().call_run(&mut store, &code, input).unwrap();
    (answer, store.into_data())
}

fn shown(thrown: &Thrown) -> Value {
    let at = thrown.at.as_ref().map(|at| json!([at.line, at.column]));
    json!({"name": thrown.name, "message": thrown.message, "at": at})
}

#[test]
fn vectors() {
    let file: Value = serde_json::from_str(include_str!("../../../kn-extension/wit/vectors/script.json")).unwrap();
    let vectors = file["vectors"].as_array().unwrap();
    assert!(vectors.len() > 25);
    let mut wrong = Vec::new();
    for vector in vectors {
        let (name, expect) = (vector["name"].as_str().unwrap(), &vector["expect"]);
        let (answer, host) = run(vector["source"].as_str().unwrap(), &vector["input"].to_string());
        let found = match &answer {
            Ok(output) => json!({"output": serde_json::from_str::<Value>(output).unwrap()}),
            Err(ScriptError::Syntax(thrown)) => json!({"syntax": shown(thrown)}),
            Err(ScriptError::Exception(thrown)) => json!({"exception": shown(thrown)}),
            Err(ScriptError::NoDefaultExport) => json!({"noDefaultExport": true}),
            Err(ScriptError::InvalidResult(why)) => match expect["invalidResult"].as_str() {
                Some(text) if why.contains(text) => expect.clone(),
                _ => json!({"invalidResult": why}),
            },
        };
        if found != *expect {
            wrong.push(format!("{name}: {found}"));
        }
        if let Some(logs) = vector.get("logs") {
            let found: Vec<Value> = host
                .logs
                .iter()
                .map(|(level, text)| {
                    let level = match level {
                        Level::Debug => "debug",
                        Level::Info => "info",
                        Level::Warn => "warn",
                        Level::Error => "error",
                    };
                    json!([level, text])
                })
                .collect();
            assert_eq!(&json!(found), logs, "{name}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn compile_runs_nothing() {
    let (answer, host) = compile("console.log('ran');\nthrow new Error('ran');\nexport default () => 1;");
    answer.unwrap();
    assert!(host.logs.is_empty());
}

/// Cutting an error's text keeps whole characters, 1000 of them.
#[test]
fn an_errors_text_is_cut() {
    let (answer, _) = run(
        "export default () => {\n  const error = new Error('é'.repeat(5000));\n  error.name = 'N'.repeat(5000);\n  throw error;\n};",
        "null",
    );
    let Err(ScriptError::Exception(thrown)) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(thrown.name, "N".repeat(1000));
    assert_eq!(thrown.message, "é".repeat(1000));
    assert!(thrown.at.is_some());
}

/// A bundle still has `kn`: only `script.run` takes it away, in its own instance.
#[test]
fn a_script_makes_no_read() {
    let (answer, host) = run(
        "export default () => { try { return Object.keys(kn); } catch (error) { return error.name; } };",
        "null",
    );
    assert_eq!(answer.unwrap(), "\"ReferenceError\"");
    assert!(host.reads.is_empty());
}
