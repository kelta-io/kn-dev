//! The write body (spec p2/40 → The rule, as checks, 6; R10, R11): a JSON:API document whose
//! `data` is a resource object. Its `type` and `id` are checked against the URL before any field
//! is validated or written; a reference field is written only through
//! `data.relationships.<f>.data`, a resource identifier of the field's target type or `null`.
//! kn-jsonapi's negotiation has already checked `Content-Type` (`415`).

use std::collections::BTreeSet;

use axum::http::StatusCode;
use core_metadata::store::Record;
use core_model::Collection;
use kn_jsonapi::Source;
use serde_json::{Map, Value};

use crate::error::ApiError;

/// What a write's URL names, for the `type` and `id` checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    /// `POST /api/<type>`: no client-generated id.
    Create(&'a str),
    /// `PATCH /api/<type>/<id>`.
    Update(&'a str, &'a str),
}

fn not_json() -> ApiError {
    ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_json", &[])
}

fn not_document() -> ApiError {
    ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_document", &[])
        .with_source(Source::Pointer("/data".into()))
}

fn not_object(pointer: &str) -> ApiError {
    ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_object", &[])
        .with_source(Source::Pointer(pointer.into()))
}

/// The resource object of a body: `{"data": {…}}`, its `type` equal to `kind` (`409
/// TYPE_CONFLICT`), and for `target` the id rules (`403 CLIENT_ID_UNSUPPORTED`, `400` without
/// an id, `409 ID_CONFLICT`).
pub fn resource_object(bytes: &[u8], target: Target<'_>) -> Result<Map<String, Value>, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| not_json())?;
    resource_object_value(body, target)
}

/// Apply the same standard type/id checks to a document already parsed by a closed endpoint.
pub fn resource_object_value(body: Value, target: Target<'_>) -> Result<Map<String, Value>, ApiError> {
    let Value::Object(mut body) = body else {
        return Err(not_document());
    };
    let Some(Value::Object(data)) = body.remove("data") else {
        return Err(not_document());
    };
    let kind = match target {
        Target::Create(kind) | Target::Update(kind, _) => kind,
    };
    match data.get("type") {
        Some(Value::String(sent)) if sent == kind => {}
        Some(Value::String(sent)) => {
            return Err(ApiError::worded(
                StatusCode::CONFLICT,
                "TYPE_CONFLICT",
                &[("sent", sent), ("expected", kind)],
            )
            .with_source(Source::Pointer("/data/type".into())));
        }
        _ => {
            return Err(
                ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.not_document", &[])
                    .with_source(Source::Pointer("/data/type".into())),
            );
        }
    }
    match (target, data.get("id")) {
        (Target::Create(_), None) => {}
        (Target::Create(_), Some(_)) => {
            return Err(ApiError::worded(StatusCode::FORBIDDEN, "CLIENT_ID_UNSUPPORTED", &[])
                .with_source(Source::Pointer("/data/id".into())));
        }
        (Target::Update(_, id), Some(Value::String(sent))) if sent == id => {}
        (Target::Update(_, id), Some(Value::String(sent))) => {
            return Err(
                ApiError::worded(StatusCode::CONFLICT, "ID_CONFLICT", &[("sent", sent), ("expected", id)])
                    .with_source(Source::Pointer("/data/id".into())),
            );
        }
        (Target::Update(..), _) => {
            return Err(
                ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.missing_id", &[])
                    .with_source(Source::Pointer("/data/id".into())),
            );
        }
    }
    Ok(data)
}

