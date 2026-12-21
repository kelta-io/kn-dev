//! The list of a caller's own assignments (kn-dev spec p8/25 R17) and the record each row is about
//! (`meta.record`). A collection the access stage refuses to list may still be listed by
//! `filter[<assignee>][eq]=<the caller>`: the rows are those assigned to them about records they
//! read, so paging and counts are exact. The record's read gate is asked as the caller, once per
//! collection for all its records.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::http::StatusCode;
use core_model::Collection;
use core_query::{Engine, EngineError, Fresh, ReadScope, Resolved};
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ApiError;
use crate::records::{Failure, Gate, Operation};

/// Whether a user reads a record (kn-dev spec p8/25 Q9): the port of the composing service, which
/// asks the record gate as that user in a transaction of its own.
pub trait AssigneeAccess: Send + Sync {
    /// `None` when it cannot be told: no notice then.
    fn reads<'a>(
        &'a self,
        tenant: kn_db::TenantId,
        user: Uuid,
        collection: &'a str,
        record: &'a str,
    ) -> BoxFuture<'a, Option<bool>>;
}

/// The most the check may hold an answer whose write already committed.
const ACCESS_TIMEOUT: Duration = Duration::from_secs(2);

/// Q9: marks a written resource `meta.assigneeCanRead: false` when the user it assigns cannot
/// read the record it is about. Run after the commit: the notice never refuses a write.
/// `named`: whether the write set the assignee.
pub(crate) async fn mark_unreadable(
    access: &dyn AssigneeAccess,
    tenant: kn_db::TenantId,
    pair: &crate::record_scope::RecordPair,
    field: &str,
    stored_user: impl Fn(&str) -> Option<Uuid>,
    data: &mut Value,
) {
    let text = |pointer: String| data.pointer(&pointer).and_then(Value::as_str).map(str::to_owned);
    let (Some(user), Some(collection), Some(record)) = (
        text(format!("/relationships/{field}/data/id")).and_then(|id| stored_user(&id)),
        text(format!("/relationships/{}/data/type", pair.record)),
        text(format!("/relationships/{}/data/id", pair.record)),
    ) else {
        return;
    };
    let reads = tokio::time::timeout(ACCESS_TIMEOUT, access.reads(tenant, user, &collection, &record)).await;
    if matches!(reads, Ok(Some(false))) {
        data["meta"]["assigneeCanRead"] = json!(false);
    }
}

/// The largest page of an assignment list.
const MAX_PAGE_SIZE: u64 = 50;

/// Whether `params` filter on `field` at all.
pub(crate) fn names(params: &[(String, String)], field: &str) -> bool {
    params.iter().any(|(key, _)| crate::record_scope::names(key, field))
}

/// The one value of `filter[<field>]` or `filter[<field>][eq]`, or `400 INVALID_QUERY` at the
/// parameter that is another operator, a repeat or a list; a page over [`MAX_PAGE_SIZE`] too.
fn value<'p>(params: &'p [(String, String)], field: &str) -> Result<&'p str, ApiError> {
    let refused = |key: &str, detail: String| {
        ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail)
            .with_source(kn_jsonapi::Source::Parameter(key.to_owned()))
    };
    let mut found = None;
    for (key, value) in params.iter().filter(|(key, _)| crate::record_scope::names(key, field)) {
        let eq = *key == format!("filter[{field}]") || *key == format!("filter[{field}][eq]");
        if !eq || found.is_some() || value.contains(',') || value.is_empty() {
            return Err(refused(key, format!("filter[{field}] takes one value, with eq")));
        }
        found = Some(value.as_str());
    }
    if let Some((key, size)) = params.iter().find(|(key, _)| key == "page[size]")
        && size.parse::<u64>().is_ok_and(|size| size > MAX_PAGE_SIZE)
    {
        return Err(refused(key, format!("page[size] is at most {MAX_PAGE_SIZE} here")));
    }
    found.ok_or_else(|| ApiError::internal(&"no assignment filter"))
}

