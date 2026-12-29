//! Provenance (spec p1/03 → Provenance contract, contract item 8): which package put a record
//! there, whether the tenant changed it since, and what an upgrade or a removal may do to it.
//! Rows live in `package_resource` (tenant) and `package_platform_resource` (platform).

use core_model::Collection;
use core_model::canonical::content_hash as hash_of;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::error::WriteError;
use crate::store::{Record, Tx, on_conn};

/// `ownership`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ownership {
    /// The package created the record: it may update it while the tenant leaves it alone.
    Created,
    /// The record was there first: the package never writes it.
    Adopted,
}

impl Ownership {
    /// The column value.
    pub fn as_str(self) -> &'static str {
        match self {
            Ownership::Created => "CREATED",
            Ownership::Adopted => "ADOPTED",
        }
    }

    /// From the column value.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "CREATED" => Some(Ownership::Created),
            "ADOPTED" => Some(Ownership::Adopted),
            _ => None,
        }
    }
}

/// What the loader did with one item (the `migrate` report's `action`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Action {
    /// Created.
    Create,
    /// Updated to the package content.
    Update,
    /// Deactivated (`active = false`): a definition row the package no longer has.
    Deactivate,
    /// Present without provenance: recorded as adopted, never written.
    Adopt,
    /// Nothing to do (no report line).
    Keep,
    /// The tenant changed it: never overwritten.
    KeepModified,
    /// The tenant deleted it: never re-created.
    KeepDeleted,
    /// The package no longer has it: kept, provenance marked or reported.
    Orphaned,
    /// A seed record not applied because a row it names is gone (kn-dev spec p2/06: a tier value
    /// of a tier the operator deleted). Never an error.
    Skipped,
    /// The item could not be applied.
    Failed,
}

impl Action {
    /// Every action the report counts (all but `KEEP`), in report order.
    pub const COUNTED: [Action; 9] = [
        Action::Create,
        Action::Update,
        Action::Deactivate,
        Action::Adopt,
        Action::KeepModified,
        Action::KeepDeleted,
        Action::Orphaned,
        Action::Skipped,
        Action::Failed,
    ];

    /// The report value.
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Create => "CREATE",
            Action::Update => "UPDATE",
            Action::Deactivate => "DEACTIVATE",
            Action::Adopt => "ADOPT",
            Action::Keep => "KEEP",
            Action::KeepModified => "KEEP_MODIFIED",
            Action::KeepDeleted => "KEEP_DELETED",
            Action::Orphaned => "ORPHANED",
            Action::Skipped => "SKIPPED",
            Action::Failed => "FAILED",
        }
    }
}

/// The content hash of a record read back through `collection` (R28): SHA-256 of its canonical
/// JSON without `id`, `tenantId`, the audit fields, the server-only fields and the
/// system-maintained fields. A tenant never writes a system-maintained field, so the runtime's
/// writes (a scheduled job's `nextRunAt`, spec p3/01) never make a package row read as modified
/// (kn-dev spec p3/04 B13).
pub fn content_hash(collection: &Collection, record: &Record) -> String {
    hash_without(collection, record, true)
}

/// The system-maintained fields added to an existing collection after kn-dev spec p3/04 B13
/// (collection, field). A row hashed under the previous rule never had one, so its read-back
/// default is not content under that rule either. A field added later to a collection that
/// existed at B13 joins this list; a field of a newer collection does not need to.
const NEWER_THAN_THE_LEGACY_RULE: &[(&str, &str)] = &[
    // Kn-dev spec p4/02 C15, C16.
    ("profiles", "servicePrincipal"),
    ("users", "retiredAt"),
    // Kn-dev spec p5/01 C6.
    ("profiles", "delegation"),
    // Kn-dev spec p5/14 C5.
    ("profiles", "delegatedUserCollections"),
    // Kn-dev spec p5/16 C6.
    ("profiles", "delegatedDirectActions"),
    // Kn-dev spec p8/06 R3.
    ("profiles", "delegatedReadOnlySystem"),
    // Kn-dev spec p5/03 C9.
    ("users", "emailVerifiedAt"),
    // Kn-dev spec p5/11.
    ("users", "signupPendingUntil"),
];

fn hash_without(collection: &Collection, record: &Record, system_maintained: bool) -> String {
    hash_of(&Value::Object(content_of(collection, record, system_maintained)))
}

