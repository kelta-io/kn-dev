//! The flow tool `decision.evaluate` (kn-dev spec p10/05 R28): one evaluation of a decision table
//! in the step's own transaction, so a flow, a formula's `DECIDE` and the dry run route answer
//! the same value. The table is read and evaluated; nothing is written (the tool is idempotent
//! and has no side effects). A refusal is a catchable flow error.

use std::sync::Arc;

use core_catalogs::money::CurrencyTable;
use core_decisions::EvalError;
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

/// The tool's key.
pub const KEY: &str = "decision.evaluate";

/// The tool, over `settings` for the table's limits.
pub fn tool(settings: Settings) -> Arc<dyn StepTool> {
    Arc::new(DecisionTool { settings })
}

struct DecisionTool {
    settings: Settings,
}

struct Call {
    settings: Settings,
    parameters: Map<String, Value>,
}

impl StepTool for DecisionTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let parameters = call
                .parameters
                .as_object()
                .cloned()
                .ok_or_else(|| FlowError::new(errors::PARAMETERS_INVALID, "the parameters are an object"))?;
            let prepared: Box<dyn Prepared + 'a> = Box::new(Call {
                settings: self.settings.clone(),
                parameters,
            });
            Ok(prepared)
        }
        .boxed()
    }
}

fn refused(error: &EvalError) -> FlowError {
    let message = match error {
        EvalError::InputInvalid { input } => format!("the input '{input}' is not valid for the table"),
        EvalError::NoMatch => "no row of the decision table matches".to_owned(),
        EvalError::Ambiguous { rows } => format!("more than one row of the decision table matches: rows {rows:?}"),
        EvalError::Limit => "the decision table exceeded its evaluation limit".to_owned(),
    };
    FlowError::new(error.code(), message)
}

impl Prepared for Call {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let (Some(name), Some(inputs)) = (
                self.parameters.get("table").and_then(Value::as_str),
                self.parameters.get("inputs").and_then(Value::as_object),
            ) else {
                return Err(FlowError::new(
                    errors::PARAMETERS_INVALID,
                    "table is a decision table's name and inputs an object",
                ));
            };
            if let Some(unknown) = self
                .parameters
                .keys()
                .find(|k| !["table", "inputs"].contains(&k.as_str()))
            {
                return Err(FlowError::new(
                    errors::PARAMETERS_INVALID,
                    format!("'{unknown}' is not a parameter"),
                ));
            }
            let view = self
                .settings
                .tenant(tx.tenant())
                .await
                .map_err(|_| FlowError::new(errors::TASK_FAILED, "decision settings could not be read"))?;
            let limits = core_metadata::decisions::limits_of(&view);
            let loaded = core_metadata::decisions::load(tx, name, &limits, CurrencyTable::current())
                .await
                .map_err(|_| FlowError::new(errors::TASK_FAILED, "the decision table could not be read"))?
                .ok_or_else(|| FlowError::new("Decision.NotFound", format!("no decision table '{name}'")))?;
            let outcome = loaded.table.evaluate(inputs).map_err(|e| refused(&e))?;
            let mut output = outcome.to_json();
            output["meta"] = json!({"table": name, "version": loaded.version});
            Ok(StepAnswer {
                output,
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}
