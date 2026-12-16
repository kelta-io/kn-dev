//! The key actions as operator commands (spec p10/18 R22, R27-R30): `keys` lists a tenant's data
//! keys, `revoke`, `restore`, `rotate`, `destroy` and `rewrap-keys` change them. Each state
//! change runs in one transaction with R19's broadcast, then appends a row to the actions log
//! (R28) and a `security` log line. Output holds ids, states and counts, never a key, a wrapped
//! value or a context. `destroy` is irreversible and says so.

use std::io::Write;

use core_protection::{DekId, DekState, Owner, PURPOSES};
use serde::Serialize;
use uuid::Uuid;

use super::Outcome;
use super::keys::{ActionError, DbDirectory};

/// One line of `keys --json`: a key row without any key byte.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyLine {
    /// The DEK id.
    pub id: String,
    /// `platform` or the tenant's id.
    pub owner: String,
    /// The purpose.
    pub purpose: String,
    /// The state.
    pub state: &'static str,
    /// `local` or `kms`.
    pub provider: String,
    /// The KEK that wraps it.
    pub kek_ref: String,
}

/// `keys`: the rows of `owner`.
pub async fn list(
    directory: &DbDirectory,
    owner: Owner,
    json: bool,
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    for row in directory.rows(owner).await.map_err(|e| format!("{e:?}"))? {
        let line = KeyLine {
            id: row.id.0.to_string(),
            owner: owner.context(),
            purpose: row.purpose.clone(),
            state: row.state.as_str(),
            provider: row.provider.clone(),
            kek_ref: row.kek_ref.clone(),
        };
        if json {
            writeln!(out, "{}", serde_json::to_string(&line)?)?;
        } else {
            writeln!(
                out,
                "key {} owner {} purpose {} state {} provider {} kek {}",
                line.id, line.owner, line.purpose, line.state, line.provider, line.kek_ref
            )?;
        }
    }
    Ok(Outcome::Done)
}

/// What an action did, for the log and the output.
struct Done {
    action: &'static str,
    changed: u32,
}

fn refusal(error: &ActionError) -> (&'static str, String) {
    match error {
        ActionError::ConfirmationMismatch => (
            "CONFIRMATION_MISMATCH",
            "the ids do not match the revoked keys".to_owned(),
        ),
        ActionError::InUse => ("DATA_KEY_IN_USE", "a value is still sealed under a key".to_owned()),
        ActionError::Destroyed => ("DATA_KEY_DESTROYED", "the keys were destroyed".to_owned()),
        ActionError::ProviderRefuses => ("KEY_PROVIDER_REFUSES", "the key provider refuses the key".to_owned()),
        ActionError::TooSoon(days) => ("CONFIRMATION_MISMATCH", format!("revoked less than {days} days ago")),
        ActionError::State(why) => ("INVALID_STATE", (*why).to_owned()),
        ActionError::Unavailable => ("KEY_UNAVAILABLE", "the key service did not answer".to_owned()),
    }
}

