//! The engine's `module` dispatch (kn-dev spec p4/04 C3–C7, C10): a flow task whose tool row is
//! `kind: module` calls the tenant's install of the row's module, signed, at
//! `POST {baseUrl}/actions/{key}`.
//!
//! One call, in order: the install, its version's action and its resolved settings are read in
//! one short transaction ([`admission::load`]) and nothing is cached; admission (C27); the
//! action's `permission` against the run's identity (C7); for an async action, the module task
//! row, committed before the call (C10); the signed call (C4); the breaker's count (C29); the
//! answer (C5). Core never repeats a call by itself: a retry is the task's (C6).
//!
//! A module with a non-withdrawn distribution version (kn-dev spec p4/07 C14) runs its `native`
//! actions there, at its native address ([`crate::native`]): admitted by C17 there, with the same
//! body (`settings: {}`), the same permission check and the same answer mapping, and no install,
//! breaker or principal token.

use std::time::{Duration, Instant};

use core_catalogs::json_schema;
use core_flow_runs::module_tasks::{self, NewTask};
use core_flow_runs::{FlowError, ModuleAnswer, ModuleEntry, ModuleTool, ToolCall, errors};
use futures::future::BoxFuture;
use http::Method;
use kn_egress::EgressError;
use kn_jose::call::Caller;
use kn_settings::View;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::admission::{self, InstallCall};
use crate::api::ModulesState;
use crate::call::{self, Body, CallError, CallKind, ModuleRequest};
use crate::contributors::actions::{self as declared, Action};
use crate::health::{self, Breaker, Monitor, Subject};
use crate::native;

/// `modules.actions.max-response-bytes`.
pub const MAX_RESPONSE_BYTES: &str = "modules.actions.max-response-bytes";
/// `modules.tasks.max-duration-seconds`.
pub const TASK_MAX_DURATION_SECONDS: &str = "modules.tasks.max-duration-seconds";
/// `modules.tasks.max-pending-per-install`.
pub const TASK_MAX_PENDING: &str = "modules.tasks.max-pending-per-install";

/// The most bytes of an action's answer (and of a task completion's output), within its range.
pub fn max_response_bytes(platform: &View) -> usize {
    usize::try_from(platform.u64_or(MAX_RESPONSE_BYTES, 1_048_576).clamp(1024, 4_194_304)).unwrap_or(1_048_576)
}

fn task_max_duration(platform: &View) -> Duration {
    Duration::from_secs(platform.u64_or(TASK_MAX_DURATION_SECONDS, 86_400).clamp(60, 604_800))
}

fn task_max_pending(platform: &View) -> u64 {
    platform.u64_or(TASK_MAX_PENDING, 1000).clamp(1, 100_000)
}

fn unavailable(cause: impl std::fmt::Display) -> FlowError {
    FlowError::new(errors::MODULE_UNAVAILABLE, cause.to_string())
}

fn failed(cause: impl std::fmt::Display) -> FlowError {
    FlowError::new(errors::TASK_FAILED, cause.to_string())
}

const BACKTRACK: usize = core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;

/// The first problem of `output` under the row's `outputSchema`, as `(constraint, path)`.
pub fn output_problem(schema: Option<&Value>, output: &Value) -> Option<(&'static str, String)> {
    let schema = schema.filter(|schema| !schema.is_null())?;
    json_schema::validate(schema, output, BACKTRACK)
        .into_iter()
        .next()
        .map(|violation| (violation.code, violation.path))
}

