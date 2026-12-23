//! The definition collections of defined values (kn-dev spec p10/11 R1–R7): the hooks of
//! `field-definition-sets` and `field-definitions`.
//!
//! - a **draft** set and its items are freely editable; **publishing** (`status: published`, by a
//!   write of the set: the publish route is a thin caller) checks the set (R6), assigns the next
//!   version of its `(field, selector)` and stamps who and when;
//! - a **published** set, its selector and its items are sealed: `409 RECORD_SEALED`, except the
//!   one `effectiveTo` and `published → retired` (R5);
//! - an item takes only a scalar type (R3) and sits at its set's node (R2).
//!
//! **Security path** (spec p10/11): the seal is what lets a record's pin keep its meaning.

use std::collections::BTreeSet;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::defined::{self, Condition, Item};
use crate::error::{FieldError, WriteError};
use crate::hooks::{
    DeleteGuard, EffectHook, HookContext, HooksBuilder, PreStoreHook, StoredRead, Trigger, ValidatorHook,
};
use crate::store::{Record, Tx};
use core_model::Collection;
use kn_outbox::PendingReceipt;

/// The sets collection.
pub const SETS: &str = "field-definition-sets";
/// The delete guard of a `DEFINED_VALUES` field (R41).
pub const FIELD_GUARD_HOOK: &str = "defined-field-in-use";
/// The audit hook's name in the binding snapshot (R29).
pub const AUDIT_HOOK: &str = "field-definition-audit";
/// The audit events of the definition writes (R29).
pub mod events {
    /// A set was created.
    pub const SET_CREATED: &str = "field-definition-set.created";
    /// A set was published.
    pub const SET_PUBLISHED: &str = "field-definition-set.published";
    /// A set was retired.
    pub const SET_RETIRED: &str = "field-definition-set.retired";
    /// An item was created.
    pub const ITEM_CREATED: &str = "field-definition.created";
    /// An item was updated.
    pub const ITEM_UPDATED: &str = "field-definition.updated";
    /// An item was deleted.
    pub const ITEM_DELETED: &str = "field-definition.deleted";
}

/// The items collection.
pub const ITEMS: &str = "field-definitions";
/// The sets' validator and pre-store hook.
pub const SETS_HOOK: &str = "field-definition-set-rules";
/// The items' validator and pre-store hook.
pub const ITEMS_HOOK: &str = "field-definition-rules";
/// `409`: the record is sealed (spec p2/47).
const SEALED: &str = crate::seal::RECORD_SEALED;
/// The seeded `defined-fields.max-items-per-set`, used when no settings are wired.
pub const MAX_ITEMS: i64 = 200;
/// The seeded `defined-fields.max-sets-per-field`, used when no settings are wired.
pub const MAX_SETS: i64 = 5000;
/// The most options a picklist item holds (R2).
pub const MAX_OPTIONS: usize = 200;

/// The hooks of both collections.
pub struct Rules;

/// The audit of the definition writes (R29).
struct Audit;

impl Rules {
    /// Binds the hooks (R1–R7).
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        let rules = Arc::new(Rules);
        let audit = Arc::new(Audit);
        builder
            .validator(SETS, SETS_HOOK, rules.clone())
            .pre_store(SETS, SETS_HOOK, rules.clone())
            .validator(ITEMS, ITEMS_HOOK, rules.clone())
            .pre_store(ITEMS, ITEMS_HOOK, rules.clone())
            .delete_guard(SETS, SETS_HOOK, rules.clone())
            .delete_guard(ITEMS, ITEMS_HOOK, rules)
            .delete_guard("fields", FIELD_GUARD_HOOK, Arc::new(FieldGuard))
            .effect(SETS, AUDIT_HOOK, audit.clone())
            .effect(ITEMS, AUDIT_HOOK, audit.clone())
            .delete_guard(ITEMS, AUDIT_HOOK, audit)
    }
}

fn text<'a>(record: &'a Record, name: &str) -> Option<&'a str> {
    record.get(name).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn uuid_of(record: &Record, name: &str) -> Option<Uuid> {
    text(record, name).and_then(|s| Uuid::parse_str(s).ok())
}

fn failed(what: &'static str) -> impl Fn(sqlx::Error) -> WriteError {
    move |e| WriteError::Internal(format!("field definitions {what}: {e}"))
}

