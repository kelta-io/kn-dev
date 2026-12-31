//! Generic storage of a resolved collection's records: one implementation for every table,
//! driven by the definition (column names, storage types). Records are JSON objects keyed by
//! field name, with `id`; values are in their served form (`StorageType::normalize`).
//!
//! Every statement names the tenant explicitly (`tenant_id = $n`, or `id = $n` on the
//! self-scoped `tenant`), on top of RLS (spec p1/02 R7). Identifiers come only from checked
//! definitions (package check 1) and are quoted; values are always bound.
//!
//! A statement reads back the definition's columns only, never `*` (spec p1/08 C19): an
//! inactive field's or an orphan column is never read. Server-only values stay inside the write
//! (its hooks); the answer, the event payload and the history snapshot leave them out. An
//! encrypted field's column is in no [`Record`] (spec p2/21 C5): only [`insert_sealed`] and
//! [`update_sealed`] write it, and no statement here reads it.
//!
//! A user collection's table ([`Origin::User`]) is named through its tenant's
//! `TenantTx::user_table`, so it always carries the tenant's data schema (spec p1/07 C7).

use std::collections::{BTreeMap, HashMap};

use core_catalogs::StorageType;
use core_model::{Collection, Field, Origin, Tenancy};
use kn_db::{ExportGuardMode, PlatformTx, TenantId, TenantTx};
use serde_json::{Map, Value};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::error::WriteError;
use crate::validate::null_is_judged_by_schema;

/// A record: field name → served value, with `id`.
pub type Record = Map<String, Value>;

/// The transaction a write runs in.
#[derive(Debug)]
pub enum Tx<'a, 'db> {
    /// A request's tenant transaction.
    Tenant(&'a mut TenantTx<'db>),
    /// A platform transaction writing one tenant's rows (`migrate`, a package install).
    PlatformFor(&'a mut PlatformTx<'db>, TenantId),
    /// A platform transaction writing platform tables (platform content).
    Platform(&'a mut PlatformTx<'db>),
}

/// Runs `$body` with `$conn` bound to the transaction's executor.
macro_rules! on_conn {
    ($tx:expr, |$conn:ident| $body:expr) => {
        match $tx {
            Tx::Tenant(tx) => {
                let $conn = tx.conn();
                $body
            }
            Tx::PlatformFor(tx, _) | Tx::Platform(tx) => {
                let $conn = tx.conn();
                $body
            }
        }
    };
}
pub(crate) use on_conn;

impl<'db> Tx<'_, 'db> {
    /// The tenant whose rows this transaction writes; `None` for platform tables.
    pub fn tenant(&self) -> Option<TenantId> {
        match self {
            Tx::Tenant(tx) => Some(tx.tenant()),
            Tx::PlatformFor(_, tenant) => Some(*tenant),
            Tx::Platform(_) => None,
        }
    }

    /// Excludes an export of this write's target (spec p2/20 annex → Universal writer footprint),
    /// before any other lock. Row data of a user collection is never exported, so only metadata
    /// and security writes take it. A tenant transaction takes its own guard once, a platform one
    /// the catalog's; `PlatformFor` belongs to an owner that declared its footprint at its start.
    async fn export_guard(&mut self, collection: &Collection) -> Result<(), WriteError> {
        if collection.origin == Origin::User {
            return Ok(());
        }
        match self {
            Tx::Tenant(tx) if !tx.has_export_write_guard() => {
                tx.export_write_guard(ExportGuardMode::RowExclusive).await?;
            }
            Tx::Platform(tx) if !tx.has_export_catalog_guard() => {
                tx.export_write_guards(Some(ExportGuardMode::RowExclusive), &[]).await?;
            }
            _ => {}
        }
        Ok(())
    }

    /// The UI-input fence, shared; a no-op when this transaction holds it or has no tenant.
    async fn ui_input_shared(&mut self) -> Result<(), WriteError> {
        match self {
            Tx::Tenant(tx) if !tx.has_ui_input_guard() => tx.ui_input_shared().await?,
            Tx::PlatformFor(tx, _) if !tx.has_ui_input_guard() => tx.ui_input_shared().await?,
            _ => {}
        }
        Ok(())
    }

    /// Acquire the complete single-tenant metadata footprint before any security row lock.
    /// Platform maintenance spanning tenants must predeclare sorted guards before entering.
    pub async fn security_fence(&mut self, collection: &Collection) -> Result<(), WriteError> {
        // Every writer's order: export, UI input, metadata (spec p2/29 §8).
        self.export_guard(collection).await?;
        let collection = collection.name();
        let ui_input = matches!(
            collection,
            "ui-views"
                | "ui-slot-assignments"
                // Kn-dev spec p8/23 R11: a record action is a manifest input, under the same fence.
                | "ui-record-actions"
                | "components"
                | "ui-routes"
                | "ui-setup-categories"
                | "setting-values"
                // Spec p2/41 R27: a message write takes the tenant fence before its row locks.
                | "ui-messages"
        );
        if ui_input {
            self.ui_input_shared().await?;
        }
        if !ui_input
            && !core_events::authz::compiler_input(collection)
            // Kn-dev spec p5/02 C3: a sign-in method write takes the tenant's metadata fence before
            // its row locks, so two writes cannot each disable the other's last method.
            && !matches!(collection, "users" | "tenants" | "profile-field-permissions" | "auth-methods")
        {
            return Ok(());
        }
        let administrator_footprint = administrator_footprint(collection);
        match self {
            Tx::Tenant(tx) => {
                let t = tx.tenant();
                tx.security_metadata_exclusive(t).await?;
                if administrator_footprint {
                    sqlx::query("SELECT pg_advisory_xact_lock($1)")
                        .bind(0x6b6e_5f61_646d_696e_i64)
                        .execute(tx.conn())
                        .await?;
                }
            }
            Tx::PlatformFor(tx, t) => {
                tx.security_metadata_exclusive(*t).await?;
                if administrator_footprint {
                    sqlx::query("SELECT pg_advisory_xact_lock($1)")
                        .bind(0x6b6e_5f61_646d_696e_i64)
                        .execute(tx.conn())
                        .await?;
                }
            }
            Tx::Platform(_) => {
                return Err(WriteError::Internal(
                    "security write requires declared tenant footprint".into(),
                ));
            }
        }
        Ok(())
    }

    /// The same transaction, reborrowed.
    pub fn reborrow(&mut self) -> Tx<'_, 'db> {
        match self {
            Tx::Tenant(tx) => Tx::Tenant(tx),
            Tx::PlatformFor(tx, tenant) => Tx::PlatformFor(tx, *tenant),
            Tx::Platform(tx) => Tx::Platform(tx),
        }
    }
}

