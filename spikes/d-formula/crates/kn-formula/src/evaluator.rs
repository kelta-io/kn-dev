//! The evaluator facade: function table, bounded compilation cache, regex cache. Same surface
//! as the Java `FormulaEvaluator` and the TS `FormulaEvaluator` (evaluate, evaluateBoolean,
//! validate, parse, extractFieldRefs, evict, clearCache, cacheSize, registerFunction).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use crate::ast::Ast;
use crate::builtins::{Builtin, RegexCache};
use crate::env::Env;
use crate::error::{ErrorKind, FormulaError, Result};
use crate::parser;
use crate::program::{FnRef, Host, Program, Resolver};
use crate::value::{Fields, Value};

pub const DEFAULT_CACHE_MAX_SIZE: usize = 1000;

#[derive(Default)]
struct FunctionTable {
    host: HashMap<String, usize>,
}

impl Resolver for FunctionTable {
    fn resolve(&self, upper: &str) -> Option<FnRef> {
        if let Some(b) = Builtin::lookup(upper) {
            return Some(FnRef::Builtin(b));
        }
        self.host.get(upper).map(|&min_args| FnRef::Host {
            name: Arc::from(upper),
            min_args,
        })
    }
}

pub struct FormulaEvaluator {
    functions: RwLock<FunctionTable>,
    cache: Mutex<HashMap<String, Arc<Program>>>,
    cache_max: usize,
    regexes: RegexCache,
}

impl Default for FormulaEvaluator {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_MAX_SIZE)
    }
}

fn poisoned() -> FormulaError {
    FormulaError::new(ErrorKind::Limit, "evaluator lock poisoned")
}

impl FormulaEvaluator {
    pub fn new(cache_max: usize) -> Self {
        FormulaEvaluator {
            functions: RwLock::new(FunctionTable::default()),
            cache: Mutex::new(HashMap::new()),
            cache_max: cache_max.max(1),
            regexes: RegexCache::default(),
        }
    }

    /// Declares a host function (implemented by the [`Host`] passed to `evaluate`). Built-in
    /// names are reserved (D-13): the TS reference let a page override `UPPER` in the browser
    /// only, which is exactly UI/server drift; Java failed at boot on a duplicate name.
    pub fn register_function(&self, name: &str, min_args: usize) -> Result<()> {
        let upper = name.to_ascii_uppercase();
        if Builtin::lookup(&upper).is_some() {
            return Err(FormulaError::new(
                ErrorKind::Registration,
                format!("{upper} is a built-in function and cannot be redefined"),
            ));
        }
        let valid = upper
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && upper.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(FormulaError::new(
                ErrorKind::Registration,
                format!("Invalid function name: {name}"),
            ));
        }
        self.functions
            .write()
            .map_err(|_| poisoned())?
            .host
            .insert(upper, min_args);
        self.clear_cache();
        Ok(())
    }

    pub fn parse(&self, expression: &str) -> Result<Ast> {
        parser::parse(expression)
    }

    /// Syntax, function names and arities. (The references checked syntax only.)
    pub fn validate(&self, expression: &str) -> Result<()> {
        self.compile(expression).map(|_| ())
    }

    /// Fields the expression reads, in source order. Syntax-only: unknown functions are fine.
    pub fn extract_field_refs(&self, expression: &str) -> Result<Vec<String>> {
        Ok(parser::parse(expression)?.field_refs())
    }

    /// Parses + compiles through the bounded cache (cleared whole when full — the references'
    /// policy, which their tests pin).
    pub fn compile(&self, expression: &str) -> Result<Arc<Program>> {
        if let Some(p) = self.cache.lock().map_err(|_| poisoned())?.get(expression) {
            return Ok(p.clone());
        }
        let ast = parser::parse(expression)?;
        let program = Arc::new(Program::compile(
            &ast,
            &*self.functions.read().map_err(|_| poisoned())?,
        )?);
        let mut cache = self.cache.lock().map_err(|_| poisoned())?;
        if cache.len() >= self.cache_max {
            cache.clear();
        }
        cache.insert(expression.to_string(), program.clone());
        Ok(program)
    }

    /// Compiles an already-built AST (no caching).
    pub fn compile_ast(&self, ast: &Ast) -> Result<Program> {
        Program::compile(ast, &*self.functions.read().map_err(|_| poisoned())?)
    }

    pub fn run(
        &self,
        program: &Program,
        fields: &dyn Fields,
        env: &Env,
        host: &dyn Host,
    ) -> Result<Value> {
        program.run(fields, env, host, &self.regexes)
    }

    pub fn evaluate(
        &self,
        expression: &str,
        fields: &dyn Fields,
        env: &Env,
        host: &dyn Host,
    ) -> Result<Value> {
        let p = self.compile(expression)?;
        p.run(fields, env, host, &self.regexes)
    }

    pub fn evaluate_boolean(
        &self,
        expression: &str,
        fields: &dyn Fields,
        env: &Env,
        host: &dyn Host,
    ) -> Result<bool> {
        match self.evaluate(expression, fields, env, host)? {
            Value::Bool(b) => Ok(b),
            _ => Err(FormulaError::new(
                ErrorKind::NotBoolean,
                format!("Expression did not evaluate to Boolean: {expression}"),
            )),
        }
    }

    /// Direct call of a built-in with evaluated arguments (eager, like the TS `FN.execute`).
    pub fn call_builtin(&self, name: &str, args: &[Value], env: &Env) -> Result<Value> {
        let b = Builtin::lookup(&name.to_ascii_uppercase()).ok_or_else(|| {
            FormulaError::new(
                ErrorKind::UnknownFunction,
                format!("Unknown function: {name}"),
            )
        })?;
        b.call(args, env, &self.regexes)
    }

    pub fn evict(&self, expression: &str) {
        if let Ok(mut c) = self.cache.lock() {
            c.remove(expression);
        }
    }

    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.clear();
        }
    }

    pub fn cache_size(&self) -> usize {
        self.cache.lock().map(|c| c.len()).unwrap_or(0)
    }
}

/// Native host functions: Rust closures by upper-case name.
type HostFn = Box<dyn Fn(&[Value], &Env) -> Result<Value> + Send + Sync>;

#[derive(Default)]
pub struct NativeHost {
    fns: HashMap<String, HostFn>,
}

impl NativeHost {
    pub fn insert(
        &mut self,
        name: &str,
        f: impl Fn(&[Value], &Env) -> Result<Value> + Send + Sync + 'static,
    ) {
        self.fns.insert(name.to_ascii_uppercase(), Box::new(f));
    }
}

impl Host for NativeHost {
    fn call(&self, name: &str, args: &[Value], env: &Env) -> Result<Value> {
        match self.fns.get(name) {
            Some(f) => f(args, env),
            None => Err(FormulaError::new(
                ErrorKind::UnknownFunction,
                format!("Unknown function: {name}"),
            )),
        }
    }
}
