//! Custom-rule conditions Cedar cannot express, evaluated with the `cel` crate (the renamed
//! successor of `cel-interpreter`) the way the Cerbos PDP evaluates them: variables `P`, `R`
//! and `C`, every number a double (Cerbos receives `google.protobuf.Value`), the ext-strings
//! library, plus Cerbos's `now()` and `hasIntersection()`. A condition that errors or yields a
//! non-bool does not match, as in Cerbos.

use std::collections::HashMap;
use std::sync::Arc;

use cel::{Context, Env, Program, Value};
use serde_json::Value as Json;

#[derive(Clone)]
pub struct CelHost {
    env: Arc<Env>,
}

impl Default for CelHost {
    fn default() -> Self {
        Self::new()
    }
}

/// Converts a JSON value the way Cerbos sees request attributes: numbers are doubles.
pub fn to_cel(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        Json::String(s) => Value::String(Arc::new(s.clone())),
        Json::Array(a) => Value::List(Arc::new(a.iter().map(to_cel).collect())),
        Json::Object(o) => {
            let m: HashMap<String, Value> = o.iter().map(|(k, v)| (k.clone(), to_cel(v))).collect();
            m.into()
        }
    }
}

/// Converts policy constants: CEL integer literals stay ints, as the PDP parses them.
fn constants_to_cel(v: &Json) -> Value {
    match v {
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Json::Array(a) => Value::List(Arc::new(a.iter().map(constants_to_cel).collect())),
        Json::Object(o) => {
            let m: HashMap<String, Value> = o.iter().map(|(k, v)| (k.clone(), constants_to_cel(v))).collect();
            m.into()
        }
        other => to_cel(other),
    }
}

impl CelHost {
    pub fn new() -> Self {
        let mut env = Env::stdlib();
        // ext strings (lowerAscii, upperAscii, ...); a failure leaves the stdlib in place
        let _ = env.add_extension(cel::extensions::strings);
        Self { env: Arc::new(env) }
    }

    pub fn compile(&self, src: &str) -> Result<Program, String> {
        self.env.compile(src).map_err(|e| e.to_string().lines().next().unwrap_or("parse error").to_string())
    }

    /// Evaluates `program` for one request; `Ok(true)` only when the condition is exactly true.
    pub fn eval(
        &self,
        program: &Program,
        principal: &Json,
        resource: &Json,
        constants: &Json,
        now: chrono::DateTime<chrono::FixedOffset>,
    ) -> Result<bool, String> {
        let mut ctx = Context::with_env(self.env.clone());
        ctx.add_variable_from_value("P", to_cel(principal));
        ctx.add_variable_from_value("R", to_cel(resource));
        ctx.add_variable_from_value("C", constants_to_cel(constants));
        ctx.add_function("now", move || Value::Timestamp(now)).map_err(|e| format!("{e:?}"))?;
        ctx.add_function("hasIntersection", |a: Arc<Vec<Value>>, b: Arc<Vec<Value>>| a.iter().any(|x| b.contains(x)))
            .map_err(|e| format!("{e:?}"))?;
        match program.execute(&ctx) {
            Ok(Value::Bool(b)) => Ok(b),
            Ok(other) => Err(format!("non-bool result {other:?}")),
            Err(e) => Err(e.to_string()),
        }
    }
}
