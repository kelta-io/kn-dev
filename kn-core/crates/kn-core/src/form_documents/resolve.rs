//! What a form reads from its record (kn-dev spec p6/17 R9, R11, R15, R32): the signer, by a
//! labelled system read, and every value, as the signer and never as anyone else.

use std::collections::{BTreeMap, BTreeSet};

use core_api::Gate as _;
use core_api::error::ApiError;
use core_authz::records::Identity;
use core_documents::forms::values::{Filled, Found, Snapshot, file_name, filled, prefilled};
use core_documents::forms::{self, Form};
use core_documents::templates::Model;
use core_metadata::store::Tx;
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_settings::View;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use uuid::Uuid;

use super::{Forms, Request, db, seal, store};
use crate::documents::access::{self, Reader};
use crate::documents::generate::{self, Place};
use crate::documents::store::{FieldUsed, record_node, user_locale};

/// Where a signer path ends in a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reached {
    /// This user.
    User(Uuid),
    /// Nobody: an empty reference, or a path that no longer resolves.
    Nobody,
    /// A record on the way is not in the transaction's reach.
    Blocked,
}

/// Follows `path` from the record, hop by hop, with the transaction's own reach and no access
/// check: which user it is decides who signs, and is answered to nobody.
pub(crate) async fn walk(
    state: &Forms,
    tx: &mut TenantTx<'_>,
    model: &Model,
    collection: &str,
    record: Uuid,
    path: &str,
) -> Result<Reached, ApiError> {
    let registry = state.documents.records.engine().pipeline().registry();
    let Some(hops) = forms::signer_path(model, collection, path) else {
        return Ok(Reached::Nobody);
    };
    let mut id = record;
    for (name, field) in hops {
        let next: Option<Option<String>> = if let Some(system) = registry.get(&name) {
            core_metadata::store::find(&mut Tx::Tenant(tx), system, id, false)
                .await
                .map_err(ApiError::from)?
                .map(|row| row.get(&field).and_then(Value::as_str).map(str::to_owned))
        } else {
            let column = model
                .get(&name)
                .and_then(|c| c.own_field(&field))
                .map_or_else(|| core_storage::naming::column_name(&field), |f| f.spec.column_name());
            let table = tx.user_table(&name).map_err(|e| ApiError::internal(&e))?.quoted();
            let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT t.\"{}\"::text FROM {table} AS t WHERE t.tenant_id = ",
                column.replace('"', "\"\"")
            ));
            query
                .push_bind(tx.tenant().as_uuid())
                .push(" AND t.id = ")
                .push_bind(id);
            query.build_query_scalar().fetch_optional(tx.conn()).await.map_err(db)?
        };
        match next {
            None => return Ok(Reached::Blocked),
            Some(None) => return Ok(Reached::Nobody),
            Some(Some(text)) => match Uuid::try_parse(&text) {
                Ok(next) => id = next,
                Err(_) => return Ok(Reached::Nobody),
            },
        }
    }
    Ok(Reached::User(id))
}

/// A user with the assignment they act through at a node.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Acting {
    pub(crate) user: Uuid,
    /// The covering assignment, and the node it is at.
    pub(crate) assignment: Uuid,
    pub(crate) at: Uuid,
}

/// The record's node, its signer, and the user its writes run as.
#[derive(Clone, Copy, Debug)]
pub(crate) struct People {
    pub(crate) node: Uuid,
    /// Active, with an assignment that reaches the record.
    pub(crate) signer: Option<Acting>,
    /// The template's `runAs` when it is active and reaches the record's node.
    pub(crate) run_as: Option<Acting>,
}

async fn acting(tx: &mut TenantTx<'_>, user: Uuid, node: Uuid) -> Result<Option<Acting>, ApiError> {
    let Some((assignment, _)) = core_org_tree::hop::covering(tx, user, node).await.map_err(db)? else {
        return Ok(None);
    };
    Ok(store::assignment_node(tx, assignment)
        .await
        .map_err(db)?
        .map(|at| Acting { user, assignment, at }))
}

/// R9 and R22's people of `record`, in one labelled system read; `None` when the record is gone.
pub(crate) async fn people(
    state: &Forms,
    scope: &TenantScope,
    deadline: Instant,
    item: &Map<String, Value>,
    collection: &str,
    record: Uuid,
) -> Result<Option<People>, ApiError> {
    let records = &state.documents.records;
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:form-documents/signer"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.bound_statements(Some(deadline))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let model = Model::load(records.engine().pipeline().registry(), &mut Tx::Tenant(&mut tx))
        .await
        .map_err(ApiError::from)?;
    let Some(node) = record_node(&mut tx, collection, record).await.map_err(db)? else {
        return Ok(None);
    };
    let path = item.get("signer").and_then(Value::as_str).unwrap_or_default();
    let signer = match walk(state, &mut tx, &model, collection, record, path).await? {
        Reached::User(user) if store::active_person(&mut tx, user).await.map_err(db)? => {
            acting(&mut tx, user, node).await?
        }
        _ => None,
    };
    let run_as = match item.get("runAs").and_then(Value::as_str) {
        Some(email) => match store::active_user(&mut tx, email).await.map_err(db)? {
            Some(user) => acting(&mut tx, user, node).await?,
            None => None,
        },
        None => None,
    };
    Ok(Some(People { node, signer, run_as }))
}

