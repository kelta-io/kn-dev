//! The hooks of `analytics-schemas` and the guards that keep a published column alive (kn-dev spec
//! p10/17 R25, R28-R33, R41), bound in `kn_core::wiring::bind`:
//!
//! - **`analytics-schema-rules`** (validator): the declaration's own problems (R2-R11), the
//!   lifecycle (R30), and the frozen contract (R28: `409 ANALYTICS_BREAKING_CHANGE`).
//! - **`analytics-apply`** (effect, stage 10b): the apply of R32 in the write's own transaction, so a
//!   failure rolls the declaration back; the audit events of R41.
//! - **`analytics-schema-keep`** (delete guard): a declaration is retired, never deleted (R30).
//! - **`analytics-field-guard`** (delete guard of `fields` and `collections`, validator of `fields`):
//!   a field a published column names cannot be deleted, deactivated or retyped; nor its
//!   collection deleted (R29, `409 IN_USE`).
//! - **`analytics-node-guard`** (delete guard of `org-nodes`): a node a grant names cannot be deleted
//!   (R25, `409 IN_USE`).

use std::sync::Arc;
use std::time::Duration;

use core_metadata::guards::references::IN_USE;
use core_metadata::hooks::{DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::ToSpan as _;
use jiff::civil::Date;
use kn_audit::Target;
use kn_config::Live;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::apply::{self, Item, Outcome, PlanFailure};
use crate::contract::diff;
use crate::declaration::Problem;

/// The collection.
pub const COLLECTION: &str = "analytics-schemas";
/// The validator's name.
pub const RULES: &str = "analytics-schema-rules";
/// The effect's name.
pub const APPLY: &str = "analytics-apply";
/// The delete guard of the declarations.
pub const KEEP: &str = "analytics-schema-keep";
/// The guard of fields and collections.
pub const FIELD_GUARD: &str = "analytics-field-guard";
/// Tightens the published projection when a field becomes classified (R31).
pub const FIELD_RECLASSIFY: &str = "analytics-field-reclassify";
/// The guard of org nodes.
pub const NODE_GUARD: &str = "analytics-node-guard";

/// `409`: a retire before `sunsetAt` (R30).
pub const SUNSET_NOT_REACHED: &str = "ANALYTICS_SUNSET_NOT_REACHED";
/// `409`: a change that breaks the version's contract (R28).
pub const BREAKING_CHANGE: &str = "ANALYTICS_BREAKING_CHANGE";
/// `409`: a declaration is retired, never deleted (R30).
pub const SCHEMA_KEPT: &str = "ANALYTICS_SCHEMA_KEPT";

/// The error code of a statement the declaration's status does not allow.
const TRANSITION: &str = "statusTransition";

/// Binds every analytics hook on `builder`.
pub fn bind(builder: HooksBuilder, settings: &Settings, lock_timeout: Live<Duration>) -> HooksBuilder {
    let rules = Arc::new(Rules {
        settings: settings.clone(),
        lock_timeout,
    });
    let fields = Arc::new(FieldGuard);
    builder
        .validator(COLLECTION, RULES, rules.clone())
        .effect(COLLECTION, APPLY, rules.clone())
        .effect("fields", FIELD_RECLASSIFY, rules)
        .delete_guard(COLLECTION, KEEP, Arc::new(Keep))
        .delete_guard("fields", FIELD_GUARD, fields.clone())
        .delete_guard("collections", FIELD_GUARD, fields.clone())
        .validator("fields", FIELD_GUARD, fields)
        .delete_guard("org-nodes", NODE_GUARD, Arc::new(NodeGuard))
}

fn field_error(problem: &Problem) -> FieldError {
    let mut error = FieldError::new(
        problem.pointer.trim_start_matches('/'),
        problem.code,
        problem.message.clone(),
    );
    if let Some(reason) = problem.reason {
        error.meta.insert("reason".into(), json!(reason));
    }
    error
}

fn today() -> Date {
    jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC).date()
}

