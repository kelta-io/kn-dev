//! User collection definitions as storage reads them: the `collection` rows of a tenant with
//! `system_collection` not true, and their `field` rows, active or not (storage contract). Reads
//! run in the tenant's own [`TenantTx`] and name the tenant explicitly on top of RLS.
//!
//! The definition version (storage contract, item 10) is kept here too: [`bump_version`] adds 1
//! to `current_version` once per transaction, and [`mark_created`] makes the creating
//! transaction count as that one. `collection.definition_xact` holds the id of the last
//! transaction that counted; it is no field of `collections`, so the API never shows it.

use core_catalogs::ValidationRules;
use core_model::{CollectionSpec, FieldSpec, Kind, ReferenceSpec, Tenancy};
use kn_db::{DbError, TenantTx};
use serde_json::{Map, Value};
use sqlx::Row as _;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use crate::naming::is_system_column;

/// The attributes of a field row that only the validator and the write pipeline read (spec
/// p1/08: a user record write runs spec p1/03's pipeline on the definition).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldAttributes {
    /// `displayName`.
    pub display_name: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `defaultValue`.
    pub default: Option<Value>,
    /// `constraints`: the validation rules and `enumValues`.
    pub constraints: Option<Map<String, Value>>,
    /// `fieldTypeConfig`.
    pub type_config: Option<Map<String, Value>>,
    /// `immutable`.
    pub immutable: bool,
    /// `systemMaintained`.
    pub system_maintained: bool,
    /// `relationshipName`.
    pub relationship_name: Option<String>,
}

/// One field of a user collection.
#[derive(Clone, Debug, PartialEq)]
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
    /// The rest of the definition.
    pub attributes: FieldAttributes,
}

impl UserField {
    /// One of the four audit fields: its column is a system column of the template.
    pub fn is_audit(&self) -> bool {
        is_system_column(&self.column)
    }

    /// The field as a package-format definition (`constraints` split into `validation` and
    /// `enum`). An error names a stored attribute the format cannot hold.
    pub fn spec(&self) -> Result<FieldSpec, String> {
        let a = &self.attributes;
        let mut constraints = a.constraints.clone().unwrap_or_default();
        let enum_values = match constraints.remove("enumValues") {
            None | Some(Value::Null) => None,
            Some(values) => Some(
                serde_json::from_value::<Vec<String>>(values)
                    .map_err(|e| format!("field {}: enumValues: {e}", self.name))?,
            ),
        };
        let validation = if constraints.is_empty() {
            None
        } else {
            Some(
                serde_json::from_value::<ValidationRules>(Value::Object(constraints))
                    .map_err(|e| format!("field {}: constraints: {e}", self.name))?,
            )
        };
        Ok(FieldSpec {
            column: Some(self.column.clone()),
            display_name: a.display_name.clone(),
            description: a.description.clone(),
            required: Some(self.required),
            unique: self.unique,
            default: a.default.clone().filter(|v| !v.is_null()),
            enum_values,
            validation,
            reference: self.reference_target.as_ref().map(|target| ReferenceSpec {
                collection: target.clone(),
                relationship_name: a.relationship_name.clone(),
            }),
            immutable: a.immutable,
            server_only: false,
            system_maintained: a.system_maintained,
            type_config: a.type_config.clone(),
            ..FieldSpec::new(&self.name, &self.type_key)
        })
    }
}

/// One user collection and its fields, in field order.
#[derive(Clone, Debug, PartialEq)]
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
    /// `displayName`.
    pub display_name: Option<String>,
    /// The name of the field `displayFieldId` names (spec p1/07 C22), when it is a field of
    /// this collection.
    pub display_field: Option<String>,
}

impl UserCollection {
    /// The field named `name`.
    pub fn field(&self, name: &str) -> Option<&UserField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The collection as a package-format definition: its active fields but the four audit
    /// fields, which every collection has implicitly (spec p1/03 R2), as `data` (spec p1/07: no
    /// history, no `ConfigChanged`). Its table is its name, in the tenant's data schema.
    pub fn spec(&self) -> Result<CollectionSpec, String> {
        let fields = self
            .fields
            .iter()
            .filter(|f| f.active && !f.is_audit())
            .map(UserField::spec)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(CollectionSpec {
            name: self.name.clone(),
            display_name: self.display_name.clone().unwrap_or_else(|| self.name.clone()),
            description: None,
            table: self.name.clone(),
            read_only: false,
            tenancy: Tenancy::Tenant,
            kind: Kind::Data,
            display_field: self
                .display_field
                .clone()
                .filter(|name| fields.iter().any(|f| f.name == *name)),
            natural_key: None,
            natural_key_separator: None,
            immutable_fields: Vec::new(),
            owner: None,
            read_permission: None,
            write_permission: None,
            fields,
        })
    }
}

type CollectionRow = (Uuid, String, bool, i32, Option<String>, Option<Uuid>);

const COLLECTIONS: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, display_field_id \
     FROM collection WHERE tenant_id = $1 AND system_collection IS NOT TRUE ORDER BY name";

const COLLECTION: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, display_field_id \
     FROM collection WHERE tenant_id = $1 AND id = $2 AND system_collection IS NOT TRUE";

/// [`COLLECTION`] by name, `FOR SHARE`: a write that rebuilds a stale definition holds it, so no
/// definition change can commit under the write (spec p1/08 C21).
const COLLECTION_BY_NAME_FOR_SHARE: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, \
     display_field_id FROM collection WHERE tenant_id = $1 AND name = $2 AND system_collection IS NOT TRUE FOR SHARE";

