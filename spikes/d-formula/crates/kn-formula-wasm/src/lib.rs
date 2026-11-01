//! WASM boundary for `kn-formula` (the future `@kn/formula`). The engine is the same crate the
//! server links; this file only moves JSON across the boundary and adapts JS callbacks.
//!
//! Two boundaries, both measured in RESULT.md:
//! - JSON text (`evaluate`, `run`, `evaluateMany`): one `JSON.stringify` / `JSON.parse` per call
//!   on the JS side; every field of the record crosses.
//! - Object (`evaluateObject`, `runObject`): reads only the fields the program references,
//!   own properties only, straight from the JS object; scalars return as JS values.
//!
//! Both feed numbers through the same shortest-round-trip f64 → decimal step the server uses.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use js_sys::{Array, Function, JSON, Object, Reflect};
use kn_formula::ast::Ast;
use kn_formula::coerce::{to_bool, to_number};
use kn_formula::value::decimal_to_json;
use kn_formula::value::f64_to_decimal;
use kn_formula::{Env, ErrorKind, Fields, FormulaError, FormulaEvaluator, Host, Program, Value};
use serde_json::{Map, Value as Json};
use wasm_bindgen::prelude::*;

fn js_error(e: &FormulaError) -> JsValue {
    let err = js_sys::Error::new(&e.message);
    err.set_name("FormulaException");
    let obj: &JsValue = err.as_ref();
    let _ = Reflect::set(obj, &"kind".into(), &e.kind.as_str().into());
    if let Some(p) = e.position {
        let _ = Reflect::set(obj, &"position".into(), &JsValue::from(p));
    }
    err.into()
}

fn bad_json(e: serde_json::Error) -> JsValue {
    js_error(&FormulaError::new(
        ErrorKind::Type,
        format!("Invalid JSON: {e}"),
    ))
}

fn parse_ctx(ctx_json: &str) -> Result<Map<String, Json>, JsValue> {
    if ctx_json.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Json>(ctx_json).map_err(bad_json)? {
        Json::Object(o) => Ok(o),
        Json::Null => Ok(Map::new()),
        _ => Err(js_error(&FormulaError::new(
            ErrorKind::Type,
            "field values must be an object",
        ))),
    }
}

fn to_text(v: &Value) -> String {
    v.to_json().to_string()
}

/// A JS object read field by field: own properties only (D-17), scalars converted directly,
/// anything structured (arrays, nested objects) through JSON like the text boundary.
struct JsFields<'a>(&'a JsValue);

fn js_to_value(v: &JsValue) -> kn_formula::Result<Value> {
    if v.is_null() || v.is_undefined() {
        return Ok(Value::Null);
    }
    if let Some(b) = v.as_bool() {
        return Ok(Value::Bool(b));
    }
    if let Some(n) = v.as_f64() {
        return f64_to_decimal(n).map(Value::Number);
    }
    if let Some(s) = v.as_string() {
        return Ok(Value::text(s));
    }
    let text: String = JSON::stringify(v)
        .map(String::from)
        .unwrap_or_else(|_| "null".into());
    let j: Json = serde_json::from_str(&text)
        .map_err(|e| FormulaError::new(ErrorKind::Type, format!("Invalid field value: {e}")))?;
    Value::from_json(&j)
}

fn value_to_js(v: &Value) -> JsValue {
    match v {
        Value::Null => JsValue::NULL,
        Value::Bool(b) => JsValue::from_bool(*b),
        Value::Text(s) => JsValue::from_str(s),
        Value::Number(_) | Value::Date(_) | Value::DateTime(_) => match v.to_json() {
            Json::Number(n) => JsValue::from_f64(n.as_f64().unwrap_or(f64::NAN)),
            Json::String(s) => JsValue::from_str(&s),
            other => JSON::parse(&other.to_string()).unwrap_or(JsValue::NULL),
        },
        Value::Json(_) => JSON::parse(&to_text(v)).unwrap_or(JsValue::NULL),
    }
}

impl Fields for JsFields<'_> {
    fn get(&self, name: &str) -> kn_formula::Result<Value> {
        let Some(obj) = self.0.dyn_ref::<Object>() else {
            return Ok(Value::Null);
        };
        let key = JsValue::from_str(name);
        if !Object::has_own(obj, &key) {
            return Ok(Value::Null);
        }
        js_to_value(&Reflect::get(obj, &key).unwrap_or(JsValue::NULL))
    }
}

/// Host functions implemented in JavaScript. Arguments and the result cross as JSON.
#[derive(Default)]
struct JsHost {
    fns: RefCell<HashMap<String, Function>>,
}

