//! `kn-core protection` on the vault's rows (spec p3/05 C6): `credential_secret` of every tenant
//! of any status (decommissioned included) and `platform_credential_secret`. `status` counts them
//! per key id, `rewrap` opens each row off the current key under its slot and seals it again under
//! the current key without touching `secretUpdatedAt` (the row's `updated_at`), and `clear`
//! removes one secret only when it does not open, auditing `*.secret-cleared` with reason
//! `unopenable`. The slot's binding comes from the embedded credential types
//! ([`crate::vault::embedded_types`]): every tenant catalog row is seeded from them. Without
//! `--tenant`, `status` and `rewrap` also cover the module signing keys ([`super::module_keys`],
//! kn-dev spec p4/02 C2) and the custom hosts' ACME account and certificate keys
//! ([`super::certificate_keys`], kn-dev spec p9/10 R15). Output holds ids, key ids and counts,
//! never a value, envelope or key.

use std::io::Write;

use core_metadata::store::Tx;
use core_protection::vault::VaultScope;
use core_protection::{DekId, FieldKeys, OpenFailure, PURPOSE_VAULT};
use core_tenancy::registry::Tenant;
use core_vault::{CredentialTypes, Slot};
use kn_audit::details::{PlatformCredentialSecretCleared, VaultCredentialSecretCleared};
use kn_audit::{AuditEvent, AuditQueue, Target};
use kn_db::Db;
use kn_service::BoxError;
use serde::Serialize;
use uuid::Uuid;

use super::Outcome;
use crate::vault::{
    store::{self, SealedRow},
    web_push_store,
};

/// A DEK id as `status` prints it (32 hex, or hyphenated).
pub(crate) fn parse_dek(text: &str) -> Option<DekId> {
    Uuid::parse_str(text).ok().map(DekId)
}

/// The platform transaction's label.
const PLATFORM_TX: &str = "protection: vault";

/// The reason `clear` records.
const UNOPENABLE: &str = "unopenable";

/// One vault line of `status --json` (kn-protocol `metadata/protection-status-line.v1`, its
/// `vault` form).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatusLine {
    /// `vault`, or `documents` for the sealed form documents (kn-dev spec p6/17 R31).
    pub scope: &'static str,
    /// The tenant; `None` for the platform's rows.
    pub tenant_id: Option<Uuid>,
    /// `module-signing` for the module signing keys (kn-dev spec p4/02 C2); absent for
    /// credential secrets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purpose: Option<&'static str>,
    /// The DEK id the rows were sealed under.
    pub key_id: String,
    /// Whether the key hierarchy holds that DEK and it opens.
    pub known: bool,
    /// The rows.
    pub rows: i64,
}

impl VaultStatusLine {
    /// The plain-text line.
    pub fn text(&self) -> String {
        format!(
            "{} {}{} key {} known {} rows {}",
            self.scope,
            self.tenant_id
                .map_or_else(|| "platform".to_owned(), |tenant| format!("tenant {tenant}")),
            self.purpose
                .map_or_else(String::new, |purpose| format!(" purpose {purpose}")),
            self.key_id,
            self.known,
            self.rows
        )
    }
}

/// The owner of a set of vault rows.
#[derive(Clone, Debug)]
pub enum Owner {
    /// A tenant's `credential_secret` rows.
    Tenant(Tenant),
    /// `platform_credential_secret`.
    Platform,
}

impl Owner {
    pub(crate) fn tenant_id_public(&self) -> Option<Uuid> {
        self.tenant_id()
    }

    fn tenant_id(&self) -> Option<Uuid> {
        match self {
            Self::Tenant(tenant) => Some(tenant.id.as_uuid()),
            Self::Platform => None,
        }
    }

    pub(crate) fn key_owner(&self) -> core_protection::Owner {
        match self {
            Self::Tenant(tenant) => core_protection::Owner::Tenant(tenant.id.as_uuid()),
            Self::Platform => core_protection::Owner::Platform,
        }
    }

