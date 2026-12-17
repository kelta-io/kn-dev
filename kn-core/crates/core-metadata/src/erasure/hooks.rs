//! The write hooks of the erasure collections (kn-dev spec p10/08): `legal-holds` (R28–R35),
//! `erasure-requests` (R21–R27), `retention-policies` (R5–R10) and `erasure-rules` (R24).
//!
//! None of them keeps a registry: policies, rules and holds are read from their rows when a job or
//! a write needs them (rule 3), so a change is in force from its commit on every pod. A security
//! path (`.github/security-paths.yaml`).

use sea_query::ExprTrait as _;
use std::sync::Arc;

use futures::{FutureExt as _, future::BoxFuture};
use kn_audit::Target;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::actor::{Actor, Amr};
use crate::definitions::{tenant_tx, text, uuid};
use crate::error::{ConflictAt, FieldError, VALIDATION_FAILED, WriteError};
use crate::formulas::{CollectionFormulas, FormulaOptions};
use crate::hooks::{
    DeleteEffect, DeleteGuard, EffectHook, HookContext, HooksBuilder, PreStoreHook, StoredRead, Trigger, ValidatorHook,
};
use crate::rules::{compile, invalid, stored_limits};
use crate::store::{Record, Tx, on_conn};

/// `retention-policies`.
pub const RETENTION_POLICIES: &str = "retention-policies";
/// `erasure-rules`.
pub const ERASURE_RULES: &str = "erasure-rules";
/// `legal-holds`.
pub const LEGAL_HOLDS: &str = "legal-holds";
/// `erasure-requests`.
pub const ERASURE_REQUESTS: &str = "erasure-requests";
/// `403`: a write of a hold or a request by a caller that is not a signed-in session (R21, R29).
pub const NEEDS_SESSION: &str = "ERASURE_NEEDS_SESSION";
/// `409`: a confirm of a plan that is no longer the set (R23).
pub const PLAN_STALE: &str = "ERASURE_PLAN_STALE";
/// `409`: a quota of R42.
const QUOTA_EXCEEDED: &str = "QUOTA_EXCEEDED";
/// The quota settings of R42, and their defaults.
const MAX_OPEN_REQUESTS: (&str, u64) = ("erasure.max-open-requests", 5);
const MAX_ACTIVE_HOLDS: (&str, u64) = ("legal-hold.max-active", 100);
const MAX_POLICIES: (&str, u64) = ("retention.max-policies-per-collection", 10);
/// The grace setting of R23.
const GRACE_DAYS: (&str, u64) = ("erasure.grace-days", 0);

/// The hook names in the binding snapshot.
const NAME: &str = "erasure";
const AUDIT_NAME: &str = "erasure-audit";

struct Hooks {
    settings: Settings,
}

#[derive(Debug, Default)]
struct Audit;

/// Binds the hooks of the five collections.
pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
    let hooks = Arc::new(Hooks {
        settings: settings.clone(),
    });
    let audit = Arc::new(Audit);
    let mut builder = builder;
    for collection in [RETENTION_POLICIES, ERASURE_RULES, LEGAL_HOLDS, ERASURE_REQUESTS] {
        builder = builder
            .validator(collection, NAME, hooks.clone())
            .effect(collection, AUDIT_NAME, audit.clone())
            .delete_guard(collection, AUDIT_NAME, audit.clone());
    }
    builder
        .pre_store(LEGAL_HOLDS, NAME, hooks.clone())
        .pre_store(ERASURE_REQUESTS, NAME, hooks.clone())
        .delete_effect(RETENTION_POLICIES, AUDIT_NAME, audit.clone())
        .delete_effect(ERASURE_RULES, AUDIT_NAME, audit)
}

fn invalid_at(field: &str, detail: &str) -> FieldError {
    FieldError::new(field, VALIDATION_FAILED, detail)
}

