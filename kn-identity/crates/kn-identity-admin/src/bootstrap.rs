//! `kn bootstrap` (spec p1/09a → Bootstrap): the first tenant, the break-glass platform-admin
//! grant, and the first admin's first credential. A one-shot command of the all-in-one binary,
//! run after `kn migrate`; a split install runs it from the `kn` image as a Job.
//!
//! 1. The config: the `DATABASE_*` values, `KELTA_AUTH_ISSUER_URI`, `KN_BOOTSTRAP_TENANT_SLUG`,
//!    `KN_BOOTSTRAP_TENANT_NAME`, `KN_BOOTSTRAP_ADMIN_EMAIL`, the optional secret
//!    `KELTA_BOOTSTRAP_ADMIN_PASSWORD`, and the optional `KN_BOOTSTRAP_LOCAL_PASSWORD` and
//!    `KN_BOOTSTRAP_APP_URL` (kn-dev spec ops/dev-quickstart C1, C4) ([`Config`]; a problem exits
//!    `78`). The flags ([`BootstrapArgs`]; a flag error exits `2`).
//! 2. The core steps run in one `PlatformTx` labelled [`BOOTSTRAP_TX`] (platform infrastructure,
//!    rule 4) that first takes spec 06 C10's lock, the one `LAST_PLATFORM_ADMIN`'s count runs
//!    under, so a concurrent revoke and a bootstrap cannot both pass the count.
//! 3. A missing tenant is provisioned (tenant, core package, first admin with the email). In an
//!    existing tenant the admin is its user with the email, which must be `ACTIVE` and
//!    `INTERNAL`; otherwise the run exits `1` and nothing changes.
//! 4. With no effective platform admin, the admin is granted (`grant_platform_admin`). The
//!    transaction commits with its events (transactional outbox, rule 8).
//! 5. `KN_BOOTSTRAP_APP_URL` is written as `platform.public-base-url` through core's settings
//!    service, when the setting is blank or when both values are loopback addresses (C4). Then
//!    first access runs in a `TenantTx` of the tenant under kn-identity's user lock: an admin
//!    without a credential gets the password variable's argon2id hash with `force_change`, or a
//!    claim link written only to the new `0600` file `--claim-link-out`, or nothing (the
//!    guidance is printed). With `KN_BOOTSTRAP_LOCAL_PASSWORD=true`, which needs a loopback
//!    issuer, the password is stored loopback-only and without `force_change` (C1). An admin with
//!    a credential keeps it.
//! 6. `--reset-admin-credential` (needs `--claim-link-out`) deletes the credential, revokes the
//!    open links and writes a new link to the file.
//! 7. One `security` line per action, naming the tenant slug and the admin's email, never a
//!    value. A rerun changes nothing that exists.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::Args;
use core_authz::{ApiError, Grants, grant};
use core_identity_data::me::display_name;
use core_identity_data::signin::normalize_login;
use core_metadata::loader::Loader;
use core_metadata::{Actor, Pipeline, PlatformWriter};
use core_outbox::Emitter;
use core_settings::{SettingsService, Target};
use core_tenancy::provision::normalize_slug;
use core_tenancy::{NewTenant, ProvisionError, Provisioner, TenantRegistry};
use kn_audit::AuditQueue;
use kn_config::{ConfigError, ConfigErrors, Database, DatabaseBootstrap, Secret, ServiceVars, Telemetry};
use kn_db::migrate::check_schema;
use kn_db::{Db, DbOptions, PlatformTx, TenantId, TenantTx};
use kn_identity::audit::{self, Staged, events};
use kn_identity::claim::{self, MintError, Minter};
use kn_identity::config::{
    self as identity_config, BOOTSTRAP_ADMIN_EMAIL, BOOTSTRAP_ADMIN_PASSWORD, BOOTSTRAP_APP_URL,
    BOOTSTRAP_LOCAL_PASSWORD, BOOTSTRAP_TENANT_NAME, BOOTSTRAP_TENANT_SLUG, IssuerBase,
};
use kn_identity::password::{Hasher, policy};
use kn_identity::settings::{IdentitySettings, PUBLIC_BASE_URL, Values};
use kn_identity::store::{self, sql};
use kn_outbox::Outbox;
use kn_service::BuildInfo;
use kn_settings::Settings;
use uuid::Uuid;

