//! A collection's record extension (spec p3/05 C3, C5): the input-only attributes its writes
//! accept and the computed attributes its answers carry. `main()` registers each one explicitly
//! by collection name ([`crate::records::RecordsState::with_extension`]); a collection without
//! one is served exactly as before.
//!
//! An input-only attribute is taken out of the body before the field gate, the body parser and
//! the pipeline run ([`take`]): no stage sees it, and the write's hooks read it from the
//! request-local pipeline clone ([`core_metadata::InputOnly`]). A computed attribute is not a
//! field of the collection: it is no query field (fields, filter, sort answer `400`), and an
//! input that sends one is refused like any unknown attribute.

use std::collections::{BTreeMap, BTreeSet};

use axum::body::Bytes;
use core_query::grammar::Condition;
use futures::future::BoxFuture;
use kn_config::Secret;
use kn_db::TenantTx;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::ApiError;
use crate::records::ReadDecision;

/// The computed attributes of some records, by id.
pub type Computed = BTreeMap<Uuid, Map<String, Value>>;

/// What an extension's own filters keep of a list, and what they say of each record kept.
#[derive(Default)]
pub struct Kept {
    /// Beside the list's own filters.
    pub conditions: Vec<Condition>,
    /// By record: what the list adds to its attributes.
    pub attributes: Computed,
}

/// One collection's extension.
pub trait RecordExtension: Send + Sync + 'static {
    /// The attributes a write accepts that no pipeline stage may see.
    fn input_only(&self) -> &'static [&'static str];

    /// The write-only inputs a create takes that no record stores, served in the collection's
    /// definition so a form can hold and send them (kn-dev spec p6/09 C18,
    /// [`core_metadata::collection_schema::serve_inputs`]). The default is none.
    fn served_inputs(&self) -> &'static [core_metadata::collection_schema::InputAttribute] {
        &[]
    }

    /// The computed attributes of the records `ids`, read in the request's transaction. Every
    /// id the answer renders gets an entry; a record without state gets the defaults.
    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>>;

    /// [`Self::computed`] for one reader (kn-dev spec p6/09 C22): an extension whose attributes
    /// depend on who reads overrides it; the default serves every reader alike.
    fn computed_for<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        ids: &'a [Uuid],
        _reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Computed, ApiError>> {
        self.computed(tx, ids)
    }

    /// The filters of its list this extension answers itself, by the name in `filter[<name>]`
    /// (kn-dev spec p11/07 R7, R22). None of them is a field, so no other query takes one.
    fn list_filters(&self) -> &'static [&'static str] {
        &[]
    }

    /// What the values `given` of [`Self::list_filters`] keep of the list, for `reader`. The list's
    /// own scope holds beside it.
    fn listed<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _given: &'a [(&'static str, String)],
        _reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Kept, ApiError>> {
        Box::pin(async { Ok(Kept::default()) })
    }

    /// Checks a create or an update as `writer`, before it is stored, and answers what the
    /// answer's `meta` says (kn-dev spec p11/02 R11). A refusal counts only once every rule of the
    /// write itself passed, so who may not write learns nothing here.
    fn check_save<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _saving: Saving<'a>,
        _writer: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Map<String, Value>, ApiError>> {
        Box::pin(async { Ok(Map::new()) })
    }

    /// What a single-record read, and the answer to a write, say of record `id` beside
    /// [`Self::computed_for`] (kn-dev spec p11/02 R25).
    fn detail_for<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _id: Uuid,
        _reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Option<Detail>, ApiError>> {
        Box::pin(async { Ok(None) })
    }
}

/// A write as its body asks for it.
#[derive(Clone, Copy, Debug)]
pub struct Saving<'a> {
    /// The record; `None` for a create.
    pub id: Option<Uuid>,
    /// `data.attributes`.
    pub attributes: &'a Map<String, Value>,
}

/// More of one record: attributes in place of the stored ones, and members of its `meta`.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    /// By attribute name.
    pub attributes: Map<String, Value>,
    /// By member name.
    pub meta: Map<String, Value>,
}

impl Detail {
    /// Writes it into `resource`.
    pub fn into_resource(self, resource: &mut Value) {
        for (member, values) in [("attributes", self.attributes), ("meta", self.meta)] {
            if values.is_empty() {
                continue;
            }
            let Some(resource) = resource.as_object_mut() else {
                return;
            };
            let held = resource.entry(member).or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(held) = held {
                held.extend(values);
            }
        }
    }
}

