//! The package loader (spec p1/03 → Loader contract): installs a package into one tenant, applies
//! its platform content once per deployment, and the `migrate` step that does both for the core
//! package.
//!
//! [`Loader::install`] is the one install function: `migrate` calls it per tenant, tenant
//! provisioning (slice p1/06) and the converter (Phase 7) call it in the transaction that creates
//! the tenant.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed, emit_platform_config_changes};
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::registry::record_key;
use core_model::ui_routes::{UI_ROUTES, pattern_of};
use core_model::{Collection, Field, Package, PlatformResource, SystemCollectionRegistry};
use core_outbox::Emitter;
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, ExportGuardMode, ExportWriteTarget, PlatformTx, SchemaName, TenantId, TenantScope};
use kn_nats::EventContext;
use kn_outbox::{EventScope, Outbox, PendingReceipt};
use serde::Serialize;
use serde::ser::SerializeMap as _;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actor::Actor;
use crate::checks;
use crate::error::WriteError;
use crate::history::{self, ChangeType, CreatedVersion, NewVersion};
use crate::natural_key::natural_key;
use crate::pipeline::parents;
use crate::provenance::{Action, Ownership, content_hash, decide};
use crate::store::{self, Record, Tx, on_conn};

/// The `credential-types` catalog (spec p3/05 C1).
pub const CREDENTIAL_TYPES: &str = "credential-types";

/// The `migrate` step's name.
pub const STEP: &str = "load-core-metadata-package";

/// The built-in profile names no tenant row may hold (spec p2/25 → Built-in profiles).
const BUILT_IN_ONLY: [&str; 2] = ["Portal User", "Guest"];

/// The transaction label of a tenant install (and of every check and state write of the step).
const INSTALL: &str = "package-install";

/// The transaction label of platform content.
const PLATFORM_CONTENT: &str = "package-platform-content";

/// One report item (a `"kind": "item"` line): what the loader did with one row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// The tenant; absent for platform content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant: Option<Uuid>,
    /// The collection; absent for platform content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// The platform resource, for platform content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The row's natural key; empty (and left out) on a failure of a whole tenant or file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub natural_key: String,
    /// What happened.
    pub action: Action,
    /// Why, on `FAILED`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Item {
    fn tenant(tenant: TenantId, collection: &str, natural_key: impl Into<String>, action: Action) -> Self {
        Self {
            tenant: Some(tenant.as_uuid()),
            collection: Some(collection.to_owned()),
            resource: None,
            natural_key: natural_key.into(),
            action,
            error: None,
        }
    }

    fn platform(resource: &str, natural_key: impl Into<String>, action: Action) -> Self {
        Self {
            tenant: None,
            collection: None,
            resource: Some(resource.to_owned()),
            natural_key: natural_key.into(),
            action,
            error: None,
        }
    }

    fn failed(mut self, error: impl fmt::Display) -> Self {
        self.action = Action::Failed;
        self.error = Some(error.to_string());
        self
    }
}

/// Tenant outcomes of one run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TenantCounts {
    /// Installed.
    pub installed: usize,
    /// Skipped: their `package_install` hash was current.
    pub skipped: usize,
    /// Failed and rolled back.
    pub failed: usize,
}

/// The report of one run: the item lines and the summary line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Every item other than `KEEP`, in order.
    pub items: Vec<Item>,
    /// Tenant outcomes.
    pub tenants: TenantCounts,
}

/// `actions` of the summary line: every counted action, zeros included, in report order.
struct Actions<'a>(&'a [Item]);

impl Serialize for Actions<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(Action::COUNTED.len()))?;
        for action in Action::COUNTED {
            map.serialize_entry(action.as_str(), &self.0.iter().filter(|i| i.action == action).count())?;
        }
        map.end()
    }
}

impl Report {
    /// The report as JSON lines (Report format): one per item, then the summary.
    pub fn lines(&self) -> Vec<String> {
        self.lines_of(STEP)
    }

    /// [`Report::lines`] of the step named `step`.
    pub fn lines_of(&self, step: &str) -> Vec<String> {
        #[derive(Serialize)]
        struct Line<'a> {
            kind: &'static str,
            step: &'a str,
            #[serde(flatten)]
            item: &'a Item,
        }
        #[derive(Serialize)]
        struct Summary<'a> {
            kind: &'static str,
            step: &'a str,
            actions: Actions<'a>,
            tenants: TenantCounts,
        }
        let mut lines: Vec<String> = self
            .items
            .iter()
            .map(|item| {
                serde_json::to_string(&Line {
                    kind: "item",
                    step,
                    item,
                })
                .unwrap_or_default()
            })
            .collect();
        lines.push(
            serde_json::to_string(&Summary {
                kind: "summary",
                step,
                actions: Actions(&self.items),
                tenants: self.tenants,
            })
            .unwrap_or_default(),
        );
        lines
    }

    /// The `FAILED` items, as step failures.
    pub fn failures(&self) -> Failures {
        let mut failures = Failures::new();
        for item in self.items.iter().filter(|i| i.action == Action::Failed) {
            let place = match (&item.tenant, &item.collection, &item.resource) {
                (Some(tenant), Some(collection), _) => format!("tenant {tenant}: {collection}"),
                (Some(tenant), None, _) => format!("tenant {tenant}:"),
                (_, _, Some(resource)) => format!("platform {resource}"),
                _ => String::new(),
            };
            failures.push(format!(
                "{place} {}: {}",
                item.natural_key,
                item.error.as_deref().unwrap_or("failed")
            ));
        }
        failures
    }
}

/// A row the install changed, for its version and `ConfigChanged`.
struct Changed {
    collection: String,
    id: Uuid,
    before: Option<Record>,
    after: Record,
}

/// A `package_resource` row.
struct Provenance {
    id: Uuid,
    resource_id: Uuid,
    ownership: Ownership,
    content_hash: Option<String>,
}

/// A `package_platform_resource` row.
struct PlatformProvenance {
    id: Uuid,
    content_hash: String,
    current: bool,
}

fn now() -> Value {
    Value::String(jiff::Timestamp::now().to_string())
}

/// The value of `field` in its served form.
fn normalized(field: &Field, value: &Value) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    let coerced = field.coerce(value.clone());
    field.storage().normalize(&field.config(), &coerced)
}

/// Whether `field` is the declared tenant column (`users.tenantId`), which the transaction sets.
fn is_tenant_column(field: &Field) -> bool {
    field.column == "tenant_id"
}

/// A package record as the database will hold it: every non-audit field, from the record, its
/// default or `null`, in served form. Its hash is the content hash of the row once written.
pub(crate) fn desired(collection: &Collection, record: &Map<String, Value>) -> Record {
    collection
        .fields
        .iter()
        .filter(|f| !f.audit && !f.entry.computed && !is_tenant_column(f))
        .map(|f| {
            let value = record.get(f.name()).or(f.spec.default.as_ref()).unwrap_or(&Value::Null);
            (f.name().to_owned(), normalized(f, value))
        })
        .collect()
}

/// A package record's item form (spec p2/31 R23): what `desired` writes, in the form a config tree
/// holds, by key, nulls left out.
pub fn packaged_form(collection: &Collection, record: &Map<String, Value>) -> Map<String, Value> {
    desired(collection, record)
        .into_iter()
        .filter(|(name, value)| !value.is_null() && collection.field(name).is_some_and(crate::config::in_item_form))
        .collect()
}