use crate::out_file::{OutFile, OutFileError};

/// The label of the core steps' `PlatformTx`.
pub const BOOTSTRAP_TX: &str = "bootstrap";

/// The actor of the provisioning write and the grant.
const ACTOR: Actor = Actor::Platform(PlatformWriter::BOOTSTRAP);

/// The revoke reason of a link `--reset-admin-credential` replaces.
pub const RESET_REASON: &str = "credential-reset";

/// What a run that leaves the admin without a credential prints (never a link).
pub const GUIDANCE: &str = "no credential: run `kn bootstrap --claim-link-out <path>` and read the link from that \
     file, or set KELTA_BOOTSTRAP_ADMIN_PASSWORD";

/// The flags of `kn bootstrap`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Args)]
pub struct BootstrapArgs {
    /// Mint a claim link for an admin without a credential and write its URL only to this new
    /// file (created with mode 0600; an existing path is refused). The link is never printed.
    #[arg(long, value_name = "PATH")]
    pub claim_link_out: Option<PathBuf>,
    /// Recovery: delete the admin's credential, revoke its open links and write a new link to
    /// --claim-link-out (required with it). Never reads KELTA_BOOTSTRAP_ADMIN_PASSWORD.
    #[arg(long, requires = "claim_link_out")]
    pub reset_admin_credential: bool,
}

/// The config of `kn bootstrap`.
#[derive(Clone)]
pub struct Config {
    /// Postgres.
    pub database: Database,
    /// Logs and OTLP export.
    pub telemetry: Telemetry,
    /// `KELTA_AUTH_ISSUER_URI`: the claim link's base.
    pub issuer: IssuerBase,
    /// `KN_BOOTSTRAP_TENANT_SLUG`.
    pub tenant_slug: String,
    /// `KN_BOOTSTRAP_TENANT_NAME`.
    pub tenant_name: String,
    /// `KN_BOOTSTRAP_ADMIN_EMAIL`.
    pub admin_email: String,
    /// `KELTA_BOOTSTRAP_ADMIN_PASSWORD`, when set and not empty.
    pub admin_password: Option<Secret<String>>,
    /// `KN_BOOTSTRAP_LOCAL_PASSWORD`: the password is a local stack's well-known one. Only with a
    /// loopback issuer, and never without a password.
    pub local_password: bool,
    /// `KN_BOOTSTRAP_APP_URL`, when set and not empty: the platform's own address.
    pub app_url: Option<IssuerBase>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("issuer", &self.issuer.as_str())
            .field("tenant_slug", &self.tenant_slug)
            .field("admin_password", &self.admin_password.as_ref().map(|_| "set"))
            .field("local_password", &self.local_password)
            .field("app_url", &self.app_url.as_ref().map(IssuerBase::as_str))
            .finish_non_exhaustive()
    }
}

fn required(vars: &BTreeMap<String, String>, name: &str, errors: &mut Vec<ConfigError>) -> String {
    match vars.get(name).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(value) => value.to_owned(),
        None => {
            errors.push(ConfigError {
                variable: name.to_owned(),
                problem: "is required".to_owned(),
            });
            String::new()
        }
    }
}

