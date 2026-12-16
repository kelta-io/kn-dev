//! `kn-core protection` on the module signing keys (kn-dev spec p4/02 C2). **Security path**
//! (module-host code).
//!
//! The keys are platform rows of `module_signing_key`, each private key sealed with the vault's
//! platform envelope under the slot `kn-core/module-signing-key`, credential = row id, binding
//! `{kid, purpose}`. They join the vault's commands:
//!
//! - `status`: one `scope: vault` line per key id with `purpose: module-signing`, counted only
//!   when no tenant is named (the keys are the platform's).
//! - `rewrap`: under each ring's advisory lock, every key off the current field key is opened
//!   and sealed again under it. Neither half of the signing key changes, so no replica reloads.
//! - `clear --module-signing-key <id>`: under the ring's lock, the key is removed only when it
//!   does not open or its public half differs from its private key; the ring is filled again
//!   in the same transaction (C4), `ConfigChanged` for `module-signing-keys` makes every replica
//!   read it, and `platform-credential.secret-cleared` with reason `unopenable` is audited.
//!
//! Output holds row ids, `kid`s, key ids and counts, never a key or an envelope.

use std::io::Write;

use core_events::ConfigChange;
use core_modules::keys::{self as signing_keys, KeyRow};
use core_modules::ring::{self, KeyError, Purpose};
use core_outbox::Emitter;
use core_protection::{FieldKeys, OpenFailure, Owner, PURPOSE_VAULT};
use kn_audit::details::PlatformCredentialSecretCleared;
use kn_audit::{AuditEvent, Target};
use kn_db::Db;
use kn_service::BoxError;
use uuid::Uuid;

use super::Outcome;
use super::vault::VaultStatusLine;

/// The `purpose` of the keys' status lines.
pub const PURPOSE: &str = "module-signing";

/// The platform transaction's label.
const TX: &str = "protection: module signing keys";

/// The audit target's type.
const TARGET: &str = "module-signing-key";

/// The reason `clear` records.
const UNOPENABLE: &str = "unopenable";

/// `status`'s lines: the keys per vault key id.
pub async fn status_lines(db: &Db, keys: &FieldKeys) -> Result<Vec<VaultStatusLine>, BoxError> {
    let mut tx = db.begin_platform(TX).await?;
    let counts = signing_keys::envelope_kid_counts(&mut tx).await?;
    tx.commit().await?;
    let mut lines = Vec::new();
    for (key_id, rows) in counts {
        let known = match super::vault::parse_dek(&key_id) {
            Some(id) => keys.is_known(Owner::Platform, id).await,
            None => false,
        };
        lines.push(VaultStatusLine {
            scope: "vault",
            tenant_id: None,
            purpose: Some(PURPOSE),
            known,
            key_id,
            rows,
        });
    }
    Ok(lines)
}

fn unreadable(out: &mut impl Write, row: &KeyRow, error: &KeyError) -> std::io::Result<()> {
    writeln!(
        out,
        "unreadable: module-signing {} key {} kid {} reason {}",
        row.purpose,
        row.id,
        row.kid,
        error.reason()
    )
}

/// `rewrap`'s module signing keys: the keys still off the current field key afterwards.
pub async fn rewrap(db: &Db, keys: &FieldKeys, out: &mut impl Write) -> Result<i64, BoxError> {
    let current = keys
        .current_dek(Owner::Platform, PURPOSE_VAULT)
        .await
        .map_err(|e| BoxError::from(format!("no platform vault key: {e:?}")))?;
    keys.ensure_owner(Owner::Platform)
        .await
        .map_err(|e| BoxError::from(format!("{e:?}")))?;
    let mut remaining = 0_i64;
    for purpose in Purpose::ALL {
        let mut tx = db.begin_platform(TX).await?;
        // A rotation of this ring waits: it never deletes a row this walk reseals.
        signing_keys::lock(&mut tx, purpose).await?;
        for row in signing_keys::ring(&mut tx, purpose).await? {
            if core_vault::claimed_dek(&row.envelope) == Some(current) {
                continue;
            }
            match ring::open_secret(keys, row.stored()) {
                Ok(secret) => {
                    let envelope = ring::seal(keys, row.id, purpose, &row.kid, &secret)
                        .map_err(|e| BoxError::from(e.to_string()))?;
                    drop(secret);
                    signing_keys::reseal(&mut tx, row.id, &envelope).await?;
                }
                Err(error) => {
                    unreadable(out, &row, &error)?;
                    remaining += 1;
                }
            }
        }
        tx.commit().await?;
    }
    Ok(remaining)
}

