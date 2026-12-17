//! A ledger's groups (kn-dev spec p10/04 R7-R9, R12, R14): the stamp a posting puts on each entry,
//! the entry's own check (a zero amount), and the [`GroupCheck`] that judges every group a request
//! wrote before it commits: one node, one size bound, each currency summing to zero.
//!
//! The database's deferred constraint trigger (`DdlOp::CreateLedgerGuards`) says the same at
//! commit; this check answers first, with the group's key and the imbalance (`409
//! LEDGER_UNBALANCED`), and runs on every write path, a single-record write included.

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::money::{Money, to_wire, wire_members};
use core_model::ledger;
use core_storage::definition;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::group_check::{Change, GroupCheck, Refusal, Touched};
use crate::store::Record;

/// `400`: a group split across org nodes (R8).
pub const GROUP_NODE: &str = "ledgerGroupNode";
/// `400`: an entry of amount zero (R7).
pub const ZERO_AMOUNT: &str = "ledgerZeroAmount";
/// `ledger.max-group-entries` (R8).
pub const MAX_GROUP_ENTRIES: &str = "ledger.max-group-entries";
/// The setting's default, used only when it cannot be read.
pub const DEFAULT_MAX_GROUP_ENTRIES: u64 = 200;

/// What a posting stamps on one entry (R4, R10): the platform's values for the system fields.
/// Set on a request with [`crate::Request::with_ledger_entry`], so no caller can write them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryStamp {
    /// The group's id.
    pub group: Uuid,
    /// The entry's position in the group, from 1.
    pub line: i64,
    /// The posting's key.
    pub posting_key: String,
    /// The content hash of the posting (R14).
    pub hash: String,
    /// The transaction's time.
    pub posted_at: String,
    /// The entry this one reverses (R16).
    pub reverses: Option<Uuid>,
    /// The group's last entry: the rollups of the whole group recompute once, after it (R12).
    pub last: bool,
}

impl EntryStamp {
    /// The stamp's values by system field name.
    pub fn values(&self) -> Record {
        Record::from_iter([
            (ledger::ENTRY_GROUP.to_owned(), json!(self.group.to_string())),
            (ledger::LINE.to_owned(), json!(self.line)),
            (ledger::POSTING_KEY.to_owned(), json!(self.posting_key)),
            (ledger::ENTRY_GROUP_HASH.to_owned(), json!(self.hash)),
            (ledger::POSTED_AT.to_owned(), json!(self.posted_at)),
            (
                ledger::REVERSES.to_owned(),
                self.reverses.map_or(Value::Null, |id| json!(id.to_string())),
            ),
        ])
    }
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), canonical(v)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