fn tenant_tx<'b, 'db>(tx: &'b mut Tx<'_, 'db>) -> Option<&'b mut TenantTx<'db>> {
    match tx {
        Tx::Tenant(tx) => Some(&mut **tx),
        _ => None,
    }
}

struct Rules {
    settings: Settings,
    lock_timeout: Live<Duration>,
}

impl Rules {
    fn breaking(changes: &[crate::contract::Change]) -> Option<WriteError> {
        let breaking: Vec<_> = changes.iter().filter(|c| c.kind.breaking()).collect();
        if breaking.is_empty() {
            return None;
        }
        let list: Vec<Value> = breaking
            .iter()
            .map(|c| json!({"kind": c.kind.name(), "view": c.view, "column": c.column}))
            .collect();
        let mut meta = Map::new();
        meta.insert("changes".into(), Value::Array(list));
        Some(WriteError::Conflict {
            code: BREAKING_CHANGE,
            detail: "The change breaks this version's contract: publish the next version".into(),
            meta,
        })
    }
}

/// The lifecycle problems of a write (R30).
fn lifecycle(
    actor: &Actor,
    before: Option<&Item>,
    after: &Item,
    min_days: i64,
    errors: &mut Vec<FieldError>,
) -> Result<(), WriteError> {
    let platform = matches!(actor, Actor::Platform(_));
    let bad = |message: &str| FieldError::new("status", TRANSITION, message.to_owned());
    match before {
        None => {
            if after.status != "active" && !platform {
                errors.push(bad("A new declaration is active"));
            }
        }
        Some(before) => {
            if before.status == "retired" {
                errors.push(bad("A retired declaration is kept as it is"));
                return Ok(());
            }
            let allowed = before.status == after.status
                || matches!(
                    (before.status.as_str(), after.status.as_str()),
                    ("active", "deprecated") | ("deprecated", "retired")
                )
                || (platform && matches!(after.status.as_str(), "active" | "deprecated" | "blocked" | "applying"));
            if !allowed {
                errors.push(bad("A declaration goes active, deprecated, retired"));
                return Ok(());
            }
            if before.status == "deprecated" && after.status == "deprecated" && before.sunset_at != after.sunset_at {
                // A later sunset is the author's; an earlier one still keeps the minimum notice.
            }
            if after.status == "retired" && before.status != "retired" {
                let reached = after
                    .sunset_at
                    .as_deref()
                    .and_then(|d| d.parse::<Date>().ok())
                    .is_some_and(|d| d <= today());
                if !reached {
                    return Err(WriteError::Conflict {
                        code: SUNSET_NOT_REACHED,
                        detail: "A declaration retires at its sunset date, not before".into(),
                        meta: Map::new(),
                    });
                }
            }
        }
    }
    if after.status == "deprecated" && before.is_none_or(|b| b.status != "deprecated" || b.sunset_at != after.sunset_at)
    {
        match after.sunset_at.as_deref().map(str::parse::<Date>) {
            None => errors.push(FieldError::new(
                "sunsetAt",
                "sunsetRequired",
                "A deprecated declaration names its sunset date",
            )),
            Some(Err(_)) => errors.push(FieldError::new("sunsetAt", "pattern", "sunsetAt is a date")),
            Some(Ok(date)) => {
                let earliest = today().checked_add(min_days.days()).unwrap_or(today());
                if date < earliest {
                    errors.push(FieldError::new(
                        "sunsetAt",
                        "sunsetTooSoon",
                        format!("The sunset is at least {min_days} days ahead (analytics.deprecation.min-days)"),
                    ));
                }
            }
        }
    }
    Ok(())
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(tx) = tenant_tx(tx) else { return Ok(Vec::new()) };
            let Some(item) = Item::of(after) else {
                return Ok(Vec::new());
            };
            let old = before.and_then(Item::of);
            let limits = apply::limits(&self.settings, tx.tenant()).await?;
            let mut errors = Vec::new();
            lifecycle(context.actor, old.as_ref(), &item, limits.min_days, &mut errors)?;
            if let (Some(old), Some(supersedes)) = (&old, after.get("supersedes").and_then(Value::as_i64))
                && supersedes >= i64::from(old.version)
            {
                errors.push(FieldError::new(
                    "supersedes",
                    "range",
                    "supersedes names an earlier version",
                ));
            }
            if !errors.is_empty() {
                return Ok(errors);
            }
            // A retired declaration, and a platform's own status write, plan nothing.
            if item.status == "retired"
                || old
                    .as_ref()
                    .is_some_and(|o| o.views == item.views && o.policy == item.policy)
            {
                return Ok(errors);
            }
            let previous = apply::previous_contract(tx, &item.name, item.version).await?;
            match apply::plan_item(tx, context.registry, &item, &limits, previous.as_ref()).await {
                Ok((_, planned)) => {
                    if let Some(previous) = &previous
                        && let Some(error) = Self::breaking(&diff(previous, &planned.contract))
                    {
                        return Err(error);
                    }
                    if let Actor::User { user_id, via, .. } = context.actor {
                        // A delegated or pinned write is decided on the meet of two profiles, which
                        // this hook does not compute: it holds nothing readable, so it publishes no
                        // `pii` or `sensitive` column (kn-dev spec p5/15 C7 (d)).
                        let delegated = via.is_some()
                            || context.user_authorization.is_some_and(|evidence| {
                                evidence.amr() == core_metadata::Amr::Delegated
                                    || evidence.pinned_permissions().is_some()
                            });
                        errors.extend(unreadable(tx, *user_id, delegated, &planned.contract).await?);
                    }
                }
                Err(PlanFailure::Problems(problems)) => errors.extend(problems.iter().map(field_error)),
                Err(PlanFailure::Write(e)) => return Err(e),
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTION,
            &["name", "version", "status", "sunsetAt", "views", "policy", "supersedes"],
        )
    }
}