/// Whether a write of `collection` takes the platform-wide administrator lock: the one list of
/// that footprint, which an apply reads too (spec p2/31 R30).
pub fn administrator_footprint(collection: &str) -> bool {
    matches!(
        collection,
        "users" | "tenants" | "profiles" | "profile-system-permissions" | "permissions"
    ) || companion_writes(collection)
        .iter()
        .any(|written| administrator_footprint(written))
}

/// The collections the hooks of a write of `collection` write too, beyond what a plan's steps name:
/// a connected app's service principal (kn-dev spec p5/08). An apply declares them with its own.
pub fn companion_writes(collection: &str) -> &'static [&'static str] {
    match collection {
        "connected-apps" => &[
            "users",
            "profiles",
            "profile-system-permissions",
            "profile-object-permissions",
            "profile-field-permissions",
        ],
        _ => &[],
    }
}

/// `"name"`: identifiers are checked definitions, quoted anyway.
pub(crate) fn quote(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

/// `'text'`: a column name as a JSON key in SQL text. Column names are checked definitions;
/// quoted anyway.
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The table of `collection` in SQL text: `"table"` in `public`, or a user collection's
/// `"schema"."table"`, which only the tenant's own transaction can name.
pub(crate) fn table_of(tx: &Tx<'_, '_>, collection: &Collection) -> Result<String, WriteError> {
    match (collection.origin, tx) {
        (Origin::User, Tx::Tenant(tx)) => Ok(tx.user_table(collection.table())?.quoted()),
        (Origin::User, _) => Err(WriteError::Internal(format!(
            "user collection {} is written in its tenant's own transaction",
            collection.name()
        ))),
        _ => Ok(quote(collection.table())),
    }
}

/// [`table_of`] for a read that locks nothing: with the package rows the tenant never touched
/// (kn-dev spec ops/tenant-provisioning A2).
pub(crate) fn read_from(tx: &Tx<'_, '_>, collection: &Collection) -> Result<String, WriteError> {
    if collection.shares_package_rows() {
        return Ok(quote(&collection.read_table()));
    }
    table_of(tx, collection)
}

/// The JSON text of a row of `collection` with `id` and every field's column, built from the
/// definition: `(jsonb_build_object('id', t."id", 'name', t."name", …) || …)::text`. A call takes
/// at most 100 arguments, so the pairs go in groups of 50. A `decimal` column goes in as its text,
/// so a value a double cannot hold reads back exact (spec p2/05 D9).
pub(crate) fn row_json(collection: &Collection) -> String {
    row_json_of(collection, read_fields(collection))
}

/// The fields a read serves: every field but the computed and the encrypted.
fn read_fields(collection: &Collection) -> impl Iterator<Item = &Field> {
    collection
        .fields
        .iter()
        .filter(|field| !field.entry.computed && !field.spec.encrypted)
}

/// [`row_json`] of `id` and `fields` only.
fn row_json_of<'a>(collection: &Collection, fields: impl Iterator<Item = &'a Field>) -> String {
    let mut columns = vec!["id".to_owned()];
    for f in fields {
        columns.push(f.column.clone());
        if f.storage() == StorageType::Money {
            columns.push(currency_column(f));
        }
    }
    columns.dedup();
    let groups: Vec<String> = columns
        .chunks(50)
        .map(|chunk| {
            let pairs: Vec<String> = chunk
                .iter()
                .map(|c| {
                    let cast = if decimal_column(collection, c) { "::text" } else { "" };
                    format!("{}, t.{}{cast}", literal(c), quote(c))
                })
                .collect();
            format!("jsonb_build_object({})", pairs.join(", "))
        })
        .collect();
    format!("({})::text", groups.join(" || "))
}

/// Whether `column` of `collection` holds a `decimal` field. A protected one is `bytea` (spec
/// p2/21 Annex A).
pub fn decimal_column(collection: &Collection, column: &str) -> bool {
    collection
        .fields
        .iter()
        .any(|f| !f.entry.computed && !f.spec.encrypted && f.column == column && f.storage() == StorageType::Decimal)
}

/// The tenant column of `collection`'s table, if it has one.
fn tenant_column(collection: &Collection) -> Option<&'static str> {
    match (collection.origin, collection.tenancy()) {
        (Origin::Platform, _) => None,
        (_, Tenancy::Tenant) => Some("tenant_id"),
        (_, Tenancy::SelfScoped) => Some("id"),
    }
}

/// `WHERE <tenant predicate>` (always present on a tenant table).
pub(crate) fn push_where(
    qb: &mut QueryBuilder<Postgres>,
    tx: &Tx<'_, '_>,
    collection: &Collection,
) -> Result<(), WriteError> {
    qb.push(" WHERE TRUE");
    if let Some(column) = tenant_column(collection) {
        let tenant = tx.tenant().ok_or_else(|| {
            WriteError::Internal(format!(
                "{} is a tenant table; the transaction has no tenant",
                collection.table()
            ))
        })?;
        qb.push(format!(" AND t.{} = ", quote(column)));
        qb.push_bind(tenant.as_uuid());
    }
    // Kn-dev spec p9/03 R21: below the root, a node collection's statement carries the point
    // probe of the bound node (with `down-and-up`, its reverse too), so the predicate alone
    // isolates as the policy does.
    if let Tx::Tenant(t) = tx
        && !t.is_root()
        && crate::placement::places(collection)
    {
        let (tenant, node) = (t.tenant().as_uuid(), t.node());
        let column = format!("t.{}", quote(core_model::tree::ORG_NODE_COLUMN));
        let closure = " FROM public.org_node_closure c WHERE c.tenant_id = ";
        qb.push(format!(" AND (EXISTS (SELECT 1{closure}"));
        qb.push_bind(tenant);
        qb.push(" AND c.ancestor_id = ");
        qb.push_bind(node);
        qb.push(format!(" AND c.descendant_id = {column})"));
        if collection.tree.up() {
            qb.push(format!(" OR EXISTS (SELECT 1{closure}"));
            qb.push_bind(tenant);
            qb.push(format!(" AND c.ancestor_id = {column} AND c.descendant_id = "));
            qb.push_bind(node);
            qb.push(")");
        }
        qb.push(")");
    }
    Ok(())
}