/// C5: what the module's answer makes of the task. `asynchronous` is whether the action declares
/// `async` (only then may it answer `202`).
pub fn answer(
    entry: &ModuleEntry,
    asynchronous: bool,
    sent: &Result<kn_egress::Response, CallError>,
) -> Result<ModuleAnswer, FlowError> {
    let response = match sent {
        Ok(response) => response,
        Err(CallError::Egress(EgressError::Timeout)) => {
            return Err(FlowError::new(
                errors::TIMEOUT,
                "the module did not answer within the call's deadline",
            ));
        }
        // An answer the platform could not read is the module's failure, not an outage.
        Err(CallError::Egress(EgressError::TooLarge)) => {
            return Err(failed(
                "the module's answer is larger than modules.actions.max-response-bytes",
            ));
        }
        Err(CallError::Egress(EgressError::Protocol | EgressError::Request)) => {
            return Err(failed("the module's answer could not be read"));
        }
        Err(CallError::Invalid) => return Err(failed("the action's path is not valid")),
        // No connection, TLS, a blocked destination, no principal token, no signing key.
        Err(error) => return Err(unavailable(error.code())),
    };
    let status = response.status.as_u16();
    match status {
        200 => {}
        202 if asynchronous => return Ok(ModuleAnswer::Accepted),
        202 => return Err(failed("the module answered 202 to an action that is not async")),
        502..=504 => return Err(unavailable(format!("HTTP {status}"))),
        _ => return Err(failed(format!("HTTP {status}"))),
    }
    let malformed = || failed("the module's answer is neither an output nor an error");
    let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(&response.body) else {
        return Err(malformed());
    };
    match (body.remove("output"), body.remove("error")) {
        (Some(output @ Value::Object(_)), None) if body.is_empty() => {
            if let Some((constraint, path)) = output_problem(entry.output_schema.as_ref(), &output) {
                return Err(failed(format!(
                    "the output fails the tool's outputSchema ({constraint} at '{path}')"
                )));
            }
            Ok(ModuleAnswer::Output(output))
        }
        (None, Some(Value::Object(error))) if body.is_empty() => {
            let name = error.get("name").and_then(Value::as_str).ok_or_else(malformed)?;
            if !entry.errors.iter().any(|listed| listed == name) {
                return Err(failed(format!(
                    "the module answered the error {name}, which the tool does not list"
                )));
            }
            Err(match error.get("cause").and_then(Value::as_str) {
                Some(cause) => FlowError::new(name, cause),
                None => FlowError::named(name),
            })
        }
        _ => Err(malformed()),
    }
}

/// C4: the least of the action's deadline and what is left of the task's timeout, at least 1 ms.
pub fn deadline(action: &Action, remaining: Duration) -> Duration {
    Duration::from_millis(action.timeout_ms)
        .min(remaining)
        .max(Duration::from_millis(1))
}

/// C2: the task's timeout in seconds: the timeout as written, else the ceiling, at most the
/// ceiling. The ceiling is the row's `maxTimeoutSeconds`, else the action's bound, and never
/// above the action's bound (`ceil(timeoutMs / 1000)` sync, `async.maxDurationSeconds` async).
pub fn task_seconds(entry: &ModuleEntry, action: &Action) -> u64 {
    let bound = action.bound_seconds();
    let ceiling = entry.max_timeout_seconds.unwrap_or(bound).min(bound);
    entry.timeout_seconds.unwrap_or(ceiling).min(ceiling).max(1)
}

/// C10: how long an async action's task may wait: the least of the action's
/// `async.maxDurationSeconds`, what is left of the task state's timeout, and the platform's limit.
pub fn task_duration(max_duration_seconds: u64, remaining: Duration, limit: Duration) -> Duration {
    Duration::from_secs(max_duration_seconds)
        .min(remaining)
        .min(limit)
        .max(Duration::from_secs(1))
}