/// The members of `record` its content hash covers.
fn content_of(collection: &Collection, record: &Record, system_maintained: bool) -> Record {
    let server_only = collection.server_only();
    let newer = |k: &str| NEWER_THAN_THE_LEGACY_RULE.contains(&(collection.name(), k));
    record
        .iter()
        .filter(|(k, _)| {
            k.as_str() != "id"
                && k.as_str() != "tenantId"
                && !collection
                    .field(k)
                    .is_some_and(|f| f.audit || (f.spec.system_maintained && (system_maintained || newer(k.as_str()))))
                && !server_only.contains(k)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The most unset members [`recorded_by_legacy_rule`] tries leaving out, so a row's check stays
/// bounded (2^10 hashes); a row with more uses only the full hash and a fixed field-types
/// compatibility check for specifically known historical shapes.
const MOST_UNSET: usize = 10;

/// Whether `record`'s member `key` holds what a row stored before the field existed reads back
/// with: `null`, or the field's declared default.
fn unset(collection: &Collection, key: &str, value: &Value) -> bool {
    value.is_null()
        || collection
            .field(key)
            .and_then(|field| field.spec.default.as_ref())
            .is_some_and(|default| default == value)
}

/// `field_type.codec` (migration 0113) and `behavior` (0330) were added in that order,
/// both nullable. Catalog rows already had enough unset members to exceed `MOST_UNSET`
/// when those columns joined the read-back form. Only the two historical suffix omissions
/// are valid above that cap. Every other field, including unset ones already present in the
/// historical form, stays in the exact hash.
fn recorded_field_type_suffix(collection: &Collection, content: &Record, recorded: &str) -> bool {
    if collection.name() != core_model::kernel::FIELD_TYPES {
        return false;
    }
    [&["behavior"][..], &["codec", "behavior"][..]]
        .into_iter()
        .any(|suffix| {
            if !suffix.iter().all(|key| content.get(*key).is_some_and(Value::is_null)) {
                return false;
            }
            let mut earlier = content.clone();
            for key in suffix {
                earlier.remove(*key);
            }
            recorded == hash_of(&Value::Object(earlier))
        })
}

/// Whether `recorded` is `record`'s hash under an earlier rule, and differs from its hash now:
/// such a row is unmodified, and its hash is re-recorded under the current rule. The earlier
/// rules:
///
/// - R28 before kn-dev spec p3/04 B13, which counted system-maintained fields.
/// - A hash recorded before a field joined the collection. The row read back without the key
///   then, and with it now, as `null` or at the field's default, so the same content hashes
///   differently and every package upgrade of the row was refused as a tenant edit. For up to
///   `MOST_UNSET` unset members every subset is tried; above that cap only the full hash and
///   the two fixed field-types historical suffixes are tried. A member not unset now (a value set or
///   changed since) is always hashed, and a member the hash had stays in the subset that matches
///   it, so an edit still reads as one.
pub fn recorded_by_legacy_rule(collection: &Collection, record: &Record, recorded: Option<&str>) -> bool {
    let Some(recorded) = recorded else {
        return false;
    };
    if recorded == content_hash(collection, record) {
        return false;
    }
    [true, false].into_iter().any(|system_maintained| {
        let content = content_of(collection, record, system_maintained);
        let candidates: Vec<&String> = content
            .iter()
            .filter(|(key, value)| unset(collection, key, value))
            .map(|(key, _)| key)
            .take(MOST_UNSET + 1)
            .collect();
        if candidates.len() > MOST_UNSET {
            return recorded == hash_of(&Value::Object(content.clone()))
                || recorded_field_type_suffix(collection, &content, recorded);
        }
        (0..1_u32 << candidates.len()).any(|left_out| {
            let mut subset = content.clone();
            for (bit, key) in candidates.iter().enumerate() {
                if left_out & (1 << bit) != 0 {
                    subset.remove(*key);
                }
            }
            recorded == hash_of(&Value::Object(subset))
        })
    })
}

/// The apply rule for one package record in one tenant (Provenance contract table). `present`:
/// the row exists; `provenance`: this package's row for the natural key, with its recorded
/// hash; `current`: the row's hash now; `desired`: the hash of the package content.
pub fn decide(
    present: bool,
    provenance: Option<(Ownership, Option<&str>)>,
    current: Option<&str>,
    desired: &str,
) -> Action {
    match (present, provenance) {
        (false, None) => Action::Create,
        (true, None) => Action::Adopt,
        (false, Some(_)) => Action::KeepDeleted,
        (true, Some((ownership, recorded))) => {
            if recorded.is_none() || recorded != current {
                Action::KeepModified
            } else if ownership == Ownership::Adopted || recorded == Some(desired) {
                Action::Keep
            } else {
                Action::Update
            }
        }
    }
}

/// What a removal (Phase 6 module uninstall) does with one provenance row (R29).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// Delete the resource.
    Remove,
    /// Leave it: adopted, unverifiable or modified.
    Keep(&'static str),
    /// The resource is gone already.
    Nothing,
}

/// R29: `ADOPTED` → keep; resource gone → nothing; no recorded hash → keep (unverifiable);
/// hash differs → keep (modified); `CREATED` and unchanged → remove.
pub fn removal(ownership: Ownership, present: bool, recorded: Option<&str>, current: Option<&str>) -> Removal {
    if ownership == Ownership::Adopted {
        return Removal::Keep("adopted");
    }
    if !present {
        return Removal::Nothing;
    }
    match recorded {
        None => Removal::Keep("unverifiable"),
        Some(recorded) if Some(recorded) != current => Removal::Keep("modified"),
        Some(_) => Removal::Remove,
    }
}

/// Whether a package recorded `natural_key` of `resource_type` in the transaction's tenant: the
/// row is the package's, live or deleted (spec p2/41 → Reset re-creates a deleted one).
///
/// # Errors
/// A database error, or a transaction with no tenant.
pub async fn is_recorded(tx: &mut Tx<'_, '_>, resource_type: &str, natural_key: &str) -> Result<bool, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is per tenant".into()))?;
    let query = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM package_resource_live \
         WHERE tenant_id = $1 AND resource_type = $2 AND natural_key = $3)",
    )
    .bind(tenant.as_uuid())
    .bind(resource_type)
    .bind(natural_key);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

/// A reset row is the package's again (spec p2/31 R33): its provenance takes `package_version` and
/// the hash of the row as written. `content_hash` holds ids, so a packaged value would not match,
/// and the row would stay `modified` and the plan never empty. Writes only `package_resource`.
pub async fn record_reset(
    tx: &mut Tx<'_, '_>,
    package_key: &str,
    resource_type: &str,
    resource_id: Uuid,
    package_version: &str,
    content_hash: &str,
) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is written in a tenant transaction".into()))?;
    let query = sqlx::query(
        "UPDATE package_resource SET content_hash = $5, package_version = $6, updated_at = now() \
         WHERE tenant_id = $1 AND package_key = $2 AND resource_type = $3 AND resource_id = $4",
    )
    .bind(tenant.as_uuid())
    .bind(package_key)
    .bind(resource_type)
    .bind(resource_id)
    .bind(content_hash)
    .bind(package_version);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// A create over a key the tenant deleted drops its provenance row: the row is the tenant's (spec
/// p2/31 R42). Also drops a replaced package row's provenance (R16).
pub async fn drop_provenance(tx: &mut Tx<'_, '_>, resource_type: &str, natural_key: &str) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is written in a tenant transaction".into()))?;
    let query =
        sqlx::query("DELETE FROM package_resource WHERE tenant_id = $1 AND resource_type = $2 AND natural_key = $3")
            .bind(tenant.as_uuid())
            .bind(resource_type)
            .bind(natural_key);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// A reset re-created a row the tenant deleted (spec p2/41 D7): the package's provenance row for
/// `natural_key` now names the new row, `CREATED`, with the hash of the row as written, rather
/// than p2/31 R42's drop, because the row is the package's again. Writes only `package_resource`.
pub async fn record_recreated(
    tx: &mut Tx<'_, '_>,
    package_key: &str,
    resource_type: &str,
    natural_key: &str,
    resource_id: Uuid,
    package_version: &str,
    content_hash: &str,
) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is written in a tenant transaction".into()))?;
    let query = sqlx::query(
        "UPDATE package_resource SET resource_id = $5, ownership = 'CREATED', content_hash = $6, \
         package_version = $7, updated_at = now() \
         WHERE tenant_id = $1 AND package_key = $2 AND resource_type = $3 AND natural_key = $4",
    )
    .bind(tenant.as_uuid())
    .bind(package_key)
    .bind(resource_type)
    .bind(natural_key)
    .bind(resource_id)
    .bind(content_hash)
    .bind(package_version);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// `packageUpdate` (spec p2/41 R25): a `CREATED` row the tenant modified whose packaged content
/// (`packaged`, the hash the loader would record for it now) differs from the content it was
/// installed from (`recorded`). An unedited row has nothing to show: the next upgrade updates it.
pub fn package_update(
    ownership: Option<Ownership>,
    recorded: Option<&str>,
    current: &str,
    packaged: Option<&str>,
) -> bool {
    ownership == Some(Ownership::Created)
        && modified(recorded, current)
        && packaged.is_some_and(|packaged| recorded != Some(packaged))
}

/// Writes this package's provenance row of one resource (kn-dev spec p2/36 R9, R17): a bundle
/// stamps what it created, updated or adopted, and each seed record it inserted. Writes only
/// `package_resource`.
#[allow(clippy::too_many_arguments)]
pub async fn stamp(
    tx: &mut Tx<'_, '_>,
    package_key: &str,
    package_version: &str,
    resource_type: &str,
    natural_key: &str,
    resource_id: Uuid,
    ownership: Ownership,
    content_hash: Option<&str>,
) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is written in a tenant transaction".into()))?;
    let query = sqlx::query(
        "INSERT INTO package_resource (id, tenant_id, package_key, resource_type, natural_key, resource_id, ownership, \
                                       content_hash, package_version, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now()) \
         ON CONFLICT (tenant_id, package_key, resource_type, natural_key) DO UPDATE SET \
         resource_id = EXCLUDED.resource_id, ownership = EXCLUDED.ownership, content_hash = EXCLUDED.content_hash, \
         package_version = EXCLUDED.package_version, updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(tenant.as_uuid())
    .bind(package_key)
    .bind(resource_type)
    .bind(natural_key)
    .bind(resource_id)
    .bind(ownership.as_str())
    .bind(content_hash)
    .bind(package_version);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// Drops this package's provenance row of one resource: an orphan becomes the tenant's (kn-dev
/// spec p2/36 R7).
pub async fn drop_package_row(
    tx: &mut Tx<'_, '_>,
    package_key: &str,
    resource_type: &str,
    natural_key: &str,
) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is written in a tenant transaction".into()))?;
    let query = sqlx::query(
        "DELETE FROM package_resource WHERE tenant_id = $1 AND package_key = $2 AND resource_type = $3 AND natural_key = $4",
    )
    .bind(tenant.as_uuid())
    .bind(package_key)
    .bind(resource_type)
    .bind(natural_key);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// Records what was last applied of a package (`package_install`, kn-dev spec p2/36 R8, R9).
pub async fn record_install(
    tx: &mut Tx<'_, '_>,
    package_key: &str,
    version: &str,
    package_hash: &str,
) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("an install is written in a tenant transaction".into()))?;
    let query = sqlx::query(
        "INSERT INTO package_install (id, tenant_id, package_key, version, package_hash, installed_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now(), now()) \
         ON CONFLICT (tenant_id, package_key) DO UPDATE SET version = EXCLUDED.version, \
         package_hash = EXCLUDED.package_hash, installed_at = now(), updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(tenant.as_uuid())
    .bind(package_key)
    .bind(version)
    .bind(package_hash);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// Forgets a package (kn-dev spec p4/03 C29): its `package_install` row and every provenance row
/// left under its key, so the rows an uninstall keeps become the tenant's.
pub async fn drop_install(tx: &mut Tx<'_, '_>, package_key: &str) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("an install is written in a tenant transaction".into()))?;
    let rows = sqlx::query("DELETE FROM package_resource WHERE tenant_id = $1 AND package_key = $2")
        .bind(tenant.as_uuid())
        .bind(package_key);
    on_conn!(tx, |conn| rows.execute(conn).await)?;
    let install = sqlx::query("DELETE FROM package_install WHERE tenant_id = $1 AND package_key = $2")
        .bind(tenant.as_uuid())
        .bind(package_key);
    on_conn!(tx, |conn| install.execute(conn).await)?;
    Ok(())
}

