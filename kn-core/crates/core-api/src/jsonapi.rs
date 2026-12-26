//! JSON:API documents (spec p1/08 → Resource and document contract; spec p2/40 → Resources):
//! the record resource, the history resources, and the list document with `meta.page` and the
//! pagination links. Every document is rendered by kn-jsonapi as `application/vnd.api+json`.

use std::collections::BTreeSet;

use core_metadata::history::{Change, Version};
use core_metadata::resource::resource;
use core_metadata::store::Record;
use core_model::Collection;
use core_query::{DiffTarget, Page, engine};
use kn_jsonapi::{DocumentError, Identifier, LinkBuilder, Relationship, Resource, page_meta};
use serde_json::{Map, Value, json};

/// A record as a resource, with the sparse fieldset applied (R7, R18; spec p2/40 rule 9):
/// exactly the named attributes and relationships, plus `type`, `id` and `links`.
pub fn record(
    collection: &Collection,
    record: &Record,
    fields: Option<&BTreeSet<String>>,
    links: &LinkBuilder,
) -> Result<Value, DocumentError> {
    let mut value = resource(collection, record, links)?;
    if fields.is_some() {
        for member in ["attributes", "relationships"] {
            if let Some(Value::Object(map)) = value.get_mut(member) {
                map.retain(|name, _| engine::keep(fields, name));
            }
            let empty = value.get(member).and_then(Value::as_object).is_some_and(Map::is_empty);
            if empty && let Value::Object(map) = &mut value {
                map.remove(member);
            }
        }
    }
    Ok(value)
}

/// A stored record's values with the ids of `id` and of every reference field as wire ids (kn-dev
/// spec p10/09 R18): the snapshot of a version and the sides of a diff. The collection's current
/// definition reads them by field name.
pub fn wire_values(collection: &Collection, values: &Map<String, Value>) -> Map<String, Value> {
    values
        .iter()
        .map(|(name, value)| (name.clone(), wire_value(collection, name, value, values)))
        .collect()
}

fn wire_value(collection: &Collection, name: &str, value: &Value, siblings: &Map<String, Value>) -> Value {
    if collection
        .field(name)
        .is_some_and(|field| field.entry.is_defined_values())
    {
        return core_metadata::resource::wire_defined_value(&collection.prefixes, value);
    }
    let Value::String(id) = value else {
        return value.clone();
    };
    if name == "id" {
        return Value::String(collection.prefixes.wire(collection.name(), id));
    }
    let Some(field) = collection.field(name) else {
        return value.clone();
    };
    let target = field.target().map(str::to_owned).or_else(|| {
        let sibling = field.type_field()?;
        siblings.get(sibling)?.as_str().map(str::to_owned)
    });
    match target {
        Some(target) => Value::String(collection.prefixes.wire(&target, id)),
        None => value.clone(),
    }
}

/// A diff's changes with each side served as [`wire_values`] serves it.
fn wire_changes(collection: &Collection, changes: &[Change]) -> Vec<Value> {
    changes
        .iter()
        .map(|c| {
            let mut value = json!({
                "field": c.field,
                "from": wire_value(collection, &c.field, &c.from, &Map::new()),
                "to": wire_value(collection, &c.field, &c.to, &Map::new()),
            });
            if collection
                .field(&c.field)
                .is_some_and(|field| field.entry.is_defined_values())
            {
                // Both sides have already been projected for the caller by the history reader.
                let empty = Map::new();
                let from = core_metadata::defined::split(&c.from).map_or(&empty, |(_, values)| values);
                let to = core_metadata::defined::split(&c.to).map_or(&empty, |(_, values)| values);
                value["meta"] = json!({"keys": core_metadata::defined::changed_keys(from, to)});
            }
            value
        })
        .collect()
}

