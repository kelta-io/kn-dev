//! `list-views`, its personal rows and the read-through narrowing against a real Postgres and the
//! core process (spec p2/28).

use super::*;

const DEALS: &str = "deals";
const CLOSED: &str = "secrets";
const PROFILE: &str = "List member";

fn deal_fields() -> Value {
    json!([
        {"name": "title", "type": "STRING"},
        {"name": "amount", "type": "INTEGER"},
        {"name": "extra", "type": "STRING"},
        {"name": "other", "type": "STRING"}
    ])
}

fn view(collection: Uuid, attributes: Value) -> Value {
    let mut base = json!({"name": "pipeline", "displayName": "Pipeline", "columns": ["title", "amount"]});
    base.as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    json!({"data": {"type": "list-views", "attributes": base,
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}})
}

fn pointers(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|error| error["source"]["pointer"].as_str().map(str::to_owned))
        .collect()
}

fn ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Tenant `b` with `deals` (the member reads it) and `secrets` (the member does not), and a
/// member whose profile has `API_ACCESS` and no `MANAGE_LISTVIEWS`.
struct World {
    h: Harness,
    member: Uuid,
    deals: Uuid,
    closed: Uuid,
}

impl World {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::on(Harness::new(pool, connect).await).await
    }

    async fn on(h: Harness) -> Self {
        let admin = h.b.admin;
        for name in [DEALS, CLOSED] {
            let mut body = definition(name, deal_fields());
            body["data"]["attributes"]["displayName"] = json!(name);
            let (status, body) = h
                .call(
                    Method::POST,
                    &definitions_path(&h.b, None),
                    &h.b,
                    Some(admin),
                    Some(body),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let deals = h.collection_id(&h.b, DEALS).await;
        let closed = h.collection_id(&h.b, CLOSED).await;
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": PROFILE})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let object = json!({"profileId": profile, "collectionId": deals, "canRead": true,
            "canCreate": false, "canEdit": false, "canDelete": false});
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let member = h.user(&h.b, "lists@b.example.com", PROFILE).await;
        Self {
            h,
            member,
            deals,
            closed,
        }
    }

    async fn send(&self, user: Uuid, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.h
            .call(method, &api_path(&self.h.b, rest), &self.h.b, Some(user), body)
            .await
    }

    async fn admin(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.send(self.h.b.admin, method, rest, body).await
    }

    async fn made(&self, user: Uuid, rest: &str, body: Value) -> String {
        let (status, body) = self.send(user, Method::POST, rest, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    /// The member's read of the shared views, once the bundle has their grant.
    async fn member_list(&self, query: &str) -> Value {
        for _ in 0..200 {
            let (status, body) = self
                .send(self.member, Method::GET, &format!("list-views{query}"), None)
                .await;
            if status == StatusCode::OK {
                return body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("the member never read list-views");
    }

    async fn field_id(&self, collection: Uuid, name: &str) -> String {
        let rest = format!("fields?filter[collectionId][eq]={collection}&filter[name][eq]={name}");
        let (status, body) = self.admin(Method::GET, &rest, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"][0]["id"].as_str().unwrap().to_owned()
    }
}

/// R1, R2, C3, C13: a shared view round-trips; a member without `MANAGE_LISTVIEWS` reads it but
/// cannot write one, and never sees a view of a collection they cannot read.
#[sqlx::test(migrations = false)]
async fn a_shared_view_is_read_through_its_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let body = json!({"filters": [{"field": "amount", "op": "gt", "value": 10}],
        "sort": [{"field": "amount", "direction": "desc"}, {"field": "title", "direction": "asc"}],
        "pageSize": 25, "groupBy": "title", "mode": "table"});
    let id = w.made(w.h.b.admin, "list-views", view(w.deals, body.clone())).await;
    let (status, got) = w.admin(Method::GET, &format!("list-views/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    for (key, value) in body.as_object().unwrap() {
        assert_eq!(&got["data"]["attributes"][key], value, "{key}");
    }
    assert_eq!(
        got["data"]["relationships"]["collectionId"]["data"]["id"],
        json!(w.deals.to_string())
    );
    let hidden = w.made(w.h.b.admin, "list-views", view(w.closed, json!({}))).await;
    let listed = ids(&w.member_list("").await);
    assert!(listed.contains(&id), "{listed:?}");
    assert!(!listed.contains(&hidden), "C13: {listed:?}");
    let (status, _) = w
        .send(w.member, Method::GET, &format!("list-views/{hidden}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let patch = json!({"data": {"type": "list-views", "id": id, "attributes": {"displayName": "No"}}});
    let (status, body) = w
        .send(w.member, Method::PATCH, &format!("list-views/{id}"), Some(patch))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R3, R16: every bad position answers at once.
#[sqlx::test(migrations = false)]
async fn a_bad_view_names_each_position(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let cases = [
        (json!({"columns": []}), "/data/attributes/columns"),
        (json!({"columns": ["nope"]}), "/data/attributes/columns/0"),
        (json!({"columns": ["title", "title"]}), "/data/attributes/columns/1"),
        (
            json!({"filters": [{"field": "nope", "op": "eq", "value": "x"}]}),
            "/data/attributes/filters/0/field",
        ),
        (
            json!({"filters": [{"field": "amount", "op": "contains", "value": "x"}]}),
            "/data/attributes/filters/0/op",
        ),
        (
            json!({"sort": [{"field": "nope", "direction": "asc"}]}),
            "/data/attributes/sort/0/field",
        ),
        (
            json!({"mode": "kanban", "modeConfig": {"kanban": {"laneField": "title"}}}),
            "/data/attributes/modeConfig/kanban/laneField",
        ),
        (json!({"mode": "calendar"}), "/data/attributes/mode"),
    ];
    for (body, pointer) in cases {
        let (status, answer) = w.admin(Method::POST, "list-views", Some(view(w.deals, body))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{pointer}: {answer}");
        assert!(pointers(&answer).contains(&pointer.to_owned()), "{pointer}: {answer}");
    }
}

/// R4, R6, P1–P3, P6: a personal view is its owner's alone; one default per collection and owner;
/// a user's views stop at the limit.
#[sqlx::test(migrations = false)]
async fn a_personal_view_is_private(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let shared = w
        .made(w.h.b.admin, "list-views", view(w.deals, json!({"isDefault": true})))
        .await;
    let (status, body) = w
        .admin(
            Method::POST,
            "list-views",
            Some(view(w.deals, json!({"name": "second", "isDefault": true}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "DEFAULT_VIEW_EXISTS");
    assert_eq!(body["errors"][0]["meta"]["existing"], json!(shared));
    let mine = w
        .made(w.member, "me/list-views", view(w.deals, json!({"isDefault": true})))
        .await;
    let (status, own) = w
        .send(w.member, Method::GET, &format!("me/list-views/{mine}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{own}");
    assert!(own["data"]["attributes"].get("ownerId").is_none(), "{own}");
    assert!(own["data"]["relationships"].get("ownerId").is_none(), "{own}");
    let (status, _) = w.admin(Method::GET, &format!("list-views/{mine}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = w.admin(Method::GET, &format!("me/list-views/{mine}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, all) = w.admin(Method::GET, "list-views", None).await;
    assert!(!ids(&all).contains(&mine));
    let (status, listed) = w
        .send(
            w.member,
            Method::GET,
            &format!("me/list-views?filter[collectionId][eq]={}", w.deals),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(ids(&listed), std::slice::from_ref(&mine));
    let (status, _) = w
        .send(w.member, Method::GET, "me/list-views?filter[name][eq]=x", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// P6: past `ui.list-views.max-personal-per-collection`, a create is `400` at the record.
#[sqlx::test(migrations = false)]
async fn personal_views_stop_at_the_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("ui.list-views.max-personal-per-collection", "1")]).await;
    let w = World::on(h).await;
    w.made(w.member, "me/list-views", view(w.deals, json!({}))).await;
    let (status, body) = w
        .send(
            w.member,
            Method::POST,
            "me/list-views",
            Some(view(w.deals, json!({"name": "another"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointers(&body), ["/data/attributes/_record"]);
    let shared = w
        .made(w.h.b.admin, "list-views", view(w.deals, json!({"name": "shared"})))
        .await;
    assert!(!shared.is_empty(), "shared views do not count");
}

/// C2, P5, R19: a shared view's column restricts deleting its field, a personal one does not;
/// deleting the collection removes both.
#[sqlx::test(migrations = false)]
async fn a_shared_view_protects_its_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let shared = w
        .made(
            w.h.b.admin,
            "list-views",
            view(w.deals, json!({"columns": ["title", "extra"]})),
        )
        .await;
    let mine = w
        .made(
            w.member,
            "me/list-views",
            view(w.deals, json!({"columns": ["title", "other"]})),
        )
        .await;
    let extra = w.field_id(w.deals, "extra").await;
    let (status, body) = w.admin(Method::DELETE, &format!("fields/{extra}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "IN_USE");
    let other = w.field_id(w.deals, "other").await;
    let (status, body) = w.admin(Method::DELETE, &format!("fields/{other}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = w
        .send(w.member, Method::GET, &format!("me/list-views/{mine}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "the view stays, with a dangling column");
    let (status, body) = w.admin(Method::DELETE, &format!("collections/{}", w.deals), None).await;
    assert!(status.is_success(), "{status}: {body}");
    let rows: i64 = {
        let mut admin = w.h.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM list_view WHERE id = ANY($1)")
            .bind(vec![
                crate::testing::parse_any(&shared).unwrap(),
                crate::testing::parse_any(&mine).unwrap(),
            ])
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(rows, 0, "R19: the views go with their collection");
}

/// Kn-dev spec p8/31 R12: `calendar.endDateField` is a date field of `dateField`'s type and another
/// field; each refusal is at the member, and a saved view keeps it.
#[sqlx::test(migrations = false)]
async fn a_calendar_end_date_field_is_checked_and_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "amount", "type": "INTEGER"},
        {"name": "startsAt", "type": "DATETIME"},
        {"name": "endsAt", "type": "DATETIME"},
        {"name": "dueOn", "type": "DATE"}
    ]);
    let mut body = definition("shifts", fields);
    body["data"]["attributes"]["displayName"] = json!("shifts");
    let path = definitions_path(&w.h.b, None);
    let (status, body) =
        w.h.call(Method::POST, &path, &w.h.b, Some(w.h.b.admin), Some(body))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let shifts = w.h.collection_id(&w.h.b, "shifts").await;
    let calendar = |end: &str| {
        let calendar = json!({"dateField": "startsAt", "endDateField": end});
        json!({"columns": ["title"], "mode": "calendar", "modeConfig": {"calendar": calendar}})
    };
    let pointer = "/data/attributes/modeConfig/calendar/endDateField";
    for (end, code) in [
        ("nope", None),
        ("amount", Some("invalid")),
        ("title", Some("invalid")),
        ("dueOn", Some("invalid")),
        ("startsAt", Some("invalid")),
    ] {
        let (status, answer) = w
            .admin(Method::POST, "list-views", Some(view(shifts, calendar(end))))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{end}: {answer}");
        assert!(pointers(&answer).contains(&pointer.to_owned()), "{end}: {answer}");
        if let Some(code) = code {
            assert_eq!(answer["errors"][0]["code"], json!(code), "{end}: {answer}");
        }
    }
    let id = w
        .made(w.h.b.admin, "list-views", view(shifts, calendar("endsAt")))
        .await;
    let (status, got) = w.admin(Method::GET, &format!("list-views/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["data"]["attributes"]["modeConfig"]["calendar"],
        json!({"dateField": "startsAt", "endDateField": "endsAt"})
    );
}
