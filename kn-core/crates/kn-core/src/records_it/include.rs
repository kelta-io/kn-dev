//! Integration tests of slice p2/03 (spec p2/03 §6): `include` and `_aggregate` through the
//! record routes on a migrated database. The access stage is the test gate's (core-authz's own
//! read scope has its unit tests); tenancy, the read snapshot and the SQL are the real ones.

use super::*;

/// `accounts` (with an `owner` lookup to `users`) and `contacts`, whose `account` gives
/// `accounts` the to-many relationship `contacts`.
async fn accounts_and_contacts(h: &Harness) {
    h.define(
        "accounts",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
        ]),
        true,
    )
    .await;
    h.define(
        "contacts",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "size", "type": "INTEGER"},
            {"name": "account", "type": "MASTER_DETAIL",
             "reference": {"collection": "accounts", "inverseName": "contacts"}},
        ]),
        true,
    )
    .await;
}

async fn account(h: &Harness, name: &str) -> String {
    let admin = h.admin.to_string();
    id(&h
        .create_document(
            "accounts",
            linked(json!({"name": name}), &[("owner", "users", Some(admin.as_str()))]),
        )
        .await)
}

async fn contact(h: &Harness, name: &str, account: &str) -> String {
    id(&h
        .create_document(
            "contacts",
            linked(json!({"name": name}), &[("account", "accounts", Some(account))]),
        )
        .await)
}

