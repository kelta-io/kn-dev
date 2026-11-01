//! Generic storage of a resolved collection's records: one implementation for every table,
//! driven by the definition (column names, storage types). Records are JSON objects keyed by
//! field name, with `id`; values are in their served form (`StorageType::normalize`).
//!
//! Every statement names the tenant explicitly (`tenant_id = $n`, or `id = $n` on the
//! self-scoped `tenant`), on top of RLS (spec p1/02 R7). Identifiers come only from checked
//! definitions (package check 1) and are quoted; values are always bound.

use core_catalogs::StorageType;
use core_model::{Collection, Field, Origin, Tenancy};
use kn_db::{PlatformTx, TenantId, TenantTx};
use serde_json::{Map, Value};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::error::WriteError;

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

    /// The same transaction, reborrowed.
    pub fn reborrow(&mut self) -> Tx<'_, 'db> {
        match self {
            Tx::Tenant(tx) => Tx::Tenant(tx),
            Tx::PlatformFor(tx, tenant) => Tx::PlatformFor(tx, *tenant),
            Tx::Platform(tx) => Tx::Platform(tx),
        }
    }
}

/// `"name"`: identifiers are checked definitions, quoted anyway.
fn quote(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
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
fn push_where(qb: &mut QueryBuilder<Postgres>, tx: &Tx<'_, '_>, collection: &Collection) -> Result<(), WriteError> {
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
    Ok(())
}

/// Binds `value` as `field`'s column type.
fn push_value(qb: &mut QueryBuilder<Postgres>, field: &Field, value: &Value) -> Result<(), WriteError> {
    let wrong = || {
        WriteError::Internal(format!(
            "field {}: {value} cannot be stored as {}",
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
            if value.is_null() {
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

/// A row read back (`to_jsonb(t)`) as a record.
fn to_record(collection: &Collection, row: &str) -> Result<Record, WriteError> {
    let row: Map<String, Value> =
        serde_json::from_str(row).map_err(|e| WriteError::Internal(format!("row of {}: {e}", collection.table())))?;
    let mut record = Record::new();
    record.insert("id".into(), row.get("id").cloned().unwrap_or(Value::Null));
    for field in &collection.fields {
        let value = row.get(&field.column).cloned().unwrap_or(Value::Null);
        let value = if value.is_null() {
            value
        } else {
            field.storage().normalize(&field.config(), &value)
        };
        record.insert(field.name().to_owned(), value);
    }
    Ok(record)
}

/// The fields a write stores: every field but the declared tenant column, which comes from the
/// transaction.
fn stored_fields(collection: &Collection) -> impl Iterator<Item = &Field> {
    let tenant = tenant_column(collection);
    collection
        .fields
        .iter()
        .filter(move |f| Some(f.column.as_str()) != tenant)
}

/// The record `id` of `collection`, `FOR UPDATE` when `lock`.
pub async fn find(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    lock: bool,
) -> Result<Option<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT to_jsonb(t)::text FROM {} AS t",
        quote(collection.table())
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

/// The records of `collection` whose `field` equals `value` (natural-key lookups).
pub async fn find_by(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &str,
    value: &Value,
) -> Result<Vec<Record>, WriteError> {
    let field = collection
        .field(field)
        .ok_or_else(|| WriteError::Internal(format!("{} has no field {field}", collection.name())))?;
    let mut qb = QueryBuilder::new(format!(
        "SELECT to_jsonb(t)::text FROM {} AS t",
        quote(collection.table())
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(format!(" AND t.{} = ", quote(&field.column)));
    push_value(&mut qb, field, value)?;
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// Every record of `collection` in the transaction's tenant, by id.
pub async fn list(tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<Vec<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT to_jsonb(t)::text FROM {} AS t",
        quote(collection.table())
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" ORDER BY t.\"id\"");
    let rows: Vec<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_all(conn).await)?;
    rows.iter().map(|r| to_record(collection, r)).collect()
}

/// Inserts `record` (with `id` and every audit value set) and reads it back.
pub async fn insert(tx: &mut Tx<'_, '_>, collection: &Collection, record: &Record) -> Result<Record, WriteError> {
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
    columns.extend(fields.iter().map(|f| quote(&f.column)));
    if collection.origin == Origin::Platform {
        columns.push(quote("updated_at"));
    }
    let mut qb = QueryBuilder::new(format!(
        "INSERT INTO {} AS t ({}) VALUES (",
        quote(collection.table()),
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
    }
    if collection.origin == Origin::Platform {
        qb.push(", now()");
    }
    qb.push(") RETURNING to_jsonb(t)::text");
    let row: String = on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?;
    to_record(collection, &row)
}

/// Sets `changes` on the record `id` and reads it back; `None` when there is no such record.
pub async fn update(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    id: Uuid,
    changes: &Record,
) -> Result<Option<Record>, WriteError> {
    let fields: Vec<&Field> = stored_fields(collection)
        .filter(|f| changes.contains_key(f.name()))
        .collect();
    let mut qb = QueryBuilder::new(format!("UPDATE {} AS t SET ", quote(collection.table())));
    let mut first = true;
    for field in fields {
        if !first {
            qb.push(", ");
        }
        first = false;
        qb.push(format!("{} = ", quote(&field.column)));
        push_value(&mut qb, field, &changes[field.name()])?;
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
    qb.push(" RETURNING to_jsonb(t)::text");
    let row: Option<String> = on_conn!(tx, |conn| qb.build_query_scalar().fetch_optional(conn).await)?;
    row.map(|r| to_record(collection, &r)).transpose()
}

/// Deletes the record `id` and returns it as it was.
pub async fn delete(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<Option<Record>, WriteError> {
    let mut qb = QueryBuilder::new(format!("DELETE FROM {} AS t", quote(collection.table())));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(" RETURNING to_jsonb(t)::text");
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
) -> Result<bool, WriteError> {
    let mut qb = QueryBuilder::new(format!(
        "SELECT EXISTS (SELECT 1 FROM {} AS t",
        quote(collection.table())
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(format!(" AND t.{} = ", quote(&field.column)));
    push_value(&mut qb, field, value)?;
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
        quote(collection.table())
    ));
    push_where(&mut qb, tx, collection)?;
    qb.push(" AND t.\"id\" = ");
    qb.push_bind(id);
    qb.push(")");
    Ok(on_conn!(tx, |conn| qb.build_query_scalar().fetch_one(conn).await)?)
}

#[cfg(test)]
mod tests;
