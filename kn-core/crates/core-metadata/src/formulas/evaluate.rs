//! Lazy, nonrecursive dependency scheduling over one immutable record snapshot.
use super::CollectionFormulas;
use core_formula::{Diagnostic, Engine, Environment, EvaluationBudget, FieldValues, Limits, ReadBudget};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// Only requested, statically readable formula results and their redacted diagnostics.
#[derive(Clone, Debug, Default)]
pub struct FormulaResults {
    /// Null on a runtime failure; suppressed fields are absent.
    pub values: Map<String, Value>,
    /// Errors of requested roots only, never errors from an unused/unrequested source.
    pub errors: BTreeMap<String, Diagnostic>,
}

struct Snapshot<'a> {
    record: &'a Map<String, Value>,
    formulas: &'a CollectionFormulas,
    cache: &'a BTreeMap<String, Result<Value, Diagnostic>>,
    pending: RefCell<Option<String>>,
}
fn dependency() -> Diagnostic {
    Diagnostic {
        code: "DEPENDENCY_ERROR".to_owned(),
        message: "A formula dependency failed".to_owned(),
        position: None,
    }
}
impl FieldValues for Snapshot<'_> {
    fn read<'a>(&'a self, name: &str, budget: ReadBudget<'_>) -> Result<Option<Cow<'a, Value>>, Diagnostic> {
        if self.formulas.get(name).is_none() {
            let value = self.record.get(name);
            // A rule's prior value (kn-dev spec p2/47 R16) reads through its field's codec too.
            let stored = name.strip_prefix(core_formula::PRIOR_PREFIX).unwrap_or(name);
            if let (Some(codec), Some(value)) = (self.formulas.codecs.get(stored), value)
                && !value.is_null()
            {
                return Ok(Some(Cow::Owned(Value::String(codec.text(value)))));
            }
            return Ok(value.map(Cow::Borrowed));
        }
        match self.cache.get(name) {
            Some(Ok(value)) => {
                // Computed result types are scalar; check capacity before cloning text.
                match value {
                    Value::String(text) => {
                        budget.check_work(text.len())?;
                        budget.check_output(text.len())?;
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) => {}
                    _ => return Err(dependency()),
                }
                Ok(Some(Cow::Owned(value.clone())))
            }
            Some(Err(_)) => Err(dependency()),
            None => {
                *self.pending.borrow_mut() = Some(name.to_owned());
                Err(dependency())
            }
        }
    }
}
impl CollectionFormulas {
    /// Preview one anonymous checked expression with the collection's lazy computed sources.
    /// Its private scheduling name is absent from the expression's compiled context schema.
    pub fn preview(
        &self,
        compiled: &core_formula::CompiledFormula,
        record: &Map<String, Value>,
        environment: &Environment,
        limits: Limits,
        compiler_failures: &BTreeMap<String, Diagnostic>,
    ) -> Result<Value, Diagnostic> {
        let mut plan = self.clone();
        let mut name = "_kn_preview".to_owned();
        while plan.schema.contains_key(&name) {
            name.push('_');
        }
        let mut schema = (*plan.schema).clone();
        schema.insert(
            name.clone(),
            core_formula::FieldType {
                value_type: core_formula::ValueType::Text,
                nullable: true,
            },
        );
        plan.schema = std::sync::Arc::new(schema);
        plan.compiled.insert(name.clone(), compiled.clone());
        let requested = BTreeSet::from([name.clone()]);
        let mut results = plan.evaluate_checked(
            record,
            Some(&requested),
            |_| true,
            environment,
            limits,
            compiler_failures,
        );
        if let Some(error) = results.errors.remove(&name) {
            Err(error)
        } else {
            Ok(results.values.remove(&name).unwrap_or(Value::Null))
        }
    }

    /// Evaluate only requested/readable roots. Missing computed inputs schedule another stack
    /// frame; retried prefixes and dependency work share one actual, non-resettable root budget.
    pub fn evaluate(
        &self,
        record: &Map<String, Value>,
        requested: Option<&BTreeSet<String>>,
        can_read: impl Fn(&str) -> bool,
        environment: &Environment,
        limits: Limits,
    ) -> FormulaResults {
        self.evaluate_checked(record, requested, can_read, environment, limits, &BTreeMap::new())
    }

