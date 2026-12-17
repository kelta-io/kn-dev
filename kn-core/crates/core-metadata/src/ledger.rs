//! A collection's `ledger` attribute (kn-dev spec p10/04 R1, R2, R4, R5, R6, R33): append-only
//! entries posted in balanced groups. Modelled on [`crate::range_keys`], called by
//! [`crate::collections`]' hooks and [`crate::fields`]':
//!
//! - [`normalize`] (stage 6): `null` is none; a system collection takes none (`400 systemCollection`).
//! - [`problems`] (stage 8): the named fields are distinct fields of the right types (R1), the
//!   collection holds no record (`409 LEDGER_NOT_EMPTY`) and no seal rule (`400 ledgerSealRule`),
//!   no field uses a reserved name (`400 reservedField`) or is personal data (`400 ledgerPii`,
//!   R33); once set it changes only while the collection holds no entry (`400 immutable`).
//! - [`apply`] (stage 10b): adds the six system fields (R4), the guards and indexes of R2 and R21
//!   in the write's DDL session, the per-node unique key `(postingKey, line)` (R14) and the unique
//!   `reverses` index (R17); a removal drops the guards and the system fields.
//!
//! The entry's own refusals (`LEDGER_APPEND_ONLY`, the zero amount, the group) are the record
//! pipeline's ([`crate::pipeline`]) and [`crate::ledger_group`]'s.

use std::collections::BTreeMap;
use std::time::Duration;

use core_model::ledger::{ENTRY_GROUP, ENTRY_GROUP_HASH, LINE, POSTED_AT, POSTING_KEY, REVERSES, SYSTEM_FIELDS};
use core_model::{Ledger, SystemCollectionRegistry};
use core_storage::engine;
use kn_db::DdlOp;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::actor::PlatformWriter;
use crate::definitions::{storage_error, tenant_tx};
use crate::error::{FieldError, WriteError};
use crate::hooks::HookContext;
use crate::pipeline::Request;
use crate::store::{Record, Tx, on_conn};

/// The attribute.
pub const ATTRIBUTE: &str = "ledger";

/// `409`: `ledger` set on a collection that holds records (R1).
pub const NOT_EMPTY: &str = "LEDGER_NOT_EMPTY";
/// `400`: a named field of the wrong type, missing, or named twice (R1).
pub const FIELD: &str = "ledgerField";
/// `400`: a seal rule and a ledger on one collection (the relation to seal rules).
pub const SEAL_RULE: &str = "ledgerSealRule";
/// `400`: a personal-data field on a ledger collection (R33).
pub const PII: &str = "ledgerPii";
/// `400`: a tenant field named as a system field (R4).
pub const RESERVED_FIELD: &str = "reservedField";
/// The collection's `fields` collection name.
const FIELDS: &str = "fields";

/// The attribute of `record`: `Ok(None)` for none, `Err(())` when the value is not the contract's.
#[allow(clippy::result_unit_err)]
pub fn of(record: &Record) -> Result<Option<Ledger>, ()> {
    match record.get(ATTRIBUTE) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value::<Ledger>(value.clone())
            .map(Some)
            .map_err(|_| ()),
    }
}

/// Whether `record` (a `collections` row) is a ledger.
pub fn is_ledger(record: &Record) -> bool {
    matches!(of(record), Ok(Some(_)))
}

/// Stage 6: an empty value is `null`; a system collection from an API caller takes none (R1).
pub fn normalize(user: bool, api: bool, body: &mut Record) -> Result<(), WriteError> {
    match body.get(ATTRIBUTE) {
        None => Ok(()),
        Some(Value::Null) => Ok(()),
        Some(Value::Object(map)) if map.is_empty() => {
            body.insert(ATTRIBUTE.into(), Value::Null);
            Ok(())
        }
        Some(_) if !user && api => Err(WriteError::field(FieldError::new(
            ATTRIBUTE,
            "systemCollection",
            "A system collection takes no ledger: its storage comes from its package",
        ))),
        Some(_) => Ok(()),
    }
}