/// R21, R29: a write by a person in a signed-in session. A request the credential does not name
/// (the platform's own work) passes; a token of any other kind does not.
fn session(context: &HookContext<'_>) -> Result<(), WriteError> {
    match context.actor {
        Actor::User {
            credential: Some(method),
            ..
        } if *method != Amr::Oidc => Err(WriteError::RefusedAt(Box::new(ConflictAt {
            code: NEEDS_SESSION,
            detail: "Erasure requests and legal holds need a signed-in session".to_owned(),
            pointer: "/data".to_owned(),
            meta: serde_json::Map::new(),
        }))),
        _ => Ok(()),
    }
}

async fn limit(settings: &Settings, tx: &Tx<'_, '_>, (key, default): (&str, u64)) -> u64 {
    match tx.tenant() {
        Some(tenant) => settings
            .tenant(tenant)
            .await
            .map_or(default, |view| view.u64_or(key, default)),
        None => default,
    }
}

fn quota(key: &str, limit: u64) -> WriteError {
    WriteError::Conflict {
        code: QUOTA_EXCEEDED,
        detail: format!("The limit {key} is {limit}"),
        meta: serde_json::Map::from_iter([("setting".to_owned(), Value::String(key.to_owned()))]),
    }
}

async fn count(tx: &mut Tx<'_, '_>, sql: &'static str) -> Result<i64, WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(0) };
    let query = sqlx::query_scalar::<_, i64>(sql).bind(tenant.as_uuid());
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

fn user(context: &HookContext<'_>) -> Option<Uuid> {
    match context.actor {
        Actor::User { user_id, .. } => Some(*user_id),
        _ => None,
    }
}

const ACTIVE_HOLD_COUNT: &str = "SELECT count(*) FROM legal_hold WHERE tenant_id = $1 AND status = 'ACTIVE'";
const OPEN_REQUESTS: &str = "SELECT count(*) FROM erasure_request WHERE tenant_id = $1 \
     AND status NOT IN ('COMPLETED', 'CANCELLED', 'FAILED')";

async fn subject_exists(tx: &mut Tx<'_, '_>, collection: &str, id: Uuid) -> Result<bool, WriteError> {
    let Tx::Tenant(inner) = tx else { return Ok(false) };
    let Ok(table) = inner.user_table(collection) else {
        return Ok(false);
    };
    let mut select = sea_query::Query::select();
    select
        .column(sea_query::Alias::new("id"))
        .from(table.table_ref())
        .and_where(sea_query::Expr::col(sea_query::Alias::new("tenant_id")).eq(inner.tenant().as_uuid()))
        .and_where(sea_query::Expr::col(sea_query::Alias::new("id")).eq(id))
        .limit(1);
    let (text, values) = sea_query_sqlx::SqlxBinder::build_sqlx(&select, sea_query::PostgresQueryBuilder);
    let row = sqlx::QueryBuilder::<sqlx::Postgres>::with_arguments(text, values)
        .build()
        .fetch_optional(inner.conn())
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    Ok(row.is_some())
}

/// A user's type and whether a platform-admin grant is live on it (R18); `None` when there is none.
async fn user_state(tx: &mut Tx<'_, '_>, id: Uuid) -> Result<Option<(String, bool)>, WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(None) };
    let query = sqlx::query_as::<_, (String, bool)>(
        "SELECT u.user_type, EXISTS (SELECT 1 FROM platform_admin p WHERE p.grantee_tenant_id = u.tenant_id \
           AND p.grantee_user_id = u.id AND p.revoked_at IS NULL) \
         FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2",
    )
    .bind(tenant.as_uuid())
    .bind(id);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?)
}

async fn collection_named(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Uuid>, WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(None) };
    let query = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM collection WHERE tenant_id = $1 AND name = $2 AND system_collection IS NOT TRUE",
    )
    .bind(tenant.as_uuid())
    .bind(name);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?)
}

fn reads_of(fields: &[&str]) -> Vec<StoredRead> {
    [Trigger::AnyCreate, Trigger::AnyUpdate]
        .iter()
        .flat_map(|trigger| StoredRead::each(trigger, "collections", fields))
        .collect()
}

