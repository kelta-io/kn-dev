//! Spec p2/10 K5: a definitions list item is the single read's `data` for the same caller, and the
//! single read's validator follows every input of the document (its fields, its related lists, the
//! caller's grants, the tenant's formula time zone).

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::{Harness, api_path, definition, definitions_path, read, resource_id};

const PROFILE: &str = "Ticket Readers";
const MEMBER: &str = "reader@tenant-a.example.com";

/// `tickets` (with a `secret` field), `replies` and `notes` that look it up, and a profile that
/// reads `tickets` and `replies` but not `notes`, with `secret` hidden. The member's id and the
/// profile's.
async fn tickets(h: &Harness) -> (Uuid, String) {
    let admin = h.a.admin;
    for (name, fields) in [
        (
            "tickets",
            json!([{"name": "title", "type": "STRING"}, {"name": "secret", "type": "STRING"}]),
        ),
        (
            "replies",
            json!([{"name": "title", "type": "STRING"},
                {"name": "ticket", "type": "LOOKUP", "reference": {"collection": "tickets"}}]),
        ),
        (
            "notes",
            json!([{"name": "title", "type": "STRING"},
                {"name": "ticket", "type": "LOOKUP", "reference": {"collection": "tickets"}}]),
        ),
    ] {
        let path = definitions_path(&h.a, None);
        let (status, body) = h
            .call(Method::POST, &path, &h.a, Some(admin), Some(definition(name, fields)))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": PROFILE})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
    let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for name in ["tickets", "replies"] {
        let object = json!({"profileId": profile, "collectionId": h.collection_id(&h.a, name).await,
            "canRead": true});
        let (status, body) = h.post(&h.a, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let secret = field_id(h, "tickets", "secret").await;
    let hidden = json!({"profileId": profile, "fieldId": secret, "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.a, admin, "profile-field-permissions", hidden).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    opt_in(h, "tickets", &[("notes", "ticket"), ("replies", "ticket")]).await;
    let member = h.user(&h.a, MEMBER, PROFILE).await;
    settled(h, member, |body| !field_names(body).contains(&"secret".to_owned())).await;
    (member, profile)
}

/// Kn-dev spec p8/23 R1: the parent names its related lists (`(collection, field)`, in order).
async fn opt_in(h: &Harness, parent: &str, lists: &[(&str, &str)]) {
    let id = h.collection_id(&h.a, parent).await;
    let lists: Vec<Value> = lists
        .iter()
        .map(|(collection, field)| json!({"collection": collection, "field": field}))
        .collect();
    let body = json!({"data": {"type": "collections", "id": id, "attributes": {"relatedLists": lists}}});
    let path = format!("/{}/api/collections/{id}", h.a.slug);
    let (status, body) = h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn field_id(h: &Harness, collection: &str, field: &str) -> Uuid {
    let collection = h.collection_id(&h.a, collection).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = $3")
        .bind(h.a.uuid())
        .bind(collection)
        .bind(field)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

fn field_names(body: &Value) -> Vec<String> {
    body["data"]["attributes"]["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["name"].as_str().map(str::to_owned))
        .collect()
}

fn related(body: &Value) -> Vec<String> {
    body["data"]["attributes"]["relatedLists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["collection"].as_str().map(str::to_owned))
        .collect()
}

/// The member's `tickets` definition once `done` holds (a grant reaches the bundle shortly after
/// its commit).
async fn settled(h: &Harness, user: Uuid, done: impl Fn(&Value) -> bool) -> Value {
    let path = definitions_path(&h.a, Some("tickets"));
    for _ in 0..200 {
        let (status, body) = h.get(&path, &h.a, user).await;
        if status == StatusCode::OK && done(&body) {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the member's definition never settled");
}

/// K5: for an admin and for a member whose view hides a field and a related list, each list item
/// is the single read's `data` (same attributes, `relatedLists`, `formulaTimeZone`, relationships
/// and projection), and an included resource of the list is the single read's.
#[sqlx::test(migrations = false)]
async fn a_list_item_is_the_single_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (member, _) = tickets(&h).await;
    let include = "include=collection,fieldRecords";
    let list = format!(
        "/{}/api/collection-definitions?filter[name][in]=notes,replies,tickets&{include}",
        h.a.slug
    );
    for user in [h.a.admin, member] {
        let (status, listed) = h.get(&list, &h.a, user).await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let items = listed["data"].as_array().unwrap();
        let names: Vec<&str> = items
            .iter()
            .map(|i| i["attributes"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["notes", "replies", "tickets"]);
        for item in items {
            let name = item["attributes"]["name"].as_str().unwrap();
            let one = format!("{}?{include}", definitions_path(&h.a, Some(name)));
            let (status, single) = h.get(&one, &h.a, user).await;
            assert_eq!(status, StatusCode::OK, "{single}");
            assert_eq!(*item, single["data"], "{name}");
            for resource in single["included"].as_array().unwrap() {
                assert!(
                    listed["included"].as_array().unwrap().contains(resource),
                    "{name}: {resource}"
                );
            }
        }
        let tickets = items.iter().find(|i| i["attributes"]["name"] == "tickets").unwrap();
        assert!(tickets["attributes"]["formulaTimeZone"].is_string(), "{tickets}");
        let shown: Vec<&str> = tickets["attributes"]["relatedLists"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["collection"].as_str().unwrap())
            .collect();
        if user == member {
            assert_eq!(shown, ["replies"], "notes is not the member's to read");
        } else {
            assert_eq!(shown, ["notes", "replies"]);
        }
    }
    // The page reads only its own definitions; a page of one is still the single read.
    let (_, page) = h
        .get(
            &format!(
                "/{}/api/collection-definitions?page[size]=1&page[number]=2&filter[name][in]=notes,replies,tickets",
                h.a.slug
            ),
            &h.a,
            member,
        )
        .await;
    let (_, single) = h.get(&definitions_path(&h.a, Some("replies")), &h.a, member).await;
    assert_eq!(page["data"], json!([single["data"]]));
}

/// The single read's validator: unchanged inputs answer `304`; a new field, a new related list, a
/// grant and the tenant's formula time zone each give a new tag, and the old one a `200`.
#[sqlx::test(migrations = false)]
async fn the_definition_tag_follows_every_input(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (member, profile) = tickets(&h).await;
    let path = definitions_path(&h.a, Some("tickets"));
    let tag = |response: &reqwest::Response| response.headers()["etag"].to_str().unwrap().to_owned();
    let conditional = |tag: String| {
        let assertion = h.running.assertion(h.a.uuid(), Some(member), "GET", &path);
        h.http
            .get(h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("if-none-match", tag)
    };
    let current = || async { tag(&h.send(Method::GET, &path, &h.a, Some(member), None).await) };
    let mut last = current().await;
    assert_eq!(
        conditional(last.clone()).send().await.unwrap().status(),
        StatusCode::NOT_MODIFIED
    );
    let changed = |old: String, what: &'static str| {
        let conditional = &conditional;
        async move {
            let response = conditional(old.clone()).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{what}: the old tag is stale");
            let new = tag(&response);
            assert_ne!(new, old, "{what}");
            assert_eq!(
                conditional(new.clone()).send().await.unwrap().status(),
                StatusCode::NOT_MODIFIED,
                "{what}: the new tag holds"
            );
            new
        }
    };

    // A field.
    let collection = h.collection_id(&h.a, "tickets").await;
    let field = json!({"name": "priority", "fieldType": "STRING", "collectionId": collection});
    let (status, body) = h.post(&h.a, h.a.admin, "fields", field).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    settled(&h, member, |body| field_names(body).contains(&"priority".to_owned())).await;
    last = changed(last, "a field").await;

    // A related list.
    let comments = definition(
        "comments",
        json!([{"name": "title", "type": "STRING"}, {"name": "ticket", "type": "LOOKUP", "reference": {"collection": "tickets"}}]),
    );
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.a, None),
            &h.a,
            Some(h.a.admin),
            Some(comments),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let object = json!({"profileId": profile, "collectionId": h.collection_id(&h.a, "comments").await,
        "canRead": true});
    let (status, body) = h.post(&h.a, h.a.admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    opt_in(
        &h,
        "tickets",
        &[("notes", "ticket"), ("replies", "ticket"), ("comments", "ticket")],
    )
    .await;
    settled(&h, member, |body| related(body).contains(&"comments".to_owned())).await;
    last = changed(last, "a related list").await;

    // A grant: the member may now read notes, so its related list shows.
    let object = json!({"profileId": profile, "collectionId": h.collection_id(&h.a, "notes").await,
        "canRead": true});
    let (status, body) = h.post(&h.a, h.a.admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    settled(&h, member, |body| related(body).contains(&"notes".to_owned())).await;
    last = changed(last, "a grant").await;

    // The tenant's formula time zone.
    let zone = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "tenant", "key": "formula.time-zone", "value": "Pacific/Auckland"}}});
    let values = format!("/{}/api/setting-values", h.a.slug);
    let (status, body) = read(h.send(Method::POST, &values, &h.a, Some(h.a.admin), Some(zone)).await).await;
    assert!(status.is_success(), "{body}");
    settled(&h, member, |body| {
        body["data"]["attributes"]["formulaTimeZone"] == json!("Pacific/Auckland")
    })
    .await;
    changed(last, "the formula time zone").await;
}

/// Kn-dev spec p10/15 R27, R28: `deprecated` on a collection and on a field is written by the
/// definition, served by the definition read (absent is `false`), and drawn into the tenant's
/// OpenAPI document (the collection's operations, the field's property); the API is unchanged.
#[sqlx::test(migrations = false)]
async fn deprecated_is_served_and_drawn_into_the_document(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.a.admin;
    let body = json!({"data": {"type": "collection-definitions", "attributes": {
        "idPrefix": crate::testing::test_prefix("legacy_orders"), "name": "legacy_orders", "displayName": "Legacy orders", "displayField": "title", "deprecated": true,
        "fields": [{"name": "title", "type": "STRING"},
            {"name": "note", "type": "STRING", "deprecated": true}]}}});
    let (status, created) = h
        .call(
            Method::POST,
            &definitions_path(&h.a, None),
            &h.a,
            Some(admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, current) = h
        .call(
            Method::POST,
            &definitions_path(&h.a, None),
            &h.a,
            Some(admin),
            Some(definition(
                "current_orders",
                json!([{"name": "title", "type": "STRING"}]),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{current}");

    let (status, legacy) = h.get(&definitions_path(&h.a, Some("legacy_orders")), &h.a, admin).await;
    assert_eq!(status, StatusCode::OK, "{legacy}");
    assert_eq!(legacy["data"]["attributes"]["deprecated"], json!(true), "{legacy}");
    let flags: Vec<(String, bool)> = legacy["data"]["attributes"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().to_owned(),
                f["deprecated"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(flags.contains(&("note".to_owned(), true)), "{flags:?}");
    assert!(flags.contains(&("title".to_owned(), false)), "{flags:?}");
    let (_, current) = h
        .get(&definitions_path(&h.a, Some("current_orders")), &h.a, admin)
        .await;
    assert_eq!(current["data"]["attributes"]["deprecated"], json!(false), "{current}");

    let (status, document) = h.get(&format!("/{}/api/openapi.json", h.a.slug), &h.a, admin).await;
    assert_eq!(status, StatusCode::OK, "{document}");
    let get_one = &document["paths"]["/api/legacy_orders/{id}"]["get"];
    assert_eq!(get_one["deprecated"], json!(true), "{get_one}");
    let current_get = &document["paths"]["/api/current_orders/{id}"]["get"];
    assert!(current_get.get("deprecated").is_none(), "{current_get}");
}

/// Kn-dev spec p8/37 R6: the index fieldset, and one the `collections` rows alone cannot answer.
const INDEX: &str = "fields[collection-definitions]=name,displayName,systemCollection";
const LONG: &str = "fields[collection-definitions]=name,displayName,systemCollection,schemaHash";

/// The long way's document of the same request, as the index read must serve it: without the
/// attribute that made it long, there and in the page links.
fn as_index(mut long: Value) -> Value {
    for item in long["data"].as_array_mut().unwrap() {
        let removed = item["attributes"].as_object_mut().unwrap().remove("schemaHash");
        assert!(
            removed.is_some_and(|hash| hash.is_string()),
            "the long way built a schema"
        );
    }
    let text = long.to_string();
    let text = text.replace(",schemaHash", "").replace("%2CschemaHash", "");
    serde_json::from_str(&text).unwrap()
}

/// Kn-dev spec p8/37 R6: the index read's document (resources, order, paging, `meta`, links) is
/// the long way's, for a root caller, one below the root and a delegated one.
#[sqlx::test(migrations = false)]
async fn index_read_equals_the_full_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = super::module_installs::Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    let t = &h.b;
    let acting = super::module_installs::Version {
        id: "ix-acting",
        version: "1.0.0",
        files: vec![],
        permissions: json!({"system": [], "objects": [],
            "delegated": {"objects": [{"collection": "orders", "actions": ["read"]}]}}),
    };
    let body = definition("orders", json!([{"name": "title", "type": "STRING"}]));
    let (status, body) = h
        .call(Method::POST, &definitions_path(t, None), t, Some(t.admin), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, via) = f.acting_install(&acting).await;
    let north = h.region_node(t, "North").await;
    let (reader, binding) = h.reader_at("index@tenant-b.example.com", north).await;

    let mut totals = Vec::new();
    for query in [
        "",
        "&page[size]=7&page[number]=2",
        "&sort=-name&page[size]=5",
        "&filter[name][in]=orders,users,missing",
        "&page[number]=99",
    ] {
        let rest = |fields: &str| format!("collection-definitions?{fields}{query}");
        let (index, long) = (rest(INDEX), rest(LONG));
        let (status, short) = h.get(&api_path(t, &index), t, t.admin).await;
        assert_eq!(status, StatusCode::OK, "{short}");
        let (_, full) = h.get(&api_path(t, &long), t, t.admin).await;
        assert_eq!(short, as_index(full), "root: {query}");
        totals.push(short["meta"]["page"].clone());

        let (status, below, _) = h.read_bound(binding, reader, &index).await;
        assert_eq!(status, StatusCode::OK, "{below}");
        let (_, full, _) = h.read_bound(binding, reader, &long).await;
        assert_eq!(below, as_index(full), "below the root: {query}");
        if query.is_empty() {
            assert!(
                below["data"].as_array().unwrap().len() < short["data"].as_array().unwrap().len(),
                "the root's own collections are left out below it"
            );
        }

        let (status, delegated) = f.delegated(t.admin, via, Method::GET, &api_path(t, &index), None).await;
        assert_eq!(status, StatusCode::OK, "{delegated}");
        let (_, full) = f.delegated(t.admin, via, Method::GET, &api_path(t, &long), None).await;
        assert_eq!(delegated, as_index(full), "delegated: {query}");
    }
    assert_ne!(totals[0], totals[1], "the pages differ");
}

/// `path` answered while another transaction holds `field` locked,
/// or the statement that waits for them.
async fn while_fields_are_locked(h: &Harness, user: Uuid, path: &str) -> Result<(StatusCode, Value), String> {
    let mut admin = h.tdb.admin().await;
    for statement in ["BEGIN", "LOCK TABLE field IN ACCESS EXCLUSIVE MODE"] {
        sqlx::query(statement).execute(&mut admin).await.unwrap();
    }
    let mut request = std::pin::pin!(h.get(path, &h.a, user));
    let mut watch = h.tdb.admin().await;
    let answer = tokio::select! {
        answer = &mut request => Ok(answer),
        waiting = async {
            loop {
                let waiting: Option<String> = sqlx::query_scalar(
                    "SELECT a.query FROM pg_stat_activity a JOIN pg_locks l ON l.pid = a.pid \
                     WHERE a.datname = current_database() AND NOT l.granted LIMIT 1",
                )
                .fetch_optional(&mut watch)
                .await
                .unwrap();
                match waiting {
                    Some(query) => break query,
                    None => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
                }
            }
        } => Err(waiting),
    };
    sqlx::query("ROLLBACK").execute(&mut admin).await.unwrap();
    answer
}

/// Kn-dev spec p8/37 R6: the index read reads no field: it answers while `field` is locked, and
/// the long way waits.
#[sqlx::test(migrations = false)]
async fn index_read_loads_no_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = |fields: &str| format!("/{}/api/collection-definitions?{fields}", h.a.slug);
    // Not the admin: some of their permissions serve copies of fields, which every request of theirs
    // checks before any read (spec p2/24), this one included.
    let user = h.user(&h.a, "index@example.test", "Standard User").await;
    // The first request of a process loads what every request uses.
    let (status, body) = h.get(&path(LONG), &h.a, user).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = while_fields_are_locked(&h, user, &path(INDEX))
        .await
        .unwrap_or_else(|waiting| panic!("the index read waits for a field: {waiting}"));
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body["data"].as_array().unwrap().is_empty());
    assert!(while_fields_are_locked(&h, user, &path(LONG)).await.is_err());
}

/// Kn-dev spec p8/37 R6: one more field or an `include` is answered the long way, with what it
/// asked for.
#[sqlx::test(migrations = false)]
async fn a_wider_fieldset_or_include_reads_the_definitions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let base = format!("/{}/api/collection-definitions?filter[name][in]=users", h.a.slug);
    let (_, wide) = h.get(&format!("{base}&{LONG}"), &h.a, h.a.admin).await;
    assert!(wide["data"][0]["attributes"]["schemaHash"].is_string(), "{wide}");
    let (_, included) = h
        .get(&format!("{base}&{INDEX}&include=fieldRecords"), &h.a, h.a.admin)
        .await;
    assert!(!included["included"].as_array().unwrap().is_empty(), "{included}");
    let (_, related) = h
        .get(
            &format!("{base}&fields[collection-definitions]=name,fieldRecords"),
            &h.a,
            h.a.admin,
        )
        .await;
    assert!(
        related["data"][0]["relationships"]["fieldRecords"].is_object(),
        "{related}"
    );
}
