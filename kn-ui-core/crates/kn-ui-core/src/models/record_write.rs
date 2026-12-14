//! What the record page blocks share about one record's read and write (kn-dev spec p2/46 R46;
//! the port of `@kn/sdk`'s `recordWrite`, `resourceBody`, `classifyError` and `fieldErrors`): the
//! write body with references as relationships, a save answer's error as the page shows it, and a
//! record's `ETag`.

use serde_json::{Map, Value};

use crate::fields::name_of;
use crate::io::Reply;
use crate::json::{object, str_of};

const FIELD_POINTER: &str = "/data/attributes/";
const RELATIONSHIP_POINTER: &str = "/data/relationships/";

/// A write's document (`resourceBody(type, recordWrite(fields, values), id)`): a reference
/// field's value (its target id; anything else clears it) is a relationship, the rest attributes.
pub(crate) fn body(
    collection: &str,
    id: Option<&str>,
    fields: &[Value],
    values: &Map<String, Value>,
) -> Value {
    let mut attributes = Map::new();
    let mut relationships = Map::new();
    for (name, value) in values {
        let target = fields
            .iter()
            .find(|field| name_of(field) == name)
            .and_then(|field| str_of(&field["reference"], "target"));
        match target {
            None => {
                attributes.insert(name.clone(), value.clone());
            }
            Some(target) => {
                let data = match value.as_str().filter(|id| !id.is_empty()) {
                    Some(id) => object([("type", Value::from(target)), ("id", Value::from(id))]),
                    None => Value::Null,
                };
                relationships.insert(name.clone(), object([("data", data)]));
            }
        }
    }
    let mut data = object([("type", Value::from(collection))]);
    if let Some(id) = id {
        data["id"] = Value::from(id);
    }
    data["attributes"] = Value::Object(attributes);
    if !relationships.is_empty() {
        data["relationships"] = Value::Object(relationships);
    }
    object([("data", data)])
}

/// The field an error object's `source.pointer` names.
pub(crate) fn pointer_field(pointer: Option<&str>) -> Option<String> {
    let pointer = pointer?;
    if let Some(rest) = pointer
        .strip_prefix(FIELD_POINTER)
        .filter(|rest| !rest.is_empty())
    {
        return Some(rest.to_owned());
    }
    let rest = pointer.strip_prefix(RELATIONSHIP_POINTER)?;
    let name = rest.split('/').next().filter(|name| !name.is_empty())?;
    Some(name.to_owned())
}

/// A failed save as the page shows it (`classifyError`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SaveError {
    /// `409 STALE_WRITE`: the conflict dialog.
    Stale,
    /// A `400` with field pointers, or `409 UNIQUE_VIOLATION`: messages by field, and the rest.
    Fields {
        fields: Map<String, Value>,
        summary: Vec<String>,
    },
    /// `403 READ_ONLY_COLLECTION`.
    ReadOnly,
    /// Anything else: the answer's `detail`, if any.
    Other(Option<String>),
}

fn errors_of(reply: &Reply) -> &[Value] {
    match reply {
        Reply::Answer {
            body: Some(body), ..
        } => body["errors"].as_array().map_or(&[], Vec::as_slice),
        _ => &[],
    }
}

/// `fieldErrors`: each error's `detail` (else `title`) under the field its pointer names; one
/// naming no field goes to the summary. A unique violation names its field in `meta.field`.
fn field_errors(errors: &[Value]) -> (Map<String, Value>, Vec<String>) {
    let mut fields: Map<String, Value> = Map::new();
    let mut summary = Vec::new();
    for error in errors {
        let message = str_of(error, "detail")
            .or_else(|| str_of(error, "title"))
            .unwrap_or_default()
            .to_owned();
        let field = pointer_field(str_of(&error["source"], "pointer"))
            .or_else(|| str_of(&error["meta"], "field").map(str::to_owned));
        match field {
            Some(field) => {
                let entry = fields
                    .entry(field)
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Some(list) = entry.as_array_mut() {
                    list.push(Value::from(message));
                }
            }
            None => summary.push(message),
        }
    }
    (fields, summary)
}

