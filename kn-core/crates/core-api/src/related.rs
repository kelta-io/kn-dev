//! The related records a page of records' formula fields read (kn-dev spec p8/40 R45, R47): one
//! statement per relationship path for the whole page, in the request's transaction, with the
//! caller's own read scope, before any formula runs. A row the response already read is not read
//! again. What cannot be read is a formula's `null` with an error, never the request's.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use core_formula::Diagnostic;
use core_metadata::formulas::CollectionFormulas;
use core_metadata::related::{NOT_READABLE, TIMEOUT, end_value, relationships};
use core_metadata::store::Record;
use core_query::Engine;
use core_query::include::Target;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value};
use tokio::time::Instant;
use uuid::Uuid;

use crate::error::ApiError;

/// Where the reads take a target's collection and the caller's scope of it.
pub(crate) trait Scopes: Send {
    /// The collection `name` with the caller's read scope; `None` when it is not served here, a
    /// `None` scope when the caller may not read it.
    fn scope<'a>(
        &'a mut self,
        tx: &'a mut TenantTx<'_>,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<Target>, ApiError>>;
}

/// One record's paths: the values of what was read, and why the others were not.
#[derive(Clone, Debug, Default)]
pub(crate) struct Row {
    /// Each path's value, under its text.
    pub values: Map<String, Value>,
    /// Each path that has none, with the error of a formula that reads it.
    pub failed: BTreeMap<String, &'static str>,
}

/// The formula error `code` (R45, R47): it names no record and no field.
pub(crate) fn failure(code: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        message: if code == TIMEOUT {
            "The related records could not be read in time".to_owned()
        } else {
            "A related record cannot be read".to_owned()
        },
        position: None,
    }
}

/// Where one record stands on one relationship path.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reached {
    /// The reference is empty: whatever is past it is null.
    Blank,
    /// The related record's id.
    Row(Uuid),
    /// It cannot be read.
    Not(&'static str),
}

/// The related rows of one response, by collection and id; `None` for one the caller cannot read
/// or that is gone, which are one answer (R47).
#[derive(Debug, Default)]
pub(crate) struct Reads {
    rows: BTreeMap<(String, Uuid), Option<Record>>,
    scopes: BTreeMap<String, Option<Target>>,
    until: Option<Instant>,
    timed_out: bool,
}

fn id_of(record: &Record) -> Option<Uuid> {
    uuid(record.get("id"))
}

fn uuid(value: Option<&Value>) -> Option<Uuid> {
    value.and_then(Value::as_str).and_then(|id| Uuid::try_parse(id).ok())
}

