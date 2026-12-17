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
use futures::future::BoxFuture;
use kn_config::Secret;
use kn_db::TenantTx;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::ApiError;

/// The computed attributes of some records, by id.
pub type Computed = BTreeMap<Uuid, Map<String, Value>>;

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

/// Adds `computed` to the `attributes` of each resource in `resources` whose id it holds.
pub fn decorate<'v>(resources: impl IntoIterator<Item = &'v mut Value>, computed: &Computed) {
    for resource in resources {
        let Some(id) = resource
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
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
        .filter_map(|id| Uuid::parse_str(id).ok())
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