fn sealed(collection: &str, detail: &str) -> WriteError {
    WriteError::Conflict {
        code: SEALED,
        detail: detail.to_owned(),
        meta: Map::from_iter([("collection".to_owned(), json!(collection))]),
    }
}

/// A selector's stable hash (R7): its sorted `key=value` text, hashed.
pub fn selector_hash(selector: &Map<String, Value>) -> String {
    use std::hash::{Hash as _, Hasher as _};
    let mut pairs: Vec<(&String, &str)> = selector
        .iter()
        .map(|(k, v)| (k, v.as_str().unwrap_or_default()))
        .collect();
    pairs.sort_unstable();
    // A fixed-key hasher: the value is stored, so it must not change between builds.
    let mut hasher = Fnv::default();
    pairs.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// FNV-1a: a hash of fixed definition, the std hasher's is not.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl std::hash::Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// What a stored set's change is, against a sealed (published or retired) set (R5): `Ok` when the
/// change is one of the two allowed, the sealed fields it touches otherwise.
pub fn sealed_change(before: &Record, after: &Record) -> Result<(), Vec<String>> {
    let differs = |name: &str| before.get(name).unwrap_or(&Value::Null) != after.get(name).unwrap_or(&Value::Null);
    let mut touched: Vec<String> = [
        "field",
        "selector",
        "selectorHash",
        "effectiveFrom",
        "version",
        "description",
    ]
    .into_iter()
    .filter(|n| differs(n))
    .map(str::to_owned)
    .collect();
    if differs("effectiveTo") {
        let was_empty = before.get("effectiveTo").is_none_or(Value::is_null);
        let from = text(after, "effectiveFrom").unwrap_or_default();
        let to = text(after, "effectiveTo").unwrap_or_default();
        if !was_empty || to < from {
            touched.push("effectiveTo".to_owned());
        }
    }
    if differs("status") {
        let ok = text(before, "status") == Some("published") && text(after, "status") == Some("retired");
        if !ok {
            touched.push("status".to_owned());
        }
    }
    if touched.is_empty() { Ok(()) } else { Err(touched) }
}

/// An item row (a `field_definition` JSON) in the attribute names [`Item::from_record`] reads.
pub fn item_attributes(row: &Value) -> Record {
    let rename = [
        ("type", "itemType"),
        ("item_order", "order"),
        ("item_group", "group"),
        ("help_text", "helpText"),
        ("default_value", "defaultValue"),
        ("min_length", "minLength"),
        ("max_length", "maxLength"),
        ("min_value", "minValue"),
        ("max_value", "maxValue"),
        ("visible_when", "visibleWhen"),
        ("required_when", "requiredWhen"),
        ("read_permission", "readPermission"),
        ("write_permission", "writePermission"),
    ];
    row.as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let name = rename.iter().find(|(c, _)| c == k).map_or(k.as_str(), |(_, a)| *a);
                    (name.to_owned(), v.clone())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The problems of an item on its own (R3, R2): type, options, pattern, conditions.
pub fn item_problems(
    catalog: &core_catalogs::FieldTypeCatalog,
    record: &Record,
    backtrack_limit: usize,
) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let Some(type_key) = text(record, "itemType") else {
        return errors;
    };
    match catalog.resolve(type_key) {
        Some(entry) if defined::item_type_allowed(entry) => {}
        _ => {
            errors.push(FieldError::new(
                "itemType",
                defined::ITEM_TYPE,
                format!("{type_key} cannot be the type of a defined value"),
            ));
            return errors;
        }
    }
    let attributes: Map<String, Value> = record.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    match Item::from_record(&attributes) {
        Ok(item) => {
            if let Err(message) = item.as_field("v", catalog, backtrack_limit) {
                errors.push(FieldError::new("pattern", "invalid", message));
            }
        }
        Err(message) => errors.push(FieldError::new("itemType", "invalid", message)),
    }
    if let Some(options) = record.get("options").filter(|v| !v.is_null()) {
        match options.as_array() {
            Some(list) if !list.is_empty() && list.len() <= MAX_OPTIONS => {}
            _ => errors.push(FieldError::new(
                "options",
                "invalid",
                format!("1 to {MAX_OPTIONS} options"),
            )),
        }
    }
    errors
}

async fn tenant_id(tx: &Tx<'_, '_>) -> Result<Uuid, WriteError> {
    tx.tenant()
        .map(|t| t.as_uuid())
        .ok_or_else(|| WriteError::Internal("a definition write has a tenant".into()))
}

async fn set_row(tx: &mut Tx<'_, '_>, set: Uuid) -> Result<Option<(String, Uuid)>, WriteError> {
    let tenant = tenant_id(tx).await?;
    let query = sqlx::query_as::<_, (String, Uuid)>(
        "SELECT status, org_node_id FROM field_definition_set WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(set);
    match tx {
        Tx::Tenant(t) => query.fetch_optional(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_optional(t.conn()).await,
    }
    .map_err(failed("set read"))
}

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident, $what:expr) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
        .map_err(failed($what))?
    };
}