/// `name`, `type`, `required`, `classification`, `money` of a `field` row of the collection.
type Row = (String, String, Option<bool>, Option<String>, Option<String>);

async fn fields_of(tx: &mut Tx<'_, '_>, collection: Uuid) -> Result<BTreeMap<String, Row>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a collection write needs a tenant".to_owned()))?;
    let query = sqlx::query_as::<_, Row>(
        "SELECT name, type, required, classification, money::text FROM field WHERE tenant_id = $1 AND collection_id = $2",
    )
    .bind(tenant.as_uuid())
    .bind(collection);
    let rows: Vec<Row> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok(rows.into_iter().map(|row| (row.0.clone(), row)).collect())
}

fn problem(pointer: &str, code: &str, detail: impl Into<String>) -> FieldError {
    FieldError::new(pointer, code, detail)
}

/// Stage 8: every problem of the attribute of `after`, all at once.
///
/// # Errors
/// `409 LEDGER_NOT_EMPTY` when the collection holds records; a database failure.
pub async fn problems(
    tx: &mut Tx<'_, '_>,
    collection: Option<Uuid>,
    name: &str,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let wanted = match of(after) {
        Ok(wanted) => wanted,
        Err(()) => {
            return Ok(vec![problem(
                ATTRIBUTE,
                crate::error::VALIDATION_FAILED,
                "ledger is {\"account\": name, \"amount\": name, \"effectiveDate\": name, \"dimensions\": [names]}",
            )]);
        }
    };
    let had = before.and_then(|b| of(b).ok().flatten());
    if wanted == had {
        return Ok(Vec::new());
    }
    let Some(id) = collection else {
        return Ok(Vec::new());
    };
    let tenant_table = name.to_owned();
    let records = engine::count(tenant_tx(tx)?, &tenant_table, &[])
        .await
        .map_err(WriteError::from)?;
    // R1: once set, it changes or goes only while the collection holds no entry.
    if had.is_some() && records > 0 {
        return Ok(vec![problem(
            ATTRIBUTE,
            "immutable",
            "A ledger cannot be changed or removed while the collection holds entries",
        )]);
    }
    let Some(wanted) = wanted else {
        return Ok(Vec::new());
    };
    if records > 0 {
        return Err(WriteError::Conflict {
            code: NOT_EMPTY,
            detail:
                "A collection that holds records cannot become a ledger: existing rows cannot be balanced into groups"
                    .to_owned(),
            meta: serde_json::Map::from_iter([("collection".to_owned(), json!(name))]),
        });
    }
    let fields = fields_of(tx, id).await?;
    let mut errors = Vec::new();
    // Seal rules refuse the same operations with an override that a ledger never has.
    let tenant = tx.tenant().map(|t| t.as_uuid());
    if let Some(tenant) = tenant {
        let query = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM seal_rule WHERE tenant_id = $1 AND collection_id = $2)",
        )
        .bind(tenant)
        .bind(id);
        let sealed: bool = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
        if sealed {
            errors.push(problem(
                ATTRIBUTE,
                SEAL_RULE,
                "A collection with a seal rule cannot become a ledger: a ledger's append-only has no override",
            ));
        }
    }
    let single = ["STRING", "PICKLIST", "LOOKUP"];
    let mut seen = std::collections::BTreeSet::new();
    let mut check = |pointer: String, field: &str, types: &[&str], required: bool| {
        if !seen.insert(field.to_owned()) {
            errors.push(problem(&pointer, FIELD, format!("Field '{field}' is named twice")));
            return;
        }
        match fields.get(field) {
            None => errors.push(problem(
                &pointer,
                FIELD,
                format!("Field '{field}' is not a field of collection '{name}'"),
            )),
            Some((_, kind, req, _, money)) => {
                if !types.contains(&kind.as_str()) {
                    errors.push(problem(
                        &pointer,
                        FIELD,
                        format!("Field '{field}' must be one of {}", types.join(", ")),
                    ));
                } else if required && *req != Some(true) {
                    errors.push(problem(&pointer, FIELD, format!("Field '{field}' must be required")));
                } else if kind == "MONEY"
                    && money
                        .as_deref()
                        .and_then(|m| serde_json::from_str::<Value>(m).ok())
                        .is_some_and(|m| {
                            m.get("min").is_some_and(|v| !v.is_null()) || m.get("max").is_some_and(|v| !v.is_null())
                        })
                {
                    errors.push(problem(
                        &pointer,
                        FIELD,
                        format!("Field '{field}' must not set min or max"),
                    ));
                }
            }
        }
    };
    check(format!("{ATTRIBUTE}/account"), &wanted.account, &single, false);
    for (i, dimension) in wanted.dimensions.iter().enumerate() {
        check(format!("{ATTRIBUTE}/dimensions/{i}"), dimension, &single, false);
    }
    check(format!("{ATTRIBUTE}/amount"), &wanted.amount, &["MONEY"], true);
    check(
        format!("{ATTRIBUTE}/effectiveDate"),
        &wanted.effective_date,
        &["DATE"],
        true,
    );
    if wanted.dimensions.len() > 4 {
        errors.push(problem(
            &format!("{ATTRIBUTE}/dimensions"),
            "maxItems",
            "A ledger has at most 4 dimensions",
        ));
    }
    for (field, (_, _, _, classification, _)) in &fields {
        if Ledger::is_reserved(field) {
            errors.push(problem(
                ATTRIBUTE,
                RESERVED_FIELD,
                format!("Field '{field}' is reserved for the ledger's system fields"),
            ));
        }
        if matches!(classification.as_deref(), Some("pii" | "sensitive")) {
            errors.push(problem(
                ATTRIBUTE,
                PII,
                format!(
                    "Field '{field}' is personal data: an entry is never erased, so it holds an id of the party instead"
                ),
            ));
        }
    }
    Ok(errors)
}