    fn scope(&self) -> VaultScope {
        match self {
            Self::Tenant(tenant) => VaultScope::Tenant(tenant.id.as_uuid()),
            Self::Platform => VaultScope::Platform,
        }
    }
}

/// Every owner the command covers: the tenants `slug` selects (every one when `None`), and the
/// platform when no tenant was named.
pub async fn owners(db: &Db, slug: Option<&str>) -> Result<Vec<Owner>, BoxError> {
    let mut owners: Vec<Owner> = super::tenants(db, slug).await?.into_iter().map(Owner::Tenant).collect();
    if slug.is_none() {
        owners.push(Owner::Platform);
    }
    Ok(owners)
}

/// Runs `$body` with `$tx` a [`Tx`] of `$owner`, committing after it.
macro_rules! within {
    ($db:expr, $owner:expr, |$tx:ident| $body:expr) => {
        match $owner {
            Owner::Tenant(tenant) => {
                let mut inner = $db
                    .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection/vault"))
                    .await?;
                let result = {
                    let $tx = &mut Tx::Tenant(&mut inner);
                    $body
                };
                inner.commit().await?;
                result
            }
            Owner::Platform => {
                let mut inner = $db.begin_platform(PLATFORM_TX).await?;
                let result = {
                    let $tx = &mut Tx::Platform(&mut inner);
                    $body
                };
                inner.commit().await?;
                result
            }
        }
    };
}

/// `status`'s vault lines.
pub async fn status_lines(db: &Db, keys: &FieldKeys, slug: Option<&str>) -> Result<Vec<VaultStatusLine>, BoxError> {
    let mut lines = Vec::new();
    for owner in owners(db, slug).await? {
        let counts = within!(db, &owner, |tx| {
            let mut counts: std::collections::BTreeMap<_, _> = store::kid_counts(tx).await?.into_iter().collect();
            if let Tx::Tenant(tenant_tx) = tx {
                for (kid, rows) in web_push_store::kid_counts(tenant_tx).await? {
                    *counts.entry(kid).or_insert(0) += rows;
                }
            }
            counts
        });
        for (key_id, rows) in counts {
            let known = match parse_dek(&key_id) {
                Some(id) => keys.is_known(owner.key_owner(), id).await,
                None => false,
            };
            lines.push(VaultStatusLine {
                scope: "vault",
                tenant_id: owner.tenant_id(),
                purpose: None,
                key_id,
                known,
                rows,
            });
        }
    }
    if slug.is_none() {
        lines.extend(super::module_keys::status_lines(db, keys).await?);
        lines.extend(super::certificate_keys::status_lines(db, keys).await?);
    }
    Ok(lines)
}

/// The slot of `row` of `owner`; `None` when its type is unknown or its binding does not
/// normalize (the row cannot be opened).
fn slot<'r>(types: &CredentialTypes, owner: &Owner, row: &'r SealedRow) -> Option<Slot<'r>> {
    let kind = types.get(&row.credential_type)?;
    Some(Slot {
        scope: owner.scope(),
        credential: row.credential,
        credential_type: &row.credential_type,
        binding: kind.binding_digest(&row.properties)?,
    })
}

fn unreadable(out: &mut impl Write, owner: &Owner, row: &SealedRow, reason: &str) -> std::io::Result<()> {
    writeln!(
        out,
        "unreadable: vault {} credential {} reason {reason}",
        owner
            .tenant_id()
            .map_or_else(|| "platform".to_owned(), |tenant| format!("tenant {tenant}")),
        row.credential
    )
}

