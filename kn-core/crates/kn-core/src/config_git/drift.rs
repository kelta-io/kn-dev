//! The job type `core.config-git.drift` (spec p3/15 C9, C10): the tenant's export against the
//! base branch's head, as counts. Without `config.git.credential` it does nothing and answers
//! `configured: false`. With one, it opens the credential the setting names through `config.git`
//! (as the drift writer), exports as the platform (`export_for_drift`, which only a
//! `DriftExport` reaches) and reads GitHub; it writes nothing there. The export's texts never
//! leave the run: only `core_config_git::drift`'s counts and names are its output.

use std::collections::BTreeMap;

use core_config_git::Code;
use core_config_git::drift::{self, Connected, DriftExport, DriftHost};
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::future::BoxFuture;
use kn_db::TenantScope;

use super::connection::{self, Copy};
use super::push::client;
use super::{ConfigGit, DRIFT_TIMEOUT, export_code};
use crate::vault::config_git::{Reader, Which};

/// The engine of `core.config-git.drift`.
pub struct DriftHandler {
    git: ConfigGit,
}

impl std::fmt::Debug for DriftHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriftHandler").finish_non_exhaustive()
    }
}

/// A failure as the run's `errorDetail`: C8's retried codes are worth the type's `retry`.
fn failure(code: Code) -> TypeFailure {
    if code.retried() {
        TypeFailure::Transient(code.as_str().to_owned())
    } else {
        TypeFailure::Failed(code.as_str().to_owned())
    }
}

fn internal(error: &dyn std::fmt::Display) -> TypeFailure {
    tracing::warn!(error = %error, "config.git: a drift run failed inside core");
    TypeFailure::Transient(Code::InternalError.as_str().to_owned())
}

/// The drift export of one run's tenant.
struct Host<'a> {
    git: &'a ConfigGit,
    tenant: &'a TenantScope,
}

impl DriftHost for Host<'_> {
    fn export<'a>(
        &'a self,
        token: DriftExport,
        environment: &'a str,
    ) -> BoxFuture<'a, Result<BTreeMap<String, String>, Code>> {
        Box::pin(async move {
            let tree = core_authz::config_export::export_for_drift(&self.git.authz, self.tenant, token, environment)
                .await
                .map_err(|error| {
                    let code = export_code(&error).unwrap_or(Code::InternalError);
                    tracing::warn!(status = %error.status(), error = error.code(), code = code.as_str(), "config.git: the drift export failed");
                    code
                })?;
            Ok(tree.files.into_iter().map(|file| (file.path, file.content)).collect())
        })
    }
}

impl DriftHandler {
    /// The engine of `git`.
    pub fn new(git: ConfigGit) -> Self {
        Self { git }
    }

    /// The connection now: the six values and the named credential's copy, read in a `TenantTx`.
    async fn connection(&self, tenant: &TenantScope) -> Result<Option<(Option<Copy>, String)>, kn_service::BoxError> {
        let mut tx = self
            .git
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:config_git/drift"))
            .await?;
        let values = connection::values(&mut tx, &self.git.settings).await?;
        let current = connection::current(&mut tx, &self.git.settings).await?;
        tx.commit().await?;
        Ok(values.credential.map(|name| (current, name)))
    }

    async fn attempt(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let Some((copy, name)) = self.connection(tenant).await.map_err(|e| internal(&e))? else {
            return output(
                &drift::run(None, &Host { git: &self.git, tenant })
                    .await
                    .map_err(failure)?,
            );
        };
        let limits = self.git.limits();
        let deadline = tokio::time::Instant::now() + limits.deadline.min(DRIFT_TIMEOUT);
        let run = async {
            let opened = match self
                .git
                .capability
                .open(tenant, Which::Named(&name), Reader::Drift)
                .await
            {
                Ok(Ok(opened)) => opened,
                Ok(Err(_)) => return Err(failure(Code::CredentialUnavailable)),
                Err(error) => return Err(internal(&error)),
            };
            // The setting names a credential whose binding does not normalize, or the credential
            // was rebound between the two reads: its token goes only to the binding it opened with.
            let Some(copy) = copy.filter(|copy| {
                copy.credential_id == opened.id
                    && copy.api_base_url == opened.api_base_url
                    && copy.repository == opened.repository
            }) else {
                return Err(failure(Code::CredentialUnavailable));
            };
            let client = client(&self.git, &copy, opened.token, &limits, deadline).map_err(failure)?;
            let connected = Connected {
                client: &client,
                connection: &copy.connection,
                max_tree_entries: limits.max_tree_entries,
            };
            drift::run(Some(connected), &Host { git: &self.git, tenant })
                .await
                .map_err(failure)
        };
        let ran = tokio::time::timeout_at(deadline, run)
            .await
            .map_err(|_| failure(Code::DeadlineExceeded))??;
        output(&ran)
    }
}

fn output(ran: &drift::DriftOutput) -> Result<TypeOutput, TypeFailure> {
    Ok(TypeOutput {
        output: serde_json::to_value(ran).map_err(|e| internal(&e))?,
        dry_run: Some(true),
    })
}

impl TypeHandler for DriftHandler {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        Box::pin(self.attempt(run.tenant))
    }
}
