//! Member quotas (kn-dev spec p4/13 C5–C7): a `count` quota per owner whose limit is read from
//! the owner's entitlements, inside the write's own transaction. A quota is a `member-quotas`
//! row; spec p2/06's stage 8b reads a collection's active ones with one indexed query, so there
//! is no cache to refresh and nothing remote on the write path (C7).
//!
//! For a create, an update or a restore of a row of a collection that has active member quotas,
//! each quota (by `name`, after spec p2/06's own quotas) goes through:
//!
//! 1. The owner: the row's `ownerField`, else `createdBy`. A `LOOKUP` owner left null on a create
//!    is the actor; a `createdBy` owner of a create is the actor. An owner whose `userType` is not
//!    in `appliesTo` skips the quota.
//! 2. Skip what adds nothing: the new row does not match `where`, or the stored row already
//!    matched with the same owner.
//! 3. A transaction-scoped advisory lock on (tenant, quota name, owner).
//! 4. The limit: the owner's entitlement row, else the default row ([`limit_meaning`]).
//! 5. The count of the other rows that match and have the same owner, as core, whatever the
//!    caller may read. At or over the limit, `409 QUOTA_EXCEEDED` with `meta.kind: "member"`.
//!
//! The write checks of the `member-quotas` collection itself are [`bind`]'s hook (C5).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_model::Collection;
use core_storage::definition;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::QUOTA_EXCEEDED;
use crate::actor::Actor;
use crate::definitions::tenant_tx;
use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, ValidatorHook};
use crate::store::{self, MemberQuotaRow, Record, Tx};

/// `422`: the quota's collection is not a tenant data collection a member quota may count.
pub const MEMBER_QUOTA_COLLECTION_INVALID: &str = "MEMBER_QUOTA_COLLECTION_INVALID";
/// `422`: the quota's `where` is not a spec p2/06 `where` of the collection.
pub const MEMBER_QUOTA_WHERE_INVALID: &str = "MEMBER_QUOTA_WHERE_INVALID";
/// `422`: the collection already holds the most active member quotas a tenant allows.
pub const MEMBER_QUOTA_LIMIT: &str = "MEMBER_QUOTA_LIMIT";
/// The `member-quotas` collection.
pub const MEMBER_QUOTAS: &str = "member-quotas";
/// The setting: how many active member quotas may name one collection (C20).
pub const MAX_PER_COLLECTION: &str = "quotas.member.max-per-collection";
const DEFAULT_MAX_PER_COLLECTION: u64 = 20;
/// The largest limit a value or a default holds.
pub const MAX_LIMIT: i64 = 1_000_000_000;

/// One active member quota, as the stage runs it.
#[derive(Clone, Debug, PartialEq)]
pub struct MemberQuota {
    /// The quota's `name`.
    pub name: String,
    /// Its `label`.
    pub label: String,
    /// The entitlement key whose value is the limit.
    pub entitlement: String,
    /// Field → the values a counted row's field holds.
    pub matching: Vec<(String, Vec<Value>)>,
    /// `PORTAL` and `INTERNAL`: whose rows are limited.
    pub applies_to: Vec<String>,
    /// The limit for an owner whose entitlements have no value: `None` is no limit.
    pub default: Option<i64>,
    /// The refusal's detail, when the tenant wrote one.
    pub message: Option<String>,
}

