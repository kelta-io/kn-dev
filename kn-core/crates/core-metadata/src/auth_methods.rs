//! The rules of `auth-methods` (kn-dev spec p5/02, p5/06): how a tenant's users sign in.
//!
//! The hook `auth-method-rules` checks the `JSON` fields against their kn-protocol schemas (the
//! pipeline does not, spec p2/23 §9), refuses a value no release serves (C2: a user type a kind
//! does not serve, `oidc` for `PORTAL`, `magic-link` for `INTERNAL`), a provider on a kind that names none, a provider-kind row
//! without one (p5/06), a profile that does not exist (p5/06 C15), and a second row of one kind
//! (and provider) (C3). It sorts `mfa.profiles` and `profiles` on write.
//!
//! The lockout guard (C3, amended by p5/06) is not a per-write hook: [`guard_in`] runs once per
//! transaction that wrote one of [`GUARDED`], before it commits, on every writing path, so a
//! `replace` (delete, then create) passes when its end state does. At commit the tenant keeps at
//! least one *usable* method (migration 0097's `kn_auth_methods_usable`): enabled, for `INTERNAL`,
//! its provider (if its kind names one) ready with an active credential that holds a secret, and
//! its `profiles` absent or naming a `MANAGE_USERS` profile some `ACTIVE` `INTERNAL` user holds.
//! A config plan runs [`locks_out`] on its planned end state of `auth-methods` rows. Migration
//! 0097's deferred constraint triggers are the database's backstop for the same rule.

use std::sync::Arc;

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx, on_conn};

/// The collection.
pub const COLLECTION: &str = "auth-methods";

/// The hook name in the binding snapshot.
pub const NAME: &str = "auth-method-rules";

/// The `$id` of the `userTypes` schema.
pub const USER_TYPES_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/identity/auth-method-user-types.v1.schema.json";

/// The `$id` of the `mfa` schema.
pub const MFA_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/identity/auth-method-mfa.v1.schema.json";

/// The `$id` of the `profiles` schema (kn-dev spec p5/06 C15).
pub const PROFILES_SCHEMA_ID: &str =
    "https://schemas.kelta.io/kn-protocol/schemas/identity/auth-method-profiles.v1.schema.json";

/// A user type, a kind or an MFA rule no code of this release serves (`400`).
pub const NOT_SERVED: &str = "AUTH_METHOD_NOT_SERVED";

/// A provider on a kind that names none (`400`).
pub const PROVIDER_UNEXPECTED: &str = "AUTH_METHOD_PROVIDER_UNEXPECTED";

/// A second row of one kind (and provider) (`409`).
pub const DUPLICATE: &str = "AUTH_METHOD_DUPLICATE";

/// A kind that names a provider without one (`400`, kn-dev spec p5/06).
pub const PROVIDER_REQUIRED: &str = "AUTH_METHOD_PROVIDER_REQUIRED";

/// A `profiles` member that names no profile (`400`, kn-dev spec p5/06 C15).
pub const PROFILE_UNKNOWN: &str = "AUTH_METHOD_PROFILE_UNKNOWN";

/// The write would leave no usable `INTERNAL` method (`409`).
pub const LOCKOUT: &str = "AUTH_METHODS_LOCKOUT";

/// The kind that signs in with an external OpenID Provider (kn-dev spec p5/06).
pub const OIDC: &str = "oidc";

/// The collections whose writes can change whether a method is usable (kn-dev spec p5/06 → The
/// lockout guard): a transaction that wrote one runs [`guard_in`] before it commits.
pub const GUARDED: &[&str] = &[
    COLLECTION,
    "oidc-providers",
    "credentials",
    "profiles",
    "profile-system-permissions",
    "permissions",
    "users",
];

/// The user type every tenant keeps a method for.
pub const INTERNAL: &str = "INTERNAL";

/// The user type of outside people (customers, patients, members; kn-dev spec p5/10).
pub const PORTAL: &str = "PORTAL";

/// The kind that signs a user in with a one-time link mailed to them (kn-dev spec p5/10).
pub const MAGIC_LINK: &str = "magic-link";

/// The user types this release serves: the `password` kind signs in both (Craig, 2026-11-15:
/// "Serve PORTAL now").
pub const SERVED_USER_TYPES: &[&str] = &[INTERNAL, PORTAL];

/// The user types `kind` serves in this release: `oidc` signs in `INTERNAL` only (kn-dev spec
/// p5/06), `magic-link` `PORTAL` only (kn-dev spec p5/10 Q2: a mailbox is never a staff user's
/// only factor), every other kind [`SERVED_USER_TYPES`].
pub fn served_user_types(kind: &str) -> &'static [&'static str] {
    match kind {
        OIDC => &[INTERNAL],
        MAGIC_LINK => &[PORTAL],
        _ => SERVED_USER_TYPES,
    }
}

/// The `mfa.required` values this release serves (slice 05 serves `always` and `profiles`).
pub const SERVED_MFA: &[&str] = &["never"];

/// The kinds that name a provider row (kn-dev spec p5/06: `oidc`, an `oidc-providers` name).
pub const PROVIDER_KINDS: &[&str] = &[OIDC];

