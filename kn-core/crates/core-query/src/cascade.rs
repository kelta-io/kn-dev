//! The cascade of a delete (spec p1/08 C22, Q12). The records a `MASTER_DETAIL` chain deletes
//! with the record, and the `LOOKUP`s that point at any of them, are collected first, from the
//! field rows (every active user collection of the tenant), bounded by
//! `query.cascade.max-records`. Then they are locked in (collection, id) order, the lookups of
//! records that survive are cleared through the pipeline (`updatedAt`, `updatedBy`, one
//! `record.updated` each), and the children are deleted through the pipeline, deepest first
//! (one `record.deleted` each). The database's own `ON DELETE` actions stay as the backstop.
//!
//! An API caller's cascade is judged whole (spec p2/25 → Cascades): after the lock and before any
//! write, the [`CascadeAuthority`] answers for every collection in the plan, and a row outside the
//! caller's scope refuses the delete with a `403` naming only the root.
//!
//! System collections keep their own delete guards (spec p1/03, p1/07); a cascade reaches user
//! tables only, where every cascading foreign key comes from a field row (spec p1/07).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::Relationship;
use core_metadata::admission::forbidden_detail;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Admissions, Pipeline, Request, UserAuthorization, WriteError};
use core_model::{Collection, Origin};
use core_storage::definition;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::engine::{Write, read_error, rows, write_error};
use crate::error::EngineError;
use crate::grammar::Condition;
use crate::scope::in_scope;
use crate::sql::{self, Source};

/// What a cascade asks of a collection in its plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CascadeAction {
    /// A row is deleted.
    Delete,
    /// A surviving row has a reference cleared.
    Edit,
}

/// The authority's answer for one collection.
#[derive(Clone, Debug, PartialEq)]
pub enum CascadeScope {
    /// No row.
    Deny,
    /// Every row.
    All,
    /// The rows matching these conditions.
    Rows(Vec<Condition>),
}

/// The caller's decisions on the collections of a cascade (spec p2/25 → Cascades). core-query
/// defines it, core-authz implements it and `main()` wires it. An `Engine` without one denies an
/// API caller.
pub trait CascadeAuthority: std::fmt::Debug + Send + Sync {
    /// One answer per entry of `asks`, in order, for the request's `evidence`.
    fn decide<'a, 'db>(
        &'a self,
        tx: &'a mut TenantTx<'db>,
        evidence: Option<&'a dyn UserAuthorization>,
        asks: &'a [(&'a Collection, CascadeAction)],
    ) -> BoxFuture<'a, Result<Vec<CascadeScope>, EngineError>>;
}

/// An authority that answers `All`, for tests without a bundle.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug)]
pub struct OpenCascadeAuthority;

#[cfg(any(test, feature = "testing"))]
impl CascadeAuthority for OpenCascadeAuthority {
    fn decide<'a, 'db>(
        &'a self,
        _tx: &'a mut TenantTx<'db>,
        _evidence: Option<&'a dyn UserAuthorization>,
        asks: &'a [(&'a Collection, CascadeAction)],
    ) -> BoxFuture<'a, Result<Vec<CascadeScope>, EngineError>> {
        Box::pin(async move { Ok(vec![CascadeScope::All; asks.len()]) })
    }
}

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

