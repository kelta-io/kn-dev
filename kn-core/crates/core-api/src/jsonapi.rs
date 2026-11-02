//! JSON:API documents (spec p1/08 → Resource and document contract): the resource, the single
//! and list documents, the list's `meta` and `links`, and the media type (R7, R8, R10, R35).

use std::collections::BTreeSet;

use axum::http::{HeaderMap, header};
use core_metadata::history::{Change, Version};
use core_metadata::resource::resource;
use core_metadata::store::Record;
use core_model::Collection;
use core_query::{DiffTarget, Page, engine};
use serde_json::{Map, Value, json};
use url::form_urlencoded;

/// The JSON:API media type.
pub const JSON_API: &str = "application/vnd.api+json";

/// The default media type.
pub const JSON: &str = "application/json";

/// Whether `Accept` names `application/vnd.api+json` (R35, C31: never `406`).
pub fn wants_json_api(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(JSON_API))
        })
}

/// A record as a resource, with the sparse fieldset applied (R7, R18, C16): the named
/// attributes and relationships plus `id`, `type` and the audit attributes.
pub fn record(collection: &Collection, record: &Record, fields: Option<&BTreeSet<String>>) -> Value {
    let mut value = resource(collection, record);
    if fields.is_some() {
        for member in ["attributes", "relationships"] {
            if let Some(Value::Object(map)) = value.get_mut(member) {
                map.retain(|name, _| engine::keep(fields, name));
            }
        }
        if value
            .get("relationships")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
            && let Value::Object(map) = &mut value
        {
            map.remove("relationships");
        }
    }
    value
}

/// One metadata version as a `record-versions` resource (kn-protocol record-version.v1).
pub fn version(version: &Version) -> Value {
    json!({
        "type": "record-versions",
        "id": version.id.to_string(),
        "attributes": serde_json::to_value(version).unwrap_or(Value::Null),
    })
}

/// A diff as a `metadata-diffs` resource (kn-protocol metadata-diff.v1): its id is
/// `<recordId>:<from>:<to>`.
pub fn diff(record_id: &str, from: i64, to: DiffTarget, changes: &[Change]) -> Value {
    let to = match to {
        DiffTarget::Version(n) => json!(n),
        DiffTarget::Current => json!("current"),
    };
    let to_id = to.as_str().map_or_else(|| to.to_string(), str::to_owned);
    json!({
        "type": "metadata-diffs",
        "id": format!("{record_id}:{from}:{to_id}"),
        "attributes": {
            "recordId": record_id,
            "from": from,
            "to": to,
            "changes": changes,
        },
    })
}

/// The query of a link: every parameter but the page's, in order with every repeated value
/// (C17), then `page[number]` and `page[size]`.
fn link(path: &str, params: &[(String, String)], number: u64, size: u64) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    for (key, value) in params {
        if key != "page[number]" && key != "page[size]" {
            query.append_pair(key, value);
        }
    }
    query.append_pair("page[number]", &number.to_string());
    query.append_pair("page[size]", &size.to_string());
    format!("{path}?{}", query.finish())
}

/// The list document (R8, R10): `data`, `meta`, `metadata` (the same object) and `links`.
/// `path` is the request path without the tenant prefix (`/api/…`): links are relative to the
/// tenant's API base, as `meta.path` is (spec p1/08 → Slice 11).
pub fn list(
    collection: &Collection,
    records: &[Record],
    total: u64,
    page: &Page,
    fields: Option<&BTreeSet<String>>,
    path: &str,
    params: &[(String, String)],
) -> Value {
    let data: Vec<Value> = records.iter().map(|r| record(collection, r, fields)).collect();
    let pages = page.total_pages(total);
    let mut meta = json!({
        "totalCount": total,
        "currentPage": page.number,
        "pageSize": page.size,
        "totalPages": pages,
    });
    if let (Some(requested), Value::Object(map)) = (page.requested, &mut meta) {
        map.insert("requestedPageSize".into(), Value::from(requested));
        map.insert("pageSizeClamped".into(), Value::Bool(true));
    }
    let prev = (page.number > 1).then(|| link(path, params, page.number - 1, page.size));
    let next = (page.number < pages).then(|| link(path, params, page.number.saturating_add(1), page.size));
    json!({
        "data": data,
        "meta": meta,
        "metadata": meta,
        "links": {
            "self": link(path, params, page.number, page.size),
            "prev": prev,
            "next": next,
        },
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use axum::http::HeaderValue;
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

    /// R7: every served field in field order with `null` when unset, a reference twice, no
    /// server-only field.
    #[test]
    fn resource_shape() {
        let value = record(&gadgets(), &stored(), None);
        // Key order depends on serde_json's `preserve_order`, which another crate may enable.
        insta::with_settings!({ sort_maps => true }, {
            insta::assert_json_snapshot!(value);
        });
        assert!(value["attributes"].get("token").is_none());
        let sparse: BTreeSet<String> = ["name".to_owned()].into();
        let value = record(&gadgets(), &stored(), Some(&sparse));
        let attributes: BTreeSet<&str> = value["attributes"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            attributes,
            ["createdAt", "createdBy", "name", "updatedAt", "updatedBy"].into()
        );
        assert!(value["relationships"].get("owner").is_none());
        assert!(value["relationships"].get("createdBy").is_some());
    }

    /// C32: times are RFC 3339 in UTC with `Z` and the stored microseconds.
    #[test]
    fn time_format_rfc3339_utc() {
        let value = record(&gadgets(), &stored(), None);
        for name in ["createdAt", "updatedAt", "seen"] {
            let text = value["attributes"][name].as_str().unwrap();
            assert!(text.ends_with('Z'), "{text}");
            assert!(text.parse::<jiff::Timestamp>().is_ok(), "{text}");
        }
    }

    /// R8, C17: links keep every other parameter, repeats included, then the page.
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
        let doc = list(&gadgets(), &[], 3, &page, None, "/api/gadgets", &params);
        assert_eq!(
            doc["links"]["next"],
            "/api/gadgets?filter%5Bname%5D%5Bin%5D=a&filter%5Bname%5D%5Bin%5D=b+c&page%5Bnumber%5D=3&page%5Bsize%5D=1"
        );
        assert!(doc["links"]["prev"].as_str().unwrap().contains("page%5Bnumber%5D=1&"));
        assert_eq!(doc["meta"], doc["metadata"]);
        assert_eq!(doc["meta"]["totalPages"], 3);
        let last = Page::parse(Some("3"), Some("1"), &limits);
        let doc = list(&gadgets(), &[], 3, &last, None, "/api/gadgets", &params);
        assert_eq!(doc["links"]["next"], Value::Null);
        let first = Page::parse(None, Some("500"), &limits);
        let doc = list(&gadgets(), &[], 0, &first, None, "/api/gadgets", &[]);
        assert_eq!(doc["links"]["prev"], Value::Null);
        assert_eq!(doc["meta"]["pageSizeClamped"], true);
        assert_eq!(doc["meta"]["requestedPageSize"], 500);
        assert_eq!(doc["meta"]["totalPages"], 0);
    }

    /// R35, C31: `application/vnd.api+json` only when `Accept` names it.
    #[test]
    fn media_type_follows_accept() {
        let mut headers = HeaderMap::new();
        assert!(!wants_json_api(&headers));
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html, application/vnd.api+json;q=0.9"),
        );
        assert!(wants_json_api(&headers));
        headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        assert!(!wants_json_api(&headers));
    }
}