/// One metadata version as a `record-versions` resource (kn-protocol record-version.v1; spec
/// p2/40 A15): its foreign keys are relationships `collection`, `record` and `changedBy`.
pub fn version(
    collection: &Collection,
    record_id: &str,
    version: &Version,
    links: &LinkBuilder,
) -> Result<Value, DocumentError> {
    // Kn-dev spec p10/09 R18: a relationship's id carries its target collection's prefix.
    let wire = |kind: &str, id: String| collection.prefixes.wire(kind, &id);
    let changed_by = version
        .changed_by
        .map(|id| Identifier::new("users", wire("users", id.to_string())));
    let mut resource = Resource::new(
        "record-versions",
        core_model::prefixes::register_wire("record-versions", version.id),
    )
    .attribute("versionNumber", version.version_number)
    .attribute("changeType", version.change_type.clone())
    .attribute("changeSource", version.change_source.clone())
    .attribute("applyId", version.apply_id.map(|id| id.to_string()))
    .attribute("changedFields", json!(version.changed_fields))
    .attribute("snapshot", Value::Object(wire_values(collection, &version.snapshot)))
    .relationship(
        "collection",
        Relationship::to_one(Some(Identifier::new(
            "collections",
            wire("collections", version.collection_id.to_string()),
        ))),
    )
    .relationship(
        "record",
        Relationship::to_one(Some(Identifier::new(
            collection.name(),
            wire(collection.name(), version.record_id.to_string()),
        ))),
    )
    .self_link(links.path(&[
        collection.name(),
        record_id,
        "_history",
        &version.version_number.to_string(),
    ]));
    // Spec p2/24 §5.4: these two follow `updatedAt` and `updatedBy`.
    if !version.created_at.is_empty() {
        resource = resource.attribute("createdAt", version.created_at.clone());
    }
    if !version.changed_by_hidden {
        resource = resource.relationship("changedBy", Relationship::to_one(changed_by));
        // Kn-dev spec p5/01 C17: the module a delegated write came through, read exactly when
        // `changedBy` is.
        if let Some(via) = version.changed_via {
            resource = resource.relationship(
                "changedVia",
                Relationship::to_one(Some(Identifier::new("users", wire("users", via.to_string())))),
            );
        }
    }
    // Kn-dev spec p3/06 C11: a record tool's write names its run.
    if let Some(run) = version.flow_run {
        resource = resource.relationship(
            "flowRun",
            Relationship::to_one(Some(Identifier::new("flow-runs", wire("flow-runs", run.to_string())))),
        );
    }
    // Kn-dev spec p6/09 C19: a bulk record job's row names its job.
    if let Some(job) = version.bulk_job {
        resource = resource.relationship(
            "bulkJob",
            Relationship::to_one(Some(Identifier::new("bulk-jobs", wire("bulk-jobs", job.to_string())))),
        );
    }
    // Kn-dev spec p3/11 C10: an approval outcome's write names its request.
    if let Some(request) = version.approval_request {
        resource = resource.relationship(
            "approvalRequest",
            Relationship::to_one(Some(Identifier::new(
                "approval-requests",
                wire("approval-requests", request.to_string()),
            ))),
        );
    }
    // Kn-dev spec p4/11 C19: the fields a module's hooks set, with the install's principal.
    if !version.module_changes.is_empty() {
        resource = resource.attribute("moduleChanges", json!(version.module_changes));
    }
    resource.build()
}

/// A diff as a `metadata-diffs` resource (kn-protocol metadata-diff.v1): its id is
/// `<recordId>:<from>:<to>`; `links.self` the request that computes it.
pub fn diff(
    collection: &Collection,
    record_id: &str,
    from: i64,
    to: DiffTarget,
    changes: &[Change],
    links: &LinkBuilder,
) -> Result<Value, DocumentError> {
    let to = match to {
        DiffTarget::Version(n) => json!(n),
        DiffTarget::Current => json!("current"),
    };
    let to_id = to.as_str().map_or_else(|| to.to_string(), str::to_owned);
    let self_link = LinkBuilder::with_query(
        &links.path(&[collection.name(), record_id, "_diff"]),
        &[("fromVersion", from.to_string()), ("toVersion", to_id.clone())],
    );
    Resource::new("metadata-diffs", format!("{record_id}:{from}:{to_id}"))
        .attribute("fromVersion", from)
        .attribute("toVersion", to)
        .attribute("changes", json!(wire_changes(collection, changes)))
        .relationship(
            "record",
            Relationship::to_one(Some(Identifier::new(collection.name(), record_id))),
        )
        .self_link(self_link)
        .build()
}

/// Adds to `resource` the to-many linkage an include found for it (spec p2/03 → Include
/// contract, step 6): `relationships.<name>.data` for each relationship the resource still has
/// (a fieldset may have left it out).
pub fn link_to_many(resource: &mut Value, linkage: &core_query::include::Linkage, prefixes: &core_model::Prefixes) {
    // The linkage is keyed by stored ids; the resource carries its wire id (kn-dev spec p10/09 R14).
    let id = resource.get("id").and_then(Value::as_str).unwrap_or_default();
    let key = (
        resource
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        kn_wire_id::decode(id).map_or_else(|_| id.to_owned(), |(_, uuid)| uuid.to_string()),
    );
    let Some(found) = linkage.get(&key) else {
        return;
    };
    let Some(Value::Object(relationships)) = resource.get_mut("relationships") else {
        return;
    };
    for (name, children) in found {
        if let Some(Value::Object(relationship)) = relationships.get_mut(name) {
            let data: Vec<Value> = children
                .iter()
                .map(|(kind, id)| json!({ "type": kind, "id": prefixes.wire(kind, id) }))
                .collect();
            relationship.insert("data".into(), Value::Array(data));
        }
    }
}

