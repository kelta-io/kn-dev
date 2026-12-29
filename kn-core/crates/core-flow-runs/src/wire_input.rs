//! The input of an event run (kn-dev spec p10/09 R35, R37): the event's payload with its stored
//! UUIDs as wire ids. Which members are ids, and with which prefix, is data: the entry's
//! `inputSchema` names a fixed prefix (`x-kn-id-prefix`) or the sibling that decides it
//! (`x-kn-id-prefix-from`). The event itself, on the bus and in the audit store, keeps its UUIDs.

use std::collections::{BTreeMap, BTreeSet};

use kn_db::TenantTx;
use kn_wire_id::Prefix;
use serde_json::{Map, Value};
use uuid::Uuid;

/// The annotation of an id whose prefix is fixed.
const PREFIX: &str = "x-kn-id-prefix";

/// The annotation of an id whose prefix a sibling decides: `{member, prefixes}`, or `{member}` when
/// the sibling holds a collection's name.
const PREFIX_FROM: &str = "x-kn-id-prefix-from";

/// The prefixes as the rows hold them now. Not the registry's: a process whose registry lags would
/// leave a new collection's record id a bare UUID, which no tool takes.
const PREFIXES: &str = "SELECT name, id_prefix FROM collection WHERE tenant_id = $1 AND name = ANY($2)";

/// `payload` as the input of a run its entry's `schema` describes. An id whose collection is gone,
/// and text that is no UUID, stay as they are.
pub(crate) async fn wire_input(
    tx: &mut TenantTx<'_>,
    schema: Option<&Value>,
    payload: &Value,
) -> Result<Value, sqlx::Error> {
    let Some(schema) = schema else {
        return Ok(payload.clone());
    };
    let mut names = BTreeSet::new();
    named_collections(schema, payload, None, &mut names);
    let prefixes: BTreeMap<String, String> = if names.is_empty() {
        BTreeMap::new()
    } else {
        let names: Vec<String> = names.into_iter().collect();
        let rows: Vec<(String, String)> = sqlx::query_as(PREFIXES)
            .bind(tx.tenant().as_uuid())
            .bind(names)
            .fetch_all(tx.conn())
            .await?;
        rows.into_iter().collect()
    };
    Ok(wired(schema, payload, None, &prefixes))
}

/// The sibling an id's prefix is taken from, and its value.
fn sibling<'a>(schema: &'a Value, siblings: Option<&'a Map<String, Value>>) -> Option<(&'a Value, &'a str)> {
    let from = schema.get(PREFIX_FROM)?;
    let value = siblings?.get(from.get("member")?.as_str()?)?.as_str()?;
    Some((from, value))
}

/// The collections whose prefix `payload` needs.
fn named_collections(
    schema: &Value,
    payload: &Value,
    siblings: Option<&Map<String, Value>>,
    names: &mut BTreeSet<String>,
) {
    match payload {
        Value::Object(members) => {
            for (name, value) in members {
                if let Some(schema) = member(schema, name) {
                    named_collections(schema, value, Some(members), names);
                }
            }
        }
        Value::Array(items) => {
            if let Some(schema) = schema.get("items") {
                for item in items {
                    named_collections(schema, item, None, names);
                }
            }
        }
        Value::String(_) => {
            if let Some((from, value)) = sibling(schema, siblings)
                && from.get("prefixes").is_none()
            {
                names.insert(value.to_owned());
            }
        }
        _ => {}
    }
}

fn member<'a>(schema: &'a Value, name: &str) -> Option<&'a Value> {
    schema.get("properties")?.get(name)
}

fn wired(
    schema: &Value,
    payload: &Value,
    siblings: Option<&Map<String, Value>>,
    prefixes: &BTreeMap<String, String>,
) -> Value {
    match payload {
        Value::Object(members) => members
            .iter()
            .map(|(name, value)| {
                let value = member(schema, name)
                    .map_or_else(|| value.clone(), |schema| wired(schema, value, Some(members), prefixes));
                (name.clone(), value)
            })
            .collect::<Map<_, _>>()
            .into(),
        Value::Array(items) => match schema.get("items") {
            Some(schema) => items.iter().map(|item| wired(schema, item, None, prefixes)).collect(),
            None => payload.clone(),
        },
        Value::String(text) => {
            let prefix = schema.get(PREFIX).and_then(Value::as_str).or_else(|| {
                let (from, value) = sibling(schema, siblings)?;
                match from.get("prefixes") {
                    Some(prefixes) => prefixes.get(value)?.as_str(),
                    None => prefixes.get(value).map(String::as_str),
                }
            });
            match (prefix.and_then(Prefix::parse), Uuid::try_parse(text)) {
                (Some(prefix), Ok(id)) => Value::String(kn_wire_id::encode(prefix, id)),
                _ => payload.clone(),
            }
        }
        _ => payload.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn schema() -> Value {
        json!({"type": "object", "properties": {
            "user": {"type": ["string", "null"], "x-kn-id-prefix": "usr"},
            "target": {"type": ["object", "null"], "properties": {
                "type": {"type": "string"},
                "id": {"type": "string", "x-kn-id-prefix-from":
                    {"member": "type", "prefixes": {"document": "gdo", "oauth-client": "coa"}}},
            }},
            "details": {"type": "object", "properties": {
                "collection": {"type": "string"},
                "record": {"type": "string", "x-kn-id-prefix-from": {"member": "collection"}},
                "note": {"type": "string"},
                "lines": {"type": "array", "items": {"type": "string", "x-kn-id-prefix": "lin"}},
            }},
        }})
    }

    fn wire(prefix: &str, id: Uuid) -> Value {
        json!(kn_wire_id::encode(Prefix::parse(prefix).expect("a prefix"), id))
    }

    fn converted(payload: &Value) -> Value {
        let prefixes = BTreeMap::from([("invoices".to_owned(), "inv".to_owned())]);
        wired(&schema(), payload, None, &prefixes)
    }

    #[test]
    fn each_annotated_id_takes_its_prefix() {
        let id = Uuid::now_v7();
        let payload = json!({"user": id, "target": {"type": "document", "id": id},
            "details": {"collection": "invoices", "record": id, "note": id, "lines": [id]}, "extra": id});
        assert_eq!(
            converted(&payload),
            json!({"user": wire("usr", id), "target": {"type": "document", "id": wire("gdo", id)},
                "details": {"collection": "invoices", "record": wire("inv", id), "note": id,
                    "lines": [wire("lin", id)]}, "extra": id})
        );
        let mut names = BTreeSet::new();
        named_collections(&schema(), &payload, None, &mut names);
        assert_eq!(names, BTreeSet::from(["invoices".to_owned()]));
    }

    /// No prefix, no UUID or no value: the member stays; a wire id is not encoded twice.
    #[test]
    fn what_is_no_known_stored_id_stays() {
        let id = Uuid::now_v7();
        for payload in [
            json!({"user": null, "target": null, "details": {}}),
            json!({"target": {"type": "grant", "id": id}}),
            json!({"target": {"type": "oauth-client", "id": "kca_example"}}),
            json!({"details": {"collection": "gone", "record": id}}),
            json!({"details": {"record": id}}),
            json!({"user": wire("usr", id)}),
        ] {
            assert_eq!(converted(&payload), payload);
        }
    }
}