/// The attributes of `desired` that differ from `row`.
fn differences(collection: &Collection, row: &Record, desired: &Record) -> Record {
    desired
        .iter()
        .filter(|(name, value)| {
            let value = collection
                .field(name)
                .map_or_else(|| (*value).clone(), |f| normalized(f, value));
            row.get(*name).unwrap_or(&Value::Null) != &value
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The `collection` row of `collection` (R21).
fn collection_row(collection: &Collection) -> Record {
    let spec = &collection.spec;
    let mut row = Record::new();
    row.insert("name".into(), json!(spec.name));
    row.insert("displayName".into(), json!(spec.display_name));
    row.insert("description".into(), json!(spec.description));
    row.insert("path".into(), json!(spec.path()));
    row.insert("active".into(), json!(true));
    row.insert("currentVersion".into(), json!(1));
    row.insert("systemCollection".into(), json!(true));
    // Kn-dev spec p9/03 R13, p9/05 R26, p9/06 R9: a packaged system collection is `root` unless
    // its package says `root-write` or `node`.
    row.insert("treeScope".into(), json!(collection.tree.scope.as_str()));
    row.insert("treeReads".into(), json!(collection.tree.served_reads()));
    row.insert("flowAccess".into(), json!(spec.flow_access.as_str()));
    // Kn-dev spec p8/14 R10.
    row.insert("icon".into(), json!(spec.icon));
    // Kn-dev spec p10/09 R9: a system collection's prefix is fixed in its package.
    row.insert("idPrefix".into(), json!(spec.id_prefix));
    // Kn-dev spec p10/15 R28.
    row.insert("deprecated".into(), json!(spec.deprecated));
    // Kn-dev spec p8/27 R10: a system collection is never in the New menu.
    row.insert("inNewMenu".into(), json!(false));
    row
}

/// The `field` row of `field`, at position `order` of the collection row `collection_id` (R21).
fn field_row(collection_id: Uuid, order: usize, field: &Field, ids: &BTreeMap<String, Uuid>) -> Record {
    let spec = &field.spec;
    let relationship = field.relationship();
    let mut constraints = spec
        .validation
        .as_ref()
        .and_then(|rules| serde_json::to_value(rules).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if let Some(values) = spec.enum_values.as_ref().filter(|v| !v.is_empty()) {
        constraints.insert("enumValues".into(), json!(values));
    }
    let mut row = Record::new();
    row.insert("collectionId".into(), json!(collection_id.to_string()));
    row.insert("name".into(), json!(spec.name));
    row.insert("displayName".into(), json!(spec.label()));
    row.insert("fieldType".into(), json!(spec.type_key));
    row.insert("picklist".into(), spec.picklist.clone().unwrap_or(Value::Null));
    row.insert("required".into(), json!(field.required));
    row.insert("uniqueConstraint".into(), json!(spec.unique));
    row.insert("indexed".into(), json!(spec.unique || relationship.is_some()));
    row.insert("defaultValue".into(), spec.default.clone().unwrap_or(Value::Null));
    row.insert(
        "constraints".into(),
        if constraints.is_empty() {
            Value::Null
        } else {
            Value::Object(constraints)
        },
    );
    row.insert(
        "fieldTypeConfig".into(),
        spec.type_config.clone().map_or(Value::Null, Value::Object),
    );
    row.insert("referenceTarget".into(), json!(field.target()));
    row.insert(
        "referenceCollectionId".into(),
        json!(field.target().and_then(|t| ids.get(t)).map(Uuid::to_string)),
    );
    row.insert("relationshipType".into(), json!(relationship.map(|r| r.as_str())));
    row.insert(
        "relationshipName".into(),
        json!(spec.reference.as_ref().and_then(|r| r.relationship_name.clone())),
    );
    row.insert(
        "inverseName".into(),
        json!(spec.reference.as_ref().and_then(|r| r.inverse_name.clone())),
    );
    row.insert(
        "cascadeDelete".into(),
        json!(relationship == Some(core_catalogs::Relationship::MasterDetail)),
    );
    row.insert("fieldOrder".into(), json!(order));
    row.insert("active".into(), json!(true));
    row.insert("description".into(), json!(spec.description));
    row.insert("columnName".into(), json!(field.column));
    row.insert("immutable".into(), json!(spec.immutable));
    row.insert("trackHistory".into(), json!(false));
    row.insert("systemMaintained".into(), json!(spec.system_maintained));
    row.insert("deprecated".into(), json!(spec.deprecated));
    // Kn-dev spec p9/01 C11: a system collection's hierarchical self lookup (`org-nodes.parent`)
    // is served as one, with spec p2/42's tree operators.
    row.insert("hierarchical".into(), json!(spec.hierarchical));
    row
}

/// System definitions keep their identity when an API name changes but its physical column
/// does not. Never adopt a column still claimed by another current field, or choose between
/// disagreeing name and column identities. The caller retains the row id/history/references.
fn definition_field<'r>(
    collection: &Collection,
    field: &Field,
    rows: &'r BTreeMap<String, Record>,
) -> Result<Option<&'r Record>, WriteError> {
    let named = rows.get(field.name());
    let mut columns = rows
        .values()
        .filter(|row| text(row, "columnName") == Some(field.column.as_str()));
    let column = columns.next();
    let conflict = || {
        WriteError::Internal(format!(
            "system field {}.{}: conflicting API-name/physical-column identity for {}",
            collection.name(),
            field.name(),
            field.column
        ))
    };
    if columns.next().is_some() {
        return Err(conflict());
    }
    if let Some(column) = column {
        let previous_name = text(column, "name").ok_or_else(conflict)?;
        if previous_name != field.name() && (named.is_some() || collection.field(previous_name).is_some()) {
            return Err(conflict());
        }
    }
    Ok(named.or(column))
}

fn id_of(record: &Record) -> Result<Uuid, WriteError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| WriteError::Internal("a row without an id".into()))
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

/// Spec p2/33 R23: `wanted`, enabled, matches the same URLs as an enabled row already stored.
fn collides_with_tenant_route<'a>(wanted: &Record, rows: impl IntoIterator<Item = &'a Record>) -> bool {
    let on = |row: &Record| row.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let pattern = |row: &Record| text(row, "path").map(pattern_of);
    on(wanted) && pattern(wanted).is_some() && rows.into_iter().any(|row| on(row) && pattern(row) == pattern(wanted))
}

/// A new row of a tenant collection as a platform writes it: `values`, then the field defaults, a
/// UUIDv7 id and the audit values (actor `NULL`, C27).
fn new_row(collection: &Collection, values: Record) -> Record {
    let mut record = values;
    for field in collection.fields.iter().filter(|f| !f.audit && !is_tenant_column(f)) {
        if !record.contains_key(field.name())
            && let Some(default) = &field.spec.default
        {
            record.insert(field.name().to_owned(), normalized(field, default));
        }
    }
    record.insert("id".into(), json!(Uuid::now_v7().to_string()));
    if collection.field("createdAt").is_some() {
        let now = now();
        record.insert("createdAt".into(), now.clone());
        record.insert("updatedAt".into(), now);
        record.insert("createdBy".into(), Value::Null);
        record.insert("updatedBy".into(), Value::Null);
    }
    record
}