/// `data.attributes` of a body the write itself judges: empty when there is none.
pub fn attributes_of(bytes: &Bytes) -> Map<String, Value> {
    let body = serde_json::from_slice::<Value>(bytes).unwrap_or_default();
    match body.pointer("/data/attributes") {
        Some(Value::Object(attributes)) => attributes.clone(),
        _ => Map::new(),
    }
}

/// What a caller may do with one row of a collection that declares `sharing` (kn-dev spec p11/02
/// R10), as the write judge would answer it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowWrites {
    /// Change the fields an editor changes.
    pub edit: bool,
    /// Change every field.
    pub change: bool,
    /// Delete it.
    pub delete: bool,
}

/// Who reads, as a computed attribute may ask it (kn-dev spec p6/09 C22): the record entry's
/// caller, through the access stage. A read with no caller at hand (an included resource) gets
/// [`Withholding`], which admits nothing.
pub trait Reader: Send + Sync {
    /// The reading user, if the caller is one.
    fn user(&self) -> Option<Uuid>;

    /// Whether the reader holds the system permission `permission`.
    fn holds(&self, permission: &str) -> bool;

    /// The fields of `collection` hidden from the reader, or `None` when the reader may not read
    /// the collection at all (or it does not exist).
    fn hidden<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<BTreeSet<String>>, ApiError>>;

    /// Which of `ids` of `collection` the reader may read.
    fn readable<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: &'a str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<BTreeSet<Uuid>, ApiError>>;

    /// The wire id (kn-dev spec p10/09 R14) of record `id` of `collection`, for a computed
    /// attribute that serves a record's id; the plain UUID where the collection is unknown.
    fn wire_id<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a str,
        id: Uuid,
    ) -> BoxFuture<'a, Result<String, ApiError>> {
        Box::pin(async move { Ok(id.to_string()) })
    }

    /// The access stage's read decision for `collection`: the collection resolved, and the
    /// reader's scope of it; `None` when they may not read it or it does not exist.
    fn decision<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReadDecision>, ApiError>> {
        Box::pin(async { Ok(None) })
    }

    /// What the reader may do with row `id` of `collection`, one that declares `sharing`.
    fn row_writes<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a str,
        _id: Uuid,
    ) -> BoxFuture<'a, Result<RowWrites, ApiError>> {
        Box::pin(async { Ok(RowWrites::default()) })
    }
}

/// The reader of a read with no caller at hand: no user, no permission, no collection, no record.
#[derive(Clone, Copy, Debug, Default)]
pub struct Withholding;

impl Reader for Withholding {
    fn user(&self) -> Option<Uuid> {
        None
    }

    fn holds(&self, _permission: &str) -> bool {
        false
    }

    fn hidden<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a str,
    ) -> BoxFuture<'a, Result<Option<BTreeSet<String>>, ApiError>> {
        Box::pin(async { Ok(None) })
    }

    fn readable<'a>(
        &'a self,
        _tx: &'a mut TenantTx<'_>,
        _collection: &'a str,
        _ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<BTreeSet<Uuid>, ApiError>> {
        Box::pin(async { Ok(BTreeSet::new()) })
    }
}

/// Takes the attributes `names` out of the body's `data.attributes`, as [`Secret`]s. A body
/// that is no JSON object, or has no such attribute, passes through unchanged: the body parser
/// answers it as before.
pub fn take(bytes: &Bytes, names: &[&str]) -> (Bytes, BTreeMap<String, Secret<Value>>) {
    let mut taken = BTreeMap::new();
    let Ok(mut body) = serde_json::from_slice::<Value>(bytes) else {
        return (bytes.clone(), taken);
    };
    let Some(attributes) = body
        .get_mut("data")
        .and_then(|data| data.get_mut("attributes"))
        .and_then(Value::as_object_mut)
    else {
        return (bytes.clone(), taken);
    };
    for name in names {
        if let Some(value) = attributes.remove(*name) {
            taken.insert((*name).to_owned(), Secret::new(value));
        }
    }
    if taken.is_empty() {
        return (bytes.clone(), taken);
    }
    match serde_json::to_vec(&body) {
        Ok(stripped) => (Bytes::from(stripped), taken),
        // Unreachable for a parsed value; never hand the value on.
        Err(_) => (Bytes::from_static(b"{}"), taken),
    }
}