/// [`COLLECTION`] by name, read in the caller's transaction (its snapshot, for a read).
const COLLECTION_BY_NAME: &str = "SELECT id, name, coalesce(active, true), current_version, display_name, \
     display_field_id FROM collection WHERE tenant_id = $1 AND name = $2 AND system_collection IS NOT TRUE";

/// The definition version of user collection `$2` (spec p1/07 Storage contract, item 10).
const VERSION: &str = "SELECT current_version FROM collection WHERE tenant_id = $1 AND id = $2";

/// The columns of a field row, in [`field`]'s order. Audit fields first (their order is 0–3),
/// then field order, then name.
macro_rules! field_select {
    ($from:literal) => {
        concat!(
            "SELECT f.id, f.collection_id, f.name, coalesce(f.column_name, ''), f.type, \
                coalesce(f.unique_constraint, false), coalesce(f.active, true), coalesce(f.required, false), \
                f.field_order, f.reference_target, f.display_name, f.description, f.default_value::text, \
                f.constraints::text, f.field_type_config::text, coalesce(f.immutable, false), \
                coalesce(f.system_maintained, false), f.relationship_name ",
            $from
        )
    };
}

const FIELDS: &str = field_select!(
    "FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND c.system_collection IS NOT TRUE \
     ORDER BY f.collection_id, f.field_order NULLS LAST, f.name"
);

const COLLECTION_FIELDS: &str = field_select!(
    "FROM field f WHERE f.tenant_id = $1 AND f.collection_id = $2 ORDER BY f.field_order NULLS LAST, f.name"
);

/// A JSON column read as text: `NULL`, or the object it holds.
fn object(text: Option<String>, name: &str) -> Result<Option<Map<String, Value>>, DbError> {
    match json(text, name)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(other) => Err(DbError::Database(sqlx::Error::Decode(
            format!("field.{name} holds {other}, not an object").into(),
        ))),
    }
}

fn json(text: Option<String>, name: &str) -> Result<Option<Value>, DbError> {
    text.map(|t| serde_json::from_str(&t))
        .transpose()
        .map_err(|e| DbError::Database(sqlx::Error::Decode(format!("field.{name}: {e}").into())))
}

fn field(row: &PgRow) -> Result<(Uuid, UserField), DbError> {
    let field = UserField {
        id: row.try_get(0)?,
        name: row.try_get(2)?,
        column: row.try_get(3)?,
        type_key: row.try_get(4)?,
        unique: row.try_get(5)?,
        active: row.try_get(6)?,
        required: row.try_get(7)?,
        order: row.try_get(8)?,
        reference_target: row.try_get(9)?,
        attributes: FieldAttributes {
            display_name: row.try_get(10)?,
            description: row.try_get(11)?,
            default: json(row.try_get(12)?, "default_value")?,
            constraints: object(row.try_get(13)?, "constraints")?,
            type_config: object(row.try_get(14)?, "field_type_config")?,
            immutable: row.try_get(15)?,
            system_maintained: row.try_get(16)?,
            relationship_name: row.try_get(17)?,
        },
    };
    Ok((row.try_get(1)?, field))
}

fn collection(row: CollectionRow, fields: Vec<UserField>) -> UserCollection {
    let (id, name, active, version, display_name, display_field_id) = row;
    let display_field = display_field_id.and_then(|d| fields.iter().find(|f| f.id == d).map(|f| f.name.clone()));
    UserCollection {
        id,
        name,
        active,
        version,
        fields,
        display_name,
        display_field,
    }
}

/// Every user collection of the transaction's tenant, by name.
pub async fn load_all(tx: &mut TenantTx<'_>) -> Result<Vec<UserCollection>, DbError> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<CollectionRow> = sqlx::query_as(COLLECTIONS).bind(tenant).fetch_all(tx.conn()).await?;
    let fields = sqlx::query(FIELDS).bind(tenant).fetch_all(tx.conn()).await?;
    let mut by_collection: std::collections::BTreeMap<Uuid, Vec<UserField>> = Default::default();
    for row in &fields {
        let (collection_id, field) = field(row)?;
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
    with_fields(tx, row).await.map(Some)
}

async fn with_fields(tx: &mut TenantTx<'_>, row: CollectionRow) -> Result<UserCollection, DbError> {
    let rows = sqlx::query(COLLECTION_FIELDS)
        .bind(tx.tenant().as_uuid())
        .bind(row.0)
        .fetch_all(tx.conn())
        .await?;
    let fields = rows
        .iter()
        .map(|r| field(r).map(|f| f.1))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(collection(row, fields))
}

/// The user collection named `name`, read in `tx` (spec p1/08 C21: a registry miss and a stale
/// definition read the database). `lock` reads the `collection` row `FOR SHARE`: a write that
/// holds it sees no definition change commit under it.
pub async fn load_by_name(tx: &mut TenantTx<'_>, name: &str, lock: bool) -> Result<Option<UserCollection>, DbError> {
    let sql = if lock {
        COLLECTION_BY_NAME_FOR_SHARE
    } else {
        COLLECTION_BY_NAME
    };
    let row: Option<CollectionRow> = sqlx::query_as(sql)
        .bind(tx.tenant().as_uuid())
        .bind(name)
        .fetch_optional(tx.conn())
        .await?;
    match row {
        Some(row) => with_fields(tx, row).await.map(Some),
        None => Ok(None),
    }
}

/// The definition version of user collection `id` in `tx`; `None` when it no longer exists
/// (spec p1/08 C21).
pub async fn version(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<i32>, DbError> {
    Ok(sqlx::query_scalar(VERSION)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?)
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
