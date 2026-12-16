//! The flow tool `lookup.evaluate` (kn-dev spec p10/05 R28): one lookup of a dated reference
//! collection in the step's own transaction, so a flow, a formula's `LOOKUP` and a rule read the
//! same row. Nothing is written. A refusal is a catchable flow error; no row is `found: false`.

use std::sync::Arc;

use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_metadata::lookups::{self, HostSource};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};

/// The tool's key.
pub const KEY: &str = "lookup.evaluate";

/// The tool, over the host's data for each tenant.
pub fn tool(host: Arc<dyn HostSource>) -> Arc<dyn StepTool> {
    Arc::new(LookupTool { host })
}

struct LookupTool {
    host: Arc<dyn HostSource>,
}

struct Call {
    host: Arc<dyn HostSource>,
    parameters: Map<String, Value>,
}

impl StepTool for LookupTool {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let parameters = call
                .parameters
                .as_object()
                .cloned()
                .ok_or_else(|| FlowError::new(errors::PARAMETERS_INVALID, "the parameters are an object"))?;
            let prepared: Box<dyn Prepared + 'a> = Box::new(Call {
                host: self.host.clone(),
                parameters,
            });
            Ok(prepared)
        }
        .boxed()
    }
}

impl Prepared for Call {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let invalid = |detail: &str| FlowError::new(errors::PARAMETERS_INVALID, detail.to_owned());
            if let Some(unknown) = self
                .parameters
                .keys()
                .find(|k| !["table", "field", "asOf", "keys"].contains(&k.as_str()))
            {
                return Err(invalid(&format!("'{unknown}' is not a parameter")));
            }
            let (Some(table), Some(field), Some(keys)) = (
                self.parameters.get("table").and_then(Value::as_str),
                self.parameters.get("field").and_then(Value::as_str),
                self.parameters.get("keys").and_then(Value::as_object),
            ) else {
                return Err(invalid("table and field are names and keys an object"));
            };
            let as_of = match self.parameters.get("asOf") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text.as_str()),
                Some(_) => return Err(invalid("asOf is a date or an instant as text")),
            };
            let data = self.host.data(tx.tenant()).await;
            match lookups::evaluate_one(tx, &data, table, field, as_of, keys).await {
                Ok(Some(found)) => Ok(StepAnswer {
                    output: json!({"found": true, "value": found.value, "record": found.record}),
                    pending: Vec::new(),
                }),
                Ok(None) => Ok(StepAnswer {
                    output: json!({"found": false, "value": null, "record": null}),
                    pending: Vec::new(),
                }),
                Err(code) => Err(FlowError::new(
                    code,
                    format!("the lookup of '{table}.{field}' was refused"),
                )),
            }
        }
        .boxed()
    }
}
