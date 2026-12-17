//! `kn-core modules keys rotate` (kn-dev spec p4/02 C3 (c)): rotates a module signing ring from an
//! operator's shell. It reads `DATABASE_*` and the field-key ring (`KELTA_ENCRYPTION_KEY`,
//! `KELTA_ENCRYPTION_KEY_PREVIOUS`) as `protection` does, writes the rotation, `ConfigChanged`
//! for `module-signing-keys` and the audit entry through the outboxes (the running replicas'
//! relays publish them), and prints one JSON line per rotation. Exit `0` when every rotation
//! happened, `1` when one was refused (`ROTATION_TOO_SOON`) or failed, `2` on usage and `78` on
//! configuration.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use clap::Subcommand;
use core_modules::keys::{RingError, RotateRequest, Trigger};
use core_modules::ring::Purpose;
use core_outbox::Emitter;
use kn_config::{DatabaseBootstrap, ServiceVars};
use kn_db::{Db, DbOptions};
use kn_outbox::Outbox;
use serde_json::json;

use super::{MIN_ROTATION_INTERVAL, RotateError, rotate};
use crate::cli::{config_errors, run_command};

/// `kn-core modules …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ModulesCommand {
    /// The module signing rings (kn-dev spec p4/02).
    Keys {
        /// What to do.
        #[command(subcommand)]
        command: KeysCommand,
    },
}

/// `kn-core modules keys …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum KeysCommand {
    /// Rotate a ring: `next` signs, `current` stays published one more period, a fresh `next`.
    /// Both rings when `--purpose` is omitted.
    Rotate {
        /// The ring: `module-call` or `principal-grant`.
        #[arg(long, value_parser = ["module-call", "principal-grant"])]
        purpose: Option<String>,
        /// Replace every stored key of the ring (a suspected leak).
        #[arg(long)]
        emergency: bool,
        /// Why, for the rotation record and the audit entry (at most 500 characters).
        #[arg(long)]
        reason: Option<String>,
    },
}

/// `modules …` in the `kn-core` binary.
pub fn modules(command: ModulesCommand) -> ExitCode {
    modules_with(command, &[crate::config::VARS])
}

/// [`modules`] in a binary that also runs other services: the config read accepts the `KN_*`
/// names `declared` lists.
pub fn modules_with(command: ModulesCommand, declared: &[ServiceVars]) -> ExitCode {
    let ModulesCommand::Keys {
        command: KeysCommand::Rotate {
            purpose,
            emergency,
            reason,
        },
    } = command;
    if reason.as_ref().is_some_and(|r| r.chars().count() > 500) {
        eprintln!("--reason is at most 500 characters");
        return ExitCode::from(2);
    }
    let database = match DatabaseBootstrap::from_env_with(declared) {
        Ok(config) => config,
        Err(errors) => return config_errors(&errors),
    };
    let keys = match crate::protection::ring_from_env() {
        Ok(keys) => keys,
        Err(errors) => return config_errors(&errors),
    };
    let purposes: Vec<Purpose> = match purpose.as_deref() {
        Some(name) => Purpose::parse(name).into_iter().collect(),
        None => Purpose::ALL.to_vec(),
    };
    let out = &mut std::io::stdout().lock();
    run_command(async move {
        let db = Db::connect(&database.database, DbOptions::default())?;
        // Spec p10/18 R16: the ring seals through the key directory, so the command attaches it.
        let provider = crate::protection::keys::ProviderConfig::from(|name| std::env::var(name).ok())
            .map_err(|e| e.to_string())?;
        crate::protection::keys::attach(&keys, db.clone(), None, provider).map_err(|e| e.to_string())?;
        let done = rotate_all(&db, Arc::new(keys), &purposes, emergency, reason, out).await;
        db.close().await;
        done
    })
}

async fn rotate_all(
    db: &Db,
    keys: Arc<core_protection::FieldKeys>,
    purposes: &[Purpose],
    emergency: bool,
    reason: Option<String>,
    out: &mut dyn Write,
) -> Result<bool, kn_service::BoxError> {
    let tenants = core_tenancy::TenantRegistry::new(db.clone());
    let settings = crate::settings::over(db, &tenants);
    settings.load().await?;
    let min_interval = settings.platform().u64_or(MIN_ROTATION_INTERVAL, 60);
    let audit = crate::audit::outbox();
    audit.load(db).await?;
    let emitter = Emitter::new(Outbox::connect(db).await?, || None).with_audit(crate::audit::queue(audit));
    let mut all = true;
    for &purpose in purposes {
        let request = RotateRequest {
            purpose,
            emergency,
            reason: reason.clone(),
            trigger: Trigger::Command,
            rotated_by: None,
            min_interval_seconds: i64::try_from(min_interval).unwrap_or(60),
        };
        match rotate(db, &emitter, &keys, &request, None, None).await {
            Ok(rotation) => writeln!(
                out,
                "{}",
                json!({
                    "purpose": purpose.as_str(),
                    "rotation": rotation.id.to_string(),
                    "emergency": rotation.emergency,
                    "activatedKid": rotation.activated_kid,
                    "retiredKid": rotation.retired_kid,
                    "discardedKids": rotation.discarded_kids,
                    "nextKid": rotation.next_kid,
                })
            )?,
            Err(RotateError::Ring(RingError::TooSoon)) => {
                all = false;
                writeln!(
                    out,
                    "{}",
                    json!({"purpose": purpose.as_str(), "code": super::ROTATION_TOO_SOON})
                )?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(all)
}