/// Annex A's body (kn-protocol `action-call.v1`).
pub fn body(
    entry: &ModuleEntry,
    action: &Action,
    call: &ToolCall<'_>,
    settings: &Value,
    timeout: Duration,
    task: Option<&module_tasks::Task>,
) -> Value {
    let record = call
        .record
        .and_then(Value::as_object)
        .and_then(|record| {
            let kind = record.get("type").and_then(Value::as_str)?;
            let id = record.get("id").and_then(Value::as_str)?;
            Some(json!({"type": kind, "id": id}))
        })
        .unwrap_or(Value::Null);
    let mut body = Map::new();
    body.insert("callId".to_owned(), json!(call.call_id));
    // Kn-dev spec p4/07 C20: the visit, the same for every attempt of one visit of the state.
    body.insert("visitId".to_owned(), json!(entry.visit_id));
    body.insert("action".to_owned(), json!(action.key));
    // Kn-dev spec p5/16 C2: a flow's call is not direct.
    body.insert("direct".to_owned(), json!(false));
    body.insert("runId".to_owned(), json!(call.run_id));
    body.insert("flowId".to_owned(), json!(call.flow_id.unwrap_or_default()));
    body.insert("step".to_owned(), json!(entry.step));
    body.insert("attempt".to_owned(), json!(entry.attempt.max(1)));
    body.insert("record".to_owned(), record);
    body.insert("parameters".to_owned(), call.parameters.clone());
    body.insert("settings".to_owned(), settings.clone());
    body.insert(
        "timeoutMs".to_owned(),
        json!(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX).max(1)),
    );
    if let Some(task) = task {
        body.insert(
            "task".to_owned(),
            json!({"id": task.id, "expiresAt": task.expires().to_string()}),
        );
    }
    Value::Object(body)
}

/// Kn-dev spec p5/16 C2: a direct call's body (kn-protocol `action-call.v1` with `direct: true`):
/// no run, flow or step, attempt 1, no task; `visitId` is the call's id (one call, one visit);
/// `record` the call's named record or `null`.
pub fn direct_body(
    call_id: Uuid,
    action: &Action,
    record: Option<(&str, &str)>,
    parameters: &Value,
    settings: &Value,
    timeout: Duration,
) -> Value {
    let mut body = Map::new();
    body.insert("callId".to_owned(), json!(call_id));
    body.insert("visitId".to_owned(), json!(call_id));
    body.insert("action".to_owned(), json!(action.key));
    body.insert("direct".to_owned(), json!(true));
    body.insert("runId".to_owned(), Value::Null);
    body.insert("flowId".to_owned(), Value::Null);
    body.insert("step".to_owned(), Value::Null);
    body.insert("attempt".to_owned(), json!(1));
    body.insert(
        "record".to_owned(),
        record.map_or(Value::Null, |(kind, id)| json!({"type": kind, "id": id})),
    );
    body.insert("parameters".to_owned(), parameters.clone());
    body.insert("settings".to_owned(), settings.clone());
    body.insert(
        "timeoutMs".to_owned(),
        json!(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX).max(1)),
    );
    Value::Object(body)
}

/// A direct call's outcome (kn-dev spec p5/16 C5): the module's `200` answer.
#[derive(Clone, Debug, PartialEq)]
pub enum DirectOutcome {
    /// `200 {"output"}` within the row's `outputSchema`.
    Output(Value),
    /// `200 {"error"}` with a name the row lists.
    Error {
        /// The name.
        name: String,
        /// The module's cause, if any.
        cause: Option<String>,
    },
}

/// Why a direct call has no outcome (kn-dev spec p5/16 C5), each one HTTP answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectFailure {
    /// The deadline passed: `504 MODULE_TIMEOUT`.
    Timeout,
    /// The module could not be reached: `503 MODULE_UNAVAILABLE` with `meta.reason`
    /// (`unreachable`, `module-status`).
    Unavailable(&'static str),
    /// The module's answer breaks the rules: `502 MODULE_RESPONSE_INVALID` with `meta.status` (a
    /// status other than `200`, `502`, `503` and `504`) or `meta.reason` (`accepted`, `shape`,
    /// `output`, `error-name`, `too-large`).
    Invalid {
        /// The module's status.
        status: Option<u16>,
        /// Why, when the status is not the reason.
        reason: Option<&'static str>,
    },
}

impl DirectFailure {
    fn reason(reason: &'static str) -> Self {
        Self::Invalid {
            status: None,
            reason: Some(reason),
        }
    }

    /// The metric's and the audit's outcome label.
    pub fn outcome(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Unavailable(_) => "unavailable",
            Self::Invalid { .. } => "invalid",
        }
    }
}

