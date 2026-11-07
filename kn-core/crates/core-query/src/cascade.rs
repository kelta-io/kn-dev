//! The cascade of a delete (spec p1/08 C22, Q12). The records a `MASTER_DETAIL` chain deletes
//! with the record, and the `LOOKUP`s that point at any of them, are collected first, from the
//! field rows (every active user collection of the tenant), bounded by
//! `query.cascade.max-records`. Then they are locked in (collection, id) order, the lookups of
//! records that survive are cleared through the pipeline (`updatedAt`, `updatedBy`, one
//! `record.updated` each), and the children are deleted through the pipeline, deepest first
//! (one `record.deleted` each). The database's own `ON DELETE` actions stay as the backstop.
//!
//! System collections keep their own delete guards (spec p1/03, p1/07); a cascade reaches user
//! tables only, where every cascading foreign key comes from a field row (spec p1/07).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::Relationship;
use core_metadata::store::{Record, Tx};
use core_metadata::{Admissions, Pipeline, Request};
use core_model::Collection;
use core_storage::definition;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::engine::{Write, read_error, rows, write_error};
use crate::error::EngineError;
use crate::sql::{self, Source};

/// What a delete takes with it.
#[derive(Debug, Default)]
struct Plan {
    /// The records to delete, by collection, in the order found (parents before children).
    deleted: Vec<(String, Uuid)>,
    /// The records whose reference fields are cleared.
    cleared: BTreeMap<(String, Uuid), BTreeSet<String>>,
    /// The plan followed a reference hidden from the caller (spec p2/24 §7).
    crossed_hidden: bool,
}

impl Plan {
    fn size(&self) -> usize {
        self.deleted.len() + self.cleared.len()
    }

    /// The counts by collection; none when they would count through a hidden reference.
    fn counts(&self) -> Map<String, Value> {
        if self.crossed_hidden {
            return Map::new();
        }
        let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
        for (collection, _) in &self.deleted {
            *counts.entry(collection).or_default() += 1;
        }
        for (collection, _) in self.cleared.keys() {
            *counts.entry(collection).or_default() += 1;
        }
        counts
            .into_iter()
            .map(|(k, v)| (k.to_owned(), Value::from(v)))
            .collect()
    }
}

/// The active user collections of the transaction's tenant that reference anything.
async fn referrers(pipeline: &Pipeline, tx: &mut TenantTx<'_>) -> Result<Vec<Collection>, EngineError> {
    let all = definition::load_all(tx).await.map_err(EngineError::internal)?;
    let mut collections = Vec::new();
    for user in all.into_iter().filter(|c| c.active) {
        if user.fields.iter().all(|f| f.reference_target.is_none()) {
            continue;
        }
        let collection = user
            .resolve(pipeline.registry())
            .map_err(|problems| EngineError::internal(problems.join("; ")))?;
        collections.push(collection);
    }
    Ok(collections)
}

async fn ids(
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    select: &sea_query::SelectStatement,
) -> Result<Vec<Uuid>, EngineError> {
    let found = rows(tx, select).await.map_err(|e| read_error(collection, e))?;
    found
        .iter()
        .map(|s| Uuid::parse_str(s).map_err(EngineError::internal))
        .collect()
}