/// Creates `rows` ([`new_row`]) and gives each as a change, in order.
async fn create_all(tx: &mut Tx<'_, '_>, collection: &Collection, rows: &[Record]) -> Result<Vec<Changed>, WriteError> {
    store::insert_many(tx, collection, rows)
        .await?
        .into_iter()
        .map(|after| {
            Ok(Changed {
                collection: collection.name().to_owned(),
                id: id_of(&after)?,
                before: None,
                after,
            })
        })
        .collect()
}

/// Sets `changes` on row `id` as a platform write.
async fn update(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    changes: &Record,
) -> Result<Record, WriteError> {
    let mut changes = changes.clone();
    if collection.field("updatedAt").is_some() {
        changes.insert("updatedAt".into(), now());
        changes.insert("updatedBy".into(), Value::Null);
    }
    store::update(tx, collection, id, &changes)
        .await?
        .ok_or(WriteError::NotFound)
}

/// The natural keys and ids of the rows a record file references, in the tenant being installed
/// (spec p1/06 X1): a record file names a referenced record by its natural key, never its id.
#[derive(Debug, Default)]
struct KeyIndex {
    /// collection → natural key → id.
    by_key: BTreeMap<String, BTreeMap<String, Uuid>>,
    /// collection → id → natural key.
    by_id: BTreeMap<String, BTreeMap<Uuid, String>>,
}

impl KeyIndex {
    fn has(&self, collection: &str) -> bool {
        self.by_key.contains_key(collection)
    }

    /// Indexes every row of `collection` in the transaction's tenant.
    async fn add(&mut self, tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<(), WriteError> {
        let mut by_key = BTreeMap::new();
        let mut by_id = BTreeMap::new();
        for row in store::list(tx, collection).await? {
            let Some(key) = self.key_of(collection, &row) else {
                continue;
            };
            let id = id_of(&row)?;
            by_key.insert(key.clone(), id);
            by_id.insert(id, key);
        }
        self.by_key.insert(collection.name().to_owned(), by_key);
        self.by_id.insert(collection.name().to_owned(), by_id);
        Ok(())
    }

    /// The natural key of a stored row: each reference part as its target's natural key.
    fn key_of(&self, collection: &Collection, row: &Record) -> Option<String> {
        natural_key(collection, row, &mut |target, value| {
            let id = Uuid::parse_str(value.as_str()?).ok()?;
            self.by_id.get(target)?.get(&id).cloned()
        })
    }

    /// `record` with each reference value (a natural key) replaced by the id it names here.
    fn resolve(&self, collection: &Collection, record: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let mut resolved = record.clone();
        for field in collection.fields.iter().filter(|f| !is_tenant_column(f)) {
            let (Some(target), Some(Value::String(key))) = (field.target(), record.get(field.name())) else {
                continue;
            };
            let id = self.by_key.get(target).and_then(|keys| keys.get(key)).ok_or_else(|| {
                format!(
                    "{} names {key}, which this tenant has no {target} record of",
                    field.name()
                )
            })?;
            resolved.insert(field.name().to_owned(), json!(id.to_string()));
        }
        Ok(resolved)
    }
}

/// Installs packages and applies their platform content.
#[derive(Clone, Debug)]
pub struct Loader {
    registry: Arc<SystemCollectionRegistry>,
    emitter: Emitter,
}

/// Whether an install emits a `ConfigChanged` for each row it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowEvents {
    /// An existing tenant's: processes hold its rows.
    Each,
    /// A tenant created in the same transaction.
    None,
}

impl Loader {
    /// A loader of `registry`'s package, enqueueing through `emitter`.
    pub fn new(registry: Arc<SystemCollectionRegistry>, emitter: Emitter) -> Self {
        Self { registry, emitter }
    }

    fn kernel(&self, name: &str) -> Result<&Collection, WriteError> {
        self.registry
            .get(name)
            .ok_or_else(|| WriteError::Internal(format!("the kernel has no {name}")))
    }

    /// Installs the package into `tenant`, in `tx` (Loader contract steps 1 to 5). Returns the
    /// events to commit with `tx`; `items` gets every item but `KEEP`.
    pub async fn install(
        &self,
        tx: &mut PlatformTx<'_>,
        tenant: TenantId,
        items: &mut Vec<Item>,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        self.install_with(tx, tenant, items, RowEvents::Each).await
    }

