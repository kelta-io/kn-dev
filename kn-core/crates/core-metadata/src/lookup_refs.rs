//! The graph edges of host calls (kn-dev spec p10/05 R12): a formula field or a derivation that
//! names a lookup table, one of its fields or a decision table keeps that item from being deleted
//! (`409 IN_USE`), the way a derivation keeps the field it reads (p8/16 R6).
//!
//! The edges are read from the stored expressions of the tenant's active fields, by literal name:
//! `LOOKUP` and `LOOKUPREQUIRED` name their table, result field and key fields as text literals, so
//! nothing needs the compiled form.

use std::sync::Arc;

use core_formula::{Engine, HostRef};
use core_storage::definition::{self, UserCollection};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::definitions::{tenant_tx, text, uuid};
use crate::error::WriteError;
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger};
use crate::store::{Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "lookup-refs";

/// What a delete takes away.
enum Taken<'a> {
    /// A collection, with every field.
    Table(&'a str),
    /// One field of a collection: as a result, or as a key.
    Field(&'a str, &'a str),
    /// A decision table.
    Decision(&'a str),
}

impl Taken<'_> {
    fn is_named_by(&self, reference: &HostRef) -> bool {
        match (self, reference) {
            (Taken::Table(table), HostRef::Lookup { table: named, .. }) => table == named,
            (
                Taken::Field(table, field),
                HostRef::Lookup {
                    table: named,
                    field: result,
                    keys,
                    ..
                },
            ) => table == named && (field == result || keys.iter().any(|key| key == field)),
            (Taken::Decision(table), HostRef::Decide { table: named }) => table == named,
            _ => false,
        }
    }

    fn describe(&self) -> String {
        match self {
            Taken::Table(table) => format!("collection '{table}'"),
            Taken::Field(table, field) => format!("field '{table}.{field}'"),
            Taken::Decision(table) => format!("decision table '{table}'"),
        }
    }
}

/// The expressions of one field that can call the host: its formula and its derivation.
fn expressions(field: &definition::UserField) -> impl Iterator<Item = &str> {
    field
        .attributes
        .formula
        .iter()
        .map(|f| f.expression.as_str())
        .chain(field.attributes.derive.iter().map(|d| d.expression.as_str()))
}

/// The `(collection, field)` of the active fields whose expressions name `taken`, other than the
/// fields of the collection being deleted (they go with it).
fn users(all: &[UserCollection], taken: &Taken<'_>, limits: core_formula::Limits) -> Vec<(String, String)> {
    let engine = Engine::default();
    let mut found = Vec::new();
    for collection in all.iter().filter(|c| c.active) {
        if matches!(taken, Taken::Table(name) if *name == collection.name) {
            continue;
        }
        for field in collection.fields.iter().filter(|f| f.active) {
            let named = expressions(field).any(|expression| {
                engine
                    .extract_host_refs(expression, limits)
                    .is_ok_and(|refs| refs.iter().any(|r| taken.is_named_by(r)))
            });
            if named {
                found.push((collection.name.clone(), field.name.clone()));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

fn in_use(what: &str, users: &[(String, String)]) -> WriteError {
    let dependants: Vec<Value> = users
        .iter()
        .map(
            |(collection, field)| json!({"type": "fields", "key": format!("{collection}.{field}"), "path": "/formula"}),
        )
        .collect();
    let named: Vec<String> = users.iter().take(5).map(|(c, f)| format!("{c}.{f}")).collect();
    let mut meta = Map::new();
    meta.insert("dependantCount".into(), json!(dependants.len()));
    meta.insert("dependants".into(), Value::Array(dependants));
    WriteError::Conflict {
        code: crate::guards::references::IN_USE,
        detail: format!("{what} is named by a lookup or decision in {}", named.join(", ")),
        meta,
    }
}

/// The delete guards of `collections`, `fields` and `decision-tables`.
struct Guard;

/// Binds the guard to the three types.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let guard = Arc::new(Guard);
    builder
        .delete_guard("collections", NAME, guard.clone())
        .delete_guard("fields", NAME, guard.clone())
        .delete_guard("decision-tables", NAME, guard)
}

impl DeleteGuard for Guard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(());
            }
            let all = definition::load_all(tenant_tx(tx)?).await?;
            let limits = crate::rules::stored_limits();
            let name = text(record, "name").unwrap_or_default();
            let taken = match context.collection.name() {
                "fields" => {
                    let Some(owner) = uuid(record, "collectionId").and_then(|id| all.iter().find(|c| c.id == id))
                    else {
                        return Ok(());
                    };
                    // A collection's own delete takes its fields with it.
                    if !owner.active {
                        return Ok(());
                    }
                    Taken::Field(&owner.name, name)
                }
                "decision-tables" => Taken::Decision(name),
                _ => Taken::Table(name),
            };
            let users = users(&all, &taken, limits);
            if users.is_empty() {
                Ok(())
            } else {
                Err(in_use(&taken.describe(), &users))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::Delete, "fields", &["collectionId", "name"]);
        reads.push(StoredRead::new(Trigger::Delete, "collections", "name"));
        reads.push(StoredRead::new(Trigger::Delete, "decision-tables", "name"));
        reads
    }
}