/// The checks of a draft → published write (R6): items, their validity, conditions that name keys
/// of the set, the field's filter keys. Each a `409` with a stable code or a `400`.
async fn publish_checks(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    set: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    let Some(id) = uuid_of(set, "id") else {
        return Ok(errors);
    };
    let tenant = tenant_id(tx).await?;
    let query = sqlx::query_scalar::<_, Value>(
        "SELECT to_jsonb(d) FROM field_definition d WHERE d.tenant_id = $1 AND d.set_id = $2 ORDER BY d.key",
    )
    .bind(tenant)
    .bind(id);
    let rows: Vec<Value> = run!(tx, query, fetch_all, "item read");
    if rows.is_empty() {
        return Err(WriteError::Conflict {
            code: defined::SET_EMPTY,
            detail: "A set with no item cannot be published".to_owned(),
            meta: Map::new(),
        });
    }
    let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
    let keys: BTreeSet<String> = rows
        .iter()
        .filter_map(|r| r.get("key").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let mut types = std::collections::BTreeMap::new();
    for row in &rows {
        let record = item_attributes(row);
        let key = text(&record, "key").unwrap_or_default().to_owned();
        errors.extend(item_problems(
            &catalog,
            &record,
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        ));
        for name in ["visibleWhen", "requiredWhen"] {
            let Some(condition) = record.get(name).filter(|v| !v.is_null()) else {
                continue;
            };
            match Condition::parse(condition) {
                Ok(parsed) => {
                    let mut used = BTreeSet::new();
                    parsed.keys(&mut used);
                    if let Some(missing) = used.into_iter().find(|k| !keys.contains(*k)) {
                        errors.push(FieldError::new(
                            name,
                            "reference",
                            format!("{key}: the condition names '{missing}', which the set does not define"),
                        ));
                    }
                }
                Err(message) => errors.push(FieldError::new(name, "invalid", format!("{key}: {message}"))),
            }
        }
        if let Some(t) = text(&record, "itemType") {
            types.insert(key, t.to_owned());
        }
    }
    // R34: an item of a declared filter key has the declared type.
    let Some(field) = uuid_of(set, "field") else {
        return Ok(errors);
    };
    let query =
        sqlx::query_scalar::<_, Option<Value>>("SELECT field_type_config FROM field WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(field);
    let config: Option<Option<Value>> = run!(tx, query, fetch_optional, "field read");
    if let Some(Some(config)) = config
        && let Ok(parsed) = defined::parse_config(Some(&config))
    {
        for (key, declared) in &parsed.filter_keys {
            if let Some(found) = types.get(key)
                && found != declared
            {
                return Err(WriteError::Conflict {
                    code: defined::KEY_TYPE_CONFLICT,
                    detail: format!("Key '{key}' is declared {declared} on the field, the set has {found}"),
                    meta: Map::from_iter([("key".to_owned(), json!(key))]),
                });
            }
        }
    }
    Ok(errors)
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
            if context.collection.name() == SETS {
                validate_set(&context, tx, before, after).await
            } else {
                validate_item(&context, tx, before, after).await
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let fields: &[&str] = if collection.name() == SETS {
            &["status", "field", "selector", "effectiveFrom", "effectiveTo", "version"]
        } else {
            &["set"]
        };
        StoredRead::each(&Trigger::AnyUpdate, collection.name(), fields)
    }
}

async fn validate_set(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    let status = text(after, "status").unwrap_or("draft");
    match before {
        None => {
            if status != "draft" {
                errors.push(FieldError::new(
                    "status",
                    "invalid",
                    "A set is created as a draft and published by a write of its status",
                ));
            }
            let selector = after.get("selector").and_then(Value::as_object);
            if selector.is_some_and(|s| s.len() > defined::MAX_SELECT_KEYS || s.values().any(|v| !v.is_string())) {
                errors.push(FieldError::new(
                    "selector",
                    "invalid",
                    "A selector holds up to 4 keys with string values",
                ));
            }
            if let Some(field) = uuid_of(after, "field") {
                let tenant = tenant_id(tx).await?;
                let query = sqlx::query_scalar::<_, String>("SELECT type FROM field WHERE tenant_id = $1 AND id = $2")
                    .bind(tenant)
                    .bind(field);
                let found: Option<String> = run!(tx, query, fetch_optional, "field type read");
                let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                if !found
                    .as_deref()
                    .and_then(|t| catalog.resolve(t))
                    .is_some_and(core_catalogs::FieldTypeEntry::is_defined_values)
                {
                    errors.push(FieldError::new(
                        "field",
                        "reference",
                        "The field is not a DEFINED_VALUES field",
                    ));
                }
                let query = sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM field_definition_set WHERE tenant_id = $1 AND field_id = $2",
                )
                .bind(tenant)
                .bind(field);
                let max_sets = crate::defined_write::limit(
                    context.pipeline.settings(),
                    tx,
                    crate::defined_write::MAX_SETS_PER_FIELD,
                    MAX_SETS as u64,
                )
                .await as i64;
                if run!(tx, query, fetch_one, "set count") >= max_sets {
                    errors.push(FieldError::new(
                        "field",
                        "maxItems",
                        format!("A field holds at most {max_sets} sets"),
                    ));
                }
            }
        }
        Some(before) => {
            let was = text(before, "status").unwrap_or("draft");
            if was == "draft" {
                if status == "retired" {
                    errors.push(FieldError::new(
                        "status",
                        "invalid",
                        "A draft is published or deleted, not retired",
                    ));
                }
                if status == "published" {
                    errors.extend(publish_checks(context, tx, after).await?);
                }
            } else if let Err(touched) = sealed_change(before, after) {
                return Err(WriteError::Conflict {
                    code: SEALED,
                    detail: "A published set is sealed: only its end date and its retirement change".to_owned(),
                    meta: Map::from_iter([
                        ("collection".to_owned(), json!(SETS)),
                        ("fields".to_owned(), json!(touched)),
                    ]),
                });
            }
        }
    }
    let (from, to) = (text(after, "effectiveFrom"), text(after, "effectiveTo"));
    if let (Some(from), Some(to)) = (from, to)
        && to < from
    {
        errors.push(FieldError::new(
            "effectiveTo",
            "invalid",
            "effectiveTo is before effectiveFrom",
        ));
    }
    Ok(errors)
}

async fn validate_item(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let Some(set) = uuid_of(after, "set") else {
        return Ok(Vec::new());
    };
    let Some((status, _)) = set_row(tx, set).await? else {
        return Ok(vec![FieldError::new("set", "reference", "The set does not exist")]);
    };
    if status != "draft" {
        return Err(sealed(ITEMS, "The items of a published set are sealed"));
    }
    let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
    let mut errors = item_problems(&catalog, after, core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT);
    if before.is_none() {
        let tenant = tenant_id(tx).await?;
        let query =
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM field_definition WHERE tenant_id = $1 AND set_id = $2")
                .bind(tenant)
                .bind(set);
        let max_items = crate::defined_write::limit(
            context.pipeline.settings(),
            tx,
            crate::defined_write::MAX_ITEMS_PER_SET,
            MAX_ITEMS as u64,
        )
        .await as i64;
        if run!(tx, query, fetch_one, "item count") >= max_items {
            errors.push(FieldError::new(
                "set",
                "maxItems",
                format!("A set holds at most {max_items} items"),
            ));
        }
    }
    Ok(errors)
}

impl PreStoreHook for Rules {
    fn before_store<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if context.collection.name() == ITEMS {
                if before.is_none()
                    && let Some(set) = uuid_of(body, "set")
                    && let Some((_, node)) = set_row(tx, set).await?
                {
                    body.insert("orgNode".to_owned(), json!(node));
                }
                return Ok(Vec::new());
            }
            // The selector's hash is set on create; it never changes (R7).
            if before.is_none() {
                let selector = body
                    .get("selector")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                body.insert("selectorHash".to_owned(), json!(selector_hash(&selector)));
                body.entry("selector".to_owned()).or_insert_with(|| json!({}));
            }
            // R6: draft → published takes the next version of its (field, selector).
            let publishing =
                text(body, "status") == Some("published") && before.is_some_and(|b| text(b, "status") == Some("draft"));
            if publishing {
                let tenant = tenant_id(tx).await?;
                let stored = before.unwrap_or(body);
                let (Some(field), Some(hash)) = (uuid_of(stored, "field"), text(stored, "selectorHash")) else {
                    return Ok(Vec::new());
                };
                let query = sqlx::query_scalar::<_, Option<i32>>(
                    "SELECT max(version) FROM field_definition_set \
                     WHERE tenant_id = $1 AND field_id = $2 AND selector_hash = $3",
                )
                .bind(tenant)
                .bind(field)
                .bind(hash.to_owned());
                let highest: Option<i32> = run!(tx, query, fetch_one, "version read");
                body.insert(
                    "version".to_owned(),
                    json!(defined::next_version(highest.map(i64::from))),
                );
                body.insert("publishedAt".to_owned(), json!(jiff::Timestamp::now().to_string()));
                if let crate::Actor::User { user_id, .. } = context.actor {
                    body.insert("publishedBy".to_owned(), json!(user_id));
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let (trigger, field) = if collection.name() == SETS {
            (Trigger::AnyUpdate, "status")
        } else {
            (Trigger::Field("set".into()), "set")
        };
        vec![StoredRead::new(trigger, collection.name(), field)]
    }
}

impl DeleteGuard for Rules {
    /// R5, R16: a published or retired set, and the items of one, are never deleted (a record may
    /// pin the set; whatever pins it, its definition must keep saying what it said).
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if context.collection.name() == SETS {
                if text(record, "status").is_some_and(|s| s != "draft") {
                    // R16: a record that pins the set names itself; otherwise the seal.
                    if let (Some(set), Some(field)) = (uuid_of(record, "id"), uuid_of(record, "field")) {
                        let (collection, name, pinned) = pinning(tx, set, field).await?;
                        if !pinned.is_empty() {
                            return Err(in_use(
                                "The set is pinned by a record",
                                pinned
                                    .iter()
                                    .map(|id| json!({"type": collection, "key": id, "path": format!("/{name}/set")}))
                                    .collect(),
                            ));
                        }
                    }
                    return Err(sealed(SETS, "A published set is never deleted"));
                }
                return Ok(());
            }
            if let Some(set) = uuid_of(record, "set")
                && let Some((status, _)) = set_row(tx, set).await?
                && status != "draft"
            {
                return Err(sealed(ITEMS, "The items of a published set are sealed"));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let field = if collection.name() == SETS { "status" } else { "set" };
        vec![StoredRead::new(Trigger::Delete, collection.name(), field)]
    }
}

/// `409 IN_USE` with `meta.dependants` (R16, R41).
fn in_use(detail: &str, dependants: Vec<Value>) -> WriteError {
    let mut meta = Map::new();
    meta.insert("dependantCount".into(), json!(dependants.len()));
    meta.insert("dependants".into(), Value::Array(dependants));
    WriteError::Conflict {
        code: crate::guards::references::IN_USE,
        detail: detail.to_owned(),
        meta,
    }
}

/// The most dependants an `IN_USE` answer lists.
const DEPENDANTS: u64 = 50;

/// The records of the field's collection that pin `set`, by the field's expression index on
/// `(<f> ->> 'set')` (R16, R34): the collection, the field's name and up to [`DEPENDANTS`] ids.
async fn pinning(tx: &mut Tx<'_, '_>, set: Uuid, field: Uuid) -> Result<(String, String, Vec<String>), WriteError> {
    use sea_query::{Alias, Expr, ExprTrait as _, PostgresQueryBuilder, Query};
    use sea_query_sqlx::SqlxBinder as _;
    use sqlx::{Postgres, QueryBuilder, Row as _};
    let tenant = tenant_id(tx).await?;
    let query = sqlx::query_as::<_, (String, String, String, Option<String>)>(
        "SELECT c.name, f.name, coalesce(nullif(f.column_name, ''), f.name), c.id_prefix FROM field f \
         JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND f.id = $2",
    )
    .bind(tenant)
    .bind(field);
    let Some((collection, name, column, prefix)) = run!(tx, query, fetch_optional, "pinned field read") else {
        return Ok((String::new(), String::new(), Vec::new()));
    };
    let Tx::Tenant(t) = tx else {
        return Ok((collection, name, Vec::new()));
    };
    let table = t
        .user_table(&collection)
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    let mut select = Query::select();
    select
        .column(Alias::new("id"))
        .from(table.table_ref())
        .and_where(Expr::col(Alias::new("tenant_id")).eq(tenant))
        .and_where(Expr::cust(format!("((\"{}\") ->> 'set')", column.replace('"', ""))).eq(set.to_string()))
        .limit(DEPENDANTS);
    let (text, values) = select.build_sqlx(PostgresQueryBuilder);
    let rows = QueryBuilder::<Postgres>::with_arguments(text, values)
        .build()
        .fetch_all(t.conn())
        .await
        .map_err(failed("pinning records read"))?;
    let prefix = prefix.as_deref().and_then(kn_wire_id::Prefix::parse);
    let ids = rows
        .iter()
        .filter_map(|row| row.try_get::<Uuid, _>(0).ok())
        .map(|id| prefix.map_or_else(|| id.to_string(), |prefix| kn_wire_id::encode(prefix, id)))
        .collect();
    Ok((collection, name, ids))
}

/// The delete guard of a `DEFINED_VALUES` field (R41): a field any set serves cannot be deleted.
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
            if text(record, "fieldType") != Some("DEFINED_VALUES") {
                return Ok(());
            }
            let Some(field) = uuid_of(record, "id") else {
                return Ok(());
            };
            let tenant = tenant_id(tx).await?;
            let query = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM field_definition_set WHERE tenant_id = $1 AND field_id = $2 LIMIT 50",
            )
            .bind(tenant)
            .bind(field);
            let sets: Vec<Uuid> = run!(tx, query, fetch_all, "sets of a field read");
            if sets.is_empty() {
                return Ok(());
            }
            Err(in_use(
                "A defined-values field is used by definition sets",
                sets.iter()
                    .map(|id| json!({"type": SETS, "key": context.pipeline.wire_id(SETS, id), "path": "/field"}))
                    .collect(),
            ))
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Delete, collection.name(), "fieldType")]
    }
}