/// The `record-aggregates` document (spec p2/03 → Aggregate contract): one resource whose
/// `links.self` is the canonical request and whose `id` is derived from it.
pub fn aggregate(
    collection: &Collection,
    collection_id: String,
    query: &core_query::aggregate::AggregateQuery,
    groups: &[core_query::aggregate::Group],
    links: &LinkBuilder,
) -> Result<Value, DocumentError> {
    let self_link = LinkBuilder::with_query(&links.path(&[collection.name(), "_aggregate"]), &query.canonical);
    let total: u64 = groups.iter().map(|g| g.count).sum();
    let groups: Vec<Value> = groups
        .iter()
        .map(|group| {
            let mut object = Map::new();
            object.insert("key".into(), Value::Object(group.key.clone()));
            object.insert("count".into(), json!(group.count));
            for (measure, values) in &group.measures {
                object.insert(measure.member().into(), Value::Object(values.clone()));
            }
            Value::Object(object)
        })
        .collect();
    let group_by: Vec<&str> = query.group_by.iter().map(|f| f.name.as_str()).collect();
    let mut resource = Resource::new("record-aggregates", core_query::aggregate::id_of(&self_link))
        .attribute("groupBy", json!(group_by))
        .attribute("total", total)
        .attribute("groups", Value::Array(groups));
    // Kn-dev spec p2/43 R6: the unit used and the zone, only with `timeBucket`.
    if let Some(bucket) = &query.bucket {
        resource = resource
            .attribute("timeBucket", bucket.unit.name())
            .attribute("timeZone", json!(bucket.zone));
    }
    let data = resource
        .relationship(
            "collection",
            Relationship::to_one(Some(Identifier::new(
                "collections",
                collection.prefixes.wire("collections", &collection_id),
            ))),
        )
        .self_link(self_link.clone())
        .build()?;
    Ok(json!({ "data": data, "links": { "self": self_link } }))
}

/// The list document (R8, R10; spec p2/40 D5, rule 10): `data`, `meta.page`, and the links
/// `self`, `first`, `last`, `prev`, `next` under `/{slug}/api/<collection>` with every other
/// parameter of the request.
pub fn list(
    collection: &Collection,
    records: &[Record],
    total: u64,
    page: &Page,
    fields: Option<&BTreeSet<String>>,
    links: &LinkBuilder,
    params: &[(String, String)],
) -> Result<Value, DocumentError> {
    let data = records
        .iter()
        .map(|r| record(collection, r, fields, links))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(list_resources(collection, data, total, page, links, params))
}

/// List envelope over resources already authorized/computed/projected by one request context.
pub fn list_resources(
    collection: &Collection,
    data: Vec<Value>,
    total: u64,
    page: &Page,
    links: &LinkBuilder,
    params: &[(String, String)],
) -> Value {
    paged(&links.path(&[collection.name()]), data, total, page, params)
}

/// A paged list document at `path`: `meta.page` and the page links.
pub fn paged(path: &str, data: Vec<Value>, total: u64, page: &Page, params: &[(String, String)]) -> Value {
    let pages = page.total_pages(total);
    json!({
        "data": data,
        "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
        "links": LinkBuilder::page_links(path, params, page.number, page.size, pages),
    })
}

