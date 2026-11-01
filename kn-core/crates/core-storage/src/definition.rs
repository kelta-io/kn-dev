//! User collection definitions as storage reads them: the `collection` rows of a tenant with
//! `system_collection` not true, and their `field` rows, active or not (storage contract). Reads
//! run in the tenant's own [`TenantTx`] and name the tenant explicitly on top of RLS.
//!
//! The definition version (storage contract, item 10) is kept here too: [`bump_version`] adds 1
//! to `current_version` once per transaction, and [`mark_created`] makes the creating
//! transaction count as that one. `collection.definition_xact` holds the id of the last
//! transaction that counted; it is no field of `collections`, so the API never shows it.

use kn_db::{DbError, TenantTx};
use uuid::Uuid;

use crate::naming::is_system_column;

/// One field of a user collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserField {
    /// The `field` row.
    pub id: Uuid,
    /// The field name.
    pub name: String,
    /// `column_name`: set once on create (C6). An audit field's is its system column.
    pub column: String,
    /// The canonical field-type key.
    pub type_key: String,
    /// `uniqueConstraint`.
    pub unique: bool,
    /// Whether it is served (R22). An inactive field keeps its column.
    pub active: bool,
    /// `required`.
    pub required: bool,
    /// `fieldOrder`.
    pub order: Option<i32>,
    /// `referenceTarget`: the target collection's name.
    pub reference_target: Option<String>,
}

impl UserField {
    /// One of the four audit fields: its column is a system column of the template.
    pub fn is_audit(&self) -> bool {
        is_system_column(&self.column)
    }
}

/// One user collection and its fields, in field order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserCollection {
    /// The `collection` row.
    pub id: Uuid,
    /// The collection name: its table and its API segment.
    pub name: String,
    /// Whether it is served (R22). An inactive collection keeps its table.
    pub active: bool,
    /// `current_version` (storage contract, item 10).
    pub version: i32,
    /// The fields, audit fields first, then by `fieldOrder` and name.
    pub fields: Vec<UserField>,
}

impl UserCollection {
    /// The field named `name`.
    pub fn field(&self, name: &str) -> Option<&UserField> {
        self.fields.iter().find(|f| f.name == name)
    }
}

type CollectionRow = (Uuid, String, bool, i32);
type FieldRow = (
    Uuid,
    Uuid,
    String,
    String,
    String,
    bool,
    bool,
    bool,
    Option<i32>,
    Option<String>,
);

const COLLECTIONS: &str = "SELECT id, name, coalesce(active, true), current_version FROM collection \
     WHERE tenant_id = $1 AND system_collection IS NOT TRUE ORDER BY name";

const COLLECTION: &str = "SELECT id, name, coalesce(active, true), current_version FROM collection \
     WHERE tenant_id = $1 AND id = $2 AND system_collection IS NOT TRUE";

// Audit fields first (their order is 0–3), then field order, then name.
const FIELDS: &str = "SELECT f.id, f.collection_id, f.name, coalesce(f.column_name, ''), f.type, \
            coalesce(f.unique_constraint, false), coalesce(f.active, true), coalesce(f.required, false), \
            f.field_order, f.reference_target \
     FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND c.system_collection IS NOT TRUE \
     ORDER BY f.collection_id, f.field_order NULLS LAST, f.name";

const COLLECTION_FIELDS: &str = "SELECT f.id, f.collection_id, f.name, coalesce(f.column_name, ''), f.type, \
            coalesce(f.unique_constraint, false), coalesce(f.active, true), coalesce(f.required, false), \
            f.field_order, f.reference_target \
     FROM field f WHERE f.tenant_id = $1 AND f.collection_id = $2 \
     ORDER BY f.field_order NULLS LAST, f.name";

fn field(row: FieldRow) -> (Uuid, UserField) {
    let (id, collection_id, name, column, type_key, unique, active, required, order, reference_target) = row;
    (
        collection_id,
        UserField {
            id,
            name,
            column,
            type_key,
            unique,
            active,
            required,
            order,
            reference_target,
        },
    )
}

fn collection(row: CollectionRow, fields: Vec<UserField>) -> UserCollection {
    let (id, name, active, version) = row;
    UserCollection {
        id,
        name,
        active,
        version,
        fields,
    }
}

/// Every user collection of the transaction's tenant, by name.
pub async fn load_all(tx: &mut TenantTx<'_>) -> Result<Vec<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<CollectionRow> = sqlx::query_as(COLLECTIONS).bind(tenant).fetch_all(tx.conn()).await?;
    let fields: Vec<FieldRow> = sqlx::query_as(FIELDS).bind(tenant).fetch_all(tx.conn()).await?;
    let mut by_collection: std::collections::BTreeMap<Uuid, Vec<UserField>> = Default::default();
    for (collection_id, field) in fields.into_iter().map(field) {
        by_collection.entry(collection_id).or_default().push(field);
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let fields = by_collection.remove(&row.0).unwrap_or_default();
            collection(row, fields)
        })
        .collect())
}

/// The user collection `id` of the transaction's tenant; `None` when there is none (or it is a
/// system collection).
pub async fn load_one(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<CollectionRow> = sqlx::query_as(COLLECTION)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else { return Ok(None) };
    let fields: Vec<FieldRow> = sqlx::query_as(COLLECTION_FIELDS)
        .bind(tenant)
        .bind(id)
        .fetch_all(tx.conn())
        .await?;
    Ok(Some(collection(row, fields.into_iter().map(|r| field(r).1).collect())))
}

/// Adds 1 to collection `id`'s `current_version`, unless this transaction already did (or
/// created the collection). Writes no metadata version and no event, and never touches
/// `updated_at` (storage contract, item 10).
pub async fn bump_version(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE collection SET current_version = current_version + 1, definition_xact = pg_current_xact_id() \
         WHERE tenant_id = $1 AND id = $2 AND definition_xact IS DISTINCT FROM pg_current_xact_id()",
    )
    .bind(tx.tenant().as_uuid())
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Marks collection `id` as created by this transaction: the writes of its fields in the same
/// transaction leave `current_version` at 1.
pub async fn mark_created(tx: &mut TenantTx<'_>, id: Uuid) -> Result<(), DbError> {
    sqlx::query("UPDATE collection SET definition_xact = pg_current_xact_id() WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}