/// R42: the columns of `contract` that publish a `pii` or `sensitive` field (redacted or not, but
/// not forced to null) whose field or collection the writer's profile cannot read (field security,
/// spec p2/24): a writer cannot publish what they cannot see.
async fn unreadable(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    delegated: bool,
    contract: &crate::contract::Contract,
) -> Result<Vec<FieldError>, WriteError> {
    let mut wanted: Vec<(&str, &str, &str)> = Vec::new();
    for view in &contract.views {
        for column in &view.columns {
            if matches!(column.classification.as_str(), "pii" | "sensitive") && column.redaction != "null" {
                wanted.push((&view.collection, &column.source_field, &column.name));
            }
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let collections: Vec<String> = wanted.iter().map(|(c, _, _)| (*c).to_owned()).collect();
    let (hidden, closed): (Vec<(String, String)>, Vec<String>) = if delegated {
        (Vec::new(), collections.clone())
    } else {
        let hidden: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.name, f.name FROM platform_user u \
         JOIN profile_field_permission g ON g.tenant_id = u.tenant_id AND g.profile_id = u.profile_id \
         JOIN field f ON f.tenant_id = g.tenant_id AND f.id = g.field_id \
         JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE u.tenant_id = $1 AND u.id = $2 AND g.visibility = 'HIDDEN' AND c.name = ANY($3)",
        )
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(&collections)
        .fetch_all(tx.conn())
        .await
        .map_err(WriteError::Database)?;
        let closed: Vec<String> = sqlx::query_scalar(
            "SELECT c.name FROM platform_user u \
         JOIN collection c ON c.tenant_id = u.tenant_id \
         WHERE u.tenant_id = $1 AND u.id = $2 AND c.name = ANY($3) \
         AND NOT EXISTS (SELECT 1 FROM profile_system_permission p \
             WHERE p.tenant_id = u.tenant_id AND p.profile_id = u.profile_id \
             AND p.permission_name IN ('VIEW_ALL_DATA', 'MODIFY_ALL_DATA')) \
         AND NOT EXISTS (SELECT 1 FROM profile_object_permission o \
             WHERE o.tenant_id = u.tenant_id AND o.profile_id = u.profile_id \
             AND o.collection_id = c.id AND coalesce(o.can_read, false))",
        )
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .bind(&collections)
        .fetch_all(tx.conn())
        .await
        .map_err(WriteError::Database)?;
        (hidden, closed)
    };
    Ok(wanted
        .into_iter()
        .filter(|(collection, field, _)| {
            closed.iter().any(|c| c == collection) || hidden.iter().any(|(c, f)| c == collection && f == field)
        })
        .map(|(collection, field, column)| {
            let mut error = FieldError::new(
                "views",
                "columnNotReadable",
                format!("The column {column} publishes {collection}.{field}, which the writer cannot read"),
            );
            error.meta.insert("column".into(), json!(column));
            error
        })
        .collect())
}

impl Rules {
    async fn audit(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
        item: &Item,
        event: &str,
        details: Value,
    ) -> Result<PendingReceipt, WriteError> {
        let id = stored.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        let queue = core_metadata::audit::queue(context)?;
        let event = core_metadata::audit::builder(event, context.actor, context.correlation_id, context.client)
            .target(Some(Target::new("analytics-schema", id, Some(item.name.clone()))))
            .details(&details)
            .build()
            .map_err(core_metadata::audit::refused)?;
        core_metadata::audit::record(queue, tx, event).await
    }

    async fn announce(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        stored: &Record,
        previous: Option<&Item>,
        item: &Item,
        outcome: &Outcome,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let mut pending = Vec::new();
        let (name, version) = (item.name.clone(), i64::from(item.version));
        if item.status == "retired" {
            let details = json!({"name": name, "version": version});
            pending.push(
                self.audit(context, tx, stored, item, "analytics-schema.retired", details)
                    .await?,
            );
        } else {
            let details = json!({"name": name, "version": version, "columns": outcome.columns});
            pending.push(
                self.audit(context, tx, stored, item, "analytics-schema.applied", details)
                    .await?,
            );
            if item.status == "deprecated" && previous.is_some_and(|p| p.status != "deprecated") {
                let details = json!({"name": name, "version": version, "sunsetAt": item.sunset_at});
                pending.push(
                    self.audit(context, tx, stored, item, "analytics-schema.deprecated", details)
                        .await?,
                );
            }
            if !outcome.blocked.is_empty() {
                let details =
                    json!({"name": name, "version": version, "columns": outcome.blocked, "reason": "BLOCKED_COLUMN"});
                pending.push(
                    self.audit(context, tx, stored, item, "analytics-schema.blocked", details)
                        .await?,
                );
            }
        }
        for notice in &outcome.notices {
            let details = json!({
                "name": name, "version": version, "kind": notice.kind, "view": notice.view, "column": notice.column,
            });
            pending.push(
                self.audit(context, tx, stored, item, "analytics-schema.changed", details)
                    .await?,
            );
        }
        Ok(pending)
    }
}

impl Rules {
    /// R31: the definition row has already been stored in this transaction. Load the new
    /// classification and re-render every affected published declaration before committing it.
    async fn reclassify(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        previous: Option<&Record>,
        stored: &Record,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let Some(before) = previous else { return Ok(Vec::new()) };
        let class = text(stored, "classification");
        let tightened =
            class != text(before, "classification") && matches!(class, Some("pii" | "sensitive" | "secret"));
        if !tightened {
            return Ok(Vec::new());
        }
        let Some(owner) = text(stored, "collectionId").and_then(|id| Uuid::parse_str(id).ok()) else {
            return Ok(Vec::new());
        };
        let Some(field) = text(stored, "name") else {
            return Ok(Vec::new());
        };
        let items = {
            let Some(tenant) = tenant_tx(tx) else {
                return Ok(Vec::new());
            };
            let Some(collection) = collection_name(tenant, owner).await? else {
                return Ok(Vec::new());
            };
            let found = dependants(tenant, &collection, Some(field)).await?;
            if found.is_empty() {
                return Ok(Vec::new());
            }
            apply::published_items(tenant)
                .await?
                .into_iter()
                .filter(|item| {
                    found
                        .iter()
                        .any(|d| d.name == item.name && u32::try_from(d.version).ok() == Some(item.version))
                })
                .collect::<Vec<_>>()
        };
        let mut pending = Vec::new();
        for item in items {
            let (id, outcome) = {
                let Some(tenant) = tenant_tx(tx) else {
                    return Ok(Vec::new());
                };
                let id: Uuid =
                    sqlx::query_scalar("SELECT id FROM analytics_schema WHERE name = $1 AND version = $2 FOR UPDATE")
                        .bind(&item.name)
                        .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
                        .fetch_one(tenant.conn())
                        .await
                        .map_err(WriteError::Database)?;
                // A setting that disables new analytics declarations must never leave a previously
                // granted view exposing newly classified data.
                let mut limits = apply::limits(&self.settings, tenant.tenant()).await?;
                if apply::previous_contract(tenant, &item.name, item.version)
                    .await?
                    .is_none()
                {
                    continue;
                }
                limits.enabled = true;
                let outcome = apply::apply(
                    tenant,
                    context.registry,
                    self.lock_timeout.get(),
                    &limits,
                    &item,
                    Some(&item),
                )
                .await?;
                (id, outcome)
            };
            let declaration = Record::from_iter([("id".to_owned(), json!(id))]);
            pending.extend(
                self.announce(context, tx, &declaration, Some(&item), &item, &outcome)
                    .await?,
            );
        }
        Ok(pending)
    }
}

impl EffectHook for Rules {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if context.collection.name() == "fields" {
                return self.reclassify(&context, tx, previous, stored).await;
            }
            let Some(item) = Item::of(stored) else {
                return Ok(Vec::new());
            };
            let old = previous.and_then(Item::of);
            let lock = self.lock_timeout.get();
            let outcome = {
                let Some(tenant) = tenant_tx(tx) else {
                    return Ok(Vec::new());
                };
                let limits = apply::limits(&self.settings, tenant.tenant()).await?;
                match item.status.as_str() {
                    "retired" if old.as_ref().is_some_and(|o| o.status != "retired") => {
                        apply::retire(tenant, lock, &item).await?
                    }
                    "active" | "deprecated" => {
                        let applied = apply::apply(tenant, context.registry, lock, &limits, &item, old.as_ref()).await;
                        crate::metrics::applied(if applied.is_ok() { "ok" } else { "error" });
                        applied?
                    }
                    _ => return Ok(Vec::new()),
                }
            };
            if outcome.disabled {
                return Ok(Vec::new());
            }
            self.announce(&context, tx, stored, old.as_ref(), &item, &outcome).await
        }
        .boxed()
    }
}

