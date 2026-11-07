//! `kn-core ui reset <tenant-slug> [--type <t> --key <k> | --admin-ui] [--disable-colliding]
//! [--dry-run]` (spec p2/41 → Recovery, R22): the reset engine ([`core_metadata::reset`]) for one
//! tenant with no sign-in, for an operator rescuing a tenant whose admin screens are broken.
//!
//! - Reads `DATABASE_*` only, and the settings from the database.
//! - Runs as `Actor::Platform("ui-reset")` (`changeSource` `SYSTEM`) in one labelled platform
//!   transaction for that tenant, with the reset's fence first; every write stage runs, the
//!   validators included, and the events go through the outbox.
//! - Prints JSON lines in the loader's report format, one per row and a summary, with no row
//!   content: the type, the key, the action, and on a refusal its code and pointer.
//! - Ignores "managed by git" and says so in the summary: an operator outranks that setting.
//! - `--dry-run` rolls back. Exits `0` when done, `1` when refused or failed, `78` on a config
//!   problem.

use std::io::Write;
use std::sync::Arc;

use clap::Subcommand;
use core_metadata::config::ConfigTypes;
use core_metadata::reset::{self, Outcome, ResetError, Scope};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, Pipeline};
use core_outbox::Emitter;
use kn_db::{Db, DbOptions, TenantId};
use kn_service::BoxError;
use serde_json::{Value, json};

/// The report's `step`.
pub const STEP: &str = "ui-reset";

/// `kn-core ui …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum UiCommand {
    /// Return package rows of one tenant to the content embedded in this binary.
    #[command(group = clap::ArgGroup::new("target").required(true).args(["config_type", "admin_ui"]))]
    Reset {
        /// The tenant, by slug.
        tenant: String,
        /// One row's config type (with `--key`).
        #[arg(long = "type", requires = "key")]
        config_type: Option<String>,
        /// One row's natural key (with `--type`).
        #[arg(long, requires = "config_type")]
        key: Option<String>,
        /// Every modified or deleted package row of the admin set.
        #[arg(long, conflicts_with_all = ["config_type", "key"])]
        admin_ui: bool,
        /// With `--admin-ui`: disable a colliding tenant row instead of refusing.
        #[arg(long, requires = "admin_ui")]
        disable_colliding: bool,
        /// Report what would change, then roll back.
        #[arg(long)]
        dry_run: bool,
    },
}

impl UiCommand {
    fn scope(&self) -> (&str, Scope, bool) {
        let UiCommand::Reset {
            tenant,
            config_type,
            key,
            admin_ui,
            disable_colliding,
            dry_run,
        } = self;
        let scope = match (config_type, key) {
            (Some(config_type), Some(key)) if !admin_ui => Scope::One {
                config_type: config_type.clone(),
                key: key.clone(),
            },
            _ => Scope::AdminUi {
                disable_colliding: *disable_colliding,
            },
        };
        (tenant, scope, *dry_run)
    }
}

/// One report line of a row.
fn item_line(tenant: TenantId, config_type: &str, key: &str, action: &str) -> Value {
    json!({
        "kind": "item",
        "step": STEP,
        "tenant": tenant.as_uuid(),
        "collection": config_type,
        "naturalKey": key,
        "action": action,
    })
}

/// A refusal's lines: codes and pointers, never a value or a detail that may quote one.
fn refusal_lines(tenant: Option<TenantId>, error: &ResetError) -> Vec<Value> {
    let failed = |config_type: &str, key: &str, errors: Vec<Value>| {
        let mut line = json!({
            "kind": "item",
            "step": STEP,
            "collection": config_type,
            "naturalKey": key,
            "action": "failed",
            "errors": errors,
        });
        if let Some(tenant) = tenant {
            line["tenant"] = json!(tenant.as_uuid());
        }
        line
    };
    let pointers = |errors: &[FieldError]| {
        errors
            .iter()
            .map(|e| json!({"code": e.code(), "pointer": e.pointer()}))
            .collect::<Vec<_>>()
    };
    match error {
        ResetError::NotAvailable { config_type, key } => {
            vec![failed(
                config_type,
                key,
                vec![json!({"code": reset::RESET_NOT_AVAILABLE})],
            )]
        }
        ResetError::NotFound { config_type, key } => {
            vec![failed(config_type, key, vec![json!({"code": "NOT_FOUND"})])]
        }
        ResetError::Invalid { row, errors } => vec![failed(&row.kind, &row.key, pointers(errors))],
        ResetError::Write(error) => {
            let code = match error {
                core_metadata::WriteError::Validation(errors)
                | core_metadata::WriteError::Rule(errors)
                | core_metadata::WriteError::View { errors, .. } => {
                    return vec![failed("", "", pointers(errors))];
                }
                core_metadata::WriteError::Conflict { code, .. } => (*code).to_owned(),
                other => other.status().to_string(),
            };
            vec![json!({"kind": "error", "step": STEP, "code": code})]
        }
    }
}