/// The values of the filters a collection answers itself, by name.
pub type OwnFilters = Vec<(&'static str, String)>;

/// The params without the filters `names`, and the values of those, the last of each.
pub fn split(params: &[(String, String)], names: &'static [&'static str]) -> (Vec<(String, String)>, OwnFilters) {
    let named = |key: &str| {
        let name = key.strip_prefix("filter[")?.strip_suffix(']')?;
        let name = name.strip_suffix("][eq").unwrap_or(name);
        names.iter().copied().find(|known| *known == name)
    };
    let mut given: BTreeMap<&'static str, String> = BTreeMap::new();
    let mut rest = Vec::new();
    for (key, value) in params {
        match named(key) {
            Some(name) => {
                given.insert(name, value.clone());
            }
            None => rest.push((key.clone(), value.clone())),
        }
    }
    (rest, given.into_iter().collect())
}

/// Adds `computed` to the `attributes` of each resource in `resources` whose id it holds.
pub fn decorate<'v>(resources: impl IntoIterator<Item = &'v mut Value>, computed: &Computed) {
    for resource in resources {
        let Some(id) = resource
            .get("id")
            .and_then(Value::as_str)
            .and_then(crate::body::stored_uuid)
        else {
            continue;
        };
        let Some(values) = computed.get(&id) else {
            continue;
        };
        let Some(object) = resource.as_object_mut() else {
            continue;
        };
        let attributes = object.entry("attributes").or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(attributes) = attributes {
            for (key, value) in values {
                attributes.insert(key.clone(), value.clone());
            }
        }
    }
}

/// The ids of `resources`.
pub fn ids<'v>(resources: impl IntoIterator<Item = &'v Value>) -> Vec<Uuid> {
    resources
        .into_iter()
        .filter_map(|r| r.get("id").and_then(Value::as_str))
        .filter_map(crate::body::stored_uuid)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn take_removes_the_attribute_and_keeps_the_rest() {
        let body = Bytes::from(
            serde_json::to_vec(&json!({
                "data": {"type": "credentials", "attributes": {"name": "a", "secret": {"token": "canary"}}}
            }))
            .unwrap_or_default(),
        );
        let (stripped, taken) = take(&body, &["secret"]);
        let text = String::from_utf8_lossy(&stripped);
        assert!(!text.contains("canary"));
        assert!(text.contains("\"name\""));
        assert_eq!(
            taken.get("secret").map(|s| s.expose().clone()),
            Some(json!({"token": "canary"}))
        );
    }

    #[test]
    fn split_takes_its_own_filters_alone() {
        let param = |key: &str, value: &str| (key.to_owned(), value.to_owned());
        let params = [
            param("filter[q]", "a"),
            param("filter[name]", "b"),
            param("sort", "name"),
            param("filter[q][eq]", "c"),
            param("filter[q][contains]", "d"),
        ];
        let (rest, given) = split(&params, &["q"]);
        assert_eq!(given, [("q", "c".to_owned())]);
        assert_eq!(rest, [params[1].clone(), params[2].clone(), params[4].clone()]);
    }

    #[test]
    fn take_keeps_null_as_a_value() {
        let body = Bytes::from_static(br#"{"data":{"type":"credentials","attributes":{"secret":null}}}"#);
        let (_, taken) = take(&body, &["secret"]);
        assert!(taken.get("secret").is_some_and(|s| s.expose().is_null()));
    }

    #[test]
    fn take_passes_other_bodies_through() {
        for raw in [
            &b"not json"[..],
            br#"{"data":[]}"#,
            br#"{"data":{"attributes":{"name":"a"}}}"#,
        ] {
            let body = Bytes::copy_from_slice(raw);
            let (out, taken) = take(&body, &["secret"]);
            assert_eq!(out, body);
            assert!(taken.is_empty());
        }
    }

    #[test]
    fn decorate_adds_by_id() {
        let id = Uuid::now_v7();
        let mut resource = json!({"type": "credentials", "id": id.to_string(), "attributes": {"name": "a"}});
        let computed = BTreeMap::from([(id, Map::from_iter([("secretSet".to_owned(), json!(true))]))]);
        decorate([&mut resource], &computed);
        assert_eq!(resource["attributes"]["secretSet"], json!(true));
        assert_eq!(resource["attributes"]["name"], json!("a"));
    }
}
