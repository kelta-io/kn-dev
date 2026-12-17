//! Kelta Next's router goldens (spec p1/08 Q16): the user-collection requests of today's
//! `DynamicCollectionRouterGoldenTest`, replayed in order against a seeded tenant through the
//! record routes, each answer recorded with `insta` (`cargo insta review`). Ids, times, request
//! ids and ETags are normalized. A snapshot change is a contract change: review it like code.
//!
//! The seed follows the reference's `accounts` and `regions`, with the edits Kelta Next makes:
//! real UUIDs (the reference's `acc-1` labels are the snapshot's names for them), no
//! server-only or orphan columns (no Phase 1 user field is server-only, C15), and an `owner`
//! lookup to `users` in place of the reference's unresolved user ids. `create_validation_error`
//! sends a number field a word, since the reference's validator was a fake. The `child_*`,
//! system-collection goldens are not here (Q16, X1). Spec p2/03 adds the `include` and
//! `_aggregate` goldens ([`include_golden`]), on the same seed plus `contacts` and `notes`.

use std::collections::BTreeMap;

use reqwest::Method;
use serde_json::{Map, Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::{Harness, JSON_API, read};

/// One golden: a name, a method, a path under `/{slug}/api/` with `{label}` placeholders, and
/// an optional body (sent as JSON:API unless `content_type` says otherwise).
struct Golden {
    name: &'static str,
    method: Method,
    path: &'static str,
    body: Option<&'static str>,
    content_type: &'static str,
    if_match: IfMatch,
    /// Collections the access stage refuses for this request.
    deny: &'static [&'static str],
}