fn summary_line(outcome: Option<&Outcome>, dry_run: bool, ok: bool) -> Value {
    let count = |action: &str| outcome.map_or(0, |o| o.items.iter().filter(|i| i.action.as_str() == action).count());
    json!({
        "kind": "summary",
        "step": STEP,
        "actions": {
            "updated": count("updated"),
            "created": count("created"),
            "unchanged": count("unchanged"),
            "disabled": count("disabled"),
        },
        "changed": ok && outcome.is_some_and(Outcome::changed),
        "dryRun": dry_run,
        "managedByGit": "ignored",
    })
}

fn print(out: &mut dyn Write, line: &Value) -> std::io::Result<()> {
    writeln!(out, "{line}")
}

/// The pipeline `ui reset` writes through: core's hooks over settings read from the database, and
/// an outbox the transaction commits into.
async fn pipeline(db: &Db) -> Result<Pipeline, BoxError> {
    let registry = crate::wiring::registry().map_err(|problems| problems.join("; "))?;
    let registry = Arc::new(registry);
    let tenants = core_tenancy::TenantRegistry::new(db.clone());
    let settings = crate::settings::over(db, &tenants);
    settings.load().await?;
    let outbox = kn_outbox::Outbox::connect(db).await?;
    let emitter = Emitter::new(outbox, || None);
    let grants = core_authz::grant::Grants::new(db.clone(), tenants, emitter.clone());
    let hooks = crate::wiring::hooks(&registry, &settings, &grants).map_err(|problems| problems.join("; "))?;
    Ok(Pipeline::new(registry, Arc::new(hooks), emitter))
}

/// Runs `command` on `db`, writing the report to `out`. `Ok(true)` when the reset was done (or,
/// with `--dry-run`, would be), `Ok(false)` when it was refused.
///
/// # Errors
/// A database or wiring failure.
pub async fn run(db: &Db, command: &UiCommand, out: &mut dyn Write) -> Result<bool, BoxError> {
    let (slug, scope, dry_run) = command.scope();
    let pipeline = pipeline(db).await?;
    let tenant = reset::tenant_by_slug(db, slug).await?;
    let Some(tenant) = tenant else {
        print(out, &json!({"kind": "error", "step": STEP, "code": "TENANT_NOT_FOUND"}))?;
        print(out, &summary_line(None, dry_run, false))?;
        return Ok(false);
    };
    let types = ConfigTypes::new(pipeline.registry_arc());
    let platform = core_settings::definitions::DefinitionRows::new(crate::settings::over(
        db,
        &core_tenancy::TenantRegistry::new(db.clone()),
    ));
    let allowed = |_: &str| true;
    let inputs = reset::Inputs {
        types: &types,
        platform: &platform,
        allowed: &allowed,
    };
    let request = reset::platform_request();
    let precondition = |_: &Record| Ok(());
    let mut tx = reset::begin_platform(db, tenant).await?;
    let run = reset::reset(
        &pipeline,
        &mut Tx::PlatformFor(&mut tx, tenant),
        &request,
        &inputs,
        &scope,
        &precondition,
    )
    .await;
    let mut outcome = match run {
        Ok(outcome) => outcome,
        Err(error) => {
            tx.rollback().await?;
            for line in refusal_lines(Some(tenant), &error) {
                print(out, &line)?;
            }
            print(out, &summary_line(None, dry_run, false))?;
            return Ok(false);
        }
    };
    let pending = std::mem::take(&mut outcome.pending);
    if dry_run {
        drop(pending);
        tx.rollback().await?;
    } else {
        pipeline.emitter().outbox().commit_platform(tx, pending).await?;
    }
    for item in &outcome.items {
        print(
            out,
            &item_line(tenant, &item.config_type, &item.key, item.action.as_str()),
        )?;
    }
    print(out, &summary_line(Some(&outcome), dry_run, true))?;
    Ok(true)
}

/// Opens the pool from `DATABASE_*` and runs [`run`], printing to stdout.
pub(crate) async fn main(database: kn_config::Database, command: UiCommand) -> Result<bool, BoxError> {
    let db = Db::connect(&database, DbOptions::default())?;
    let done = run(&db, &command, &mut std::io::stdout().lock()).await;
    db.close().await;
    done
}
