//! Who reads a document (kn-dev spec p6/12 C24): a reader of its record who could read
//! everything it shows. One decision serves every document route and every row of the list:
//! (1) the record's read decision as a `GET` of it gets it; (2) the reader's field visibility
//! of every field the document used, and read access to each one's collection; (3) the
//! reader's read scope on every record it used, of every collection the reader does not read
//! unrestricted.

use std::collections::{BTreeMap, BTreeSet};

use core_api::error::ApiError;
use core_api::{Gate, Operation};
use core_authz::RecordGate;
use core_authz::records::{Identity, RecordCaller};
use core_model::Collection;
use core_query::{Engine, EngineError, Fresh, ReadScope};
use kn_db::TenantTx;
use uuid::Uuid;

use super::store::{self, FieldUsed, Row};

/// The reader: who reads, and the engine that resolves collections as they may see them.
pub(crate) struct Reader<'a> {
    pub(crate) gate: &'a RecordGate,
    pub(crate) caller: &'a RecordCaller,
    pub(crate) engine: Engine,
}

/// One document's decision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Decision {
    /// The record's read decision (1).
    pub(crate) record: bool,
    /// Something the reader may not read: a hidden field, a collection or a record out of scope.
    pub(crate) denied: bool,
    /// Something the document used that no longer exists: a field, a collection or a record.
    pub(crate) missing: bool,
}

impl Decision {
    /// Whether the reader reads the document (C24).
    pub(crate) fn reads(self) -> bool {
        self.record && !self.denied && !self.missing
    }
}

/// A collection as the reader resolves it, and the reader's read scope on it: `None` when it
/// does not exist (`Some(None)` for a collection the reader may not read).
type Scoped = Option<Option<(Collection, ReadScope)>>;

/// The per-request cache of collections and read scopes.
#[derive(Default)]
struct Scopes(BTreeMap<String, Scoped>);

impl Scopes {
    async fn get(&mut self, reader: &Reader<'_>, tx: &mut TenantTx<'_>, name: &str) -> Result<&Scoped, ApiError> {
        if !self.0.contains_key(name) {
            let scoped = match reader.engine.resolve(tx, name, Fresh::Registry).await {
                Err(EngineError::CollectionNotFound(_)) => None,
                Err(e) => return Err(e.into()),
                Ok(resolved) => {
                    let collection = resolved.collection;
                    match reader
                        .gate
                        .access(reader.caller, tx, &collection, Operation::Read)
                        .await
                    {
                        Ok(scope) => Some(Some((collection, scope))),
                        Err(e) if e.is_denial() => Some(None),
                        Err(e) => return Err(e),
                    }
                }
            };
            self.0.insert(name.to_owned(), scoped);
        }
        Ok(&self.0[name])
    }
}

/// The name of `used` in `collection` now: by its `field` row when it has one (a rename keeps
/// it), else by name; `None` when it no longer exists.
fn current_name<'c>(collection: &'c Collection, used: &FieldUsed) -> Option<&'c str> {
    match used.field_id {
        Some(id) => collection
            .fields
            .iter()
            .find(|field| field.id == Some(id))
            .map(core_model::Field::name),
        None => collection.field(&used.field).map(core_model::Field::name),
    }
}

