//! All four approved spike vector files run against this native engine.
//! WASM conformance is a separate required check of the shipped package.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::ast::Ast;
use crate::coerce::{to_bool, to_number};
use crate::value::decimal_to_json;
use crate::{Env, FormulaError, FormulaEvaluator, NativeHost, NoHost, Value};
use serde_json::{Map, Value as Json, json};

fn vectors_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vectors")
}

/// Typed context markers (`{"$t": "BigDecimal", "v": "10.50"}`) exist for the Java oracle; every
/// JSON-wire engine (TS, WASM, native here) sees what a JSON:API response would carry.
fn wire(v: &Json) -> Json {
    match v {
        Json::Object(o) if o.contains_key("$t") => {
            let t = o["$t"].as_str().unwrap_or("");
            let raw = &o["v"];
            match t {
                "Double" | "Integer" | "Long" | "BigDecimal" => match raw {
                    Json::String(s) => serde_json::from_str::<Json>(s).unwrap_or(Json::Null),
                    other => other.clone(),
                },
                "List" => Json::Array(raw.as_array().cloned().unwrap_or_default().iter().map(wire).collect()),
                "Map" => wire(raw),
                _ => raw.clone(),
            }
        }
        Json::Object(o) => Json::Object(o.iter().map(|(k, v)| (k.clone(), wire(v))).collect()),
        Json::Array(a) => Json::Array(a.iter().map(wire).collect()),
        other => other.clone(),
    }
}

fn ctx_of(c: &Json, key: &str) -> Map<String, Json> {
    match c.get(key).map(wire) {
        Some(Json::Object(o)) => o,
        _ => Map::new(),
    }
}

fn env_of(c: &Json) -> Env {
    let e = c.get("env");
    let now = e
        .and_then(|e| e.get("now"))
        .and_then(Json::as_str)
        .unwrap_or("2026-01-15T12:00:00Z");
    let tz = e.and_then(|e| e.get("tz")).and_then(Json::as_str).unwrap_or("UTC");
    let ts: jiff::Timestamp = now.parse().expect("vector env.now");
    Env::from_millis(ts.as_millisecond(), tz).expect("vector env.tz")
}

fn num_eq(a: &Json, b: &Json) -> bool {
    // Only explicit `approx` expectations use tolerance. Exact value expectations below
    // compare decimal coefficients and scales without a binary floating-point hop.
    let number = |value: &Json| value.as_f64().or_else(|| value.as_str()?.parse::<f64>().ok());
    match (number(a), number(b)) {
        (Some(x), Some(y)) => (x - y).abs() <= 1e-9 * y.abs().max(1.0),
        _ => false,
    }
}

fn deep_eq(actual: &Json, expected: &Json) -> bool {
    match (actual, expected) {
        (Json::Number(actual), Json::Number(expected)) => {
            match (
                crate::value::json_number_to_decimal(actual),
                crate::value::json_number_to_decimal(expected),
            ) {
                (Ok(actual), Ok(expected)) => actual == expected,
                _ => actual == expected,
            }
        }
        (Json::Array(a), Json::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| deep_eq(x, y)),
        (Json::Object(a), Json::Object(b)) => {
            a.len() == b.len() && b.iter().all(|(k, v)| a.get(k).is_some_and(|x| deep_eq(x, v)))
        }
        _ => actual == expected,
    }
}

/// Vitest `toMatchObject`: objects partial, arrays same length.
fn partial_eq(actual: &Json, expected: &Json) -> bool {
    match (actual, expected) {
        (Json::Object(a), Json::Object(b)) => b.iter().all(|(k, v)| a.get(k).is_some_and(|x| partial_eq(x, v))),
        (Json::Array(a), Json::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| partial_eq(x, y)),
        _ => deep_eq(actual, expected),
    }
}

fn type_of(v: &Json) -> &'static str {
    match v {
        Json::Number(_) => "number",
        Json::String(_) => "string",
        Json::Bool(_) => "boolean",
        Json::Null => "null",
        _ => "object",
    }
}