impl Host for JsHost {
    fn call(&self, name: &str, args: &[Value], _env: &Env) -> kn_formula::Result<Value> {
        let fns = self.fns.borrow();
        let f = fns.get(name).ok_or_else(|| {
            FormulaError::new(
                ErrorKind::UnknownFunction,
                format!("Unknown function: {name}"),
            )
        })?;
        let arr = Array::new();
        for a in args {
            let js = JSON::parse(&to_text(a)).unwrap_or(JsValue::NULL);
            arr.push(&js);
        }
        let out = f.apply(&JsValue::NULL, &arr).map_err(|e| {
            let msg = e
                .as_string()
                .or_else(|| Reflect::get(&e, &"message".into()).ok()?.as_string());
            FormulaError::new(
                ErrorKind::Type,
                format!("{name} failed: {}", msg.unwrap_or_default()),
            )
        })?;
        if out.is_undefined() || out.is_null() {
            return Ok(Value::Null);
        }
        let text: String = JSON::stringify(&out)
            .map(String::from)
            .unwrap_or_else(|_| "null".into());
        let j: Json = serde_json::from_str(&text).unwrap_or(Json::Null);
        Value::from_json(&j)
    }
}

#[wasm_bindgen]
pub struct Engine {
    ev: FormulaEvaluator,
    host: JsHost,
    env: RefCell<Env>,
}

/// A compiled expression handle: parse once, evaluate many times.
#[wasm_bindgen]
pub struct Compiled {
    program: Arc<Program>,
}

#[wasm_bindgen]
impl Engine {
    #[wasm_bindgen(constructor)]
    pub fn new(cache_max: Option<u32>) -> Engine {
        Engine {
            ev: FormulaEvaluator::new(
                cache_max
                    .map(|n| n as usize)
                    .unwrap_or(kn_formula::evaluator::DEFAULT_CACHE_MAX_SIZE),
            ),
            host: JsHost::default(),
            env: RefCell::new(Env::epoch_utc()),
        }
    }

    /// Sets the clock (`Date.now()` milliseconds) and the zone (`UTC`, `+05:30`, or IANA name).
    #[wasm_bindgen(js_name = setClock)]
    pub fn set_clock(&self, now_ms: f64, tz: &str) -> Result<(), JsValue> {
        let env = Env::from_millis(now_ms as i64, tz).map_err(|e| js_error(&e))?;
        *self.env.borrow_mut() = env;
        Ok(())
    }

    /// Returns the result as JSON text.
    pub fn evaluate(&self, expr: &str, ctx_json: &str) -> Result<String, JsValue> {
        let ctx = parse_ctx(ctx_json)?;
        let env = self.env.borrow();
        let v = self
            .ev
            .evaluate(expr, &ctx, &env, &self.host)
            .map_err(|e| js_error(&e))?;
        Ok(to_text(&v))
    }

    /// Object boundary: reads only the referenced fields from `ctx`, returns a JS value.
    #[wasm_bindgen(js_name = evaluateObject)]
    pub fn evaluate_object(&self, expr: &str, ctx: &JsValue) -> Result<JsValue, JsValue> {
        let env = self.env.borrow();
        let v = self
            .ev
            .evaluate(expr, &JsFields(ctx), &env, &self.host)
            .map_err(|e| js_error(&e))?;
        Ok(value_to_js(&v))
    }

    /// Object boundary on a compiled handle.
    #[wasm_bindgen(js_name = runObject)]
    pub fn run_object(&self, compiled: &Compiled, ctx: &JsValue) -> Result<JsValue, JsValue> {
        let env = self.env.borrow();
        let v = self
            .ev
            .run(&compiled.program, &JsFields(ctx), &env, &self.host)
            .map_err(|e| js_error(&e))?;
        Ok(value_to_js(&v))
    }

    #[wasm_bindgen(js_name = evaluateBoolean)]
    pub fn evaluate_boolean(&self, expr: &str, ctx_json: &str) -> Result<bool, JsValue> {
        let ctx = parse_ctx(ctx_json)?;
        let env = self.env.borrow();
        self.ev
            .evaluate_boolean(expr, &ctx, &env, &self.host)
            .map_err(|e| js_error(&e))
    }

