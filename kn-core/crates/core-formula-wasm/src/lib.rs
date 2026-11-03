//! Internal JSON transport for the one native/WASM formula engine.
//! The SDK facade exposes opaque disposable handles; syntax trees and bytecode never cross.
#[cfg(target_arch = "wasm32")]
mod values;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use core_formula::{CompiledFormula, Diagnostic, Engine, Environment, FieldSchema, Limits};
use serde::Serialize;
use serde_json::{Map, Value as Json, json};
use wasm_bindgen::prelude::*;

fn invalid(message: &str) -> Diagnostic {
    Diagnostic {
        code: "TYPE".into(),
        message: message.into(),
        position: None,
    }
}

fn response(value: Result<impl Serialize, Diagnostic>) -> String {
    match value {
        Ok(value) => json!({"ok":true,"value":value}).to_string(),
        Err(error) => json!({"ok":false,"error":error}).to_string(),
    }
}

fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, Diagnostic> {
    serde_json::from_str(json).map_err(|_| invalid("Invalid formula boundary input"))
}

/// Private transport instance consumed by the public SDK facade.
#[wasm_bindgen]
pub struct FormulaRuntime {
    engine: Engine,
    handles: RefCell<BTreeMap<u32, CompiledFormula>>,
    next: Cell<u32>,
}

