//! The git connector (spec p3/15): **Save to git** and drift, kn-core's host around the pure
//! `core-config-git` crate.
//!
//! - [`connection`]: the six local settings and the `github-token` they name (C1, C4).
//! - `request`: `POST /{slug}/api/config-git-pushes` (C4), the one action route of the log
//!   collection `config-git-pushes` (C3), whose list and rows are the generic record routes.
//! - `push`: the queue kind `core.config-git.push`, one attempt per job attempt (C4–C8, C14).
//! - `drift`: the job type `core.config-git.drift` (C9, C10).
//! - [`transport`]: every GitHub call, through `kn-egress` (C13).
//! - `store`: the push rows and the save branches' ownership (C3, C7).
//!
//! The token is opened only through the vault's `config.git` capability
//! ([`crate::vault::config_git`], C12), for one attempt or one run, and reaches no row, log, event
//! or answer: the client holds it as a sensitive header and every failure is a [`Code`].

pub mod connection;
mod drift;
mod push;
mod request;
mod store;
pub mod transport;

use std::sync::Arc;
use std::time::Duration;

use core_config_git::Code;
use core_config_git::client::Clock;
use core_config_git::transport::Transport;
use kn_db::{Db, TenantTx};
use kn_jobs::JobPolicy;
use kn_settings::{Settings, View};

use crate::vault::config_git::Capability;

pub use drift::DriftHandler;
pub use push::PushHandler;

/// The pushes' collection (C3).
pub const CONFIG_GIT_PUSHES: &str = "config-git-pushes";
/// Its path: the static `POST`, and the generic list behind it.
pub const PATH: &str = "/{slug}/api/config-git-pushes";
/// The queue kind of one push (C4, C8).
pub const PUSH_KIND: &str = "core.config-git.push";
/// The drift job type (C9).
pub const DRIFT_TYPE: &str = "core.config-git.drift";

/// `409`: `config.git.credential` is unset.
pub const NOT_CONFIGURED: &str = "CONFIG_GIT_NOT_CONFIGURED";
/// `409`: a push is `QUEUED` or `RUNNING`; `meta.pushId` names it.
pub const IN_PROGRESS: &str = "CONFIG_GIT_PUSH_IN_PROGRESS";

/// `config.git.call-timeout-ms` (C16).
pub const CALL_TIMEOUT_MS: &str = "config.git.call-timeout-ms";
/// `config.git.deadline-seconds`.
pub const DEADLINE_SECONDS: &str = "config.git.deadline-seconds";
/// `config.git.max-response-bytes`.
pub const MAX_RESPONSE_BYTES: &str = "config.git.max-response-bytes";
/// `config.git.max-request-bytes`.
pub const MAX_REQUEST_BYTES: &str = "config.git.max-request-bytes";
/// `config.git.max-tree-entries`.
pub const MAX_TREE_ENTRIES: &str = "config.git.max-tree-entries";
/// `config.git.push.max-attempts`.
pub const MAX_ATTEMPTS: &str = "config.git.push.max-attempts";
/// `config.git.push.backoff-seconds`.
pub const BACKOFF_SECONDS: &str = "config.git.push.backoff-seconds";
/// `config.git.pushes.keep`.
pub const KEEP: &str = "config.git.pushes.keep";

/// The commit's default subject (C6), a `ui-messages` key: `{environment}` is filled in.
pub const COMMIT_TITLE: &str = "core.configGit.commitTitle";
/// The commit's summary line: `{environment}`, `{written}` and `{removed}` are filled in.
pub const COMMIT_SUMMARY: &str = "core.configGit.commitSummary";

/// The drift type's own timeout (C9): a run's deadline is at most this.
pub const DRIFT_TIMEOUT: Duration = Duration::from_secs(300);
/// What a push job's timeout adds to the attempt's deadline, so the attempt's own deadline
/// (`DEADLINE_EXCEEDED`) ends it first and the queue's timeout is only the backstop.
const JOB_TIMEOUT_MARGIN: Duration = Duration::from_secs(60);

