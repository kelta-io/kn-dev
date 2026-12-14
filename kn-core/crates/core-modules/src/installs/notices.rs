//! The lifecycle notices (kn-dev spec p4/03 C22, Annex C): rows in `tenant_module_notice`, one
//! queue job `modules.lifecycle-notice {noticeId}` per install at a time.
//!
//! An apply or an enable/disable inserts the notice row in its own transaction, and enqueues the
//! job when no notice of the install is unsettled ahead of it. The job reads the row, commits,
//! calls `POST {baseUrl}/lifecycle` with no lock held, then settles in a new transaction: it
//! deletes the row, records the sequence delivered, applies the answer to the install and enqueues
//! the install's next notice. Each settle takes the install row `FOR UPDATE` first, as every
//! insert does, so an insert and a settle never both miss the next notice.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use core_authz::error::ApiError;
use core_events::{ConfigChange, ConfigChanged};
use core_metadata::{Actor, PlatformWriter};
use futures::future::BoxFuture;
use kn_audit::details::{TenantModuleFailed, TenantModuleNoticeFailed};
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, JobPolicy, JobQueue, NewJob, Outcome};
use kn_nats::EventContext;
use kn_outbox::PendingReceipt;
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

use super::store::{self, Install, Notice};
use super::{NOTICE_KIND, TYPE};
use crate::api::ModulesState;
use crate::call::{self, Body, CallClient, CallError, CallKind, ModuleRequest};
use crate::contributors::{self, Lifecycle};
use crate::settings::Notices;

/// The notice path below the base URL (Annex C).
pub const PATH: &str = "/lifecycle";
/// The most answer bytes read: the body is never used.
const MAX_ANSWER_BYTES: usize = 4096;
/// The job's timeout beyond the call's deadline: the reads and the settle.
const SETTLE_MARGIN: Duration = Duration::from_secs(30);

/// A notice's event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeEvent {
    /// The install applied.
    Installed,
    /// An upgrade applied.
    Upgraded,
    /// Enabled again.
    Enabled,
    /// Disabled.
    Disabled,
    /// Uninstalled.
    Uninstalled,
}

impl NoticeEvent {
    /// Every event.
    pub const ALL: [Self; 5] = [
        Self::Installed,
        Self::Upgraded,
        Self::Enabled,
        Self::Disabled,
        Self::Uninstalled,
    ];

    /// Its name in the row and the body.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Upgraded => "upgraded",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Uninstalled => "uninstalled",
        }
    }

    /// The event named `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == name)
    }

    /// The call's kind: it decides whether the principal token rides along (spec p4/02 C11).
    pub fn kind(self) -> CallKind {
        match self {
            Self::Installed => CallKind::Installed,
            Self::Upgraded => CallKind::Upgraded,
            Self::Enabled => CallKind::Enabled,
            Self::Disabled => CallKind::Disabled,
            Self::Uninstalled => CallKind::Uninstalled,
        }
    }

    /// Whether the answer decides the install's status (C21): `installed` and `upgraded`.
    pub fn acknowledges(self) -> bool {
        matches!(self, Self::Installed | Self::Upgraded)
    }
}

/// A notice to insert.
#[derive(Clone, Copy, Debug)]
pub struct Draft<'a> {
    /// The event.
    pub event: NoticeEvent,
    /// Its place in the install's order: the install's new `notice_sequence`.
    pub sequence: i32,
    /// The install.
    pub install_id: Uuid,
    /// Its tenant.
    pub tenant_id: Uuid,
    /// That tenant's slug (the assertion's).
    pub tenant_slug: &'a str,
    /// The module id.
    pub module_id: &'a str,
    /// The version the notice names.
    pub version: &'a str,
    /// The version an upgrade leaves.
    pub from_version: Option<&'a str>,
    /// Whether the install is enabled.
    pub enabled: bool,
    /// An uninstall's `removeData`.
    pub remove_data: Option<bool>,
    /// The version's base URL.
    pub base_url: &'a str,
    /// The install's service principal.
    pub principal_id: Uuid,
}