/// Kn-dev spec p5/16 C5: spec p4/04 C5's mapping of the module's answer, as HTTP. `entry` is the
/// action's row (its `outputSchema` and `errors`).
///
/// # Errors
/// Why the call has no outcome.
pub fn direct_answer(
    entry: &ModuleEntry,
    sent: &Result<kn_egress::Response, CallError>,
) -> Result<DirectOutcome, DirectFailure> {
    let response = match sent {
        Ok(response) => response,
        Err(CallError::Egress(EgressError::Timeout)) => return Err(DirectFailure::Timeout),
        Err(CallError::Egress(EgressError::TooLarge)) => return Err(DirectFailure::reason("too-large")),
        Err(CallError::Egress(EgressError::Protocol | EgressError::Request)) => {
            return Err(DirectFailure::reason("shape"));
        }
        // No connection, TLS, a blocked destination, no principal token, no signing key, a path
        // the call client refused.
        Err(_) => return Err(DirectFailure::Unavailable("unreachable")),
    };
    let status = response.status.as_u16();
    match status {
        200 => {}
        202 => return Err(DirectFailure::reason("accepted")),
        502..=504 => return Err(DirectFailure::Unavailable("module-status")),
        _ => {
            return Err(DirectFailure::Invalid {
                status: Some(status),
                reason: None,
            });
        }
    }
    let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(&response.body) else {
        return Err(DirectFailure::reason("shape"));
    };
    match (body.remove("output"), body.remove("error")) {
        (Some(output @ Value::Object(_)), None) if body.is_empty() => {
            if output_problem(entry.output_schema.as_ref(), &output).is_some() {
                return Err(DirectFailure::reason("output"));
            }
            Ok(DirectOutcome::Output(output))
        }
        (None, Some(Value::Object(error))) if body.is_empty() => {
            let name = error
                .get("name")
                .and_then(Value::as_str)
                .ok_or(DirectFailure::reason("shape"))?;
            if !entry.errors.iter().any(|listed| listed == name) {
                return Err(DirectFailure::reason("error-name"));
            }
            Ok(DirectOutcome::Error {
                name: name.to_owned(),
                cause: error.get("cause").and_then(Value::as_str).map(str::to_owned),
            })
        }
        _ => Err(DirectFailure::reason("shape")),
    }
}

/// The run's identity, as the call names it and as C7 checks it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Identity {
    user_type: Option<String>,
    profile: Option<Uuid>,
    source: Option<String>,
}

/// `flow_run.actor_source` as the assertion's `caller.source`: who the run acts for, and how.
fn caller_source(actor_source: Option<&str>) -> &'static str {
    match actor_source {
        Some("RUN_AS") => "run_as",
        Some("WRITER") => "owner",
        _ => "initiator",
    }
}

const IDENTITY: &str = "SELECT u.user_type, u.profile_id, r.actor_source FROM flow_run r \
     LEFT JOIN platform_user u ON u.tenant_id = r.tenant_id AND u.id = r.actor_id AND u.status = 'ACTIVE' \
     WHERE r.tenant_id = $1 AND r.id = $2";

/// The module host's side of the flow engine: calls installed modules' actions.
#[derive(Clone)]
pub struct ActionCalls {
    state: ModulesState,
}

impl std::fmt::Debug for ActionCalls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionCalls").finish_non_exhaustive()
    }
}

impl ActionCalls {
    /// The caller on `state` (with its invocation parts: the call client and the tenants).
    pub fn new(state: ModulesState) -> Self {
        Self { state }
    }

    /// C3: the install of `module_id` with what the call needs, and the run's identity, in one
    /// short transaction.
    async fn read(&self, call: &ToolCall<'_>, module_id: &str) -> Result<(Option<InstallCall>, Identity), FlowError> {
        let busy = |e: &dyn std::fmt::Display| {
            tracing::warn!(error = %e, "a module action could not read its install");
            unavailable("the install could not be read")
        };
        let mut tx = self
            .state
            .db()
            .begin_tenant(call.tenant, kn_db::NodeBinding::root("core-modules:actions"))
            .await
            .map_err(|e| busy(&e))?;
        let loaded = admission::load(&self.state, &mut tx, module_id)
            .await
            .map_err(|e| busy(&e))?;
        let row: Option<(Option<String>, Option<Uuid>, Option<String>)> = sqlx::query_as(IDENTITY)
            .bind(call.tenant.id().as_uuid())
            .bind(call.run_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| busy(&e))?;
        tx.commit().await.map_err(|e| busy(&e))?;
        let (user_type, profile, source) = row.unwrap_or_default();
        Ok((
            loaded,
            Identity {
                user_type,
                profile,
                source,
            },
        ))
    }