/// A write's answer to a caller without READ on it (spec p2/24 R11): `type`, `id` and
/// `links.self`; operation receipts join under `meta`.
pub fn receipt(
    collection: &Collection,
    record: &core_metadata::store::Record,
    links: &LinkBuilder,
) -> Result<Value, kn_jsonapi::DocumentError> {
    core_metadata::resource::resource_with(collection, links, |_| false, |name| record.get(name).cloned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_query::PageLimits;

    use super::*;
    use crate::testing::gadgets;

    fn stored() -> Record {
        let mut record = Record::new();
        for (k, v) in [
            ("id", json!("0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6")),
            ("createdAt", json!("2026-03-01T10:00:00.123456Z")),
            ("createdBy", json!("0192f1a2-b3c4-7d5e-8f70-000000000001")),
            ("updatedAt", json!("2026-03-01T10:00:00Z")),
            ("updatedBy", Value::Null),
            ("name", json!("Widget")),
            ("size", json!(3)),
            ("seen", json!("2026-03-01T08:00:00.5Z")),
            ("owner", json!("0192f1a2-b3c4-7d5e-8f70-000000000002")),
            ("token", json!("secret")),
        ] {
            record.insert(k.into(), v);
        }
        record
    }

    fn links() -> LinkBuilder {
        LinkBuilder::new("acme")
    }

    /// R7; spec p2/40 R6, R8: every served field in field order with `null` when unset, a
    /// reference only as a relationship, no server-only field; a sparse fieldset keeps exactly
    /// the named fields.
    #[test]
    fn resource_shape() {
        let value = record(&gadgets(), &stored(), None, &links()).unwrap();
        let wire = serde_json::to_string(&value).unwrap();
        assert!(!wire.contains("$serde_json::private::Number"));
        let wire_value: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(wire_value, value, "wire JSON preserves exact numeric values");
        assert_eq!(wire_value["attributes"]["size"].as_u64(), Some(3));
        // Snapshot actual sorted wire JSON, bypassing Insta's private Number token visitor.
        insta::assert_snapshot!(core_model::canonical::to_canonical_pretty(&wire_value));
        assert!(value["attributes"].get("token").is_none());
        let sparse: BTreeSet<String> = ["name".to_owned()].into();
        let value = record(&gadgets(), &stored(), Some(&sparse), &links()).unwrap();
        let attributes: BTreeSet<&str> = value["attributes"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(attributes, ["name"].into());
        assert!(value.get("relationships").is_none());
        let document = json!({"jsonapi": {"version": "1.1"}, "data": value});
        assert!(kn_jsonapi::check::document(&document).is_empty());
    }

    /// C32: times are RFC 3339 in UTC with `Z` and the stored microseconds.
    #[test]
    fn time_format_rfc3339_utc() {
        let value = record(&gadgets(), &stored(), None, &links()).unwrap();
        for name in ["createdAt", "updatedAt", "seen"] {
            let text = value["attributes"][name].as_str().unwrap();
            assert!(text.ends_with('Z'), "{text}");
            assert!(text.parse::<jiff::Timestamp>().is_ok(), "{text}");
        }
    }

    /// P10/09 R15: the aggregate identifies its collection by the target's wire prefix.
    #[test]
    fn aggregate_collection_relationship_is_wire() {
        let collection = gadgets();
        let stored = "0193e0a2-7c4b-7d1e-9a10-3b2c4d5e6f70";
        // The canonical vector shared with the protocol example avoids parsing stored UUIDs
        // in this JSON:API boundary.
        let expected = "col_02yZUmTs6Qh190PCnJ0dwu";
        let query = core_query::aggregate::parse(
            &[],
            &collection,
            &core_query::ReadScope::testing_all(),
            core_query::aggregate::Limits::new(200, 3),
        )
        .unwrap();
        // The stored UUID is encoded here; already-wired input keeps its exact spelling.
        for input in [stored, expected] {
            let document = aggregate(&collection, input.to_owned(), &query, &[], &links()).unwrap();
            assert_eq!(
                document["data"]["relationships"]["collection"]["data"],
                json!({"type":"collections", "id": expected})
            );
            assert_eq!(
                document["data"]["id"],
                core_query::aggregate::id_of("/acme/api/gadgets/_aggregate")
            );
        }
    }

    /// R8, C17; spec p2/40 D5, D8, rule 10: links carry the slug and keep every other
    /// parameter, repeats included, then the page; paging metadata is `meta.page`.
    #[test]
    fn links_keep_params_and_page() {
        let limits = PageLimits {
            default_size: 20,
            max_size: 200,
        };
        let params = vec![
            ("filter[name][in]".to_owned(), "a".to_owned()),
            ("filter[name][in]".to_owned(), "b c".to_owned()),
            ("page[number]".to_owned(), "2".to_owned()),
            ("page[size]".to_owned(), "1".to_owned()),
        ];
        let page = Page::parse(Some("2"), Some("1"), &limits);
        let doc = list(&gadgets(), &[], 3, &page, None, &links(), &params).unwrap();
        assert_eq!(
            doc["links"]["next"],
            "/acme/api/gadgets?filter%5Bname%5D%5Bin%5D=a&filter%5Bname%5D%5Bin%5D=b%20c&page%5Bnumber%5D=3&page%5Bsize%5D=1"
        );
        assert!(doc["links"]["prev"].as_str().unwrap().contains("page%5Bnumber%5D=1&"));
        assert!(doc.get("metadata").is_none());
        assert_eq!(doc["meta"]["page"]["totalPages"], 3);
        assert_eq!(doc["meta"]["page"]["total"], 3);
        let last = Page::parse(Some("3"), Some("1"), &limits);
        let doc = list(&gadgets(), &[], 3, &last, None, &links(), &params).unwrap();
        assert_eq!(doc["links"]["next"], Value::Null);
        let first = Page::parse(None, Some("500"), &limits);
        let doc = list(&gadgets(), &[], 0, &first, None, &links(), &[]).unwrap();
        assert_eq!(doc["links"]["prev"], Value::Null);
        assert_eq!(doc["meta"]["page"]["clamped"], true);
        assert_eq!(doc["meta"]["page"]["requestedSize"], 500);
        assert_eq!(doc["meta"]["page"]["totalPages"], 0);
        let mut document = doc.clone();
        document["jsonapi"] = json!({"version": "1.1"});
        assert!(kn_jsonapi::check::document(&document).is_empty());
    }
}