impl Reads {
    /// Rows of `collection` this response read with the caller's scope: reused, not read again.
    pub(crate) fn seed<'r>(&mut self, collection: &str, records: impl IntoIterator<Item = &'r Record>) {
        for record in records {
            if let Some(id) = id_of(record) {
                self.rows.insert((collection.to_owned(), id), Some(record.clone()));
            }
        }
    }

    /// The values of `names`, paths of `plan`, for each of `records`, in order.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn paths(
        &mut self,
        engine: &Engine,
        tx: &mut TenantTx<'_>,
        scopes: &mut dyn Scopes,
        plan: &CollectionFormulas,
        names: &BTreeSet<String>,
        records: &[&Record],
        timeout: Duration,
    ) -> Result<Vec<Row>, ApiError> {
        let mut found = vec![Row::default(); records.len()];
        // Every relationship path once, shortest first, so a parent is read before what is past it.
        let mut reached: BTreeMap<String, Vec<Reached>> = BTreeMap::new();
        let mut levels: BTreeMap<(usize, String), (String, String)> = BTreeMap::new();
        for name in names {
            let Some(steps) = plan.related().steps(name) else {
                // Not resolved: the definitions changed under the response. Fail closed (R46).
                for row in &mut found {
                    row.failed.insert(name.clone(), NOT_READABLE);
                }
                continue;
            };
            for (index, prefix) in relationships(name).enumerate() {
                if let (Some((_, field)), Some((target, _))) = (steps.get(index), steps.get(index + 1)) {
                    levels.insert((index, prefix.to_owned()), (field.clone(), target.clone()));
                }
            }
        }
        for ((_, prefix), (field, target)) in &levels {
            let parent = prefix.rsplit_once('.').map(|(parent, _)| parent);
            let mut at: Vec<Reached> = Vec::with_capacity(records.len());
            for (index, record) in records.iter().enumerate() {
                let holder = match parent {
                    None => Ok(Some(*record)),
                    Some(parent) => match reached.get(parent).and_then(|rows| rows.get(index)).copied() {
                        Some(Reached::Row(id)) => {
                            let owner = levels
                                .iter()
                                .find(|((_, name), _)| name == parent)
                                .map(|(_, (_, target))| target.clone())
                                .unwrap_or_default();
                            if self.hides(&owner, field) {
                                Err(Reached::Not(NOT_READABLE))
                            } else {
                                Ok(self.rows.get(&(owner, id)).and_then(Option::as_ref))
                            }
                        }
                        Some(other) => Err(other),
                        None => Err(Reached::Not(NOT_READABLE)),
                    },
                };
                at.push(match holder {
                    Err(stop) => stop,
                    Ok(None) => Reached::Not(NOT_READABLE),
                    Ok(Some(holder)) => uuid(holder.get(field)).map_or(Reached::Blank, Reached::Row),
                });
            }
            let ids: BTreeSet<Uuid> = at
                .iter()
                .filter_map(|reached| match reached {
                    Reached::Row(id) => Some(*id),
                    _ => None,
                })
                .collect();
            self.read(engine, tx, scopes, target, &ids, timeout).await?;
            for reached in &mut at {
                if let Reached::Row(id) = reached {
                    match self.rows.get(&(target.clone(), *id)) {
                        Some(Some(_)) => {}
                        Some(None) => *reached = Reached::Not(NOT_READABLE),
                        None => *reached = Reached::Not(if self.timed_out { TIMEOUT } else { NOT_READABLE }),
                    }
                }
            }
            reached.insert(prefix.clone(), at);
        }
        for name in names {
            let (Some((prefix, end)), Some(steps)) = (name.rsplit_once('.'), plan.related().steps(name)) else {
                continue;
            };
            let Some((target, _)) = steps.last() else { continue };
            for (index, row) in found.iter_mut().enumerate() {
                let value = match reached.get(prefix).and_then(|rows| rows.get(index)).copied() {
                    Some(Reached::Blank) => Ok(Value::Null),
                    Some(Reached::Row(id)) => match self.rows.get(&(target.clone(), id)) {
                        Some(Some(_)) if self.hides(target, end) => Err(NOT_READABLE),
                        Some(Some(record)) => Ok(self
                            .scopes
                            .get(target)
                            .and_then(Option::as_ref)
                            .and_then(|found| found.collection.field(end))
                            .map_or(Value::Null, |field| end_value(field, record))),
                        _ => Err(NOT_READABLE),
                    },
                    Some(Reached::Not(why)) => Err(why),
                    None => Err(NOT_READABLE),
                };
                match value {
                    Ok(value) => {
                        row.values.insert(name.clone(), value);
                    }
                    Err(why) => {
                        row.failed.insert(name.clone(), why);
                    }
                }
            }
        }
        Ok(found)
    }

    /// Whether the caller's scope of `target` leaves `field` out. The definition's own walk (R46)
    /// already took such a formula away; this keeps a race closed.
    fn hides(&self, target: &str, field: &str) -> bool {
        match self.scopes.get(target).and_then(Option::as_ref) {
            Some(Target {
                collection,
                scope: Some(scope),
            }) => scope.hides(collection, field) || !scope.admits_field(field),
            _ => true,
        }
    }

    /// Reads the rows `ids` of `target` not held yet, in one statement, within the time left.
    async fn read(
        &mut self,
        engine: &Engine,
        tx: &mut TenantTx<'_>,
        scopes: &mut dyn Scopes,
        target: &str,
        ids: &BTreeSet<Uuid>,
        timeout: Duration,
    ) -> Result<(), ApiError> {
        if ids.is_empty() {
            return Ok(());
        }
        let until = *self.until.get_or_insert_with(|| Instant::now() + timeout);
        if !self.scopes.contains_key(target) {
            let scope = scopes.scope(tx, target).await?;
            self.scopes.insert(target.to_owned(), scope);
        }
        let missing: Vec<Uuid> = ids
            .iter()
            .filter(|id| !self.rows.contains_key(&(target.to_owned(), **id)))
            .copied()
            .collect();
        if missing.is_empty() || self.timed_out {
            return Ok(());
        }
        let Some(Some(Target {
            collection,
            scope: Some(scope),
        })) = self.scopes.get(target)
        else {
            for id in missing {
                self.rows.insert((target.to_owned(), id), None);
            }
            return Ok(());
        };
        if Instant::now() >= until {
            self.timed_out = true;
            return Ok(());
        }
        let database = |error: kn_db::DbError| ApiError::from(core_metadata::WriteError::from(error));
        let savepoint = tx.savepoint().await.map_err(database)?;
        tx.bound_statements(Some(until)).await.map_err(database)?;
        tracing::debug!(target: "kn_core::related", collection = target, ids = missing.len(), "related read");
        match engine.by_ids(tx, collection, scope, &missing).await {
            Ok(records) => {
                tx.bound_statements(None).await.map_err(database)?;
                tx.release_savepoint(savepoint).await.map_err(database)?;
                for id in missing {
                    self.rows.insert((target.to_owned(), id), None);
                }
                self.seed(target, &records);
                Ok(())
            }
            Err(error) => {
                tx.rollback_to_savepoint(savepoint).await.map_err(database)?;
                tx.bound_statements(None).await.map_err(database)?;
                if Instant::now() < until {
                    return Err(error.into());
                }
                self.timed_out = true;
                Ok(())
            }
        }
    }
}