    /// C7: the run's identity holds the action's permission. No identity, an inactive user and a
    /// converging bundle all refuse.
    fn permitted(&self, call: &ToolCall<'_>, identity: &Identity, permission: &str) -> bool {
        identity
            .profile
            .and_then(|profile| self.state.authz.profile_holds(call.tenant.id(), profile, permission))
            .unwrap_or(false)
    }

    /// C10: the attempt's task, made before the call in its own committed transaction.
    async fn task(
        &self,
        call: &ToolCall<'_>,
        loaded: &InstallCall,
        action: &Action,
        max_duration_seconds: u64,
        remaining: Duration,
    ) -> Result<module_tasks::Task, FlowError> {
        let busy = |e: &dyn std::fmt::Display| {
            tracing::warn!(error = %e, "a module task could not be made");
            unavailable("the module task could not be made")
        };
        let platform = self.state.settings().platform();
        let mut tx = self
            .state
            .db()
            .begin_tenant(call.tenant, kn_db::NodeBinding::root("core-modules:actions"))
            .await
            .map_err(|e| busy(&e))?;
        let new = NewTask {
            install: loaded.install.id,
            action: &action.key,
            run_id: call.run_id,
            step_id: call.step_id,
            call_id: call.call_id,
            expires_in: task_duration(max_duration_seconds, remaining, task_max_duration(&platform)),
        };
        // A repeated step finds its row; only a new task counts against the install's limit.
        let pending = module_tasks::pending_count(&mut tx, loaded.install.id)
            .await
            .map_err(|e| busy(&e))?;
        let (task, made) = module_tasks::create(&mut tx, &new).await.map_err(|e| busy(&e))?;
        if made && pending >= task_max_pending(&platform) {
            // The transaction is dropped, so the new row is rolled back: the limit refused it.
            return Err(unavailable("too many pending tasks"));
        }
        tx.commit().await.map_err(|e| busy(&e))?;
        Ok(task)
    }