fn check(result: Result<Json, FormulaError>, expect: &Json) -> Result<(), String> {
    let throws = expect.get("throws").and_then(Json::as_bool).unwrap_or(false);
    match result {
        Err(e) => {
            if !throws {
                return Err(format!("unexpected error: {} ({})", e.message, e.kind.as_str()));
            }
            if let Some(gt) = expect.get("positionGt").and_then(Json::as_u64) {
                match e.position {
                    Some(p) if u64::from(p) > gt => {}
                    other => return Err(format!("position {other:?} not > {gt}")),
                }
            }
            Ok(())
        }
        Ok(v) => {
            if throws {
                return Err(format!("expected an error, got {v}"));
            }
            if let Some(x) = expect.get("value")
                && !deep_eq(&v, x)
            {
                return Err(format!("got {v}, expected {x}"));
            }
            if let Some(x) = expect.get("approx")
                && !num_eq(&v, x)
            {
                return Err(format!("got {v}, expected ≈{x}"));
            }
            if let Some(t) = expect.get("type").and_then(Json::as_str)
                && type_of(&v) != t
            {
                return Err(format!("got type {}, expected {t}", type_of(&v)));
            }
            if let Some(p) = expect.get("match").and_then(Json::as_str) {
                let s = v.as_str().unwrap_or_default();
                if !regex::Regex::new(p).unwrap().is_match(s) {
                    return Err(format!("{v} does not match /{p}/"));
                }
            }
            if let Some(x) = expect.get("ast")
                && !deep_eq(&v, x)
            {
                return Err(format!("AST {v} != {x}"));
            }
            if let Some(x) = expect.get("astMatch")
                && !partial_eq(&v, x)
            {
                return Err(format!("AST {v} does not match {x}"));
            }
            if let Some(x) = expect.get("refs") {
                let mut got: Vec<String> = serde_json::from_value(v.clone()).unwrap_or_default();
                if expect.get("sorted").and_then(Json::as_bool).unwrap_or(false) {
                    got.sort();
                }
                if &json!(got) != x {
                    return Err(format!("refs {got:?} != {x}"));
                }
            }
            if let Some(x) = expect.get("names")
                && &v != x
            {
                return Err(format!("names {v} != {x}"));
            }
            Ok(())
        }
    }
}

fn host_with(fns: &[(String, String)]) -> NativeHost {
    let mut host = NativeHost::default();
    for (name, imp) in fns {
        match imp.as_str() {
            "double_first" => host.insert(name, |args: &[Value], _env: &Env| {
                let n = to_number(args.first().unwrap_or(&Value::Null))?;
                Ok(Value::Number(n * rust_decimal::Decimal::from(2)))
            }),
            "const_custom" => host.insert(name, |_args: &[Value], _env: &Env| Ok(Value::text("CUSTOM"))),
            other => panic!("unknown test function impl {other}"),
        }
    }
    host
}