impl Config {
    /// Reads and checks the given variables: every problem together, one per variable, never a
    /// value.
    pub fn from_vars<I, K, V>(vars: I) -> Result<Self, ConfigErrors>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self::from_vars_with(vars, &[identity_config::VARS])
    }

    /// Parses command input while accepting all bootstrap names of the calling binary.
    pub fn from_vars_with<I, K, V>(vars: I, declared: &[ServiceVars]) -> Result<Self, ConfigErrors>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let ours: BTreeMap<String, String> = vars.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        let mut errors = Vec::new();
        let base = DatabaseBootstrap::from_vars_with(ours.clone(), declared)
            .map_err(|e| errors.extend(e.0))
            .ok();
        let issuer = identity_config::issuer_from(&ours).map_err(|e| errors.extend(e.0)).ok();
        let tenant_slug = required(&ours, BOOTSTRAP_TENANT_SLUG, &mut errors);
        let tenant_name = required(&ours, BOOTSTRAP_TENANT_NAME, &mut errors);
        let admin_email = required(&ours, BOOTSTRAP_ADMIN_EMAIL, &mut errors);
        if !admin_email.is_empty() && !admin_email.contains('@') {
            errors.push(ConfigError {
                variable: BOOTSTRAP_ADMIN_EMAIL.to_owned(),
                problem: "must be an email address".to_owned(),
            });
        }
        // A password is used as given (spaces count); an empty value is unset.
        let admin_password = ours
            .get(BOOTSTRAP_ADMIN_PASSWORD)
            .filter(|v| !v.is_empty())
            .map(|v| Secret::new(v.clone()));
        let asked = match ours.get(BOOTSTRAP_LOCAL_PASSWORD).map_or("", |v| v.trim()) {
            "true" => true,
            "false" | "" => false,
            _ => {
                errors.push(ConfigError {
                    variable: BOOTSTRAP_LOCAL_PASSWORD.to_owned(),
                    problem: "must be true or false".to_owned(),
                });
                false
            }
        };
        let local_password = asked && admin_password.is_some();
        if local_password && issuer.as_ref().is_some_and(|i| !i.is_loopback()) {
            errors.push(ConfigError {
                variable: BOOTSTRAP_LOCAL_PASSWORD.to_owned(),
                problem: "is only for a stack whose KELTA_AUTH_ISSUER_URI is a loopback address".to_owned(),
            });
        }
        let app_url = ours
            .get(BOOTSTRAP_APP_URL)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .and_then(|v| {
                IssuerBase::parse(v)
                    .map_err(|problem| {
                        errors.push(ConfigError {
                            variable: BOOTSTRAP_APP_URL.to_owned(),
                            problem,
                        });
                    })
                    .ok()
            });
        match (base, issuer) {
            (Some(base), Some(issuer)) if errors.is_empty() => Ok(Self {
                database: base.database,
                telemetry: base.telemetry,
                issuer,
                tenant_slug,
                tenant_name,
                admin_email,
                admin_password,
                local_password,
                app_url,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }

    /// Reads and checks the process environment.
    pub fn from_env() -> Result<Self, ConfigErrors> {
        Self::from_vars(identity_config::env_vars())
    }

    /// Reads command input with the caller's full declared environment.
    pub fn from_env_with(declared: &[ServiceVars]) -> Result<Self, ConfigErrors> {
        Self::from_vars_with(identity_config::env_vars(), declared)
    }
}

/// How the run left the admin's credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The admin had a credential and keeps it.
    Kept,
    /// `KELTA_BOOTSTRAP_ADMIN_PASSWORD` was stored, to be changed at the first sign-in.
    PasswordSet,
    /// `KELTA_BOOTSTRAP_ADMIN_PASSWORD` was stored loopback-only, with no change asked for
    /// (`KN_BOOTSTRAP_LOCAL_PASSWORD`).
    LocalPasswordSet,
    /// A claim link was written to `--claim-link-out`.
    LinkWritten,
    /// `--reset-admin-credential`: the credential is gone and a link was written.
    CredentialReset,
    /// No credential and nothing to set one with ([`GUIDANCE`]).
    NoCredential,
}