    /// [`Loader::install`] into the tenant that `tx` itself creates (kn-dev spec
    /// ops/tenant-provisioning C1-C3): no `ConfigChanged` per row. Nothing can hold a copy of a row
    /// of a tenant no one has seen, and the create's `tenants` event and the one authorization
    /// revision event tell every process to load it.
    ///
    /// # Errors
    /// As [`Loader::install`], and for a tenant that already has a package.
    pub async fn install_into_new(
        &self,
        tx: &mut PlatformTx<'_>,
        tenant: TenantId,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let installed: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM package_install WHERE tenant_id = $1)")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await?;
        if installed {
            return Err(WriteError::Internal(
                "the tenant already has a package installed".into(),
            ));
        }
        self.install_with(tx, tenant, &mut Vec::new(), RowEvents::None).await
    }

    async fn install_with(
        &self,
        tx: &mut PlatformTx<'_>,
        tenant: TenantId,
        items: &mut Vec<Item>,
        row_events: RowEvents,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        // A package writes UI inputs: this fence comes before the metadata guard (spec p2/29 §8).
        if !tx.has_ui_input_guard() {
            tx.ui_input_shared().await?;
        }
        tx.security_metadata_exclusive(tenant).await?;
        // The built-in rows take these names: a tenant's own row of either name is the operator's
        // to rename (spec p2/25 → Built-in profiles), never silently adopted as a built-in.
        let taken: Option<String> = sqlx::query_scalar(
            "SELECT name FROM profile WHERE tenant_id = $1 AND name = ANY($2) AND is_system IS NOT TRUE \
             ORDER BY name LIMIT 1",
        )
        .bind(tenant.as_uuid())
        .bind(BUILT_IN_ONLY.map(str::to_owned).to_vec())
        .fetch_optional(tx.conn())
        .await?;
        if let Some(name) = taken {
            return Err(WriteError::Conflict {
                code: "BUILT_IN_PROFILE_NAME_TAKEN",
                detail: format!("A tenant profile is named '{name}', the name of a built-in profile"),
                meta: serde_json::Map::new(),
            });
        }
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(0x6b6e_5f61_646d_696e_i64)
            .execute(tx.conn())
            .await?;
        let had_admin:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=u.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))))").fetch_one(tx.conn()).await?;
        let mut changed = Vec::new();
        let definitions;
        let first = items.len();
        {
            let mut t = Tx::PlatformFor(tx, tenant);
            definitions = self.definitions(&mut t, tenant, items, &mut changed).await?;
            self.records(&mut t, tenant, items, &mut changed).await?;
            // Kn-dev spec p5/02 C3, p5/06: the lockout guard, once, when the install wrote a type
            // it reads (provisioning's seed, or a package update of one).
            let written: Vec<&str> = items[first..]
                .iter()
                .filter(|item| item.action != Action::Keep)
                .filter_map(|item| item.collection.as_deref())
                .collect();
            crate::auth_methods::guard(&mut t, written).await?;
        }
        if had_admin {
            let remains:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin g JOIN tenant t ON t.id=g.grantee_tenant_id JOIN platform_user u ON u.tenant_id=g.grantee_tenant_id AND u.id=g.grantee_user_id JOIN profile p ON p.tenant_id=u.tenant_id AND p.id=u.profile_id WHERE g.revoked_at IS NULL AND t.status='ACTIVE' AND u.status='ACTIVE' AND u.user_type='INTERNAL' AND EXISTS(SELECT 1 FROM profile_system_permission s WHERE s.tenant_id=u.tenant_id AND s.profile_id=p.id AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS'))))").fetch_one(tx.conn()).await?;
            if !remains {
                return Err(WriteError::Conflict {
                    code: "LAST_PLATFORM_ADMIN",
                    detail: "This would leave no platform admin".into(),
                    meta: serde_json::Map::new(),
                });
            }
        }
        let pending = self.publish(tx, tenant, &definitions, changed, row_events).await?;
        for original in self.registry.content_packages() {
            // Core's install row tracks the whole graph, while module rows retain their own hash.
            let package = if original.key() == self.registry.package().key() {
                self.registry.package()
            } else {
                original
            };
            sqlx::query(
            "INSERT INTO package_install (id, tenant_id, package_key, version, package_hash, installed_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, now(), now()) \
             ON CONFLICT (tenant_id, package_key) DO UPDATE \
             SET version = EXCLUDED.version, package_hash = EXCLUDED.package_hash, installed_at = now(), \
                 updated_at = now()",
        )
        .bind(Uuid::now_v7())
        .bind(tenant.as_uuid())
        .bind(package.key())
        .bind(&package.version)
        .bind(&package.hash)
        .execute(tx.conn())
        .await?;
        }
        Ok(pending)
    }

    /// Step 1 and 2: the tenant's definition rows of every system collection, and orphans. Returns
    /// each system collection's definition row id. New rows are written last, together (kn-dev spec
    /// ops/tenant-provisioning B2).
    async fn definitions(
        &self,
        tx: &mut Tx<'_, '_>,
        tenant: TenantId,
        items: &mut Vec<Item>,
        changed: &mut Vec<Changed>,
    ) -> Result<BTreeMap<String, Uuid>, WriteError> {
        let collections = self.kernel(COLLECTIONS)?;
        let fields = self.kernel(FIELDS)?;
        let rows: BTreeMap<String, Record> = store::list(tx, collections)
            .await?
            .into_iter()
            .filter_map(|row| Some((text(&row, "name")?.to_owned(), row)))
            .collect();
        let mut ids = BTreeMap::new();
        let mut created = Vec::new();
        for collection in self.registry.collections() {
            let wanted = collection_row(collection);
            let name = collection.name();
            match rows.get(name) {
                None => {
                    let row = new_row(collections, wanted);
                    ids.insert(name.to_owned(), id_of(&row)?);
                    items.push(Item::tenant(tenant, COLLECTIONS, name, Action::Create));
                    created.push(row);
                }
                Some(row) => {
                    let id = id_of(row)?;
                    ids.insert(name.to_owned(), id);
                    let diff = differences(collections, row, &wanted);
                    if !diff.is_empty() {
                        let after = update(tx, collections, id, &diff).await?;
                        items.push(Item::tenant(tenant, COLLECTIONS, name, Action::Update));
                        changed.push(Changed {
                            collection: COLLECTIONS.into(),
                            id,
                            before: Some(row.clone()),
                            after,
                        });
                    }
                }
            }
        }
        // Step 2: a system row whose collection is neither the kernel's nor the package's.
        for (name, row) in &rows {
            let system = row.get("systemCollection").and_then(Value::as_bool) == Some(true);
            if !system || self.registry.get(name).is_some() {
                continue;
            }
            items.push(Item::tenant(tenant, COLLECTIONS, name.clone(), Action::Orphaned));
            if row.get("active").and_then(Value::as_bool) != Some(false) {
                let id = id_of(row)?;
                let after = update(
                    tx,
                    collections,
                    id,
                    &Record::from_iter([("active".into(), json!(false))]),
                )
                .await?;
                changed.push(Changed {
                    collection: COLLECTIONS.into(),
                    id,
                    before: Some(row.clone()),
                    after,
                });
            }
        }
        changed.append(&mut create_all(tx, collections, &created).await?);
        // Field rows, once every collection row exists (reference_collection_id).
        let mut created = Vec::new();
        let mut by_collection: BTreeMap<String, BTreeMap<String, Record>> = BTreeMap::new();
        for row in store::list(tx, fields).await? {
            if let (Some(collection), Some(name)) = (text(&row, "collectionId"), text(&row, "name")) {
                by_collection
                    .entry(collection.to_owned())
                    .or_default()
                    .insert(name.to_owned(), row.clone());
            }
        }
        for collection in self.registry.collections() {
            let collection_id = ids[collection.name()];
            let rows = by_collection.remove(&collection_id.to_string()).unwrap_or_default();
            let mut matched = BTreeSet::new();
            for (order, field) in collection.fields.iter().enumerate() {
                let key = format!("{}.{}", collection.name(), field.name());
                let wanted = field_row(collection_id, order, field, &ids);
                match definition_field(collection, field, &rows)? {
                    None => {
                        created.push(new_row(fields, wanted));
                        items.push(Item::tenant(tenant, FIELDS, key, Action::Create));
                    }
                    Some(row) => {
                        let id = id_of(row)?;
                        if !matched.insert(id) {
                            return Err(WriteError::Internal(format!(
                                "system field {key}: more than one definition claims the same stored field"
                            )));
                        }
                        let diff = differences(fields, row, &wanted);
                        if !diff.is_empty() {
                            let id = id_of(row)?;
                            let after = update(tx, fields, id, &diff).await?;
                            items.push(Item::tenant(tenant, FIELDS, key, Action::Update));
                            changed.push(Changed {
                                collection: FIELDS.into(),
                                id,
                                before: Some(row.clone()),
                                after,
                            });
                        }
                    }
                }
            }
            for (name, row) in &rows {
                if matched.contains(&id_of(row)?) || row.get("active").and_then(Value::as_bool) == Some(false) {
                    continue;
                }
                let id = id_of(row)?;
                let after = update(tx, fields, id, &Record::from_iter([("active".into(), json!(false))])).await?;
                items.push(Item::tenant(
                    tenant,
                    FIELDS,
                    format!("{}.{name}", collection.name()),
                    Action::Deactivate,
                ));
                changed.push(Changed {
                    collection: FIELDS.into(),
                    id,
                    before: Some(row.clone()),
                    after,
                });
            }
        }
        changed.append(&mut create_all(tx, fields, &created).await?);
        Ok(ids)
    }

    /// Step 3: each record file, by the provenance rule. A file's new rows and its new provenance
    /// are written after its updates, together (kn-dev spec ops/tenant-provisioning B2).
    async fn records(
        &self,
        tx: &mut Tx<'_, '_>,
        tenant: TenantId,
        items: &mut Vec<Item>,
        changed: &mut Vec<Changed>,
    ) -> Result<(), WriteError> {
        let mut keys = KeyIndex::default();
        for ordered in self.registry.record_files() {
            for package in self.registry.content_packages() {
                let Some(file) = package.records_of(&ordered.collection) else {
                    continue;
                };
                let collection = self.kernel_or_package(&file.collection)?;
                let name = collection.name();
                for target in collection
                    .fields
                    .iter()
                    .filter(|f| !is_tenant_column(f))
                    .filter_map(Field::target)
                {
                    if target != name && !keys.has(target) {
                        let target = self.kernel_or_package(target)?;
                        keys.add(tx, target).await?;
                    }
                }
                let mut provenance = load_provenance(tx, tenant, package.key(), name).await?;
                let rows: BTreeMap<String, Record> = store::list_held(tx, collection)
                    .await?
                    .into_iter()
                    .filter_map(|row| Some((keys.key_of(collection, &row)?, row)))
                    .collect();
                // The rows to create, each with its natural key and, when it is not the created
                // row's own, the hash to record.
                let mut created: Vec<Record> = Vec::new();
                let mut created_keys: Vec<(String, Option<String>)> = Vec::new();
                let mut recorded_now: Vec<NewProvenance> = Vec::new();
                // Kn-dev spec ops/tenant-provisioning A8: the copies of shared package rows someone
                // edited, and those to remove.
                let shared = collection.shares_package_rows();
                let edited = if shared {
                    crate::shared_rows::edited(tx, tenant, package.key(), collection).await?
                } else {
                    BTreeSet::new()
                };
                let mut unedited: Vec<(String, Uuid)> = Vec::new();
                for record in &file.records {
                    let key = record_key(collection, record).ok_or_else(|| {
                        WriteError::Internal(format!("records/{name}.json: a record without a natural key"))
                    })?;
                    let Ok(resolved) = keys.resolve(collection, record) else {
                        // The tenant deleted the record this one hangs on (a cascade took this row
                        // too): kept deleted, like a row the tenant deleted itself (C20).
                        provenance.remove(&key);
                        items.push(Item::tenant(tenant, name, key, Action::KeepDeleted));
                        continue;
                    };
                    let wanted = desired(collection, &resolved);
                    let wanted_hash = content_hash(collection, &wanted);
                    let own = provenance.remove(&key);
                    let row = match &own {
                        Some(p) => store::find(tx, collection, p.resource_id, true).await?,
                        None => rows.get(&key).cloned(),
                    };
                    let current_hash = row.as_ref().map(|r| content_hash(collection, r));
                    // A hash recorded under R28's previous rule is re-recorded while it still
                    // matches the row (kn-dev spec p3/04 B13).
                    let mut recorded = own.as_ref().and_then(|p| p.content_hash.as_deref());
                    if let (Some(p), Some(r), Some(current)) = (&own, &row, &current_hash)
                        && crate::provenance::recorded_by_legacy_rule(collection, r, recorded)
                    {
                        let query = sqlx::query(
                            "UPDATE package_resource SET content_hash = $3, updated_at = now() \
                             WHERE tenant_id = $1 AND id = $2",
                        )
                        .bind(tenant.as_uuid())
                        .bind(p.id)
                        .bind(current);
                        on_conn!(tx, |conn| query.execute(conn).await)?;
                        recorded = Some(current);
                    }
                    let action = decide(
                        row.is_some(),
                        own.as_ref().map(|p| (p.ownership, recorded)),
                        current_hash.as_deref(),
                        &wanted_hash,
                    );
                    if shared
                        && matches!(action, Action::Keep | Action::Update)
                        && let Some(p) = &own
                        && p.ownership == Ownership::Created
                        && !edited.contains(&p.resource_id)
                    {
                        unedited.push((key, p.resource_id));
                        continue;
                    }
                    match (action, row) {
                        // Kn-dev spec ops/tenant-provisioning A3: the row stays in the package.
                        (Action::Create, _) if shared => continue,
                        (Action::Create, _) => {
                            let collides = name == UI_ROUTES && collides_with_tenant_route(&wanted, rows.values());
                            let mut values = wanted.clone();
                            if collides {
                                values.insert("enabled".into(), Value::Bool(false));
                                tracing::warn!(
                                    %tenant,
                                    route = %key,
                                    "a package route matches an enabled tenant route's URLs: installed disabled"
                                );
                            }
                            created.push(new_row(collection, values));
                            // A disabled row keeps the package's hash, so it reads as modified and
                            // an upgrade keeps it rather than enabling it over the tenant's URL.
                            created_keys.push((key.clone(), collides.then(|| wanted_hash.clone())));
                        }
                        (Action::Adopt, Some(row)) => {
                            recorded_now.push(NewProvenance {
                                natural_key: key.clone(),
                                resource_id: id_of(&row)?,
                                ownership: Ownership::Adopted,
                                content_hash: current_hash,
                            });
                        }
                        (Action::Update, Some(row)) => {
                            // Spec p3/05 C1: an installed credential type's binding set never
                            // changes, so a catalog update never orphans a sealed secret.
                            if name == CREDENTIAL_TYPES
                                && let Some(problem) = core_vault::types::binding_set_change(&row, &wanted)
                            {
                                return Err(WriteError::Internal(format!("records/{name}.json {key}: {problem}")));
                            }
                            let id = id_of(&row)?;
                            let after = update(tx, collection, id, &differences(collection, &row, &wanted)).await?;
                            let hash = content_hash(collection, &after);
                            if let Some(p) = &own {
                                let query = sqlx::query(
                                "UPDATE package_resource SET content_hash = $3, package_version = $4, updated_at = now() \
                                 WHERE tenant_id = $1 AND id = $2",
                            )
                            .bind(tenant.as_uuid())
                            .bind(p.id)
                            .bind(hash)
                            .bind(&package.version);
                                on_conn!(tx, |conn| query.execute(conn).await)?;
                            }
                            changed.push(Changed {
                                collection: name.to_owned(),
                                id,
                                before: Some(row),
                                after,
                            });
                        }
                        (Action::Keep, _) => continue,
                        (Action::KeepModified | Action::KeepDeleted, _) => {}
                        (other, _) => {
                            return Err(WriteError::Internal(format!(
                                "records/{name}.json {key}: unexpected action {}",
                                other.as_str()
                            )));
                        }
                    }
                    items.push(Item::tenant(tenant, name, key, action));
                }
                let created = create_all(tx, collection, &created).await?;
                for (row, (natural_key, hash)) in created.iter().zip(created_keys) {
                    recorded_now.push(NewProvenance {
                        natural_key,
                        resource_id: row.id,
                        ownership: Ownership::Created,
                        content_hash: Some(hash.unwrap_or_else(|| content_hash(collection, &row.after))),
                    });
                }
                changed.extend(created);
                record_provenance(tx, tenant, package, name, &recorded_now).await?;
                crate::shared_rows::drop_copies(tx, tenant, package.key(), collection, &unedited).await?;
                for key in provenance.into_keys() {
                    items.push(Item::tenant(tenant, name, key, Action::Orphaned));
                }
            }
        }
        Ok(())
    }

    fn kernel_or_package(&self, name: &str) -> Result<&Collection, WriteError> {
        self.registry
            .get(name)
            .ok_or_else(|| WriteError::Internal(format!("records of unknown collection {name}")))
    }

    /// Step 4: one version and one `ConfigChanged` per changed row of a config collection, as a
    /// platform write (`changed_by` `NULL`, `change_source` `SYSTEM`, `userId` `null`; C27).
    /// `definitions`: each collection's definition row id. Created rows' versions and every event
    /// are written together (kn-dev spec ops/tenant-provisioning B1–B4).
    async fn publish(
        &self,
        tx: &mut PlatformTx<'_>,
        tenant: TenantId,
        definitions: &BTreeMap<String, Uuid>,
        changed: Vec<Changed>,
        row_events: RowEvents,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let actor = Actor::PACKAGE_INSTALL;
        let context = EventContext {
            correlation_id: None,
            user_id: actor.stamp(tenant),
            org_node: None,
        };
        let definition = |name: &str| {
            definitions
                .get(name)
                .copied()
                .ok_or_else(|| WriteError::Internal(format!("history: collection {name} has no definition row")))
        };
        let mut created: BTreeMap<&str, Vec<CreatedVersion<'_>>> = BTreeMap::new();
        let mut events = Vec::new();
        for change in &changed {
            let collection = self.kernel_or_package(&change.collection)?;
            if !history::tracked(collection) {
                continue;
            }
            let (config_change, version, changed_fields) = match &change.before {
                None => {
                    created.entry(collection.name()).or_default().push(CreatedVersion {
                        record_id: change.id,
                        record: &change.after,
                        changed_fields: history::created_fields(collection, &change.after),
                    });
                    (ConfigChange::Created, 1, Vec::new())
                }
                Some(before) => {
                    let fields = history::changed_fields(collection, before, &change.after);
                    let version = history::write_version_of(
                        &mut Tx::PlatformFor(tx, tenant),
                        collection,
                        definition(collection.name())?,
                        NewVersion {
                            record_id: change.id,
                            change_type: ChangeType::Updated,
                            record: &change.after,
                            changed_fields: fields.clone(),
                            changed_by: actor.stamp(tenant),
                            source: actor.change_source(),
                            apply_id: None,
                            flow_run: None,
                        },
                    )
                    .await?;
                    (ConfigChange::Updated, version, fields)
                }
            };
            events.push(ConfigChanged {
                collection: collection.name().to_owned(),
                record_id: change.id,
                change: config_change,
                version: Some(version),
                changed_fields,
                parents: parents(collection, &change.after),
            });
        }
        for (name, versions) in &created {
            history::write_created_versions(
                &mut Tx::PlatformFor(tx, tenant),
                self.kernel_or_package(name)?,
                definition(name)?,
                versions,
                actor.stamp(tenant),
                actor.change_source(),
            )
            .await?;
        }
        // The revision advances once per transaction, for its first compiler input.
        let input = events
            .iter()
            .map(|event| event.collection.clone())
            .find(|name| core_events::authz::compiler_input(name));
        if row_events == RowEvents::None {
            events.clear();
        }
        let mut pending = emit_platform_config_changes(&self.emitter, tx, tenant, &context, events).await?;
        if let Some(input) = input {
            pending.extend(
                core_events::authz::changed_platform(&self.emitter, tx, tenant, &context, &input)
                    .await
                    .map_err(|e| WriteError::Internal(e.to_string()))?,
            );
        }
        Ok(pending)
    }

    /// The rows a lookup of `resource` names, by natural key, in `tx`.
    async fn lookup_targets(
        &self,
        tx: &mut PlatformTx<'_>,
        resource: &PlatformResource,
    ) -> Result<BTreeMap<String, BTreeMap<String, Value>>, WriteError> {
        let mut targets = BTreeMap::new();
        for lookup in &resource.lookups {
            let Some((target, collection)) = self.registry.platform_resource(&lookup.target) else {
                return Err(WriteError::Internal(format!(
                    "{}: lookup {} names {}, which is not a declared platform resource",
                    resource.name, lookup.field, lookup.target
                )));
            };
            let rows = store::list(&mut Tx::Platform(tx), collection).await?;
            let by_key: BTreeMap<String, Value> = rows
                .iter()
                .filter_map(|row| Some((target.natural_key_of(row)?, row.get("id")?.clone())))
                .collect();
            targets.insert(lookup.field.clone(), by_key);
        }
        Ok(targets)
    }

    /// Applies one platform file in `tx` (platform-content apply rule; with `seed`, the seed
    /// rule of kn-dev spec p2/06). Returns the events to commit; `items` gets every item but
    /// `KEEP`. A `FAILED` item means: roll `tx` back.
    #[allow(clippy::too_many_arguments)]
    async fn apply_resource(
        &self,
        tx: &mut PlatformTx<'_>,
        package: &Package,
        resource: &PlatformResource,
        collection: &Collection,
        records: &[Map<String, Value>],
        seed: bool,
        items: &mut Vec<Item>,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let name = resource.name.as_str();
        let rows: Vec<(String, String, Uuid, String, String)> = sqlx::query_as(
            "SELECT package_key, natural_key, id, content_hash, state FROM package_platform_resource \
             WHERE resource_type = $1",
        )
        .bind(name)
        .fetch_all(tx.conn())
        .await?;
        let mut own: BTreeMap<String, PlatformProvenance> = BTreeMap::new();
        let mut foreign = BTreeSet::new();
        for (package_key, natural_key, id, content_hash, state) in rows {
            if package_key == package.key() {
                own.insert(
                    natural_key,
                    PlatformProvenance {
                        id,
                        content_hash,
                        current: state == "CURRENT",
                    },
                );
            } else {
                foreign.insert(natural_key);
            }
        }
        // A lookup field holds the target's natural key in a file and its id in the table: a
        // row's natural key reads the id back as the key.
        let targets = self.lookup_targets(tx, resource).await?;
        let keyed = |row: &Record| -> Option<String> {
            let mut row = row.clone();
            for lookup in &resource.lookups {
                let id = row.get(&lookup.id_field).cloned().unwrap_or(Value::Null);
                if !id.is_null() {
                    let key = targets.get(&lookup.field)?.iter().find(|(_, v)| **v == id)?.0.clone();
                    row.insert(lookup.field.clone(), Value::String(key));
                }
            }
            resource.natural_key_of(&row)
        };
        let present: BTreeMap<String, Record> = store::list(&mut Tx::Platform(tx), collection)
            .await?
            .into_iter()
            .filter_map(|row| Some((keyed(&row)?, row)))
            .collect();
        let state = if seed { "SEEDED" } else { "CURRENT" };
        let context = EventContext::default();
        let mut pending = Vec::new();
        let mut seen = BTreeSet::new();
        'records: for record in records {
            let Some(key) = resource.natural_key_of(record) else {
                items.push(Item::platform(name, "", Action::Failed).failed("a record without a natural key"));
                continue;
            };
            seen.insert(key.clone());
            let mut record = record.clone();
            for lookup in &resource.lookups {
                let Some(named) = record.remove(&lookup.field) else {
                    continue;
                };
                let id = named.as_str().and_then(|k| targets.get(&lookup.field)?.get(k)).cloned();
                match id {
                    Some(id) => {
                        record.insert(lookup.id_field.clone(), id);
                    }
                    None if seed => {
                        // An operator may have deleted it (spec p2/06 → Seed content).
                        items.push(Item::platform(name, key, Action::Skipped));
                        continue 'records;
                    }
                    None => {
                        items.push(
                            Item::platform(name, key, Action::Failed)
                                .failed(format!("{} {named} names no {}", lookup.field, lookup.target)),
                        );
                        continue 'records;
                    }
                }
            }
            let mut wanted = desired(collection, &record);
            if let Some(field) = &resource.owner_field {
                wanted.insert(field.clone(), json!(core_model::platform::owner_of(package.key())));
            }
            let hash = content_hash(collection, &wanted);
            let (action, written) = match (present.get(&key), own.get(&key)) {
                // Seed content: once recorded, the operator owns it (updated or deleted alike).
                (_, Some(_)) if seed => (Action::Keep, None),
                (Some(row), None) if seed && !foreign.contains(&key) => {
                    // Already there (written through the API before the seed): recorded, kept.
                    (Action::Adopt, Some((None, row.clone(), false)))
                }
                (None, _) => {
                    let mut values = wanted.clone();
                    values.insert("id".into(), json!(Uuid::now_v7().to_string()));
                    let row = store::insert(&mut Tx::Platform(tx), collection, &values).await?;
                    (Action::Create, Some((None, row, true)))
                }
                (Some(_), Some(p)) if p.content_hash == hash => {
                    if !p.current {
                        sqlx::query(
                            "UPDATE package_platform_resource SET state = 'CURRENT', updated_at = now() WHERE id = $1",
                        )
                        .bind(p.id)
                        .execute(tx.conn())
                        .await?;
                    }
                    (Action::Keep, None)
                }
                (Some(row), Some(_)) => {
                    let id = id_of(row)?;
                    let after = store::update(
                        &mut Tx::Platform(tx),
                        collection,
                        id,
                        &differences(collection, row, &wanted),
                    )
                    .await?
                    .ok_or(WriteError::NotFound)?;
                    (Action::Update, Some((Some(row.clone()), after, true)))
                }
                (Some(_), None) => {
                    let owner = if foreign.contains(&key) {
                        "another package"
                    } else {
                        "no package"
                    };
                    items.push(Item::platform(name, key, Action::Failed).failed(format!(
                        "the row exists and {owner} owns it: a package never adopts platform content"
                    )));
                    continue;
                }
            };
            let Some((before, after, changed)) = written else {
                continue;
            };
            let id = id_of(&after)?;
            sqlx::query(
                "INSERT INTO package_platform_resource \
                     (id, package_key, resource_type, natural_key, resource_id, content_hash, package_version, state, \
                      updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now()) \
                 ON CONFLICT (package_key, resource_type, natural_key) DO UPDATE \
                 SET resource_id = EXCLUDED.resource_id, content_hash = EXCLUDED.content_hash, \
                     package_version = EXCLUDED.package_version, state = EXCLUDED.state, updated_at = now()",
            )
            .bind(Uuid::now_v7())
            .bind(package.key())
            .bind(name)
            .bind(&key)
            .bind(id)
            .bind(content_hash(collection, &after))
            .bind(&package.version)
            .bind(state)
            .execute(tx.conn())
            .await?;
            if changed {
                let (change, changed_fields) = match &before {
                    None => (ConfigChange::Created, Vec::new()),
                    Some(before) => (
                        ConfigChange::Updated,
                        collection
                            .fields
                            .iter()
                            .map(|f| f.name().to_owned())
                            .filter(|f| before.get(f) != after.get(f))
                            .collect(),
                    ),
                };
                let event = ConfigChanged {
                    collection: name.to_owned(),
                    record_id: id,
                    change,
                    version: None,
                    changed_fields,
                    parents: BTreeMap::new(),
                };
                pending.push(
                    emit_platform_config_changed(&self.emitter, tx, EventScope::Platform, &context, event).await?,
                );
            }
            items.push(Item::platform(name, key, action));
        }
        if seed {
            // Seed content is never orphaned: the operator owns it.
            return Ok(pending);
        }
        for (key, p) in &own {
            if seen.contains(key) || !p.current {
                continue;
            }
            sqlx::query("UPDATE package_platform_resource SET state = 'ORPHANED', updated_at = now() WHERE id = $1")
                .bind(p.id)
                .execute(tx.conn())
                .await?;
            items.push(Item::platform(name, key.clone(), Action::Orphaned));
        }
        Ok(pending)
    }

    /// Applies every platform file once, one `PlatformTx` per resource. A resource with a
    /// `FAILED` item is rolled back and reports only its `FAILED` items.
    pub async fn apply_platform_content(&self, db: &Db, items: &mut Vec<Item>) -> Result<(), WriteError> {
        self.apply_package_platform_content(db, self.registry.package(), items)
            .await
    }

    /// [`Loader::apply_platform_content`] of another package: a system module's package (spec
    /// p1/04 Q5), applied to the registry's declared platform
    /// resources with its own provenance (`package_key` = its id) and owner (`module:<id>`). Run
    /// [`crate::checks::platform_package_problems`] on it first. Any tenant content must already
    /// belong to the checked compiled registry graph and is installed separately by the tenant loader.
    pub async fn apply_package_platform_content(
        &self,
        db: &Db,
        package: &Package,
        items: &mut Vec<Item>,
    ) -> Result<(), WriteError> {
        for file in &package.platform {
            let Some((resource, collection)) = self.registry.platform_resource(&file.resource) else {
                items.push(
                    Item::platform(&file.resource, "", Action::Failed).failed("not a declared platform resource"),
                );
                continue;
            };
            let mut tx = db.begin_platform(PLATFORM_CONTENT).await?;
            tx.export_write_guards(Some(ExportGuardMode::RowExclusive), &[]).await?;
            // Setting definitions are the global UI input G (spec p2/29 annex §3).
            tx.ui_input_exclusive().await?;
            let mut resource_items = Vec::new();
            let result = self
                .apply_resource(
                    &mut tx,
                    package,
                    resource,
                    collection,
                    &file.records,
                    file.is_seed(),
                    &mut resource_items,
                )
                .await;
            match result {
                Ok(pending) if !resource_items.iter().any(|i| i.action == Action::Failed) => {
                    self.emitter
                        .outbox()
                        .commit_platform(tx, pending)
                        .await
                        .map_err(|e| WriteError::Internal(e.to_string()))?;
                    items.append(&mut resource_items);
                }
                Ok(_) => {
                    tx.rollback().await?;
                    items.extend(resource_items.into_iter().filter(|i| i.action == Action::Failed));
                }
                Err(error) => {
                    tx.rollback().await?;
                    items.push(Item::platform(&file.resource, "", Action::Failed).failed(error));
                }
            }
        }
        Ok(())
    }

    /// The whole `migrate` step (Loader contract): checks, platform content, every tenant whose
    /// install is not current (one `PlatformTx` each), then `package_state` when all succeeded.
    /// The report goes to `out`, line by line.
    pub async fn run(&self, db: &Db, out: &(dyn Fn(&str) + Send + Sync)) -> Result<Report, Failures> {
        let mut failures = Failures::new();
        for problem in checks::package_problems(&self.registry) {
            failures.push(problem);
        }
        {
            let mut tx = db.begin_platform(INSTALL).await?;
            for problem in checks::schema_problems(&mut tx, &self.registry)
                .await
                .map_err(|e| one(format!("check the schema: {e}")))?
            {
                failures.push(problem);
            }
            tx.rollback().await?;
        }
        if failures.iter().next().is_some() {
            return Err(failures);
        }

        crate::shared_rows::publish(db, &self.registry)
            .await
            .map_err(|e| one(format!("shared package rows: {e}")))?;
        let mut report = Report::default();
        self.apply_platform_content(db, &mut report.items)
            .await
            .map_err(|e| one(format!("platform content: {e}")))?;
        if report.items.iter().any(|i| i.action == Action::Failed) {
            return Err(emit(out, &report));
        }

        let package = self.registry.package();
        let (considered, pending): (i64, Vec<Uuid>) = {
            let mut tx = db.begin_platform(INSTALL).await?;
            let considered: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant WHERE status <> 'DECOMMISSIONED'")
                .fetch_one(tx.conn())
                .await
                .map_err(|e| one(format!("list tenants: {e}")))?;
            let pending: Vec<Uuid> = sqlx::query_scalar(
                "SELECT t.id FROM tenant t \
                 LEFT JOIN package_install p ON p.tenant_id = t.id AND p.package_key = $1 \
                 WHERE t.status <> 'DECOMMISSIONED' AND p.package_hash IS DISTINCT FROM $2 \
                 ORDER BY t.id",
            )
            .bind(package.key())
            .bind(&package.hash)
            .fetch_all(tx.conn())
            .await
            .map_err(|e| one(format!("list tenants: {e}")))?;
            tx.rollback().await?;
            (considered, pending)
        };
        report.tenants.skipped = usize::try_from(considered)
            .unwrap_or_default()
            .saturating_sub(pending.len());
        for id in pending {
            let tenant = TenantId::from_uuid(id).map_err(|e| one(format!("tenant {id}: {e}")))?;
            let mut items = Vec::new();
            match self.install_one(db, tenant, &mut items).await {
                Ok(()) => {
                    report.tenants.installed += 1;
                    report.items.append(&mut items);
                }
                Err(error) => {
                    tracing::error!(%tenant, %error, "core package install failed; the tenant is rolled back");
                    report.tenants.failed += 1;
                    report
                        .items
                        .extend(items.into_iter().filter(|i| i.action == Action::Failed));
                    report.items.push(Item {
                        tenant: Some(tenant.as_uuid()),
                        collection: None,
                        resource: None,
                        natural_key: String::new(),
                        action: Action::Failed,
                        error: Some(error.to_string()),
                    });
                }
            }
        }
        if report.tenants.failed == 0 {
            let mut tx = db.begin_platform(INSTALL).await?;
            tx.export_write_guards(Some(ExportGuardMode::RowExclusive), &[])
                .await
                .map_err(|e| one(format!("package_state: {e}")))?;
            sqlx::query(
                "INSERT INTO package_state (id, package_key, version, package_hash, installed_at, updated_at) \
                 VALUES ($1, $2, $3, $4, now(), now()) \
                 ON CONFLICT (package_key) DO UPDATE \
                 SET version = EXCLUDED.version, package_hash = EXCLUDED.package_hash, installed_at = now(), \
                     updated_at = now() \
                 WHERE package_state.package_hash IS DISTINCT FROM EXCLUDED.package_hash \
                    OR package_state.version IS DISTINCT FROM EXCLUDED.version",
            )
            .bind(Uuid::now_v7())
            .bind(package.key())
            .bind(&package.version)
            .bind(&package.hash)
            .execute(tx.conn())
            .await
            .map_err(|e| one(format!("package_state: {e}")))?;
            tx.commit().await?;
        }
        if report.items.iter().any(|i| i.action == Action::Failed) {
            return Err(emit(out, &report));
        }
        for line in report.lines() {
            out(&line);
        }
        Ok(report)
    }

    async fn install_one(&self, db: &Db, tenant: TenantId, items: &mut Vec<Item>) -> Result<(), WriteError> {
        let mut tx = db.begin_platform(INSTALL).await?;
        // `install` itself also serves provisioning, where the new tenant is invisible to any
        // export until this transaction commits; an existing tenant declares its guard here.
        let schema: String = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await?;
        let schema = SchemaName::parse(&schema).map_err(|e| WriteError::Internal(e.to_string()))?;
        let target = ExportWriteTarget::existing(TenantScope::new(tenant, schema), ExportGuardMode::RowExclusive);
        tx.export_write_guards(None, &[target]).await?;
        match self.install(&mut tx, tenant, items).await {
            Ok(pending) => {
                self.emitter
                    .outbox()
                    .commit_platform(tx, pending)
                    .await
                    .map_err(|e| WriteError::Internal(e.to_string()))?;
                Ok(())
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }
}

fn one(failure: String) -> Failures {
    let mut failures = Failures::new();
    failures.push(failure);
    failures
}

/// Prints the report, then gives its `FAILED` items as the step's failures.
fn emit(out: &(dyn Fn(&str) + Send + Sync), report: &Report) -> Failures {
    for line in report.lines() {
        out(&line);
    }
    report.failures()
}

/// This package's provenance rows of `collection` in `tenant`, by natural key.
async fn load_provenance(
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    package: &str,
    collection: &str,
) -> Result<BTreeMap<String, Provenance>, WriteError> {
    let query = sqlx::query_as::<_, (String, Uuid, Uuid, String, Option<String>)>(
        "SELECT natural_key, id, resource_id, ownership, content_hash FROM package_resource \
         WHERE tenant_id = $1 AND package_key = $2 AND resource_type = $3",
    )
    .bind(tenant.as_uuid())
    .bind(package)
    .bind(collection);
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    rows.into_iter()
        .map(|(natural_key, id, resource_id, ownership, content_hash)| {
            let ownership = Ownership::parse(&ownership)
                .ok_or_else(|| WriteError::Internal(format!("package_resource {id}: ownership {ownership}")))?;
            Ok((
                natural_key,
                Provenance {
                    id,
                    resource_id,
                    ownership,
                    content_hash,
                },
            ))
        })
        .collect()
}

/// A provenance row to record.
struct NewProvenance {
    natural_key: String,
    resource_id: Uuid,
    ownership: Ownership,
    content_hash: Option<String>,
}

/// The most provenance rows one statement writes.
const MAX_ROWS: usize = 1000;

/// Records `rows`, new provenance of `package`'s records of `collection`.
async fn record_provenance(
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    package: &core_model::Package,
    collection: &str,
    rows: &[NewProvenance],
) -> Result<(), WriteError> {
    for chunk in rows.chunks(MAX_ROWS) {
        let query = sqlx::query(
            "INSERT INTO package_resource (id, tenant_id, package_key, resource_type, natural_key, resource_id, \
                                           ownership, content_hash, package_version, updated_at) \
             SELECT p.id, $1, $2, $3, p.natural_key, p.resource_id, p.ownership, p.content_hash, $4, now() \
             FROM unnest($5::uuid[], $6::text[], $7::uuid[], $8::text[], $9::text[]) \
                  AS p(id, natural_key, resource_id, ownership, content_hash)",
        )
        .bind(tenant.as_uuid())
        .bind(package.key())
        .bind(collection)
        .bind(&package.version)
        .bind(chunk.iter().map(|_| Uuid::now_v7()).collect::<Vec<Uuid>>())
        .bind(chunk.iter().map(|p| p.natural_key.clone()).collect::<Vec<String>>())
        .bind(chunk.iter().map(|p| p.resource_id).collect::<Vec<Uuid>>())
        .bind(
            chunk
                .iter()
                .map(|p| p.ownership.as_str().to_owned())
                .collect::<Vec<String>>(),
        )
        .bind(
            chunk
                .iter()
                .map(|p| p.content_hash.clone())
                .collect::<Vec<Option<String>>>(),
        );
        on_conn!(tx, |conn| query.execute(conn).await)?;
    }
    Ok(())
}

/// The `migrate` step [`STEP`]: the core package's [`Loader::run`] on a new outbox, printing
/// the report through `out` (stdout in `kn-core migrate`; logs go to stderr).
pub fn step(registry: Arc<SystemCollectionRegistry>, out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(STEP, move |db| {
        let registry = registry.clone();
        let out = out.clone();
        Box::pin(async move {
            let outbox = Outbox::connect(db).await.map_err(|e| one(format!("outbox: {e}")))?;
            let loader = Loader::new(registry, Emitter::new(outbox, || None));
            loader.run(db, &*out).await.map(drop)
        })
    })
}

#[cfg(test)]
mod tests;
