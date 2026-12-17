//! Evaluation (R20-R25, R30): a pure function of the inputs and the compiled table.

use core_formula::{Environment, EvaluationBudget};
use serde_json::{Map, Value, json};

use crate::definition::{HitPolicy, NoMatch, Table, literal_fits};

/// One row that matched (R22).
#[derive(Clone, Debug, PartialEq)]
pub struct RowHit {
    /// The zero-based index.
    pub index: usize,
    /// The row's name.
    pub name: Option<String>,
    /// The output values.
    pub outputs: Map<String, Value>,
}

/// The answer of one evaluation (R22).
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    /// The table's name.
    pub table: String,
    /// The hit policy, which shapes the answer.
    pub policy: HitPolicy,
    /// Whether any row matched.
    pub matched: bool,
    /// The matching rows: at most one unless `collect`.
    pub rows: Vec<RowHit>,
    /// The outputs' names, for the all-null answer.
    pub output_names: Vec<String>,
}

impl Outcome {
    /// The answer as JSON (R22), without `meta`.
    pub fn to_json(&self) -> Value {
        if self.policy == HitPolicy::Collect {
            return json!({
                "matched": self.matched,
                "results": self.rows.iter().map(|hit| json!({"row": hit.index, "name": hit.name, "outputs": hit.outputs})).collect::<Vec<_>>(),
            });
        }
        match self.rows.first() {
            Some(hit) => {
                json!({"matched": true, "row": {"index": hit.index, "name": hit.name}, "outputs": hit.outputs})
            }
            None => json!({
                "matched": false,
                "row": null,
                "outputs": self.output_names.iter().map(|n| (n.clone(), Value::Null)).collect::<Map<_, _>>(),
            }),
        }
    }

    /// The single output `name` of a `first` or `unique` answer: null when unmatched (`DECIDE`).
    pub fn output(&self, name: &str) -> Value {
        self.rows
            .first()
            .and_then(|hit| hit.outputs.get(name))
            .cloned()
            .unwrap_or(Value::Null)
    }
}

/// Why an evaluation has no answer (the errors of R28).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// `Decision.InputInvalid`: an input of the wrong type, a missing required input or an unknown
    /// input. Names the input and never its value.
    InputInvalid {
        /// The input's name.
        input: String,
    },
    /// `Decision.NoMatch` with `noMatch: error`.
    NoMatch,
    /// `Decision.Ambiguous`: more than one row of a `unique` table is true.
    Ambiguous {
        /// The matching rows' indexes.
        rows: Vec<usize>,
    },
    /// `Decision.Limit`: the table exhausted its step budget.
    Limit,
}

impl EvalError {
    /// The stable name (`Decision.NoMatch`).
    pub fn code(&self) -> &'static str {
        match self {
            Self::InputInvalid { .. } => "Decision.InputInvalid",
            Self::NoMatch => "Decision.NoMatch",
            Self::Ambiguous { .. } => "Decision.Ambiguous",
            Self::Limit => "Decision.Limit",
        }
    }
}

impl Table {
    /// R30: the inputs as the table declares them. Unknown inputs are refused, a null required input
    /// too; a wrong type names the input and no value.
    pub fn check_inputs(&self, inputs: &Map<String, Value>) -> Result<(), EvalError> {
        let invalid = |name: &str| EvalError::InputInvalid { input: name.to_owned() };
        if let Some(unknown) = inputs
            .keys()
            .find(|k| !self.definition.inputs.iter().any(|i| &i.name == *k))
        {
            return Err(invalid(unknown));
        }
        for input in &self.definition.inputs {
            match inputs.get(&input.name) {
                None | Some(Value::Null) if input.required => return Err(invalid(&input.name)),
                None | Some(Value::Null) => {}
                Some(value) => {
                    literal_fits(input.kind, value, &self.currencies).map_err(|_| invalid(&input.name))?;
                }
            }
        }
        Ok(())
    }

    /// Evaluates the table on `inputs` (R20-R25). The same inputs and definition give the same
    /// answer on every pod: no clock, no read, no randomness (R25).
    pub fn evaluate(&self, inputs: &Map<String, Value>) -> Result<Outcome, EvalError> {
        self.check_inputs(inputs)?;
        let mut environment = Environment::new("1970-01-01T00:00:00Z", "UTC").map_err(|_| EvalError::Limit)?;
        environment.currencies = Some(
            self.currencies
                .iter()
                .map(|(code, info)| (code.clone(), info.exponent))
                .collect(),
        );
        let mut budget = EvaluationBudget::new(core_formula::Limits {
            max_evaluation_steps: self.limits.max_eval_steps,
            ..core_formula::Limits::default()
        })
        .map_err(|_| EvalError::Limit)?;
        let mut matched: Vec<usize> = Vec::new();
        for (index, compiled) in self.whens.iter().enumerate() {
            let answer = self
                .engine
                .evaluate_context_in(compiled, inputs, &environment, &mut budget);
            match answer {
                Ok(Value::Bool(true)) => {
                    matched.push(index);
                    if self.definition.hit_policy == HitPolicy::First {
                        break;
                    }
                }
                Ok(_) => {}
                Err(diagnostic) if diagnostic.code == "LIMIT" => return Err(EvalError::Limit),
                // A condition that cannot be decided on these inputs (a division by zero, an
                // overflow) is not true, as a null is not true.
                Err(_) => {}
            }
        }
        if self.definition.hit_policy == HitPolicy::Unique && matched.len() > 1 {
            return Err(EvalError::Ambiguous { rows: matched });
        }
        if matched.is_empty() && self.definition.no_match == NoMatch::Error {
            return Err(EvalError::NoMatch);
        }
        Ok(Outcome {
            table: self.definition.name.clone(),
            policy: self.definition.hit_policy,
            matched: !matched.is_empty(),
            rows: matched
                .into_iter()
                .map(|index| {
                    let row = &self.definition.rows[index];
                    RowHit {
                        index,
                        name: row.name.clone(),
                        outputs: row.then.clone(),
                    }
                })
                .collect(),
            output_names: self.definition.outputs.iter().map(|o| o.name.clone()).collect(),
        })
    }
}