/// `rewrap`'s vault walk: the rows still off the current key afterwards.
pub async fn rewrap(
    db: &Db,
    keys: &FieldKeys,
    slug: Option<&str>,
    limit: i64,
    out: &mut impl Write,
) -> Result<i64, BoxError> {
    let types = crate::vault::embedded_types();
    let mut remaining = 0_i64;
    for owner in owners(db, slug).await? {
        let current = keys
            .current_dek(owner.key_owner(), PURPOSE_VAULT)
            .await
            .map_err(|e| BoxError::from(format!("no vault key: {e:?}")))?
            .bytes();
        let mut after = Uuid::nil();
        loop {
            let next = within!(db, &owner, |tx| {
                let rows = store::off_current(tx, after, &current, limit).await?;
                let full = i64::try_from(rows.len()).is_ok_and(|n| n >= limit);
                let mut last = None;
                for row in &rows {
                    last = Some(row.credential);
                    let Some(slot) = slot(types, &owner, row) else {
                        unreadable(out, &owner, row, "unknown-type")?;
                        continue;
                    };
                    match core_vault::open(keys, &slot, &row.envelope).await {
                        Ok(secret) => {
                            let sealed = core_vault::seal(keys, &slot, &secret, core_vault::seal::MAX_PLAINTEXT)
                                .await
                                .map_err(|e| BoxError::from(e.to_string()))?;
                            drop(secret);
                            store::reseal(tx, row.credential, &sealed).await?;
                        }
                        Err(failure) => unreadable(out, &owner, row, failure.reason())?,
                    }
                }
                last.filter(|_| full)
            });
            match next {
                Some(id) => after = id,
                None => break,
            }
        }
        remaining += within!(db, &owner, |tx| store::count_off_current(tx, &current).await?);
        if let Owner::Tenant(tenant) = &owner {
            remaining += rewrap_web_push(db, keys, tenant, &current, limit, out).await?;
        }
    }
    if slug.is_none() {
        remaining += super::module_keys::rewrap(db, keys, out).await?;
        remaining += super::certificate_keys::rewrap(db, keys, out).await?;
    }
    Ok(remaining)
}

/// Rotation of protected notification rows uses their exact persisted enrollment slot, preserving
/// registrations and timestamps. An unreadable row remains counted until explicitly revoked.
async fn rewrap_web_push(
    db: &Db,
    keys: &FieldKeys,
    tenant: &Tenant,
    current: &[u8],
    limit: i64,
    out: &mut impl Write,
) -> Result<i64, BoxError> {
    let scope = tenant.scope();
    let mut after = Uuid::nil();
    loop {
        let mut tx = db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:protection/web-push"))
            .await?;
        if !web_push_store::available(&mut tx).await? {
            tx.commit().await?;
            return Ok(0);
        }
        let rows = web_push_store::off_current(&mut tx, after, current, limit).await?;
        let full = i64::try_from(rows.len()).is_ok_and(|n| n >= limit);
        for row in rows {
            after = row.id;
            let sealed = match core_vault::web_push::Enrollment::restore(row.binding) {
                Ok(enrollment) => enrollment.rewrap(keys, &row.envelope).await,
                Err(error) => Err(error),
            };
            match sealed {
                Ok(sealed) => web_push_store::reseal(&mut tx, row.id, row.revision, &sealed).await?,
                Err(_) => writeln!(out, "unreadable: vault tenant {} web-push device {}", tenant.id, row.id)?,
            }
        }
        if !full {
            let remaining = web_push_store::count_off_current(&mut tx, current).await?;
            tx.commit().await?;
            return Ok(remaining);
        }
        tx.commit().await?;
    }
}

/// The one vault secret `clear` removes.
#[derive(Clone, Copy, Debug)]
pub struct VaultTarget<'a> {
    /// The tenant's slug; `None` for a platform credential.
    pub tenant: Option<&'a str>,
    /// The credential.
    pub credential: Uuid,
    /// The exact key id of an envelope whose key is outside the ring.
    pub unmatched_kid: Option<&'a str>,
}