/// The content hash of a posting's entries (R14): SHA-256 of their canonical JSON, in order, without
/// null members. The caller hands each entry as it was asked for, never with system fields.
pub fn content_hash(entries: &[Value]) -> String {
    let entries: Vec<Value> = entries.iter().map(canonical).collect();
    let text = serde_json::to_string(&Value::Array(entries)).unwrap_or_default();
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether the plain decimal `amount` is zero.
fn is_zero(amount: &str) -> bool {
    !amount.is_empty() && amount.bytes().all(|b| matches!(b, b'0' | b'.' | b'-' | b'+'))
}

/// Stage 8 (R7): an entry's amount is never zero, at the amount's pointer.
pub fn validate_record(collection: &core_model::Collection, body: &Record) -> Vec<FieldError> {
    let Some(ledger) = &collection.ledger else {
        return Vec::new();
    };
    let amount = match body.get(&ledger.amount) {
        Some(Value::String(text)) => Some(text.as_str()),
        Some(value) => wire_members(value).map(|(amount, _)| amount),
        None => None,
    };
    if amount.is_some_and(is_zero) {
        vec![FieldError::new(
            &ledger.amount,
            ZERO_AMOUNT,
            "An entry's amount is never zero: post nothing, or a contrary entry",
        )]
    } else {
        Vec::new()
    }
}

/// The ledger's balance check, registered once in `main()` (CLAUDE.md rule 6).
#[derive(Clone)]
pub struct LedgerGroupCheck {
    settings: kn_settings::Settings,
}

impl LedgerGroupCheck {
    /// A check reading `ledger.max-group-entries` from `settings`.
    pub fn new(settings: kn_settings::Settings) -> Self {
        Self { settings }
    }

    async fn limit(&self, tx: &TenantTx<'_>) -> u64 {
        match self.settings.tenant(tx.tenant()).await {
            Ok(view) => view.u64_or(MAX_GROUP_ENTRIES, DEFAULT_MAX_GROUP_ENTRIES),
            Err(_) => DEFAULT_MAX_GROUP_ENTRIES,
        }
    }
}

fn db(error: sqlx::Error) -> Refusal {
    Refusal::group(WriteError::from(error))
}

impl GroupCheck for LedgerGroupCheck {
    fn name(&self) -> &'static str {
        "ledger-balance"
    }

    fn check<'a>(&'a self, tx: &'a mut TenantTx<'_>, touched: &'a [Touched]) -> BoxFuture<'a, Result<(), Refusal>> {
        Box::pin(async move {
            let mut by_collection: BTreeMap<&str, Vec<&Touched>> = BTreeMap::new();
            for t in touched.iter().filter(|t| t.change == Change::Add) {
                by_collection.entry(t.collection.as_str()).or_default().push(t);
            }
            let limit = self.limit(tx).await;
            for (name, records) in by_collection {
                let collection = match definition::load_by_name(tx, name, false).await {
                    Ok(Some(collection)) => collection,
                    Ok(None) => continue,
                    Err(error) => return Err(Refusal::group(WriteError::from(error))),
                };
                let Some(spec) = &collection.ledger else {
                    continue;
                };
                let column = |field: &str| -> Result<String, Refusal> {
                    collection.field(field).map(|f| f.column.clone()).ok_or_else(|| {
                        Refusal::group(WriteError::Internal(format!("ledger field '{field}' is missing")))
                    })
                };
                let key_column = column(ledger::POSTING_KEY)?;
                let amount_column = column(&spec.amount)?;
                let currency_column = core_storage::plan::money_currency_column(&amount_column);
                let table = tx.user_table(name).map_err(|e| Refusal::group(e.into()))?.quoted();
                let ids: Vec<Uuid> = records.iter().filter_map(|t| Uuid::parse_str(&t.id).ok()).collect();
                // The touched entries' nodes and keys.
                let mut qb = QueryBuilder::new(format!(
                    "SELECT id, org_node_id, \"{key_column}\" FROM {table} WHERE \"tenant_id\" = "
                ));
                qb.push_bind(tx.tenant().as_uuid());
                qb.push(" AND id = ANY(");
                qb.push_bind(ids);
                qb.push(")");
                let rows: Vec<(Uuid, Uuid, Option<String>)> =
                    qb.build_query_as().fetch_all(tx.conn()).await.map_err(db)?;
                let mut groups: BTreeMap<String, BTreeSet<Uuid>> = BTreeMap::new();
                for (id, node, key) in &rows {
                    match key {
                        // A single create outside a posting is a group of one: it cannot balance.
                        None => {
                            let operation = records
                                .iter()
                                .find(|t| Uuid::parse_str(&t.id).ok() == Some(*id))
                                .map_or(0, |t| t.operation);
                            return Err(Refusal::at(operation, WriteError::ledger_unbalanced(None, Vec::new())));
                        }
                        Some(key) => {
                            groups.entry(key.clone()).or_default().insert(*node);
                        }
                    }
                }
                for (key, nodes) in groups {
                    if nodes.len() > 1 {
                        let operation = rows
                            .iter()
                            .find(|(_, _, k)| k.as_deref() == Some(key.as_str()))
                            .and_then(|(id, ..)| records.iter().find(|t| Uuid::parse_str(&t.id).ok() == Some(*id)))
                            .map(|t| t.operation);
                        let error = WriteError::field(FieldError::new(
                            ledger::POSTING_KEY,
                            GROUP_NODE,
                            "All entries of a group are at one org node",
                        ));
                        return Err(operation.map_or_else(
                            || Refusal::group(WriteError::Validation(Vec::new())),
                            |op| Refusal::at(op, error),
                        ));
                    }
                    let node = nodes.into_iter().next().unwrap_or_default();
                    let mut qb = QueryBuilder::new(format!(
                        "SELECT \"{currency_column}\"::text, sum(\"{amount_column}\")::text, count(*) OVER () \
                         FROM {table} WHERE \"tenant_id\" = "
                    ));
                    qb.push_bind(tx.tenant().as_uuid());
                    qb.push(" AND org_node_id = ");
                    qb.push_bind(node);
                    qb.push(format!(" AND \"{key_column}\" = "));
                    qb.push_bind(key.clone());
                    qb.push(format!(" GROUP BY \"{currency_column}\""));
                    let sums: Vec<(Option<String>, Option<String>, i64)> =
                        qb.build_query_as().fetch_all(tx.conn()).await.map_err(db)?;
                    let mut count = 0u64;
                    let mut imbalance = Vec::new();
                    let mut total = 0i64;
                    for (currency, sum, _) in &sums {
                        let minor: i64 = sum.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0);
                        total += 1;
                        if minor != 0 {
                            let code = currency.clone().unwrap_or_default();
                            let exponent = collection
                                .currencies
                                .as_ref()
                                .and_then(|table| table.exponent(code.trim()))
                                .unwrap_or(2);
                            imbalance.push(to_wire(
                                &Money {
                                    minor,
                                    currency: code.trim().to_owned(),
                                },
                                exponent,
                            ));
                        }
                    }
                    let _ = total;
                    // The group's size: every entry at this node under the key.
                    let mut qb = QueryBuilder::new(format!("SELECT count(*) FROM {table} WHERE \"tenant_id\" = "));
                    qb.push_bind(tx.tenant().as_uuid());
                    qb.push(" AND org_node_id = ");
                    qb.push_bind(node);
                    qb.push(format!(" AND \"{key_column}\" = "));
                    qb.push_bind(key.clone());
                    let size: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await.map_err(db)?;
                    count += u64::try_from(size).unwrap_or(0);
                    if !imbalance.is_empty() {
                        return Err(Refusal::group(WriteError::ledger_unbalanced(Some(&key), imbalance)));
                    }
                    if count > limit {
                        return Err(Refusal::group(WriteError::field(
                            FieldError::new(
                                ledger::POSTING_KEY,
                                "maxItems",
                                format!("A group holds at most {limit} entries ({MAX_GROUP_ENTRIES})"),
                            )
                            .with_meta(Map::from_iter([("limit".to_owned(), json!(limit))])),
                        )));
                    }
                }
            }
            Ok(())
        })
    }
}