impl ValidatorHook for Hooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = Vec::new();
            match context.collection.name() {
                LEGAL_HOLDS => {
                    session(&context)?;
                    if before.is_some_and(|b| text(b, "status") == Some("RELEASED")) {
                        return Err(WriteError::Conflict {
                            code: "INVALID_STATUS_TRANSITION",
                            detail: "A released hold stays released: place a new one".to_owned(),
                            meta: serde_json::Map::new(),
                        });
                    }
                    let scope = text(after, "scopeType");
                    match scope {
                        Some("subject") => {
                            if text(after, "subjectCollection").is_none() {
                                errors.push(invalid_at("subjectCollection", "A subject hold names its collection"));
                            }
                            if text(after, "subjectId").is_none() {
                                errors.push(invalid_at("subjectId", "A subject hold names its record"));
                            }
                        }
                        Some("collection") => match text(after, "collection") {
                            None => errors.push(invalid_at("collection", "A collection hold names its collection")),
                            Some(name) if collection_named(tx, name).await?.is_none() => {
                                errors.push(invalid_at("collection", "No such user collection"));
                            }
                            Some(_) => {}
                        },
                        _ => {}
                    }
                    if scope == Some("collection")
                        && let (Some(condition), Some(name)) = (text(after, "condition"), text(after, "collection"))
                        && !condition.trim().is_empty()
                        && let Some(id) = collection_named(tx, name).await?
                        && let Tx::Tenant(inner) = &mut *tx
                        && let Some(mut user) = core_storage::definition::load_one(inner, id).await?
                    {
                        let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                        user.field_types = catalog.entries().cloned().collect();
                        let options = FormulaOptions::resolve(&self.settings, tx.tenant()).await?;
                        let formulas =
                            CollectionFormulas::compile_user_with(&user, context.registry, stored_limits(), None)
                                .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
                        if let Err(error) = compile(&formulas, condition, options.limits) {
                            errors.push(invalid("condition", "The hold's condition is invalid", &[error]));
                        }
                    }
                    if before.is_none() {
                        let max = limit(&self.settings, tx, MAX_ACTIVE_HOLDS).await;
                        if count(tx, ACTIVE_HOLD_COUNT).await? >= i64::try_from(max).unwrap_or(i64::MAX) {
                            return Err(quota(MAX_ACTIVE_HOLDS.0, max));
                        }
                    }
                }
                ERASURE_REQUESTS => {
                    session(&context)?;
                    if before.is_none() {
                        let max = limit(&self.settings, tx, MAX_OPEN_REQUESTS).await;
                        if count(tx, OPEN_REQUESTS).await? >= i64::try_from(max).unwrap_or(i64::MAX) {
                            return Err(quota(MAX_OPEN_REQUESTS.0, max));
                        }
                        let found = match (text(after, "subjectCollection"), uuid(after, "subjectId")) {
                            (Some(collection), Some(id)) if collection == core_model::kernel::USERS => {
                                // R18: a user is anonymized (never deleted), and not one who holds a
                                // platform-admin grant, is a service user or is the requester.
                                if text(after, "mode") == Some("delete") {
                                    errors.push(invalid_at("mode", "A user is anonymized, never deleted"));
                                }
                                match user_state(tx, id).await? {
                                    None => false,
                                    Some((kind, admin)) => {
                                        if admin || kind == "SERVICE" || user(&context) == Some(id) {
                                            return Err(WriteError::Conflict {
                                                code: "ERASURE_USER_ACTIVE",
                                                detail: "This user cannot be erased".to_owned(),
                                                meta: serde_json::Map::new(),
                                            });
                                        }
                                        true
                                    }
                                }
                            }
                            (Some(collection), Some(id)) => subject_exists(tx, collection, id).await?,
                            _ => false,
                        };
                        // R22: a subject that does not exist, or that the requester cannot see, is the
                        // same answer, never a probe.
                        if !found {
                            return Err(WriteError::NotFound);
                        }
                        if !reason_exists(tx, text(after, "reasonKey").unwrap_or_default()).await? {
                            errors.push(invalid_at("reasonKey", "No such erasure reason"));
                        }
                    }
                }
                RETENTION_POLICIES => {
                    let Some(parent) = uuid(after, "collectionId") else {
                        return Ok(Vec::new());
                    };
                    let Tx::Tenant(inner) = &mut *tx else {
                        return Ok(Vec::new());
                    };
                    let Some(mut user) = core_storage::definition::load_one(inner, parent).await? else {
                        return Ok(vec![FieldError::new(
                            "collectionId",
                            "systemCollection",
                            "Retention policies apply to user collections only",
                        )]);
                    };
                    if before.is_none() {
                        let max = limit(&self.settings, tx, MAX_POLICIES).await;
                        let query = sqlx::query_scalar::<_, i64>(
                            "SELECT count(*) FROM retention_policy WHERE tenant_id = $1 AND collection_id = $2",
                        )
                        .bind(tx.tenant().map(|t| t.as_uuid()))
                        .bind(parent);
                        if on_conn!(tx, |conn| query.fetch_one(conn).await)? >= i64::try_from(max).unwrap_or(i64::MAX) {
                            return Err(quota(MAX_POLICIES.0, max));
                        }
                    }
                    let basis = text(after, "basisField").unwrap_or_default();
                    let date_field = user
                        .fields
                        .iter()
                        .any(|f| f.name == basis && matches!(f.type_key.as_str(), "DATE" | "DATETIME"));
                    if !(date_field || basis == "createdAt" || basis == "updatedAt") {
                        errors.push(invalid_at(
                            "basisField",
                            "A date or datetime field of the collection, or createdAt or updatedAt",
                        ));
                    }
                    if let Some(condition) = text(after, "condition").filter(|c| !c.trim().is_empty()) {
                        let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                        user.field_types = catalog.entries().cloned().collect();
                        let options = FormulaOptions::resolve(&self.settings, tx.tenant()).await?;
                        let formulas =
                            CollectionFormulas::compile_user_with(&user, context.registry, stored_limits(), None)
                                .map_err(|_| WriteError::Internal("a stored formula does not compile".to_owned()))?;
                        match compile(&formulas, condition, options.limits) {
                            Err(error) => {
                                errors.push(invalid("condition", "The policy's condition is invalid", &[error]));
                            }
                            Ok(program) => {
                                let resolved = user.resolve(context.registry).ok();
                                let protected = resolved.as_ref().is_some_and(|c| {
                                    formulas
                                        .closure(&program)
                                        .iter()
                                        .any(|name| c.field(name).is_some_and(|f| f.spec.encrypted))
                                });
                                if protected {
                                    errors.push(invalid_at(
                                        "condition",
                                        "PROTECTED_FIELD: a condition cannot read a protected field",
                                    ));
                                }
                            }
                        }
                    }
                }
                ERASURE_RULES => {
                    let (Some(parent), Some(field)) = (uuid(after, "collectionId"), text(after, "referenceField"))
                    else {
                        return Ok(Vec::new());
                    };
                    let Tx::Tenant(inner) = &mut *tx else {
                        return Ok(Vec::new());
                    };
                    if let Some(user) = core_storage::definition::load_one(inner, parent).await? {
                        let ok = user
                            .fields
                            .iter()
                            .any(|f| f.name == field && matches!(f.type_key.as_str(), "LOOKUP" | "MASTER_DETAIL"));
                        if !ok {
                            errors.push(invalid_at(
                                "referenceField",
                                "A LOOKUP or MASTER_DETAIL field of the collection",
                            ));
                        }
                    }
                }
                _ => {}
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        reads_of(&["name"])
    }
}

