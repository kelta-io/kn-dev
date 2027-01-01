//! The queue kind `core.report.file-mail` (kn-dev spec p11/05 R21, R24, R26): a finished report file
//! mailed to the person it was made for, through the port `kn-notify.send`. **Security path.** Core
//! names the file; kn-notify fetches it right before it sends ([`super::files`]). One too large to
//! mail goes as a link, which needs a sign-in.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use core_api::error::ApiError;
use core_modules::api::ModulesState;
use core_modules::ports::{self, Answer, PortError, PortRequest, Requester, Sensitive};
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, NewJob, Outcome};
use serde_json::json;
use uuid::Uuid;

use super::rules::REPORTS;
use super::{Definition, Records, contents, files, ready};
use crate::connectors::sender::CORE_CALLER;

/// The queue kind.
pub(crate) const KIND: &str = "core.report.file-mail";
const PORT: &str = "kn-notify.send";
const PORT_VERSION: u64 = 5;
const TEMPLATE: &str = "report.file_ready";
/// kn-notify's own limit for what one mail carries, before its encoding (R24).
const MAX_ATTACHED: &str = "notify.email.max-attachment-bytes";
const CALL: Duration = Duration::from_secs(20);

/// The job that mails the file `id`.
pub(super) fn job(id: Uuid) -> NewJob {
    NewJob::new(KIND, json!({"file": id})).with_policy(JobPolicy {
        max_attempts: 5,
        backoff: Duration::from_secs(30),
        timeout: Duration::from_mins(2),
    })
}

/// The handler.
pub(crate) struct MailHandler {
    records: Records,
    modules: ModulesState,
    tenants: TenantRegistry,
}

/// How a call ended.
enum Sent {
    /// kn-notify has it.
    Yes,
    /// It will not take it: its reason.
    No(String),
}

impl MailHandler {
    /// The handler over the record routes' state and the modules.
    pub(crate) fn new(records: Records, modules: ModulesState, tenants: TenantRegistry) -> Arc<Self> {
        Arc::new(Self {
            records,
            modules,
            tenants,
        })
    }

    async fn attempt(&self, job: &Job) -> Result<(), ApiError> {
        let failed = |error: kn_db::DbError| ApiError::busy(&error.to_string());
        let Some(id) = super::filing::payload(job) else {
            return Ok(());
        };
        let tenant = job.tenant.id();
        let wanted: Option<Uuid> = {
            let mut tx = self
                .records
                .db()
                .begin_tenant(&job.tenant, job.binding())
                .await
                .map_err(failed)?;
            sqlx::query_scalar(
                "SELECT user_id FROM report_file WHERE tenant_id = $1 AND id = $2 AND email_me AND mailed_at IS NULL",
            )
            .bind(tenant.as_uuid())
            .bind(id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| super::internal(&error))?
        };
        // Mailed by an earlier attempt, or gone.
        let Some(user) = wanted else { return Ok(()) };
        match self.send(tenant, id, user).await {
            Ok(Sent::Yes) => {
                let mut tx = self
                    .records
                    .db()
                    .begin_tenant(&job.tenant, job.binding())
                    .await
                    .map_err(failed)?;
                sqlx::query("UPDATE report_file SET mailed_at = now() WHERE tenant_id = $1 AND id = $2")
                    .bind(tenant.as_uuid())
                    .bind(id)
                    .execute(tx.conn())
                    .await
                    .map_err(|error| super::internal(&error))?;
                tx.commit().await.map_err(failed)?;
                Ok(())
            }
            Ok(Sent::No(why)) => {
                tracing::warn!(%why, "a report file was not mailed");
                Ok(())
            }
            // Their access changed, or the file is gone: there is nothing to mail.
            Err(error) if error.status().is_client_error() => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn send(&self, tenant: kn_db::TenantId, id: Uuid, user: Uuid) -> Result<Sent, ApiError> {
        let records = &self.records;
        let (identity, view, row) = files::kept(records, tenant, id, user).await?;
        let slug = identity.slug().to_owned();
        let report = Definition::Saved(row.report_id);
        let mut ready = ready(records, identity, user, &view, report, None, files::FILES).await?;
        let named = contents::named(&mut ready, row.report_id, &slug).await?;
        drop(ready);
        let entry = self
            .tenants
            .get(tenant)
            .ok_or_else(|| ApiError::busy("the workspace is not known yet"))?;
        let most = view.u64_or(MAX_ATTACHED, 7 << 20);
        let is_attached = u64::try_from(row.size).unwrap_or(u64::MAX) <= most;
        let mut input = json!({
            "recipient": user,
            "templateKey": TEMPLATE,
            "variables": {
                "report": named.title,
                "attached": is_attached,
                "address": named.address.map(|address| format!("{address}?file={id}")).unwrap_or_default(),
            },
            "params": {"id": records.wire_id(REPORTS, row.report_id), "file": id.to_string()},
        });
        if is_attached {
            input["attachments"] = json!([{"kind": "report-file", "id": id, "name": row.name}]);
        }
        let request = PortRequest {
            port: PORT.to_owned(),
            op: "notify".to_owned(),
            input: Sensitive::new(Bytes::from(input.to_string())),
            idempotency_key: Some(id.to_string()),
            timeout_ms: u64::try_from(CALL.as_millis()).ok(),
        };
        let requester = Requester::System {
            module_id: CORE_CALLER.to_owned(),
        };
        let called = ports::call(&self.modules, &entry, &requester, PORT_VERSION, &request, None).await;
        match called {
            Ok(outcome) => Ok(match outcome.answer {
                Answer::Output(_) => Sent::Yes,
                Answer::Error { name, .. } if name == "Notify.LimitExceeded" => {
                    return Err(ApiError::busy("the workspace sends as much as it may now"));
                }
                // Its cause may quote what was sent, so it is not logged.
                Answer::Error { name, .. } => Sent::No(name),
            }),
            Err(PortError::UnknownOperation) => Ok(Sent::No("unknown-operation".to_owned())),
            Err(error) => Err(ApiError::busy(error.outcome())),
        }
    }
}

impl Handler for MailHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => Outcome::Retry(error.code().to_owned()),
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        _job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        _why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // `mailed` stays false, which is what its person sees.
        Box::pin(async { Ok(()) })
    }
}