/// The detail of [`LOCKOUT`].
const LOCKOUT_DETAIL: &str =
    "The tenant must keep at least one usable sign-in method for INTERNAL users that a MANAGE_USERS user can use";

/// One error per failing keyword of a `JSON` field against its schema, then the served values and
/// the provider rule. Nothing reads the store.
pub fn problems(record: &Record) -> Vec<FieldError> {
    let null = Value::Null;
    let mut errors = Vec::new();
    let kind = record.get("kind").and_then(Value::as_str).unwrap_or_default();
    let user_types = record.get("userTypes").unwrap_or(&null);
    let types_shape = crate::theme::shape("userTypes", USER_TYPES_SCHEMA_ID, user_types);
    if types_shape.is_empty() {
        for (i, user_type) in user_types.as_array().into_iter().flatten().enumerate() {
            let user_type = user_type.as_str().unwrap_or_default();
            if !served_user_types(kind).contains(&user_type) {
                errors.push(FieldError::new(
                    &format!("userTypes/{i}"),
                    NOT_SERVED,
                    format!("No sign-in method serves the user type {user_type} in this release"),
                ));
            }
        }
    }
    errors.extend(types_shape);
    let mfa = record.get("mfa").unwrap_or(&null);
    let mfa_shape = crate::theme::shape("mfa", MFA_SCHEMA_ID, mfa);
    if mfa_shape.is_empty() {
        let required = mfa.get("required").and_then(Value::as_str).unwrap_or_default();
        if !SERVED_MFA.contains(&required) {
            errors.push(FieldError::new(
                "mfa/required",
                NOT_SERVED,
                format!("The MFA rule '{required}' is not served in this release"),
            ));
        }
    }
    errors.extend(mfa_shape);
    if let Some(profiles) = record.get("profiles").filter(|p| !p.is_null()) {
        errors.extend(crate::theme::shape("profiles", PROFILES_SCHEMA_ID, profiles));
    }
    let provider = record.get("provider").filter(|p| !p.is_null());
    if provider.is_some() && !PROVIDER_KINDS.contains(&kind) {
        errors.push(FieldError::new(
            "provider",
            PROVIDER_UNEXPECTED,
            format!("A {kind} method names no provider"),
        ));
    }
    if provider.is_none() && PROVIDER_KINDS.contains(&kind) {
        errors.push(FieldError::new(
            "provider",
            PROVIDER_REQUIRED,
            format!("A {kind} method names the provider it signs in with"),
        ));
    }
    errors
}

/// The `profiles` members that name no profile of the tenant, as [`PROFILE_UNKNOWN`] errors at
/// `profiles/<i>` (kn-dev spec p5/06 C15). Run once the shape passed.
async fn unknown_profiles(tx: &mut Tx<'_, '_>, record: &Record) -> Result<Vec<FieldError>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(Vec::new());
    };
    let names: Vec<String> = record
        .get("profiles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = names.clone();
    let found: Vec<String> = on_conn!(tx, |conn| {
        sqlx::query_scalar("SELECT name FROM profile WHERE tenant_id = $1 AND name = ANY($2)")
            .bind(tenant.as_uuid())
            .bind(&wanted)
            .fetch_all(conn)
            .await?
    });
    Ok(names
        .iter()
        .enumerate()
        .filter(|(_, name)| !found.contains(name))
        .map(|(i, name)| {
            FieldError::new(
                &format!("profiles/{i}"),
                PROFILE_UNKNOWN,
                format!("No profile is named '{name}'"),
            )
        })
        .collect())
}

/// Whether `rows` (the tenant's `auth-methods` rows as they would stand) leave no enabled method
/// whose `userTypes` holds `INTERNAL`: the lockout guard over a planned end state. An absent
/// attribute is its default (`enabled` true, `userTypes` `["INTERNAL"]`), as a tree file may omit it.
/// A row of a kind that does not serve `INTERNAL` (`magic-link`, kn-dev spec p5/10) never counts.
/// A plan cannot see a provider's readiness, a credential's secret or who holds a profile (none
/// is in the tree): a row that names a provider or profiles counts here, and the apply's commit
/// check ([`guard_in`]) judges it fully.
pub fn locks_out<'a>(rows: impl IntoIterator<Item = &'a Map<String, Value>>) -> bool {
    !rows.into_iter().any(|row| {
        let kind = row.get("kind").and_then(Value::as_str).unwrap_or_default();
        served_user_types(kind).contains(&INTERNAL)
            && row.get("enabled").and_then(Value::as_bool).unwrap_or(true)
            && match row.get("userTypes") {
                None => true,
                Some(types) => types
                    .as_array()
                    .is_some_and(|types| types.iter().any(|t| t.as_str() == Some(INTERNAL))),
            }
    })
}

/// The `409` the lockout guard answers.
pub fn lockout_error() -> WriteError {
    WriteError::Conflict {
        code: LOCKOUT,
        detail: LOCKOUT_DETAIL.into(),
        meta: Map::from_iter([("userType".to_owned(), json!(INTERNAL))]),
    }
}