/// Binds `value` as `field`'s column type.
pub(crate) fn push_value(qb: &mut QueryBuilder<Postgres>, field: &Field, value: &Value) -> Result<(), WriteError> {
    // No value in the message (spec p2/21 R5).
    let wrong = || {
        WriteError::Internal(format!(
            "field {}: the value cannot be stored as {}",
            field.name(),
            field.storage().as_str()
        ))
    };
    let text = |qb: &mut QueryBuilder<Postgres>, cast: &str| -> Result<(), WriteError> {
        match value {
            Value::Null => qb.push_bind(None::<String>),
            Value::String(s) => qb.push_bind(s.clone()),
            Value::Number(n) => qb.push_bind(n.to_string()),
            _ => return Err(wrong()),
        };
        qb.push(cast);
        Ok(())
    };
    match field.storage() {
        StorageType::String | StorageType::Text => match value {
            Value::Null if field.config().many => {
                qb.push_bind(None::<Vec<String>>);
            }
            Value::Null => {
                qb.push_bind(None::<String>);
            }
            Value::String(s) => {
                qb.push_bind(s.clone());
            }
            Value::Array(items) if field.config().many => {
                let strings: Option<Vec<String>> = items.iter().map(|i| i.as_str().map(str::to_owned)).collect();
                qb.push_bind(strings.ok_or_else(wrong)?);
            }
            _ => return Err(wrong()),
        },
        StorageType::Integer => match (value, field.config().bits()) {
            (Value::Null, 64) => {
                qb.push_bind(None::<i64>);
            }
            (Value::Null, _) => {
                qb.push_bind(None::<i32>);
            }
            (v, 64) => {
                qb.push_bind(v.as_i64().ok_or_else(wrong)?);
            }
            (v, _) => {
                let n = v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(wrong)?;
                qb.push_bind(n);
            }
        },
        StorageType::Float => {
            if value.is_null() {
                qb.push_bind(None::<f64>);
            } else {
                qb.push_bind(value.as_f64().ok_or_else(wrong)?);
            }
        }
        StorageType::Boolean => {
            if value.is_null() {
                qb.push_bind(None::<bool>);
            } else {
                qb.push_bind(value.as_bool().ok_or_else(wrong)?);
            }
        }
        StorageType::Decimal => text(qb, "::numeric")?,
        StorageType::Date => text(qb, "::date")?,
        StorageType::Datetime => text(qb, "::timestamptz")?,
        StorageType::Json => {
            // A JSON field whose declared default is `null` holds JSON `null` (spec p2/06: a
            // tier value of `null` is "no limit"), and so does one whose schema judges `null`
            // (`schemaFrom`); any other holds SQL `NULL` for `null`.
            if value.is_null() && field.spec.default != Some(Value::Null) && !null_is_judged_by_schema(field) {
                qb.push_bind(None::<String>);
            } else {
                qb.push_bind(value.to_string());
            }
            qb.push("::jsonb");
        }
        StorageType::Uuid | StorageType::Reference => match value {
            Value::Null => {
                qb.push_bind(None::<Uuid>);
            }
            Value::String(s) => {
                qb.push_bind(Uuid::parse_str(s).map_err(|_| wrong())?);
            }
            _ => return Err(wrong()),
        },
        StorageType::Money => match money_minor(field, value).map_err(|_| wrong())? {
            Some(minor) => {
                qb.push_bind(minor);
            }
            None => {
                qb.push_bind(None::<i64>);
            }
        },
        StorageType::Vector | StorageType::Bytes => {
            return Err(WriteError::Internal(format!(
                "field {}: storage {} has no Phase 1 field type",
                field.name(),
                field.storage().as_str()
            )));
        }
    }
    Ok(())
}

/// The column of a money field's currency code (spec p10/03 R3): `<column>_currency`.
pub fn currency_column(field: &Field) -> String {
    format!("{}_currency", field.column)
}

/// The minor units of a money wire object, from its amount text and the exponent of its
/// currency in the pod's table; `None` for `null`. The value is checked before it gets here
/// (R6); this only converts.
fn money_minor(field: &Field, value: &Value) -> Result<Option<i64>, ()> {
    if value.is_null() {
        return Ok(None);
    }
    let (amount, currency) = core_catalogs::money::wire_members(value).ok_or(())?;
    let code = currency.ok_or(())?;
    let exponent = field.currency_table().exponent(code).ok_or(())?;
    core_catalogs::money::parse_amount(amount, exponent)
        .map(Some)
        .map_err(|_| ())
}

/// Binds the currency column of a money value.
fn push_currency(qb: &mut QueryBuilder<Postgres>, field: &Field, value: &Value) -> Result<(), WriteError> {
    let code = match value {
        Value::Null => None,
        v => core_catalogs::money::wire_members(v)
            .and_then(|(_, c)| c)
            .map(str::to_owned),
    };
    if !value.is_null() && code.is_none() {
        return Err(WriteError::Internal(format!(
            "field {}: a money value is written with its currency",
            field.name()
        )));
    }
    qb.push_bind(code);
    qb.push("::character(3)");
    Ok(())
}

/// The served object of a money field from its two columns; `null` when both are null. A code
/// the table does not know is a defect, never a guess at an exponent (spec p10/03 R12).
fn money_served(field: &Field, minor: &Value, currency: Option<&Value>) -> Result<Value, WriteError> {
    let (Some(minor), Some(code)) = (minor.as_i64(), currency.and_then(Value::as_str)) else {
        return Ok(Value::Null);
    };
    let code = code.trim();
    let exponent = field.currency_table().exponent(code).ok_or_else(|| {
        WriteError::Internal(format!(
            "field {}: stored currency {code} is not in the currency table",
            field.name()
        ))
    })?;
    Ok(core_catalogs::money::to_wire(
        &core_catalogs::money::Money {
            minor,
            currency: code.to_owned(),
        },
        exponent,
    ))
}