/// R43: for each collection of the request's items, the `overrideBy` permissions of its active seal
/// rules that the confirmer holds on it (permission names only). A request with no plan items
/// confirms nothing.
async fn override_permissions(
    tx: &mut Tx<'_, '_>,
    context: &HookContext<'_>,
    request: Option<Uuid>,
) -> Result<Value, WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(json!({}));
    };
    let query = sqlx::query_as::<_, (String, String)>(
        "SELECT DISTINCT c.name, r.override_by FROM seal_rule r \
         JOIN collection c ON c.tenant_id = r.tenant_id AND c.id = r.collection_id \
         WHERE r.tenant_id = $1 AND r.active AND r.override_by IS NOT NULL AND r.override_by <> '' \
         AND c.name IN (SELECT collection FROM erasure_request_item WHERE tenant_id = $1 AND request_id = $2)",
    )
    .bind(tenant.as_uuid())
    .bind(request);
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    let mut held: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for (collection, permission) in rows {
        let holds = context
            .admissions
            .and_then(|admissions| admissions.entry(&collection))
            .is_some_and(|entry| entry.holds(&permission));
        if holds {
            held.entry(collection).or_default().push(permission);
        }
    }
    Ok(json!(held))
}

async fn reason_exists(tx: &mut Tx<'_, '_>, key: &str) -> Result<bool, WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(false) };
    let query = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM erasure_reason WHERE tenant_id = $1 AND key = $2 AND active",
    )
    .bind(tenant.as_uuid())
    .bind(key);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)? > 0)
}