/// What a run did with `KN_BOOTSTRAP_APP_URL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppUrl {
    /// The variable is not set.
    NotGiven,
    /// `platform.public-base-url` already holds it.
    Unchanged,
    /// It was written.
    Written,
    /// The setting holds another address, and one of the two is public: the stored one stays.
    Kept,
}

/// What a run did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The bootstrap tenant.
    pub tenant: TenantId,
    /// Its admin.
    pub admin: Uuid,
    /// This run provisioned the tenant.
    pub provisioned: bool,
    /// This run granted platform admin.
    pub granted: bool,
    /// The admin's credential.
    pub access: Access,
    /// The platform's own address.
    pub app_url: AppUrl,
}

/// Why a run refused or failed (each exits `1`).
#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    /// The tenant exists and has no user with the email.
    #[error("no user with KN_BOOTSTRAP_ADMIN_EMAIL in tenant {0}")]
    NoAdmin(String),
    /// The user with the email is not `ACTIVE` or not `INTERNAL`.
    #[error("the KN_BOOTSTRAP_ADMIN_EMAIL user of tenant {0} is not an ACTIVE INTERNAL user")]
    AdminNotActiveInternal(String),
    /// The password variable breaks a rule.
    #[error("KELTA_BOOTSTRAP_ADMIN_PASSWORD breaks the password rules: {0}")]
    WeakPassword(String),
    /// `--claim-link-out` could not be created or written.
    #[error("--claim-link-out: {0}")]
    Out(#[from] OutFileError),
    /// The schema or the core package is behind.
    #[error("{0}")]
    NotMigrated(String),
    /// Provisioning refused the tenant.
    #[error("provision tenant: {0}")]
    Provision(String),
    /// The grant was refused.
    #[error("grant platform admin: {0}")]
    Grant(String),
    /// A concurrent mint won.
    #[error("a concurrent claim-link mint won; run again")]
    MintConflict,
    /// The database or the settings failed.
    #[error("{0}")]
    Failed(String),
}

fn failed<E: std::fmt::Display>(context: &str) -> impl Fn(E) -> BootstrapError + '_ {
    move |e| BootstrapError::Failed(format!("{context}: {e}"))
}

fn api_error(e: &ApiError) -> String {
    format!("{} {}", e.status().as_u16(), e.code())
}

/// One `security` line of a bootstrap action (step 7).
fn security(action: &str, slug: &str, email: &str) {
    tracing::info!(
        target: "security",
        action,
        actor = "bootstrap",
        tenant_slug = slug,
        admin_email = email,
        "bootstrap"
    );
}

/// The admin, as the core steps found or made it.
#[derive(Clone, Debug)]
struct Admin {
    id: Uuid,
    email: String,
    display_name: String,
}

/// The user with `email` in `tenant`, read in the core steps' `PlatformTx`: id, status, type,
/// first and last name.
const ADMIN_BY_EMAIL: &str = "SELECT id, status, user_type, first_name, last_name FROM platform_user \
     WHERE tenant_id = $1 AND email = $2";

type AdminRow = (Uuid, String, String, Option<String>, Option<String>);

/// `kn bootstrap`: reads the environment, runs, prints [`GUIDANCE`] when the admin is left
/// without a credential, and answers the exit code (`0`, `1`, or `78` for the config).
/// `migrate_command` is what a schema or package that is behind names.
pub fn main(args: &BootstrapArgs, build: BuildInfo, migrate_command: &'static str) -> ExitCode {
    main_with(args, build, migrate_command, &[identity_config::VARS])
}