/// Why `clear` keeps `row`, `None` when it may go: a key that opens and matches its public half
/// stays, and one sealed under a field key outside the ring goes only with that key's exact id.
fn refusal(keys: &FieldKeys, row: &KeyRow, unmatched_kid: Option<&str>) -> Option<&'static str> {
    match ring::open(keys, row.stored()) {
        Ok(_) => Some("the key opens"),
        Err(KeyError::Open(OpenFailure::UnknownKey)) => {
            let named = unmatched_kid.and_then(super::vault::parse_dek);
            (named.is_none() || named != core_vault::claimed_dek(&row.envelope))
                .then_some("the key's vault key is outside the key hierarchy")
        }
        Err(KeyError::Open(OpenFailure::KeyUnavailable | OpenFailure::KeyRevoked)) => {
            Some("the key is not available now")
        }
        Err(_) => None,
    }
}

/// `clear --module-signing-key <id>`: removes the key only when it does not open, then fills its
/// ring, enqueues `ConfigChanged` and audits, all in one transaction under the ring's lock.
pub async fn clear(
    db: &Db,
    keys: &FieldKeys,
    emitter: &Emitter,
    id: Uuid,
    unmatched_kid: Option<&str>,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    let queue = emitter
        .audit()
        .ok_or_else(|| BoxError::from("clear needs the audit queue"))?;
    // The platform's keys are cached before the transaction (spec p10/18 R16).
    keys.current_dek(Owner::Platform, PURPOSE_VAULT)
        .await
        .map_err(|e| BoxError::from(format!("no platform vault key: {e:?}")))?;
    keys.ensure_owner(Owner::Platform)
        .await
        .map_err(|e| BoxError::from(format!("{e:?}")))?;
    let mut tx = db.begin_platform(TX).await?;
    let Some(purpose) = signing_keys::by_id(&mut tx, id).await?.map(|row| row.purpose) else {
        tx.rollback().await?;
        eprintln!("no such module signing key");
        return Ok(Outcome::Remaining);
    };
    signing_keys::lock(&mut tx, purpose).await?;
    // Read again under the lock: a rotation may have removed it.
    let Some(row) = signing_keys::by_id(&mut tx, id).await? else {
        tx.rollback().await?;
        eprintln!("no such module signing key");
        return Ok(Outcome::Remaining);
    };
    if let Some(refusal) = refusal(keys, &row, unmatched_kid) {
        tx.rollback().await?;
        eprintln!("{refusal}: nothing cleared");
        return Ok(Outcome::Remaining);
    }
    signing_keys::delete(&mut tx, row.id).await?;
    let added = signing_keys::fill(&mut tx, keys, purpose)
        .await
        .map_err(|e| BoxError::from(e.to_string()))?;
    let changed = crate::module_signing::keys_changed(emitter, &mut tx, row.id, ConfigChange::Deleted, None).await?;
    let entry = AuditEvent::builder("platform-credential.secret-cleared")
        .actor(kn_audit::Actor::system())
        .target(Some(Target::new(
            TARGET,
            row.id.to_string(),
            Some(purpose.as_str().to_owned()),
        )))
        .details(&PlatformCredentialSecretCleared {
            reason: UNOPENABLE.to_owned(),
        })
        .build_platform()?;
    let audit = kn_audit::enqueue_platform(queue, &mut tx, entry).await?;
    emitter.outbox().commit_platform(tx, vec![changed, audit]).await?;
    tracing::warn!(
        target: "security",
        action = "module_signing.cleared",
        purpose = purpose.as_str(),
        key_id = %row.id,
        kid = row.kid.as_str(),
        added = ?added,
        "a module signing key was cleared and its ring filled"
    );
    writeln!(out, "cleared: module-signing {purpose} key {} kid {}", row.id, row.kid)?;
    for kid in added {
        writeln!(out, "filled: module-signing {purpose} kid {kid}")?;
    }
    Ok(Outcome::Done)
}