fn now() -> Value {
    Value::String(jiff::Timestamp::now().to_string())
}

impl PreStoreHook for Hooks {
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let person = user(&context).map_or(Value::Null, |u| Value::String(u.to_string()));
            match (context.collection.name(), before) {
                (LEGAL_HOLDS, None) => {
                    body.insert("status".into(), json!("ACTIVE"));
                    body.insert("placedBy".into(), person);
                    body.insert("placedAt".into(), now());
                }
                (LEGAL_HOLDS, Some(before)) => {
                    // R29: a release stamps who and when; a stored status never goes back.
                    if text(body, "status") == Some("RELEASED") && text(before, "status") != Some("RELEASED") {
                        body.insert(
                            "releasedBy".into(),
                            user(&context).map_or_else(|| json!("system"), |u| json!(u.to_string())),
                        );
                        body.insert("releasedAt".into(), now());
                    }
                }
                (ERASURE_REQUESTS, None) => {
                    body.insert("status".into(), json!("PLANNING"));
                    body.insert("requestedBy".into(), person);
                    for key in [
                        "counts",
                        "surfaces",
                        "confirmedBy",
                        "confirmedAt",
                        "notBefore",
                        "plannedAt",
                        "startedAt",
                        "finishedAt",
                    ] {
                        body.remove(key);
                    }
                }
                (ERASURE_REQUESTS, Some(before)) => {
                    let from = text(before, "status").unwrap_or_default().to_owned();
                    let to = text(body, "status").map(str::to_owned);
                    // Only a person's status writes reach here: the jobs write the rest in their own path.
                    if let Some(to) = to.filter(|to| *to != from) {
                        let allowed = match to.as_str() {
                            "CONFIRMED" => matches!(from.as_str(), "PLANNED" | "PARTIAL"),
                            "CANCELLED" => matches!(from.as_str(), "PLANNING" | "PLANNED" | "CONFIRMED"),
                            _ => false,
                        };
                        if !allowed {
                            return Err(WriteError::Conflict {
                                code: "INVALID_STATUS_TRANSITION",
                                detail: format!("An erasure request in {from} cannot become {to}"),
                                meta: serde_json::Map::from_iter([
                                    ("from".to_owned(), json!(from)),
                                    ("to".to_owned(), json!(to)),
                                ]),
                            });
                        }
                        if to == "CONFIRMED" {
                            let total = before
                                .get("counts")
                                .and_then(|c| c.get("total"))
                                .and_then(Value::as_i64);
                            let given = body.get("confirmCounts").and_then(Value::as_i64);
                            if from == "PLANNED" && (given.is_none() || given != total) {
                                return Err(WriteError::Conflict {
                                    code: PLAN_STALE,
                                    detail: "The plan changed or was not read: confirm with the plan's total"
                                        .to_owned(),
                                    meta: serde_json::Map::from_iter([("total".to_owned(), json!(total))]),
                                });
                            }
                            let days = limit(&self.settings, tx, GRACE_DAYS).await;
                            let not_before = jiff::Timestamp::now()
                                .checked_add(jiff::SignedDuration::from_hours(
                                    i64::try_from(days).unwrap_or(0).saturating_mul(24),
                                ))
                                .map_err(|e| WriteError::Internal(e.to_string()))?;
                            // R43: the seal-rule override permissions the confirmer holds, per collection.
                            let held = override_permissions(tx, &context, uuid(before, "id")).await?;
                            let store = sqlx::query(
                                "UPDATE erasure_request SET override_permissions = $3 WHERE tenant_id = $1 AND id = $2",
                            )
                            .bind(tx.tenant().map(|t| t.as_uuid()))
                            .bind(uuid(before, "id"))
                            .bind(&held);
                            on_conn!(tx, |conn| store.execute(conn).await)?;
                            body.insert("notBefore".into(), Value::String(not_before.to_string()));
                            body.insert("confirmedBy".into(), person);
                            body.insert("confirmedAt".into(), now());
                        }
                    }
                }
                _ => {}
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// The audit event a write of one of the collections raises (R38): ids, names and counts, never a
/// value, a reason or a note. `None` when the write is not one the catalog names.
fn event(collection: &str, before: Option<&Record>, stored: &Record) -> Option<(&'static str, &'static str, Value)> {
    let status = |r: &Record| text(r, "status").map(str::to_owned);
    match collection {
        LEGAL_HOLDS => {
            let details = json!({
                "scopeType": text(stored, "scopeType"),
                "collection": text(stored, "collection"),
                "freezeUpdates": stored.get("freezeUpdates").and_then(Value::as_bool).unwrap_or(false),
                "suspendAuditRetention": stored.get("suspendAuditRetention").and_then(Value::as_bool).unwrap_or(true),
            });
            match before {
                None => Some(("legal-hold.placed", "legal-hold", details)),
                Some(b)
                    if status(b).as_deref() != Some("RELEASED") && status(stored).as_deref() == Some("RELEASED") =>
                {
                    let by = if text(stored, "releasedBy") == Some("system") {
                        "system"
                    } else {
                        "user"
                    };
                    Some(("legal-hold.released", "legal-hold", json!({ "by": by })))
                }
                Some(_) => Some(("legal-hold.changed", "legal-hold", details)),
            }
        }
        ERASURE_REQUESTS => match before {
            None => Some((
                "erasure-request.created",
                "erasure-request",
                json!({
                    "subjectCollection": text(stored, "subjectCollection"),
                    "mode": text(stored, "mode"),
                    "reasonKey": text(stored, "reasonKey"),
                }),
            )),
            Some(b) => {
                let (from, to) = (status(b), status(stored));
                if from == to {
                    return None;
                }
                let total = stored
                    .get("counts")
                    .and_then(|c| c.get("total"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let erased = stored
                    .get("counts")
                    .and_then(|c| c.get("erased"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let kept = stored
                    .get("counts")
                    .and_then(|c| c.get("kept"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                match to.as_deref() {
                    Some("PLANNED") => Some(("erasure-request.planned", "erasure-request", json!({ "total": total }))),
                    Some("CONFIRMED") => Some((
                        "erasure-request.confirmed",
                        "erasure-request",
                        json!({ "total": total }),
                    )),
                    Some("CANCELLED") => Some((
                        "erasure-request.cancelled",
                        "erasure-request",
                        json!({ "from": from.unwrap_or_default() }),
                    )),
                    Some("COMPLETED") => Some((
                        "erasure-request.completed",
                        "erasure-request",
                        json!({ "erased": erased }),
                    )),
                    Some("PARTIAL") => Some((
                        "erasure-request.partial",
                        "erasure-request",
                        json!({ "erased": erased, "kept": kept }),
                    )),
                    Some("FAILED") => Some(("erasure-request.failed", "erasure-request", json!({ "erased": erased }))),
                    _ => None,
                }
            }
        },
        RETENTION_POLICIES => {
            let change = if before.is_none() { "created" } else { "updated" };
            Some((
                "retention-policy.changed",
                "retention-policy",
                json!({ "collection": text(stored, "collectionId").unwrap_or_default(), "policy": text(stored, "name"), "change": change }),
            ))
        }
        ERASURE_RULES => {
            let change = if before.is_none() { "created" } else { "updated" };
            Some((
                "erasure-rule.changed",
                "erasure-rule",
                json!({ "collection": text(stored, "collectionId").unwrap_or_default(), "referenceField": text(stored, "referenceField"), "change": change }),
            ))
        }
        _ => None,
    }
}

async fn audit(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    (name, target, details): (&'static str, &'static str, Value),
    record: &Record,
) -> Result<PendingReceipt, WriteError> {
    let id = text(record, "id").unwrap_or_default().to_owned();
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder(name, context.actor, context.correlation_id, context.client)
        .target(Some(Target::new(target, id, None)))
        .details(&details)
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

impl EffectHook for Audit {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(mut entry) = event(context.collection.name(), previous, stored) else {
                return Ok(Vec::new());
            };
            // A rule or policy audits only a change of what it decides.
            if matches!(context.collection.name(), RETENTION_POLICIES | ERASURE_RULES)
                && previous.is_some_and(|p| {
                    [
                        "active",
                        "basisField",
                        "retainDays",
                        "condition",
                        "action",
                        "attachments",
                        "name",
                    ]
                    .iter()
                    .all(|k| p.get(*k) == stored.get(*k))
                        && p.get("referenceField") == stored.get("referenceField")
                        && p.get("action") == stored.get("action")
                })
            {
                return Ok(Vec::new());
            }
            // The collection's name replaces its id in a config event's details.
            if let Some(id) = uuid(stored, "collectionId")
                && let Some(name) = collection_name(tx, id).await?
                && let Some(map) = entry.2.as_object_mut()
            {
                map.insert("collection".into(), Value::String(name));
            }
            Ok(vec![audit(&context, tx, entry, stored).await?])
        }
        .boxed()
    }
}

async fn collection_name(tx: &mut Tx<'_, '_>, id: Uuid) -> Result<Option<String>, WriteError> {
    let Some(tenant) = tx.tenant() else { return Ok(None) };
    let query = sqlx::query_scalar::<_, String>("SELECT name FROM collection WHERE tenant_id = $1 AND id = $2")
        .bind(tenant.as_uuid())
        .bind(id);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?)
}

impl DeleteGuard for Audit {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        // R28, R26: a hold and a request's report are never deleted.
        let never = matches!(context.collection.name(), LEGAL_HOLDS | ERASURE_REQUESTS);
        let name = context.collection.name().to_owned();
        Box::pin(async move { if never { Err(WriteError::ReadOnly(name)) } else { Ok(()) } })
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let change = |name, target: &'static str, key: &str, field: &str| {
                (
                    name,
                    target,
                    json!({ "collection": text(record, "collectionId").unwrap_or_default(), key: text(record, field), "change": "deleted" }),
                )
            };
            let entry = match context.collection.name() {
                RETENTION_POLICIES => change("retention-policy.changed", "retention-policy", "policy", "name"),
                ERASURE_RULES => change("erasure-rule.changed", "erasure-rule", "referenceField", "referenceField"),
                _ => return Ok(Vec::new()),
            };
            let mut entry = entry;
            if let Some(id) = uuid(record, "collectionId")
                && let Some(name) = collection_name(tx, id).await?
                && let Some(map) = entry.2.as_object_mut()
            {
                map.insert("collection".into(), Value::String(name));
            }
            Ok(vec![audit(&context, tx, entry, record).await?])
        }
        .boxed()
    }
}

impl DeleteEffect for Audit {
    fn after_delete<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }
}

#[allow(dead_code)]
fn unused(_: &Tx<'_, '_>) {
    let _ = tenant_tx;
}