fn fn_list(v: Option<&Json>) -> Vec<(String, String)> {
    v.and_then(Json::as_array)
        .map(|a| {
            a.iter()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_string(),
                        f["impl"].as_str().unwrap().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `expr`, or `exprParts: [[text, count], …]` for generated large expressions.
fn expr_of(c: &Json) -> String {
    if let Some(parts) = c.get("exprParts").and_then(Json::as_array) {
        return parts
            .iter()
            .map(|p| p[0].as_str().unwrap().repeat(p[1].as_u64().unwrap() as usize))
            .collect();
    }
    c.get("expr").and_then(Json::as_str).unwrap_or("").to_string()
}

fn run_session(c: &Json, spec: &Json) -> Result<(), String> {
    let options = spec.get("options").or_else(|| c.get("options"));
    let max = options
        .and_then(|o| o.get("cacheMaxSize"))
        .and_then(Json::as_u64)
        .unwrap_or(1000) as usize;
    let ev = FormulaEvaluator::new(max);
    let mut registered = fn_list(options.and_then(|o| o.get("functions")));
    let construct: Result<(), FormulaError> = registered.iter().try_for_each(|(n, _)| ev.register_function(n, 0));
    if let Some(x) = spec.get("expectConstruct") {
        return check(construct.map(|_| Json::Null), x);
    }
    construct.map_err(|e| format!("construct failed: {}", e.message))?;
    let env = env_of(c);
    for step in spec.get("steps").and_then(Json::as_array).cloned().unwrap_or_default() {
        match step["do"].as_str().unwrap() {
            "evaluate" => {
                let host = host_with(&registered);
                let ctx = ctx_of(&step, "ctx");
                let r = crate::evaluate_json(&ev, step["expr"].as_str().unwrap(), &ctx, &env, &host);
                match step.get("expect") {
                    Some(x) => check(r, x)?,
                    None => {
                        r.map_err(|e| format!("step failed: {}", e.message))?;
                    }
                }
            }
            "cacheSize" => {
                let want = step["expect"].as_u64().unwrap() as usize;
                if ev.cache_size() != want {
                    return Err(format!("cacheSize {} != {want}", ev.cache_size()));
                }
            }
            "evict" => ev.evict(step["expr"].as_str().unwrap()),
            "clearCache" => ev.clear_cache(),
            "register" => {
                let name = step["name"].as_str().unwrap().to_string();
                ev.register_function(&name, 0).map_err(|e| e.message)?;
                registered.push((name, step["impl"].as_str().unwrap().to_string()));
            }
            other => return Err(format!("unknown step {other}")),
        }
    }
    Ok(())
}

// The public boundary executes ordinary evaluation/check/reference vectors. Legacy-only
// AST/cache/host-operation vectors exercise private conformance machinery below.
fn public_result(result: Result<Json, crate::Diagnostic>) -> Result<Json, FormulaError> {
    result.map_err(|diagnostic| {
        let kind = match diagnostic.code.as_str() {
            "SYNTAX" => crate::ErrorKind::Syntax,
            "UNKNOWN_FIELD" => crate::ErrorKind::UnknownField,
            "UNKNOWN_FUNCTION" => crate::ErrorKind::UnknownFunction,
            "ARITY" => crate::ErrorKind::Arity,
            "TYPE" => crate::ErrorKind::Type,
            "DIVISION_BY_ZERO" => crate::ErrorKind::DivisionByZero,
            "OVERFLOW" => crate::ErrorKind::Overflow,
            "INVALID_REGEX" => crate::ErrorKind::InvalidRegex,
            "INVALID_DATE" => crate::ErrorKind::InvalidDate,
            "LIMIT" => crate::ErrorKind::Limit,
            other => panic!("unexpected public diagnostic code {other}"),
        };
        FormulaError {
            kind,
            message: diagnostic.message,
            position: diagnostic.position,
        }
    })
}

fn run_case(c: &Json, expect: &Json, spec: &Json) -> Result<(), String> {
    // Approved spec C5 supersedes exactly this frozen spike midpoint expectation.
    // Keep the source vector unchanged and assert its provenance before overriding it.
    let mut approved = expect.clone();
    if c["id"] == "probe.d10.round_neg_half" {
        assert_eq!(c["expr"], "ROUND(-2.5, 0)");
        assert_eq!(expect["value"], -2);
        approved["value"] = json!(-3);
    }
    if c["id"] == "parity.text_null_empty" {
        assert_eq!(c["expr"], "TEXT(name)");
        assert_eq!(c["ctx"]["name"], Json::Null);
        assert_eq!(expect["value"], "");
        approved["value"] = json!("null");
    }
    if c["id"] == "ts.builtins.TEXT_null" {
        assert_eq!(c["args"], json!([null]));
        assert_eq!(expect["value"], "");
        approved["value"] = json!("null");
    }
    // C5's exact JSON boundary encodes >15-significant-digit numeric results as text.
    if let Some(Json::Number(number)) = approved.get("value") {
        let decimal = crate::value::json_number_to_decimal(number).map_err(|error| error.to_string())?;
        let wire = decimal_to_json(decimal);
        if wire.is_string() && approved.get("type").and_then(Json::as_str) == Some("number") {
            approved["type"] = json!("string");
        }
        approved["value"] = wire;
    }
    let expect = &approved;
    let ev = FormulaEvaluator::default();
    let env = env_of(c);
    let owned = expr_of(c);
    let expr = owned.as_str();
    // Frozen stress vectors intentionally exceed default source/step sizes. Supply the
    // approved hard maxima explicitly; dedicated public API tests verify tenant defaults.
    let limits = crate::Limits {
        max_expression_bytes: 1_048_576,
        max_nesting: 512,
        max_evaluation_steps: 10_000_000,
        max_output_bytes: 16_777_216,
    };
    let engine = crate::Engine::default();
    let environment = crate::Environment::new(
        &crate::value::format_timestamp(env.now),
        c.get("env")
            .and_then(|e| e.get("tz"))
            .and_then(Json::as_str)
            .unwrap_or("UTC"),
    )
    .unwrap();
    match c["op"].as_str().unwrap() {
        "eval" => check(
            public_result(
                engine
                    .compile(expr, None, limits)
                    .and_then(|compiled| engine.evaluate(&compiled, &ctx_of(c, "ctx"), &environment, limits)),
            ),
            expect,
        ),
        "evalBool" => check(
            public_result(
                engine
                    .compile(expr, None, limits)
                    .and_then(|compiled| engine.evaluate_boolean(&compiled, &ctx_of(c, "ctx"), &environment, limits))
                    .map(Json::Bool),
            ),
            expect,
        ),
        "validate" => check(
            public_result(engine.compile(expr, None, limits).map(|_| Json::Null)),
            expect,
        ),
        "parse" => check(ev.parse(expr).and_then(|a| a.to_ts_json()), expect),
        "refs" => check(
            public_result(engine.extract_field_refs(expr, limits).map(|refs| json!(refs))),
            expect,
        ),
        "evalAst" => check(
            Ast::from_ts_json(&c["ast"])
                .and_then(|a| ev.compile_ast(&a))
                .and_then(|p| ev.run(&p, &ctx_of(c, "ctx"), &env, &NoHost))
                .map(|v| v.to_json()),
            expect,
        ),
        "refsAst" => check(Ast::from_ts_json(&c["ast"]).map(|a| json!(a.field_refs())), expect),
        "coerce" => {
            let v = Value::from_json(&wire(&c["input"])).map_err(|e| e.message)?;
            let r = match c["fn"].as_str().unwrap() {
                "toDouble" => to_number(&v).map(decimal_to_json),
                "toBoolean" => Ok(Json::Bool(to_bool(&v))),
                other => return Err(format!("unknown coerce {other}")),
            };
            check(r, expect)
        }
        "call" => {
            let args: Result<Vec<Value>, _> = c["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| Value::from_json(&wire(a)))
                .collect();
            let args = args.map_err(|e| e.message)?;
            check(
                ev.call_builtin(c["fn"].as_str().unwrap(), &args, &env)
                    .map(|v| v.to_json()),
                expect,
            )
        }
        "builtins" => check(Ok(json!(crate::builtin_names())), expect),
        "session" => run_session(c, spec),
        other => Err(format!("unknown op {other}")),
    }
}

#[derive(Default, Debug)]
struct Tally {
    verbatim: usize,
    by_decision: BTreeMap<String, usize>,
    failed: Vec<String>,
}

/// The production parser/compiler use heap frames; no enlarged test stack is necessary.
#[test]
fn all_vectors_pass_natively() {
    run_all_vectors();
}

fn run_all_vectors() {
    let mut files: Vec<PathBuf> = std::fs::read_dir(vectors_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".vectors.json"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 4, "all four approved vector files must run");
    let mut any_fail = false;
    let mut summary = Map::new();
    for f in files {
        let doc: Json = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let mut t = Tally::default();
        for c in doc["cases"].as_array().unwrap() {
            let (spec, decision) = match c.get("rust") {
                Some(r) => (r.clone(), r.get("decision").and_then(Json::as_str).map(str::to_string)),
                None => (c.clone(), None),
            };
            let expect = spec
                .get("expect")
                .cloned()
                .unwrap_or_else(|| c.get("expect").cloned().unwrap_or(Json::Null));
            match run_case(c, &expect, &spec) {
                Ok(()) => match decision {
                    Some(d) => *t.by_decision.entry(d).or_default() += 1,
                    None => t.verbatim += 1,
                },
                Err(e) => t.failed.push(format!("{}: {e}", c["id"].as_str().unwrap_or("?"))),
            }
        }
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let total = t.verbatim + t.by_decision.values().sum::<usize>() + t.failed.len();
        println!(
            "{name}: {total} vectors, {} pass verbatim, {} pass under a decision {:?}, {} FAIL",
            t.verbatim,
            t.by_decision.values().sum::<usize>(),
            t.by_decision,
            t.failed.len()
        );
        for e in &t.failed {
            println!("  FAIL {e}");
        }
        any_fail |= !t.failed.is_empty();
        summary.insert(
            name,
            json!({"total": total, "verbatim": t.verbatim, "byDecision": t.by_decision, "failed": t.failed}),
        );
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(
        out.join("native-vectors.json"),
        serde_json::to_string_pretty(&summary).unwrap(),
    )
    .unwrap();
    assert!(!any_fail, "vector failures");
}