/// The `If-Match` a golden sends.
enum IfMatch {
    None,
    Value(&'static str),
    /// The record's current ETag, read with a `GET` of the path first.
    Current,
}

const fn golden(name: &'static str, method: Method, path: &'static str, body: Option<&'static str>) -> Golden {
    Golden {
        name,
        method,
        path,
        body,
        content_type: JSON_API,
        if_match: IfMatch::None,
        deny: &[],
    }
}

const fn with_if_match(mut g: Golden, if_match: IfMatch) -> Golden {
    g.if_match = if_match;
    g
}

fn goldens() -> Vec<Golden> {
    use IfMatch::{Current, Value as Tag};
    vec![
        // List.
        golden("list_default", Method::GET, "accounts", None),
        golden("list_paging", Method::GET, "accounts?page[number]=2&page[size]=2", None),
        golden("list_page_size_clamped", Method::GET, "accounts?page[size]=500", None),
        golden("list_sort_desc", Method::GET, "accounts?sort=-name", None),
        golden("list_filter_eq", Method::GET, "accounts?filter[name][eq]=Acme", None),
        golden(
            "list_filter_unknown_field",
            Method::GET,
            "accounts?filter[nope][eq]=x",
            None,
        ),
        golden(
            "list_sparse_fields",
            Method::GET,
            "accounts?fields[accounts]=name,slug",
            None,
        ),
        golden(
            "list_include_unknown",
            Method::GET,
            "accounts?include=bogus,contacts",
            None,
        ),
        golden("list_unknown_collection", Method::GET, "nope", None),
        // Get.
        golden("get_found", Method::GET, "accounts/{acc-1}", None),
        golden("get_not_found_display_lookup", Method::GET, "accounts/acc-999", None),
        golden(
            "get_not_found_uuid",
            Method::GET,
            "accounts/00000000-0000-0000-0000-000000000999",
            None,
        ),
        golden("get_by_display_field", Method::GET, "accounts/beta", None),
        golden("get_unknown_collection", Method::GET, "nope/x", None),
        // Create.
        golden(
            "create_valid",
            Method::POST,
            "accounts",
            Some(
                r#"{"data":{"type":"accounts","attributes":{"name":"Delta","slug":"delta","amount":5},
                "relationships":{"region":{"data":{"type":"regions","id":"{reg-2}"}},
                "owner":{"data":{"type":"users","id":"{admin}"}}}}}"#,
            ),
        ),
        golden(
            "create_plain_body",
            Method::POST,
            "accounts",
            Some(r#"{"name":"Plain","slug":"plain"}"#),
        ),
        golden(
            "create_null_relationship",
            Method::POST,
            "accounts",
            Some(
                r#"{"data":{"type":"accounts","attributes":{"name":"Eps","slug":"eps"},
                "relationships":{"region":{"data":null},"ignored":{"meta":{}}}}}"#,
            ),
        ),
        golden(
            "create_validation_error",
            Method::POST,
            "accounts",
            Some(r#"{"data":{"type":"accounts","attributes":{"name":"INVALID","slug":"bad","amount":"lots"}}}"#),
        ),
        golden(
            "create_duplicate",
            Method::POST,
            "accounts",
            Some(r#"{"data":{"type":"accounts","attributes":{"name":"DUP","slug":"acme"}}}"#),
        ),
        golden(
            "create_read_only",
            Method::POST,
            "permissions",
            Some(r#"{"data":{"attributes":{"name":"x"}}}"#),
        ),
        golden("create_unknown_collection", Method::POST, "nope", Some("{}")),
        golden("create_malformed_json", Method::POST, "accounts", Some(r#"{"data":"#)),
        Golden {
            content_type: "text/plain",
            ..golden(
                "create_unsupported_media_type",
                Method::POST,
                "accounts",
                Some("name=x"),
            )
        },
        // Update.
        golden(
            "put_valid",
            Method::PUT,
            "accounts/{acc-1}",
            Some(r#"{"data":{"type":"accounts","id":"{acc-1}","attributes":{"name":"Acme 2"}}}"#),
        ),
        golden(
            "patch_partial",
            Method::PATCH,
            "accounts/{acc-2}",
            Some(r#"{"data":{"type":"accounts","id":"{acc-2}","attributes":{"slug":"beta-2"}}}"#),
        ),
        golden(
            "patch_relationships",
            Method::PATCH,
            "accounts/{acc-1}",
            Some(
                r#"{"data":{"type":"accounts","id":"{acc-1}","relationships":{
                "region":{"data":{"type":"regions","id":"{reg-2}"}},
                "owner":{"data":{"type":"users","id":"{admin}"}}}}}"#,
            ),
        ),
        with_if_match(
            golden(
                "patch_if_match_match",
                Method::PATCH,
                "accounts/{acc-1}",
                Some(r#"{"data":{"attributes":{"name":"Locked"}}}"#),
            ),
            Current,
        ),
        with_if_match(
            golden(
                "patch_if_match_mismatch",
                Method::PATCH,
                "accounts/{acc-1}",
                Some(r#"{"data":{"attributes":{"name":"Locked"}}}"#),
            ),
            Tag("\"stale\""),
        ),
        with_if_match(
            golden(
                "patch_if_match_wildcard",
                Method::PATCH,
                "accounts/{acc-1}",
                Some(r#"{"data":{"attributes":{"name":"Any"}}}"#),
            ),
            Tag("*"),
        ),
        with_if_match(
            golden(
                "patch_if_match_missing_record",
                Method::PATCH,
                "accounts/{missing}",
                Some(r#"{"data":{"attributes":{"name":"Ghost"}}}"#),
            ),
            Tag("\"stale\""),
        ),
        golden(
            "patch_not_found",
            Method::PATCH,
            "accounts/{missing}",
            Some(r#"{"data":{"attributes":{"name":"Ghost"}}}"#),
        ),
        golden(
            "patch_validation_error",
            Method::PATCH,
            "accounts/{acc-1}",
            Some(r#"{"data":{"attributes":{"amount":"lots"}}}"#),
        ),
        golden("patch_unknown_collection", Method::PATCH, "nope/x", Some("{}")),
        // Delete.
        golden("delete_found", Method::DELETE, "accounts/{acc-2}", None),
        golden("delete_not_found", Method::DELETE, "accounts/{missing}", None),
        with_if_match(
            golden("delete_if_match_mismatch", Method::DELETE, "accounts/{acc-1}", None),
            Tag("\"stale\""),
        ),
        with_if_match(
            golden("delete_if_match_match", Method::DELETE, "accounts/{acc-3}", None),
            Current,
        ),
        golden("delete_unknown_collection", Method::DELETE, "nope/x", None),
        // Routing (R3).
        golden("routing_five_segments", Method::GET, "accounts/{acc-1}/x/y", None),
        golden(
            "routing_post_on_record_path",
            Method::POST,
            "accounts/{acc-1}",
            Some(r#"{"data":{"attributes":{"name":"x"}}}"#),
        ),
    ]
}

/// Labels and the values they stand for; replaces each way in both directions.
struct Labels(BTreeMap<String, String>);

impl Labels {
    fn fill(&self, text: &str) -> String {
        self.0.iter().fold(text.to_owned(), |text, (label, value)| {
            text.replace(&format!("{{{label}}}"), value)
        })
    }

    /// `value` with every known id replaced by its label, every other UUID by `<id>`, and every
    /// time by `<time>`.
    fn normalize(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                let mut text = crate::testing::unwire(text);
                for (label, id) in &self.0 {
                    text = text.replace(id.as_str(), label);
                }
                if uuid::Uuid::parse_str(&text).is_ok() {
                    return json!("<id>");
                }
                if is_time(&text) {
                    return json!("<time>");
                }
                Value::String(uuid_free(&text))
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| self.normalize(v)).collect()),
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, v) in map {
                    let v = if key == "requestId" {
                        json!("<request-id>")
                    } else {
                        self.normalize(v)
                    };
                    out.insert(key.clone(), v);
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

/// `text` with each UUID inside it replaced by `<id>`.
fn uuid_free(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(index) = rest.find(|c: char| c.is_ascii_hexdigit()) {
        let candidate = rest.get(index..index + 36);
        if let Some(candidate) = candidate
            && uuid::Uuid::parse_str(candidate).is_ok()
        {
            out.push_str(&rest[..index]);
            out.push_str("<id>");
            rest = &rest[index + 36..];
        } else {
            let next = index + rest[index..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&rest[..next]);
            rest = &rest[next..];
        }
    }
    out.push_str(rest);
    out
}

/// `value` with every object's keys sorted, whether or not serde_json's `preserve_order` is on.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let entries: BTreeMap<String, Value> = map.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            Value::Object(entries.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// Whether `text` is a served instant (`YYYY-MM-DDTHH:MM:SS…Z`, C32).
fn is_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && text.ends_with('Z')
}

/// Seeds `regions` and `accounts` (the reference's rows, in order) and returns the labels.
async fn seed(h: &Harness) -> Labels {
    h.define(
        "regions",
        Some("name"),
        json!([{"name": "name", "type": "STRING"}]),
        true,
    )
    .await;
    h.define(
        "accounts",
        Some("slug"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "slug", "type": "STRING", "required": true, "unique": true},
            {"name": "amount", "type": "DOUBLE"},
            {"name": "region", "type": "LOOKUP", "reference": {"collection": "regions"}},
            {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
        ]),
        true,
    )
    .await;
    let mut labels = BTreeMap::new();
    labels.insert("admin".to_owned(), h.admin.to_string());
    labels.insert("tenant".to_owned(), h.scope.id().as_uuid().to_string());
    labels.insert("missing".to_owned(), uuid::Uuid::now_v7().to_string());
    for (label, name) in [("reg-1", "North"), ("reg-2", "South")] {
        let created = h.create("regions", json!({"name": name})).await;
        labels.insert(label.to_owned(), super::id(&created));
    }
    let rows = [
        (
            "acc-1",
            json!({"name": "Acme", "slug": "acme", "amount": 100.5}),
            Some(labels["reg-1"].clone()),
        ),
        ("acc-2", json!({"name": "Beta", "slug": "beta", "amount": null}), None),
        (
            "acc-3",
            json!({"name": "Gamma", "slug": "gamma"}),
            Some(labels["reg-2"].clone()),
        ),
    ];
    for (label, attributes, region) in rows {
        let document = super::linked(attributes, &[("region", "regions", region.as_deref())]);
        let created = h.create_document("accounts", document).await;
        labels.insert(label.to_owned(), super::id(&created));
    }
    Labels(labels)
}

/// Q16: every golden's answer (status, the headers a client reads, the document) matches its
/// snapshot.
#[sqlx::test(migrations = false)]
async fn router_golden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let labels = seed(&h).await;
    replay(&h, &labels, goldens()).await;
    h.stop().await;
}

/// Spec p2/03 → Router goldens: the include and aggregate requests on the seed plus
/// [`seed_children`], with `query.include.max-resources` 6 and `query.aggregate.max-groups` 3.
#[sqlx::test(migrations = false)]
async fn include_golden(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(
        pool,
        connect,
        &[
            ("query.include.max-resources", "6"),
            ("query.aggregate.max-groups", "3"),
        ],
    )
    .await;
    let mut labels = seed(&h).await;
    seed_children(&h, &mut labels).await;
    replay(&h, &labels, include_goldens()).await;
    h.stop().await;
}

fn include_goldens() -> Vec<Golden> {
    let get = |name, path| golden(name, Method::GET, path, None);
    vec![
        get("list_include_field_name", "accounts?include=region"),
        get("list_include_has_many", "accounts?include=contacts"),
        get("list_include_two_levels", "accounts?include=contacts.notes"),
        get("list_include_has_many_then_to_one", "accounts?include=contacts.region"),
        get("list_include_audit_user", "accounts?include=createdBy,owner"),
        get("list_include_back_to_primary", "accounts?include=contacts.account"),
        get(
            "list_include_empty",
            "accounts?filter[slug][eq]=beta&include=contacts,region",
        ),
        get("get_include_field_name", "accounts/{acc-1}?include=region"),
        get(
            "get_include_has_many",
            "accounts/{acc-1}?include=contacts&fields[contacts]=name",
        ),
        Golden {
            deny: &["contacts"],
            ..get(
                "get_include_denied_collection",
                "accounts/{acc-1}?include=contacts.notes,region",
            )
        },
        get(
            "list_include_too_large",
            "accounts?include=contacts.notes,region,createdBy",
        ),
        get("aggregate_group_by", "accounts/_aggregate?groupBy=region"),
        get("aggregate_no_group", "accounts/_aggregate?sumOf=amount"),
        get(
            "aggregate_measures",
            "accounts/_aggregate?groupBy=region&sumOf=amount&avgOf=amount&minOf=name&maxOf=amount",
        ),
        get("aggregate_unknown_field", "accounts/_aggregate?groupBy=nope"),
        get("aggregate_too_many_groups", "contacts/_aggregate?groupBy=name"),
        get("routing_sub_resource_404", "accounts/{acc-1}/contacts"),
    ]
}

/// `contacts` (`account`, inverse name `contacts`; a `region` lookup) and `notes` (`contact`,
/// inverse name `notes`), and their rows: two contacts of `acc-1`, two of `acc-3`, two notes
/// of `con-1`.
async fn seed_children(h: &Harness, labels: &mut Labels) {
    h.define(
        "contacts",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "account", "type": "MASTER_DETAIL",
             "reference": {"collection": "accounts", "inverseName": "contacts"}},
            {"name": "region", "type": "LOOKUP", "reference": {"collection": "regions"}},
        ]),
        true,
    )
    .await;
    h.define(
        "notes",
        Some("body"),
        json!([
            {"name": "body", "type": "STRING", "required": true},
            {"name": "contact", "type": "MASTER_DETAIL",
             "reference": {"collection": "contacts", "inverseName": "notes"}},
        ]),
        true,
    )
    .await;
    for (label, name, account, region) in [
        ("con-1", "Ann", "acc-1", Some("reg-2")),
        ("con-2", "Bob", "acc-1", None),
        ("con-3", "Cid", "acc-3", Some("reg-1")),
        ("con-4", "Dee", "acc-3", None),
    ] {
        let account = labels.0[account].clone();
        let region = region.map(|r| labels.0[r].clone());
        let document = super::linked(
            json!({"name": name}),
            &[
                ("account", "accounts", Some(&account)),
                ("region", "regions", region.as_deref()),
            ],
        );
        let created = h.create_document("contacts", document).await;
        labels.0.insert(label.to_owned(), super::id(&created));
    }
    for (label, body) in [("note-1", "first"), ("note-2", "second")] {
        let contact = labels.0["con-1"].clone();
        let document = super::linked(json!({"body": body}), &[("contact", "contacts", Some(&contact))]);
        let created = h.create_document("notes", document).await;
        labels.0.insert(label.to_owned(), super::id(&created));
    }
}

/// Sends each golden in order and checks its answer against its snapshot.
async fn replay(h: &Harness, labels: &Labels, goldens: Vec<Golden>) {
    for g in goldens {
        {
            let mut rules = h.rules.lock().unwrap();
            rules.deny = g.deny.iter().map(|c| (*c).to_owned()).collect();
        }
        let path = labels.fill(g.path);
        let body = g.body.map(|b| labels.fill(b));
        let mut headers: Vec<(&str, String)> = Vec::new();
        if body.is_some() {
            headers.push(("content-type", g.content_type.to_owned()));
        }
        match g.if_match {
            IfMatch::None => {}
            IfMatch::Value(tag) => headers.push(("if-match", tag.to_owned())),
            IfMatch::Current => {
                let current = h.send(Method::GET, &path, None, &[]).await;
                headers.push(("if-match", current.headers()["etag"].to_str().unwrap().to_owned()));
            }
        }
        let borrowed: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let response = h.send(g.method.clone(), &path, body.as_deref(), &borrowed).await;
        let mut seen = Map::new();
        for name in ["content-type", "etag", "retry-after"] {
            if let Some(value) = response.headers().get(name) {
                let value = if name == "etag" {
                    "<etag>".to_owned()
                } else {
                    value.to_str().unwrap().to_owned()
                };
                seen.insert(name.to_owned(), json!(value));
            }
        }
        let (status, document) = read(response).await;
        let recorded = json!({
            "request": format!("{} {}", g.method, g.path),
            "status": status.as_u16(),
            "headers": seen,
            "body": labels.normalize(&document),
        });
        insta::assert_snapshot!(g.name, serde_json::to_string_pretty(&sorted(recorded)).unwrap());
    }
    h.rules.lock().unwrap().deny.clear();
}
