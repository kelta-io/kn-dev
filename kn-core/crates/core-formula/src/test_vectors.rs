//! All four approved spike vector files run against this native engine.
//! WASM conformance is a separate required check of the shipped package.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use crate::ast::Ast;
use crate::coerce::{to_bool, to_number};
use crate::value::decimal_to_json;
use crate::{Env, FormulaError, FormulaEvaluator, NativeHost, NoHost, Value};
use serde_json::{Map, Value as Json, json};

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
            if let Some(code) = expect.get("code").and_then(Json::as_str)
                && !e.code.unwrap_or_else(|| e.kind.as_str()).eq_ignore_ascii_case(code)
            {
                return Err(format!(
                    "error {} is not {code}",
                    e.code.unwrap_or_else(|| e.kind.as_str())
                ));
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
            "DEPENDENCY_ERROR" => crate::ErrorKind::DependencyError,
            "OVERFLOW" => crate::ErrorKind::Overflow,
            "INVALID_REGEX" => crate::ErrorKind::InvalidRegex,
            "INVALID_DATE" => crate::ErrorKind::InvalidDate,
            "LIMIT" => crate::ErrorKind::Limit,
            "PRIOR_VALUE_UNAVAILABLE" => crate::ErrorKind::PriorValueUnavailable,
            "MONEY_ROUNDING_REQUIRED" => crate::ErrorKind::MoneyRoundingRequired,
            "MONEY_ROUNDING_MODE" => crate::ErrorKind::MoneyRoundingMode,
            "MONEY_CURRENCIES_UNAVAILABLE" => crate::ErrorKind::MoneyCurrenciesUnavailable,
            "MONEY_CURRENCY_MISMATCH" => crate::ErrorKind::MoneyCurrencyMismatch,
            "MONEY_SCALE" => crate::ErrorKind::MoneyScale,
            "MONEY_CURRENCY" => crate::ErrorKind::MoneyCurrency,
            "FX_RATE_NOT_FOUND" => crate::ErrorKind::FxRateNotFound,
            "FX_SOURCE_REQUIRED" => crate::ErrorKind::FxSourceRequired,
            "LOOKUP_UNAVAILABLE" | "DECIDE_UNAVAILABLE" | "CALENDAR_UNAVAILABLE" | "RELATED_UNAVAILABLE" => {
                crate::ErrorKind::Host
            }
            other => panic!("unexpected public diagnostic code {other}"),
        };
        let code = match diagnostic.code.as_str() {
            "LOOKUP_UNAVAILABLE" => Some("LOOKUP_UNAVAILABLE"),
            "DECIDE_UNAVAILABLE" => Some("DECIDE_UNAVAILABLE"),
            "CALENDAR_UNAVAILABLE" => Some("CALENDAR_UNAVAILABLE"),
            "RELATED_UNAVAILABLE" => Some("RELATED_UNAVAILABLE"),
            _ => None,
        };
        FormulaError {
            kind,
            message: diagnostic.message,
            position: diagnostic.position,
            code,
            name: None,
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
    let mut environment = crate::Environment::new(
        &crate::value::format_timestamp(env.now),
        c.get("env")
            .and_then(|e| e.get("tz"))
            .and_then(Json::as_str)
            .unwrap_or("UTC"),
    )
    .unwrap();
    // Spec p10/03 R21: a vector may carry the host's currency table, rates and default source,
    // and a field schema (money fields need one).
    if let Some(e) = c.get("env") {
        if let Some(t) = e.get("currencies") {
            environment.currencies = Some(serde_json::from_value(t.clone()).unwrap());
        }
        if let Some(r) = e.get("rates") {
            environment.rates = serde_json::from_value(r.clone()).unwrap();
        }
        environment.default_source = e.get("defaultSource").and_then(Json::as_str).map(str::to_string);
    }
    let schema: Option<crate::FieldSchema> = c.get("schema").map(|s| serde_json::from_value(s.clone()).unwrap());
    let schema = schema.as_ref();
    match c["op"].as_str().unwrap() {
        "eval" => check(
            public_result(
                engine
                    .compile(expr, schema, limits)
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
        // Kn-dev spec p2/47 R16: a validation rule's formula, with the stored record as `prior`
        // (absent or null on a create).
        "evalRule" => check(
            public_result(engine.compile_rule(expr, None, limits).and_then(|compiled| {
                let prior = match c.get("prior").map(wire) {
                    Some(Json::Object(prior)) => Some(prior),
                    _ => None,
                };
                engine.evaluate_rule(&compiled, &ctx_of(c, "ctx"), prior.as_ref(), &environment, limits)
            })),
            expect,
        ),
        "validateRule" => check(
            public_result(engine.compile_rule(expr, None, limits).map(|_| Json::Null)),
            expect,
        ),
        "validate" => check(
            public_result(engine.compile(expr, schema, limits).map(|_| Json::Null)),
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

/// Bounded diagnostic count for one immutable embedded vector file.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConformanceFile {
    /// Embedded fixture file name.
    pub file: &'static str,
    /// Every case in this file, without skipped cases.
    pub total: usize,
    /// Cases satisfying the approved expectation.
    pub passed: usize,
}

/// Fixed-fixture diagnostics. No caller data, expressions or mutable handles are accepted.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConformanceReport {
    /// Whether every embedded case passed.
    pub passed: bool,
    /// All four immutable file totals.
    pub files: Vec<ConformanceFile>,
    /// Number of failed cases, including diagnostics beyond the bounded displayed list.
    pub failure_count: usize,
    /// At most 32 case diagnostics, each truncated to 512 Unicode characters.
    pub diagnostics: Vec<String>,
}

const VECTORS: [(&str, &str); 4] = [
    (
        "java-unit.vectors.json",
        include_str!("../vectors/java-unit.vectors.json"),
    ),
    ("probes.vectors.json", include_str!("../vectors/probes.vectors.json")),
    (
        "shared-parity.vectors.json",
        include_str!("../vectors/shared-parity.vectors.json"),
    ),
    ("ts-unit.vectors.json", include_str!("../vectors/ts-unit.vectors.json")),
];

pub(crate) fn self_test() -> ConformanceReport {
    let mut report = ConformanceReport {
        passed: true,
        files: Vec::new(),
        failure_count: 0,
        diagnostics: Vec::new(),
    };
    for (file, source) in VECTORS {
        let document: Json = serde_json::from_str(source).expect("immutable embedded vector JSON");
        let cases = document["cases"].as_array().expect("immutable embedded vector cases");
        let mut passed = 0;
        for case in cases {
            let spec = case.get("rust").unwrap_or(case);
            let expect = spec
                .get("expect")
                .or_else(|| case.get("expect"))
                .cloned()
                .unwrap_or(Json::Null);
            match run_case(case, &expect, spec) {
                Ok(()) => passed += 1,
                Err(error) => {
                    report.passed = false;
                    report.failure_count += 1;
                    if report.diagnostics.len() < 32 {
                        let id = case["id"].as_str().unwrap_or("unknown-case");
                        report
                            .diagnostics
                            .push(format!("{id}: {error}").chars().take(512).collect());
                    }
                }
            }
        }
        report.files.push(ConformanceFile {
            file,
            total: cases.len(),
            passed,
        });
    }
    report
}

/// Normal thread stack; the production parser/compiler do not recurse over expressions.
#[test]
fn all_vectors_pass_natively() {
    let report = self_test();
    assert_eq!(report.files.len(), 4);
    assert!(report.passed, "{report:#?}");
}