/// A target's read scope, `None` when the caller cannot read the collection or it is none.
async fn readable<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    name: &str,
    fresh: Fresh,
) -> Result<Option<(Resolved, ReadScope)>, Failure> {
    let target = match engine.resolve(tx, name, fresh).await {
        Ok(target) => target,
        Err(EngineError::CollectionNotFound(_)) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if target.collection.origin != core_model::Origin::User {
        return Ok(None);
    }
    match gate.access(caller, tx, &target.collection, Operation::Read).await {
        Ok(scope) => Ok(Some((target, scope))),
        Err(error) if error.is_denial() => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The collection and the scope of the list of the caller's own assignments.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn scope<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    name: &str,
    fresh: Fresh,
    field: &str,
    params: &[(String, String)],
) -> Result<(Resolved, ReadScope), Failure> {
    let value = value(params, field)?;
    let resolved = engine.resolve(tx, name, fresh).await?;
    // A value that names no user is another user's: the gate's `403`.
    let user = resolved
        .collection
        .prefixes
        .stored_or_bare("users", value)
        .unwrap_or(Uuid::nil());
    let assigned = gate.assigned_records(caller, tx, user).await?;
    let mut by_collection: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for (collection, record) in assigned {
        by_collection.entry(collection).or_default().push(record);
    }
    let mut seen = Vec::new();
    for (collection, ids) in by_collection {
        let Some((target, scope)) = readable(gate, engine, tx, caller, &collection, fresh).await? else {
            continue;
        };
        let found = engine.labels(tx, &target.collection, &scope, &ids, None).await?;
        seen.extend(found.into_iter().map(|(id, _)| id));
    }
    let scope = gate.assigned_scope(caller, &resolved.collection, &seen)?;
    Ok((resolved, scope))
}

/// `meta.record` of each resource of `collection`: the record it is about and that record's
/// display value as the caller reads it. A record the caller cannot read gets none.
pub(crate) async fn label_records<G: Gate>(
    gate: &G,
    engine: &Engine,
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    caller: &G::Caller,
    resources: &mut [Value],
) -> Result<(), Failure> {
    let Some(pair) = gate
        .assigned_field(collection.name())
        .and_then(|_| gate.record_scope_of(collection.name()))
    else {
        return Ok(());
    };
    let mut wanted: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for (at, resource) in resources.iter().enumerate() {
        let linkage = resource.pointer(&format!("/relationships/{}/data", pair.record));
        let (Some(name), Some(id)) = (
            linkage.and_then(|l| l.get("type")).and_then(Value::as_str),
            linkage.and_then(|l| l.get("id")).and_then(Value::as_str),
        ) else {
            continue;
        };
        wanted.entry(name.to_owned()).or_default().push((at, id.to_owned()));
    }
    for (name, rows) in wanted {
        let Some((target, scope)) = readable(gate, engine, tx, caller, &name, Fresh::Registry).await? else {
            continue;
        };
        let target = &target.collection;
        let display = target.spec.display_field.as_deref().and_then(|name| {
            let field = target.field(name)?;
            scope.admits_field(name).then(|| field.column.clone())
        });
        let ids: Vec<Uuid> = rows
            .iter()
            .filter_map(|(_, id)| target.prefixes.stored_or_bare(target.name(), id).ok())
            .collect();
        let labels: BTreeMap<Uuid, Option<String>> = engine
            .labels(tx, target, &scope, &ids, display.as_deref())
            .await?
            .into_iter()
            .collect();
        for (at, id) in rows {
            let Some(stored) = target.prefixes.stored_or_bare(target.name(), &id).ok() else {
                continue;
            };
            let Some(label) = labels.get(&stored) else { continue };
            let label = label
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .map(|value| match value {
                    Value::String(text) => text,
                    Value::Null => String::new(),
                    other => other.to_string(),
                })
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| id.clone());
            if let Some(resource) = resources.get_mut(at) {
                resource["meta"]["record"] = json!({"collection": name, "id": id, "label": label});
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Reads(Option<bool>);

    impl AssigneeAccess for Reads {
        fn reads<'a>(
            &'a self,
            _: kn_db::TenantId,
            _: Uuid,
            collection: &'a str,
            record: &'a str,
        ) -> BoxFuture<'a, Option<bool>> {
            assert_eq!((collection, record), ("cases", "cas_1"));
            Box::pin(async move { self.0 })
        }
    }

    /// Q9: only a certain "cannot read" is said, and only when the write assigns someone.
    #[tokio::test]
    async fn an_assignee_who_cannot_read_is_marked() {
        let tenant = kn_db::TenantId::from_uuid(Uuid::now_v7()).ok();
        let pair = crate::record_scope::RecordPair {
            collection: "recordCollection",
            record: "record",
            whole: false,
        };
        let entry = || {
            json!({"relationships": {
                "assignee": {"data": {"type": "users", "id": "usr_1"}},
                "record": {"data": {"type": "cases", "id": "cas_1"}},
            }})
        };
        for (answer, marked) in [(Some(false), true), (Some(true), false), (None, false)] {
            let mut data = entry();
            if let Some(tenant) = tenant {
                mark_unreadable(
                    &Reads(answer),
                    tenant,
                    &pair,
                    "assignee",
                    |_| Some(Uuid::nil()),
                    &mut data,
                )
                .await;
            }
            assert_eq!(data.pointer("/meta/assigneeCanRead") == Some(&json!(false)), marked);
        }
        let mut unassigned = json!({"relationships": {"record": {"data": {"type": "cases", "id": "cas_1"}}}});
        if let Some(tenant) = tenant {
            mark_unreadable(
                &Reads(Some(false)),
                tenant,
                &pair,
                "assignee",
                |_| None,
                &mut unassigned,
            )
            .await;
        }
        assert!(unassigned.get("meta").is_none());
    }

    fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn one_eq_value_and_a_page_of_fifty() {
        let ok = params(&[("filter[assignee][eq]", "u1"), ("page[size]", "50")]);
        assert_eq!(value(&ok, "assignee").ok(), Some("u1"));
        for bad in [
            params(&[("filter[assignee][in]", "u1")]),
            params(&[("filter[assignee]", "u1,u2")]),
            params(&[("filter[assignee]", "u1"), ("filter[assignee][eq]", "u1")]),
            params(&[("filter[assignee][eq]", "u1"), ("page[size]", "51")]),
        ] {
            assert!(value(&bad, "assignee").is_err(), "{bad:?}");
        }
        assert!(names(&ok, "assignee"));
        assert!(!names(&ok, "assign"));
    }
}