/// C16's limits, read from the platform's settings; an out-of-range value is clamped to the
/// definition's bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// One call.
    pub call_timeout: Duration,
    /// One attempt or one run.
    pub deadline: Duration,
    /// One answer.
    pub max_response_bytes: usize,
    /// One tree call.
    pub max_request_bytes: usize,
    /// One listing.
    pub max_tree_entries: usize,
    /// A push's attempts.
    pub max_attempts: u32,
    /// The wait before the second attempt, doubled after.
    pub backoff: Duration,
    /// Pushes kept per tenant.
    pub keep: u64,
}

fn size(view: &View, key: &str, fallback: u64, min: u64, max: u64) -> usize {
    usize::try_from(view.u64_or(key, fallback).clamp(min, max)).unwrap_or(usize::MAX)
}

impl Limits {
    /// The limits of `view` (the platform's).
    pub(crate) fn of(view: &View) -> Self {
        Self {
            call_timeout: Duration::from_millis(view.u64_or(CALL_TIMEOUT_MS, 15_000).clamp(1_000, 60_000)),
            deadline: Duration::from_secs(view.u64_or(DEADLINE_SECONDS, 180).clamp(30, 900)),
            max_response_bytes: size(view, MAX_RESPONSE_BYTES, 33_554_432, 1_048_576, 268_435_456),
            max_request_bytes: size(view, MAX_REQUEST_BYTES, 16_777_216, 1_048_576, 67_108_864),
            max_tree_entries: size(view, MAX_TREE_ENTRIES, 20_000, 100, 100_000),
            max_attempts: u32::try_from(view.u64_or(MAX_ATTEMPTS, 3).clamp(1, 10)).unwrap_or(3),
            backoff: Duration::from_secs(view.u64_or(BACKOFF_SECONDS, 30).clamp(1, 3_600)),
            keep: view.u64_or(KEEP, 100).clamp(1, 1_000),
        }
    }

    /// A push job's policy (C8).
    pub(crate) fn policy(&self) -> JobPolicy {
        JobPolicy {
            max_attempts: self.max_attempts,
            backoff: self.backoff,
            timeout: self.deadline + JOB_TIMEOUT_MARGIN,
        }
    }

    /// The client's per-call limits.
    pub(crate) fn client(&self) -> core_config_git::client::Limits {
        core_config_git::client::Limits {
            call_timeout: self.call_timeout,
            max_response_bytes: self.max_response_bytes,
        }
    }
}

/// The connector's handle, wired once in `service()`: the request route's state, and what the
/// push handler and the drift type run with.
#[derive(Clone)]
pub struct ConfigGit {
    pub(crate) db: Db,
    pub(crate) settings: Settings,
    pub(crate) emitter: core_outbox::Emitter,
    pub(crate) authz: core_authz::AuthzState,
    pub(crate) records: core_api::RecordsState<core_authz::RecordGate>,
    pub(crate) capability: Capability,
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for ConfigGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigGit").finish_non_exhaustive()
    }
}

/// The parts of [`ConfigGit`].
pub struct ConfigGitParts {
    /// The database.
    pub db: Db,
    /// Core's settings.
    pub settings: Settings,
    /// The outbox and the audit queue.
    pub emitter: core_outbox::Emitter,
    /// The export's state (spec p2/20).
    pub authz: core_authz::AuthzState,
    /// The generic record routes' state (the list, the row the `POST` answers).
    pub records: core_api::RecordsState<core_authz::RecordGate>,
    /// The vault's `config.git` capability.
    pub capability: Capability,
    /// Every GitHub call.
    pub transport: Arc<dyn Transport>,
    /// Wall time, for rate-limit resets.
    pub clock: Arc<dyn Clock>,
}