impl MemberQuota {
    fn from_row(collection: &str, row: MemberQuotaRow) -> Result<Self, WriteError> {
        let broken = |what: &str| WriteError::Internal(format!("member quota {} of {collection}: {what}", row.name));
        let matching = match &row.matching {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Object(map)) => map
                .iter()
                .map(|(field, values)| {
                    values
                        .as_array()
                        .map(|values| (field.clone(), values.clone()))
                        .ok_or_else(|| broken("a where field holds no array"))
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(broken("where is not an object")),
        };
        let applies_to = row
            .applies_to
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .ok_or_else(|| broken("appliesTo is not an array"))?;
        Ok(Self {
            name: row.name,
            label: row.label,
            entitlement: row.entitlement,
            matching,
            applies_to,
            default: row.default_limit,
            message: row.message.filter(|m| !m.is_empty()),
        })
    }

    /// Whether `record` counts: every listed field holds one of its values.
    pub fn matches(&self, record: &Record) -> bool {
        self.matching
            .iter()
            .all(|(field, values)| values.contains(record.get(field).unwrap_or(&Value::Null)))
    }

    /// Whether writing `after` (owned by `owner`) over `before` (owned by `before_owner`; `None`
    /// on a create) adds to the owner's usage: `after` counts, and `before` did not count for
    /// the same owner.
    pub fn adds(&self, before: Option<(&Record, Option<Uuid>)>, after: &Record, owner: Uuid) -> bool {
        if !self.matches(after) {
            return false;
        }
        match before {
            Some((before, before_owner)) => !(self.matches(before) && before_owner == Some(owner)),
            None => true,
        }
    }
}

/// What an owner's entitlement value means to a cap (kn-dev spec p4/13 C4): `false` is 0; `true`
/// and `null` are no limit; an integer is that limit; an array, an absent key and no row at all
/// leave the quota's own `default`. `None` is no limit.
pub fn limit_meaning(values: Option<&Value>, entitlement: &str, default: Option<i64>) -> Option<i64> {
    match values.and_then(|values| values.get(entitlement)) {
        Some(Value::Bool(false)) => Some(0),
        Some(Value::Bool(true) | Value::Null) => None,
        Some(Value::Number(n)) => n.as_i64().map(|limit| limit.clamp(0, MAX_LIMIT)).or(default),
        Some(Value::Array(_) | Value::String(_) | Value::Object(_)) | None => default,
    }
}

/// The advisory-lock key of one member quota of one tenant and owner.
fn lock_key(tenant: Uuid, quota: &MemberQuota, owner: Uuid) -> String {
    format!("kn.member-quota:{tenant}:{}:{owner}", quota.name)
}

fn uuid_of(record: &Record, field: &str) -> Option<Uuid> {
    record
        .get(field)
        .and_then(Value::as_str)
        .and_then(|text| Uuid::parse_str(text).ok())
}

/// The refusal (spec p4/13 C6): spec p2/06's `409 QUOTA_EXCEEDED` with `meta.kind` `member`.
pub fn exceeded(quota: &MemberQuota, limit: i64, used: i64, owner: Uuid) -> WriteError {
    let mut meta = Map::new();
    meta.insert("quota".into(), json!(quota.name));
    meta.insert("kind".into(), json!("member"));
    meta.insert("entitlement".into(), json!(quota.entitlement));
    meta.insert("limit".into(), json!(limit));
    meta.insert("used".into(), json!(used));
    meta.insert("owner".into(), json!(owner));
    WriteError::Conflict {
        code: QUOTA_EXCEEDED,
        detail: quota
            .message
            .clone()
            .unwrap_or_else(|| format!("Quota '{}' allows {limit}; {used} in use", quota.label)),
        meta,
    }
}

/// The user a write's actor is, for a create owned through the actor.
fn actor_user(actor: &Actor) -> Option<Uuid> {
    match actor {
        Actor::User { user_id, .. } | Actor::PlatformAdmin { user_id, .. } => Some(*user_id),
        Actor::Guest { .. } | Actor::Platform(_) => None,
    }
}

/// Stage 8b for member quotas: `before` on an update, `after` the row to store.
pub(crate) async fn check(
    tx: &mut Tx<'_, '_>,
    actor: &Actor,
    collection: &Collection,
    before: Option<&Record>,
    after: &Record,
) -> Result<(), WriteError> {
    // Member quotas name tenant data collections only (C5).
    if collection.id.is_none() || matches!(actor, Actor::Platform(_)) {
        return Ok(());
    }
    let Some(tenant) = tx.tenant() else {
        return Ok(());
    };
    let rows = store::member_quotas(tx, collection.name()).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let owner_field = collection
        .spec
        .owner
        .as_ref()
        .map_or("createdBy", |owner| owner.field.as_str());
    let owner_of = |record: &Record, create: bool| {
        uuid_of(record, owner_field).or_else(|| create.then(|| actor_user(actor)).flatten())
    };
    let Some(owner) = owner_of(after, before.is_none()) else {
        return Ok(());
    };
    let before_owner = before.and_then(|before| uuid_of(before, owner_field));
    let own: Option<Uuid> = before.and_then(|before| uuid_of(before, "id"));
    let mut user_type = None;
    for row in rows {
        let quota = MemberQuota::from_row(collection.name(), row)?;
        if !quota.adds(before.map(|before| (before, before_owner)), after, owner) {
            continue;
        }
        if user_type.is_none() {
            user_type = store::user_type_of(tx, owner).await?;
        }
        let Some(kind) = user_type.as_deref() else {
            continue;
        };
        if !quota.applies_to.iter().any(|applies| applies == kind) {
            continue;
        }
        store::advisory_lock(tx, &lock_key(tenant.as_uuid(), &quota, owner)).await?;
        let values = store::entitlement_values(tx, owner).await?;
        let Some(limit) = limit_meaning(values.as_ref(), &quota.entitlement, quota.default) else {
            continue;
        };
        let owner_value = [Value::String(owner.to_string())];
        let mut filters = Vec::with_capacity(quota.matching.len() + 1);
        for (name, values) in &quota.matching {
            let field = collection.field(name).ok_or_else(|| {
                WriteError::Internal(format!(
                    "member quota {}: {} has no field {name}",
                    quota.name,
                    collection.name()
                ))
            })?;
            filters.push((field, values.as_slice()));
        }
        let owner_column = collection.field(owner_field).ok_or_else(|| {
            WriteError::Internal(format!(
                "member quota {}: {} has no owner field",
                quota.name,
                collection.name()
            ))
        })?;
        filters.push((owner_column, owner_value.as_slice()));
        let used = store::count_matching(tx, collection, &filters, own).await?;
        if used >= limit {
            return Err(exceeded(&quota, limit, used, owner));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The write checks of `member-quotas` (C5)
// ---------------------------------------------------------------------------------------------

const NAME: &str = "member-quota-rules";

/// Binds the write checks of `member-quotas`.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    builder.validator(
        MEMBER_QUOTAS,
        NAME,
        Arc::new(MemberQuotaRules {
            settings: settings.clone(),
        }),
    )
}

struct MemberQuotaRules {
    settings: Settings,
}

fn refused(field: &str, code: &str, detail: impl Into<String>, meta: Map<String, Value>) -> WriteError {
    WriteError::View {
        status: 422,
        errors: vec![FieldError::new(field, code, detail).with_meta(meta)],
    }
}

/// The JSON type of a scalar field type's values; `None` for a type a `where` cannot name.
fn scalar_kind(type_key: &str) -> Option<&'static str> {
    match type_key {
        "BOOLEAN" => Some("boolean"),
        "INTEGER" | "LONG" | "DOUBLE" | "NUMBER" | "CURRENCY" | "PERCENT" => Some("number"),
        "LOOKUP" | "MASTER_DETAIL" | "JSON" | "ARRAY" | "MULTI_PICKLIST" | "ENTITLEMENTS" => None,
        _ => Some("string"),
    }
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        _ => "other",
    }
}