/// The field, selector and version a set names, for the audit of the set and of its items.
async fn set_identity(tx: &mut Tx<'_, '_>, set: Uuid) -> Result<(Value, Value, Value), WriteError> {
    let tenant = tenant_id(tx).await?;
    let query = sqlx::query_as::<_, (Uuid, Value, Option<i32>)>(
        "SELECT field_id, selector, version FROM field_definition_set WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(set);
    let row = match tx {
        Tx::Tenant(t) => query.fetch_optional(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_optional(t.conn()).await,
    }
    .map_err(failed("set identity read"))?;
    Ok(match row {
        Some((field, selector, version)) => (json!(field), selector, json!(version)),
        None => (Value::Null, json!({}), Value::Null),
    })
}

async fn audit_event(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    name: &str,
    target: (&str, &Record),
    details: Value,
) -> Result<PendingReceipt, WriteError> {
    let queue = crate::audit::queue(context)?;
    let id = text(target.1, "id").unwrap_or_default().to_owned();
    let event = crate::audit::builder(name, context.actor, context.correlation_id, context.client)
        .target(Some(kn_audit::Target::new(target.0, id, None)))
        .details(&details)
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await
}

/// The details of an item's event: its set's field, selector and version, the set and the key.
async fn item_details(tx: &mut Tx<'_, '_>, item: &Record) -> Result<Value, WriteError> {
    let set = uuid_of(item, "set");
    let (field, selector, version) = match set {
        Some(set) => set_identity(tx, set).await?,
        None => (Value::Null, json!({}), Value::Null),
    };
    Ok(json!({
        "field": field,
        "selector": selector,
        "version": version,
        "set": set,
        "key": text(item, "key").unwrap_or_default(),
    }))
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
            if context.collection.name() == ITEMS {
                let name = if previous.is_none() {
                    events::ITEM_CREATED
                } else {
                    events::ITEM_UPDATED
                };
                let details = item_details(tx, stored).await?;
                return Ok(vec![
                    audit_event(&context, tx, name, ("field-definition", stored), details).await?,
                ]);
            }
            let status = text(stored, "status");
            let name = match previous {
                None => events::SET_CREATED,
                Some(p) if text(p, "status") != status && status == Some("published") => events::SET_PUBLISHED,
                Some(p) if text(p, "status") != status && status == Some("retired") => events::SET_RETIRED,
                Some(_) => return Ok(Vec::new()),
            };
            let details = json!({
                "field": text(stored, "field"),
                "selector": stored.get("selector").cloned().unwrap_or_else(|| json!({})),
                "version": stored.get("version").cloned().filter(|v| !v.is_null()),
            });
            Ok(vec![
                audit_event(&context, tx, name, ("field-definition-set", stored), details).await?,
            ])
        }
        .boxed()
    }
}