/// Whether a write of `collection` can change whether a method is usable ([`GUARDED`]).
pub fn guarded(collection: &str) -> bool {
    GUARDED.contains(&collection)
}

/// The lockout guard (C3), run once per transaction that wrote an `auth-methods` row, after its
/// last write and before it commits: the tenant keeps at least one usable method (see the module
/// docs). The writer holds the tenant's metadata fence (taken before its row locks), so two
/// concurrent writes cannot each disable the other's last method.
pub async fn lockout(tx: &mut Tx<'_, '_>) -> Result<(), WriteError> {
    check(tx, true).await
}

/// The guard after a write of `written` collections: nothing unless one is [`GUARDED`]; strict
/// (a tenant with no method at all is locked out) when one is `auth-methods`, else a tenant with
/// no method row (never seeded) is not judged, as migration 0097's backstop does.
pub async fn guard<'c>(tx: &mut Tx<'_, '_>, written: impl IntoIterator<Item = &'c str>) -> Result<(), WriteError> {
    let mut any = false;
    let mut strict = false;
    for collection in written {
        any |= guarded(collection);
        strict |= collection == COLLECTION;
    }
    if any { check(tx, strict).await } else { Ok(()) }
}

async fn check(tx: &mut Tx<'_, '_>, strict: bool) -> Result<(), WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Err(WriteError::Internal("auth-methods are a tenant's rows".into()));
    };
    let (usable, seeded): (bool, bool) = on_conn!(tx, |conn| {
        sqlx::query_as("SELECT kn_auth_methods_usable($1), EXISTS (SELECT 1 FROM auth_method WHERE tenant_id = $1)")
            .bind(tenant.as_uuid())
            .fetch_one(conn)
            .await?
    });
    if usable || (!strict && !seeded) {
        Ok(())
    } else {
        Err(lockout_error())
    }
}

/// [`lockout`] in a tenant's own transaction.
pub async fn lockout_in(tx: &mut kn_db::TenantTx<'_>) -> Result<(), WriteError> {
    lockout(&mut Tx::Tenant(tx)).await
}

/// [`guard`] in a tenant's own transaction.
pub async fn guard_in<'c>(
    tx: &mut kn_db::TenantTx<'_>,
    written: impl IntoIterator<Item = &'c str>,
) -> Result<(), WriteError> {
    guard(&mut Tx::Tenant(tx), written).await
}

/// The other row of `after`'s kind (and provider), if any.
async fn existing(tx: &mut Tx<'_, '_>, after: &Record) -> Result<Option<String>, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let kind = after.get("kind").and_then(Value::as_str).unwrap_or_default().to_owned();
    let provider = after.get("provider").and_then(Value::as_str).map(str::to_owned);
    let own = after
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    let name: Option<String> = on_conn!(tx, |conn| {
        sqlx::query_scalar(
            "SELECT name FROM auth_method WHERE tenant_id = $1 AND kind = $2 \
             AND provider IS NOT DISTINCT FROM $3 AND ($4::uuid IS NULL OR id <> $4) ORDER BY name LIMIT 1",
        )
        .bind(tenant.as_uuid())
        .bind(kind)
        .bind(provider)
        .bind(own)
        .fetch_optional(conn)
        .await?
    });
    Ok(name)
}

/// The `auth-methods` validator and normalizer.
#[derive(Debug, Default)]
pub struct Rules;

impl Rules {
    /// Binds the rules on `auth-methods`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder
            .normalize(COLLECTION, NAME, Arc::new(Self))
            .validator(COLLECTION, NAME, Arc::new(Self))
    }
}

impl NormalizeHook for Rules {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        // `mfa.profiles` and `profiles` are sets: sorted on write, so a plan and the tree see one
        // form.
        if let Some(profiles) = body
            .get_mut("mfa")
            .and_then(|mfa| mfa.get_mut("profiles"))
            .and_then(Value::as_array_mut)
            && profiles.iter().all(Value::is_string)
        {
            profiles.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        if let Some(profiles) = body.get_mut("profiles").and_then(Value::as_array_mut)
            && profiles.iter().all(Value::is_string)
        {
            profiles.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // It rewrites the value sent and reads nothing stored.
        Vec::new()
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let errors = problems(after);
            if !errors.is_empty() {
                return Ok(errors);
            }
            let unknown = unknown_profiles(tx, after).await?;
            if !unknown.is_empty() {
                return Ok(unknown);
            }
            // `kind` is immutable: only a create or a provider change can make a duplicate, so an
            // edit of a row that already shares its kind (a state only a later kind can reach)
            // is not refused for it.
            let keyed = before.is_none_or(|b| b.get("provider") != after.get("provider"));
            if keyed && let Some(name) = existing(tx, after).await? {
                return Err(WriteError::Conflict {
                    code: DUPLICATE,
                    detail: format!("The sign-in method '{name}' is already of this kind"),
                    meta: Map::from_iter([("existing".to_owned(), json!(name))]),
                });
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // An update checks the merged row: the kind, provider and both JSON fields as stored.
        StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTION,
            &["kind", "provider", "userTypes", "mfa", "profiles"],
        )
    }
}

#[cfg(test)]
mod tests;
