//! The `job-types` catalog as the scheduler, the runs and the hooks read it (spec p3/01 C2,
//! C11, C12, C16), and the names this crate shares.

use std::time::Duration;

use core_catalogs::json_schema::{self, Violation};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use kn_db::TenantId;
use kn_jobs::JobPolicy;
use serde_json::Value;

/// The catalog.
pub const JOB_TYPES: &str = "job-types";
/// The config type.
pub const SCHEDULED_JOBS: &str = "scheduled-jobs";
/// The run log.
pub const JOB_RUNS: &str = "job-runs";
/// The queue job of one run: payload `{"runId": "<id>"}`.
pub const RUN_KIND: &str = "core.job-run";

/// The principal a type's runs act as (C16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunsAs {
    /// The platform: a row may not name `runAs`.
    System,
    /// The scheduled job's `runAs` user.
    User,
}

/// One `job-types` row.
#[derive(Clone, Debug, PartialEq)]
pub struct JobType {
    /// Its key.
    pub key: String,
    /// `core`, or `module:<id>` for a type the module runs through the job port (spec p3/04
    /// C15).
    pub owner: String,
    /// Where a row may schedule it: `tenant`, `platform`.
    pub scopes: Vec<String>,
    /// Its principal.
    pub runs_as: RunsAs,
    /// The JSON Schema of the parameters.
    pub parameters_schema: Value,
    /// How long a run may take.
    pub timeout: Duration,
    /// Attempts in all, at least 1.
    pub max_attempts: u32,
    /// The wait before the second attempt, doubled for each after.
    pub backoff: Duration,
    /// Whether a schedule may fan it out over the nodes of a type (kn-dev spec p9/06 R22).
    pub fan_out: bool,
}

impl JobType {
    /// The module that runs it, for a `module:<id>` type.
    pub fn module(&self) -> Option<&str> {
        self.owner.strip_prefix("module:")
    }

    /// Whether a tenant row may schedule it.
    pub fn tenant_schedulable(&self) -> bool {
        self.scopes.iter().any(|s| s == "tenant")
    }

    /// The queue policy of a run: the type's retry, and the least of the type's timeout, the
    /// row's and the ceiling `jobs.max-timeout-seconds` (C11).
    pub fn policy(&self, row_timeout: Option<Duration>, ceiling: Duration) -> JobPolicy {
        let timeout = row_timeout
            .map_or(self.timeout, |row| row.min(self.timeout))
            .min(ceiling)
            .max(Duration::from_secs(1));
        JobPolicy {
            max_attempts: self.max_attempts.max(1),
            backoff: self.backoff,
            timeout,
        }
    }
}

const SELECT: &str = "SELECT key, owner, scopes, runs_as, parameters_schema, timeout_seconds, retry, fan_out \
                      FROM job_type WHERE tenant_id = $1 AND key = $2";

type Row = (String, String, Value, String, Value, i32, Value, bool);

/// The type `key` of `tenant`'s catalog.
pub async fn find<'e, E>(conn: E, tenant: TenantId, key: &str) -> Result<Option<JobType>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    let row: Option<Row> = sqlx::query_as(SELECT)
        .bind(tenant.as_uuid())
        .bind(key)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(from_row))
}

fn from_row((key, owner, scopes, runs_as, parameters_schema, timeout_seconds, retry, fan_out): Row) -> JobType {
    let seconds = |value: Option<&Value>| value.and_then(Value::as_u64).unwrap_or(0);
    JobType {
        key,
        owner,
        scopes: scopes
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
        runs_as: if runs_as == "user" {
            RunsAs::User
        } else {
            RunsAs::System
        },
        parameters_schema,
        timeout: Duration::from_secs(u64::try_from(timeout_seconds).unwrap_or(1)),
        max_attempts: u32::try_from(seconds(retry.get("maxAttempts")).max(1)).unwrap_or(1),
        backoff: Duration::from_secs(seconds(retry.get("backoffSeconds"))),
        fan_out,
    }
}

/// Every problem of `value` under `schema` (a type's `parametersSchema`), each at its pointer
/// below the parameters, with its constraint code: the platform's JSON Schema subset.
pub fn parameter_violations(schema: &Value, value: &Value) -> Vec<Violation> {
    json_schema::validate(schema, value, DEFAULT_REGEX_BACKTRACK_LIMIT)
}

/// Whether `value` passes `schema`; the first problem otherwise (a run's check, C3).
pub fn check_parameters(schema: &Value, value: &Value) -> Result<(), String> {
    match parameter_violations(schema, value).first() {
        None => Ok(()),
        Some(v) => Err(format!(
            "{} ({}) at {}",
            v.message,
            v.code,
            if v.path.is_empty() { "/" } else { &v.path }
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn retention() -> JobType {
        from_row((
            "core.job-runs.retention".into(),
            "core".into(),
            json!(["tenant"]),
            "system".into(),
            json!({"type": "object", "additionalProperties": false}),
            600,
            json!({"maxAttempts": 3, "backoffSeconds": 60}),
            false,
        ))
    }

    #[test]
    fn a_runs_timeout_is_the_least_of_type_row_and_ceiling() {
        let t = retention();
        assert_eq!(t.runs_as, RunsAs::System);
        assert!(t.tenant_schedulable());
        assert_eq!(t.module(), None);
        let hour = Duration::from_secs(3600);
        assert_eq!(t.policy(None, hour).timeout, Duration::from_secs(600));
        assert_eq!(
            t.policy(Some(Duration::from_secs(30)), hour).timeout,
            Duration::from_secs(30)
        );
        assert_eq!(
            t.policy(Some(Duration::from_secs(900)), hour).timeout,
            Duration::from_secs(600)
        );
        assert_eq!(t.policy(None, Duration::from_secs(60)).timeout, Duration::from_secs(60));
        let policy = t.policy(None, hour);
        assert_eq!((policy.max_attempts, policy.backoff), (3, Duration::from_secs(60)));
    }

    #[test]
    fn parameters_are_checked_against_the_schema() {
        let schema = retention().parameters_schema;
        assert!(check_parameters(&schema, &json!({})).is_ok());
        assert!(check_parameters(&schema, &json!({"dryRun": "yes"})).is_err());
        assert!(check_parameters(&schema, &json!([])).is_err());
    }
}