/// A row read back as JSON text keyed by column (`jsonb_build_object` of `id` and the columns)
/// as a record keyed by field name, each value in its served form.
pub fn to_record(collection: &Collection, row: &str) -> Result<Record, WriteError> {
    to_record_of(collection, read_fields(collection), row)
}

/// [`to_record`] of `id` and `fields` only.
fn to_record_of<'a>(
    collection: &Collection,
    fields: impl Iterator<Item = &'a Field>,
    row: &str,
) -> Result<Record, WriteError> {
    let row: Map<String, Value> =
        serde_json::from_str(row).map_err(|e| WriteError::Internal(format!("row of {}: {e}", collection.table())))?;
    let mut record = Record::new();
    record.insert("id".into(), row.get("id").cloned().unwrap_or(Value::Null));
    for field in fields {
        let value = row.get(&field.column).cloned().unwrap_or(Value::Null);
        let value = if field.storage() == StorageType::Money {
            money_served(field, &value, row.get(&currency_column(field)))?
        } else if value.is_null() {
            value
        } else {
            field.served(&value)
        };
        record.insert(field.name().to_owned(), value);
    }
    Ok(record)
}

/// The fields a write stores from its record: every field but the declared tenant column, which
/// comes from the transaction, and the encrypted, which a [`SealedColumn`] carries.
fn stored_fields(collection: &Collection) -> impl Iterator<Item = &Field> {
    let tenant = tenant_column(collection);
    collection
        .fields
        .iter()
        .filter(move |f| !f.entry.computed && !f.spec.encrypted && Some(f.column.as_str()) != tenant)
}

/// The columns of a shared package row's content (kn-dev spec ops/tenant-provisioning A1): every
/// stored field but the audit values.
pub(crate) fn content_fields(collection: &Collection) -> impl Iterator<Item = &Field> {
    stored_fields(collection).filter(|f| !f.audit)
}

/// A protected field's column and its envelope; `None` is SQL `NULL`, the value `null`.
#[derive(Clone)]
pub struct SealedColumn {
    /// The column.
    pub column: String,
    /// The envelope.
    pub envelope: Option<Vec<u8>>,
}

impl std::fmt::Debug for SealedColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedColumn")
            .field("column", &self.column)
            .finish_non_exhaustive()
    }
}

/// The record `id` of `collection`, `FOR UPDATE` when `lock`.
pub async fn find(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    lock: bool,
) -> Result<Option<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        if lock {
            table_of(tx, collection)?
        } else {
            read_from(tx, collection)?
        }
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    if lock {
        qb.push(" FOR UPDATE");
    }
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    row.map(|r| to_record(collection, &r)).transpose()
}

/// The ciphertext of one encrypted field on the record already locked by its writer.
pub(crate) async fn envelope(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    field: &Field,
) -> Result<Option<Vec<u8>>, WriteError> {
    let mut query = QueryBuilder::new(format!(
        "SELECT t.{} FROM {} AS t",
        quote(&field.column),
        table_of(tx, collection)?
    ));
    push_where(&mut query, tx, collection)?;
    query.push(" AND t.\"id\" = ");
    query.push_bind(id);
    let envelope: Option<Option<Vec<u8>>> = on_conn!(tx, |conn| query.build_query_scalar().fetch_optional(conn).await)?;
    Ok(envelope.flatten())
}