impl ConfigGit {
    /// The connector of `parts`.
    pub fn new(parts: ConfigGitParts) -> Self {
        let ConfigGitParts {
            db,
            settings,
            emitter,
            authz,
            records,
            capability,
            transport,
            clock,
        } = parts;
        Self {
            db,
            settings,
            emitter,
            authz,
            records,
            capability,
            transport,
            clock,
        }
    }

    /// The limits now.
    pub(crate) fn limits(&self) -> Limits {
        Limits::of(&self.settings.platform())
    }

    /// The queue handler of `core.config-git.push`.
    pub fn push_handler(&self) -> Arc<PushHandler> {
        Arc::new(PushHandler::new(self.clone()))
    }

    /// The engine of the job type `core.config-git.drift`.
    pub fn drift_handler(&self) -> Arc<DriftHandler> {
        Arc::new(DriftHandler::new(self.clone()))
    }
}

/// Adds the connector's route.
pub fn add<S>(routes: kn_service::Routes<S>) -> kn_service::Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ConfigGit: axum::extract::FromRef<S>,
{
    routes.get_api(PATH, &core_api::routes::LIST, request::list).post_api(
        PATH,
        &kn_jsonapi::Policy::NONE,
        core_authz::error::enveloped(request::create),
    )
}

/// The tenant's `key` message in its default locale (`users.locale.default`, then its language,
/// then `en`), read in `tx` from the base catalog (kn-dev spec p9/08 R11: a tenant-wide text takes
/// no node's set); `fallback` when the tenant has no such row, or the row is not text.
pub(crate) async fn message(
    tx: &mut TenantTx<'_>,
    locale: Option<&str>,
    key: &str,
    fallback: &str,
) -> Result<String, sqlx::Error> {
    let chain = core_metadata::ui_messages::locale_chain(locale);
    let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT replace(lower(locale), '_', '-'), text FROM ui_message_live \
         WHERE tenant_id = $1 AND key = $2 AND replace(lower(locale), '_', '-') = ANY($3) \
         AND message_set IS NULL",
    )
    .bind(tx.tenant().as_uuid())
    .bind(key)
    .bind(&chain)
    .fetch_all(tx.conn())
    .await?;
    Ok(chain
        .iter()
        .find_map(|locale| {
            rows.iter()
                .find(|(l, _)| l == locale)
                .and_then(|(_, text)| text.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| fallback.to_owned()))
}

/// An export refusal as a push's code (C11): the export's own code, `NOT_PERMITTED` for a
/// refused requester; anything else is `None` (an internal fault, worth another attempt).
pub(crate) fn export_code(error: &core_authz::ApiError) -> Option<Code> {
    if let Some(code) = Code::parse(error.code()).filter(|code| code.as_str().starts_with("EXPORT_")) {
        return Some(code);
    }
    let status = error.status();
    if status == axum::http::StatusCode::UNAUTHORIZED || status == axum::http::StatusCode::FORBIDDEN {
        return Some(Code::NotPermitted);
    }
    if status.is_server_error() {
        return None;
    }
    // A `4xx` the whole-tree export should never answer: final, never retried.
    Some(Code::InternalError)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_refusals_keep_their_codes() {
        use axum::http::StatusCode;
        let refused = core_authz::ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "EXPORT_LIMIT_EXCEEDED", "x");
        assert_eq!(export_code(&refused), Some(Code::ExportLimitExceeded));
        assert_eq!(
            export_code(&core_authz::ApiError::forbidden("no")),
            Some(Code::NotPermitted)
        );
        assert_eq!(
            export_code(&core_authz::ApiError::unauthorized()),
            Some(Code::NotPermitted)
        );
        assert_eq!(export_code(&core_authz::ApiError::busy(&"later")), None);
        assert_eq!(
            export_code(&core_authz::ApiError::invalid("odd")),
            Some(Code::InternalError)
        );
    }
}
