//! Call admission (kn-dev spec p4/04 C27): the one check before every call the platform makes to
//! a module for an install: actions, jobs, slice p4/05's deliveries and slice p4/06's route
//! calls. Lifecycle notices and health probes skip it: a notice must reach a disabled or degraded
//! module.
//!
//! [`load`] reads what a call needs in the call's own short transaction: the install, its
//! breaker, its version and its resolved settings. Nothing is cached between calls, so a disable,
//! an upgrade or a settings change on one replica holds for the next call on every replica
//! (rule 3 without a registry).

use kn_db::TenantTx;
use serde_json::Value;

use crate::api::ModulesState;
use crate::health::{self, Health};
use crate::installs::store::{self, Install};
use crate::manifest::normalize_base_url;
use crate::module_settings;
use crate::status::Status;
use crate::store::Version;

/// Why a call is not made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The install's `status` is not `active`.
    NotActive,
    /// Its breaker is open until a probe at `retry_at` is healthy.
    Degraded {
        /// The next probe.
        retry_at: Option<jiff::Timestamp>,
    },
    /// The version's base URL is not the one the last apply consented to. It cannot happen unless
    /// a row was changed outside an apply.
    NotConsented,
}

impl Refusal {
    /// The refusal's code, for a `cause`, a job's reason and a log line.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotActive => "MODULE_NOT_ACTIVE",
            Self::Degraded { .. } => "MODULE_UNAVAILABLE",
            Self::NotConsented => "MODULE_NOT_CONSENTED",
        }
    }

    /// What a flow's `cause` or a run's detail says.
    pub fn cause(&self) -> &'static str {
        match self {
            Self::NotActive => "the module install is not active",
            Self::Degraded { .. } => "the module is degraded",
            Self::NotConsented => "the module's base URL is not the consented one",
        }
    }
}

/// What one call to an install reads (C3, C21).
#[derive(Clone, Debug)]
pub struct InstallCall {
    /// The install.
    pub install: Install,
    /// Its breaker row; `None` is closed.
    pub health: Option<Health>,
    /// Its version, with the manifest.
    pub version: Version,
    /// Its resolved settings.
    pub settings: Value,
}

impl InstallCall {
    /// The manifest of the installed version.
    pub fn manifest(&self) -> &Value {
        self.version.manifest.as_ref().unwrap_or(&Value::Null)
    }

    /// Whether the breaker row the call read showed failures (the success path's one write).
    pub fn had_failures(&self) -> bool {
        self.health.is_some()
    }

    /// Whether this is a tenant's install of a native distribution version (kn-dev spec p5/14 C1):
    /// no base URL on either row, so no consented URL to compare and no breaker or health probe.
    pub fn is_native(&self) -> bool {
        self.install.base_url.is_none() && crate::seed::version_installs_natively(&self.version)
    }
}

fn same_base(consented: Option<&str>, version: Option<&str>) -> bool {
    match (consented, version) {
        (Some(consented), Some(version)) => {
            consented == version
                || normalize_base_url(consented).is_some_and(|c| Some(c) == normalize_base_url(version))
        }
        _ => false,
    }
}

/// C27, in order: the install is `active`; its breaker is closed; the version's base URL is the
/// one the last apply consented to (the install row's, which only an apply writes). A native
/// install has no base URL to consent to (kn-dev spec p5/14 C1).
///
/// # Errors
/// The first refusal.
pub fn admit(call: &InstallCall) -> Result<(), Refusal> {
    if call.install.status != Status::Active.as_str() {
        return Err(Refusal::NotActive);
    }
    if let Some(row) = call.health.as_ref().filter(|row| row.is_open()) {
        return Err(Refusal::Degraded {
            retry_at: row.retry_at(),
        });
    }
    if !call.is_native() && !same_base(call.install.base_url.as_deref(), call.version.base_url.as_deref()) {
        tracing::error!(
            install = %call.install.id,
            module = %call.install.module_id,
            "a module install's base URL is not its version's: a row was changed outside an apply"
        );
        return Err(Refusal::NotConsented);
    }
    Ok(())
}

/// Why a call's read failed inside core.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The database.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// The version store.
    #[error("{0}")]
    Other(String),
}

/// The tenant's install of `module_id` with what a call to it needs, or `None` when the tenant has
/// no such install.
///
/// # Errors
/// The read's.
pub async fn load(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    module_id: &str,
) -> Result<Option<InstallCall>, LoadError> {
    let Some(install) = store::by_module(tx, module_id, false).await? else {
        return Ok(None);
    };
    of(state, tx, install).await.map(Some)
}

/// The install `id` with what a call to it needs.
///
/// # Errors
/// The read's.
pub async fn load_id(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    id: uuid::Uuid,
) -> Result<Option<InstallCall>, LoadError> {
    let Some(install) = store::get(tx, id, false).await? else {
        return Ok(None);
    };
    of(state, tx, install).await.map(Some)
}

async fn of(state: &ModulesState, tx: &mut TenantTx<'_>, install: Install) -> Result<InstallCall, LoadError> {
    let health = health::read(tx, install.id).await?;
    let version = crate::api::visible(state, tx, install.version_id(), true)
        .await
        .map_err(|e| LoadError::Other(format!("{e:?}")))?
        .ok_or_else(|| LoadError::Other("an install's version is gone".to_owned()))?;
    let settings = module_settings::resolve(&install.setting_defaults, &install.settings);
    Ok(InstallCall {
        install,
        health,
        version,
        settings,
    })
}

/// Whether a call of `kind` goes through [`admit`] (C27): every call but a lifecycle notice and a
/// health probe.
pub fn admitted(kind: crate::call::CallKind) -> bool {
    use crate::call::CallKind as K;
    matches!(
        kind,
        K::Action | K::ScheduleRun | K::EventDelivery | K::Provides | K::Route | K::RouteSocket
    )
}

#[cfg(test)]
fn call_without_health() -> InstallCall {
    let install = tests::install("active", None);
    InstallCall {
        settings: Value::Null,
        install,
        health: None,
        version: tests::version(None),
    }
}

#[cfg(test)]
mod tests;
