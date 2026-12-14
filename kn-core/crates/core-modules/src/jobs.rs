//! The job call (kn-dev spec p4/04 C17, C18, Annex B): a run of a job type owned by `module:<id>`
//! that no core handler and no port takes runs in the tenant's install of the module. Core's
//! scheduler and queue own the run; [`JobCalls`] makes one attempt of it:
//!
//! 1. One short `TenantTx` reads the install, its breaker, its version and its resolved settings
//!    ([`admission::load`]) and commits. No install is `TARGET_MISSING`.
//! 2. Admission ([`admission::admit`]): an install that is not `active` ends the run `SKIPPED`
//!    with reason `MODULE_NOT_ACTIVE`, a scheduled slot and a run now alike; a degraded install is
//!    a transient failure (`MODULE_UNAVAILABLE`), so the type's retry may run it once the module
//!    recovers.
//! 3. `POST {baseUrl}/jobs/{key}`, signed as [`CallKind::ScheduleRun`] with the principal token
//!    and no `caller`. `Idempotency-Key` is the run's id, the same on every attempt. The body is
//!    kn-protocol's `job-call.v1`. The deadline is the least of the job's `timeoutMs` and the
//!    time the run has left (rule 8).
//! 4. The outcome counts for the breaker ([`health::count`], C29), and [`answer`] maps it to the
//!    run's end.
//!
//! A module with a non-withdrawn distribution version runs its `native` jobs there instead
//! (kn-dev spec p4/07 C14, C21): at its native address ([`crate::native`]), admitted by C17 there
//! (not deployed is a transient `MODULE_UNAVAILABLE`), with the same body (`settings: {}`), the
//! same `Idempotency-Key` and the same answer mapping.
//!
//! Nothing is cached between calls: a disable, an upgrade or a settings change on one replica
//! holds for the next call on every replica.

use std::time::{Duration, Instant};

use core_jobs::run::{MAX_OUTPUT_KEY, ModuleJobs, TypeFailure, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http::Method;
use kn_db::TenantScope;
use kn_egress::EgressError;
use serde_json::{Value, json};

use crate::admission::{self, InstallCall, Refusal};
use crate::api::ModulesState;
use crate::call::{self, Body, CallError, CallKind, ModuleRequest};
use crate::contributors::jobs::{self as manifest_jobs, Job};
use crate::health::{self, Breaker, Monitor, Subject};
use crate::native;

/// The metric label of a job call.
const KIND: &str = "job";

/// The code of an answer that is not `200 {"output": <object>}` (a job has no async form).
pub const ANSWER_INVALID: &str = health::MODULE_ANSWER_INVALID;

/// The run's code when the tenant has no install of the module, or the installed version no
/// longer declares the job.
pub const TARGET_MISSING: &str = "TARGET_MISSING";

/// The run's transient code when a native job is not admitted (kn-dev spec p4/07 C17), as a
/// degraded install's (spec p4/04 C18).
pub const MODULE_UNAVAILABLE: &str = "MODULE_UNAVAILABLE";

/// The default of `jobs.run.max-output-bytes`, as core-jobs reads it.
const MAX_OUTPUT_DEFAULT: u64 = 4096;

/// Answer bytes read beyond the output's ceiling: the `{"output": …}` wrapper and its whitespace.
const WRAPPER_BYTES: usize = 256;

/// The most answer bytes ever read, whatever the setting says.
const MAX_ANSWER_BYTES: usize = 1_048_576;

/// The caller of a module's jobs in a tenant's install.
#[derive(Clone)]
pub struct JobCalls {
    state: ModulesState,
}

impl std::fmt::Debug for JobCalls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobCalls").finish_non_exhaustive()
    }
}

/// The job's manifest key from its `job-types` key `<moduleId>.<key>`.
fn job_key<'a>(module: &str, job_type: &'a str) -> Option<&'a str> {
    job_type
        .strip_prefix(module)
        .and_then(|rest| rest.strip_prefix('.'))
        .filter(|key| !key.is_empty())
}