/// `POST /api/record-transitions` (kn-dev spec p10/01 R14): the subject record's collection and
/// id, and what the firing asks.
///
/// # Errors
/// `400` at the member that is wrong.
pub fn transition(bytes: &[u8]) -> Result<(String, String, core_metadata::lifecycles::Firing), ApiError> {
    let mut data = resource_object(bytes, Target::Create("record-transitions"))?;
    let attributes = match data.remove("attributes") {
        Some(Value::Object(map)) => map,
        None => Map::new(),
        Some(_) => return Err(not_object("/data/attributes")),
    };
    let invalid = |pointer: &str, detail: &str| {
        ApiError::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.into()))
    };
    let required = |pointer: &str, detail: &str| {
        ApiError::new(StatusCode::BAD_REQUEST, "required", detail).with_source(Source::Pointer(pointer.into()))
    };
    for name in attributes.keys() {
        if !["transition", "lifecycle", "reason", "effectiveDate", "fields"].contains(&name.as_str()) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "unknownAttribute",
                format!("A record transition takes no attribute '{name}'"),
            )
            .with_source(Source::Pointer(format!("/data/attributes/{name}"))));
        }
    }
    let text = |name: &str, max: usize| -> Result<Option<String>, ApiError> {
        match attributes.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.chars().count() <= max => Ok(Some(s.clone())),
            Some(_) => Err(invalid(
                &format!("/data/attributes/{name}"),
                &format!("{name} must be a string of at most {max} characters"),
            )),
        }
    };
    let transition = text("transition", 100)?
        .filter(|t| !t.is_empty())
        .ok_or_else(|| required("/data/attributes/transition", "transition is required"))?;
    let effective_date = text("effectiveDate", 10)?;
    if let Some(date) = &effective_date
        && !(date.len() == 10
            && date.as_bytes()[4] == b'-'
            && date.as_bytes()[7] == b'-'
            && date.chars().filter(|c| c.is_ascii_digit()).count() == 8)
    {
        return Err(invalid(
            "/data/attributes/effectiveDate",
            "effectiveDate must be a date: YYYY-MM-DD",
        ));
    }
    let fields = match attributes.get("fields") {
        None | Some(Value::Null) => Record::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(not_object("/data/attributes/fields")),
    };
    let record = data
        .get("relationships")
        .and_then(|r| r.get("record"))
        .and_then(|r| r.get("data"))
        .and_then(Value::as_object)
        .ok_or_else(|| required("/data/relationships/record", "the record is required"))?;
    let (Some(Value::String(kind)), Some(Value::String(id))) = (record.get("type"), record.get("id")) else {
        return Err(required(
            "/data/relationships/record",
            "the record needs a type and an id",
        ));
    };
    Ok((
        kind.clone(),
        id.clone(),
        core_metadata::lifecycles::Firing {
            lifecycle: text("lifecycle", 100)?,
            transition,
            reason: text("reason", 2000)?,
            effective_date,
            fields,
        },
    ))
}

/// What a write's body sends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sent {
    /// The fields to write (a reference's id under its field name).
    pub attributes: Record,
    /// The fields the body sent as relationships.
    pub relationships: BTreeSet<String>,
}

/// The reference fields of `collection`: relationships only (spec p2/40 D6), so their errors
/// point at `/data/relationships/<f>`, sent or missing.
pub fn reference_fields(collection: &Collection) -> BTreeSet<String> {
    collection
        .fields
        .iter()
        .filter(|f| f.target().is_some() || f.type_field().is_some())
        .map(|f| f.name().to_owned())
        .collect()
}