/// Collects what deleting `id` of `root` takes with it, at most `max` records.
async fn collect(
    tx: &mut TenantTx<'_>,
    request: &Request<'_>,
    users: &[Collection],
    root: &Collection,
    id: Uuid,
    max: u64,
) -> Result<Plan, EngineError> {
    let mut plan = Plan::default();
    let mut seen: BTreeSet<(String, Uuid)> = BTreeSet::from([(root.name().to_owned(), id)]);
    let mut queue: Vec<(String, Vec<Uuid>)> = vec![(root.name().to_owned(), vec![id])];
    let too_large = |plan: &Plan| u64::try_from(plan.size()).unwrap_or(u64::MAX) > max;
    while let Some((target, parents)) = queue.pop() {
        for user in users {
            for field in user.fields.iter().filter(|f| f.target() == Some(target.as_str())) {
                let source = Source::of(tx, user).map_err(|e| read_error(user, e))?;
                let found = ids(tx, user, &sql::referrers(&source, &field.column, &parents)).await?;
                if found.is_empty() {
                    continue;
                }
                plan.crossed_hidden |= !found.is_empty() && request.hides(user.name(), field.name());
                if field.relationship() == Some(Relationship::MasterDetail) {
                    let new: Vec<Uuid> = found
                        .into_iter()
                        .filter(|child| seen.insert((user.name().to_owned(), *child)))
                        .collect();
                    plan.deleted
                        .extend(new.iter().map(|child| (user.name().to_owned(), *child)));
                    if !new.is_empty() {
                        queue.push((user.name().to_owned(), new));
                    }
                } else {
                    for referrer in found {
                        plan.cleared
                            .entry((user.name().to_owned(), referrer))
                            .or_default()
                            .insert(field.name().to_owned());
                    }
                }
                if too_large(&plan) {
                    return Err(EngineError::CascadeTooLarge {
                        id: id.to_string(),
                        limit: max,
                        counts: plan.counts(),
                    });
                }
            }
        }
    }
    // A record that is itself deleted gets only its `record.deleted`.
    plan.cleared.retain(|key, _| !seen.contains(key));
    Ok(plan)
}

/// The caller's admissions for a child of the cascade, exempting exactly the references the plan
/// clears (spec p2/24 → Writer ownership). `None` for a request without field admission.
fn cascaded(request: &Request<'_>, collection: &str, exempt: &[String]) -> Result<Option<Admissions>, EngineError> {
    request
        .admissions()
        .map(|admissions| admissions.with_cascade(collection, exempt))
        .transpose()
        .map_err(EngineError::Write)
}

/// `request` under the child's admissions.
fn child_request<'a>(request: &Request<'a>, admissions: Option<&'a Admissions>) -> Request<'a> {
    match admissions {
        Some(admissions) => (*request).under(admissions),
        None => *request,
    }
}

/// Runs the cascade of deleting `id` of `root`: what it deleted and cleared, as receipts to
/// commit with the delete.
pub async fn run(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    request: &Request<'_>,
    root: &Collection,
    id: Uuid,
    max: u64,
) -> Result<Vec<PendingReceipt>, EngineError> {
    let users = referrers(pipeline, tx).await?;
    if users.is_empty() {
        return Ok(Vec::new());
    }
    let plan = collect(tx, request, &users, root, id, max).await?;
    if plan.size() == 0 {
        return Ok(Vec::new());
    }
    let by_name = |name: &str| users.iter().find(|c| c.name() == name);
    // Lock every record in (collection, id) order.
    let mut locked: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    for (collection, record) in plan.deleted.iter().chain(plan.cleared.keys()) {
        locked.entry(collection.as_str()).or_default().push(*record);
    }
    for (name, ids_of) in &mut locked {
        ids_of.sort_unstable();
        if let Some(collection) = by_name(name) {
            let source = Source::of(tx, collection).map_err(|e| read_error(collection, e))?;
            ids(tx, collection, &sql::lock(&source, ids_of)).await?;
        }
    }
    let mut pending = Vec::new();
    for ((name, record), fields) in &plan.cleared {
        let Some(collection) = by_name(name) else { continue };
        let body: Record = fields.iter().map(|f| (f.clone(), Value::Null)).collect();
        let raw = record.to_string();
        let exempt: Vec<String> = fields.iter().cloned().collect();
        let admissions = cascaded(request, name, &exempt)?;
        let child = child_request(request, admissions.as_ref());
        let written = pipeline
            .update(&mut Tx::Tenant(tx), &child, collection, *record, body.clone())
            .await
            .map_err(|e| write_error(collection, Write::Update, &body, Some(&raw), e))?;
        pending.extend(written.pending);
    }
    for (name, record) in plan.deleted.iter().rev() {
        let Some(collection) = by_name(name) else { continue };
        let raw = record.to_string();
        let admissions = cascaded(request, name, &[])?;
        let child = child_request(request, admissions.as_ref());
        let written = pipeline
            .delete(&mut Tx::Tenant(tx), &child, collection, *record, false)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &Record::new(), Some(&raw), e))?;
        pending.extend(written.pending);
    }
    Ok(pending)
}