/// What a refusal at admission is to the run (C18).
fn refused(refusal: &Refusal) -> TypeFailure {
    match refusal {
        Refusal::NotActive => TypeFailure::Skipped { reason: refusal.code() },
        Refusal::Degraded { .. } => TypeFailure::Transient(refusal.code().to_owned()),
        Refusal::NotConsented => TypeFailure::Failed(refusal.code().to_owned()),
    }
}

/// The run's end from the call's outcome (C17): `200 {"output": <object>}` is the output; a
/// `4xx` is final with the module's first error code, or the status; a `5xx`, the deadline, a
/// transport failure, no token and no signing key are transient; `202`, any other status and a
/// malformed `200` are final `MODULE_ANSWER_INVALID`.
pub fn answer(sent: &Result<kn_egress::Response, CallError>) -> Result<TypeOutput, TypeFailure> {
    let response = match sent {
        Ok(response) => response,
        Err(
            error @ (CallError::Token
            | CallError::Signing
            | CallError::Egress(EgressError::Unreachable | EgressError::Timeout | EgressError::Tls)),
        ) => return Err(TypeFailure::Transient(error.code().to_owned())),
        Err(CallError::Egress(EgressError::TooLarge | EgressError::Protocol)) => {
            return Err(TypeFailure::Failed(ANSWER_INVALID.to_owned()));
        }
        Err(error) => return Err(TypeFailure::Failed(error.code().to_owned())),
    };
    let status = response.status;
    if status.is_server_error() {
        return Err(TypeFailure::Transient(format!("HTTP {}", status.as_u16())));
    }
    if status.is_client_error() {
        let code = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|body| {
                body.pointer("/errors/0/code")
                    .and_then(Value::as_str)
                    .filter(|code| !code.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        return Err(TypeFailure::Failed(code));
    }
    if status.as_u16() != 200 {
        return Err(TypeFailure::Failed(ANSWER_INVALID.to_owned()));
    }
    serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|mut body| body.get_mut("output").map(Value::take))
        .filter(Value::is_object)
        .map(|output| TypeOutput { output, dry_run: None })
        .ok_or_else(|| TypeFailure::Failed(ANSWER_INVALID.to_owned()))
}

/// The metric's outcome label.
fn outcome(result: &Result<TypeOutput, TypeFailure>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(TypeFailure::Transient(_)) => "transient",
        Err(_) => "failed",
    }
}

/// The call's deadline: the least of the job's `timeoutMs` and the time the run has left, at
/// least 1 ms.
fn deadline(job: &Job, run_deadline: tokio::time::Instant) -> Duration {
    let left = run_deadline.saturating_duration_since(tokio::time::Instant::now());
    Duration::from_millis(job.timeout_ms)
        .min(left)
        .max(Duration::from_millis(1))
}

/// The body of the call (kn-protocol `job-call.v1`).
fn body(job: &Job, run: &TypeRun<'_>, settings: &Value, timeout: Duration) -> Value {
    let object = |value: &Value| if value.is_object() { value.clone() } else { json!({}) };
    json!({
        "runId": run.run_id,
        "job": job.key,
        "dueAt": run.due_at.to_string(),
        "attempt": run.attempt.max(1),
        "parameters": object(run.parameters),
        "settings": object(settings),
        "timeoutMs": u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX).max(1),
    })
}

impl JobCalls {
    /// The caller on `state`: its invocation parts give the call client and the tenants. Without
    /// a call client every call is a transient `MODULE_SIGNING_UNAVAILABLE`.
    pub fn new(state: ModulesState) -> Self {
        Self { state }
    }