/// C24's decision on each of `documents`, in `tx` (the reader's read transaction).
///
/// # Errors
/// A database or gate error.
pub(crate) async fn decide(
    reader: &Reader<'_>,
    tx: &mut TenantTx<'_>,
    documents: &[Row],
) -> Result<Vec<Decision>, ApiError> {
    let mut scopes = Scopes::default();
    let ids: Vec<Uuid> = documents.iter().map(|d| d.id).collect();
    let internal = |e: sqlx::Error| ApiError::internal(&e);
    let mut fields: BTreeMap<Uuid, Vec<FieldUsed>> = BTreeMap::new();
    for (document, field) in store::fields_of(tx, &ids).await.map_err(internal)? {
        fields.entry(document).or_default().push(field);
    }
    let mut records: BTreeMap<Uuid, BTreeMap<String, BTreeSet<Uuid>>> = BTreeMap::new();
    for (document, collection, record) in store::records_of(tx, &ids).await.map_err(internal)? {
        records
            .entry(document)
            .or_default()
            .entry(collection)
            .or_default()
            .insert(record);
    }
    let mut decisions = Vec::with_capacity(documents.len());
    for document in documents {
        let mut decision = Decision::default();
        // (1) the record's read decision.
        match scopes.get(reader, tx, &document.collection).await?.clone() {
            None => decision.missing = true,
            Some(None) => decision.denied = true,
            Some(Some((collection, scope))) => {
                decision.record = reader
                    .engine
                    .readable(tx, &collection, &scope, document.record)
                    .await
                    .map_err(ApiError::from)?;
            }
        }
        if !decision.record {
            decisions.push(decision);
            continue;
        }
        // (2) every field used.
        for used in fields.get(&document.id).into_iter().flatten() {
            match scopes.get(reader, tx, &used.collection).await? {
                None => decision.missing = true,
                Some(None) => decision.denied = true,
                Some(Some((collection, scope))) => match current_name(collection, used) {
                    None => decision.missing = true,
                    Some(name) if scope.hides(collection, name) => decision.denied = true,
                    Some(_) => {}
                },
            }
        }
        // (3) every record used, of each collection the reader reads with a row condition.
        for (name, ids) in records.get(&document.id).into_iter().flatten() {
            let Some(Some((collection, scope))) = scopes.get(reader, tx, name).await?.clone() else {
                // A collection gone, or one the reader may not read.
                match scopes.get(reader, tx, name).await? {
                    None => decision.missing = true,
                    _ => decision.denied = true,
                }
                continue;
            };
            if scope.is_all() {
                continue;
            }
            let wanted: Vec<Uuid> = ids.iter().copied().collect();
            let admitted: BTreeSet<Uuid> = reader
                .engine
                .labels(tx, &collection, &scope, &wanted, None)
                .await
                .map_err(ApiError::from)?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            for id in wanted.iter().filter(|id| !admitted.contains(id)) {
                let exists = core_metadata::store::exists(&mut core_metadata::store::Tx::Tenant(tx), &collection, *id)
                    .await
                    .map_err(ApiError::from)?;
                if exists {
                    decision.denied = true;
                } else {
                    decision.missing = true;
                }
            }
        }
        decisions.push(decision);
    }
    forms(reader, tx, documents, &mut decisions).await?;
    Ok(decisions)
}

/// Kn-dev spec p6/17 R28 (b): a signed form's PDF is read by its signer while they read the
/// record, and by another reader only with the `readPermission` of the version it was signed
/// under and of the template now.
async fn forms(
    reader: &Reader<'_>,
    tx: &mut TenantTx<'_>,
    documents: &[Row],
    decisions: &mut [Decision],
) -> Result<(), ApiError> {
    let ids: Vec<Uuid> = documents.iter().filter(|d| d.form.is_some()).map(|d| d.id).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let facts: BTreeMap<Uuid, crate::form_documents::store::ReadFacts> =
        crate::form_documents::store::read_facts(tx, &ids)
            .await
            .map_err(|e| ApiError::internal(&e))?
            .into_iter()
            .map(|facts| (facts.document, facts))
            .collect();
    let user = user_of(reader.caller).ok().map(|(user, _)| user);
    for (document, decision) in documents.iter().zip(decisions) {
        if document.form.is_none() {
            continue;
        }
        let Some(facts) = facts.get(&document.id) else {
            decision.denied = true;
            continue;
        };
        if user == Some(facts.signer) {
            decision.denied = false;
            decision.missing = false;
            continue;
        }
        for permission in &facts.permissions {
            if !reader.gate.permission_result(reader.caller, permission)? {
                decision.denied = true;
            }
        }
    }
    Ok(())
}

/// The reader of a document route: a user (`INTERNAL` or `PORTAL`, or a delegated caller acting
/// for one, C10), never a service principal or a guest; `403` otherwise.
pub(crate) fn user_of(caller: &RecordCaller) -> Result<(Uuid, Option<Uuid>), ApiError> {
    match caller {
        RecordCaller::User(principal) if matches!(principal.user_type.as_str(), "INTERNAL" | "PORTAL") => {
            Ok((principal.user_id, principal.via()))
        }
        RecordCaller::User(_) => Err(ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "only a user reads or generates documents",
        )),
        _ => Err(ApiError::unauthorized()),
    }
}

/// The identity's engine: collections as the caller's authorization resolves them.
pub(crate) fn engine_of(
    records: &core_api::RecordsState<RecordGate>,
    identity: &Identity,
    caller: &RecordCaller,
) -> Engine {
    let gate = records.gate();
    records
        .engine()
        .with_user_authorization(gate.authorization(identity, caller))
}