impl Default for FormulaRuntime {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl FormulaRuntime {
    /// Create an independent process-local handle registry.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            engine: Engine::default(),
            handles: RefCell::new(BTreeMap::new()),
            next: Cell::new(1),
        }
    }

    /// Coordinated engine and bundled time-zone versions.
    pub fn metadata(&self) -> String {
        json!({"engineVersion":core_formula::ENGINE_VERSION,"tzdbVersion":core_formula::tzdb_version()}).to_string()
    }

    /// Callable bounded diagnostics over fixed embedded fixtures, with independent state.
    /// Accepts no caller data or handles and never mutates this runtime's registry/caches.
    #[wasm_bindgen(js_name = selfTest)]
    pub fn self_test(&self) -> String {
        serde_json::json!(core_formula::conformance_self_test()).to_string()
    }

    /// Compile with optional field definitions and explicit effective limits.
    pub fn compile(&self, expression: &str, schema_json: &str, limits_json: &str) -> String {
        response((|| {
            let schema: Option<FieldSchema> = parse(schema_json)?;
            let limits: Limits = parse(limits_json)?;
            let compiled = self.engine.compile(expression, schema.as_ref(), limits)?;
            let handle = self.next.get();
            let next = handle.checked_add(1).ok_or_else(|| Diagnostic {
                code: "LIMIT".into(),
                message: "Formula handle limit exceeded".into(),
                position: None,
            })?;
            let result = json!({"handle":handle,"fieldRefs":compiled.field_refs(),"inferredType":compiled.inferred_type(),"nullable":compiled.nullable()});
            self.handles.borrow_mut().insert(handle, compiled);
            self.next.set(next);
            Ok(result)
        })())
    }

    /// Check expressions without creating stored handles.
    pub fn check(&self, expression: &str, schema_json: &str, limits_json: &str) -> String {
        response((|| {
            let schema: Option<FieldSchema> = parse(schema_json)?;
            let limits: Limits = parse(limits_json)?;
            Ok(self.engine.check(expression, schema.as_ref(), limits))
        })())
    }

    /// Extract every syntactic reference in first-appearance order.
    #[wasm_bindgen(js_name = extractFieldRefs)]
    pub fn extract_field_refs(&self, expression: &str, limits_json: &str) -> String {
        response(parse(limits_json).and_then(|limits| self.engine.extract_field_refs(expression, limits)))
    }

    /// Evaluate a live handle against own-property JSON values and explicit environment.
    pub fn evaluate(&self, handle: u32, values_json: &str, environment_json: &str, limits_json: &str) -> String {
        response((|| {
            let values: Map<String, Json> = parse(values_json)?;
            let environment: Environment = parse(environment_json)?;
            let limits: Limits = parse(limits_json)?;
            let handles = self.handles.borrow();
            let compiled = handles
                .get(&handle)
                .ok_or_else(|| invalid("Invalid or disposed formula handle"))?;
            self.engine.evaluate(compiled, &values, &environment, limits)
        })())
    }

    /// Require an actual boolean result without truthiness conversion.
    #[wasm_bindgen(js_name = evaluateBoolean)]
    pub fn evaluate_boolean(
        &self,
        handle: u32,
        values_json: &str,
        environment_json: &str,
        limits_json: &str,
    ) -> String {
        response((|| {
            let values: Map<String, Json> = parse(values_json)?;
            let environment: Environment = parse(environment_json)?;
            let limits: Limits = parse(limits_json)?;
            let handles = self.handles.borrow();
            let compiled = handles
                .get(&handle)
                .ok_or_else(|| invalid("Invalid or disposed formula handle"))?;
            self.engine.evaluate_boolean(compiled, &values, &environment, limits)
        })())
    }

    /// Read only own data properties actually needed by the compiled program.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = evaluateObject)]
    pub fn evaluate_object(&self, handle: u32, values: &JsValue, environment_json: &str, limits_json: &str) -> String {
        response((|| {
            let environment: Environment = parse(environment_json)?;
            let limits: Limits = parse(limits_json)?;
            let handles = self.handles.borrow();
            let compiled = handles
                .get(&handle)
                .ok_or_else(|| invalid("Invalid or disposed formula handle"))?;
            self.engine
                .evaluate_context(compiled, &values::JsValues(values), &environment, limits)
        })())
    }

    /// Require a boolean while preserving lazy own-data reads.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = evaluateBooleanObject)]
    pub fn evaluate_boolean_object(
        &self,
        handle: u32,
        values: &JsValue,
        environment_json: &str,
        limits_json: &str,
    ) -> String {
        response((|| {
            let environment: Environment = parse(environment_json)?;
            let limits: Limits = parse(limits_json)?;
            let handles = self.handles.borrow();
            let compiled = handles
                .get(&handle)
                .ok_or_else(|| invalid("Invalid or disposed formula handle"))?;
            self.engine
                .evaluate_boolean_context(compiled, &values::JsValues(values), &environment, limits)
        })())
    }

    /// Preserve batch order and independent value/error results under one environment.
    #[wasm_bindgen(js_name = evaluateMany)]
    pub fn evaluate_many(&self, handle: u32, values_json: &str, environment_json: &str, limits_json: &str) -> String {
        response((|| {
            let values: Vec<Map<String, Json>> = parse(values_json)?;
            let environment: Environment = parse(environment_json)?;
            let limits: Limits = parse(limits_json)?;
            let handles = self.handles.borrow();
            let compiled = handles
                .get(&handle)
                .ok_or_else(|| invalid("Invalid or disposed formula handle"))?;
            let results: Vec<Json> = self
                .engine
                .evaluate_many(compiled, &values, &environment, limits)
                .into_iter()
                .map(|result| match result {
                    Ok(value) => json!({"value":value}),
                    Err(error) => json!({"value":null,"error":error}),
                })
                .collect();
            Ok(results)
        })())
    }

    /// Release a handle; subsequent operations return a structured type diagnostic.
    pub fn dispose(&self, handle: u32) -> bool {
        self.handles.borrow_mut().remove(&handle).is_some()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn limits() -> String {
        serde_json::to_string(&Limits::default()).unwrap()
    }
    fn environment() -> &'static str {
        r#"{"now":"2026-11-03T00:00:00.000Z","tz":"UTC"}"#
    }
    fn decode(json: &str) -> Json {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn transport_keeps_handles_opaque_disposable_and_errors_structured() {
        let runtime = FormulaRuntime::new();
        let compiled = decode(&runtime.compile(
            "Amount + 1",
            r#"{"Amount":{"type":"NUMBER","nullable":false}}"#,
            &limits(),
        ));
        assert_eq!(compiled["ok"], true);
        let handle = compiled["value"]["handle"].as_u64().unwrap() as u32;
        let result = decode(&runtime.evaluate(handle, r#"{"Amount":"9007199254740993"}"#, environment(), &limits()));
        assert_eq!(result, json!({"ok":true,"value":"9007199254740994"}));
        assert!(runtime.dispose(handle));
        assert!(!runtime.dispose(handle));
        let result = decode(&runtime.evaluate(handle, "{}", environment(), &limits()));
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"]["code"], "TYPE");
    }

    #[test]
    fn batch_results_keep_order_and_independent_typed_diagnostics() {
        let runtime = FormulaRuntime::new();
        let compiled = decode(&runtime.compile("10 / Amount", "null", &limits()));
        let handle = compiled["value"]["handle"].as_u64().unwrap() as u32;
        let result = decode(&runtime.evaluate_many(
            handle,
            r#"[{"Amount":2},{"Amount":0},{"Amount":5}]"#,
            environment(),
            &limits(),
        ));
        assert_eq!(result["ok"], true);
        assert_eq!(result["value"][0], json!({"value":5}));
        assert_eq!(result["value"][1]["value"], Json::Null);
        assert_eq!(result["value"][1]["error"]["code"], "DIVISION_BY_ZERO");
        assert_eq!(result["value"][2], json!({"value":2}));
    }

    #[test]
    fn fixed_self_test_never_mutates_user_handles_or_versions() {
        let runtime = FormulaRuntime::new();
        let compiled = decode(&runtime.compile("42", "null", &limits()));
        let metadata = runtime.metadata();
        let report = decode(&runtime.self_test());
        assert_eq!(report["passed"], true, "{report}");
        assert_eq!(report["files"].as_array().unwrap().len(), 4);
        assert_eq!(metadata, runtime.metadata());
        assert_eq!(
            decode(&runtime.evaluate(1, "{}", environment(), &limits())),
            json!({"ok":true,"value":42})
        );
        assert_eq!(compiled["value"]["handle"], 1);
        assert_eq!(decode(&runtime.compile("43", "null", &limits()))["value"]["handle"], 2);
    }
}