/// The `(type, id)` of each included resource, sorted.
fn included(body: &Value) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = body["included"]
        .as_array()
        .unwrap_or_else(|| panic!("no included: {body}"))
        .iter()
        .map(|r| {
            (
                r["type"].as_str().unwrap().to_owned(),
                r["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    keys.sort();
    keys
}

/// The ids of a to-many relationship's linkage.
fn linkage(resource: &Value, name: &str) -> Vec<String> {
    let mut ids: Vec<String> = resource["relationships"][name]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("no linkage for {name}: {resource}"))
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

/// The data schema's table `table`, quoted.
fn table(h: &Harness, table: &str) -> String {
    format!(r#""{}"."{table}""#, h.scope.data_schema().as_str())
}

/// Access contract, item 5; R7: an included resource is read with the request's tenant
/// predicate. A row of tenant A that names a user of tenant B (forged past the foreign key)
/// links to it, but never includes it.
#[sqlx::test(migrations = false)]
async fn include_never_crosses_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    accounts_and_contacts(&h).await;
    let (_, other_admin) = h.other_tenant("tenant-b").await;
    let acme = account(&h, "Acme").await;
    let accounts = table(&h, "accounts");
    h.tdb
        .run_as_platform(&format!(
            "DO $$ DECLARE c text; BEGIN \
               FOR c IN SELECT conname FROM pg_constraint WHERE conrelid = '{accounts}'::regclass AND contype = 'f' \
               LOOP EXECUTE format('ALTER TABLE {accounts} DROP CONSTRAINT %I', c); END LOOP; \
             END $$; \
             UPDATE {accounts} SET owner = '{other_admin}' WHERE id = '{}'",
            bare(&acme)
        ))
        .await;
    let (status, body) = h
        .call(Method::GET, &format!("accounts/{acme}?include=owner,createdBy"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(related(&body["data"], "owner"), &json!(other_admin.to_string()));
    assert_eq!(included(&body), [("users".to_owned(), h.admin.to_string())]);
    let (status, body) = h.call(Method::GET, "accounts?include=owner", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(included(&body), []);
    h.stop().await;
}

/// Include contract, step 5; C8, C12: every level reads the request's one snapshot. A child
/// committed while the request runs (after its snapshot) is in no level of the answer.
#[sqlx::test(migrations = false)]
async fn include_reads_one_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    accounts_and_contacts(&h).await;
    let acme = account(&h, "Acme").await;
    let first = contact(&h, "first", &acme).await;
    // The include's access stage for `contacts` runs after the snapshot and before any level's
    // query; the late child commits while it waits.
    h.rules
        .lock()
        .unwrap()
        .delay_on
        .insert("contacts".to_owned(), Duration::from_millis(1500));
    let contacts = table(&h, "contacts");
    let tenant = h.scope.id().as_uuid();
    let late = Uuid::now_v7();
    let acme_id = bare(&acme);
    let insert = format!(
        "INSERT INTO {contacts} (id, tenant_id, org_node_id, created_at, updated_at, name, account) \
         VALUES ('{late}', '{tenant}', '{tenant}', now(), now(), 'late', '{acme_id}')"
    );
    let path = format!("accounts/{acme}?include=contacts");
    let (answer, ()) = tokio::join!(h.call(Method::GET, &path, None), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        h.tdb.run_as_platform(&insert).await;
    });
    let (status, body) = answer;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(included(&body), [("contacts".to_owned(), first.clone())]);
    assert_eq!(linkage(&body["data"], "contacts"), std::slice::from_ref(&first));
    h.rules.lock().unwrap().delay_on.clear();
    let (_, body) = h.call(Method::GET, &path, None).await;
    let mut both = vec![first, late.to_string()];
    both.sort();
    assert_eq!(linkage(&body["data"], "contacts"), both);
    h.stop().await;
}

/// C23: a level's query that fails fails the request: no answer without its included resources.
#[sqlx::test(migrations = false)]
async fn failed_include_fails_the_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    accounts_and_contacts(&h).await;
    let acme = account(&h, "Acme").await;
    contact(&h, "first", &acme).await;
    // A column the definition serves, gone from the table: the level's statement errors.
    h.tdb
        .run_as_platform(&format!("ALTER TABLE {} DROP COLUMN size", table(&h, "contacts")))
        .await;
    let (status, body) = h.call(Method::GET, &format!("accounts/{acme}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for path in [
        format!("accounts/{acme}?include=contacts"),
        "accounts?include=contacts".to_owned(),
    ] {
        let (status, body) = h.call(Method::GET, &path, None).await;
        assert!(status.is_server_error(), "{path}: {status} {body}");
        assert!(body.get("data").is_none() && body.get("included").is_none(), "{body}");
        assert!(!code(&body).is_empty(), "the error envelope: {body}");
    }
    h.stop().await;
}

/// C15: the aggregate counts every matching row in SQL, past the reference's 1,000-row window;
/// its counts match the list's totals (R12).
#[sqlx::test(migrations = false)]
async fn aggregate_counts_every_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection_id = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let wire = h.wire("collections", &collection_id.to_string());
    let (status, collection) = h.call_raw(Method::GET, &format!("collections/{wire}"), None).await;
    assert_eq!(status, StatusCode::OK, "{collection}");
    assert_eq!(collection["data"]["id"], wire);
    let gadgets = table(&h, "gadgets");
    let tenant = h.scope.id().as_uuid();
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO {gadgets} (id, tenant_id, org_node_id, created_at, updated_at, name, size) \
             SELECT gen_random_uuid(), '{tenant}', '{tenant}', now(), now(), 'g' || g, \
                    CASE WHEN g % 4 = 0 THEN NULL ELSE g % 3 END \
             FROM generate_series(1, 2500) AS g"
        ))
        .await;
    let (status, body) = h
        .call_raw(Method::GET, "gadgets/_aggregate?groupBy=size&sumOf=size", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Check the unnormalized response: Harness::call would unwire ids and hide this regression.
    assert_eq!(
        body["data"]["relationships"]["collection"]["data"],
        json!({"type":"collections", "id":wire})
    );
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["total"], 2500, "{body}");
    let groups = attributes["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 4, "0, 1, 2 and null: {body}");
    for group in groups {
        let size = &group["key"]["size"];
        let filter = if size.is_null() {
            "filter[size][isnull]=true".to_owned()
        } else {
            format!("filter[size][eq]={size}")
        };
        let (_, list) = h.call(Method::GET, &format!("gadgets?{filter}"), None).await;
        assert_eq!(group["count"], list["meta"]["page"]["total"], "{group}");
    }
    let (status, body) = h
        .call(Method::GET, "gadgets/_aggregate?filter[size][gte]=1", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["total"],
        h.count("gadgets?filter[size][gte]=1").await
    );
    h.stop().await;
}

/// Inverse name contract, item 7: the to-many relationships follow the reference fields'
/// inverse names, changed only through the `ConfigChanged` handler (rule 3).
#[sqlx::test(migrations = false)]
async fn to_many_rebuilt_on_config_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    accounts_and_contacts(&h).await;
    let acme = account(&h, "Acme").await;
    let path = format!("accounts/{acme}");
    let (_, body) = h.call(Method::GET, &path, None).await;
    let related_link = body["data"]["relationships"]["contacts"]["links"]["related"]
        .as_str()
        .unwrap_or_else(|| panic!("no contacts relationship: {body}"));
    assert!(related_link.contains("/contacts?filter"), "{related_link}");
    let (_, fields) = h.call(Method::GET, "fields?filter[name][eq]=account", None).await;
    let field = bare(fields["data"][0]["id"].as_str().unwrap());
    // Committed without the echo: no handler ran, so the registry keeps the old name.
    h.system_update(FIELDS, field, json!({"inverseName": "people"}), false)
        .await;
    let (_, body) = h.call(Method::GET, &path, None).await;
    assert!(body["data"]["relationships"].get("contacts").is_some(), "{body}");
    // The handler applies it.
    h.system_update(FIELDS, field, json!({"inverseName": "members"}), true)
        .await;
    let (_, body) = h.call(Method::GET, &path, None).await;
    let relationships = &body["data"]["relationships"];
    assert!(relationships.get("members").is_some(), "{body}");
    assert!(
        relationships.get("contacts").is_none() && relationships.get("people").is_none(),
        "{body}"
    );
    let (status, body) = h.call(Method::GET, &format!("{path}?include=members"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.system_update(FIELDS, field, json!({"inverseName": null}), true).await;
    let (_, body) = h.call(Method::GET, &path, None).await;
    assert!(body["data"]["relationships"].get("members").is_none(), "{body}");
    h.stop().await;
}
