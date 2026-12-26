//! The field name pass of a write (spec p2/24 §7 steps 3 and 4): after the object check and
//! before `body::sent`, on the raw keys of the document. It reads only the bundle's admission,
//! the sent names and the sent preconditions, never a stored value, so `404` versus `403` cannot
//! probe a row through a restricted name.

use axum::http::{HeaderMap, header};
use core_metadata::admission::{Write, WriteAdmission};
use core_metadata::store::Record;
use core_model::Collection;
use core_query::EngineError;
use kn_jsonapi::Source;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::body::{self, Target};
use crate::error::ApiError;

/// A definition write, as [`crate::records::Gate::definition_refused`] judges it (spec p2/24 §6).
#[derive(Clone, Copy, Debug)]
pub struct DefinitionChange<'a> {
    /// The collection written: `collections`, `fields` or `global-picklists` among others.
    pub collection: &'a str,
    /// The stored UUID of the row written; `None` on a create.
    pub id: Option<Uuid>,
    /// The attributes and references sent; `None` on a revert, whose body is not read here.
    pub sent: Option<&'a Record>,
}

/// The member of `name` in a write document, by where it was sent.
fn pointer(member: &str, name: &str) -> Source {
    Source::Pointer(format!("/data/{member}/{name}"))
}

fn keys(data: &Map<String, Value>, member: &str) -> Vec<String> {
    match data.get(member) {
        Some(Value::Object(names)) => names.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Whether the caller may read `updatedAt`, which an `ETag` encodes (R12).
pub fn reads_updated_at(entry: &WriteAdmission) -> bool {
    entry.can_read() && !entry.hides("updatedAt")
}

/// `If-Match` from a caller who cannot read `updatedAt`, as a refusal's `source` (R12).
fn refused_precondition(entry: &WriteAdmission, headers: &HeaderMap) -> Option<Source> {
    (headers.contains_key(header::IF_MATCH) && !reads_updated_at(entry)).then(|| Source::Header("If-Match".to_owned()))
}

/// Step 3 for a route with no field body: a `DELETE`, a `_revert`.
pub fn preconditions(
    entry: &WriteAdmission,
    headers: &HeaderMap,
    action: &str,
    collection: &Collection,
) -> Result<(), ApiError> {
    match refused_precondition(entry, headers) {
        Some(source) => Err(ApiError::forbidden_at(action, collection.name(), vec![source])),
        None => Ok(()),
    }
}

/// Steps 3 and 4 of a create or an update of `collection` by a caller admitted as `entry`.
pub fn names(
    bytes: &[u8],
    target: Target<'_>,
    collection: &Collection,
    entry: &WriteAdmission,
    write: Write,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    let action = match write {
        Write::Create => "create",
        Write::Update => "edit",
    };
    let data = body::resource_object(bytes, target)?;
    let uniform = || ApiError::forbidden(action, collection.name());
    if entry.closes(write) {
        return Err(uniform());
    }
    let attributes = keys(&data, "attributes");
    let relationships = keys(&data, "relationships");
    // Without READ every name outside the writable set answers alike, so the write route cannot
    // enumerate the collection (§7).
    let refused = |name: &&String| {
        if entry.can_read() {
            // A package server-only value is dropped; a tenant secret is written (spec p2/21 R11).
            entry.restricts(name)
                && collection
                    .field(name)
                    .is_none_or(|field| !field.spec.server_only || field.spec.encrypted)
        } else {
            !entry.writable_without_read(collection, name, write)
        }
    };
    let mut sources: Vec<Source> = attributes
        .iter()
        .filter(refused)
        .map(|name| pointer("attributes", name))
        .chain(
            relationships
                .iter()
                .filter(refused)
                .map(|name| pointer("relationships", name)),
        )
        .collect();
    sources.sort_by_key(|source| match source {
        Source::Pointer(path) => path.clone(),
        _ => String::new(),
    });
    sources.extend(refused_precondition(entry, headers));
    if !sources.is_empty() {
        return Err(ApiError::forbidden_at(action, collection.name(), sources));
    }
    if write == Write::Create && required_unwritable(collection, entry) {
        return Err(uniform());
    }
    Ok(())
}

/// Steps 3 and 4 for a guest's create (spec p2/25 → Guest answers). Every sent name outside the
/// writable set, an unknown one included, is one sorted `unknownAttribute` list, so a second name
/// beside a candidate cannot split hidden from absent. Audit names keep 24's silent drop.
pub fn guest_names(
    bytes: &[u8],
    target: Target<'_>,
    collection: &Collection,
    entry: &WriteAdmission,
) -> Result<(), ApiError> {
    let data = body::resource_object(bytes, target)?;
    let audit = |name: &str| collection.field(name).is_some_and(|field| field.audit);
    let mut names: Vec<(&str, String)> = keys(&data, "attributes")
        .into_iter()
        .map(|name| ("attributes", name))
        .chain(
            keys(&data, "relationships")
                .into_iter()
                .map(|name| ("relationships", name)),
        )
        .filter(|(_, name)| !audit(name) && !entry.writable_without_read(collection, name, Write::Create))
        .collect();
    names.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
    let unknown: Vec<ApiError> = names
        .into_iter()
        .map(|(member, name)| {
            let detail = core_metadata::messages::render(
                core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
                &[("field", &name), ("collection", collection.name())],
            );
            let error = core_metadata::WriteError::Validation(vec![core_metadata::FieldError::new(
                &name,
                core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
                detail,
            )]);
            ApiError::from(error).with_source(pointer(member, &name))
        })
        .collect();
    if let Some(refused) = ApiError::all(unknown) {
        return Err(refused);
    }
    if entry.closes(Write::Create) || required_unwritable(collection, entry) {
        return Err(ApiError::guest_refused());
    }
    Ok(())
}

/// Whether `error` is a reference that failed to resolve, the failure a guest must not tell from a
/// reference it may not use (spec p2/25 C22).
pub(crate) fn refuses_reference(error: &EngineError) -> bool {
    matches!(
        error,
        EngineError::Write(core_metadata::WriteError::Validation(errors))
            if errors.iter().any(|error| error.code() == core_metadata::guards::references::REFERENCE)
    )
}

/// Redaction after step 3 (spec p2/24 §7): a `409` on a unique key with a member the caller may
/// not write names no field and no value.
pub(crate) fn redact(error: EngineError, entry: &WriteAdmission) -> EngineError {
    match error {
        EngineError::UniqueViolation { collection, key } if key.iter().any(|(field, _)| entry.restricts(field)) => {
            EngineError::UniqueViolation {
                collection,
                key: Vec::new(),
            }
        }
        // Kn-dev spec p2/48 R9: as a unique key, a range key with a member the caller may not
        // write names no field.
        EngineError::RangeOverlap {
            collection,
            fields,
            from,
            to,
            to_sent,
        } if fields.iter().any(|field| entry.restricts(field)) => EngineError::RangeOverlap {
            collection,
            fields: Vec::new(),
            from,
            to,
            to_sent,
        },
        other => other,
    }
}

/// Step 4: a required field without a default that this caller may not write, so no create of
/// theirs can succeed. No pointer: the caller did not send it. An owner stage 5b stamps is exempt
/// (spec p2/25 A4).
fn required_unwritable(collection: &Collection, entry: &WriteAdmission) -> bool {
    let stamped = collection
        .spec
        .owner
        .as_ref()
        .filter(|_| entry.owner().create == core_metadata::CreateScope::Owned);
    collection.fields.iter().any(|field| {
        if stamped.is_some_and(|owner| owner.field == field.name()) {
            return false;
        }
        field.required
            && field.spec.default.is_none()
            && !field.entry.computed
            && !field.audit
            && !field.spec.system_maintained
            && entry.restricts(field.name())
    })
}