/// `person` as an identity bound at `node`: the signer when somebody else starts their form, and
/// the template's `runAs`.
pub(crate) fn identity_of(state: &Forms, scope: &TenantScope, person: Acting, node: Uuid) -> Option<Identity> {
    crate::record_tools::run_identity_for_documents(
        &state.documents.records,
        scope.id(),
        person.user,
        None,
        Some(kn_service::assertion::Binding {
            node,
            assignment: person.assignment,
        }),
    )
}

/// What the record gives a form, read as one person.
pub(crate) struct Resolved {
    pub(crate) form: Form,
    /// Every field's value: the answers over the record's.
    pub(crate) values: BTreeMap<String, Filled>,
    /// The fields whose prefill the person cannot read.
    pub(crate) unavailable: BTreeSet<String>,
    /// The first write that copies a value the person cannot read.
    pub(crate) unreadable_write: Option<usize>,
    /// Each path the writes copy.
    pub(crate) paths: BTreeMap<String, Value>,
    pub(crate) file_name: String,
    pub(crate) place: Place,
    /// What the form uses, for the signed document's read decision (R28 (b)).
    pub(crate) fields: Vec<FieldUsed>,
    pub(crate) records: Vec<(String, Uuid)>,
}

/// One resolution.
pub(crate) struct Source<'a> {
    pub(crate) state: &'a Forms,
    pub(crate) identity: &'a Identity,
    pub(crate) scope: &'a TenantScope,
    pub(crate) view: &'a View,
    pub(crate) deadline: Instant,
    pub(crate) slug: &'a str,
    pub(crate) request: Uuid,
    /// The pinned definition, or a template's attributes.
    pub(crate) item: &'a Map<String, Value>,
    pub(crate) collection: &'a str,
    pub(crate) record: Uuid,
    pub(crate) answers: &'a Map<String, Value>,
}

impl<'a> Source<'a> {
    /// `request`'s own caller reading.
    pub(crate) fn of(
        request: &'a Request<'a>,
        item: &'a Map<String, Value>,
        collection: &'a str,
        record: Uuid,
        answers: &'a Map<String, Value>,
    ) -> Self {
        Self {
            state: request.state,
            identity: &request.identity,
            scope: &request.scope,
            view: &request.view,
            deadline: request.deadline,
            slug: &request.slug,
            request: request.request(),
            item,
            collection,
            record,
            answers,
        }
    }
}

/// Whether a value could not be opened because its key is not available.
fn key_failed(document: &Value) -> bool {
    std::iter::once(document.get("data"))
        .flatten()
        .chain(document.get("included").and_then(Value::as_array).into_iter().flatten())
        .filter_map(|resource| resource.pointer("/meta/unavailableReasons")?.as_object())
        .flat_map(Map::values)
        .any(|reason| reason.as_str().is_some_and(|r| r.starts_with("key-")))
}