/// Spec p2/06's definition check 7 over `collection`: `where` names scalar, non-reference fields
/// of the collection, each with at least one value of the field's JSON type. One problem per line.
pub fn where_problems(collection: &core_model::CollectionSpec, matching: &Value) -> Vec<String> {
    let Some(map) = matching.as_object() else {
        return vec!["where is not an object".to_owned()];
    };
    let mut problems = Vec::new();
    for (field, values) in map {
        let Some(spec) = collection.fields.iter().find(|f| &f.name == field) else {
            problems.push(format!("where names {field}, not a field of {}", collection.name));
            continue;
        };
        let kind = match (&spec.reference, scalar_kind(&spec.type_key)) {
            (None, Some(kind)) => kind,
            _ => {
                problems.push(format!("where field {field} is not a scalar field"));
                continue;
            }
        };
        match values.as_array() {
            Some(values) if values.is_empty() => problems.push(format!("where {field} lists no value")),
            Some(values) => {
                if values.iter().any(|v| kind_of(v) != kind) {
                    problems.push(format!("where {field} holds a value that is not a {kind}"));
                }
            }
            None => problems.push(format!("where {field} is not a list of values")),
        }
    }
    problems
}

/// The `appliesTo` and `default` members, which the field types cannot judge.
fn member_problems(create: bool, after: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    match after.get("appliesTo") {
        None | Some(Value::Null) if !create => {}
        Some(Value::Array(items)) if !items.is_empty() => {
            let kinds: BTreeSet<&str> = items.iter().filter_map(Value::as_str).collect();
            let valid = kinds.iter().all(|kind| matches!(*kind, "PORTAL" | "INTERNAL"));
            if !valid || kinds.len() != items.len() {
                errors.push(FieldError::new(
                    "appliesTo",
                    "type",
                    "appliesTo lists PORTAL, INTERNAL or both, each once",
                ));
            }
        }
        _ => errors.push(FieldError::new(
            "appliesTo",
            "type",
            "appliesTo lists PORTAL, INTERNAL or both",
        )),
    }
    // `default` is required, and its `null` (no limit) is a value: only an absent key is missing.
    match after.get("default") {
        Some(Value::Null) => {}
        Some(Value::Number(n)) if n.as_i64().is_some_and(|n| (0..=MAX_LIMIT).contains(&n)) => {}
        None if !create => {}
        None => errors.push(FieldError::new(
            "default",
            "nullable",
            "default is required (an integer, or null for no limit)",
        )),
        Some(_) => errors.push(FieldError::new(
            "default",
            "type",
            format!("default is an integer from 0 to {MAX_LIMIT}, or null"),
        )),
    }
    errors
}