/// The row's payload of notice `id`: Annex C's body and what the call needs besides (the tenant's
/// slug, the base URL and the principal), so no job reads the install.
pub fn payload(draft: &Draft<'_>, id: Uuid) -> Value {
    json!({
        "event": draft.event.as_str(),
        "noticeId": id,
        "sequence": draft.sequence,
        "installId": draft.install_id,
        "tenantId": draft.tenant_id,
        "moduleId": draft.module_id,
        "version": draft.version,
        "fromVersion": draft.from_version,
        "enabled": draft.enabled,
        "removeData": draft.remove_data,
        "tenantSlug": draft.tenant_slug,
        "baseUrl": draft.base_url,
        "principalId": draft.principal_id,
    })
}

/// Annex C's fields of a row's payload: what the module receives.
pub fn body(payload: &Value) -> Value {
    const SENT: [&str; 10] = [
        "event",
        "noticeId",
        "sequence",
        "installId",
        "tenantId",
        "moduleId",
        "version",
        "fromVersion",
        "enabled",
        "removeData",
    ];
    Value::Object(
        SENT.iter()
            .map(|key| ((*key).to_owned(), payload.get(*key).cloned().unwrap_or(Value::Null)))
            .collect(),
    )
}

/// The notice job's policy: `modules.notices.*` (Annex E), the attempt's timeout the call's
/// deadline plus the settle's margin.
pub fn policy(platform: &View) -> JobPolicy {
    policy_of(Notices::read(platform))
}

fn policy_of(notices: Notices) -> JobPolicy {
    JobPolicy {
        max_attempts: notices.max_attempts,
        backoff: notices.backoff,
        timeout: notices.timeout + SETTLE_MARGIN,
    }
}

/// Whether an answer's status is retried (C22): `408`, `425`, `429` and `5xx`.
pub fn retried(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 425 | 429) || status.is_server_error()
}

/// Why a notice step failed inside core.
#[derive(Debug, thiserror::Error)]
pub enum NoticeError {
    /// A query.
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
    /// The database.
    #[error(transparent)]
    Db(#[from] kn_db::DbError),
    /// The queue.
    #[error(transparent)]
    Job(#[from] kn_jobs::JobError),
    /// Anything else.
    #[error("{0}")]
    Other(String),
}

impl From<NoticeError> for ApiError {
    fn from(error: NoticeError) -> Self {
        match error {
            NoticeError::Sql(error) => error.into(),
            NoticeError::Db(error) => error.into(),
            other => ApiError::internal(&other),
        }
    }
}

fn job_of(id: Uuid, policy: JobPolicy) -> NewJob {
    NewJob::new(NOTICE_KIND, json!({"noticeId": id})).with_policy(policy)
}

/// Inserts `draft`'s row in `tx` and, when no notice of the install is unsettled ahead of it,
/// enqueues its job in the same transaction; whether it enqueued (wake the queue after commit).
///
/// # Errors
/// The queries'.
pub async fn insert(
    tx: &mut TenantTx<'_>,
    queue: &JobQueue,
    draft: &Draft<'_>,
    policy: JobPolicy,
) -> Result<bool, NoticeError> {
    let id = Uuid::now_v7();
    let row = Notice {
        id,
        tenant_module_id: draft.install_id,
        sequence: draft.sequence,
        event: draft.event.as_str().to_owned(),
        payload: payload(draft, id),
        state: "pending".to_owned(),
    };
    if store::insert_notice(tx, &row).await? {
        return Ok(false);
    }
    // Kn-dev spec p9/06 R6: a notice is the platform's own work, at the root.
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.modules.notice");
    queue.enqueue(tx, &system, job_of(id, policy)).await?;
    Ok(true)
}

/// Marks the install's unsettled notices `superseded` (C22's uninstall).
///
/// # Errors
/// The query's.
pub async fn supersede(tx: &mut TenantTx<'_>, install: Uuid) -> Result<(), NoticeError> {
    store::supersede(tx, install).await?;
    Ok(())
}

/// How a notice settles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// A `2xx`.
    Acknowledged,
    /// Any other answer that is not retried: its status.
    Refused(u16),
    /// The last attempt, or a call that cannot be made: the reason.
    Undelivered(String),
    /// `installed` or `upgraded` of a disabled install: sent by enable instead.
    Held,
    /// Superseded by an uninstall.
    Superseded,
}

impl Verdict {
    fn outcome(&self) -> &'static str {
        match self {
            Self::Acknowledged => "acknowledged",
            Self::Refused(_) => "refused",
            Self::Undelivered(_) => "undelivered",
            Self::Held => "held",
            Self::Superseded => "superseded",
        }
    }