/// The refusals of a field write on a ledger collection `parent` (R4, R33): the reserved names and
/// personal data. `system` is the platform's own write of a system field.
pub fn field_problems(parent: &Record, field: &Record, system: bool) -> Vec<FieldError> {
    if !is_ledger(parent) {
        return Vec::new();
    }
    let name = field.get("name").and_then(Value::as_str).unwrap_or_default();
    let mut errors = Vec::new();
    if !system && Ledger::is_reserved(name) {
        errors.push(problem(
            "name",
            RESERVED_FIELD,
            format!("Field name '{name}' is reserved for the ledger's system fields"),
        ));
    }
    if matches!(
        field.get("classification").and_then(Value::as_str),
        Some("pii" | "sensitive")
    ) {
        errors.push(problem(
            "classification",
            PII,
            "A personal field cannot join a ledger collection: an entry is never erased",
        ));
    }
    errors
}

/// The six system fields' `fields` rows (R4), in order.
fn system_rows(collection: Uuid, name: &str, first_order: usize) -> Vec<Record> {
    let spec = |field: &str, kind: &str, max: Option<u64>| {
        let mut row = Record::new();
        row.insert("collectionId".into(), json!(collection.to_string()));
        row.insert("name".into(), json!(field));
        row.insert("displayName".into(), json!(field));
        row.insert("fieldType".into(), json!(kind));
        row.insert("systemMaintained".into(), json!(true));
        row.insert("required".into(), json!(false));
        if let Some(max) = max {
            row.insert("constraints".into(), json!({ "maxLength": max }));
        }
        row
    };
    let mut reverses = spec(REVERSES, "LOOKUP", None);
    reverses.insert("referenceTarget".into(), json!(name));
    reverses.insert("relationshipName".into(), json!(REVERSES));
    [
        spec(ENTRY_GROUP, "STRING", Some(40)),
        spec(LINE, "INTEGER", None),
        spec(POSTING_KEY, "STRING", Some(100)),
        spec(ENTRY_GROUP_HASH, "STRING", Some(64)),
        spec(POSTED_AT, "DATETIME", None),
        reverses,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, mut row)| {
        row.insert("fieldOrder".into(), json!(first_order + i));
        row
    })
    .collect()
}