impl ValidatorHook for MemberQuotaRules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let create = before.is_none();
            let errors = member_problems(create, after);
            if !errors.is_empty() {
                return Ok(errors);
            }
            let Some(name) = after.get("collection").and_then(Value::as_str) else {
                return Ok(Vec::new());
            };
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(Vec::new());
            }
            let Some(user) = definition::load_by_name(tenant_tx(tx)?, name, false).await? else {
                return Err(refused(
                    "collection",
                    MEMBER_QUOTA_COLLECTION_INVALID,
                    "A member quota counts a tenant data collection",
                    Map::from_iter([("reason".to_owned(), json!("not-a-tenant-collection"))]),
                ));
            };
            let writable_by: Option<String> = sqlx::query_scalar("SELECT writable_by FROM collection WHERE id = $1")
                .bind(user.id)
                .fetch_one(tenant_tx(tx)?.conn())
                .await?;
            if writable_by.is_some() {
                return Err(refused(
                    "collection",
                    MEMBER_QUOTA_COLLECTION_INVALID,
                    "A collection only a module writes cannot carry a member quota",
                    Map::from_iter([("reason".to_owned(), json!("writable-by"))]),
                ));
            }
            let applies_portal = after
                .get("appliesTo")
                .and_then(Value::as_array)
                .is_some_and(|items| items.iter().any(|item| item == "PORTAL"));
            let scoped = matches!(user.owner_scope.as_deref(), Some("PORTAL" | "ALL"));
            if applies_portal && user.owner_field.as_deref().is_some_and(|field| field != "createdBy") && !scoped {
                return Err(refused(
                    "collection",
                    MEMBER_QUOTA_COLLECTION_INVALID,
                    "A portal member quota needs the collection's ownerScope to be PORTAL or ALL",
                    Map::from_iter([("reason".to_owned(), json!("owner-scope"))]),
                ));
            }
            if let Some(matching) = after.get("where").filter(|value| !value.is_null()) {
                let spec = user
                    .spec()
                    .map_err(|e| WriteError::Internal(format!("member quota collection spec: {e}")))?;
                let problems = where_problems(&spec, matching);
                if !problems.is_empty() {
                    return Err(refused(
                        "where",
                        MEMBER_QUOTA_WHERE_INVALID,
                        problems.join("; "),
                        Map::new(),
                    ));
                }
            }
            let active = after.get("active").and_then(Value::as_bool).unwrap_or(true);
            if active {
                let tenant = tx
                    .tenant()
                    .ok_or_else(|| WriteError::Internal("a member quota needs a tenant".to_owned()))?;
                let view = self
                    .settings
                    .tenant(tenant)
                    .await
                    .map_err(|_| WriteError::Internal("member quota settings unavailable".to_owned()))?;
                let limit = view.u64_or(MAX_PER_COLLECTION, DEFAULT_MAX_PER_COLLECTION);
                let own = after.get("id").and_then(Value::as_str).and_then(|id| Uuid::parse_str(id).ok());
                let held: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM member_quota WHERE collection = $1 AND active AND ($2::uuid IS NULL OR id <> $2)",
                )
                .bind(name)
                .bind(own)
                .fetch_one(tenant_tx(tx)?.conn())
                .await?;
                if u64::try_from(held).unwrap_or(u64::MAX) >= limit {
                    return Err(refused(
                        "collection",
                        MEMBER_QUOTA_LIMIT,
                        format!("A collection can hold at most {limit} active member quotas"),
                        Map::from_iter([("limit".to_owned(), json!(limit))]),
                    ));
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
