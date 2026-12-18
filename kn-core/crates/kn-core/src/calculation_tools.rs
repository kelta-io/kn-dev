//! The flow tools `calculation.run` and `calculation.close` (kn-dev spec p10/06 R33): a step
//! creates a run, or closes a calculated one, as the flow run's identity. `prepare` builds the
//! identity before the step's transaction; `call` runs in the step's savepoint, so the run (and
//! its plan job) commit with the step or not at all and a resumed step never makes a second run.

use std::sync::Arc;

use core_api::{ApiError, Gate as _};
use core_authz::records::Identity;
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::NodeContext;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::calculations::create::{Creator, Request, create};
use crate::calculations::{CalcSettings, Calculations, acting, audit, routes, store};

/// `calculation.run`.
pub const RUN: &str = "calculation.run";
/// `calculation.close`.
pub const CLOSE: &str = "calculation.close";

/// The body or the run is not valid.
pub const INVALID: &str = "Calculation.Invalid";
/// The run's identity may not use the kind.
pub const FORBIDDEN: &str = "Calculation.Forbidden";
/// No such kind or run.
pub const NOT_FOUND: &str = "Calculation.NotFound";
/// A version of the key is live, or the run is not in a state that allows the call.
pub const CONFLICT: &str = "Calculation.Conflict";

/// The tool of `key`, one of [`RUN`], [`CLOSE`].
///
/// # Panics
/// On another key.
pub fn tool(key: &str, state: Calculations) -> Arc<dyn StepTool> {
    match key {
        RUN => Arc::new(CalcTool { state, close: false }),
        CLOSE => Arc::new(CalcTool { state, close: true }),
        other => panic!("{other} is not a calculation tool"),
    }
}

fn refusal(error: &ApiError) -> FlowError {
    let name = match error.status().as_u16() {
        400 | 422 => INVALID,
        401 | 403 => FORBIDDEN,
        404 => NOT_FOUND,
        409 => CONFLICT,
        _ => errors::TASK_FAILED,
    };
    FlowError::new(name, error.code().to_owned())
}

struct CalcTool {
    state: Calculations,
    close: bool,
}

struct Ready {
    state: Calculations,
    identity: Identity,
    user: Uuid,
    via: Option<Uuid>,
    context: NodeContext,
    correlation: Uuid,
    close: bool,
    parameters: Value,
}

impl StepTool for CalcTool {
    fn wait_for(&self, output: &Value) -> Option<Uuid> {
        if self.close {
            return None;
        }
        output
            .get("run")
            .and_then(Value::as_str)
            .and_then(core_api::body::stored_uuid)
    }

    fn settled<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        target: Uuid,
    ) -> BoxFuture<'a, Result<Option<Result<Value, FlowError>>, sqlx::Error>> {
        Box::pin(async move {
            let Some(run) = store::get_run(tx, target).await? else {
                return Ok(Some(Err(FlowError::new(
                    NOT_FOUND,
                    "The calculation run is unavailable",
                ))));
            };
            Ok(match run.status.as_str() {
                "CALCULATED" | "CLOSED" => Some(Ok(output(&self.state, &run))),
                "FAILED" => Some(Err(FlowError::new(
                    "Calculation.Failed",
                    run.error_code.unwrap_or_else(|| "CALCULATION_FAILED".to_owned()),
                ))),
                "CANCELLED" => Some(Err(FlowError::new(
                    "Calculation.Cancelled",
                    run.reason.unwrap_or_else(|| "The calculation was cancelled".to_owned()),
                ))),
                _ => None,
            })
        })
    }

    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let unavailable =
                || FlowError::new(crate::record_tools::ACTOR_UNAVAILABLE, "the run has no user to act as");
            let user = call.actor.ok_or_else(unavailable)?;
            let context = call.context.ok_or_else(unavailable)?;
            let binding = context.assignment().map(|assignment| kn_service::assertion::Binding {
                node: context.node(),
                assignment,
            });
            let identity = crate::record_tools::run_identity_for_documents(
                &self.state.records,
                call.tenant.id(),
                user,
                call.actor_via,
                binding,
            )
            .ok_or_else(unavailable)?;
            crate::record_tools::spend(&self.state.records, call.tenant, user, Some(context.node())).await?;
            let ready: Box<dyn Prepared + 'a> = Box::new(Ready {
                state: self.state.clone(),
                identity,
                user,
                via: call.actor_via,
                context,
                correlation: call.root_run_id,
                close: self.close,
                parameters: call.parameters.clone(),
            });
            Ok(ready)
        }
        .boxed()
    }
}