/// Runs `result` as the action of tenant `tenant`: logs it (R28), prints it, and maps it to an
/// [`Outcome`].
async fn finish(
    directory: &DbDirectory,
    tenant: Option<Uuid>,
    action: &'static str,
    purpose: Option<&str>,
    result: Result<Done, ActionError>,
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    let (status, code, changed) = match &result {
        Ok(done) => ("DONE", None, done.changed),
        Err(error) => ("FAILED", Some(refusal(error).0), 0),
    };
    if let Some(tenant) = tenant {
        directory
            .log_action(
                tenant,
                action,
                purpose,
                status,
                code,
                changed,
                None,
                (action == "destroy").then_some("irreversible"),
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    tracing::warn!(target: "security", action, tenant = ?tenant, status, code, changed, "a data key action ran");
    match result {
        Ok(done) => {
            writeln!(out, "{}: {} key(s) changed", done.action, done.changed)?;
            if action == "destroy" {
                writeln!(
                    out,
                    "destroyed: irreversible; every value sealed under these keys is unrecoverable"
                )?;
            }
            Ok(Outcome::Done)
        }
        Err(error) => {
            let (code, detail) = refusal(&error);
            eprintln!("{code}: {detail}");
            Ok(Outcome::Remaining)
        }
    }
}

/// `revoke` (R27): every key of `tenant` becomes `REVOKED`. Idempotent.
pub async fn revoke(
    directory: &DbDirectory,
    tenant: Uuid,
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    let result = directory.revoke(Owner::Tenant(tenant)).await.map(|ids| Done {
        action: "revoke",
        changed: u32::try_from(ids.len()).unwrap_or(u32::MAX),
    });
    finish(directory, Some(tenant), "revoke", None, result, out).await
}

/// `restore` (R28): after the provider's `check`, every `REVOKED` key back.
pub async fn restore(
    directory: &DbDirectory,
    tenant: Uuid,
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    let owner = Owner::Tenant(tenant);
    let result = match directory.check_provider(owner).await {
        Ok(()) => directory.restore(owner).await.map(|ids| Done {
            action: "restore",
            changed: u32::try_from(ids.len()).unwrap_or(u32::MAX),
        }),
        Err(error) => Err(error),
    };
    // A tenant with only destroyed keys restores nothing, and says why.
    let result = match result {
        Ok(done) if done.changed == 0 => {
            let destroyed = directory
                .rows(owner)
                .await
                .map(|rows| !rows.is_empty() && rows.iter().all(|r| r.state == DekState::Destroyed))
                .unwrap_or(false);
            if destroyed {
                Err(ActionError::Destroyed)
            } else {
                Ok(done)
            }
        }
        other => other,
    };
    finish(directory, Some(tenant), "restore", None, result, out).await
}

/// `rotate` (R22), one purpose or every purpose, of a tenant or (`tenant: None`) the platform.
pub async fn rotate(
    directory: &DbDirectory,
    tenant: Option<Uuid>,
    purpose: Option<&str>,
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    let owner = tenant.map_or(Owner::Platform, Owner::Tenant);
    let purposes: Vec<&str> = match purpose {
        Some(purpose) if PURPOSES.contains(&purpose) => vec![purpose],
        Some(_) => {
            eprintln!("INVALID_PURPOSE: the purposes are {PURPOSES:?}");
            return Ok(Outcome::Refused);
        }
        None => PURPOSES.to_vec(),
    };
    let mut changed = 0;
    let mut result = Ok(());
    for purpose in purposes {
        // A purpose the owner never sealed under has no key to rotate.
        let has = directory
            .rows(owner)
            .await
            .map_err(|e| format!("{e:?}"))?
            .iter()
            .any(|row| row.purpose == purpose);
        if !has {
            continue;
        }
        match directory.rotate(owner, purpose).await {
            Ok(_) => changed += 1,
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    let result = result.map(|()| Done {
        action: "rotate",
        changed,
    });
    finish(directory, tenant, "rotate", purpose, result, out).await
}

/// `destroy` (R30): the keys named by `confirm`, only when they are exactly the revoked ones, old
/// enough and unused. `in_use` is the DEK ids that still have rows (R26).
pub async fn destroy(
    directory: &DbDirectory,
    tenant: Uuid,
    confirm: &[DekId],
    in_use: &[DekId],
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    let result = directory
        .destroy(Owner::Tenant(tenant), confirm, in_use)
        .await
        .map(|ids| Done {
            action: "destroy",
            changed: u32::try_from(ids.len()).unwrap_or(u32::MAX),
        });
    finish(directory, Some(tenant), "destroy", None, result, out).await
}

/// `rewrap-keys` (R25) now, for a tenant.
pub async fn rewrap_keys(
    directory: &DbDirectory,
    tenant: Uuid,
    out: &mut impl Write,
) -> Result<Outcome, kn_service::BoxError> {
    let result = directory.rewrap_keys(Owner::Tenant(tenant)).await.map(|changed| Done {
        action: "rewrap-keys",
        changed,
    });
    finish(directory, Some(tenant), "rewrap-keys", None, result, out).await
}