    async fn run(&self, entry: &ModuleEntry, call: ToolCall<'_>) -> Result<ModuleAnswer, FlowError> {
        let Some((module_id, action_key)) = declared::split_key(&entry.key) else {
            return Err(failed(format!("{} is not a module tool's key", entry.key)));
        };
        if entry.owner.as_deref() != Some(format!("module:{module_id}").as_str()) {
            return Err(failed(format!("the tool {} is not owned by its module", entry.key)));
        }
        // Kn-dev spec p4/07 C10, C14: a module with a distribution version runs only there, at its
        // native address, never in an install.
        let distribution = native::distribution(&self.state, module_id).await.map_err(|e| {
            tracing::warn!(error = %e, "a module action could not read the registry");
            unavailable("the registry could not be read")
        })?;
        if let Some(version) = distribution {
            return self.native(entry, call, module_id, action_key, &version).await;
        }
        let (loaded, identity) = self.read(&call, module_id).await?;
        let Some(loaded) = loaded else {
            return Err(unavailable("not installed"));
        };
        let Some(action) = declared::find(loaded.manifest(), action_key).filter(|a| a.runtime == "http") else {
            // The row is stale: the next apply removes it.
            return Err(unavailable("no such action"));
        };
        if let Err(refusal) = admission::admit(&loaded) {
            crate::metrics::call("action", "refused", Duration::ZERO);
            return Err(unavailable(refusal.cause()));
        }
        if let Some(permission) = action.permission.as_deref()
            && !self.permitted(&call, &identity, permission)
        {
            crate::metrics::call("action", "forbidden", Duration::ZERO);
            return Err(FlowError::new(
                errors::MODULE_FORBIDDEN,
                format!("the run's identity does not hold {permission}"),
            ));
        }
        let (Some(invocation), Some(base_url)) = (self.state.invocation.as_deref(), loaded.install.base_url.as_deref())
        else {
            return Err(unavailable(CallError::Signing.code()));
        };
        let Some(calls) = invocation.calls.as_ref() else {
            return Err(unavailable(CallError::Signing.code()));
        };
        let Some(tenant) = invocation.tenants.get(call.tenant.id()) else {
            return Err(unavailable("the tenant is not known to this process"));
        };
        // C2, C10: the task's timeout bounds its wait; the engine's deadline bounds this call
        // only, within the step job's own timeout.
        let task_timeout = Duration::from_secs(task_seconds(entry, &action));
        let task = match action.max_duration_seconds {
            Some(max) => Some(self.task(&call, &loaded, &action, max, task_timeout).await?),
            None => None,
        };
        // The task's own row may be final already (a repeated step whose first call completed):
        // the engine takes that outcome; the module is still called with the same key, and
        // treats the repeat as the same call.
        let remaining = call.deadline.saturating_duration_since(tokio::time::Instant::now());
        let timeout = deadline(&action, remaining.min(task_timeout));
        let platform = self.state.settings().platform();
        let policy = Breaker::read(&platform);
        let bytes = serde_json::to_vec(&body(entry, &action, &call, &loaded.settings, timeout, task.as_ref()))
            .map_err(|e| failed(format!("the call's body could not be written: {e}")))?;
        let key = call.call_id.to_string();
        let path = format!("/actions/{}", action.key);
        let target = call::Install {
            id: loaded.install.id,
            principal: loaded.install.principal_id,
            tenant_id: call.tenant.id().as_uuid(),
            tenant_slug: &tenant.slug,
            base_url,
        };
        let request = ModuleRequest {
            kind: CallKind::Action,
            method: Method::POST,
            path: &path,
            query: None,
            body: Some(Body {
                content_type: "application/json",
                bytes: bytes.into(),
            }),
            idempotency_key: Some(&key),
            caller: caller_claim(&call, &identity),
            traceparent: None,
        };
        let limits = kn_egress::Limits {
            connect: policy.connect.min(timeout),
            total: timeout,
            max_body: max_response_bytes(&platform),
        };
        let started = Instant::now();
        let sent = tokio::time::timeout(timeout + Duration::from_secs(1), calls.send(&target, request, limits))
            .await
            .unwrap_or(Err(CallError::Egress(EgressError::Timeout)));
        let duration = started.elapsed();
        let monitor = Monitor::new(self.state.clone());
        if let Err(error) = monitor
            .record(
                call.tenant,
                Subject::of(&loaded.install),
                loaded.had_failures(),
                health::count(&sent),
            )
            .await
        {
            tracing::warn!(install = %loaded.install.id, error = %error, "a module call's outcome was not recorded");
        }
        let answered = answer(entry, action.max_duration_seconds.is_some(), &sent);
        crate::metrics::call("action", outcome(&answered), duration);
        answered
    }
}