/// R11: the form's values as `source.identity` reads them; `None` when they cannot read the
/// record.
pub(crate) async fn resolve(source: Source<'_>) -> Result<Option<Resolved>, ApiError> {
    let Source {
        state,
        identity,
        scope,
        view,
        deadline,
        slug,
        request,
        item,
        collection,
        record,
        answers,
    } = source;
    let records = &state.documents.records;
    let gate = records.gate();
    let form = Form::of(item).map_err(|e| ApiError::internal(&e))?;
    let ready = core_api::records::tool_ready(records, identity).await?;
    let mut tx = records
        .db()
        .begin_tenant_read(scope, gate.binding(identity))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.bound_statements(Some(deadline))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let caller = gate.caller(identity, &mut tx).await?;
    let (user, _) = access::user_of(&caller)?;
    let reader = Reader {
        gate,
        caller: &caller,
        engine: access::engine_of(records, identity, &caller),
    };
    if !super::record_readable(&reader, &mut tx, collection, record).await? {
        return Ok(None);
    }
    let model = Model::load(records.engine().pipeline().registry(), &mut Tx::Tenant(&mut tx))
        .await
        .map_err(ApiError::from)?;
    let Some(plan) = forms::read_plan(&model, item) else {
        return Ok(None);
    };
    // Every field the definition reads, against the person's own read scopes.
    let mut hidden = BTreeSet::new();
    let mut scopes = generate::ReadScopes::new(&reader);
    for (name, field) in &plan.used {
        let hides = match scopes.get(&mut tx, name).await? {
            None => true,
            Some((collection, scope)) => scope.hides(collection, field),
        };
        if hides {
            hidden.insert((name.clone(), field.clone()));
        }
    }
    let reduced = forms::reduce(&model, item, &hidden);
    let readable = forms::read_plan(&model, &reduced.item).unwrap_or_default();
    let resolved = records
        .engine()
        .resolve(&mut tx, collection, core_query::Fresh::Registry)
        .await
        .map_err(ApiError::from)?;
    let id = resolved.collection.prefixes.wire(collection, &record.to_string());
    let read = core_api::records::form_read(
        records,
        identity,
        &ready,
        &mut tx,
        &core_api::records::DocumentsRead {
            slug,
            collection,
            id: &id,
            params: generate::read_params(&readable),
            request,
        },
    )
    .await;
    let document = match read {
        Ok(document) => document,
        Err(e) if e.status() == axum::http::StatusCode::NOT_FOUND || e.is_denial() => return Ok(None),
        Err(e) => return Err(e),
    };
    let locale = user_locale(&mut tx, user).await.map_err(db)?;
    drop(tx);
    if key_failed(&document) {
        return Err(seal::unavailable());
    }
    let place = generate::place(&reduced.item, view, locale, &document);
    let snapshot = Snapshot::new(&model, collection, &document);
    let root = model
        .get(collection)
        .ok_or_else(|| ApiError::internal(&"the form's collection is missing"))?;
    let mut unavailable: BTreeSet<String> = reduced.fields.into_iter().collect();
    let mut given = BTreeMap::new();
    for field in &form.fields {
        let Some(path) = field.prefill.as_deref().filter(|_| !unavailable.contains(&field.name)) else {
            continue;
        };
        match snapshot.find(path) {
            Found::Hidden | Found::Unavailable => {
                unavailable.insert(field.name.clone());
            }
            Found::Value(source, raw) => {
                given.insert(field.name.clone(), prefilled(root, field, source, raw, &place.zone));
            }
            Found::Empty | Found::Reference(_) => {}
        }
    }
    let mut unreadable_write = reduced.writes.first().copied();
    let mut paths = BTreeMap::new();
    for path in forms::write_paths(&form) {
        if path == forms::ROOT_ID {
            paths.insert(path, json!({"reference": snapshot.identifier()}));
            continue;
        }
        match snapshot.find(&path) {
            Found::Value(_, raw) => {
                paths.insert(path, json!({"value": raw}));
            }
            Found::Reference(link) => {
                paths.insert(
                    path,
                    json!({"reference": {"type": link.get("type"), "id": link.get("id")}}),
                );
            }
            Found::Hidden | Found::Unavailable => {
                unreadable_write = unreadable_write.or(form.writes.iter().position(|write| {
                    write
                        .set
                        .values()
                        .any(|source| source.get("path").and_then(Value::as_str) == Some(path.as_str()))
                }));
            }
            Found::Empty => {}
        }
    }
    let file_name = file_name(&reduced.item, &model, &snapshot, &place.zone);
    let fields = plan
        .used
        .iter()
        .map(|(collection, field)| FieldUsed {
            collection: collection.clone(),
            field: field.clone(),
            field_id: model.get(collection).and_then(|c| c.field(field)).and_then(|f| f.id),
        })
        .collect();
    let used = std::iter::once(document.get("data"))
        .flatten()
        .chain(document.get("included").and_then(Value::as_array).into_iter().flatten())
        .filter_map(|resource| {
            let id = resource.get("id")?.as_str()?;
            let stored = Uuid::try_parse(id)
                .ok()
                .or_else(|| kn_wire_id::decode(id).ok().map(|(_, stored)| stored))?;
            Some((resource.get("type")?.as_str()?.to_owned(), stored))
        })
        .collect::<BTreeSet<_>>();
    Ok(Some(Resolved {
        values: filled(&form, given, answers),
        form,
        unavailable,
        unreadable_write,
        paths,
        file_name,
        place,
        fields,
        records: used.into_iter().collect(),
    }))
}

/// Whether today, in `zone`, is inside the template's window (R8, R15), both ends included.
pub(crate) fn in_window(from: Option<&str>, until: Option<&str>, zone: &jiff::tz::TimeZone) -> bool {
    let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
    let date = |text: Option<&str>| {
        text.and_then(|t| t.get(..10))
            .and_then(|t| t.parse::<jiff::civil::Date>().ok())
    };
    date(from).is_none_or(|from| today >= from) && date(until).is_none_or(|until| today <= until)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_window_includes_both_its_ends() {
        let zone = jiff::tz::TimeZone::UTC;
        let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
        let day = |n: i64| today.checked_add(jiff::Span::new().days(n)).unwrap().to_string();
        assert!(in_window(None, None, &zone));
        assert!(in_window(Some(&day(0)), Some(&day(0)), &zone));
        assert!(!in_window(Some(&day(1)), None, &zone));
        assert!(!in_window(None, Some(&day(-1)), &zone));
    }

    #[test]
    fn only_a_key_failure_is_a_key_failure() {
        let with = |reason: &str| json!({"data": {}, "included": [{"meta": {"unavailableReasons": {"f": reason}}}]});
        assert!(key_failed(&with("key-revoked")));
        assert!(!key_failed(&with("tampered")));
        assert!(!key_failed(&json!({"data": {"meta": {}}})));
    }
}
