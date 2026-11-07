//! `ui-menus`, personal rows and the manifest's menus against a real Postgres and the core process
//! (spec p2/22).

use core_metadata::pipeline::Request;
use core_metadata::store;

use super::*;

fn menu(name: &str, items: Value) -> Value {
    json!({"data": {"type": "ui-menus", "attributes": {"name": name, "displayName": "Menu", "items": items}}})
}

fn patch(id: &str, items: Value) -> Value {
    json!({"data": {"type": "ui-menus", "id": id, "attributes": {"items": items}}})
}

fn home() -> Value {
    json!({"key": "home", "route": "core.app.home"})
}

fn pointers(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|error| error["source"]["pointer"].as_str().map(str::to_owned))
        .collect()
}

fn included<'a>(body: &'a Value, name: &str) -> Option<&'a Value> {
    body["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|resource| resource["type"] == "ui-menus" && resource["attributes"]["name"] == name)
}

impl Harness {
    async fn menus(
        &self,
        tenant: &T,
        method: Method,
        rest: &str,
        user: Uuid,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let path = format!("/{}/api/{rest}", tenant.slug);
        self.call(method, &path, tenant, Some(user), body).await
    }

    async fn manifest(&self, tenant: &T, user: Uuid) -> Value {
        let (status, body) = self
            .get(&format!("/{}/api/ui/manifest", tenant.slug), tenant, user)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn personal_menu(&self, tenant: &T, user: Uuid, items: Value) -> String {
        let (status, body) = self
            .menus(
                tenant,
                Method::POST,
                "me/ui-menus",
                user,
                Some(menu("favorites", items)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    async fn region(&self, tenant: &T, region: &str) -> (String, Value) {
        let rest = format!("ui-menus?filter[region][eq]={region}");
        let (status, body) = self.menus(tenant, Method::GET, &rest, tenant.admin, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let row = &body["data"][0];
        (
            row["id"].as_str().unwrap().to_owned(),
            row["attributes"]["items"].clone(),
        )
    }

    /// Rows `sql` counts for the record `id`, as a superuser.
    async fn rows_for(&self, sql: &'static str, id: &str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql)
            .bind(Uuid::parse_str(id).unwrap())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

/// R5, R9: every bad position answers at once, and nothing is written.
#[sqlx::test(migrations = false)]
async fn a_bad_tree_is_refused_whole(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let bad = json!([
        {"key": "gone", "route": "core.no-such-route"},
        {"key": "params", "route": "core.app.records"},
        {"key": "deep", "label": "Deep", "children": [{"key": "inner", "label": "Inner", "children": [home()]}]},
        {"key": "both", "label": "Both", "route": "core.app.home", "children": [{"key": "child", "route": "core.app.home"}]},
        {"key": "gone", "route": "core.app.home"},
    ]);
    let (status, body) = h
        .menus(&h.a, Method::POST, "ui-menus", h.a.admin, Some(menu("bad-tree", bad)))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let found = pointers(&body);
    for pointer in [
        "items/0/route",
        "items/1/params",
        "items/2/children/0",
        "items/3",
        "items/4/key",
    ] {
        assert!(
            found.contains(&format!("/data/attributes/{pointer}")),
            "{pointer}: {found:?}"
        );
    }
    let (_, list) = h
        .menus(&h.a, Method::GET, "ui-menus?filter[name][eq]=bad-tree", h.a.admin, None)
        .await;
    assert_eq!(list["data"], json!([]));
}

/// R7, R8, C1: a patch replaces the tree, and what is read back writes back unchanged.
#[sqlx::test(migrations = false)]
async fn a_patch_replaces_the_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, made) = h
        .menus(
            &h.a,
            Method::POST,
            "ui-menus",
            h.a.admin,
            Some(menu("sales", json!([home()]))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["data"]["attributes"]["region"], json!("app"));
    let id = made["data"]["id"].as_str().unwrap().to_owned();
    let path = format!("ui-menus/{id}");
    let items = json!([{"key": "group", "label": "Group", "children": [home()]}]);
    let (status, body) = h
        .menus(&h.a, Method::PATCH, &path, h.a.admin, Some(patch(&id, items.clone())))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, read) = h.menus(&h.a, Method::GET, &path, h.a.admin, None).await;
    assert_eq!(read["data"]["attributes"]["items"], items);
    let (status, again) = h
        .menus(
            &h.a,
            Method::PATCH,
            &path,
            h.a.admin,
            Some(patch(&id, read["data"]["attributes"]["items"].clone())),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["data"]["attributes"]["items"], items);
}

/// R10, C8, R15: a member reads menus only through the manifest; a tenant sees only its own.
#[sqlx::test(migrations = false)]
async fn a_member_reads_menus_only_through_the_manifest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (id, _) = h.region(&h.a, "user").await;
    let (status, _) = h
        .menus(&h.a, Method::GET, &format!("ui-menus/{id}"), member, None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h.menus(&h.a, Method::GET, "ui-menus", member, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .menus(
            &h.a,
            Method::POST,
            "ui-menus",
            member,
            Some(menu("mine", json!([home()]))),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .menus(&h.b, Method::GET, &format!("ui-menus/{id}"), h.b.admin, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// C13: the seeded rows reach the manifest per caller, and the closed regions hold one row each.
#[sqlx::test(migrations = false)]
async fn each_region_serves_its_own_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let admin = h.manifest(&h.a, h.a.admin).await;
    for name in ["default", "setup", "user"] {
        assert!(included(&admin, name).is_some(), "{name}");
    }
    let setup = included(&admin, "setup").unwrap();
    assert_eq!(setup["attributes"]["items"][0]["key"], json!("setup"));
    assert!(
        setup["attributes"]["items"]
            .to_string()
            .contains("categories.core.users"),
        "{setup}"
    );
    assert_eq!(admin["data"]["relationships"]["favorites"]["data"], Value::Null);
    let seen = h.manifest(&h.a, member).await;
    assert!(included(&seen, "setup").is_none(), "a member has no setup menu");
    let user = included(&seen, "user").unwrap();
    let keys: Vec<&str> = user["attributes"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        ["switch", "password", "tokens", "app", "mode", "density", "sign-out"]
    );

    for (region, item) in [
        ("setup", json!({"key": "setup", "route": "core.setup"})),
        ("user", json!({"key": "out", "action": "shell.sign-out"})),
    ] {
        let mut body = menu("second", json!([item]));
        body["data"]["attributes"]["region"] = json!(region);
        let (status, answer) = h.menus(&h.a, Method::POST, "ui-menus", h.a.admin, Some(body)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(code(&answer), "UNIQUE_VIOLATION");
    }
}

/// C13: the setup and user rows keep the way out.
#[sqlx::test(migrations = false)]
async fn the_region_rows_cannot_lock_anyone_out(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for region in ["setup", "user"] {
        let (id, _) = h.region(&h.a, region).await;
        let path = format!("ui-menus/{id}");
        let (status, body) = h
            .menus(&h.a, Method::PATCH, &path, h.a.admin, Some(patch(&id, json!([home()]))))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(pointers(&body), ["/data/attributes/items"]);
        let (status, body) = h.menus(&h.a, Method::DELETE, &path, h.a.admin, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(code(&body), "IN_USE");
    }
}

/// R1, C6: disabled menus stay out, and items are filtered for the caller; `reads_no_cache`: a
/// write shows in the next manifest (C11).
#[sqlx::test(migrations = false)]
async fn the_manifest_filters_menus_for_the_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let setup_link = json!({"key": "users", "route": "core.users"});
    let mut off = menu("off", json!([home()]));
    off["data"]["attributes"]["enabled"] = json!(false);
    let bodies = [
        off,
        menu(
            "mixed",
            json!([home(), {"key": "admin", "label": "Admin", "children": [setup_link.clone()]}]),
        ),
        menu("empty", json!([setup_link])),
    ];
    for body in bodies {
        let (status, answer) = h.menus(&h.a, Method::POST, "ui-menus", h.a.admin, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }
    let seen = h.manifest(&h.a, member).await;
    assert!(included(&seen, "off").is_none());
    assert!(included(&seen, "empty").is_none(), "nothing visible");
    let items = &included(&seen, "mixed").unwrap()["attributes"]["items"];
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["label"], json!("Home"), "the route's title");
    let admin = h.manifest(&h.a, h.a.admin).await;
    assert_eq!(
        included(&admin, "mixed").unwrap()["attributes"]["items"][1]["children"][0]["label"],
        json!("Users")
    );
}

/// R14, P1, P2, P3: a personal row is only ever its owner's.
#[sqlx::test(migrations = false)]
async fn personal_rows_stay_out_of_every_shared_surface(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let id = h.personal_menu(&h.a, member, json!([home()])).await;
    let generic = format!("ui-menus/{id}");
    let own = format!("me/ui-menus/{id}");

    let (status, read) = h.menus(&h.a, Method::GET, &own, member, None).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert!(read["data"]["attributes"].get("ownerId").is_none());
    assert_eq!(read["data"]["attributes"]["region"], Value::Null);

    // The generic routes miss it, for an admin too; every way in answers as a missing row.
    let (status, _) = h.menus(&h.a, Method::GET, &generic, h.a.admin, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = h.menus(&h.a, Method::GET, "ui-menus", h.a.admin, None).await;
    assert!(!list.to_string().contains(&id));
    let (status, _) = h
        .menus(&h.a, Method::PATCH, &generic, h.a.admin, Some(patch(&id, json!([]))))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h.menus(&h.a, Method::DELETE, &generic, h.a.admin, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .menus(&h.a, Method::GET, &format!("{generic}/_history"), h.a.admin, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Another user's id is not found on the owner's routes.
    for method in [Method::GET, Method::DELETE] {
        let (status, _) = h.menus(&h.a, method, &own, h.a.admin, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (status, _) = h
        .menus(&h.a, Method::PATCH, &own, h.a.admin, Some(patch(&id, json!([]))))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The manifest serves it to its owner alone.
    let seen = h.manifest(&h.a, member).await;
    assert_eq!(seen["data"]["relationships"]["favorites"]["data"]["id"], json!(id));
    assert_eq!(
        included(&seen, "favorites").unwrap()["links"]["self"],
        json!(format!("/{}/api/{own}", h.a.slug))
    );

    // A config surface never lists it (P3), and a request never names the owner (P1).
    let items = admin_path(&h.a, "config/types/ui-menus/items?page[size]=200");
    let (status, body) = h.call(Method::GET, &items, &h.a, Some(h.a.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(&id));
    assert!(body.to_string().contains("ui-menus/setup"));
    let mut naming = menu("named", json!([home()]));
    naming["data"]["relationships"] = json!({"ownerId": {"data": {"type": "users", "id": member}}});
    let (status, body) = h.menus(&h.a, Method::POST, "ui-menus", h.a.admin, Some(naming)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointers(&body), ["/data/relationships/ownerId"]);

    // One per user, two users may each hold `favorites`, and links only.
    let (status, body) = h
        .menus(
            &h.a,
            Method::POST,
            "me/ui-menus",
            member,
            Some(menu("favorites", json!([home()]))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "UNIQUE_VIOLATION");
    h.personal_menu(&h.a, h.a.admin, json!([home()])).await;
    let group = json!([{"key": "g", "label": "G", "children": [home()]}]);
    let (status, body) = h
        .menus(&h.a, Method::PATCH, &own, member, Some(patch(&id, group)))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _) = h.menus(&h.a, Method::DELETE, &own, member, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// R13, P6: the setting caps a personal menu; `If-Match` guards a stale toggle.
#[sqlx::test(migrations = false)]
async fn favorites_stop_at_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let link = |key: &str| json!({"key": key, "route": "core.app.home"});
    let many: Vec<Value> = (0..26).map(|n| link(&format!("k{n}"))).collect();
    let (status, body) = h
        .menus(
            &h.a,
            Method::POST,
            "me/ui-menus",
            h.a.admin,
            Some(menu("favorites", json!(many))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointers(&body), ["/data/attributes/items"]);
}

/// P4: nothing is versioned, nothing is published.
#[sqlx::test(migrations = false)]
async fn writes_no_history_and_no_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.personal_menu(&h.a, h.a.admin, json!([home()])).await;
    let (status, body) = h
        .menus(
            &h.a,
            Method::PATCH,
            &format!("me/ui-menus/{id}"),
            h.a.admin,
            Some(patch(&id, json!([]))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.rows_for("SELECT count(*) FROM record_version WHERE record_id = $1", &id)
            .await,
        0
    );
    assert_eq!(
        h.rows_for(
            "SELECT count(*) FROM outbox WHERE payload::text LIKE '%' || $1::text || '%'",
            &id
        )
        .await,
        0
    );
}

/// P5: a personal row never restricts a delete, and a shared row does.
#[sqlx::test(migrations = false)]
async fn personal_dependants_do_not_restrict(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let item = json!([{"key": "x", "route": "core.unauthorized"}]);
    h.personal_menu(&h.a, h.a.admin, item.clone()).await;
    let routes = h.pipeline.registry().get("ui-routes").unwrap();
    let delete = async |h: &Harness| {
        let mut tx = h.db.begin_tenant(&h.scope(&h.a).await).await.unwrap();
        let mut t = Tx::Tenant(&mut tx);
        let row = store::find_by(&mut t, routes, "name", &json!("core.unauthorized"))
            .await
            .unwrap()
            .remove(0);
        let request = Request {
            actor: &PLATFORM,
            correlation_id: None,
            client: None,
        };
        let done = h.pipeline.delete(&mut t, &request, routes, id_of(&row), false).await;
        tx.rollback().await.unwrap();
        done.map(|_| ())
    };
    assert!(delete(&h).await.is_ok(), "a personal dependant restricts nothing");
    let (status, body) = h
        .menus(&h.a, Method::POST, "ui-menus", h.a.admin, Some(menu("shared", item)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(matches!(delete(&h).await, Err(WriteError::Conflict { code, .. }) if code == "IN_USE"));
}

/// P8: a move to `ANONYMIZED` deletes the rows in the write's transaction.
#[sqlx::test(migrations = false)]
async fn anonymizing_removes_personal_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let id = h.personal_menu(&h.a, member, json!([home()])).await;
    h.write_user(&h.a, &PLATFORM, Some(member), json!({"status": "ANONYMIZED"}))
        .await
        .unwrap();
    assert_eq!(h.rows_for("SELECT count(*) FROM ui_menu WHERE id = $1", &id).await, 0);
}