/// `clear` of a vault secret: judged under the row's lock, removed only when it does not open,
/// and audited `vault-credential.secret-cleared` or `platform-credential.secret-cleared` with
/// reason `unopenable` in the same transaction.
pub async fn clear(
    db: &Db,
    keys: &FieldKeys,
    queue: &AuditQueue,
    target: VaultTarget<'_>,
    out: &mut impl Write,
) -> Result<Outcome, BoxError> {
    let owner = match target.tenant {
        Some(slug) => match super::tenants(db, Some(slug)).await?.into_iter().next() {
            Some(tenant) => Owner::Tenant(tenant),
            None => {
                eprintln!("no such tenant");
                return Ok(Outcome::Refused);
            }
        },
        None => Owner::Platform,
    };
    let types = crate::vault::embedded_types();
    let judge = async |row: &SealedRow| -> Option<&'static str> {
        let Some(slot) = slot(types, &owner, row) else {
            // A type no catalog holds: its secret cannot open anywhere.
            return None;
        };
        match core_vault::open(keys, &slot, &row.envelope).await {
            Ok(_) => Some("the secret opens"),
            Err(OpenFailure::UnknownKey) => {
                let named = target.unmatched_kid.and_then(parse_dek);
                (named.is_none() || named != core_vault::claimed_dek(&row.envelope))
                    .then_some("the secret's key is outside the key hierarchy")
            }
            // A key the provider cannot give, or a revoked one, is not proof the value is lost.
            Err(OpenFailure::KeyUnavailable | OpenFailure::KeyRevoked) => Some("the key is not available now"),
            Err(OpenFailure::Malformed | OpenFailure::Tag | OpenFailure::KeyDestroyed) => None,
        }
    };
    let target_of =
        |row: &SealedRow, kind: &str| Some(Target::new(kind, row.credential.to_string(), Some(row.name.clone())));
    let cleared = match &owner {
        Owner::Tenant(tenant) => {
            let mut tx = db
                .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:protection/vault"))
                .await?;
            let Some(row) = store::sealed_one(&mut Tx::Tenant(&mut tx), target.credential).await? else {
                tx.rollback().await?;
                eprintln!("no secret in that credential");
                return Ok(Outcome::Remaining);
            };
            if let Some(refusal) = judge(&row).await {
                tx.rollback().await?;
                eprintln!("{refusal}: nothing cleared");
                return Ok(Outcome::Remaining);
            }
            store::remove_any(&mut Tx::Tenant(&mut tx), target.credential).await?;
            let event = AuditEvent::builder("vault-credential.secret-cleared")
                .actor(kn_audit::Actor::system())
                .target(target_of(&row, "credential"))
                .details(&VaultCredentialSecretCleared {
                    reason: UNOPENABLE.to_owned(),
                })
                .build()?;
            let pending = kn_audit::enqueue(queue, &mut tx, event).await?;
            queue.outbox().commit(tx, vec![pending]).await?;
            row
        }
        Owner::Platform => {
            let mut tx = db.begin_platform(PLATFORM_TX).await?;
            let Some(row) = store::sealed_one(&mut Tx::Platform(&mut tx), target.credential).await? else {
                tx.rollback().await?;
                eprintln!("no secret in that credential");
                return Ok(Outcome::Remaining);
            };
            if let Some(refusal) = judge(&row).await {
                tx.rollback().await?;
                eprintln!("{refusal}: nothing cleared");
                return Ok(Outcome::Remaining);
            }
            store::remove_any(&mut Tx::Platform(&mut tx), target.credential).await?;
            let event = AuditEvent::builder("platform-credential.secret-cleared")
                .actor(kn_audit::Actor::system())
                .target(target_of(&row, "platform-credential"))
                .details(&PlatformCredentialSecretCleared {
                    reason: UNOPENABLE.to_owned(),
                })
                .build_platform()?;
            let pending = kn_audit::enqueue_platform(queue, &mut tx, event).await?;
            queue.outbox().commit_platform(tx, vec![pending]).await?;
            row
        }
    };
    let owner_text = owner
        .tenant_id()
        .map_or_else(|| "platform".to_owned(), |tenant| format!("tenant {tenant}"));
    tracing::warn!(owner = %owner_text, credential = %cleared.credential, "a vault secret was cleared");
    writeln!(out, "cleared: vault {owner_text} credential {}", cleared.credential)?;
    Ok(Outcome::Done)
}