/// Stage 10b: the system fields, guards and keys of a ledger that was set, or their removal.
///
/// # Errors
/// A storage failure mapped as a definition write's.
#[allow(clippy::too_many_arguments)]
pub async fn apply(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
    collection: Uuid,
    table: &str,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<kn_outbox::PendingReceipt>, WriteError> {
    let old = before.and_then(|b| of(b).ok().flatten());
    let new = of(after).ok().flatten();
    if old == new {
        return Ok(Vec::new());
    }
    let fields = registry
        .get(FIELDS)
        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
    let request = Request::platform(PlatformWriter::DEFINITIONS, context.correlation_id, None);
    let mut pending = Vec::new();
    if let Some(old) = &old {
        let _ = old;
        engine::apply(
            tenant_tx(tx)?,
            lock_timeout,
            &[DdlOp::DropLedgerGuards {
                table: table.to_owned(),
            }],
        )
        .await
        .map_err(|e| storage_error(e, table, None))?;
        // The system fields go with the attribute (the collection holds no entry: `problems`).
        let ids = system_field_ids(tx, collection).await?;
        for id in ids {
            let deleted = context.pipeline.delete(tx, &request, fields, id, true).await?;
            pending.extend(deleted.pending);
        }
    }
    if let Some(new) = new {
        let existing = fields_of(tx, collection).await?;
        let order = existing.len();
        for row in system_rows(collection, table, order) {
            let written = context.pipeline.create(tx, &request, fields, row).await?;
            pending.extend(written.pending);
        }
        // The columns exist now: read their names.
        let columns = column_names(tx, collection).await?;
        let column = |field: &str| -> Result<String, WriteError> {
            columns
                .get(field)
                .cloned()
                .ok_or_else(|| WriteError::Internal(format!("ledger field '{field}' has no column")))
        };
        let mut index = Vec::new();
        for field in new.key_fields() {
            index.push(column(field)?);
        }
        let amount_column = column(&new.amount)?;
        let currency_column = core_storage::plan::money_currency_column(&amount_column);
        index.push(currency_column.clone());
        index.push(column(&new.effective_date)?);
        let posting_key = column(POSTING_KEY)?;
        let line = column(LINE)?;
        let ops = vec![
            DdlOp::CreateUniqueKey {
                table: table.to_owned(),
                columns: vec![posting_key.clone(), line.clone()],
                scope: kn_db::UniqueScope::Node,
            },
            DdlOp::CreateIndex {
                table: table.to_owned(),
                column: column(REVERSES)?,
                unique: true,
                scope: kn_db::UniqueScope::Tenant,
            },
            DdlOp::CreateLedgerGuards {
                table: table.to_owned(),
                amount_column,
                currency_column,
                posting_key_column: posting_key,
                entry_group_column: column(ENTRY_GROUP)?,
                line_column: line,
                balance_index: index,
            },
        ];
        engine::apply(tenant_tx(tx)?, lock_timeout, &ops)
            .await
            .map_err(|e| storage_error(e, table, None))?;
    }
    Ok(pending)
}

async fn system_field_ids(tx: &mut Tx<'_, '_>, collection: Uuid) -> Result<Vec<Uuid>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a collection write needs a tenant".to_owned()))?;
    let query = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = ANY($3) ORDER BY field_order DESC",
    )
    .bind(tenant.as_uuid())
    .bind(collection)
    .bind(SYSTEM_FIELDS.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?)
}

async fn column_names(tx: &mut Tx<'_, '_>, collection: Uuid) -> Result<BTreeMap<String, String>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a collection write needs a tenant".to_owned()))?;
    let query = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT name, column_name FROM field WHERE tenant_id = $1 AND collection_id = $2",
    )
    .bind(tenant.as_uuid())
    .bind(collection);
    let rows: Vec<(String, Option<String>)> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, column)| Some((name, column?)))
        .collect())
}