/// Moves every provenance row of a package to `version`, each recorded hash unchanged (kn-dev spec
/// p4/03 C24): a row an upgrade kept still shows the tenant's edit at the next upgrade.
pub async fn move_version(tx: &mut Tx<'_, '_>, package_key: &str, version: &str) -> Result<(), WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("provenance is written in a tenant transaction".into()))?;
    let query = sqlx::query(
        "UPDATE package_resource SET package_version = $3, updated_at = now() \
         WHERE tenant_id = $1 AND package_key = $2 AND package_version IS DISTINCT FROM $3",
    )
    .bind(tenant.as_uuid())
    .bind(package_key)
    .bind(version);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

// ---- Tree membership (spec p2/08) ------------------------------------------------------------

/// The package of core's config types (kernel and core package).
pub const CORE_PACKAGE: &str = "core";

/// `provenance` of a row the platform owns.
pub const PLATFORM: &str = "platform";

/// `provenance` of a row the tenant made.
pub const TENANT: &str = "tenant";

/// The `provenance` of a `package_resource` row's package key: `core`, `module:<id>`, or a key
/// that already names its kind (`bundle:<name>`).
pub fn package_provenance(package_key: &str) -> String {
    if package_key == CORE_PACKAGE || package_key.contains(':') {
        package_key.to_owned()
    } else {
        format!("module:{package_key}")
    }
}

/// `inTree` (spec p2/08 → Tree membership): not personal, and the tenant's, or a package row
/// the tenant modified. `platform` rows never are.
pub fn in_tree(provenance: &str, modified: bool, personal: bool) -> bool {
    !personal && (provenance == TENANT || (provenance != PLATFORM && modified))
}

/// `modified`: a package row's recorded hash is null or differs from its current one.
pub fn modified(recorded: Option<&str>, current: &str) -> bool {
    recorded != Some(current)
}

#[cfg(test)]
mod tests;
