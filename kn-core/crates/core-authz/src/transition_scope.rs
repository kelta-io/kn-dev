//! The read scope of `record-transitions` (kn-dev spec p10/01 R28; a security path, rule 10): a
//! transition record is read as its subject record is. A caller the access stage refuses the
//! collection reads the rows about one record they read, named by `filter[collection]` and
//! `filter[record]` (or by the row's own id), or every row of a collection they read whole, named
//! by `filter[collection]` alone. A record the caller cannot read, or a collection they read in
//! part, reads no row. The subject's own read gate (owner scope, tree scope, row predicates) is
//! run by core-api's `through` before this module sees the result.

use core_api::ApiError;
use core_api::record_scope::{RecordPair, Through};
use core_model::Collection;
use core_query::Operator;
use core_query::grammar::{Condition, Typed, query_field};
use kn_db::TenantTx;
use uuid::Uuid;

use crate::records::RecordCaller;

/// The fields that name a transition record's subject. A list may name the collection alone.
pub const PAIR: RecordPair = RecordPair {
    collection: "collection",
    record: "record",
    whole: true,
};

/// The rows of the record `id` of `collection` (`None`: every row of the collection), or `None`
/// when the collection does not serve a field the predicate needs, which denies.
pub(crate) fn rows(transitions: &Collection, collection: &str, id: Option<Uuid>) -> Option<Vec<Condition>> {
    let mut rows = vec![Condition::Compare {
        field: query_field(transitions, PAIR.collection)?,
        op: Operator::Eq,
        value: Typed::Text(collection.to_owned()),
    }];
    if let Some(id) = id {
        rows.push(Condition::Compare {
            field: query_field(transitions, PAIR.record)?,
            op: Operator::Eq,
            value: Typed::Uuid(id),
        });
    }
    Some(rows)
}

/// The record scope's rows of `transitions` for `caller` (R28); `read_scope::transition_record_scope`
/// makes the scope of them.
///
/// # Errors
/// `401` for a caller with no signed-in user; `403` when the collection serves no predicate.
pub(crate) fn record_rows(
    caller: &RecordCaller,
    transitions: &Collection,
    through: &Through<'_>,
) -> Result<Vec<Condition>, ApiError> {
    let denied = || ApiError::forbidden(core_api::Operation::Read.action(), transitions.name());
    match caller {
        RecordCaller::User(_) => {}
        RecordCaller::Guest { .. } | RecordCaller::Anonymous => return Err(ApiError::no_credential()),
    }
    Ok(match &through.record {
        None => vec![Condition::Nothing],
        Some(record) if through.id.is_empty() => {
            // No record named: the caller reads the whole collection or nothing.
            if !record.scope.is_all() {
                return Err(denied());
            }
            rows(transitions, record.collection.name(), None).ok_or_else(denied)?
        }
        Some(record) => rows(transitions, record.collection.name(), Some(record.id)).ok_or_else(denied)?,
    })
}

/// The record the transition row `id` is about: its collection's name and its id.
///
/// # Errors
/// `500` on a database error.
pub(crate) async fn subject_of(
    tx: &mut TenantTx<'_>,
    collection: &Collection,
    id: &str,
) -> Result<Option<(String, Uuid)>, ApiError> {
    if collection.name() != core_model::RECORD_TRANSITIONS {
        return Ok(None);
    }
    let Ok(id) = collection.prefixes.stored_or_bare(collection.name(), id) else {
        return Ok(None);
    };
    sqlx::query_as("SELECT collection_name, record_id FROM record_transition WHERE tenant_id = $1 AND id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| ApiError::internal(&e))
}