/// What a record write's body writes to `collection`: `data.attributes` (no reference field
/// among them) and `data.relationships.<f>.data` (`{type, id}` of the field's target sets `f`,
/// `null` clears it).
pub fn sent(bytes: &[u8], target: Target<'_>, collection: &Collection) -> Result<Sent, ApiError> {
    let mut data = resource_object(bytes, target)?;
    let mut attributes = match data.remove("attributes") {
        None => Record::new(),
        Some(Value::Object(map)) => map,
        Some(_) => return Err(not_object("/data/attributes")),
    };
    let target_of = |name: &str| {
        collection
            .fields
            .iter()
            .find(|f| f.name() == name)
            .and_then(|f| f.target())
    };
    // Kn-dev spec p3/07 C8: a polymorphic reference is written as a relationship only.
    let typed = |name: &str| collection.own_field(name).and_then(|f| f.type_field()).is_some();
    if let Some(name) = attributes.keys().find(|name| target_of(name).is_some() || typed(name)) {
        return Err(ApiError::worded(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD.relationship",
            &[("field", name)],
        )
        .with_source(Source::Pointer(format!("/data/attributes/{name}"))));
    }
    // Kn-dev spec p3/07 C8: and its type with that relationship only.
    let typed_by = |name: &str| {
        collection
            .fields
            .iter()
            .find(|f| f.type_field() == Some(name))
            .map(|f| f.name().to_owned())
    };
    if let Some((name, relationship)) = attributes
        .keys()
        .find_map(|name| typed_by(name).map(|relationship| (name.clone(), relationship)))
    {
        return Err(ApiError::worded(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD.relationship_type",
            &[("field", &name), ("relationship", &relationship)],
        )
        .with_source(Source::Pointer(format!("/data/attributes/{name}"))));
    }
    let mut sent = BTreeSet::new();
    match data.remove("relationships") {
        None => {}
        Some(Value::Object(relationships)) => {
            for (name, relationship) in relationships {
                // Kn-dev spec p3/11 C3: a polymorphic reference takes a linkage of any type, and
                // its type is the sibling field's value.
                if let Some(sibling) = collection.own_field(&name).and_then(|f| f.type_field()) {
                    let pointer = format!("/data/relationships/{name}/data");
                    let linkage = || {
                        ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.linkage", &[("type", "")])
                            .with_source(Source::Pointer(pointer.clone()))
                    };
                    let (kind, id) = match relationship.get("data") {
                        Some(Value::Null) => (Value::Null, Value::Null),
                        Some(Value::Object(identifier)) => match (identifier.get("type"), identifier.get("id")) {
                            (Some(Value::String(kind)), Some(Value::String(id))) => {
                                (Value::String(kind.clone()), Value::String(id.clone()))
                            }
                            _ => return Err(linkage()),
                        },
                        _ => return Err(linkage()),
                    };
                    // Kn-dev spec p10/09 R22: the id carries the prefix of the type's collection.
                    let id = match (&kind, &id) {
                        (Value::String(kind), Value::String(raw)) => Value::String(linkage_id(
                            &collection.prefixes,
                            kind,
                            raw,
                            &format!("/data/relationships/{name}/data/id"),
                        )?),
                        _ => id,
                    };
                    attributes.insert(sibling.to_owned(), kind);
                    attributes.insert(name.clone(), id);
                    sent.insert(name);
                    continue;
                }
                // A relationship the collection does not define is ignored, as an unknown
                // attribute is (spec p1/03 R17).
                let Some(expected) = target_of(&name) else {
                    continue;
                };
                let pointer = format!("/data/relationships/{name}/data");
                let linkage = || {
                    ApiError::worded(
                        StatusCode::BAD_REQUEST,
                        "INVALID_PAYLOAD.linkage",
                        &[("type", expected)],
                    )
                    .with_source(Source::Pointer(pointer.clone()))
                };
                let value = match relationship.get("data") {
                    Some(Value::Null) => Value::Null,
                    Some(Value::Object(identifier)) => match (identifier.get("type"), identifier.get("id")) {
                        (Some(Value::String(kind)), Some(Value::String(id))) if kind == expected => {
                            Value::String(linkage_id(
                                &collection.prefixes,
                                expected,
                                id,
                                &format!("/data/relationships/{name}/data/id"),
                            )?)
                        }
                        _ => return Err(linkage()),
                    },
                    _ => return Err(linkage()),
                };
                attributes.insert(name.clone(), value);
                sent.insert(name);
            }
        }
        Some(_) => return Err(not_object("/data/relationships")),
    }
    Ok(Sent {
        attributes,
        relationships: sent,
    })
}