    /// What one call reads, in its own short transaction (C3).
    async fn load(&self, scope: &TenantScope, module: &str) -> Result<Option<InstallCall>, TypeFailure> {
        let transient =
            |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("the install could not be read: {e}"));
        let mut tx = self
            .state
            .db()
            .begin_tenant(scope, kn_db::NodeBinding::root("core-modules:jobs"))
            .await
            .map_err(|e| transient(&e))?;
        let install = admission::load(&self.state, &mut tx, module)
            .await
            .map_err(|e| transient(&e))?;
        tx.commit().await.map_err(|e| transient(&e))?;
        Ok(install)
    }

    /// The most answer bytes read for `scope`: its `jobs.run.max-output-bytes` and the wrapper.
    async fn max_body(&self, scope: &TenantScope) -> usize {
        let settings = self.state.settings();
        let platform = settings.platform().u64_or(MAX_OUTPUT_KEY, MAX_OUTPUT_DEFAULT);
        let limit = match settings.tenant(scope.id()).await {
            Ok(view) => view.u64_or(MAX_OUTPUT_KEY, platform),
            Err(_) => platform,
        };
        usize::try_from(limit)
            .unwrap_or(MAX_ANSWER_BYTES)
            .saturating_add(WRAPPER_BYTES)
            .min(MAX_ANSWER_BYTES)
    }

    /// The signed `POST {baseUrl}/jobs/{key}`, under its deadline twice: the client's limits and
    /// an outer timeout (rule 8).
    async fn send(
        &self,
        run: &TypeRun<'_>,
        install: &InstallCall,
        job: &Job,
    ) -> Result<kn_egress::Response, CallError> {
        let parts = self.state.invocation.as_deref();
        let Some(calls) = parts.and_then(|parts| parts.calls.as_ref()) else {
            return Err(CallError::Signing);
        };
        let slug = parts
            .and_then(|parts| parts.tenants.get(run.tenant.id()))
            .map(|tenant| tenant.slug.clone());
        let (Some(slug), Some(base_url)) = (slug, install.version.base_url.as_deref()) else {
            return Err(CallError::Invalid);
        };
        let timeout = deadline(job, run.deadline);
        let bytes = serde_json::to_vec(&body(job, run, &install.settings, timeout)).map_err(|_| CallError::Invalid)?;
        let key = run.run_id.to_string();
        let path = format!("/jobs/{}", job.key);
        let target = call::Install {
            id: install.install.id,
            principal: install.install.principal_id,
            tenant_id: run.tenant.id().as_uuid(),
            tenant_slug: &slug,
            base_url,
        };
        let request = ModuleRequest {
            kind: CallKind::ScheduleRun,
            method: Method::POST,
            path: &path,
            query: None,
            body: Some(Body {
                content_type: "application/json",
                bytes: bytes.into(),
            }),
            idempotency_key: Some(&key),
            caller: None,
            traceparent: None,
        };
        let connect = Breaker::read(&self.state.settings().platform()).connect;
        let limits = kn_egress::Limits {
            connect: connect.min(timeout),
            total: timeout,
            max_body: self.max_body(run.tenant).await,
        };
        tokio::time::timeout(timeout + Duration::from_secs(1), calls.send(&target, request, limits))
            .await
            .unwrap_or(Err(CallError::Egress(EgressError::Timeout)))
    }

    /// C14–C17 of kn-dev spec p4/07: one attempt of `run` of a distribution module's native job,
    /// at its native address. Not admitted (C17) is transient `MODULE_UNAVAILABLE`: the type's
    /// retry may run it once the module is deployed. No install, breaker or principal token, and
    /// `settings: {}`.
    async fn native(
        &self,
        module: &str,
        job_type: &str,
        run: TypeRun<'_>,
        version: &crate::store::Version,
    ) -> Result<TypeOutput, TypeFailure> {
        let key = job_key(module, job_type);
        let job = key
            .zip(version.manifest.as_ref())
            .and_then(|(key, manifest)| manifest_jobs::find(manifest, key))
            .filter(|job| job.runtime == "native");
        let Some(job) = job else {
            return Err(TypeFailure::Refused {
                code: TARGET_MISSING,
                detail: format!(
                    "module {module} version {} declares no native job for type {job_type}",
                    version.version
                ),
            });
        };
        let not_deployed = || TypeFailure::Transient(MODULE_UNAVAILABLE.to_owned());
        native::admit(
            self.state.native(),
            Some(version),
            module,
            native::Capability::Job(&job.key),
        )
        .map_err(|_| not_deployed())?;
        let (Some(client), Some(tenant)) = (
            self.state.native(),
            self.state
                .tenants()
                .and_then(|tenants| tenants.get(run.tenant.id()))
                .filter(|tenant| tenant.is_routable()),
        ) else {
            return Err(not_deployed());
        };
        let timeout = deadline(&job, run.deadline);
        let bytes = serde_json::to_vec(&body(&job, &run, &json!({}), timeout))
            .map_err(|_| TypeFailure::Failed(CallError::Invalid.code().to_owned()))?;
        let idempotency = run.run_id.to_string();
        let path = format!("/jobs/{}", job.key);
        let request = native::NativeRequest {
            module_id: module,
            scope: native::Scope::Tenant {
                id: run.tenant.id().as_uuid(),
                slug: &tenant.slug,
            },
            method: Method::POST,
            path: &path,
            query: None,
            body: Some(Body {
                content_type: "application/json",
                bytes: bytes.into(),
            }),
            idempotency_key: Some(&idempotency),
            caller: None,
            traceparent: None,
            route: None,
            headers: Vec::new(),
        };
        let connect = Breaker::read(&self.state.settings().platform()).connect;
        let limits = kn_egress::Limits {
            connect: connect.min(timeout),
            total: timeout,
            max_body: self.max_body(run.tenant).await,
        };
        let started = Instant::now();
        let sent = tokio::time::timeout(timeout + Duration::from_secs(1), client.send(request, limits))
            .await
            .unwrap_or(Err(CallError::Egress(EgressError::Timeout)));
        let result = answer(&sent);
        crate::metrics::call(KIND, outcome(&result), started.elapsed());
        if let Err(failure) = &result {
            tracing::debug!(module, job_type, run = %run.run_id, ?failure, "a native job call failed");
        }
        result
    }

    /// One attempt of `run`, of type `job_type`: at the native address of a distribution module
    /// (kn-dev spec p4/07 C14), else in the tenant's install of `module`.
    async fn call(&self, module: &str, job_type: &str, run: TypeRun<'_>) -> Result<TypeOutput, TypeFailure> {
        let missing = |detail: String| TypeFailure::Refused {
            code: TARGET_MISSING,
            detail,
        };
        let distribution = native::distribution(&self.state, module)
            .await
            .map_err(|e| TypeFailure::Transient(format!("the registry could not be read: {e}")))?;
        if let Some(version) = distribution {
            return self.native(module, job_type, run, &version).await;
        }
        let Some(install) = self.load(run.tenant, module).await? else {
            return Err(missing(format!("module {module} is not installed")));
        };
        if let Err(refusal) = admission::admit(&install) {
            tracing::debug!(module, job_type, run = %run.run_id, code = refusal.code(), "a job call was refused at admission");
            return Err(refused(&refusal));
        }
        let job = job_key(module, job_type).and_then(|key| manifest_jobs::find(install.manifest(), key));
        let Some(job) = job else {
            return Err(missing(format!(
                "module {module} version {} declares no job for type {job_type}",
                install.install.version
            )));
        };

        let started = Instant::now();
        let sent = self.send(&run, &install, &job).await;
        let recorded = Monitor::new(self.state.clone())
            .record(
                run.tenant,
                Subject::of(&install.install),
                install.had_failures(),
                health::count(&sent),
            )
            .await;
        if let Err(error) = recorded {
            tracing::warn!(module, install = %install.install.id, %error, "a job call's outcome was not recorded on the breaker");
        }
        let result = answer(&sent);
        crate::metrics::call(KIND, outcome(&result), started.elapsed());
        if let Err(failure) = &result {
            tracing::debug!(module, job_type, run = %run.run_id, ?failure, "a job call failed");
        }
        result
    }
}