    /// The install's `lastError` of a failed `installed` or `upgraded` (Annex D).
    fn last_error(&self, at: jiff::Timestamp) -> Option<Value> {
        match self {
            Self::Refused(status) => Some(json!({
                "code": "MODULE_NOTICE_REFUSED",
                "detail": format!("The module answered the notice with {status}"),
                "at": at.to_string(),
                "meta": {"status": status},
            })),
            Self::Undelivered(reason) => Some(json!({
                "code": "MODULE_NOTICE_UNDELIVERED",
                "detail": format!("The notice was not delivered: {reason}"),
                "at": at.to_string(),
            })),
            _ => None,
        }
    }
}

/// What a notice decides before any call (C22 → Holds).
pub fn held(notice: &Notice, install: Option<&Install>) -> Option<Verdict> {
    if notice.state == "superseded" {
        return Some(Verdict::Superseded);
    }
    let event = NoticeEvent::parse(&notice.event)?;
    if event.acknowledges() && install.is_none_or(|install| !install.enabled) {
        return Some(Verdict::Held);
    }
    None
}

/// The verdict of a call's result, or the transient reason to retry.
pub fn judged(sent: &Result<kn_egress::Response, CallError>) -> Result<Verdict, String> {
    match sent {
        Ok(answer) if answer.status.is_success() => Ok(Verdict::Acknowledged),
        Ok(answer) if retried(answer.status) => Err(format!("HTTP {}", answer.status.as_u16())),
        Ok(answer) => Ok(Verdict::Refused(answer.status.as_u16())),
        Err(error) if error.is_transient() || *error == CallError::Signing => Err(error.code().to_owned()),
        Err(error) => Ok(Verdict::Undelivered(error.code().to_owned())),
    }
}

fn notice_id(job: &Job) -> Option<Uuid> {
    job.payload
        .get("noticeId")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::try_parse(id).ok())
}

/// The job handler of [`NOTICE_KIND`].
#[derive(Clone)]
pub struct NoticeHandler {
    state: ModulesState,
    calls: Option<CallClient>,
}

impl std::fmt::Debug for NoticeHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoticeHandler").finish_non_exhaustive()
    }
}

impl NoticeHandler {
    /// The handler on `state` (with its install parts), calling through `calls`; with none, every
    /// notice is retried until it is undelivered.
    pub fn new(state: ModulesState, calls: Option<CallClient>) -> Self {
        Self { state, calls }
    }

    fn queue(&self) -> Result<&JobQueue, NoticeError> {
        self.state
            .installs
            .as_deref()
            .map(|parts| &parts.queue)
            .ok_or_else(|| NoticeError::Other("the notices need the install parts".to_owned()))
    }