/// Runs the command with the declarations of its containing binary (p2/13).
pub fn main_with(
    args: &BootstrapArgs,
    build: BuildInfo,
    migrate_command: &'static str,
    declared: &[ServiceVars],
) -> ExitCode {
    let config = match Config::from_env_with(declared) {
        Ok(config) => config,
        Err(errors) => return crate::config_failure(&errors),
    };
    crate::job(
        &config.telemetry,
        build,
        "bootstrap",
        run(&config, args, migrate_command),
        |report: &Report| {
            tracing::info!(
                tenant_id = %report.tenant,
                admin_id = %report.admin,
                provisioned = report.provisioned,
                granted = report.granted,
                access = ?report.access,
                app_url = ?report.app_url,
                "bootstrap done"
            );
            if report.access == Access::NoCredential {
                eprintln!("{GUIDANCE}");
            }
        },
    )
}

/// Runs bootstrap on `config.database`. It loads the distribution set from the registry first
/// (kn-dev spec p4/07 C28, as core's serve, `migrate` and operator commands do), so the system
/// registry it builds checks the same package hash as serve once a module outside core's index
/// (kn-notify) has registered its own version; without it the first tenant would be refused as
/// `PackageNotCurrent`.
pub async fn run(
    config: &Config,
    args: &BootstrapArgs,
    migrate_command: &'static str,
) -> Result<Report, BootstrapError> {
    let database = config.database.clone();
    tokio::task::spawn_blocking(move || kn_core::module_seed::load_distribution(&database))
        .await
        .map_err(failed("the distribution modules"))?
        .map_err(failed("the distribution modules"))?;
    let (db, settings, tenants) =
        kn_core::settings::connect(&config.database, DbOptions::default()).map_err(failed("database"))?;
    let result = run_on(&db, &settings, &tenants, config, args, migrate_command).await;
    db.close().await;
    result
}

/// [`run`] on a pool and core's settings over it (not loaded yet).
pub(crate) async fn run_on(
    db: &Db,
    settings: &Settings,
    tenants: &TenantRegistry,
    config: &Config,
    args: &BootstrapArgs,
    migrate_command: &'static str,
) -> Result<Report, BootstrapError> {
    for set in [kn_core::schema::migrations(), kn_identity::migrate::migrations()] {
        check_schema(db, &set, migrate_command)
            .await
            .map_err(|e| BootstrapError::NotMigrated(e.to_string()))?;
    }
    settings.load().await.map_err(failed("settings"))?;
    let values = IdentitySettings::new(settings.clone()).platform();
    let slug = normalize_slug(&config.tenant_slug);
    let core = core_steps(db, settings, tenants, config, &slug, migrate_command).await?;
    let app_url = write_app_url(db, settings, &values, config, &slug, &core).await?;
    let access = first_access(db, &values, config, args, &slug, core.tenant, &core.admin).await?;
    Ok(Report {
        tenant: core.tenant,
        admin: core.admin.id,
        provisioned: core.provisioned,
        granted: core.granted,
        access,
        app_url,
    })
}

/// Kn-dev spec ops/dev-quickstart C4: `KN_BOOTSTRAP_APP_URL` as `platform.public-base-url`, through
/// core's settings service, so the change is checked and broadcast as any other (rule 3). A local
/// stack may move its port; a public address is never replaced.
async fn write_app_url(
    db: &Db,
    settings: &Settings,
    values: &Values,
    config: &Config,
    slug: &str,
    core: &CoreDone,
) -> Result<AppUrl, BootstrapError> {
    let Some(url) = &config.app_url else {
        return Ok(AppUrl::NotGiven);
    };
    if let Some(stored) = values.public_base_url() {
        if stored == url.as_str() {
            return Ok(AppUrl::Unchanged);
        }
        let both_local = url.is_loopback() && IssuerBase::parse(&stored).is_ok_and(|stored| stored.is_loopback());
        if !both_local {
            tracing::warn!(
                stored = %stored,
                given = url.as_str(),
                "platform.public-base-url keeps its value: KN_BOOTSTRAP_APP_URL is ignored"
            );
            return Ok(AppUrl::Kept);
        }
    }
    SettingsService::new(
        db.clone(),
        settings.clone(),
        core.pipeline.clone(),
        // Nothing in this process reads the change: the serving processes get the broadcast.
        core_events::ConfigDispatcher::new(),
    )
    .put(
        &ACTOR,
        None,
        PUBLIC_BASE_URL,
        &Target::Platform,
        serde_json::json!(url.as_str()),
    )
    .await
    .map_err(failed(PUBLIC_BASE_URL))?;
    security("bootstrap.public_base_url_set", slug, &core.admin.email);
    Ok(AppUrl::Written)
}