    /// Live compiler-limit failures remain lazy dependencies: an unused source failure is
    /// neither evaluated nor surfaced. Trusted metadata plans retain their complete AST refs.
    pub fn evaluate_checked(
        &self,
        record: &Map<String, Value>,
        requested: Option<&BTreeSet<String>>,
        can_read: impl Fn(&str) -> bool,
        environment: &Environment,
        limits: Limits,
        compiler_failures: &BTreeMap<String, Diagnostic>,
    ) -> FormulaResults {
        let engine = Engine::default();
        let environment = &self.environment_for(environment);
        let mut results = FormulaResults::default();
        for root in self.compiled.keys() {
            if requested.is_some_and(|fields| !fields.contains(root)) || !self.is_readable(root, &can_read) {
                continue;
            }
            let mut budget = match EvaluationBudget::new(limits) {
                Ok(budget) => budget,
                Err(error) => {
                    results.values.insert(root.clone(), Value::Null);
                    results.errors.insert(root.clone(), error);
                    continue;
                }
            };
            let mut cache = BTreeMap::new();
            let mut stack = vec![root.as_str()];
            while let Some(name) = stack.last().copied() {
                if let Some(error) = compiler_failures.get(name) {
                    cache.insert(name.to_owned(), Err(error.clone()));
                    stack.pop();
                    continue;
                }
                let snapshot = Snapshot {
                    record,
                    formulas: self,
                    cache: &cache,
                    pending: RefCell::new(None),
                };
                let result = engine.evaluate_context_in(&self.compiled[name], &snapshot, environment, &mut budget);
                let pending = snapshot.pending.into_inner();
                if let Some(dependency) = pending
                    && result.as_ref().is_err_and(|error| error.code == "DEPENDENCY_ERROR")
                {
                    // Compilation rejects cycles; guard against an invalid externally-built plan.
                    if stack.contains(&dependency.as_str()) {
                        cache.insert(name.to_owned(), Err(dependency_error()));
                        stack.pop();
                    } else if let Some((key, _)) = self.compiled.get_key_value(&dependency) {
                        stack.push(key.as_str());
                    } else {
                        cache.insert(name.to_owned(), Err(dependency_error()));
                        stack.pop();
                    }
                    continue;
                }
                cache.insert(name.to_owned(), result);
                stack.pop();
            }
            match cache.remove(root) {
                Some(Ok(value)) => {
                    results.values.insert(root.clone(), value);
                }
                Some(Err(error)) => {
                    results.values.insert(root.clone(), Value::Null);
                    results.errors.insert(root.clone(), error);
                }
                None => {
                    results.values.insert(root.clone(), Value::Null);
                    results.errors.insert(root.clone(), dependency());
                }
            }
        }
        results
    }
}
fn dependency_error() -> Diagnostic {
    dependency()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use core_formula::{FieldSchema, FieldType, ValueType};
    use serde_json::json;
    use std::sync::Arc;
    fn plan(expressions: &[(&str, &str)], sources: &[(&str, ValueType)]) -> CollectionFormulas {
        let mut schema = FieldSchema::new();
        for (name, kind) in sources {
            schema.insert(
                (*name).to_owned(),
                FieldType {
                    value_type: *kind,
                    nullable: true,
                },
            );
        }
        for (name, _) in expressions {
            schema.insert(
                (*name).to_owned(),
                FieldType {
                    value_type: ValueType::Number,
                    nullable: true,
                },
            );
        }
        let schema = Arc::new(schema);
        let engine = Engine::default();
        let compiled = expressions
            .iter()
            .map(|(name, expression)| {
                (
                    (*name).to_owned(),
                    engine
                        .compile_shared(expression, Some(schema.clone()), Limits::default())
                        .unwrap(),
                )
            })
            .collect();
        CollectionFormulas {
            related: Arc::new(crate::related::Paths::none(schema.clone())),
            schema,
            compiled,
            codecs: Arc::default(),
            currencies: None,
            capabilities: core_formula::Capabilities::default(),
            calendar: false,
        }
    }
    fn env() -> Environment {
        Environment::new("2026-11-03T00:30:00.123Z", "America/New_York").unwrap()
    }
    fn requested(name: &str) -> BTreeSet<String> {
        BTreeSet::from([name.to_owned()])
    }

    #[test]
    fn unused_computed_source_never_reads_oversized_record_data() {
        let plan = plan(
            &[("Root", "IF(true,1,Hidden)"), ("Hidden", "LEN(TEXT(Large))")],
            &[("Large", ValueType::Json)],
        );
        let record = Map::from_iter([("Large".to_owned(), json!("s".repeat(1_048_576)))]);
        let limits = Limits {
            max_output_bytes: 8,
            ..Limits::default()
        };
        let results = plan.evaluate(&record, Some(&requested("Root")), |_| true, &env(), limits);
        assert_eq!(results.values, Map::from_iter([("Root".to_owned(), json!(1))]));
        assert!(results.errors.is_empty());
        assert_eq!(record["Large"].as_str().unwrap().len(), 1_048_576);
        assert!(!record.contains_key("Root"));
    }
    #[test]
    fn only_a_read_failed_dependency_produces_dependency_error() {
        let plan = plan(&[("Root", "Hidden + 1"), ("Hidden", "1 / 0")], &[]);
        let results = plan.evaluate(
            &Map::new(),
            Some(&requested("Root")),
            |_| true,
            &env(),
            Limits::default(),
        );
        assert_eq!(results.values["Root"], Value::Null);
        assert_eq!(results.errors["Root"].code, "DEPENDENCY_ERROR");
        assert!(!results.errors.contains_key("Hidden"));
        let direct = plan.evaluate(
            &Map::new(),
            Some(&requested("Hidden")),
            |_| true,
            &env(),
            Limits::default(),
        );
        assert_eq!(direct.errors["Hidden"].code, "DIVISION_BY_ZERO");
    }
    #[test]
    fn denied_static_lazy_source_suppresses_result_and_diagnostics() {
        let plan = plan(&[("Root", "IF(true,1,LEN(Secret))")], &[("Secret", ValueType::Text)]);
        let results = plan.evaluate(&Map::new(), None, |field| field != "Secret", &env(), Limits::default());
        assert!(results.values.is_empty());
        assert!(results.errors.is_empty());
    }
    #[test]
    fn missing_dependency_retries_never_reset_the_real_vm_budget() {
        let plan = plan(&[("Root", "Source"), ("Source", "1")], &[]);
        let limits = Limits {
            max_evaluation_steps: 2,
            ..Limits::default()
        };
        let results = plan.evaluate(&Map::new(), Some(&requested("Root")), |_| true, &env(), limits);
        assert_eq!(results.errors["Root"].code, "LIMIT");
        let source = plan.evaluate(&Map::new(), Some(&requested("Source")), |_| true, &env(), limits);
        assert_eq!(source.values["Source"], json!(1));
        assert!(source.errors.is_empty());
    }
}