/// A linkage id of `collection` (kn-dev spec p10/09 R22) as the stored UUID text: `400 INVALID_ID`
/// at `pointer` when it is no wire id of that collection. A collection with no prefix in the table
/// (a package fixture that sets none) keeps the text as sent.
fn linkage_id(prefixes: &core_model::Prefixes, collection: &str, id: &str, pointer: &str) -> Result<String, ApiError> {
    match prefixes.stored_or_bare(collection, id) {
        Ok(uuid) => Ok(uuid.to_string()),
        Err(core_model::IdProblem::NoPrefix) => Ok(id.to_owned()),
        Err(problem) => Err(invalid_id(pointer, &problem)),
    }
}

/// A wire id as the stored UUID text; any other text unchanged. For the code that hands a request's
/// id to a check that reads stored ids (the group checks).
pub fn stored_text(id: &str) -> String {
    kn_wire_id::decode(id).map_or_else(|_| id.to_owned(), |(_, uuid)| uuid.to_string())
}

/// The UUID a wire id encodes, or a bare UUID: for a flow tool's parameter, which a flow author may
/// have read from a wire id or from a stored one (kn-dev spec p10/09 R35).
#[must_use]
pub fn stored_uuid(id: &str) -> Option<uuid::Uuid> {
    kn_wire_id::decode(id)
        .map(|(_, uuid)| uuid)
        .ok()
        .or_else(|| uuid::Uuid::try_parse(id).ok())
}

/// The `400 INVALID_ID` of kn-dev spec p10/09 R22, R29.
pub(crate) fn invalid_id(pointer: &str, problem: &core_model::IdProblem) -> ApiError {
    let mut meta = Map::new();
    meta.insert("reason".into(), Value::from(problem.reason()));
    if let Some(expected) = problem.expected() {
        meta.insert("expectedPrefix".into(), Value::from(expected.to_string()));
    }
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_ID", "Invalid id")
        .with_source(Source::Pointer(pointer.to_owned()))
        .with_meta(meta)
}