/// R30: a published declaration is retired, never deleted: its name and version stay taken.
struct Keep;

impl DeleteGuard for Keep {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            // A tenant's decommission takes its rows with it, and a declaration that publishes
            // nothing (retired, blocked or not yet applied) holds nothing a pipeline reads.
            let published = matches!(text(record, "status"), None | Some("active" | "deprecated"));
            if matches!(context.actor, Actor::Platform(_)) || !published {
                return Ok(());
            }
            Err(WriteError::Conflict {
                code: SCHEMA_KEPT,
                detail: "A declaration is retired, never deleted: its name and version stay taken".into(),
                meta: Map::new(),
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Delete, COLLECTION, "status")]
    }
}

/// A published column's place in a declaration.
struct Dependant {
    name: String,
    version: i32,
    path: String,
}

async fn dependants(
    tx: &mut TenantTx<'_>,
    collection: &str,
    field: Option<&str>,
) -> Result<Vec<Dependant>, WriteError> {
    let rows: Vec<(String, i32, Value)> = sqlx::query_as(
        "SELECT name, version, views FROM analytics_schema WHERE status IN ('active', 'deprecated', 'applying', 'blocked') ORDER BY name, version",
    )
    .fetch_all(tx.conn())
    .await
    .map_err(WriteError::Database)?;
    let mut found = Vec::new();
    for (name, version, views) in rows {
        for (i, view) in views.as_array().into_iter().flatten().enumerate() {
            if view.get("collection").and_then(Value::as_str) != Some(collection) {
                continue;
            }
            match field {
                None => found.push(Dependant {
                    name: name.clone(),
                    version,
                    path: format!("/views/{i}/collection"),
                }),
                Some(field) => {
                    for (j, column) in view
                        .get("columns")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        if column.get("field").and_then(Value::as_str) == Some(field) {
                            found.push(Dependant {
                                name: name.clone(),
                                version,
                                path: format!("/views/{i}/columns/{j}"),
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(found)
}

fn in_use(what: &str, found: &[Dependant]) -> WriteError {
    let list: Vec<Value> = found
        .iter()
        .take(50)
        .map(|d| json!({"type": COLLECTION, "key": format!("{}:{}", d.name, d.version), "path": d.path}))
        .collect();
    let named: Vec<String> = found
        .iter()
        .take(5)
        .map(|d| format!("{}:{}", d.name, d.version))
        .collect();
    let mut meta = Map::new();
    meta.insert("dependantCount".into(), json!(found.len()));
    meta.insert("dependants".into(), Value::Array(list));
    WriteError::Conflict {
        code: IN_USE,
        detail: format!("{what} is published by analytics declaration {}", named.join(", ")),
        meta,
    }
}

async fn collection_name(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<String>, WriteError> {
    sqlx::query_scalar("SELECT name FROM collection WHERE id = $1")
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(WriteError::Database)
}

fn text<'r>(record: &'r Record, key: &str) -> Option<&'r str> {
    record.get(key).and_then(Value::as_str)
}

/// R29.
struct FieldGuard;

impl DeleteGuard for FieldGuard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(tx) = tenant_tx(tx) else { return Ok(()) };
            let name = text(record, "name").unwrap_or_default();
            let (what, found) = if context.collection.name() == "fields" {
                let Some(owner) = text(record, "collectionId").and_then(|id| Uuid::parse_str(id).ok()) else {
                    return Ok(());
                };
                let Some(owner) = collection_name(tx, owner).await? else {
                    return Ok(());
                };
                (
                    format!("Field '{owner}.{name}'"),
                    dependants(tx, &owner, Some(name)).await?,
                )
            } else {
                (format!("Collection '{name}'"), dependants(tx, name, None).await?)
            };
            if found.is_empty() {
                Ok(())
            } else {
                Err(in_use(&what, &found))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::Delete, "fields", &["collectionId", "name"]);
        reads.push(StoredRead::new(Trigger::Delete, "collections", "name"));
        reads
    }
}

impl ValidatorHook for FieldGuard {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let (Some(before), Some(tx)) = (before, tenant_tx(tx)) else {
                return Ok(Vec::new());
            };
            let deactivated = before.get("active").and_then(Value::as_bool) != Some(false)
                && after.get("active").and_then(Value::as_bool) == Some(false);
            let retyped = text(before, "fieldType") != text(after, "fieldType");
            if !deactivated && !retyped {
                return Ok(Vec::new());
            }
            let Some(owner) = text(after, "collectionId").and_then(|id| Uuid::parse_str(id).ok()) else {
                return Ok(Vec::new());
            };
            let Some(owner) = collection_name(tx, owner).await? else {
                return Ok(Vec::new());
            };
            let name = text(after, "name").unwrap_or_default();
            let found = dependants(tx, &owner, Some(name)).await?;
            if found.is_empty() {
                return Ok(Vec::new());
            }
            Err(in_use(&format!("Field '{owner}.{name}'"), &found))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(
            &Trigger::AnyUpdate,
            "fields",
            &["active", "fieldType", "collectionId", "name"],
        )
    }
}

/// R25: a node a grant names is never deleted.
struct NodeGuard;

impl DeleteGuard for NodeGuard {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(tx) = tenant_tx(tx) else { return Ok(()) };
            let Some(id) = text(record, "id").and_then(|id| Uuid::parse_str(id).ok()) else {
                return Ok(());
            };
            let grants: Vec<Uuid> =
                sqlx::query_scalar("SELECT id FROM kn_analytics_grants() WHERE org_node = $1 ORDER BY id")
                    .bind(id)
                    .fetch_all(tx.conn())
                    .await
                    .map_err(WriteError::Database)?;
            if grants.is_empty() {
                return Ok(());
            }
            let list: Vec<Value> = grants
                .iter()
                .map(|g| json!({"type": "analytics-grants", "key": g.to_string(), "path": "/orgNode"}))
                .collect();
            let mut meta = Map::new();
            meta.insert("dependantCount".into(), json!(list.len()));
            meta.insert("dependants".into(), Value::Array(list));
            Err(WriteError::Conflict {
                code: IN_USE,
                detail: "An analytics grant names this node".into(),
                meta,
            })
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Delete, "org-nodes", "name")]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::contract::ChangeKind;

    fn item(status: &str, sunset: Option<&str>) -> Item {
        Item {
            name: "orders".into(),
            version: 1,
            status: status.into(),
            sunset_at: sunset.map(str::to_owned),
            views: json!([]),
            policy: json!({}),
        }
    }

    /// R30: active, deprecated, retired, in order; a retire waits for its sunset.
    #[test]
    fn lifecycle_goes_forward_only() {
        let actor = Actor::Guest {
            tenant_id: kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        };
        let mut errors = Vec::new();
        assert!(lifecycle(&actor, None, &item("active", None), 30, &mut errors).is_ok());
        assert!(errors.is_empty());
        lifecycle(&actor, None, &item("deprecated", None), 30, &mut errors).unwrap();
        assert!(errors.iter().any(|e| e.field.as_deref() == Some("status")));
        errors.clear();
        let active = item("active", None);
        lifecycle(&actor, Some(&active), &item("deprecated", None), 30, &mut errors).unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code(), "sunsetRequired");
        errors.clear();
        lifecycle(
            &actor,
            Some(&active),
            &item("deprecated", Some("2000-01-01")),
            30,
            &mut errors,
        )
        .unwrap();
        assert_eq!(errors[0].code(), "sunsetTooSoon");
        errors.clear();
        let far = today().checked_add(60.days()).unwrap().to_string();
        lifecycle(&actor, Some(&active), &item("deprecated", Some(&far)), 30, &mut errors).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let deprecated = item("deprecated", Some(&far));
        let early = lifecycle(&actor, Some(&deprecated), &item("retired", Some(&far)), 30, &mut errors);
        assert!(matches!(
            early,
            Err(WriteError::Conflict {
                code: SUNSET_NOT_REACHED,
                ..
            })
        ));
        errors.clear();
        lifecycle(
            &actor,
            Some(&active),
            &item("retired", Some("2000-01-01")),
            30,
            &mut errors,
        )
        .unwrap();
        assert_eq!(errors[0].code(), TRANSITION);
    }

    /// R28: only breaking kinds make the 409.
    #[test]
    fn only_breaking_changes_are_a_conflict() {
        let additive = [crate::contract::Change {
            kind: ChangeKind::ColumnAdded,
            view: "orders".into(),
            column: Some("x".into()),
        }];
        assert!(Rules::breaking(&additive).is_none());
        let removed = [crate::contract::Change {
            kind: ChangeKind::Removed,
            view: "orders".into(),
            column: Some("x".into()),
        }];
        assert!(matches!(
            Rules::breaking(&removed),
            Some(WriteError::Conflict {
                code: BREAKING_CHANGE,
                ..
            })
        ));
    }
}