/// Whether each of `fields` (encrypted fields of `collection`) holds a value on record `id`, by
/// name: only whether the column is `NULL`, which the database knows without the key, so no
/// ciphertext leaves it (kn-dev spec p8/13 R12). A missing record reads as none filled.
pub async fn filled(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    fields: &[&Field],
) -> Result<BTreeMap<String, bool>, WriteError> {
    if fields.is_empty() {
        return Ok(BTreeMap::new());
    }
    let pairs: Vec<String> = fields
        .iter()
        .map(|f| format!("{}, t.{} IS NOT NULL", literal(f.name()), quote(&f.column)))
        .collect();
    let mut qb = QueryBuilder::new(format!(
        "SELECT jsonb_build_object({})::text FROM {} AS t",
        pairs.join(", "),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    let values: BTreeMap<String, bool> = row
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .map_err(|e| WriteError::Internal(format!("filled columns: {e}")))?
        .unwrap_or_default();
    Ok(fields
        .iter()
        .map(|f| (f.name().to_owned(), values.get(f.name()).copied().unwrap_or(false)))
        .collect())
}

/// One page of `collection`'s records after `after`, by id, each with whether the encrypted field
/// `sealed` holds a value (its column's null-ness: no ciphertext leaves the database, kn-dev spec
/// p8/13 R12). `None` when `sealed` is.
pub async fn page_with_filled(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    after: Option<Uuid>,
    limit: usize,
    sealed: Option<&Field>,
) -> Result<Vec<(Record, Option<bool>)>, WriteError> {
    let filled = sealed.map_or_else(
        || "NULL::boolean".to_owned(),
        |field| format!("t.{} IS NOT NULL", quote(&field.column)),
    );
    let mut qb = QueryBuilder::new(format!(
        "SELECT {}, {filled} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    if let Some(after) = after {
        qb.push(" AND t.\"id\" > ");
        qb.push_bind(after);
    }
    qb.push(" ORDER BY t.\"id\" LIMIT ");
    qb.push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    let rows: Vec<(String, Option<bool>)> = on_conn!(tx, |conn| qb.build_query_as().fetch_all(conn).await)?;
    rows.iter()
        .map(|(row, filled)| Ok((to_record(collection, row)?, *filled)))
        .collect()
}

/// The records `ids` of `collection` that exist, by id: [`find`] for a set, one read.
pub async fn find_ids(tx: &mut Tx<'_, '_>, collection: &Collection, ids: &[Uuid]) -> Result<Vec<Record>, WriteError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ANY(");
    qb.push_bind(ids.to_vec());
    qb.push(") ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// Reads the record `id` of `collection` under `FOR NO KEY UPDATE`, if it exists: compatible with
/// the `FOR KEY SHARE` of a child's foreign-key check, so a child's insert is not blocked and
/// concurrent children queue here (spec p2/27).
pub async fn lock_no_key(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<Option<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        table_of(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(" FOR NO KEY UPDATE");
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    row.map(|r| to_record(collection, &r)).transpose()
}

/// Locks the record `id` of `collection` `FOR KEY SHARE`, if it exists: a delete of it or a
/// `FOR UPDATE` waits for this transaction, a write that references it does not.
pub async fn lock_key(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<(), WriteError> {
    let mut qb = QueryBuilder::new(format!("SELECT 1 FROM {} AS t", table_of(tx, collection)?));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(" FOR KEY SHARE");
    let _: Option<i32> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    Ok(())
}

/// The records of `collection` whose `field` equals `value` (natural-key lookups).
pub async fn find_by(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    value: &Value,
) -> Result<Vec<Record>, WriteError> {
    find_by_limit(tx, collection, field, value, None).await
}

/// [`find_by`] reading at most `limit` records, in id order (kn-dev spec p10/10 R8: a reach
/// resolution reads at most one row more than its setting allows).
pub async fn find_by_limit(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    value: &Value,
    limit: Option<u64>,
) -> Result<Vec<Record>, WriteError> {
    let field = collection
        .field(field)
        .ok_or_else(|| WriteError::Internal(format!("{} has no field {field}", collection.name())))?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    push_shared(&mut qb, collection);
    qb.push(format!(" AND t.{} = ", quote(&field.column)));
    push_value(&mut qb, field, value)?;
    qb.push(" ORDER BY t.\"id\"");
    if let Some(limit) = limit {
        qb.push(" LIMIT ").push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    }
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// The records of `collection` whose `field` equals one of `values`, by id: [`find_by`] for a
/// set, one read. No value, no read.
pub async fn find_in(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    values: &[Value],
) -> Result<Vec<Record>, WriteError> {
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let field = collection
        .field(field)
        .ok_or_else(|| WriteError::Internal(format!("{} has no field {field}", collection.name())))?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    push_shared(&mut qb, collection);
    qb.push(format!(" AND t.{} IN (", quote(&field.column)));
    for (at, value) in values.iter().enumerate() {
        if at > 0 {
            qb.push(", ");
        }
        push_value(&mut qb, field, value)?;
    }
    qb.push(") ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// At most `limit` records of `collection` whose `field` equals `value`, by id; on a `string` or
/// `text` field the two compare with ASCII letters case-folded (kn-dev spec p5/13 C24: a native
/// module's lookup), any other byte as it is.
pub async fn find_folded(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    value: &Value,
    limit: usize,
) -> Result<Vec<Record>, WriteError> {
    const UPPER: &str = "'ABCDEFGHIJKLMNOPQRSTUVWXYZ'";
    const LOWER: &str = "'abcdefghijklmnopqrstuvwxyz'";
    let field = collection
        .field(field)
        .ok_or_else(|| WriteError::Internal(format!("{} has no field {field}", collection.name())))?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    push_shared(&mut qb, collection);
    let text = matches!(field.storage(), StorageType::String | StorageType::Text) && !field.config().many;
    match value {
        Value::String(value) if text => {
            qb.push(format!(
                " AND translate(t.{}, {UPPER}, {LOWER}) = ",
                quote(&field.column)
            ));
            qb.push_bind(value.to_ascii_lowercase());
        }
        _ => {
            qb.push(format!(" AND t.{} = ", quote(&field.column)));
            push_value(&mut qb, field, value)?;
        }
    }
    qb.push(" ORDER BY t.\"id\" LIMIT ");
    qb.push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// Every record of `collection` in the transaction's tenant, by id.
pub async fn list(tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<Vec<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// The rows of `collection` the tenant itself holds, by id: [`list`] without the shared package
/// rows it never touched (kn-dev spec ops/tenant-provisioning A8).
pub(crate) async fn list_held(tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<Vec<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        table_of(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// [`list`] with `id` and the fields `names` only, for a read that needs a few small fields of
/// rows that also hold large ones. Each name must be a field a read serves (not computed, not
/// encrypted): an unknown name is an error, so a renamed field cannot silently read as absent.
pub async fn list_fields(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    names: &[&str],
) -> Result<Vec<Record>, WriteError> {
    let fields = names
        .iter()
        .map(|name| {
            read_fields(collection)
                .find(|field| field.name() == *name)
                .ok_or_else(|| WriteError::Internal(format!("{} has no readable field {name}", collection.table())))
        })
        .collect::<Result<Vec<&Field>, _>>()?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json_of(collection, fields.iter().copied()),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter()
        .map(|r| to_record_of(collection, fields.iter().copied(), r))
        .collect()
}

/// A personal row is not config (spec p2/22 P3): a config read leaves it out.
fn push_shared(qb: &mut QueryBuilder<Postgres>, collection: &Collection) {
    if let Some(field) = personal_column(collection) {
        qb.push(format!(" AND t.{} IS NULL", quote(field)));
    }
}

/// [`push_shared`], and an org node's row too (kn-dev spec p9/08 C14): the config snapshot (a
/// tree, an export, a plan, the graph) holds neither. A lookup by key ([`find_by`]) still finds a
/// node's row, which the settings service reads to update it.
fn push_config(qb: &mut QueryBuilder<Postgres>, collection: &Collection) {
    for name in collection.spec.row_owner_fields() {
        if let Some(field) = collection.field(name) {
            qb.push(format!(" AND t.{} IS NULL", quote(&field.column)));
        }
    }
}

fn personal_column(collection: &Collection) -> Option<&str> {
    let name = collection.spec.user_field()?;
    collection.field(name).map(|field| field.column.as_str())
}

/// [`list`] without personal rows (spec p2/22 P3) or org nodes' rows (kn-dev spec p9/08 C14).
pub async fn list_shared(tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<Vec<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    push_config(&mut qb, collection);
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// `owner`'s personal rows of `collection`, by id (spec p2/22 P2).
pub async fn list_owned(tx: &mut Tx<'_, '_>, collection: &Collection, owner: Uuid) -> Result<Vec<Record>, WriteError> {
    let column = personal_column(collection)
        .ok_or_else(|| WriteError::Internal(format!("{} has no personal rows", collection.name())))?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(format!(" AND t.{} = ", quote(column)));
    qb.push_bind(owner);
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// Deletes `owner`'s personal rows of `collection` (spec p2/22 P8): no version and no event.
pub async fn delete_owned(tx: &mut Tx<'_, '_>, collection: &Collection, owner: Uuid) -> Result<u64, WriteError> {
    let column = personal_column(collection)
        .ok_or_else(|| WriteError::Internal(format!("{} has no personal rows", collection.name())))?;
    let mut qb = QueryBuilder::new(format!("DELETE FROM {} AS t", table_of(tx, collection)?));
    push_where(&mut qb, tx, collection)?;
    qb.push(format!(" AND t.{} = ", quote(column)));
    qb.push_bind(owner);
    let done = on_conn!(tx, |conn| qb.build().execute(conn).await)?;
    Ok(done.rows_affected())
}

/// At most `limit` rows of `collection`, by id (a configuration export's bounded read): no personal
/// rows and no org node's rows (kn-dev spec p9/08 C14), as [`list_shared`].
pub async fn list_at_most(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    limit: usize,
) -> Result<Vec<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT {} FROM {} AS t",
        row_json(collection),
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    push_config(&mut qb, collection);
    qb.push(" ORDER BY t.\"id\" LIMIT ");
    qb.push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// Inserts `record` (with `id` and every audit value set) and reads it back.
pub async fn insert(tx: &mut Tx<'_, '_>, collection: &Collection, record: &Record) -> Result<Record, WriteError> {
    insert_sealed(tx, collection, record, &[]).await
}

/// [`insert`], with `sealed` written beside the record's columns.
pub async fn insert_sealed(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record: &Record,
    sealed: &[SealedColumn],
) -> Result<Record, WriteError> {
    let id = record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| WriteError::Internal("insert without an id".into()))?;
    let mut columns = vec![quote("id")];
    if collection.tenancy() == Tenancy::Tenant && collection.origin != Origin::Platform {
        columns.push(quote("tenant_id"));
    }
    let fields: Vec<&Field> = stored_fields(collection)
        .filter(|f| record.contains_key(f.name()))
        .collect();
    for f in &fields {
        columns.push(quote(&f.column));
        if f.storage() == StorageType::Money {
            columns.push(quote(&currency_column(f)));
        }
    }
    columns.extend(sealed.iter().map(|s| quote(&s.column)));
    if collection.origin == Origin::Platform {
        columns.push(quote("updated_at"));
    }
    let mut qb = QueryBuilder::new(format!(
        "INSERT INTO {} AS t ({}) VALUES (",
        table_of(tx, collection)?,
        columns.join(", ")
    ));
    qb.push_bind(id);
    if collection.tenancy() == Tenancy::Tenant && collection.origin != Origin::Platform {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a tenant row needs a tenant".into()))?;
        qb.push(", ");
        qb.push_bind(tenant.as_uuid());
    }
    for field in fields {
        qb.push(", ");
        push_value(&mut qb, field, &record[field.name()])?;
        if field.storage() == StorageType::Money {
            qb.push(", ");
            push_currency(&mut qb, field, &record[field.name()])?;
        }
    }
    for column in sealed {
        qb.push(", ");
        qb.push_bind(column.envelope.clone());
    }
    if collection.origin == Origin::Platform {
        qb.push(", now()");
    }
    qb.push(") RETURNING ");
    qb.push(row_json(collection));
    let row: String = on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?;
    to_record(collection, &row)
}

/// The most rows and bound values of one statement of [`insert_many`]; Postgres takes 65,535 values.
const MAX_ROWS: usize = 1000;
const MAX_VALUES: usize = 30_000;

/// [`insert`] of many records of a tenant collection, a statement per [`MAX_ROWS`] rows or
/// [`MAX_VALUES`] values, read back in the order given. The tenant is the transaction's, as in
/// [`insert`]. Neighbours that hold the same fields share a statement, so a column a record leaves
/// out keeps its database default.
pub(crate) async fn insert_many(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    records: &[Record],
) -> Result<Vec<Record>, WriteError> {
    if collection.origin == Origin::Platform || collection.tenancy() != Tenancy::Tenant {
        return Err(WriteError::Internal(format!(
            "{} is not a tenant's collection",
            collection.name()
        )));
    }
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a tenant row needs a tenant".into()))?
        .as_uuid();
    let id_of = |record: &Record| {
        record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| WriteError::Internal("insert without an id".into()))
    };
    let mut stored = Vec::with_capacity(records.len());
    let mut rest = records;
    while let Some(first) = rest.first() {
        let fields: Vec<&Field> = stored_fields(collection)
            .filter(|f| first.contains_key(f.name()))
            .collect();
        let mut columns = vec![quote("id"), quote("tenant_id")];
        for f in &fields {
            columns.push(quote(&f.column));
            if f.storage() == StorageType::Money {
                columns.push(quote(&currency_column(f)));
            }
        }
        let most = MAX_ROWS.min(MAX_VALUES / columns.len()).max(1);
        let same = |record: &&Record| {
            stored_fields(collection).all(|f| record.contains_key(f.name()) == first.contains_key(f.name()))
        };
        let (chunk, after) = rest.split_at(rest.iter().take(most).take_while(same).count());
        rest = after;
        let mut qb = QueryBuilder::new(format!(
            "INSERT INTO {} AS t ({}) VALUES ",
            table_of(tx, collection)?,
            columns.join(", ")
        ));
        for (place, record) in chunk.iter().enumerate() {
            qb.push(if place == 0 { "(" } else { ", (" });
            qb.push_bind(id_of(record)?);
            qb.push(", ");
            qb.push_bind(tenant);
            for field in &fields {
                qb.push(", ");
                push_value(&mut qb, field, &record[field.name()])?;
                if field.storage() == StorageType::Money {
                    qb.push(", ");
                    push_currency(&mut qb, field, &record[field.name()])?;
                }
            }
            qb.push(")");
        }
        qb.push(" RETURNING t.\"id\", ");
        qb.push(row_json(collection));
        // Its text depends on the row count: not worth a place in the statement cache.
        let query = qb.build_query_as::<(Uuid, String)>().persistent(false);
        let rows: Vec<(Uuid, String)> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
        let mut rows: HashMap<Uuid, String> = rows.into_iter().collect();
        for record in chunk {
            let row = rows.remove(&id_of(record)?).ok_or_else(|| {
                WriteError::Internal(format!("{}: an inserted row did not return", collection.name()))
            })?;
            stored.push(to_record(collection, &row)?);
        }
    }
    Ok(stored)
}

/// Sets `changes` on the record `id` and reads it back; `None` when there is no such record.
pub async fn update(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    changes: &Record,
) -> Result<Option<Record>, WriteError> {
    update_sealed(tx, collection, id, changes, &[]).await
}

/// [`update`], with `sealed` set beside the record's columns.
pub async fn update_sealed(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    changes: &Record,
    sealed: &[SealedColumn],
) -> Result<Option<Record>, WriteError> {
    let fields: Vec<&Field> = stored_fields(collection)
        .filter(|f| changes.contains_key(f.name()))
        .collect();
    let mut qb = QueryBuilder::new(format!("UPDATE {} AS t SET ", table_of(tx, collection)?));
    let mut first = true;
    for field in fields {
        if !first {
            qb.push(", ");
        }
        first = false;
        qb.push(format!("{} = ", quote(&field.column)));
        push_value(&mut qb, field, &changes[field.name()])?;
        if field.storage() == StorageType::Money {
            qb.push(format!(", {} = ", quote(&currency_column(field))));
            push_currency(&mut qb, field, &changes[field.name()])?;
        }
    }
    for column in sealed {
        if !first {
            qb.push(", ");
        }
        first = false;
        qb.push(format!("{} = ", quote(&column.column)));
        qb.push_bind(column.envelope.clone());
    }
    if collection.origin == Origin::Platform {
        if !first {
            qb.push(", ");
        }
        first = false;
        qb.push("\"updated_at\" = now()");
    }
    if first {
        return find(tx, collection, id, false).await;
    }
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(" RETURNING ");
    qb.push(row_json(collection));
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    row.map(|r| to_record(collection, &r)).transpose()
}

/// Deletes the record `id` and returns it as it was.
pub async fn delete(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<Option<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!("DELETE FROM {} AS t", table_of(tx, collection)?));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(" RETURNING ");
    qb.push(row_json(collection));
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    row.map(|r| to_record(collection, &r)).transpose()
}

/// Whether a record of `collection` other than `except` holds `value` in `field` (R15).
pub async fn unique_taken(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &Field,
    value: &Value,
    except: Option<Uuid>,
    node: Option<Uuid>,
) -> Result<bool, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT EXISTS (SELECT 1 FROM {} AS t",
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    // Kn-dev spec p9/03 R31: a field's unique key holds per node; `node` is the record's.
    if let Some(node) = node.filter(|_| crate::placement::places(collection)) {
        qb.push(format!(" AND t.{} = ", quote(core_model::tree::ORG_NODE_COLUMN)));
        qb.push_bind(node);
    }
    qb.push(format!(" AND t.{} = ", quote(&field.column)));
    push_value(&mut qb, field, value)?;
    if let Some(except) = except {
        qb.push(" AND t.\"id\" <> ");
        qb.push_bind(except);
    }
    qb.push(")");
    Ok(on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?)
}

/// Whether a record of `collection` other than `except` holds every `(field, value)` pair: a
/// composite natural key taken (spec p2/04: one grant per profile and target).
pub async fn key_taken(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    key: &[(&Field, &Value)],
    except: Option<Uuid>,
) -> Result<bool, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT EXISTS (SELECT 1 FROM {} AS t",
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    for (field, value) in key {
        if value.is_null() {
            qb.push(format!(" AND t.{} IS NULL", quote(&field.column)));
            continue;
        }
        qb.push(format!(" AND t.{} = ", quote(&field.column)));
        push_value(&mut qb, field, value)?;
    }
    if let Some(except) = except {
        qb.push(" AND t.\"id\" <> ");
        qb.push_bind(except);
    }
    qb.push(")");
    Ok(on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?)
}

/// Whether `collection` has a record `id` in the transaction's tenant.
pub async fn exists(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<bool, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT EXISTS (SELECT 1 FROM {} AS t",
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(")");
    Ok(on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?)
}

/// One filter of a count: the row's `field` holds one of `values` (spec p2/06 → a quota's
/// `where`).
pub type Matching<'f> = (&'f Field, &'f [Value]);

fn push_matching(qb: &mut QueryBuilder<Postgres>, matching: &[Matching<'_>]) -> Result<(), WriteError> {
    for (field, values) in matching {
        let column = quote(&field.column);
        if values.contains(&Value::Null) {
            qb.push(format!(" AND (t.{column} IS NULL OR t.{column} IN ("));
        } else {
            qb.push(format!(" AND (t.{column} IN ("));
        }
        for (i, value) in values.iter().filter(|value| !value.is_null()).enumerate() {
            if i > 0 {
                qb.push(", ");
            }
            push_value(qb, field, value)?;
        }
        if values.iter().all(Value::is_null) {
            qb.push("NULL");
        }
        qb.push("))");
    }
    Ok(())
}

/// A `count` quota's `expires` field (kn-dev spec p5/11): a row whose value is set and not in the
/// future, at the transaction's `now()`, does not count.
fn push_unexpired(qb: &mut QueryBuilder<Postgres>, expires: Option<&Field>) {
    if let Some(field) = expires {
        let column = quote(&field.column);
        qb.push(format!(" AND (t.{column} IS NULL OR t.{column} > now())"));
    }
}

/// The rows of `collection` in the transaction's tenant that match every filter of `matching`,
/// other than `except` (spec p2/06: a `count` quota's usage, counted live).
pub async fn count_matching(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    matching: &[Matching<'_>],
    except: Option<Uuid>,
) -> Result<i64, WriteError> {
    count_unexpired(tx, collection, matching, None, except).await
}

/// [`count_matching`], without the rows whose `expires` field is past (kn-dev spec p5/11: an
/// expired signup holds no seat).
pub async fn count_unexpired(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    matching: &[Matching<'_>],
    expires: Option<&Field>,
    except: Option<Uuid>,
) -> Result<i64, WriteError> {
    let mut qb = QueryBuilder::new(format!("SELECT count(*) FROM {} AS t", read_from(tx, collection)?));
    push_where(&mut qb, tx, collection)?;
    push_matching(&mut qb, matching)?;
    push_unexpired(&mut qb, expires);
    if let Some(except) = except {
        qb.push(" AND t.\"id\" <> ");
        qb.push_bind(except);
    }
    Ok(on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?)
}

/// Up to `limit` stored values of `field` among the rows of `collection`: those in `states`
/// (`within`), or those outside them, a null included (kn-dev spec p10/01 R10: a lifecycle's
/// in-use counts). Each is the value as text, `None` for a null.
pub async fn held_values(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &Field,
    states: &[String],
    within: bool,
    limit: i64,
) -> Result<Vec<Option<String>>, WriteError> {
    let column = quote(&field.column);
    let mut qb = QueryBuilder::new(format!(
        "SELECT t.{column}::text FROM {} AS t",
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    if within {
        qb.push(format!(" AND t.{column} IN ("));
    } else {
        qb.push(format!(" AND (t.{column} IS NULL OR t.{column} NOT IN ("));
    }
    for (i, state) in states.iter().enumerate() {
        if i > 0 {
            qb.push(", ");
        }
        push_value(&mut qb, field, &Value::String(state.clone()))?;
    }
    if states.is_empty() {
        qb.push("NULL");
    }
    qb.push(if within { ")" } else { "))" });
    qb.push(" LIMIT ");
    qb.push_bind(limit);
    Ok(on_conn!(tx, |conn| qb
        .build_query_scalar::<Option<String>>()
        .fetch_all(conn)
        .await)?)
}

/// The value of `per` with the most rows matching `matching`, and that count (spec p2/06: the
/// usage of a `per` quota); `None` when no row matches. Ties go to the smallest value.
pub async fn top_group(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    matching: &[Matching<'_>],
    expires: Option<&Field>,
    per: &Field,
) -> Result<Option<(String, i64)>, WriteError> {
    let column = quote(&per.column);
    let mut qb = QueryBuilder::new(format!(
        "SELECT t.{column}::text, count(*) FROM {} AS t",
        read_from(tx, collection)?
    ));
    push_where(&mut qb, tx, collection)?;
    push_matching(&mut qb, matching)?;
    push_unexpired(&mut qb, expires);
    qb.push(format!(
        " AND t.{column} IS NOT NULL GROUP BY t.{column} ORDER BY count(*) DESC, t.{column} LIMIT 1"
    ));
    Ok(on_conn!(tx, |conn| qb
        .build_query_as::<(String, i64)>()
        .fetch_optional(conn)
        .await)?)
}

/// Takes a transaction-scoped advisory lock on `key` (spec p2/06 C5: concurrent consumes of one
/// quota serialize), released at commit or rollback.
pub async fn advisory_lock(tx: &mut Tx<'_, '_>, key: &str) -> Result<(), WriteError> {
    let query = sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))").bind(key);
    on_conn!(tx, |conn| query.execute(conn).await)?;
    Ok(())
}

/// One active member quota row (kn-dev spec p4/13 C5), as the quota stage reads it.
pub struct MemberQuotaRow {
    /// The row's id: its counter's key (kn-dev spec p9/11 R34).
    pub id: Uuid,
    /// `name`.
    pub name: String,
    /// `label`.
    pub label: String,
    /// `entitlement`.
    pub entitlement: String,
    /// `where`: field → values.
    pub matching: Option<Value>,
    /// `appliesTo`.
    pub applies_to: Value,
    /// `default`: `NULL` and JSON `null` are no limit.
    pub default_limit: Option<i64>,
    /// `message`.
    pub message: Option<String>,
}

/// The active member quotas of `collection`, by name (spec p4/13 C5: one indexed read in the
/// write's own transaction, with no cache).
pub async fn member_quotas(tx: &mut Tx<'_, '_>, collection: &str) -> Result<Vec<MemberQuotaRow>, WriteError> {
    let query = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            String,
            Option<Value>,
            Value,
            Option<Value>,
            Option<String>,
        ),
    >(
        "SELECT id, name, label, entitlement, where_filter, applies_to, default_limit, message \
         FROM member_quota WHERE collection = $1 AND active ORDER BY name",
    )
    .bind(collection);
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok(rows
        .into_iter()
        .map(
            |(id, name, label, entitlement, matching, applies_to, default_limit, message)| MemberQuotaRow {
                id,
                name,
                label,
                entitlement,
                matching,
                applies_to,
                default_limit: default_limit.and_then(|value| value.as_i64()),
                message,
            },
        )
        .collect())
}

/// The `values` of `user`'s entitlement row, else of the tenant's default row (spec p4/13 C6
/// step 4), in the write's own transaction and as core: never through the caller's grants.
pub async fn entitlement_values(tx: &mut Tx<'_, '_>, user: Uuid) -> Result<Option<Value>, WriteError> {
    let own = sqlx::query_scalar::<_, Value>("SELECT \"values\" FROM user_entitlement WHERE user_id = $1").bind(user);
    if let Some(values) = on_conn!(tx, |conn| own.fetch_optional(conn).await)? {
        return Ok(Some(values));
    }
    let default = sqlx::query_scalar::<_, Value>("SELECT \"values\" FROM user_entitlement WHERE user_id IS NULL");
    Ok(on_conn!(tx, |conn| default.fetch_optional(conn).await)?)
}

/// Kn-dev spec p9/11 R34: how many rows member quota `quota` counts for `owner`, tenant-wide,
/// from the counter the collection's meter trigger keeps (`0` with no row). The counter is a root
/// table with no node, so the answer is the same from every binding.
pub async fn member_quota_used(tx: &mut Tx<'_, '_>, quota: Uuid, owner: Uuid) -> Result<i64, WriteError> {
    let query = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE((SELECT used FROM member_quota_usage WHERE member_quota_id = $1 AND owner_id = $2), 0)",
    )
    .bind(quota)
    .bind(owner);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

/// `user`'s `userType` (`None`: no such user in this tenant).
pub async fn user_type_of(tx: &mut Tx<'_, '_>, user: Uuid) -> Result<Option<String>, WriteError> {
    let query = sqlx::query_scalar::<_, String>("SELECT user_type FROM platform_user WHERE id = $1").bind(user);
    Ok(on_conn!(tx, |conn| query.fetch_optional(conn).await)?)
}

#[cfg(test)]
mod tests;