pub(crate) fn save_error(reply: &Reply) -> SaveError {
    let errors = errors_of(reply);
    let code = errors.first().and_then(|error| str_of(error, "code"));
    let detail = errors
        .first()
        .and_then(|error| str_of(error, "detail"))
        .map(str::to_owned);
    match reply.error_status() {
        Some(409) if code == Some("STALE_WRITE") => SaveError::Stale,
        Some(409) if code == Some("UNIQUE_VIOLATION") => {
            let (fields, summary) = field_errors(errors);
            SaveError::Fields { fields, summary }
        }
        Some(400)
            if errors
                .iter()
                .all(|error| error["source"].get("header").is_none())
                && errors.iter().all(|error| {
                    error["source"].get("parameter").is_none()
                        && str_of(error, "code") != Some("INVALID_QUERY")
                })
                && errors
                    .iter()
                    .any(|error| pointer_field(str_of(&error["source"], "pointer")).is_some()) =>
        {
            let (fields, summary) = field_errors(errors);
            SaveError::Fields { fields, summary }
        }
        Some(403) if code == Some("READ_ONLY_COLLECTION") => SaveError::ReadOnly,
        // A refusal that names the field it is about (kn-dev spec p9/13 R15: a profile the caller
        // may not grant, a node outside its subtree) shows at that field, whatever its status.
        Some(403 | 409 | 422)
            if !errors.is_empty()
                && errors
                    .iter()
                    .all(|error| pointer_field(str_of(&error["source"], "pointer")).is_some()) =>
        {
            let (fields, summary) = field_errors(errors);
            SaveError::Fields { fields, summary }
        }
        _ => SaveError::Other(detail),
    }
}

/// An answer's `ETag` header.
pub(crate) fn etag_of(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Answer { headers, .. } => headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
            .and_then(|(_, value)| value.as_str())
            .map(str::to_owned),
        Reply::Failed(_) => None,
    }
}

/// Whether a read was refused for its `include` (`includeRefused`): read again without it.
pub(crate) fn include_refused(reply: &Reply) -> bool {
    matches!(reply.error_status(), Some(400 | 403 | 413))
}

/// `JSON.stringify(a) === JSON.stringify(b ?? null)`: whether an edit changed nothing.
pub(crate) fn same(a: &Value, b: Option<&Value>) -> bool {
    a == b.unwrap_or(&Value::Null)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn references_are_relationships() {
        let fields = vec![
            json!({"name": "owner", "reference": {"target": "users"}}),
            json!({"name": "name"}),
        ];
        let values = json!({"name": "A", "owner": "u1"});
        let body = body(
            "items",
            Some("r1"),
            &fields,
            values.as_object().unwrap_or(&Map::new()),
        );
        assert_eq!(
            body,
            json!({"data": {"type": "items", "id": "r1", "attributes": {"name": "A"},
                "relationships": {"owner": {"data": {"type": "users", "id": "u1"}}}}})
        );
    }

    #[test]
    fn pointers_name_their_field() {
        assert_eq!(
            pointer_field(Some("/data/attributes/name")).as_deref(),
            Some("name")
        );
        assert_eq!(
            pointer_field(Some("/data/relationships/owner/data")).as_deref(),
            Some("owner")
        );
        assert_eq!(pointer_field(Some("/data")), None);
    }

    #[test]
    fn a_save_answer_classifies() {
        let answer = |status: u64, errors: Value| Reply::Answer {
            status,
            headers: Map::new(),
            body: Some(json!({"errors": errors})),
        };
        assert_eq!(
            save_error(&answer(409, json!([{"code": "STALE_WRITE"}]))),
            SaveError::Stale
        );
        let fields = save_error(&answer(
            400,
            json!([{"detail": "Too long", "source": {"pointer": "/data/attributes/name"}}, {"detail": "Also"}]),
        ));
        assert_eq!(
            fields,
            SaveError::Fields {
                fields: json!({"name": ["Too long"]})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                summary: vec!["Also".to_owned()],
            }
        );
        assert_eq!(
            save_error(&answer(500, json!([{"detail": "Boom"}]))),
            SaveError::Other(Some("Boom".to_owned()))
        );
    }

    /// Kn-dev spec p9/13 R15: a `403` or `409` that points at a field shows there; one that
    /// points nowhere (an ancestor's quota) stays the form's failure.
    #[test]
    fn a_pointed_refusal_shows_at_its_field() {
        let answer = |status: u64, errors: Value| Reply::Answer {
            status,
            headers: Map::new(),
            body: Some(json!({"errors": errors})),
        };
        assert_eq!(
            save_error(&answer(
                403,
                json!([{"code": "PROFILE_NOT_ASSIGNABLE", "detail": "Not yours to grant",
                    "source": {"pointer": "/data/relationships/profile"}}]),
            )),
            SaveError::Fields {
                fields: json!({"profile": ["Not yours to grant"]})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                summary: Vec::new(),
            }
        );
        assert_eq!(
            save_error(&answer(
                409,
                json!([{"code": "QUOTA_EXCEEDED", "detail": "Used up above your node"}]),
            )),
            SaveError::Other(Some("Used up above your node".to_owned()))
        );
        assert_eq!(
            save_error(&answer(
                403,
                json!([{"code": "FORBIDDEN", "source": {"pointer": "/data"}}])
            )),
            SaveError::Other(None)
        );
    }
}