struct CoreDone {
    tenant: TenantId,
    admin: Admin,
    provisioned: bool,
    granted: bool,
    pipeline: Pipeline,
}

/// Steps 2 to 4 in one `PlatformTx` under the C10 lock.
async fn core_steps(
    db: &Db,
    settings: &Settings,
    tenants: &TenantRegistry,
    config: &Config,
    slug: &str,
    migrate_command: &'static str,
) -> Result<CoreDone, BootstrapError> {
    let registry = Arc::new(
        kn_core::wiring::registry_with(kn_core::settings::regex_backtrack_limit(settings))
            .map_err(|problems| BootstrapError::Failed(problems.join("; ")))?,
    );
    let outbox = Outbox::connect(db).await.map_err(failed("outbox"))?;
    // No NATS here: the events go through the outbox, and the relay publishes them.
    // Core's audit queue: `tenant.created` and the grant are core's events (spec p2/11, C8).
    let audit = kn_core::audit::outbox();
    audit.load(db).await.map_err(failed("audit outbox"))?;
    let emitter = Emitter::new(outbox, || None).with_audit(kn_core::audit::queue(audit));
    let grants = Grants::new(db.clone(), tenants.clone(), emitter.clone());
    let hooks = kn_core::wiring::hooks(&registry, settings, &grants)
        .map_err(|problems| BootstrapError::Failed(problems.join("; ")))?;
    let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
    let provisioner = Provisioner::new(
        pipeline.clone(),
        Loader::new(registry, emitter.clone()),
        settings.clone(),
        // The issuer base's path segment is reserved too (spec p1/10 Q7): a first tenant named
        // `auth` under `https://example.test/auth` would shadow the issuer.
        Arc::new(kn_core::tenancy::CoreSegments::new(Some(config.issuer.path()))),
    );
    let email = normalize_login(&config.admin_email);

    let mut tx = db.begin_platform(BOOTSTRAP_TX).await.map_err(failed("database"))?;
    grant::lock(tx.conn()).await.map_err(failed("C10 lock"))?;
    let mut pending = Vec::new();
    let existing = core_tenancy::registry::read_all(&mut tx)
        .await
        .map_err(failed("tenants"))?
        .into_iter()
        .find(|t| t.slug == slug);
    let (tenant, admin, provisioned) = match existing {
        Some(found) => {
            let admin = existing_admin(&mut tx, found.id, slug, &email).await?;
            (found.id, admin, false)
        }
        None => {
            let new = NewTenant {
                slug: slug.to_owned(),
                name: config.tenant_name.clone(),
                edition: None,
                admin_email: email.clone(),
                admin_first_name: None,
                admin_last_name: None,
            };
            let done = provisioner
                .provision(&mut tx, &ACTOR, None, new)
                .await
                .map_err(|e| provision_error(&e, migrate_command))?;
            let id = done
                .tenant
                .get("id")
                .and_then(serde_json::Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .and_then(|id| TenantId::from_uuid(id).ok())
                .ok_or_else(|| BootstrapError::Failed("a provisioned tenant without an id".into()))?;
            pending.extend(done.pending);
            let admin = Admin {
                id: done.admin_user_id,
                display_name: display_name(None, None, &email),
                email: email.clone(),
            };
            (id, admin, true)
        }
    };
    let effective = grants
        .effective(|_| false)
        .await
        .map_err(|e| BootstrapError::Grant(api_error(&e)))?;
    let granted = if effective == 0 {
        let done = grant::grant_platform_admin(&emitter, &mut tx, tenant, admin.id)
            .await
            .map_err(|e| BootstrapError::Grant(api_error(&e)))?;
        let made = !done.pending.is_empty();
        pending.extend(done.pending);
        made
    } else {
        false
    };
    emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(failed("commit"))?;
    if provisioned {
        security("bootstrap.tenant_provisioned", slug, &admin.email);
    }
    if granted {
        security("bootstrap.platform_admin_granted", slug, &admin.email);
    }
    Ok(CoreDone {
        tenant,
        admin,
        provisioned,
        granted,
        pipeline,
    })
}

fn provision_error(error: &ProvisionError, migrate_command: &str) -> BootstrapError {
    match error {
        ProvisionError::PackageNotCurrent => BootstrapError::NotMigrated(format!(
            "the core package is not installed or not current: run `{migrate_command}` first"
        )),
        other => BootstrapError::Provision(other.to_string()),
    }
}

/// Step 3 for an existing tenant: its `ACTIVE` `INTERNAL` user with the email.
async fn existing_admin(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    slug: &str,
    email: &str,
) -> Result<Admin, BootstrapError> {
    let row: Option<AdminRow> = sqlx::query_as(ADMIN_BY_EMAIL)
        .bind(tenant.as_uuid())
        .bind(email)
        .fetch_optional(tx.conn())
        .await
        .map_err(failed("users"))?;
    let Some((id, status, user_type, first, last)) = row else {
        return Err(BootstrapError::NoAdmin(slug.to_owned()));
    };
    if status != "ACTIVE" || user_type != "INTERNAL" {
        return Err(BootstrapError::AdminNotActiveInternal(slug.to_owned()));
    }
    Ok(Admin {
        id,
        display_name: display_name(first.as_deref(), last.as_deref(), email),
        email: email.to_owned(),
    })
}

/// Steps 5 and 6 in one `TenantTx` of the tenant (kn-identity's tables are tenant tables; one
/// tenant write path, spec 02 R9), under kn-identity's user lock.
async fn first_access(
    db: &Db,
    values: &Values,
    config: &Config,
    args: &BootstrapArgs,
    slug: &str,
    tenant: TenantId,
    admin: &Admin,
) -> Result<Access, BootstrapError> {
    let scope = store::scope(tenant);
    // A one-shot command: its rows wait for the serving processes' audit relays.
    let queue = store::audit_queue(audit::capacity_view());
    queue.outbox().load(db).await.map_err(failed("audit queue"))?;
    let mut staged = Staged::new();
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity-admin:bootstrap"))
        .await
        .map_err(failed("database"))?;
    tx.security_metadata_shared(tenant)
        .await
        .map_err(failed("security metadata guard"))?;
    sql::lock_user(&mut tx, admin.id).await.map_err(failed("user lock"))?;
    if args.reset_admin_credential {
        let Some(path) = &args.claim_link_out else {
            // clap refuses the flag alone (exit 2); a library caller gets the same refusal.
            return Err(BootstrapError::Failed(
                "--reset-admin-credential needs --claim-link-out".into(),
            ));
        };
        let mut file = OutFile::create(path)?;
        sql::delete_credential(&mut tx, admin.id)
            .await
            .map_err(failed("credential"))?;
        for link in sql::revoke_open_links(&mut tx, admin.id, RESET_REASON, None)
            .await
            .map_err(failed("claim links"))?
        {
            claim::audit(
                "claim_link.revoked",
                link,
                tenant.as_uuid(),
                admin.id,
                None,
                Some(RESET_REASON),
            );
        }
        let url = mint_link(&mut tx, values, config, slug, admin, &queue, &mut staged).await?;
        let reset = events::credential_reset(admin.id).build().map_err(failed("audit"))?;
        staged.enqueue(&queue, &mut tx, reset).await.map_err(failed("audit"))?;
        file.write(&url)?;
        staged.commit(&queue, tx).await.map_err(failed("commit"))?;
        file.keep();
        security("bootstrap.credential_reset", slug, &admin.email);
        return Ok(Access::CredentialReset);
    }
    if sql::has_credential(&mut tx, admin.id)
        .await
        .map_err(failed("credential"))?
    {
        tx.rollback().await.map_err(failed("rollback"))?;
        if config.admin_password.is_some() || args.claim_link_out.is_some() {
            tracing::info!(
                tenant_slug = slug,
                admin_email = %admin.email,
                "the admin has a credential: KELTA_BOOTSTRAP_ADMIN_PASSWORD and --claim-link-out are ignored"
            );
        }
        return Ok(Access::Kept);
    }
    if let Some(password) = &config.admin_password {
        let broken = policy::violation_texts(
            &values.password_rules(),
            password.expose(),
            &admin.email,
            &admin.display_name,
        );
        if !broken.is_empty() {
            return Err(BootstrapError::WeakPassword(broken.join("; ")));
        }
        let hash = Hasher::new(1)
            .hash(password.clone(), values.argon2(), values.hash_queue())
            .await
            .ok()
            .flatten()
            .ok_or_else(|| BootstrapError::Failed("the password could not be hashed".into()))?;
        let standing = if config.local_password {
            sql::Standing::LoopbackOnly
        } else {
            sql::Standing::MustChange
        };
        sql::insert_credential(&mut tx, admin.id, &hash, standing)
            .await
            .map_err(failed("credential"))?;
        let changed = events::password_changed(kn_audit::Actor::operator(), admin.id, false, true, 0, None)
            .build()
            .map_err(failed("audit"))?;
        staged
            .enqueue(&queue, &mut tx, changed)
            .await
            .map_err(failed("audit"))?;
        staged.commit(&queue, tx).await.map_err(failed("commit"))?;
        if config.local_password {
            security("bootstrap.loopback_credential_set", slug, &admin.email);
            return Ok(Access::LocalPasswordSet);
        }
        security("bootstrap.credential_set", slug, &admin.email);
        return Ok(Access::PasswordSet);
    }
    if let Some(path) = &args.claim_link_out {
        let mut file = OutFile::create(path)?;
        let url = mint_link(&mut tx, values, config, slug, admin, &queue, &mut staged).await?;
        file.write(&url)?;
        staged.commit(&queue, tx).await.map_err(failed("commit"))?;
        file.keep();
        security("bootstrap.claim_link_minted", slug, &admin.email);
        return Ok(Access::LinkWritten);
    }
    tx.rollback().await.map_err(failed("rollback"))?;
    Ok(Access::NoCredential)
}

/// Mints the admin's link (expiry `identity.bootstrap.claim-link-ttl-minutes` on the database
/// clock), minted as by a platform admin; answers its URL.
async fn mint_link(
    tx: &mut TenantTx<'_>,
    values: &Values,
    config: &Config,
    slug: &str,
    admin: &Admin,
    queue: &AuditQueue,
    staged: &mut Staged,
) -> Result<Secret<String>, BootstrapError> {
    let now = sql::fresh_now(tx).await.map_err(failed("clock"))?;
    let expires_at = now + values.bootstrap_link_ttl();
    let minter = Minter {
        caller: None,
        platform_admin: true,
    };
    match claim::mint(tx, admin.id, &admin.email, expires_at, minter, queue, staged).await {
        Ok(minted) => Ok(claim::url(&config.issuer.tenant_issuer(slug), &minted.token)),
        Err(MintError::Conflict) => Err(BootstrapError::MintConflict),
        Err(MintError::CredentialExists) => Err(BootstrapError::Failed("the admin has a credential".into())),
        Err(MintError::Db(e)) => Err(BootstrapError::Failed(format!("claim link: {e}"))),
    }
}

#[cfg(test)]
mod tests;
