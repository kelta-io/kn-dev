//! System definition rows belong to packages (C23, Q9): an API write to a `collections` row
//! with `systemCollection = true`, or to a `fields` row of such a collection, answers `403`
//! `FORBIDDEN`. Platform writes (`migrate`, package installs) pass. The guard is an ordinary
//! validator hook and delete guard, bound in `main()` like any other (C21). The same predicate
//! is the rows' ownership check, so their provenance is `platform` (spec p2/08).
//!
//! [`references`] holds the reference guards of every config type (spec p2/08).

pub mod references;

use std::sync::Arc;

use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::Value;
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, OwnershipCheck, Rows, StoredRead, Trigger, ValidatorHook};
use crate::store::{self, Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "system-definition-guard";

/// Refuses API writes to system definition rows.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDefinitionGuard;

impl SystemDefinitionGuard {
    /// Binds the guard to `collections` and `fields` (validator and delete guard).
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        let guard = Arc::new(Self);
        builder
            .validator(COLLECTIONS, NAME, guard.clone())
            .delete_guard(COLLECTIONS, NAME, guard.clone())
            .ownership(COLLECTIONS, NAME, guard.clone())
            .validator(FIELDS, NAME, guard.clone())
            .delete_guard(FIELDS, NAME, guard.clone())
            .ownership(FIELDS, NAME, guard)
    }

    async fn refuse_system(context: HookContext<'_>, tx: &mut Tx<'_, '_>, record: &Record) -> Result<(), WriteError> {
        if !context.actor.is_api_caller() {
            return Ok(());
        }
        let text = |record: &Record, name: &str| record.get(name).and_then(Value::as_str).map(str::to_owned);
        match context.collection.name() {
            COLLECTIONS => {
                if is_system(record) {
                    let name = text(record, "name").unwrap_or_default();
                    return Err(WriteError::Forbidden(format!(
                        "Collection '{name}' is defined by the core metadata package and cannot be changed through the API"
                    )));
                }
            }
            FIELDS => {
                let Some(collection_id) = text(record, "collectionId").and_then(|s| Uuid::parse_str(&s).ok()) else {
                    return Ok(());
                };
                let Some(collections) = context.registry.get(COLLECTIONS) else {
                    return Ok(());
                };
                if let Some(parent) = store::find(tx, collections, collection_id, false).await?
                    && is_system(&parent)
                {
                    let field = text(record, "name").unwrap_or_default();
                    let collection = text(&parent, "name").unwrap_or_default();
                    return Err(WriteError::Forbidden(format!(
                        "Field '{field}' on collection '{collection}' is a system definition and cannot be written \
                         through the API"
                    )));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// What [`SystemDefinitionGuard`] reads of a stored row of `collection` on `trigger`: the flag,
/// and for a field its parent's, and the names its refusal echoes.
fn stored_row_reads(collection: &Collection, trigger: &Trigger) -> Vec<StoredRead> {
    let mut reads = StoredRead::each(trigger, COLLECTIONS, &["systemCollection", "name"]);
    if collection.name() == FIELDS {
        reads.extend(StoredRead::each(trigger, FIELDS, &["collectionId", "name"]));
    }
    reads
}

fn is_system(record: &Record) -> bool {
    record.get("systemCollection").and_then(Value::as_bool) == Some(true)
}

impl OwnershipCheck for SystemDefinitionGuard {
    fn platform_owned(&self, record: &Record, rows: &dyn Rows) -> bool {
        if is_system(record) {
            return true;
        }
        // A field: its collection's row.
        record
            .get("collectionId")
            .and_then(Value::as_str)
            .and_then(|id| rows.get(COLLECTIONS, id))
            .is_some_and(is_system)
    }
}

impl ValidatorHook for SystemDefinitionGuard {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            // The stored row decides on update; a create has only the body.
            Self::refuse_system(context, tx, before.unwrap_or(after)).await?;
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let mut reads = stored_row_reads(collection, &Trigger::AnyUpdate);
        if collection.name() == FIELDS {
            // A create names its parent.
            reads.extend(StoredRead::each(
                &Trigger::Field("collectionId".into()),
                COLLECTIONS,
                &["systemCollection", "name"],
            ));
        }
        reads
    }
}

impl DeleteGuard for SystemDefinitionGuard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Self::refuse_system(context, tx, record).boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        stored_row_reads(collection, &Trigger::Delete)
    }
}

#[cfg(test)]
mod tests;