    async fn attempt(&self, job: &Job, id: Uuid) -> Result<Outcome, NoticeError> {
        let mut tx = self
            .state
            .db()
            .begin_tenant(&job.tenant, kn_db::NodeBinding::root("core-modules:installs/notices"))
            .await?;
        let notice = store::notice_of(&mut tx, id).await?;
        let install = match &notice {
            Some(notice) => store::get(&mut tx, notice.tenant_module_id, false).await?,
            None => None,
        };
        tx.commit().await?;
        let Some(notice) = notice else {
            return Ok(Outcome::Done);
        };
        let verdict = match held(&notice, install.as_ref()) {
            Some(verdict) => verdict,
            None => match self.call(job, &notice).await {
                Ok(verdict) => verdict,
                Err(reason) if job.is_last_attempt() => Verdict::Undelivered(reason),
                Err(reason) => {
                    crate::metrics::notice(&notice.event, "retried");
                    return Ok(Outcome::Retry(reason));
                }
            },
        };
        let mut tx = self
            .state
            .db()
            .begin_tenant(&job.tenant, kn_db::NodeBinding::root("core-modules:installs/notices"))
            .await?;
        let (pending, enqueued) = self.settle(&mut tx, &notice, &verdict).await?;
        job.complete(&mut tx).await?;
        self.state
            .emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| NoticeError::Other(e.to_string()))?;
        if enqueued {
            self.queue()?.wake();
        }
        Ok(Outcome::Done)
    }

    /// The call, with no transaction open (C22, C30).
    async fn call(&self, job: &Job, notice: &Notice) -> Result<Verdict, String> {
        let Some(calls) = &self.calls else {
            return Err(CallError::Signing.code().to_owned());
        };
        let Some(event) = NoticeEvent::parse(&notice.event) else {
            return Ok(Verdict::Undelivered("MODULE_CALL_INVALID".to_owned()));
        };
        let payload = &notice.payload;
        let text = |key: &str| payload.get(key).and_then(Value::as_str);
        let (Some(slug), Some(base_url), Some(principal)) = (
            text("tenantSlug"),
            text("baseUrl"),
            text("principalId").and_then(|id| Uuid::try_parse(id).ok()),
        ) else {
            return Ok(Verdict::Undelivered("MODULE_CALL_INVALID".to_owned()));
        };
        let bytes = serde_json::to_vec(&body(payload)).map_err(|e| e.to_string())?;
        let key = notice.id.to_string();
        let timeout = Notices::read(&self.state.settings().platform()).timeout;
        let target = call::Install {
            id: notice.tenant_module_id,
            principal,
            tenant_id: job.tenant.id().as_uuid(),
            tenant_slug: slug,
            base_url,
        };
        let request = ModuleRequest {
            kind: event.kind(),
            method: Method::POST,
            path: PATH,
            query: None,
            body: Some(Body {
                content_type: "application/json",
                bytes: bytes.into(),
            }),
            idempotency_key: Some(&key),
            caller: None,
            traceparent: None,
        };
        let limits = kn_egress::Limits {
            connect: timeout,
            total: timeout,
            max_body: MAX_ANSWER_BYTES,
        };
        let sent = tokio::time::timeout(timeout + Duration::from_secs(1), calls.send(&target, request, limits))
            .await
            .unwrap_or(Err(CallError::Egress(kn_egress::EgressError::Timeout)));
        judged(&sent)
    }

    /// Settles `notice` with `verdict` in `tx` (C22 → Settle); the pending receipts and whether
    /// the install's next notice was enqueued.
    async fn settle(
        &self,
        tx: &mut TenantTx<'_>,
        notice: &Notice,
        verdict: &Verdict,
    ) -> Result<(Vec<PendingReceipt>, bool), NoticeError> {
        let install = store::get(tx, notice.tenant_module_id, true).await?;
        if !store::delete_notice(tx, notice.id).await? {
            return Ok((Vec::new(), false));
        }
        crate::metrics::notice(&notice.event, verdict.outcome());
        let mut pending = Vec::new();
        let event = NoticeEvent::parse(&notice.event);
        let version = notice
            .payload
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let module_id = notice
            .payload
            .get("moduleId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(install) = &install {
            store::delivered(tx, install.id, notice.sequence).await?;
        }
        match (verdict, &install) {
            (Verdict::Acknowledged, Some(install)) if event.is_some_and(NoticeEvent::acknowledges) => {
                if store::acknowledge(tx, install.id, version).await? {
                    pending.push(self.changed(tx, install.id).await?);
                }
            }
            (Verdict::Refused(_) | Verdict::Undelivered(_), _) => {
                let code = match verdict {
                    Verdict::Refused(_) => "MODULE_NOTICE_REFUSED",
                    _ => "MODULE_NOTICE_UNDELIVERED",
                };
                match (&install, event.is_some_and(NoticeEvent::acknowledges)) {
                    (Some(install), true) => {
                        let error = verdict.last_error(jiff::Timestamp::now()).unwrap_or(Value::Null);
                        if store::fail(tx, install.id, version, &error).await? {
                            pending.extend(self.failed(tx, install, version, code).await?);
                        }
                    }
                    _ => {
                        tracing::warn!(event = %notice.event, code, "a module lifecycle notice failed");
                        let details = TenantModuleNoticeFailed {
                            module_id: module_id.to_owned(),
                            event: notice.event.clone(),
                            code: code.to_owned(),
                        };
                        pending.push(
                            self.audit(
                                tx,
                                notice.tenant_module_id,
                                module_id,
                                version,
                                "tenant-module.notice-failed",
                                &details,
                            )
                            .await?,
                        );
                    }
                }
            }
            _ => {}
        }
        let mut enqueued = false;
        if let Some(next) = store::next_notice(tx, notice.tenant_module_id).await? {
            let policy = policy(&self.state.settings().platform());
            let system = kn_jobs::NodeContext::system(tx.tenant(), "core.modules.notice");
            self.queue()?.enqueue(tx, &system, job_of(next.id, policy)).await?;
            enqueued = true;
        }
        // Spec p4/06 C8: a settle that changes `status` (the first acknowledgement, a failed
        // install) changes the served module routes, so it advances the tenant's
        // `authz_revision`, last in the transaction. One that changes only `acknowledgedVersion`
        // or nothing advances nothing.
        if let Some(before) = &install {
            let after = store::get(tx, before.id, false).await?;
            if after.is_some_and(|after| after.status != before.status) {
                let context = EventContext {
                    correlation_id: None,
                    user_id: None,
                    org_node: None,
                };
                pending.extend(
                    core_events::authz::advance(&self.state.emitter, tx, &context)
                        .await
                        .map_err(|e| NoticeError::Other(e.to_string()))?,
                );
            }
        }
        Ok((pending, enqueued))
    }

    /// C21, C22: a failed `installed` or `upgraded` suspends the principal, deletes the bindings
    /// and audits `tenant-module.failed`, then emits the config event.
    async fn failed(
        &self,
        tx: &mut TenantTx<'_>,
        install: &Install,
        version: &str,
        code: &str,
    ) -> Result<Vec<PendingReceipt>, NoticeError> {
        let parts = self
            .state
            .installs
            .as_deref()
            .ok_or_else(|| NoticeError::Other("the notices need the install parts".to_owned()))?;
        let who = crate::principals::Install {
            id: install.id,
            module_id: &install.module_id,
            correlation_id: None,
        };
        let principal = parts
            .principals
            .of(tx, install.principal_id)
            .await
            .map_err(|e| NoticeError::Other(e.to_string()))?;
        let mut pending = parts
            .principals
            .suspend(tx, &who, &principal)
            .await
            .map_err(|e| NoticeError::Other(e.to_string()))?;
        pending.extend(
            contributors::apply(
                &contributors::contributors(),
                tx,
                contributors::Target {
                    install_id: install.id,
                    module_id: &install.module_id,
                    version,
                    manifest: &Value::Null,
                    runs: false,
                },
                Lifecycle::Disable,
            )
            .await
            .map_err(NoticeError::Other)?,
        );
        let details = TenantModuleFailed {
            module_id: install.module_id.clone(),
            version: version.to_owned(),
            code: code.to_owned(),
        };
        pending.push(
            self.audit(
                tx,
                install.id,
                &install.module_id,
                version,
                "tenant-module.failed",
                &details,
            )
            .await?,
        );
        pending.push(self.changed(tx, install.id).await?);
        Ok(pending)
    }

    async fn audit<T: serde::Serialize>(
        &self,
        tx: &mut TenantTx<'_>,
        install: Uuid,
        module_id: &str,
        version: &str,
        name: &str,
        details: &T,
    ) -> Result<PendingReceipt, NoticeError> {
        let queue = self
            .state
            .emitter
            .audit()
            .ok_or_else(|| NoticeError::Other("the notices need the audit queue".to_owned()))?;
        let actor = Actor::Platform(PlatformWriter::MODULE_HOST);
        let event = core_metadata::audit::builder(name, &actor, None, None)
            .target(Some(kn_audit::Target::new(
                "tenant-module",
                install.to_string(),
                Some(format!("{module_id}@{version}")),
            )))
            .details(details)
            .build()
            .map_err(|e| NoticeError::Other(e.to_string()))?;
        core_metadata::audit::record(queue, &mut core_metadata::store::Tx::Tenant(tx), event)
            .await
            .map_err(|e| NoticeError::Other(e.to_string()))
    }

    async fn changed(&self, tx: &mut TenantTx<'_>, install: Uuid) -> Result<PendingReceipt, NoticeError> {
        let event = ConfigChanged {
            collection: TYPE.to_owned(),
            record_id: install,
            change: ConfigChange::Updated,
            version: None,
            changed_fields: vec!["status".to_owned()],
            parents: std::collections::BTreeMap::new(),
        };
        let context = EventContext {
            correlation_id: None,
            user_id: None,
            org_node: None,
        };
        core_events::emit_config_changed(&self.state.emitter, tx, &context, event)
            .await
            .map_err(|e| NoticeError::Other(e.to_string()))
    }
}