    /// Evaluates one expression against a JSON array of records; returns a JSON array.
    #[wasm_bindgen(js_name = evaluateMany)]
    pub fn evaluate_many(&self, expr: &str, records_json: &str) -> Result<String, JsValue> {
        let program = self.ev.compile(expr).map_err(|e| js_error(&e))?;
        let rows: Vec<Map<String, Json>> = serde_json::from_str(records_json).map_err(bad_json)?;
        let env = self.env.borrow();
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            out.push(
                self.ev
                    .run(&program, r, &env, &self.host)
                    .map_err(|e| js_error(&e))?
                    .to_json(),
            );
        }
        Ok(Json::Array(out).to_string())
    }

    pub fn compile(&self, expr: &str) -> Result<Compiled, JsValue> {
        Ok(Compiled {
            program: self.ev.compile(expr).map_err(|e| js_error(&e))?,
        })
    }

    pub fn run(&self, compiled: &Compiled, ctx_json: &str) -> Result<String, JsValue> {
        let ctx = parse_ctx(ctx_json)?;
        let env = self.env.borrow();
        let v = self
            .ev
            .run(&compiled.program, &ctx, &env, &self.host)
            .map_err(|e| js_error(&e))?;
        Ok(to_text(&v))
    }

    pub fn validate(&self, expr: &str) -> Result<(), JsValue> {
        self.ev.validate(expr).map_err(|e| js_error(&e))
    }

    /// The `@kelta/formula` AST shape, as JSON text.
    pub fn parse(&self, expr: &str) -> Result<String, JsValue> {
        let ast = self.ev.parse(expr).map_err(|e| js_error(&e))?;
        Ok(ast.to_ts_json().map_err(|e| js_error(&e))?.to_string())
    }

    #[wasm_bindgen(js_name = extractFieldRefs)]
    pub fn extract_field_refs(&self, expr: &str) -> Result<String, JsValue> {
        let refs = self.ev.extract_field_refs(expr).map_err(|e| js_error(&e))?;
        Ok(Json::from(refs).to_string())
    }

    #[wasm_bindgen(js_name = evaluateAst)]
    pub fn evaluate_ast(&self, ast_json: &str, ctx_json: &str) -> Result<String, JsValue> {
        let j: Json = serde_json::from_str(ast_json).map_err(bad_json)?;
        let ast = Ast::from_ts_json(&j).map_err(|e| js_error(&e))?;
        let program = self.ev.compile_ast(&ast).map_err(|e| js_error(&e))?;
        let ctx = parse_ctx(ctx_json)?;
        let env = self.env.borrow();
        let v = self
            .ev
            .run(&program, &ctx, &env, &self.host)
            .map_err(|e| js_error(&e))?;
        Ok(to_text(&v))
    }

    #[wasm_bindgen(js_name = extractFieldRefsFromAst)]
    pub fn extract_field_refs_from_ast(&self, ast_json: &str) -> Result<String, JsValue> {
        let j: Json = serde_json::from_str(ast_json).map_err(bad_json)?;
        let ast = Ast::from_ts_json(&j).map_err(|e| js_error(&e))?;
        Ok(Json::from(ast.field_refs()).to_string())
    }

    /// Direct, eager call of a built-in (the TS `BUILTIN.execute(args)` surface).
    #[wasm_bindgen(js_name = callBuiltin)]
    pub fn call_builtin(&self, name: &str, args_json: &str) -> Result<String, JsValue> {
        let args: Vec<Json> = serde_json::from_str(args_json).map_err(bad_json)?;
        let args: Result<Vec<Value>, _> = args.iter().map(Value::from_json).collect();
        let args = args.map_err(|e| js_error(&e))?;
        let env = self.env.borrow();
        let v = self
            .ev
            .call_builtin(name, &args, &env)
            .map_err(|e| js_error(&e))?;
        Ok(to_text(&v))
    }

    #[wasm_bindgen(js_name = registerFunction)]
    pub fn register_function(&self, name: &str, min_args: u32, f: Function) -> Result<(), JsValue> {
        self.ev
            .register_function(name, min_args as usize)
            .map_err(|e| js_error(&e))?;
        self.host
            .fns
            .borrow_mut()
            .insert(name.to_ascii_uppercase(), f);
        Ok(())
    }

    pub fn evict(&self, expr: &str) {
        self.ev.evict(expr);
    }

    #[wasm_bindgen(js_name = clearCache)]
    pub fn clear_cache(&self) {
        self.ev.clear_cache();
    }

    #[wasm_bindgen(js_name = cacheSize)]
    pub fn cache_size(&self) -> u32 {
        self.ev.cache_size() as u32
    }
}

/// `toDouble` parity helper: JSON value in, JSON number out.
#[wasm_bindgen(js_name = toDouble)]
pub fn to_double(value_json: &str) -> Result<String, JsValue> {
    let j: Json = serde_json::from_str(value_json).map_err(bad_json)?;
    let v = Value::from_json(&j).map_err(|e| js_error(&e))?;
    Ok(decimal_to_json(to_number(&v).map_err(|e| js_error(&e))?).to_string())
}

#[wasm_bindgen(js_name = toBoolean)]
pub fn to_boolean(value_json: &str) -> Result<bool, JsValue> {
    let j: Json = serde_json::from_str(value_json).map_err(bad_json)?;
    let v = Value::from_json(&j).map_err(|e| js_error(&e))?;
    Ok(to_bool(&v))
}

#[wasm_bindgen(js_name = builtinNames)]
pub fn builtin_names() -> String {
    Json::from(kn_formula::builtin_names()).to_string()
}