/// The active user collections that may point at the root or a cascading child.
async fn referrers(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    root: &Collection,
) -> Result<Vec<Collection>, EngineError> {
    let registry = pipeline.registry();
    let candidates = if root.origin == Origin::User {
        let master_detail_types: Vec<&str> = registry
            .catalog()
            .entries()
            .filter(|entry| entry.relationship == Some(Relationship::MasterDetail))
            .map(|entry| entry.key.as_str())
            .collect();
        definition::cascade_referrers(tx, root.name(), &master_detail_types).await
    } else {
        // System roots can have implicit inbound audit references in resolved user definitions.
        definition::load_all(tx).await
    }
    .map_err(EngineError::internal)?;
    let mut collections = Vec::new();
    for user in candidates.into_iter().filter(|c| c.active) {
        if user.fields.iter().all(|f| f.reference_target.is_none()) {
            continue;
        }
        let collection = user
            .resolve(registry)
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
    let found = rows(tx, collection, select)
        .await
        .map_err(|e| read_error(collection, e))?;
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
            // Kn-dev spec p9/03 R30: a record's `orgNode` is never cleared by a cascade; the
            // node's delete guard refuses while records sit there.
            let referencing = user
                .fields
                .iter()
                .filter(|f| f.target() == Some(target.as_str()) && f.name() != core_model::tree::ORG_NODE_FIELD);
            for field in referencing {
                let source = Source::of(tx, user).map_err(|e| read_error(user, e))?;
                let found = ids(tx, user, &sql::referrers(&source, &field.column, &parents)).await?;
                if found.is_empty() {
                    continue;
                }
                plan.crossed_hidden |= !found.is_empty() && request.hides(user.name(), field.name());
                // Kn-dev spec p10/04 R5: an entry is neither cleared nor deleted, so a record
                // a ledger entry references stays: `409 IN_USE` naming the ledger.
                if user.ledger.is_some() {
                    return Err(EngineError::Write(WriteError::Conflict {
                        code: "IN_USE",
                        detail: format!(
                            "Record '{id}' is referenced by entries of ledger '{}' and cannot be deleted",
                            user.name()
                        ),
                        meta: serde_json::Map::from_iter([(
                            "dependants".to_owned(),
                            serde_json::json!([{"collection": user.name(), "field": field.name()}]),
                        )]),
                    }));
                }
                if field.relationship() == Some(Relationship::MasterDetail) {
                    let new: Vec<Uuid> = found
                        .into_iter()
                        .filter(|child| seen.insert((user.name().to_owned(), *child)))
                        .collect();
                    // Kn-dev spec p10/04 R27: a record that holds a gapless number is never
                    // deleted, a cascade included.
                    if !new.is_empty()
                        && let Some(retained) = user
                            .fields
                            .iter()
                            .find(|f| f.spec.auto_number.as_ref().is_some_and(|a| a.gapless))
                    {
                        return Err(EngineError::Write(WriteError::number_retained(retained.name())));
                    }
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
fn cascaded(
    request: &Request<'_>,
    collection: &str,
    exempt: &[String],
    deleted: &[String],
) -> Result<Option<Admissions>, EngineError> {
    request
        .admissions()
        .map(|admissions| admissions.with_cascade(collection, exempt, deleted))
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

/// The root-only refusal of a cascade (spec p2/25 C16): no id or count of the children.
fn refused(root: &Collection) -> EngineError {
    EngineError::Write(WriteError::Forbidden(forbidden_detail("delete", root.name())))
}

/// The authority's answers for `asks`; an API caller of an engine without one is denied.
async fn decided(
    authority: Option<&dyn CascadeAuthority>,
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    asks: &[(&Collection, CascadeAction)],
) -> Result<Vec<CascadeScope>, EngineError> {
    match authority {
        Some(authority) => authority.decide(tx, pipeline.user_evidence(), asks).await,
        None => Ok(vec![CascadeScope::Deny; asks.len()]),
    }
}

/// `CASCADE_TOO_LARGE` carries its counts only when the caller's `delete` is `All` on the root and
/// on every collection counted, so a member cannot count rows they cannot see under their own
/// record.
async fn bounded(
    authority: Option<&dyn CascadeAuthority>,
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    users: &[Collection],
    root: &Collection,
    counts: Map<String, Value>,
) -> Result<Map<String, Value>, EngineError> {
    let mut asks = vec![(root, CascadeAction::Delete)];
    for name in counts.keys() {
        match users.iter().find(|c| c.name() == name) {
            Some(collection) => asks.push((collection, CascadeAction::Delete)),
            None => return Ok(Map::new()),
        }
    }
    let answers = decided(authority, pipeline, tx, &asks).await?;
    let all = answers.iter().all(|answer| *answer == CascadeScope::All);
    Ok(if all { counts } else { Map::new() })
}

/// Drops the cleared references that no longer point into the deleted set: a value re-pointed
/// before the lock survives, for every caller. The authority then judges only what remains.
async fn still_pointing(
    tx: &mut TenantTx<'_>,
    users: &[Collection],
    root: &Collection,
    id: Uuid,
    plan: &mut Plan,
) -> Result<(), EngineError> {
    let mut set: BTreeSet<(&str, String)> = plan
        .deleted
        .iter()
        .map(|(name, record)| (name.as_str(), record.to_string()))
        .collect();
    set.insert((root.name(), id.to_string()));
    let mut kept = BTreeMap::new();
    for ((name, record), fields) in &plan.cleared {
        let Some(collection) = users.iter().find(|c| c.name() == name) else {
            continue;
        };
        let stored = store::find(&mut Tx::Tenant(tx), collection, *record, false)
            .await
            .map_err(|e| write_error(collection, Write::Update, &Record::new(), Some(&record.to_string()), e))?;
        let Some(stored) = stored else { continue };
        let remaining: BTreeSet<String> = fields
            .iter()
            .filter(|field| {
                let target = collection.field(field).and_then(|f| f.target());
                let value = stored.get(field.as_str()).and_then(Value::as_str);
                target
                    .zip(value)
                    .is_some_and(|(target, value)| set.contains(&(target, value.to_owned())))
            })
            .cloned()
            .collect();
        if !remaining.is_empty() {
            kept.insert((name.clone(), *record), remaining);
        }
    }
    plan.cleared = kept;
    Ok(())
}

/// The judgement of a locked plan (spec p2/25 → Cascades): every row to delete in the caller's
/// delete scope, `edit` held on every survivor's collection, and for a narrowed caller no
/// `required` reference to clear. Any failure is the one root-only refusal.
async fn judged(
    authority: Option<&dyn CascadeAuthority>,
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    users: &[Collection],
    root: &Collection,
    plan: &Plan,
) -> Result<(), EngineError> {
    let by_name = |name: &str| users.iter().find(|c| c.name() == name);
    let deleting: BTreeSet<&str> = plan.deleted.iter().map(|(name, _)| name.as_str()).collect();
    let clearing: BTreeSet<&str> = plan.cleared.keys().map(|(name, _)| name.as_str()).collect();
    let mut asks = vec![(root, CascadeAction::Delete)];
    asks.extend(
        deleting
            .iter()
            .filter_map(|name| by_name(name).map(|c| (c, CascadeAction::Delete))),
    );
    asks.extend(
        clearing
            .iter()
            .filter_map(|name| by_name(name).map(|c| (c, CascadeAction::Edit))),
    );
    let answers = decided(authority, pipeline, tx, &asks).await?;
    if answers.len() != asks.len() || answers.contains(&CascadeScope::Deny) {
        return Err(refused(root));
    }
    let narrowed = answers.iter().any(|answer| *answer != CascadeScope::All);
    let scope_of = |name: &str| {
        asks.iter()
            .zip(&answers)
            .find(|((collection, action), _)| collection.name() == name && *action == CascadeAction::Delete)
            .map(|(_, answer)| answer)
    };
    for (name, record) in &plan.deleted {
        let (Some(collection), Some(CascadeScope::Rows(conditions))) = (by_name(name), scope_of(name)) else {
            continue;
        };
        let stored = store::find(&mut Tx::Tenant(tx), collection, *record, false)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &Record::new(), Some(&record.to_string()), e))?;
        if !stored.is_some_and(|stored| in_scope(&stored, conditions)) {
            return Err(refused(root));
        }
    }
    if narrowed {
        for ((name, _), fields) in &plan.cleared {
            let required = |field: &String| {
                by_name(name)
                    .and_then(|collection| collection.field(field))
                    .is_some_and(|field| field.required)
            };
            if fields.iter().any(required) {
                return Err(refused(root));
            }
        }
    }
    Ok(())
}

/// Runs the cascade of deleting `id` of `root`: what it deleted and cleared, as receipts to
/// commit with the delete. `served` completes each member as the engine's resolve serves it (its
/// to-many relationships and authorization stamp), so the authority judges the collection the
/// bundle holds: a member read bare, without its to-many relationships, matches no bundle entry
/// and every decision on it would read as a bundle still converging.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    pipeline: &Pipeline,
    authority: Option<&dyn CascadeAuthority>,
    tx: &mut TenantTx<'_>,
    request: &Request<'_>,
    root: &Collection,
    id: Uuid,
    max: u64,
    served: &(dyn Fn(&mut Collection) + Send + Sync),
) -> Result<Vec<PendingReceipt>, EngineError> {
    let mut users = referrers(pipeline, tx, root).await?;
    if users.is_empty() {
        return Ok(Vec::new());
    }
    users.iter_mut().for_each(served);
    let api = request.actor.is_api_caller();
    let mut plan = match collect(tx, request, &users, root, id, max).await {
        Err(EngineError::CascadeTooLarge { id, limit, counts }) if api => {
            let counts = bounded(authority, pipeline, tx, &users, root, counts).await?;
            return Err(EngineError::CascadeTooLarge { id, limit, counts });
        }
        other => other?,
    };
    if plan.size() == 0 {
        return Ok(Vec::new());
    }
    let changed: BTreeSet<&str> = plan
        .deleted
        .iter()
        .chain(plan.cleared.keys())
        .map(|(name, _)| name.as_str())
        .collect();
    let changed: Vec<&str> = changed.into_iter().collect();
    let rollups = definition::cascade_rollups(tx, &changed)
        .await
        .map_err(EngineError::internal)?;
    for collection in &mut users {
        collection.rollups = rollups
            .iter()
            .filter(|rollup| rollup.spec.child_collection == collection.name())
            .cloned()
            .collect();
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
    still_pointing(tx, &users, root, id, &mut plan).await?;
    if api {
        judged(authority, pipeline, tx, &users, root, &plan).await?;
    }
    let mut set: Vec<String> = plan.deleted.iter().map(|(_, record)| record.to_string()).collect();
    set.push(id.to_string());
    let mut pending = Vec::new();
    for ((name, record), fields) in &plan.cleared {
        let Some(collection) = by_name(name) else { continue };
        let body: Record = fields.iter().map(|f| (f.clone(), Value::Null)).collect();
        let raw = record.to_string();
        let exempt: Vec<String> = fields.iter().cloned().collect();
        let admissions = cascaded(request, name, &exempt, &set)?;
        // Spec p2/26 C6: clearing a reference keeps integrity; it is no edit a rule judges.
        let child = child_request(request, admissions.as_ref()).keeping_integrity();
        let written = pipeline
            .update(&mut Tx::Tenant(tx), &child, collection, *record, body.clone())
            .await
            .map_err(|e| write_error(collection, Write::Update, &body, Some(&raw), e))?;
        pending.extend(written.pending);
    }
    // Spec p2/27: a deleted child skips stage 10c; each surviving parent is recomputed once below.
    let mut watched: BTreeMap<&str, core_metadata::rollups::Parents> = BTreeMap::new();
    for (name, record) in plan.deleted.iter().rev() {
        let Some(collection) = by_name(name) else { continue };
        let raw = record.to_string();
        let admissions = cascaded(request, name, &[], &[])?;
        let child = child_request(request, admissions.as_ref()).in_cascade();
        let written = pipeline
            .delete(&mut Tx::Tenant(tx), &child, collection, *record, false)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &Record::new(), Some(&raw), e))?;
        watched
            .entry(name)
            .or_default()
            .extend(core_metadata::rollups::parents_of(
                collection,
                Some(&written.record),
                None,
            ));
        pending.extend(written.pending);
    }
    let gone: BTreeSet<(&str, Uuid)> = plan
        .deleted
        .iter()
        .map(|(name, id)| (name.as_str(), *id))
        .chain([(root.name(), id)])
        .collect();
    for (name, mut parents) in watched {
        let Some(collection) = by_name(name) else { continue };
        parents.retain(|(parent, id)| !gone.contains(&(parent.as_str(), *id)));
        let receipts = pipeline
            .maintain_rollups(&mut Tx::Tenant(tx), request, collection, parents)
            .await
            .map_err(|e| write_error(collection, Write::Delete, &Record::new(), None, e))?;
        pending.extend(receipts);
    }
    Ok(pending)
}