impl ActionCalls {
    /// C14–C17 of kn-dev spec p4/07: the action of a distribution module, at its native address.
    /// Admission (C17), the action's `permission` (spec p4/04 C7), then the signed native call
    /// with `settings: {}`; no install, no breaker, no principal token.
    async fn native(
        &self,
        entry: &ModuleEntry,
        call: ToolCall<'_>,
        module_id: &str,
        action_key: &str,
        version: &crate::store::Version,
    ) -> Result<ModuleAnswer, FlowError> {
        let not_deployed = || {
            crate::metrics::call("action", "refused", Duration::ZERO);
            unavailable(native::NotDeployed)
        };
        let action = version
            .manifest
            .as_ref()
            .and_then(|manifest| declared::find(manifest, action_key))
            .filter(|action| action.runtime == "native");
        let Some(action) = action else {
            return Err(unavailable("no such action"));
        };
        native::admit(
            self.state.native(),
            Some(version),
            module_id,
            native::Capability::Action(action_key),
        )
        .map_err(|_| not_deployed())?;
        let Some(client) = self.state.native() else {
            return Err(not_deployed());
        };
        let Some(tenant) = self
            .state
            .tenants()
            .and_then(|tenants| tenants.get(call.tenant.id()))
            .filter(|tenant| tenant.is_routable())
        else {
            return Err(not_deployed());
        };
        if action.max_duration_seconds.is_some() {
            // An async action's task belongs to an install; a native module has none.
            return Err(failed("a native action cannot be async"));
        }
        let (_, identity) = self.read(&call, module_id).await?;
        if let Some(permission) = action.permission.as_deref()
            && !self.permitted(&call, &identity, permission)
        {
            crate::metrics::call("action", "forbidden", Duration::ZERO);
            return Err(FlowError::new(
                errors::MODULE_FORBIDDEN,
                format!("the run's identity does not hold {permission}"),
            ));
        }
        let remaining = call.deadline.saturating_duration_since(tokio::time::Instant::now());
        let task_timeout = Duration::from_secs(task_seconds(entry, &action));
        let timeout = deadline(&action, remaining.min(task_timeout));
        let platform = self.state.settings().platform();
        let connect = Breaker::read(&platform).connect;
        let bytes = serde_json::to_vec(&body(entry, &action, &call, &json!({}), timeout, None))
            .map_err(|e| failed(format!("the call's body could not be written: {e}")))?;
        let key = call.call_id.to_string();
        let path = format!("/actions/{}", action.key);
        let request = native::NativeRequest {
            module_id,
            scope: native::Scope::Tenant {
                id: call.tenant.id().as_uuid(),
                slug: &tenant.slug,
            },
            method: Method::POST,
            path: &path,
            query: None,
            body: Some(Body {
                content_type: "application/json",
                bytes: bytes.into(),
            }),
            idempotency_key: Some(&key),
            caller: caller_claim(&call, &identity),
            traceparent: None,
            route: None,
            headers: Vec::new(),
        };
        let limits = kn_egress::Limits {
            connect: connect.min(timeout),
            total: timeout,
            max_body: max_response_bytes(&platform),
        };
        let started = Instant::now();
        let sent = tokio::time::timeout(timeout + Duration::from_secs(1), client.send(request, limits))
            .await
            .unwrap_or(Err(CallError::Egress(EgressError::Timeout)));
        let duration = started.elapsed();
        let answered = answer(entry, false, &sent);
        crate::metrics::call("action", outcome(&answered), duration);
        answered
    }
}

/// The assertion's `caller`: the run's identity, when it has one. Kn-dev spec p9/06 R20, R43: a
/// module task runs only in a root run, and its claim carries that run's binding through
/// [`Caller::bound`] once the engine hands the run's binding to the tool call.
fn caller_claim(call: &ToolCall<'_>, identity: &Identity) -> Option<Caller> {
    call.actor
        .zip(identity.user_type.clone())
        .map(|(actor, user_type)| Caller {
            sub: actor.to_string(),
            user_type,
            source: Some(caller_source(identity.source.as_deref()).to_owned()),
            via: None,
            nid: None,
            aid: None,
        })
}

/// The metric's outcome label of an answer.
fn outcome(answered: &Result<ModuleAnswer, FlowError>) -> &'static str {
    match answered {
        Ok(ModuleAnswer::Output(_)) => "ok",
        Ok(ModuleAnswer::Accepted) => "accepted",
        Err(error) if error.name == errors::MODULE_UNAVAILABLE => "unavailable",
        Err(error) if error.name == errors::TIMEOUT => "timeout",
        Err(error) if error.name == errors::TASK_FAILED => "failed",
        Err(_) => "error",
    }
}

impl ModuleTool for ActionCalls {
    fn call<'a>(
        &'a self,
        entry: &'a ModuleEntry,
        call: ToolCall<'a>,
    ) -> BoxFuture<'a, Result<ModuleAnswer, FlowError>> {
        Box::pin(self.run(entry, call))
    }
}

#[cfg(test)]
mod tests;