impl DeleteGuard for Audit {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let details = item_details(tx, record).await?;
            Ok(vec![
                audit_event(
                    &context,
                    tx,
                    events::ITEM_DELETED,
                    ("field-definition", record),
                    details,
                )
                .await?,
            ])
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(v: Value) -> Record {
        v.as_object().unwrap().clone().into_iter().collect()
    }

    /// R5: a published set changes only its end date (once, not before its start) and its
    /// retirement.
    #[test]
    fn published_sets_are_sealed_except_end_and_retire() {
        let before = record(
            json!({"status": "published", "effectiveFrom": "2026-01-01", "effectiveTo": null, "selector": {"c": "DE"}, "version": 1}),
        );
        let mut after = before.clone();
        after.insert("effectiveTo".into(), json!("2026-12-31"));
        assert!(sealed_change(&before, &after).is_ok());
        after.insert("effectiveTo".into(), json!("2025-12-31"));
        assert_eq!(sealed_change(&before, &after), Err(vec!["effectiveTo".to_owned()]));
        let mut retire = before.clone();
        retire.insert("status".into(), json!("retired"));
        assert!(sealed_change(&before, &retire).is_ok());
        let mut back = retire.clone();
        back.insert("status".into(), json!("published"));
        assert_eq!(sealed_change(&retire, &back), Err(vec!["status".to_owned()]));
        let mut moved = before.clone();
        moved.insert("effectiveFrom".into(), json!("2026-02-01"));
        moved.insert("selector".into(), json!({"c": "FR"}));
        assert_eq!(
            sealed_change(&before, &moved),
            Err(vec!["selector".to_owned(), "effectiveFrom".to_owned()])
        );
        let mut again = after.clone();
        again.insert("effectiveTo".into(), json!("2027-01-31"));
        let done = record(
            json!({"status": "published", "effectiveFrom": "2026-01-01", "effectiveTo": "2026-12-31", "selector": {"c": "DE"}, "version": 1}),
        );
        assert_eq!(
            sealed_change(&done, &again.clone()).err().map(|v| v.len()),
            Some(1),
            "an end date is set once"
        );
    }

    #[test]
    fn selector_hash_is_stable_and_order_free() {
        let a = json!({"country": "DE", "state": "BY"});
        let b = json!({"state": "BY", "country": "DE"});
        assert_eq!(
            selector_hash(a.as_object().unwrap()),
            selector_hash(b.as_object().unwrap())
        );
        assert_ne!(selector_hash(a.as_object().unwrap()), selector_hash(&Map::new()));
        assert_eq!(selector_hash(&Map::new()), "a8c7f832281a39c5");
    }

    #[test]
    fn items_map_their_columns() {
        let row = json!({"key": "tax", "type": "STRING", "min_length": 3, "visible_when": null, "item_order": 1});
        let record = item_attributes(&row);
        assert_eq!(record["itemType"], "STRING");
        assert_eq!(record["minLength"], 3);
        assert_eq!(record["order"], 1);
    }
}
