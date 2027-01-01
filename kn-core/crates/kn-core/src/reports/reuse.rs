//! A run's figures again, for the same person, a few minutes later (kn-dev spec p11/07 R5).
//! **Security path.**
//!
//! A kept result answers only whoever it was made for, and only while the fingerprint of their access
//! (kn-dev spec p11/02 R28) is the one worked out now, in the snapshot of this request. The key says
//! that it is the same question; it decides nothing about access.

use std::collections::BTreeSet;

use core_authz::RecordGate;
use core_reporting::{Clock, RunError};
use kn_db::TenantTx;
use kn_settings::View;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::{Asked, Ready, broken, internal, malformed, refused};
use core_api::error::ApiError;

const MAX_SECONDS: &str = "reports.reuse.max-seconds";

/// `maxAgeSeconds` of a run's body, at most what the workspace allows.
pub(super) fn max_age(sent: Option<Value>, view: &View) -> Result<Option<u64>, ApiError> {
    let Some(sent) = sent else { return Ok(None) };
    let asked = sent.as_u64().filter(|seconds| *seconds > 0).ok_or_else(|| {
        malformed(
            "/data/attributes/maxAgeSeconds",
            "This is a whole number of seconds, at least 1.",
        )
    })?;
    Ok(Some(asked.min(view.u64_or(MAX_SECONDS, 900))).filter(|seconds| *seconds > 0))
}

/// What a run that may be kept is kept as.
pub(super) struct Mark {
    /// The question.
    key: Vec<u8>,
    /// The access.
    fingerprint: Vec<u8>,
    /// How often this workspace's results were forgotten when the run read.
    epoch: i64,
    seconds: u64,
}

/// A kept result, sealed.
pub(super) struct Hit {
    pub(super) run: Uuid,
    pub(super) sealed: Vec<u8>,
}

const EPOCH: &str = "SELECT coalesce((SELECT epoch FROM report_result_epoch WHERE tenant_id = $1), 0)";

/// The newest one that answers the question and that the same access made.
const FOUND: &str = "SELECT n.id, k.result FROM report_run n \
     JOIN report_run_result k ON k.tenant_id = n.tenant_id AND k.id = n.id \
     WHERE n.tenant_id = $1 AND n.user_id = $2 AND n.report_id = $3 AND n.reuse_key = $4 AND k.fingerprint = $5 \
     AND n.started_at > now() - make_interval(secs => $6) AND k.expires_at > now() \
     ORDER BY n.started_at DESC LIMIT 1";

/// The mark of the run `asked` for, and a kept one that answers it.
pub(super) async fn look(
    ready: &mut Ready<'_, RecordGate>,
    report: Uuid,
    assignment: Option<Uuid>,
    asked: &Asked,
    seconds: u64,
) -> Result<(Mark, Option<Hit>), ApiError> {
    let key = key(ready, asked).await?;
    let fingerprint = super::runs::fingerprint(ready, assignment).await?;
    let user = ready.session.user;
    let tx = &mut ready.session.tx;
    let tenant = tx.tenant().as_uuid();
    let epoch = epoch(tx).await?;
    let found: Option<(Uuid, Vec<u8>)> = sqlx::query_as(FOUND)
        .bind(tenant)
        .bind(user)
        .bind(report)
        .bind(&key)
        .bind(&fingerprint)
        .bind(f64::from(u32::try_from(seconds).unwrap_or(u32::MAX)))
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let mark = Mark {
        key,
        fingerprint,
        epoch,
        seconds,
    };
    Ok((mark, found.map(|(run, sealed)| Hit { run, sealed })))
}

async fn epoch(tx: &mut TenantTx<'_>) -> Result<i64, ApiError> {
    sqlx::query_scalar(EPOCH)
        .bind(tx.tenant().as_uuid())
        .fetch_one(tx.conn())
        .await
        .map_err(|error| internal(&error))
}

/// Everything the figures depend on beside the report, its reader and the data.
async fn key(ready: &mut Ready<'_, RecordGate>, asked: &Asked) -> Result<Vec<u8>, ApiError> {
    let language = ready.session.asks().own("locale").await?;
    let facts = &ready.facts;
    let sound = ready.checked.sound.as_ref().ok_or_else(broken)?;
    let parameters = core_reporting::run::values(sound, &asked.parameters, facts)
        .map_err(|problems| refused(RunError::Parameters(problems)))?;
    let bounds = format!("{:?} {:?}", facts.limits, facts.metrics);
    let question = question(
        &facts.clock,
        &parameters,
        asked.datasets.as_deref(),
        &json!(language),
        &bounds,
    );
    Ok(Sha256::digest(question.to_string().as_bytes()).to_vec())
}