/// The version a `_revert` body names (spec p1/03 → History contract; spec p2/40 A14):
/// `{"data": {"type": "metadata-reverts", "attributes": {"version": n}}}`, `n` from 1.
pub fn revert_version(bytes: &[u8]) -> Result<i64, ApiError> {
    let data = resource_object(bytes, Target::Create("metadata-reverts"))?;
    data.get("attributes")
        .and_then(|a| a.get("version"))
        .and_then(Value::as_i64)
        .filter(|n| *n >= 1)
        .ok_or_else(|| {
            ApiError::worded(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD.revert", &[])
                .with_source(Source::Pointer("/data/attributes/version".into()))
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::testing::gadgets;

    fn create(value: &Value) -> Result<Sent, ApiError> {
        sent(value.to_string().as_bytes(), Target::Create("gadgets"), &gadgets())
    }

    fn update(value: &Value) -> Result<Sent, ApiError> {
        sent(value.to_string().as_bytes(), Target::Update("gadgets", "1"), &gadgets())
    }

    /// Spec p2/40 R10, R11: a wrong type is `409`, a client id on create `403`, a wrong id on
    /// update `409`, a missing one `400`.
    #[test]
    fn type_and_id_conflicts() {
        let wrong = create(&json!({"data": {"type": "conformance-wrong-type"}})).unwrap_err();
        assert_eq!((wrong.status(), wrong.code()), (StatusCode::CONFLICT, "TYPE_CONFLICT"));
        assert_eq!(
            wrong.errors()[0]["detail"],
            "Resource type 'conformance-wrong-type' does not match 'gadgets'"
        );
        let id = create(&json!({"data": {"type": "gadgets", "id": "x"}})).unwrap_err();
        assert_eq!(
            (id.status(), id.code()),
            (StatusCode::FORBIDDEN, "CLIENT_ID_UNSUPPORTED")
        );
        let other = update(&json!({"data": {"type": "gadgets", "id": "2"}})).unwrap_err();
        assert_eq!((other.status(), other.code()), (StatusCode::CONFLICT, "ID_CONFLICT"));
        let none = update(&json!({"data": {"type": "gadgets"}})).unwrap_err();
        assert_eq!(none.status(), StatusCode::BAD_REQUEST);
        assert_eq!(none.errors()[0]["source"]["pointer"], "/data/id");
        let wrong = update(&json!({"data": {"type": "users", "id": "1"}})).unwrap_err();
        assert_eq!(wrong.code(), "TYPE_CONFLICT");
        assert!(update(&json!({"data": {"type": "gadgets", "id": "1"}})).is_ok());
    }

    /// Spec p2/40 A7, A10, D6: only a document; a reference only as a relationship of the
    /// field's type; `data: null` clears it.
    #[test]
    fn flat_body_refused() {
        for body in [
            json!({"name": "a"}),
            json!([]),
            json!({"data": []}),
            json!({"data": "x"}),
        ] {
            let error = create(&body).unwrap_err();
            assert_eq!(error.code(), "INVALID_PAYLOAD", "{body}");
            assert_eq!(
                error.errors()[0]["detail"],
                "Request body must be a JSON:API document with a data object"
            );
        }
        assert_eq!(
            sent(b"{not json", Target::Create("gadgets"), &gadgets())
                .unwrap_err()
                .errors()[0]["detail"],
            "Request body is missing or could not be parsed as JSON"
        );
        let attribute = create(&json!({"data": {"type": "gadgets", "attributes": {"owner": "u1"}}})).unwrap_err();
        assert_eq!(attribute.errors()[0]["source"]["pointer"], "/data/attributes/owner");
        assert_eq!(attribute.errors()[0]["detail"], "'owner' is a relationship");
        for linkage in [json!({"id": "u1"}), json!({"type": "gadgets", "id": "u1"}), json!("u1")] {
            let error = create(&json!({"data": {"type": "gadgets", "relationships": {"owner": {"data": linkage}}}}))
                .unwrap_err();
            assert_eq!(error.errors()[0]["source"]["pointer"], "/data/relationships/owner/data");
        }
        let ok = create(
            &json!({"data": {"type": "gadgets", "attributes": {"name": "a"}, "relationships": {
                "owner": {"data": {"type": "users", "id": "usr_02y92jMBzpuyVNAm2mKVwk"}},
            }}}),
        )
        .unwrap();
        assert_eq!(
            Value::Object(ok.attributes),
            json!({"name": "a", "owner": "0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6"})
        );
        assert_eq!(ok.relationships, ["owner".to_owned()].into());
        assert!(reference_fields(&gadgets()).contains("owner"));
        assert!(!reference_fields(&gadgets()).contains("name"));
        let unknown = create(&json!({"data": {"type": "gadgets", "relationships": {
            "nope": {"data": {"type": "users", "id": "u1"}}, "name": {"meta": {}},
        }}}))
        .unwrap();
        assert_eq!(
            Value::Object(unknown.attributes),
            json!({}),
            "an unknown relationship is ignored"
        );
        let cleared =
            update(&json!({"data": {"type": "gadgets", "id": "1", "relationships": {"owner": {"data": null}}}}))
                .unwrap();
        assert_eq!(Value::Object(cleared.attributes), json!({"owner": null}));
    }

    /// Spec p1/03 → History contract: the revert body is a `metadata-reverts` document naming a
    /// version from 1.
    #[test]
    fn revert_body_names_a_version() {
        let body = |v: Value| json!({"data": {"type": "metadata-reverts", "attributes": {"version": v}}}).to_string();
        assert_eq!(revert_version(body(json!(3)).as_bytes()).unwrap(), 3);
        for bad in [json!(0), json!("1"), json!(null)] {
            let error = revert_version(body(bad.clone()).as_bytes()).unwrap_err();
            assert_eq!(error.code(), "INVALID_PAYLOAD", "{bad}");
            assert_eq!(error.errors()[0]["source"]["pointer"], "/data/attributes/version");
        }
        let wrong = json!({"data": {"type": "x", "attributes": {"version": 1}}}).to_string();
        assert_eq!(revert_version(wrong.as_bytes()).unwrap_err().code(), "TYPE_CONFLICT");
    }
}