fn output(state: &Calculations, run: &store::Run) -> Value {
    json!({
        "run": state.records.wire_id(crate::calculations::CALCULATION_RUNS, run.id),
        "version": run.version, "status": run.status,
        "subjectsTotal": run.subjects_total, "subjectsSucceeded": run.subjects_succeeded,
        "subjectsFailed": run.subjects_failed,
    })
}

impl Ready {
    fn text(&self, name: &str) -> Option<String> {
        self.parameters.get(name).and_then(Value::as_str).map(str::to_owned)
    }

    fn actor(&self, tx: &TenantTx<'_>) -> core_metadata::Actor {
        core_metadata::Actor::User {
            tenant_id: tx.tenant(),
            user_id: self.user,
            via: self.via,
            credential: None,
        }
    }

    async fn allowed(&self, tx: &mut TenantTx<'_>, permission: &str) -> Result<(), FlowError> {
        match acting::permitted(&self.state.records, &self.identity, tx, permission).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(FlowError::new(FORBIDDEN, "the run may not use this calculation kind")),
            Err(_) => Err(FlowError::new(errors::TASK_FAILED, "authorization is converging")),
        }
    }

    async fn run(&self, tx: &mut TenantTx<'_>) -> Result<StepAnswer, FlowError> {
        let invalid = |m: &str| FlowError::new(errors::PARAMETERS_INVALID, format!("the parameters need {m}"));
        let request = Request {
            kind: self.text("kind").ok_or_else(|| invalid("kind"))?,
            key: self.text("key").ok_or_else(|| invalid("key"))?,
            mode: "CALCULATE".to_owned(),
            as_of: self.text("asOf"),
            params: self.parameters.get("params").cloned().unwrap_or_else(|| json!({})),
            subjects: self.parameters.get("subjects").cloned().unwrap_or(Value::Null),
            failure_policy: self
                .parameters
                .get("failurePolicy")
                .cloned()
                .unwrap_or_else(|| json!({"mode": "stop"})),
            reason: self.text("reason"),
            verifies: None,
            snapshot_from: None,
        };
        let kind = store::kind(tx, &request.kind)
            .await
            .map_err(|e| refusal(&ApiError::internal(&e)))?
            .ok_or_else(|| FlowError::new(NOT_FOUND, "no such calculation kind"))?;
        self.allowed(tx, &kind.permission).await?;
        let limits = CalcSettings::of(self.state.records.settings(), tx.tenant()).await;
        let creator = Creator {
            user: self.user,
            identity: &self.identity,
            context: &self.context,
            permitted: true,
        };
        let run = create(&self.state, tx, &creator, &request, &limits)
            .await
            .map_err(|e| refusal(&e))?;
        let actor = self.actor(tx);
        let receipt = audit::record(
            &self.state,
            tx,
            &actor,
            &self.correlation.to_string(),
            None,
            "calculation-run.created",
            &run,
            &json!({"kind": run.kind, "key": run.key, "version": run.version, "mode": run.mode}),
        )
        .await
        .map_err(|e| refusal(&e))?;
        Ok(StepAnswer {
            output: output(&self.state, &run),
            pending: vec![receipt],
        })
    }

    async fn close(&self, tx: &mut TenantTx<'_>) -> Result<StepAnswer, FlowError> {
        let id = self
            .text("run")
            .and_then(|s| core_api::body::stored_uuid(&s))
            .ok_or_else(|| FlowError::new(errors::PARAMETERS_INVALID, "the parameters need run"))?;
        let internal = |e: sqlx::Error| refusal(&ApiError::internal(&e));
        let seen = store::get_run(tx, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| FlowError::new(NOT_FOUND, "no such calculation run"))?;
        let permission = store::permissions(tx, std::slice::from_ref(&seen.kind))
            .await
            .map_err(internal)?
            .remove(&seen.kind)
            .unwrap_or_else(|| "RUN_CALCULATIONS".to_owned());
        self.allowed(tx, &permission).await?;
        let run = store::lock_run(tx, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| FlowError::new(NOT_FOUND, "no such calculation run"))?;
        let actor = self.actor(tx);
        let caller = self
            .state
            .records
            .gate()
            .caller(&self.identity, tx)
            .await
            .map_err(|e| refusal(&e))?;
        let receipt = routes::close_in(
            &self.state,
            tx,
            (&caller, &actor),
            &self.correlation.to_string(),
            &run,
            None,
        )
        .await
        .map_err(|e| refusal(&e))?;
        Ok(StepAnswer {
            output: json!({"run": run.id.to_string(), "status": "CLOSED"}),
            pending: vec![receipt],
        })
    }
}

impl Prepared for Ready {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            if self.close {
                self.close(tx).await
            } else {
                self.run(tx).await
            }
        }
        .boxed()
    }
}