/// The question as one value. The day is in it, so "today" is never yesterday's.
fn question(clock: &Clock, parameters: &Value, datasets: Option<&[String]>, language: &Value, bounds: &str) -> Value {
    let datasets = datasets.map(|datasets| datasets.iter().collect::<BTreeSet<_>>());
    json!({
        "parameters": parameters,
        "day": clock.now.to_zoned(clock.zone.clone()).date().to_string(),
        "timeZone": clock.time_zone,
        "weekStart": clock.week_start,
        "language": language,
        "datasets": datasets,
        "bounds": bounds,
    })
}

/// Whether `result` is whole: a part of one is never kept.
pub(super) fn is_whole(result: &Value) -> bool {
    result["datasets"]
        .as_array()
        .is_some_and(|datasets| datasets.iter().all(|dataset| dataset["status"] == "ok"))
}

/// The results of a workspace are kept one way at a time: many runs, or one erasure.
fn lock(tenant: Uuid) -> String {
    format!("report-results/{tenant}")
}

/// Keeps `sealed` with the run `id`, unless the results were forgotten since it read.
pub(super) async fn keep(tx: &mut TenantTx<'_>, id: Uuid, mark: &Mark, sealed: &[u8]) -> Result<(), ApiError> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("SELECT pg_advisory_xact_lock_shared(hashtextextended($1, 0))")
        .bind(lock(tenant))
        .execute(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    if epoch(tx).await? != mark.epoch {
        return Ok(());
    }
    sqlx::query(
        "WITH kept AS (UPDATE report_run SET reuse_key = $3, \
             result_until = started_at + make_interval(secs => $5) \
             WHERE tenant_id = $1 AND id = $2 RETURNING id, tenant_id, result_until) \
         INSERT INTO report_run_result (id, tenant_id, result, fingerprint, expires_at) \
         SELECT id, tenant_id, $4, $6, result_until FROM kept",
    )
    .bind(tenant)
    .bind(id)
    .bind(&mark.key)
    .bind(sealed)
    .bind(f64::from(u32::try_from(mark.seconds).unwrap_or(u32::MAX)))
    .bind(&mark.fingerprint)
    .execute(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    Ok(())
}

/// Before an erasure deletes what is kept: whoever reads now keeps nothing.
pub(super) async fn forget(tx: &mut TenantTx<'_>) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(lock(tenant))
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "INSERT INTO report_result_epoch (tenant_id, epoch) VALUES ($1, 1) \
         ON CONFLICT (tenant_id) DO UPDATE SET epoch = report_result_epoch.epoch + 1",
    )
    .bind(tenant)
    .execute(tx.conn())
    .await?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(now: &str) -> Clock {
        Clock {
            now: now.parse().unwrap(),
            zone: jiff::tz::TimeZone::get("Europe/Zurich").unwrap(),
            time_zone: "Europe/Zurich".to_owned(),
            week_start: 1,
            user: None,
            org_node: None,
        }
    }

    fn asked(clock: &Clock, datasets: Option<&[String]>) -> Value {
        question(clock, &json!({"stage": "won"}), datasets, &json!("en"), "")
    }

    /// R5: what was counted for today is not tomorrow's, by the reader's clock.
    #[test]
    fn not_after_midnight_for_today() {
        let evening = asked(&at("2026-03-10T22:00:00Z"), None);
        assert_eq!(evening, asked(&at("2026-03-10T22:59:59Z"), None));
        assert_ne!(evening, asked(&at("2026-03-10T23:00:00Z"), None), "midnight in Zurich");
        let mut sunday = at("2026-03-10T22:00:00Z");
        sunday.week_start = 7;
        assert_ne!(evening, asked(&sunday, None), "this week began elsewhere");
    }

    #[test]
    fn the_order_of_the_datasets_is_no_question() {
        let clock = at("2026-03-10T22:00:00Z");
        let of = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            asked(&clock, Some(&of(&["a", "b"]))),
            asked(&clock, Some(&of(&["b", "a", "b"])))
        );
        assert_ne!(asked(&clock, Some(&of(&["a"]))), asked(&clock, None));
    }
}