impl ModuleJobs for JobCalls {
    fn run<'a>(
        &'a self,
        module: &'a str,
        job_type: &'a str,
        run: TypeRun<'a>,
    ) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        self.call(module, job_type, run).boxed()
    }
}

#[cfg(test)]
mod tests {
    use http::{HeaderMap, StatusCode};

    use super::*;

    fn response(status: u16, body: &str) -> Result<kn_egress::Response, CallError> {
        Ok(kn_egress::Response {
            status: StatusCode::from_u16(status).unwrap(),
            headers: HeaderMap::new(),
            body: body.to_owned().into(),
        })
    }

    fn failed(code: &str) -> Result<TypeOutput, TypeFailure> {
        Err(TypeFailure::Failed(code.to_owned()))
    }

    fn transient(code: &str) -> Result<TypeOutput, TypeFailure> {
        Err(TypeFailure::Transient(code.to_owned()))
    }

    /// C17: the module's answer, or its absence, as the run's end.
    #[test]
    fn answer_mapping() {
        assert_eq!(
            answer(&response(200, r#"{"output": {"rows": 42, "dryRun": true}}"#)),
            Ok(TypeOutput {
                output: json!({"rows": 42, "dryRun": true}),
                dry_run: None,
            })
        );
        assert_eq!(
            answer(&response(200, r#"{"output": {}}"#)).map(|done| done.output),
            Ok(json!({}))
        );

        // A 4xx is final: the module's first error code, else the status.
        assert_eq!(
            answer(&response(
                422,
                r#"{"errors": [{"status": "422", "code": "SYNC_WINDOW_CLOSED"}, {"code": "SECOND"}]}"#
            )),
            failed("SYNC_WINDOW_CLOSED")
        );
        assert_eq!(answer(&response(404, "not found")), failed("HTTP 404"));
        assert_eq!(
            answer(&response(400, r#"{"errors": [{"code": ""}]}"#)),
            failed("HTTP 400")
        );
        assert_eq!(answer(&response(429, r#"{"errors": []}"#)), failed("HTTP 429"));

        // No usable answer is transient: the type's retry.
        assert_eq!(answer(&response(500, "")), transient("HTTP 500"));
        assert_eq!(
            answer(&response(503, r#"{"errors": [{"code": "BUSY"}]}"#)),
            transient("HTTP 503")
        );
        assert_eq!(
            answer(&Err(CallError::Egress(EgressError::Timeout))),
            transient("TIMEOUT")
        );
        assert_eq!(
            answer(&Err(CallError::Egress(EgressError::Unreachable))),
            transient("UNREACHABLE")
        );
        assert_eq!(
            answer(&Err(CallError::Egress(EgressError::Tls))),
            transient("TLS_FAILED")
        );
        assert_eq!(answer(&Err(CallError::Token)), transient("MODULE_TOKEN_UNAVAILABLE"));
        assert_eq!(
            answer(&Err(CallError::Signing)),
            transient("MODULE_SIGNING_UNAVAILABLE")
        );

        // A job has no async form, and only `200 {"output": <object>}` is an answer.
        assert_eq!(answer(&response(202, r#"{"output": {}}"#)), failed(ANSWER_INVALID));
        assert_eq!(answer(&response(204, "")), failed(ANSWER_INVALID));
        assert_eq!(answer(&response(302, "")), failed(ANSWER_INVALID));
        assert_eq!(answer(&response(200, "")), failed(ANSWER_INVALID));
        assert_eq!(answer(&response(200, "{}")), failed(ANSWER_INVALID));
        assert_eq!(answer(&response(200, r#"{"output": [1]}"#)), failed(ANSWER_INVALID));
        assert_eq!(answer(&response(200, r#"{"output": null}"#)), failed(ANSWER_INVALID));
        assert_eq!(
            answer(&Err(CallError::Egress(EgressError::TooLarge))),
            failed(ANSWER_INVALID)
        );

        // The platform's own refusals are final with their code.
        assert_eq!(answer(&Err(CallError::Invalid)), failed("MODULE_CALL_INVALID"));
        assert_eq!(
            answer(&Err(CallError::Egress(EgressError::Blocked(
                kn_egress::Blocked::Address
            )))),
            failed("DESTINATION_BLOCKED")
        );
    }

    /// C18: an install that is not `active` skips the run with the reason `MODULE_NOT_ACTIVE`; a
    /// degraded one is a transient failure, so the type's retry may still run it; a base URL
    /// nobody consented to is final.
    #[test]
    fn not_active_is_skipped() {
        assert_eq!(
            refused(&Refusal::NotActive),
            TypeFailure::Skipped {
                reason: "MODULE_NOT_ACTIVE"
            }
        );
        assert_eq!(
            refused(&Refusal::Degraded { retry_at: None }),
            TypeFailure::Transient("MODULE_UNAVAILABLE".to_owned())
        );
        assert_eq!(
            refused(&Refusal::NotConsented),
            TypeFailure::Failed("MODULE_NOT_CONSENTED".to_owned())
        );
    }

    #[test]
    fn the_job_key_is_the_type_key_without_its_module() {
        assert_eq!(job_key("acc-example", "acc-example.nightly-sync"), Some("nightly-sync"));
        assert_eq!(job_key("acc", "acc-example.nightly-sync"), None);
        assert_eq!(job_key("acc-example", "acc-example."), None);
        assert_eq!(job_key("acc-example", "other.nightly-sync"), None);
    }

    /// C17: the deadline is the least of the job's `timeoutMs` and the run's remaining timeout,
    /// and the body says it.
    #[tokio::test(start_paused = true)]
    async fn the_deadline_is_the_least_of_the_job_and_the_run() {
        let job = Job {
            key: "nightly-sync".to_owned(),
            runtime: "http".to_owned(),
            timeout_ms: 30_000,
        };
        let now = tokio::time::Instant::now();
        assert_eq!(deadline(&job, now + Duration::from_secs(600)), Duration::from_secs(30));
        assert_eq!(deadline(&job, now + Duration::from_secs(5)), Duration::from_secs(5));
        assert_eq!(deadline(&job, now), Duration::from_millis(1));

        let tenant = TenantScope::new(
            kn_db::TenantId::from_uuid(uuid::Uuid::now_v7()).unwrap(),
            kn_db::SchemaName::parse("tenant_jobs").unwrap(),
        );
        let run = TypeRun {
            tenant: &tenant,
            run_id: uuid::Uuid::now_v7(),
            parameters: &json!({"full": true}),
            run_as: None,
            fan_out: None,
            due_at: jiff::Timestamp::UNIX_EPOCH,
            deadline: now + Duration::from_secs(5),
            attempt: 2,
        };
        let sent = body(&job, &run, &json!({"region": "eu"}), deadline(&job, run.deadline));
        assert_eq!(
            sent,
            json!({
                "runId": run.run_id,
                "job": "nightly-sync",
                "dueAt": "1970-01-01T00:00:00Z",
                "attempt": 2,
                "parameters": {"full": true},
                "settings": {"region": "eu"},
                "timeoutMs": 5000,
            })
        );
        // A resolved settings value that is no object is sent as an empty one (job-call.v1).
        assert_eq!(body(&job, &run, &Value::Null, Duration::ZERO)["settings"], json!({}));
        assert_eq!(body(&job, &run, &Value::Null, Duration::ZERO)["timeoutMs"], json!(1));
    }
}