impl Handler for NoticeHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let Some(id) = notice_id(job) else {
                return Outcome::Done;
            };
            match self.attempt(job, id).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "a module lifecycle notice attempt failed inside core");
                    Outcome::Retry(error.to_string())
                }
            }
        })
    }

    /// The queue gave up (a timeout, a lost lease, or a last attempt that failed inside core):
    /// the notice settles as undelivered in the queue's transaction. Its receipts are left to the
    /// outbox relay, which publishes what this transaction commits.
    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some(id) = notice_id(job) else {
                return Ok(());
            };
            let reason = match why {
                GiveUp::TimedOut => "MODULE_CALL_TIMEOUT".to_owned(),
                GiveUp::Exhausted(reason) => reason,
                GiveUp::Abandoned => "ABANDONED".to_owned(),
                GiveUp::ContextEnded(reason) => format!("ORG_CONTEXT_ENDED: {reason}"),
            };
            let Some(notice) = store::notice_of(tx, id).await? else {
                return Ok(());
            };
            match self.settle(tx, &notice, &Verdict::Undelivered(reason)).await {
                Ok((pending, _)) => {
                    drop(pending);
                    Ok(())
                }
                Err(NoticeError::Sql(error)) => Err(error.into()),
                Err(NoticeError::Job(error)) => Err(error),
                Err(error) => Err(kn_jobs::JobError::Invalid(error.to_string())),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> Draft<'static> {
        Draft {
            event: NoticeEvent::Upgraded,
            sequence: 3,
            install_id: Uuid::nil(),
            tenant_id: Uuid::nil(),
            tenant_slug: "acme",
            module_id: "acc-example",
            version: "1.1.0",
            from_version: Some("1.0.0"),
            enabled: true,
            remove_data: None,
            base_url: "https://module.example.com",
            principal_id: Uuid::nil(),
        }
    }

    #[test]
    fn the_body_is_annex_c_and_the_row_carries_what_the_call_needs() {
        let id = Uuid::now_v7();
        let row = payload(&draft(), id);
        assert_eq!(row["tenantSlug"], "acme");
        assert_eq!(row["baseUrl"], "https://module.example.com");
        let sent = body(&row);
        let keys: Vec<&str> = sent.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys.iter().copied().collect::<std::collections::BTreeSet<_>>(),
            [
                "event",
                "noticeId",
                "sequence",
                "installId",
                "tenantId",
                "moduleId",
                "version",
                "fromVersion",
                "enabled",
                "removeData"
            ]
            .into_iter()
            .collect()
        );
        assert_eq!(sent["noticeId"], json!(id));
        assert_eq!(sent["fromVersion"], "1.0.0");
        assert_eq!(sent["removeData"], Value::Null);
    }

    #[test]
    fn retried_answers_are_408_425_429_and_5xx() {
        for status in [408, 425, 429, 500, 502, 503, 599] {
            assert!(retried(StatusCode::from_u16(status).unwrap()), "{status}");
        }
        for status in [200, 204, 301, 400, 401, 403, 404, 409, 422] {
            assert!(!retried(StatusCode::from_u16(status).unwrap()), "{status}");
        }
    }

    #[test]
    fn judged_maps_answers_and_call_errors() {
        let answer = |status: u16| {
            Ok(kn_egress::Response {
                status: StatusCode::from_u16(status).unwrap(),
                headers: Default::default(),
                body: Default::default(),
            })
        };
        assert_eq!(judged(&answer(204)), Ok(Verdict::Acknowledged));
        assert_eq!(judged(&answer(404)), Ok(Verdict::Refused(404)));
        assert!(judged(&answer(503)).is_err());
        assert!(judged(&Err(CallError::Egress(kn_egress::EgressError::Timeout))).is_err());
        assert!(judged(&Err(CallError::Signing)).is_err());
        assert_eq!(
            judged(&Err(CallError::Invalid)),
            Ok(Verdict::Undelivered("MODULE_CALL_INVALID".to_owned()))
        );
    }

    #[test]
    fn only_installed_upgraded_and_enabled_carry_the_token() {
        for event in NoticeEvent::ALL {
            let carries = matches!(
                event,
                NoticeEvent::Installed | NoticeEvent::Upgraded | NoticeEvent::Enabled
            );
            assert_eq!(event.kind().uses_api(), carries, "{}", event.as_str());
        }
    }

    #[test]
    fn last_errors_name_annex_d_codes() {
        let at = jiff::Timestamp::UNIX_EPOCH;
        let refused = Verdict::Refused(404).last_error(at).unwrap();
        assert_eq!(refused["code"], "MODULE_NOTICE_REFUSED");
        assert_eq!(refused["meta"]["status"], 404);
        let undelivered = Verdict::Undelivered("MODULE_CALL_TIMEOUT".to_owned())
            .last_error(at)
            .unwrap();
        assert_eq!(undelivered["code"], "MODULE_NOTICE_UNDELIVERED");
        assert!(Verdict::Acknowledged.last_error(at).is_none());
    }

    #[test]
    fn the_job_timeout_covers_the_call_and_the_settle() {
        let notices = Notices {
            timeout: Duration::from_secs(10),
            max_attempts: 8,
            backoff: Duration::from_secs(5),
        };
        let policy = policy_of(notices);
        assert_eq!(policy.max_attempts, 8);
        assert_eq!(policy.backoff, Duration::from_secs(5));
        assert_eq!(policy.timeout, Duration::from_secs(10) + SETTLE_MARGIN);
    }
}
