//! Spec p2/25's native fixtures over the running core: owner scope, the caller's type and the guest
//! path, through the bundle and the record routes. Each test names the rule of the contract's § 6
//! it holds. Budgets are the edge's (C23): these calls carry the `tid`-only assertion it forwards.

use std::time::{Duration, Instant};

use core_modules::principals::{Grants, ObjectGrant, RecordAction};
use sqlx::PgConnection;

use super::*;

const COLLECTION: &str = "notes";
const CHILDREN: &str = "note_parts";
const FIRST: &str = "first@b.example.com";
const SECOND: &str = "second@b.example.com";
const PROFILE: &str = "Owner caller";
const NO_CREDENTIAL: &str = "Missing Authorization header";

struct World {
    h: Harness,
    first: Uuid,
    second: Uuid,
    profile: String,
    collection: Uuid,
}

fn all() -> Value {
    json!({"canCreate": true, "canRead": true, "canEdit": true, "canDelete": true})
}

fn fields() -> Value {
    json!([
        {"name": "title", "type": "STRING"},
        {"name": "secret", "type": "STRING"},
        {"name": "size", "type": "INTEGER"},
        {"name": "assignee", "type": "LOOKUP", "reference": {"collection": "users"}}
    ])
}

/// The one refusal a request with no credential gets, whatever it asked.
fn refused(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["errors"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(code(body), "UNAUTHORIZED", "{body}");
    assert_eq!(detail(body), NO_CREDENTIAL, "{body}");
    assert!(body["errors"][0].get("source").is_none(), "{body}");
}

impl World {
    /// `notes`, a profile with `crud` on it and two members of that profile.
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions, crud: Value) -> Self {
        Self::on(Harness::new(pool, connect).await, crud).await
    }

    async fn on(h: Harness, crud: Value) -> Self {
        let admin = h.b.admin;
        let path = definitions_path(&h.b, None);
        let body = definition(COLLECTION, fields());
        let (status, body) = h.call(Method::POST, &path, &h.b, Some(admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let collection = h.collection_id(&h.b, COLLECTION).await;
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": PROFILE})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let mut object = crud;
        object["profileId"] = json!(profile);
        object["collectionId"] = json!(collection);
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let first = h.user(&h.b, FIRST, PROFILE).await;
        let second = h.user(&h.b, SECOND, PROFILE).await;
        Self {
            h,
            first,
            second,
            profile,
            collection,
        }
    }

    /// The admin sets the collection's owner attributes.
    async fn scope(&self, field: &str, scope: &str, reads: bool) {
        let attributes = json!({"ownerField": field, "ownerScope": scope, "ownerScopeReads": reads});
        let id = self.collection.to_string();
        let (status, body) = self
            .h
            .patch(&self.h.b, self.h.b.admin, "collections", &id, attributes)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn system(&self, permission: &str) {
        let grant = json!({"profileId": self.profile, "permissionName": permission});
        let (status, body) = self
            .h
            .post(&self.h.b, self.h.b.admin, "profile-system-permissions", grant)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn note(&self, user: Uuid, title: &str) -> String {
        let (status, body) = self.h.post(&self.h.b, user, COLLECTION, json!({"title": title})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn read(&self, user: Uuid, query: &str) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, &format!("{COLLECTION}{query}"));
        self.h.get(&path, &self.h.b, user).await
    }

    async fn anonymous(&self, method: Method, rest: &str, body: Option<Value>) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, rest);
        self.h.call(method, &path, &self.h.b, None, body).await
    }

    /// Grants Guest `crud` on `collection` and waits until the anonymous caller reaches it.
    async fn open(&self, collection: Uuid, name: &str, crud: Value) {
        let guest = self.h.profile(&self.h.b, "Guest").await;
        let mut grant = crud;
        grant["profileId"] = json!(guest);
        grant["collectionId"] = json!(collection);
        let readable = grant["canRead"] == json!(true);
        let (status, body) = self
            .h
            .post(&self.h.b, self.h.b.admin, "profile-object-permissions", grant)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        for _ in 0..200 {
            let (status, _) = if readable {
                self.anonymous(Method::GET, name, None).await
            } else {
                let probe = create_body(name, json!({"noSuchAttribute": 1}));
                self.anonymous(Method::POST, name, Some(probe)).await
            };
            if status != StatusCode::UNAUTHORIZED {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the guest grant never reached the bundle");
    }

    /// Grants Guest `visibility` on `field`.
    async fn guest_field(&self, field: &str, visibility: &str) {
        let guest = self.h.profile(&self.h.b, "Guest").await;
        self.field_grant(guest, self.collection, field, visibility).await;
    }

    /// Grants `profile` `visibility` on `field` of `collection`.
    async fn field_grant(&self, profile: impl ToString, collection: Uuid, field: &str, visibility: &str) {
        let profile = profile.to_string();
        let mut sql = self.h.tdb.admin().await;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = $2")
            .bind(collection)
            .bind(field)
            .fetch_one(&mut sql)
            .await
            .unwrap();
        let grant = json!({"profileId": profile, "fieldId": id, "visibility": visibility});
        let (status, body) = self
            .h
            .post(&self.h.b, self.h.b.admin, "profile-field-permissions", grant)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// `note_parts`, a `MASTER_DETAIL` child of `notes` with the same grants, and its parent lookup.
    async fn children(&self, crud: Value) -> Uuid {
        let fields = json!([
            {"name": "title", "type": "STRING"},
            {"name": "note", "type": "MASTER_DETAIL", "reference": {"collection": COLLECTION}}
        ]);
        let path = definitions_path(&self.h.b, None);
        let body = definition(CHILDREN, fields);
        let (status, body) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(self.h.b.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = self.h.collection_id(&self.h.b, CHILDREN).await;
        let mut object = crud;
        object["profileId"] = json!(self.profile);
        object["collectionId"] = json!(id);
        let (status, body) = self
            .h
            .post(&self.h.b, self.h.b.admin, "profile-object-permissions", object)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id
    }

    async fn part(&self, user: Uuid, parent: &str) -> (StatusCode, Value) {
        read(self.send_part(user, parent).await).await
    }

    async fn send_part(&self, user: Uuid, parent: &str) -> reqwest::Response {
        let body = json!({"data": {"type": CHILDREN, "attributes": {"title": "part"}, "relationships": {
            "note": {"data": {"type": COLLECTION, "id": parent}}}}});
        let path = api_path(&self.h.b, CHILDREN);
        self.h
            .send(Method::POST, &path, &self.h.b, Some(user), Some(body))
            .await
    }
}

/// R1, R3, R5: a member lists only their own rows, the total counts only those, and another's row
/// answers as a missing row on get, update and delete.
#[sqlx::test(migrations = false)]
async fn a_member_sees_and_changes_only_their_own_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "ALL", true).await;
    let own = w.note(w.first, "own").await;
    let foreign = w.note(w.second, "foreign").await;

    let (status, body) = w.read(w.first, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["data"][0]["id"], own);
    assert_eq!(body["meta"]["page"]["total"], 1, "{body}");

    let (status, missing) = w.read(w.first, &format!("/{}", Uuid::now_v7())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = w.read(w.first, &format!("/{foreign}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(code(&body), code(&missing));

    let (status, _) =
        w.h.patch(&w.h.b, w.first, COLLECTION, &foreign, json!({"title": "taken"}))
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{foreign}"));
    let (status, _) = w.h.call(Method::DELETE, &path, &w.h.b, Some(w.first), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Own rows stay writable.
    let (status, body) =
        w.h.patch(&w.h.b, w.first, COLLECTION, &own, json!({"title": "kept"}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C4: the scope runs before `If-Match`, on update and on delete, so a stale tag cannot probe a row.
#[sqlx::test(migrations = false)]
async fn scope_runs_before_if_match(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "ALL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{foreign}"));
    for method in [Method::PATCH, Method::DELETE] {
        let assertion =
            w.h.running
                .assertion(w.h.b.uuid(), Some(w.first), method.as_str(), &path);
        let mut request =
            w.h.http
                .request(method.clone(), w.h.running.url(&path))
                .header(kn_service::assertion::HEADER, assertion)
                .header("if-match", "\"stale\"");
        if method == Method::PATCH {
            let body = json!({"data": {"type": COLLECTION, "id": foreign, "attributes": {"title": "x"}}});
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        let (status, body) = read(request.send().await.unwrap()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method}: {body}");
    }
}

/// R2, R6: `VIEW_ALL_DATA` reads every row and writes only its own; `MODIFY_ALL_DATA` writes every
/// row. C21: a write outside the read scope answers type and id, with no `ETag`.
#[sqlx::test(migrations = false)]
async fn the_data_permissions_lift_their_own_action(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "ALL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    w.system("VIEW_ALL_DATA").await;
    let (status, body) = w.read(w.first, &format!("/{foreign}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) =
        w.h.patch(&w.h.b, w.first, COLLECTION, &foreign, json!({"title": "no"}))
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// C21: a caller who may write a row outside their read scope gets a receipt and no `ETag`.
#[sqlx::test(migrations = false)]
async fn a_write_outside_the_read_scope_is_a_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "ALL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    w.system("MODIFY_ALL_DATA").await;
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{foreign}"));
    let body = json!({"data": {"type": COLLECTION, "id": foreign, "attributes": {"title": "edited"}}});
    let response = w.h.send(Method::PATCH, &path, &w.h.b, Some(w.first), Some(body)).await;
    assert!(response.headers().get("etag").is_none());
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], foreign, "{body}");
    assert!(body["data"].get("attributes").is_none(), "{body}");
}

/// R4: with reads open, members list every row and change only their own.
#[sqlx::test(migrations = false)]
async fn reads_can_stay_open(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "ALL", false).await;
    let foreign = w.note(w.second, "foreign").await;
    let (status, body) = w.read(w.first, &format!("/{foreign}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) =
        w.h.patch(&w.h.b, w.first, COLLECTION, &foreign, json!({"title": "no"}))
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// R8, R9, R10, C5, C6: a `LOOKUP` owner is stamped, a different owner refused, a change refused for a
/// scoped caller, and an unscoped caller reassigns.
#[sqlx::test(migrations = false)]
async fn a_lookup_owner_is_stamped_and_immutable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("assignee", "ALL", true).await;
    let row = |id: Uuid| {
        json!({"data": {"type": COLLECTION, "attributes": {"title": "t"}, "relationships": {
            "assignee": {"data": {"type": "users", "id": id}}}}})
    };
    let path = api_path(&w.h.b, COLLECTION);
    let (status, body) = w.h.post(&w.h.b, w.first, COLLECTION, json!({"title": "own"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let own = resource_id(&body);
    assert_eq!(
        body["data"]["relationships"]["assignee"]["data"]["id"],
        w.first.to_string()
    );

    let (status, body) =
        w.h.call(Method::POST, &path, &w.h.b, Some(w.first), Some(row(w.second)))
            .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "OWNER_MISMATCH", "{body}");

    let path = api_path(&w.h.b, &format!("{COLLECTION}/{own}"));
    let mut change = row(w.second);
    change["data"]["id"] = json!(own);
    let (status, body) =
        w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(change.clone()))
            .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "OWNER_IMMUTABLE", "{body}");

    let mut same = row(w.first);
    same["data"]["id"] = json!(own);
    let (status, body) = w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(same)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    w.system("MODIFY_ALL_DATA").await;
    let (status, body) =
        w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(change))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// An explicit collection custodian may issue a row to another user, but receives no extra CRUD.
#[sqlx::test(migrations = false)]
async fn collection_custody_preserves_recipient_and_crud(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("assignee", "ALL", true).await;
    let admin = w.h.b.admin;
    let name = "Collection custodian";
    let (status, body) = w.h.post(&w.h.b, admin, "profiles", json!({"name":name})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    let (status, body) =
        w.h.post(
            &w.h.b,
            admin,
            "profile-system-permissions",
            json!({"profileId":profile,"permissionName":"API_ACCESS"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.h.post(&w.h.b, admin, "profile-object-permissions", json!({"profileId":profile,"collectionId":w.collection,"canRead":true,"canCreate":true,"canEdit":true,"canDelete":false,"ownerCustodian":true})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let users = w.h.collection_id(&w.h.b, "users").await;
    let (status, body) =
        w.h.post(
            &w.h.b,
            admin,
            "profile-object-permissions",
            json!({"profileId":profile,"collectionId":users,"canRead":true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let custodian = w.h.user(&w.h.b, "custodian@b.example.com", name).await;
    let row = json!({"data":{"type":COLLECTION,"attributes":{"title":"issued"},"relationships":{"assignee":{"data":{"type":"users","id":w.second}}}}});
    let path = api_path(&w.h.b, COLLECTION);
    let (status, body) = w.h.call(Method::POST, &path, &w.h.b, Some(custodian), Some(row)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["assignee"]["data"]["id"],
        w.second.to_string()
    );
    let id = resource_id(&body);
    assert_eq!(w.read(w.second, &format!("/{id}")).await.0, StatusCode::OK);
    assert_eq!(w.read(w.first, &format!("/{id}")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(w.read(custodian, &format!("/{id}")).await.0, StatusCode::OK);
    let (status, body) =
        w.h.patch(&w.h.b, custodian, COLLECTION, &id, json!({"title":"delivered"}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{id}"));
    assert_eq!(
        w.h.call(Method::DELETE, &path, &w.h.b, Some(custodian), None).await.0,
        StatusCode::FORBIDDEN
    );
}

/// R7: a row with no owner is outside every scoped caller's scope.
#[sqlx::test(migrations = false)]
async fn a_row_with_no_owner_is_nobodys(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let unowned = w.note(w.h.b.admin, "before").await;
    w.scope("assignee", "ALL", true).await;
    let (status, _) = w.read(w.first, &format!("/{unowned}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// R11, C18, C19: what an owner field may be.
#[sqlx::test(migrations = false)]
async fn an_owner_field_must_be_created_by_or_a_lookup_to_users(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let id = w.collection.to_string();
    let admin = w.h.b.admin;
    for (field, scope, expected) in [
        ("title", "ALL", "INVALID_OWNER_FIELD"),
        ("updatedBy", "ALL", "INVALID_OWNER_FIELD"),
        ("missing", "ALL", "INVALID_OWNER_FIELD"),
        ("createdBy", "all", "INVALID_OWNER_SCOPE"),
        ("createdBy", "SOME", "INVALID_OWNER_SCOPE"),
    ] {
        let body = json!({"ownerField": field, "ownerScope": scope});
        let (status, body) = w.h.patch(&w.h.b, admin, "collections", &id, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field} {scope}: {body}");
        assert_eq!(code(&body), expected, "{field} {scope}: {body}");
    }

    w.scope("assignee", "ALL", true).await;
    let mut sql = w.h.tdb.admin().await;
    let owner: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'assignee'")
        .bind(w.collection)
        .fetch_one(&mut sql)
        .await
        .unwrap();
    let (status, body) =
        w.h.patch(&w.h.b, admin, "fields", &owner.to_string(), json!({"active": false}))
            .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "INVALID_OWNER_FIELD", "{body}");
    let path = api_path(&w.h.b, &format!("fields/{owner}"));
    let (status, body) = w.h.call(Method::DELETE, &path, &w.h.b, Some(admin), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "INVALID_OWNER_FIELD", "{body}");
}

/// R12: a write of the owner columns alone moves the revision, and a refused one moves nothing.
#[sqlx::test(migrations = false)]
async fn an_owner_write_bumps_the_revision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let head = "SELECT revision FROM authz_revision WHERE tenant_id = $1";
    let before = w.h.count(head, &w.h.b).await;
    w.scope("createdBy", "ALL", true).await;
    let after = w.h.count(head, &w.h.b).await;
    assert!(after > before, "{before} {after}");

    let id = w.collection.to_string();
    let refused = json!({"ownerField": "title", "ownerScope": "ALL"});
    let (status, _) = w.h.patch(&w.h.b, w.h.b.admin, "collections", &id, refused).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(w.h.count(head, &w.h.b).await, after, "a refused write moves nothing");
}

/// C24: a child cannot be hung on a foreign parent of an owner-scoped collection.
#[sqlx::test(migrations = false)]
async fn a_child_cannot_be_hung_on_a_foreign_parent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.children(all()).await;
    w.scope("createdBy", "ALL", true).await;
    let own = w.note(w.first, "own").await;
    let foreign = w.note(w.second, "foreign").await;
    let (status, body) = w.part(w.first, &own).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let prefix = crate::testing::test_prefix(COLLECTION);
    let prefixes = core_model::Prefixes::of([(COLLECTION, prefix.as_str())]);
    let foreign = prefixes.wire(COLLECTION, &foreign);
    let missing_id = prefixes.wire(COLLECTION, &Uuid::now_v7().to_string());
    // Inspect the response before the integration harness converts wire ids back to stored UUIDs.
    let answer = w.send_part(w.first, &foreign).await;
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
    let answer: Value = serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap();
    let missing = w.send_part(w.first, &missing_id).await;
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);
    let missing: Value = serde_json::from_slice(&missing.bytes().await.unwrap()).unwrap();
    assert_eq!(code(&answer), code(&missing));
    assert_eq!(
        answer["errors"][0]["source"], missing["errors"][0]["source"],
        "a foreign parent answers as a missing one"
    );
    assert_eq!(
        detail(&answer),
        format!("Referenced record '{foreign}' does not exist in collection '{COLLECTION}' (field note)")
    );
    assert_eq!(
        detail(&missing),
        format!("Referenced record '{missing_id}' does not exist in collection '{COLLECTION}' (field note)")
    );
    for (body, id) in [(&answer, &foreign), (&missing, &missing_id)] {
        let error = &body["errors"][0];
        assert_eq!(body["errors"].as_array().map(Vec::len), Some(1), "{body}");
        assert_eq!(error["meta"]["field"], "note", "{body}");
        assert_eq!(error["meta"]["targetCollection"], COLLECTION, "{body}");
        assert_eq!(error["meta"]["value"], id.as_str(), "{body}");
    }
}

/// C16: a narrowed delete with a foreign child is refused whole, naming only the root.
#[sqlx::test(migrations = false)]
async fn a_narrowed_delete_with_a_foreign_child_is_refused_whole(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let id = w.children(all()).await;
    let own = w.note(w.first, "own").await;
    let (status, body) = w.part(w.second, &own).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Scoped after the child exists: it is another member's, under this member's row.
    w.scope("createdBy", "ALL", true).await;
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.h.b.admin,
            "collections",
            &id.to_string(),
            json!({"ownerField": "createdBy", "ownerScope": "ALL"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{own}?confirmDestructive=true"));
    let (status, body) = w.h.call(Method::DELETE, &path, &w.h.b, Some(w.first), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(detail(&body), "Insufficient permissions for delete on notes", "{body}");
    assert!(!body.to_string().contains(CHILDREN), "{body}");
}

/// C16: a child collection with no delete grant refuses the whole delete, root only.
#[sqlx::test(migrations = false)]
async fn a_child_without_a_delete_grant_is_refused_whole(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.children(json!({"canCreate": true, "canRead": true})).await;
    let own = w.note(w.first, "own").await;
    let (status, body) = w.part(w.first, &own).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{own}?confirmDestructive=true"));
    let (status, body) = w.h.call(Method::DELETE, &path, &w.h.b, Some(w.first), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(detail(&body), "Insufficient permissions for delete on notes", "{body}");
}

/// C2, C8, R18: the caller's type comes from the row. Outside the closed enum it refuses the
/// principal; `SERVICE` is decided like `INTERNAL`.
#[sqlx::test(migrations = false)]
async fn the_user_type_comes_from_the_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "PORTAL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    // INTERNAL under PORTAL is unscoped.
    let (status, body) = w.read(w.first, &format!("/{foreign}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let set_type = "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2";
    w.h.execute(set_type, w.h.b.uuid(), w.first).await;
    let (status, _) = w.read(w.first, &format!("/{foreign}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the row's type decides");

    let mut sql = w.h.tdb.admin().await;
    sqlx::query("ALTER TABLE platform_user DROP CONSTRAINT IF EXISTS platform_user_user_type_check")
        .execute(&mut sql)
        .await
        .unwrap();
    let unknown = "UPDATE platform_user SET user_type = 'ALIEN' WHERE tenant_id = $1 AND id = $2";
    w.h.execute(unknown, w.h.b.uuid(), w.first).await;
    let (status, body) = w.read(w.first, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R13 to R17, C20: a `PORTAL` caller is scoped under `PORTAL`, keeps the scope with `VIEW_ALL_DATA`,
/// and reads no system collection from the absent-list rule.
#[sqlx::test(migrations = false)]
async fn a_portal_caller_is_scoped_and_reads_no_system_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "PORTAL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    let set_type = "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2";
    w.h.execute(set_type, w.h.b.uuid(), w.first).await;
    w.system("VIEW_ALL_DATA").await;
    let (status, _) = w.read(w.first, &format!("/{foreign}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let path = api_path(&w.h.b, "collections");
    let (status, body) = w.h.get(&path, &w.h.b, w.first).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R19, C12: a tenant with no grant answers the edge's `401`; `Guest` is built in, on in no tenant.
#[sqlx::test(migrations = false)]
async fn a_tenant_with_no_guest_grant_answers_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
    refused(status, &body);
    let (status, body) = w.anonymous(Method::GET, "collections", None).await;
    refused(status, &body);
    let (status, body) = w.anonymous(Method::GET, "no-such-collection", None).await;
    refused(status, &body);
    let (status, body) = w
        .anonymous(
            Method::POST,
            COLLECTION,
            Some(create_body(COLLECTION, json!({"title": "x"}))),
        )
        .await;
    refused(status, &body);
}

/// R22, R23, C9, C11: a guest reads a granted collection; every refusal is the same `401`.
#[sqlx::test(migrations = false)]
async fn a_guest_gets_exactly_the_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let row = w.note(w.first, "public").await;
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["id"], row, "{body}");
    assert!(body["data"][0]["attributes"].get("createdBy").is_none(), "C25: {body}");
    assert!(
        body["data"][0]["relationships"].get("createdBy").is_none(),
        "C25: {body}"
    );
    assert!(
        body["data"][0]["relationships"].get("assignee").is_none(),
        "C25: {body}"
    );

    // Preflight: another action, a system collection, an unknown name, the history family.
    let create = create_body(COLLECTION, json!({"title": "x"}));
    let (status, body) = w.anonymous(Method::POST, COLLECTION, Some(create)).await;
    refused(status, &body);
    let (status, body) = w.anonymous(Method::GET, "collections", None).await;
    refused(status, &body);
    let (status, body) = w.anonymous(Method::GET, "no-such-collection", None).await;
    refused(status, &body);
    for rest in [
        format!("{COLLECTION}/{row}/_history"),
        format!("{COLLECTION}/{row}/_history/1"),
        format!("{COLLECTION}/{row}/_diff?fromVersion=1&toVersion=current"),
    ] {
        let (status, body) = w.anonymous(Method::GET, &rest, None).await;
        refused(status, &body);
    }
    let path = format!("{COLLECTION}/{row}");
    let (status, body) = w.anonymous(Method::DELETE, &path, None).await;
    refused(status, &body);

    // The grant does not open the other tenant (R29).
    let other = api_path(&w.h.a, "collections");
    let (status, body) = w.h.call(Method::GET, &other, &w.h.a, None, None).await;
    refused(status, &body);
}

/// C9: a guest owns nothing, so a scope on reads leaves it no row; open reads stay readable.
#[sqlx::test(migrations = false)]
async fn a_guest_reads_an_owner_scoped_collection_only_with_open_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.note(w.first, "public").await;
    w.scope("createdBy", "ALL", false).await;
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.scope("createdBy", "ALL", true).await;
    for _ in 0..200 {
        let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
        if status == StatusCode::UNAUTHORIZED {
            refused(status, &body);
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("a scope on reads never closed the collection to guests");
}

/// C11: read names are one pass. A hidden and an absent name, alone and together, in every naming
/// parameter, answer alike; a mistyped value on a hidden name gives that same body.
#[sqlx::test(migrations = false)]
async fn guest_read_names_are_one_pass(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.note(w.first, "public").await;
    w.guest_field("secret", "HIDDEN").await;
    w.guest_field("size", "HIDDEN").await;
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let only_detail = |body: &Value| -> Vec<(String, String)> {
        body["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["code"].to_string(), e["detail"].to_string()))
            .collect()
    };
    let (status, reference) = w
        .anonymous(Method::GET, &format!("{COLLECTION}?filter[absent][eq]=1"), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{reference}");
    assert_eq!(code(&reference), "INVALID_QUERY", "{reference}");
    for query in [
        "filter[secret][eq]=1",
        "filter[size][gt]=not-a-number",
        "filter[createdBy][eq]=1",
        "sort=secret",
        "sort=-absent",
        "sort=createdBy",
        "fields[notes]=secret",
        "fields[notes]=absent",
        "include=createdBy",
        "include=absent",
    ] {
        let (status, body) = w.anonymous(Method::GET, &format!("{COLLECTION}?{query}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(only_detail(&body), only_detail(&reference), "{query}: {body}");
        assert!(body["errors"][0]["source"]["parameter"].is_string(), "{body}");
    }
    for query in ["groupBy=secret", "groupBy=absent", "sumOf=size", "sumOf=absent"] {
        let (status, body) = w
            .anonymous(Method::GET, &format!("{COLLECTION}/_aggregate?{query}"), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(only_detail(&body)[0], only_detail(&reference)[0], "{query}: {body}");
    }
    // Together: one error per parameter, sorted, the same detail.
    let (status, body) = w
        .anonymous(
            Method::GET,
            &format!("{COLLECTION}?sort=secret&filter[secret][eq]=1&filter[absent][eq]=1"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let parameters: Vec<&str> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"]["parameter"].as_str().unwrap())
        .collect();
    assert_eq!(
        parameters,
        ["filter[absent][eq]", "filter[secret][eq]", "sort"],
        "{body}"
    );
}

/// R24, C15, C22: a guest creates through a create-only grant, sees only type and id, and every
/// name outside the writable set looks unknown, alone or beside another.
#[sqlx::test(migrations = false)]
async fn a_guest_creates_and_sees_only_a_receipt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.guest_field("secret", "HIDDEN").await;
    w.open(w.collection, COLLECTION, json!({"canCreate": true})).await;
    let body = create_body(COLLECTION, json!({"title": "from a form"}));
    let response =
        w.h.send(Method::POST, &api_path(&w.h.b, COLLECTION), &w.h.b, None, Some(body))
            .await;
    assert!(response.headers().get("etag").is_none());
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["type"], COLLECTION, "{body}");
    assert!(body["data"].get("attributes").is_none(), "{body}");

    let probe = |names: Value| create_body(COLLECTION, names);
    let (status, hidden) = w
        .anonymous(Method::POST, COLLECTION, Some(probe(json!({"secret": "x"}))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{hidden}");
    assert_eq!(code(&hidden), "unknownAttribute", "{hidden}");
    let (status, absent) = w
        .anonymous(Method::POST, COLLECTION, Some(probe(json!({"absent": "x"}))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{absent}");
    assert_eq!(code(&absent), "unknownAttribute", "{absent}");
    let (status, both) = w
        .anonymous(
            Method::POST,
            COLLECTION,
            Some(probe(json!({"secret": "x", "absent": "y"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{both}");
    let pointers: Vec<&str> = both["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"]["pointer"].as_str().unwrap())
        .collect();
    assert_eq!(
        pointers,
        ["/data/attributes/absent", "/data/attributes/secret"],
        "{both}"
    );

    // C22: an owner or a reference into an unreadable collection is an unknown name too.
    let named = json!({"data": {"type": COLLECTION, "attributes": {"title": "t"}, "relationships": {
        "assignee": {"data": {"type": "users", "id": w.first}}}}});
    let (status, body) = w.anonymous(Method::POST, COLLECTION, Some(named)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "unknownAttribute", "{body}");

    // Audit names keep the silent drop (spec p2/24 §7).
    let (status, body) = w
        .anonymous(
            Method::POST,
            COLLECTION,
            Some(create_body(
                COLLECTION,
                json!({"title": "t", "updatedAt": "2020-01-01T00:00:00Z"}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C22: a required field Guest may not write takes no create, with no pointer; with a default it does.
#[sqlx::test(migrations = false)]
async fn a_hidden_required_field_is_400_with_no_pointer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let field = json!({"collectionId": w.collection, "name": "must", "fieldType": "STRING", "required": true});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "fields", field).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.open(w.collection, COLLECTION, json!({"canCreate": true})).await;
    w.guest_field("must", "HIDDEN").await;
    for _ in 0..200 {
        let body = create_body(COLLECTION, json!({"title": "t"}));
        let (status, answer) = w.anonymous(Method::POST, COLLECTION, Some(body)).await;
        if status == StatusCode::BAD_REQUEST && code(&answer) == "VALIDATION_FAILED" {
            assert!(answer["errors"][0].get("source").is_none(), "{answer}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the hidden required field never closed the create");
}

/// C11: no guest refusal opens a transaction, so it never waits behind the security lock, and an
/// `Anonymous` POST to a compiler input takes no lock.
#[sqlx::test(migrations = false)]
async fn a_guest_refusal_opens_no_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let scope = w.h.scope(&w.h.b).await;
    let mut held =
        w.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    held.security_metadata_exclusive(w.h.b.id).await.unwrap();
    let started = Instant::now();
    for target in ["profiles", "profile-object-permissions", "collections", "fields"] {
        let (status, body) = w
            .anonymous(Method::POST, target, Some(create_body(target, json!({"name": "x"}))))
            .await;
        refused(status, &body);
    }
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    held.rollback().await.unwrap();
}

/// R25: the head above the installed bundle answers `503` at once, with no wait.
#[sqlx::test(migrations = false)]
async fn head_above_bundle_is_503_at_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let mut sql = w.h.tdb.admin().await;
    sqlx::query("UPDATE authz_revision SET revision = revision + 1 WHERE tenant_id = $1")
        .bind(w.h.b.uuid())
        .execute(&mut sql)
        .await
        .unwrap();
    let started = Instant::now();
    let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(code(&body), "DATABASE_BUSY", "{body}");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    // Closed, last known enabled: still `503` at once, from the preflight.
    let started = Instant::now();
    let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

/// R20, R23, C11: every route of the table with a `tid`-only assertion answers the edge's body, but
/// the two tenant views, which are `optional`.
#[sqlx::test(migrations = false)]
async fn the_route_table_refuses_a_subject_less_assertion_alike(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let table = include_str!("../snapshots/kn_core__routes__tests__route_table.snap");
    let id = Uuid::now_v7().to_string();
    let mut walked = 0;
    for line in table.lines() {
        let Some((method, path)) = line.split_once(' ') else {
            continue;
        };
        if !path.starts_with("/{slug}/api/") || path.starts_with("/{slug}/api/tenants") {
            continue;
        }
        let concrete: Vec<String> = path
            .split('/')
            .map(|segment| match segment {
                "{slug}" => w.h.b.slug.to_owned(),
                "{collection}" => COLLECTION.to_owned(),
                // A number in the path (an export part), not an id.
                "{n}" => "1".to_owned(),
                s if s.starts_with('{') => id.clone(),
                s => s.to_owned(),
            })
            .collect();
        let concrete = concrete.join("/");
        let method = Method::from_bytes(method.as_bytes()).unwrap();
        let body = (method != Method::GET && method != Method::DELETE)
            .then(|| json!({"data": {"type": COLLECTION, "attributes": {}}}));
        let (status, answer) = w.h.call(method.clone(), &concrete, &w.h.b, None, body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}: {answer}");
        assert_eq!(detail(&answer), NO_CREDENTIAL, "{method} {path}: {answer}");
        walked += 1;
    }
    assert!(walked > 30, "{walked}");
}

/// C10, C12, C15: what the built-in `Guest` may hold.
#[sqlx::test(migrations = false)]
async fn guest_is_not_a_profile_a_person_holds(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let admin = w.h.b.admin;
    let guest = w.h.profile(&w.h.b, "Guest").await;
    let portal = w.h.profile(&w.h.b, "Portal User").await;
    assert_ne!(guest, portal);
    let (status, body) =
        w.h.patch(
            &w.h.b,
            admin,
            "users",
            &w.first.to_string(),
            json!({"profileId": guest}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let grant = |crud: Value, collection: Uuid| {
        let mut grant = crud;
        grant["profileId"] = json!(guest);
        grant["collectionId"] = json!(collection);
        grant
    };
    for crud in [json!({"canEdit": true}), json!({"canDelete": true})] {
        let (status, body) =
            w.h.post(&w.h.b, admin, "profile-object-permissions", grant(crud, w.collection))
                .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let system = w.h.collection_id(&w.h.b, "collections").await;
    let (status, body) =
        w.h.post(
            &w.h.b,
            admin,
            "profile-object-permissions",
            grant(json!({"canRead": true}), system),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // p2/04's built-in guard: its system grants do not change.
    let extra = json!({"profileId": guest, "permissionName": "VIEW_ALL_DATA"});
    let (status, body) = w.h.post(&w.h.b, admin, "profile-system-permissions", extra).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

// --- Second half of the contract's § 6 ---

/// How long a raced request is given to reach the row lock.
const REACH: Duration = Duration::from_millis(400);

impl World {
    /// `lookups`, whose `note` refers to `notes` with `SET NULL`, with `crud` for the profile.
    async fn referrers(&self, crud: Value, required: bool) -> Uuid {
        let fields = json!([
            {"name": "title", "type": "STRING"},
            {"name": "note", "type": "LOOKUP", "required": required, "reference": {"collection": COLLECTION}}
        ]);
        let path = definitions_path(&self.h.b, None);
        let admin = self.h.b.admin;
        let body = definition("lookups", fields);
        let (status, body) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = self.h.collection_id(&self.h.b, "lookups").await;
        let mut object = crud;
        object["profileId"] = json!(self.profile);
        object["collectionId"] = json!(id);
        let (status, body) = self
            .h
            .post(&self.h.b, admin, "profile-object-permissions", object)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id
    }

    async fn lookup(&self, user: Uuid, note: &str) -> String {
        let body = json!({"data": {"type": "lookups", "attributes": {"title": "l"}, "relationships": {
            "note": {"data": {"type": COLLECTION, "id": note}}}}});
        let path = api_path(&self.h.b, "lookups");
        let (status, body) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(user), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn destroy(&self, user: Uuid, id: &str) -> (StatusCode, Value) {
        let path = api_path(&self.h.b, &format!("{COLLECTION}/{id}?confirmDestructive=true"));
        self.h.call(Method::DELETE, &path, &self.h.b, Some(user), None).await
    }

    /// An admin connection holding `record`'s row of `table` in an open transaction.
    async fn hold(&self, table: &str, record: &str) -> PgConnection {
        let scope = self.h.scope(&self.h.b).await;
        let mut sql = self.h.tdb.admin().await;
        sqlx::query(
            "CREATE FUNCTION pg_temp.hold(schema text, tab text, record uuid) RETURNS void LANGUAGE plpgsql AS \
             $$ BEGIN EXECUTE format('SELECT 1 FROM %I.%I WHERE id = $1 FOR UPDATE', schema, tab) USING record; END $$",
        )
        .execute(&mut sql)
        .await
        .unwrap();
        sqlx::query(
            "CREATE FUNCTION pg_temp.repoint(schema text, tab text, col text, value uuid, record uuid) \
             RETURNS void LANGUAGE plpgsql AS \
             $$ BEGIN EXECUTE format('UPDATE %I.%I SET %I = $1 WHERE id = $2', schema, tab, col) \
             USING value, record; END $$",
        )
        .execute(&mut sql)
        .await
        .unwrap();
        sqlx::query("BEGIN").execute(&mut sql).await.unwrap();
        sqlx::query("SELECT pg_temp.hold($1, $2, $3)")
            .bind(scope.data_schema().as_str())
            .bind(table)
            .bind(crate::testing::parse_any(record).unwrap())
            .execute(&mut sql)
            .await
            .unwrap();
        sql
    }

    /// Sets `column` of the held row to `value` and commits the held transaction.
    async fn repoint(&self, mut sql: PgConnection, table: &str, column: &str, value: &str, record: &str) {
        let scope = self.h.scope(&self.h.b).await;
        sqlx::query("SELECT pg_temp.repoint($1, $2, $3, $4, $5)")
            .bind(scope.data_schema().as_str())
            .bind(table)
            .bind(column)
            .bind(crate::testing::parse_any(value).unwrap())
            .bind(crate::testing::parse_any(record).unwrap())
            .execute(&mut sql)
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut sql).await.unwrap();
    }
}

/// C22: a required field with a default takes the create; Guest need not write it.
#[sqlx::test(migrations = false)]
async fn a_hidden_required_field_with_a_default_takes_the_create(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let field = json!({"collectionId": w.collection, "name": "must", "fieldType": "STRING",
        "required": true, "defaultValue": "given"});
    let (status, body) = w.h.post(&w.h.b, w.h.b.admin, "fields", field).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.guest_field("must", "HIDDEN").await;
    w.open(w.collection, COLLECTION, json!({"canCreate": true})).await;
    let body = create_body(COLLECTION, json!({"title": "t"}));
    let (status, body) = w.anonymous(Method::POST, COLLECTION, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C11: the preflight keys on the operation: a create-only grant reads nothing.
#[sqlx::test(migrations = false)]
async fn preflight_keys_on_op(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let row = w.note(w.first, "public").await;
    w.open(w.collection, COLLECTION, json!({"canCreate": true})).await;
    for rest in [COLLECTION.to_owned(), format!("{COLLECTION}/{row}")] {
        let (status, body) = w.anonymous(Method::GET, &rest, None).await;
        refused(status, &body);
    }
    let (status, body) = w
        .anonymous(Method::GET, &format!("{COLLECTION}/_aggregate"), None)
        .await;
    refused(status, &body);
}

/// R25: a guest create whose fence finds the head moved answers `503` at once, without the retry
/// a member's write gets.
#[sqlx::test(migrations = false)]
async fn fenced_create_is_503_at_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.open(w.collection, COLLECTION, json!({"canCreate": true})).await;
    let mut sql = w.h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut sql).await.unwrap();
    sqlx::query("SELECT 1 FROM authz_revision WHERE tenant_id = $1 FOR UPDATE")
        .bind(w.h.b.uuid())
        .execute(&mut sql)
        .await
        .unwrap();
    let body = create_body(COLLECTION, json!({"title": "t"}));
    let (raced, released) = tokio::join!(w.anonymous(Method::POST, COLLECTION, Some(body)), async {
        tokio::time::sleep(REACH).await;
        sqlx::query("UPDATE authz_revision SET revision = revision + 1 WHERE tenant_id = $1")
            .bind(w.h.b.uuid())
            .execute(&mut sql)
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut sql).await.unwrap();
        Instant::now()
    });
    assert_eq!(raced.0, StatusCode::SERVICE_UNAVAILABLE, "{}", raced.1);
    assert!(released.elapsed() < Duration::from_secs(2), "{:?}", released.elapsed());
}

/// R25: identifying a request with no subject holds no connection: with the pool exhausted, a
/// tenant with no guests still answers its `401`.
#[sqlx::test(migrations = false)]
async fn identify_opens_no_transaction_for_no_subject(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_pool_limit(pool, connect, Some(1)).await;
    let scope = h.scope(&h.b).await;
    let path = api_path(&h.b, "users");
    let (status, body) = h.call(Method::GET, &path, &h.b, None, None).await;
    refused(status, &body);
    let held =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let started = Instant::now();
    let (status, body) = h.call(Method::GET, &path, &h.b, None, None).await;
    refused(status, &body);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    held.rollback().await.unwrap();
}

/// C23: a tenant admin never writes a guest budget; the keys are `protected`.
#[sqlx::test(migrations = false)]
async fn a_tenant_admin_cannot_write_a_guest_budget(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for key in [
        "quota.guest-api-calls-per-day",
        "quota.guest-records-per-day",
        "quota.guest-max-concurrent",
    ] {
        let path = format!("/{}/api/admin/setting-values", h.b.slug);
        let body = json!({"data": {"type": "setting-values", "attributes": {
            "scope": "tenant", "key": key, "value": 5}}});
        let (status, answer) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(body)).await;
        assert!(status.is_client_error(), "{key}: {status} {answer}");
    }
    assert_eq!(
        h.count(
            "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND key LIKE 'quota.guest-%'",
            &h.b
        )
        .await,
        0
    );
}

/// Spec p2/18 C14: a tenant admin can neither raise guests' in-flight cap nor reshape their burst;
/// both keys are `protected`.
#[sqlx::test(migrations = false)]
async fn a_tenant_admin_cannot_write_the_cap_or_guest_burst(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    refuses_tenant_admin_writes(
        &h,
        &[
            ("quota.guest-max-concurrent", json!(1024)),
            ("edge.rate-limit.guest-burst-seconds", json!(86_400)),
        ],
    )
    .await;
}

/// Spec p2/18 R7, C3: a member share and the burst are operator levers; a tenant admin cannot
/// write either, so it can neither clear an operator's cap nor mint a larger burst.
#[sqlx::test(migrations = false)]
async fn tenant_admin_cannot_write_share_or_burst(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    refuses_tenant_admin_writes(
        &h,
        &[
            ("edge.rate-limit.user-share", json!(0.001)),
            ("edge.rate-limit.user-share", Value::Null),
            ("edge.rate-limit.burst-seconds", json!(300)),
        ],
    )
    .await;
}

async fn refuses_tenant_admin_writes(h: &Harness, writes: &[(&str, Value)]) {
    let path = format!("/{}/api/admin/setting-values", h.b.slug);
    for (key, value) in writes {
        let body = json!({"data": {"type": "setting-values", "attributes": {
            "scope": "tenant", "key": key, "value": value}}});
        let (status, answer) = h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(body)).await;
        assert!(status.is_client_error(), "{key}: {status} {answer}");
    }
    let stored = h
        .count(
            "SELECT count(*) FROM setting_value WHERE tenant_id = $1 \
             AND (key LIKE 'edge.rate-limit.%' OR key LIKE 'quota.guest-%')",
            &h.b,
        )
        .await;
    assert_eq!(stored, 0);
}

/// A4: the order of a write: the name pass, the scope, `If-Match`, then the owner rules.
#[sqlx::test(migrations = false)]
async fn name_pass_then_scope_then_if_match_then_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.field_grant(&w.profile, w.collection, "secret", "HIDDEN").await;
    w.scope("assignee", "ALL", true).await;
    let own = w.note(w.first, "own").await;
    let foreign = w.note(w.second, "foreign").await;
    let update = |id: &str, attributes: Value, assignee: Option<Uuid>| {
        let mut body = json!({"data": {"type": COLLECTION, "id": id, "attributes": attributes}});
        if let Some(assignee) = assignee {
            body["data"]["relationships"] = json!({"assignee": {"data": {"type": "users", "id": assignee}}});
        }
        (api_path(&w.h.b, &format!("{COLLECTION}/{id}")), body)
    };
    let missing = Uuid::now_v7().to_string();
    for id in [&foreign, &missing] {
        let (path, body) = update(id, json!({"secret": "x"}), None);
        let (status, answer) = w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{id}: {answer}");
    }
    let (path, body) = update(&foreign, json!({"title": "x"}), None);
    let (status, answer) = w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(body)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");

    let (path, body) = update(&own, json!({"title": "x"}), Some(w.second));
    let path = crate::testing::wire_path(w.h.registry.prefixes(), &path);
    let body = crate::testing::wire_body(w.h.registry.prefixes(), &body);
    let assertion = w.h.running.assertion(w.h.b.uuid(), Some(w.first), "PATCH", &path);
    let response =
        w.h.http
            .patch(w.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header("if-match", "\"stale\"")
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
    let (status, answer) = read(response).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "STALE_WRITE"),
        "{answer}"
    );

    let (path, body) = update(&own, json!({"title": "x"}), Some(w.second));
    let (status, answer) = w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(code(&answer), "OWNER_IMMUTABLE", "{answer}");
}

/// A4: a required `READ_ONLY` `LOOKUP` owner is stamped, so the create needs no write of it.
#[sqlx::test(migrations = false)]
async fn a_required_read_only_owner_is_stamped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let id: Uuid = {
        let mut sql = w.h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'assignee'")
            .bind(w.collection)
            .fetch_one(&mut sql)
            .await
            .unwrap()
    };
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.h.b.admin,
            "fields",
            &id.to_string(),
            json!({"required": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.field_grant(&w.profile, w.collection, "assignee", "READ_ONLY").await;
    w.scope("assignee", "ALL", true).await;
    let (status, body) = w.h.post(&w.h.b, w.first, COLLECTION, json!({"title": "own"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["relationships"]["assignee"]["data"]["id"],
        w.first.to_string()
    );
}

/// A2: a hidden owner field does not close the owner's writes: `reads()` does not name it.
#[sqlx::test(migrations = false)]
async fn hidden_owner_writes_own_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.field_grant(&w.profile, w.collection, "assignee", "HIDDEN").await;
    w.scope("assignee", "ALL", true).await;
    let own = w.note(w.first, "own").await;
    let (status, body) =
        w.h.patch(&w.h.b, w.first, COLLECTION, &own, json!({"title": "edited"}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = w.h.delete(&w.h.b, w.first, COLLECTION, &own).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// C24: the target table: an optional reference is not judged for a member, a bound one is, an
/// unchanged value is not, and the guest is judged on every reference.
#[sqlx::test(migrations = false)]
async fn target_decision_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.children(all()).await;
    w.referrers(all(), false).await;
    w.scope("createdBy", "ALL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    let own = w.note(w.first, "own").await;

    // Conditions, optional LOOKUP: a member's reference to a foreign row stands.
    w.lookup(w.first, &foreign).await;
    // Conditions, required MASTER_DETAIL: a row in scope passes, a foreign one is missing.
    let (status, body) = w.part(w.first, &own).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let part = resource_id(&body);
    let (status, body) = w.part(w.first, &foreign).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Unchanged value: never judged, whoever owns the target.
    let unchanged = json!({"data": {"type": CHILDREN, "id": part, "attributes": {"title": "edited"},
        "relationships": {"note": {"data": {"type": COLLECTION, "id": own}}}}});
    let path = api_path(&w.h.b, &format!("{CHILDREN}/{part}"));
    let (status, body) =
        w.h.call(Method::PATCH, &path, &w.h.b, Some(w.first), Some(unchanged))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // All: an unscoped caller reaches the foreign row.
    w.system("MODIFY_ALL_DATA").await;
    w.system("VIEW_ALL_DATA").await;
    let (status, body) = w.part(w.first, &foreign).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C3: a nested write under a guest keeps the guest as the actor, so both hooks judge it: a
/// reference Guest cannot read is the unknown name, on the target and on the parent.
#[sqlx::test(migrations = false)]
async fn guest_actor_is_judged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let id = w.children(all()).await;
    let parent = w.note(w.first, "parent").await;
    w.open(id, CHILDREN, json!({"canCreate": true})).await;
    let body = json!({"data": {"type": CHILDREN, "attributes": {"title": "p"}, "relationships": {
        "note": {"data": {"type": COLLECTION, "id": parent}}}}});
    let (status, answer) = w.anonymous(Method::POST, CHILDREN, Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
}

/// C4: a foreign delete is `404` before `If-Match` and before a subtree over `cascade_max` is
/// counted; the caller's own row over the cap has no counts when narrowed.
#[sqlx::test(migrations = false)]
async fn foreign_delete_is_404_before_if_match_and_cascade(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("query.cascade.max-records", "1")]).await;
    let w = World::on(h, all()).await;
    w.children(all()).await;
    let foreign = w.note(w.second, "foreign").await;
    let own = w.note(w.first, "own").await;
    for row in [&foreign, &own] {
        for _ in 0..2 {
            let owner = if row == &foreign { w.second } else { w.first };
            let (status, body) = w.part(owner, row).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
    }
    w.scope("createdBy", "ALL", true).await;
    let (status, body) = w.destroy(w.first, &foreign).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = w.destroy(w.first, &own).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "CASCADE_TOO_LARGE"),
        "{body}"
    );
    assert!(
        body["errors"][0]["meta"].get("counts").is_none_or(|c| c == &json!({})),
        "{body}"
    );
}

/// C4: an owner change commits while an update waits on the row lock, and the waiter re-checks.
#[sqlx::test(migrations = false)]
async fn the_row_lock_waiter_rechecks_the_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("assignee", "ALL", true).await;
    let row = w.note(w.first, "own").await;
    let held = w.hold(COLLECTION, &row).await;
    let second = w.second.to_string();
    let (raced, ()) = tokio::join!(
        w.h.patch(&w.h.b, w.first, COLLECTION, &row, json!({"title": "late"})),
        async {
            tokio::time::sleep(REACH).await;
            w.repoint(held, COLLECTION, "assignee", &second, &row).await;
        }
    );
    assert_eq!(raced.0, StatusCode::NOT_FOUND, "{}", raced.1);
}

/// C16: a survivor's reference is cleared by the cascade, also where the caller may not write or
/// see that field.
#[sqlx::test(migrations = false)]
async fn a_foreign_survivor_has_its_lookup_cleared(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let lookups = w.referrers(all(), false).await;
    for visibility in [None, Some("READ_ONLY"), Some("HIDDEN")] {
        if let Some(visibility) = visibility {
            let mut sql = w.h.tdb.admin().await;
            sqlx::query("DELETE FROM profile_field_permission WHERE tenant_id = $1")
                .bind(w.h.b.uuid())
                .execute(&mut sql)
                .await
                .ok();
            w.field_grant(&w.profile, lookups, "note", visibility).await;
        }
        let own = w.note(w.first, "own").await;
        let survivor = w.lookup(w.h.b.admin, &own).await;
        let (status, body) = w.destroy(w.first, &own).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{visibility:?}: {body}");
        let path = api_path(&w.h.b, &format!("lookups/{survivor}"));
        let (status, body) = w.h.get(&path, &w.h.b, w.h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            body["data"]["relationships"]["note"]["data"].is_null(),
            "{visibility:?}: {body}"
        );
    }
}

/// C16: a reference re-pointed before the lock stays, and the authority is not asked about it: a
/// caller with no `edit` there still deletes.
#[sqlx::test(migrations = false)]
async fn a_repointed_reference_asks_the_authority_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.referrers(json!({"canRead": true}), false).await;
    let own = w.note(w.first, "own").await;
    let other = w.note(w.first, "other").await;
    let survivor = w.lookup(w.h.b.admin, &own).await;
    let held = w.hold("lookups", &survivor).await;
    let (raced, ()) = tokio::join!(w.destroy(w.first, &own), async {
        tokio::time::sleep(REACH).await;
        w.repoint(held, "lookups", "note", &other, &survivor).await;
    });
    assert_eq!(raced.0, StatusCode::NO_CONTENT, "{}", raced.1);
    let path = api_path(&w.h.b, &format!("lookups/{survivor}"));
    let (_, body) = w.h.get(&path, &w.h.b, w.h.b.admin).await;
    assert_eq!(body["data"]["relationships"]["note"]["data"]["id"], other, "{body}");
}

/// C16: a survivor's collection without `edit` refuses the delete, naming only the root.
#[sqlx::test(migrations = false)]
async fn a_survivor_without_edit_refuses_root_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.referrers(json!({"canRead": true}), false).await;
    let own = w.note(w.first, "own").await;
    w.lookup(w.h.b.admin, &own).await;
    let (status, body) = w.destroy(w.first, &own).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(detail(&body), "Insufficient permissions for delete on notes", "{body}");
    assert!(!body.to_string().contains("lookups"), "{body}");
}

/// C16: a narrowed caller cannot clear a `required` reference (root-only); an unscoped caller keeps
/// the field error, and with the field restricted spec p2/24's backstop `403`.
#[sqlx::test(migrations = false)]
async fn a_narrowed_required_lookup_refuses_root_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let lookups = w.referrers(all(), true).await;
    let own = w.note(w.first, "own").await;
    w.lookup(w.h.b.admin, &own).await;
    w.scope("createdBy", "ALL", true).await;
    let (status, body) = w.destroy(w.first, &own).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(!body.to_string().contains("lookups"), "{body}");

    w.scope("createdBy", "ALL", false).await;
    w.system("MODIFY_ALL_DATA").await;
    let (status, body) = w.destroy(w.first, &own).await;
    assert!(status.is_client_error(), "{body}");
    assert_ne!(detail(&body), "Insufficient permissions for delete on notes", "{body}");

    w.field_grant(&w.profile, lookups, "note", "READ_ONLY").await;
    let (status, body) = w.destroy(w.first, &own).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// C8, R18: `SERVICE` is decided like `INTERNAL`: unscoped under `PORTAL`, scoped under `ALL`.
#[sqlx::test(migrations = false)]
async fn service_is_decided_like_internal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "PORTAL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    // A module install's service principal (kn-dev spec p4/02) that may read `notes`.
    let grants = Grants {
        objects: vec![ObjectGrant {
            collection: COLLECTION.to_owned(),
            actions: vec![RecordAction::Read],
        }],
        ..Grants::default()
    };
    let principal = w.h.principal(&w.h.b, Uuid::now_v7(), "Notes reader", &grants).await;
    w.h.permissions_until(&w.h.b, &principal, |p| {
        p["objectPermissions"][COLLECTION]["canRead"] == true
    })
    .await;
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{foreign}"));
    let (status, body) = w.h.as_service(Method::GET, &path, &w.h.b, &principal, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.scope("createdBy", "ALL", true).await;
    let (status, _) = w.h.as_service(Method::GET, &path, &w.h.b, &principal, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// R27: an include stops at the scope, and the linkage keeps the id the caller may read.
#[sqlx::test(migrations = false)]
async fn foreign_target_keeps_linkage_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.referrers(all(), false).await;
    w.scope("createdBy", "ALL", true).await;
    let foreign = w.note(w.second, "foreign").await;
    let own = w.lookup(w.first, &foreign).await;
    let path = api_path(&w.h.b, &format!("lookups/{own}?include=note"));
    let (status, body) = w.h.get(&path, &w.h.b, w.first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["relationships"]["note"]["data"]["id"], foreign, "{body}");
    assert_eq!(body["included"].as_array().map_or(0, Vec::len), 0, "{body}");
}

/// R29: one tenant's guest grant opens only that tenant, for a same-named collection.
#[sqlx::test(migrations = false)]
async fn a_guest_grant_opens_one_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let path = definitions_path(&w.h.a, None);
    let body = definition(COLLECTION, fields());
    let (status, body) =
        w.h.call(Method::POST, &path, &w.h.a, Some(w.h.a.admin), Some(body))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let other = api_path(&w.h.a, COLLECTION);
    let (status, body) = w.h.call(Method::GET, &other, &w.h.a, None, None).await;
    refused(status, &body);
}

/// C1, R4 of p2/14: `/api/me/permissions` reports a scoped action as held.
#[sqlx::test(migrations = false)]
async fn scoped_action_reports_true(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.scope("createdBy", "ALL", true).await;
    let path = format!("/{}/api/me/permissions", w.h.b.slug);
    let (status, body) = w.h.get(&path, &w.h.b, w.first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let notes = &body["data"]["attributes"]["objectPermissions"][COLLECTION];
    for action in ["canRead", "canEdit", "canDelete"] {
        assert_eq!(notes[action], true, "{action}: {body}");
    }
}

/// Spec p2/30 R11: a row outside the owner scope answers as a missing record on every history
/// route, and the collection's history is all-row only.
#[sqlx::test(migrations = false)]
async fn history_follows_the_owner_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let tracked = json!({"trackHistory": true});
    let id = w.collection.to_string();
    let (status, body) = w.h.patch(&w.h.b, w.h.b.admin, "collections", &id, tracked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.scope("createdBy", "ALL", true).await;
    let own = w.note(w.first, "own").await;
    let foreign = w.note(w.second, "foreign").await;

    let (status, body) = w.read(w.first, &format!("/{own}/_history")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1, "{body}");

    let (status, missing) = w.read(w.first, &format!("/{}/_history", Uuid::now_v7())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    for route in [
        "_history",
        "_history/1",
        "_history/nonsense",
        "_diff?fromVersion=1&toVersion=current",
    ] {
        let (status, body) = w.read(w.first, &format!("/{foreign}/{route}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
        assert_eq!(code(&body), code(&missing), "{route}");
    }

    let (status, body) = w.read(w.first, "/_history").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// Spec p2/30 Q3: history follows the current owner, so a reassignment moves all of it.
#[sqlx::test(migrations = false)]
async fn a_new_owner_reads_the_history_and_the_old_owner_gets_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let id = w.collection.to_string();
    let tracked = json!({"trackHistory": true});
    let (status, body) = w.h.patch(&w.h.b, w.h.b.admin, "collections", &id, tracked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    w.scope("assignee", "ALL", true).await;
    let row = w.note(w.first, "moved").await;

    let change = json!({"data": {"type": COLLECTION, "id": row, "relationships": {
        "assignee": {"data": {"type": "users", "id": w.second}}}}});
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{row}"));
    let (status, body) =
        w.h.call(Method::PATCH, &path, &w.h.b, Some(w.h.b.admin), Some(change))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = w.read(w.second, &format!("/{row}/_history")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "{body}");
    let (status, body) = w.read(w.first, &format!("/{row}/_history")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// Spec p2/30 R15: no grant opens history to a guest, whichever route it asks.
#[sqlx::test(migrations = false)]
async fn a_guest_gets_401_on_every_history_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let row = w.note(w.first, "public").await;
    w.open(w.collection, COLLECTION, json!({"canCreate": true, "canRead": true}))
        .await;
    let routes = [
        format!("{COLLECTION}/_history"),
        format!("{COLLECTION}/{row}/_history"),
        format!("{COLLECTION}/{row}/_history/1"),
        format!("{COLLECTION}/{row}/_diff?fromVersion=1&toVersion=current"),
    ];
    for rest in routes {
        let (status, body) = w.anonymous(Method::GET, &rest, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{rest}: {body}");
        refused(status, &body);
    }
    let rest = format!("{COLLECTION}/{row}/_revert");
    let (status, body) = w.anonymous(Method::POST, &rest, Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    refused(status, &body);
}

// ---- Kn-dev spec p9/10 R23, R32, R33: a custom host's node (`hnid`) -----------------------------

/// A request through a custom host of `node` (the edge's `hnid`): as `user`, or a guest.
async fn on_host(
    w: &World,
    method: Method,
    rest: &str,
    user: Option<Uuid>,
    node: Uuid,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let path = api_path(&w.h.b, rest);
    let now = jiff::Timestamp::now().as_second();
    let mut claims = json!({
        "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
        "tid": w.h.b.uuid().to_string(), "htm": method.as_str(), "htu": path, "hnid": node.to_string(),
    });
    if let Some(user) = user {
        claims["sub"] = json!(user.to_string());
        claims["amr"] = json!("oidc");
    }
    let assertion = w.h.running.sign_bound(&claims);
    let mut request =
        w.h.http
            .request(method, w.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion);
    if let Some(body) = body {
        request = request
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string());
    }
    read(request.send().await.unwrap()).await
}

/// The node a note sits at, read by the admin.
async fn node_of(w: &World, id: &str) -> String {
    let path = api_path(&w.h.b, &format!("{COLLECTION}/{id}"));
    let (status, body) = w.h.get(&path, &w.h.b, w.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["relationships"]["orgNode"]["data"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no orgNode: {body}"))
        .to_owned()
}

/// The titles a list answered, sorted.
fn titles(body: &Value) -> Vec<String> {
    let mut titles: Vec<String> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["attributes"]["title"].as_str().unwrap_or_default().to_owned())
        .collect();
    titles.sort();
    titles
}

/// R33: a guest on a custom host binds at the host's node: its create sits there, and its list
/// reads that node's reach only.
#[sqlx::test(migrations = false)]
async fn a_guest_on_a_custom_host_binds_at_the_host_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let north = w.h.region_node(&w.h.b, "North").await;
    w.note(w.first, "at the root").await;
    w.open(w.collection, COLLECTION, json!({"canRead": true, "canCreate": true}))
        .await;
    let body = create_body(COLLECTION, json!({"title": "from the host"}));
    let (status, created) = on_host(&w, Method::POST, COLLECTION, None, north, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(node_of(&w, &id).await, north.to_string());
    let (status, body) = on_host(&w, Method::GET, COLLECTION, None, north, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(titles(&body), ["from the host"], "{body}");
}

/// R33: a host whose node is suspended, gone or another tenant's answers the guest as a tenant
/// without guest access does: `401`.
#[sqlx::test(migrations = false)]
async fn a_suspended_host_node_answers_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let north = w.h.region_node(&w.h.b, "North").await;
    let theirs = w.h.region_node(&w.h.a, "Theirs").await;
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let (status, body) = on_host(&w, Method::GET, COLLECTION, None, north, None).await;
    assert_eq!(status, StatusCode::OK, "a live node: {body}");
    for node in [Uuid::now_v7(), theirs] {
        let (status, body) = on_host(&w, Method::GET, COLLECTION, None, node, None).await;
        refused(status, &body);
    }
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.h.b.admin,
            "org-nodes",
            &north.to_string(),
            json!({"status": "SUSPENDED"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = on_host(&w, Method::GET, COLLECTION, None, north, None).await;
    refused(status, &body);
}

/// R33, §5 Q2: a guest on a platform host (no `hnid`) stays at the root: its create sits at the
/// root and it reads every node's rows.
#[sqlx::test(migrations = false)]
async fn a_platform_guest_stays_at_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let north = w.h.region_node(&w.h.b, "North").await;
    w.open(w.collection, COLLECTION, json!({"canRead": true, "canCreate": true}))
        .await;
    let body = create_body(COLLECTION, json!({"title": "on the host"}));
    let (status, _) = on_host(&w, Method::POST, COLLECTION, None, north, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED);
    let body = create_body(COLLECTION, json!({"title": "on the platform"}));
    let (status, created) = w.anonymous(Method::POST, COLLECTION, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(node_of(&w, &id).await, w.h.b.uuid().to_string());
    let (status, body) = w.anonymous(Method::GET, COLLECTION, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(titles(&body), ["on the host", "on the platform"], "{body}");
}

/// R23: `hnid` never rebinds a signed-in caller: on a custom host a user reads at its own
/// binding, every node's rows from the root.
#[sqlx::test(migrations = false)]
async fn hnid_never_rebinds_a_signed_in_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let north = w.h.region_node(&w.h.b, "North").await;
    w.note(w.first, "at the root").await;
    w.open(w.collection, COLLECTION, json!({"canCreate": true})).await;
    let body = create_body(COLLECTION, json!({"title": "at north"}));
    let (status, _) = on_host(&w, Method::POST, COLLECTION, None, north, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = on_host(&w, Method::GET, COLLECTION, Some(w.h.b.admin), north, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(titles(&body), ["at north", "at the root"], "{body}");
}

/// R32: a signed-in caller's create on a custom host sits at the caller's own node, never the
/// host's.
#[sqlx::test(migrations = false)]
async fn hnid_never_places_a_signed_in_create(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let north = w.h.region_node(&w.h.b, "North").await;
    let body = create_body(COLLECTION, json!({"title": "signed in"}));
    let (status, created) = on_host(&w, Method::POST, COLLECTION, Some(w.first), north, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(node_of(&w, &id).await, w.h.b.uuid().to_string());
}

/// Kn-dev spec p8/40 C6: formula fields that read `notes` through a reference, and a rule, over
/// the real gate. The admin's `errands`: `about` references a note, `heading` and `unused` are
/// formulas over it.
const ERRANDS: &str = "errands";

impl World {
    async fn errands(&self, crud: Value) -> Uuid {
        let admin = self.h.b.admin;
        let path = definitions_path(&self.h.b, None);
        let formula = |name: &str, expression: &str| {
            json!({"name": name, "type": "FORMULA",
            "formula": {"expression": expression, "returnType": "TEXT"}})
        };
        let fields = json!([
            {"name": "title", "type": "STRING"},
            {"name": "about", "type": "LOOKUP", "reference": {"collection": COLLECTION}},
            formula("heading", "about.title"),
            formula("unused", "IF(true, 'x', about.title)"),
        ]);
        let body = definition(ERRANDS, fields);
        let (status, body) = self
            .h
            .call(Method::POST, &path, &self.h.b, Some(admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let errands = self.h.collection_id(&self.h.b, ERRANDS).await;
        let mut object = crud;
        object["profileId"] = json!(self.profile);
        object["collectionId"] = json!(errands);
        let (status, body) = self
            .h
            .post(&self.h.b, admin, "profile-object-permissions", object)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        errands
    }

    async fn errand(&self, user: Uuid, name: &str, note: Option<&str>) -> (StatusCode, Value) {
        let mut body = create_body(ERRANDS, json!({"title": name}));
        if let Some(note) = note {
            body["data"]["relationships"] = json!({"about": {"data": {"type": COLLECTION, "id": note}}});
        }
        self.h
            .call(
                Method::POST,
                &api_path(&self.h.b, ERRANDS),
                &self.h.b,
                Some(user),
                Some(body),
            )
            .await
    }
}

/// R47: a related row outside the caller's own access makes the formula null with
/// `RELATED_NOT_READABLE`, for one whose branch would not have run as well; the caller's own row
/// reads through, an empty reference is null with no error, and so is one the delete of its
/// target cleared.
#[sqlx::test(migrations = false)]
async fn a_formula_reads_only_rows_the_caller_may(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.errands(all()).await;
    let theirs = w.note(w.second, "Theirs").await;
    let mine = w.note(w.first, "Mine").await;
    let admin = w.h.b.admin;
    for (name, note) in [("1", Some(theirs.as_str())), ("2", Some(mine.as_str())), ("3", None)] {
        let (status, body) = w.errand(admin, name, note).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    w.scope("createdBy", "ALL", true).await;
    let path = api_path(&w.h.b, &format!("{ERRANDS}?sort=title"));
    let (status, body) = w.h.get(&path, &w.h.b, w.first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = |index: usize| body["data"][index].clone();
    let closed = row(0);
    for field in ["heading", "unused"] {
        assert_eq!(closed["attributes"][field], Value::Null, "{body}");
        assert_eq!(
            closed["meta"]["formulaErrors"][field]["code"], "RELATED_NOT_READABLE",
            "{body}"
        );
    }
    assert!(!body.to_string().contains("Theirs"), "{body}");
    assert_eq!(row(1)["attributes"]["heading"], "Mine", "{body}");
    assert_eq!(row(1)["attributes"]["unused"], "x", "{body}");
    assert_eq!(row(2)["attributes"]["heading"], Value::Null, "{body}");
    assert!(row(2)["meta"].get("formulaErrors").is_none(), "{body}");
}

/// R46: a hidden end, or no read of the target collection, takes the formula field away with its
/// error and its definition's expression; the plain reference stays.
#[sqlx::test(migrations = false)]
async fn a_hidden_source_takes_the_formula_away(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    w.errands(all()).await;
    let note = w.note(w.first, "Quiet").await;
    let (status, body) = w.errand(w.h.b.admin, "1", Some(&note)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let list = api_path(&w.h.b, ERRANDS);
    let define = definitions_path(&w.h.b, Some(ERRANDS));
    let (_, body) = w.h.get(&list, &w.h.b, w.first).await;
    assert_eq!(body["data"][0]["attributes"]["heading"], "Quiet", "{body}");
    w.field_grant(&w.profile, w.collection, "title", "HIDDEN").await;
    let (status, body) = w.h.get(&list, &w.h.b, w.first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = &body["data"][0];
    for field in ["heading", "unused"] {
        assert!(row["attributes"].get(field).is_none(), "{body}");
    }
    assert!(row["relationships"].get("about").is_some(), "{body}");
    assert!(!body.to_string().contains("formulaErrors"), "{body}");
    let (status, body) = w.h.get(&define, &w.h.b, w.first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("about.title"), "{body}");
    // The admin, whose fields are open, still gets both.
    let (_, body) = w.h.get(&list, &w.h.b, w.h.b.admin).await;
    assert_eq!(body["data"][0]["attributes"]["heading"], "Quiet", "{body}");
}

/// R48: a rule that reads a note judges the new reference; a writer who may not open the note is
/// refused with no word about the rule's answer.
#[sqlx::test(migrations = false)]
async fn a_rule_over_an_unreadable_row_refuses_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let errands = w.errands(all()).await;
    let rule = json!({"data": {"type": "validation-rules", "attributes": {"name": "no_late",
        "errorConditionFormula": "about.title = 'Late'", "errorMessage": "Not a late one"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": errands}}}}});
    let (status, body) =
        w.h.call(
            Method::POST,
            &api_path(&w.h.b, "validation-rules"),
            &w.h.b,
            Some(w.h.b.admin),
            Some(rule),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let theirs = w.note(w.second, "Late").await;
    let late = w.note(w.first, "Late").await;
    let fine = w.note(w.first, "Early").await;
    w.scope("createdBy", "ALL", true).await;
    let (status, body) = w.errand(w.first, "1", Some(&late)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = w.errand(w.first, "2", Some(&fine)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.errand(w.first, "3", Some(&theirs)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "ruleSourceHidden", "{body}");
    assert!(!body.to_string().contains("late one"), "{body}");
}

/// C6: a guest who reads `errands` but not `notes` gets no formula over a note, no error and no
/// expression; with both open the formula reads.
#[sqlx::test(migrations = false)]
async fn a_guest_gets_no_formula_over_a_closed_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect, all()).await;
    let errands = w.errands(all()).await;
    let note = w.note(w.first, "Private").await;
    let (status, body) = w.errand(w.h.b.admin, "1", Some(&note)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.open(errands, ERRANDS, json!({"canRead": true})).await;
    let (status, body) = w.anonymous(Method::GET, ERRANDS, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = &body["data"][0];
    assert_eq!(row["attributes"]["title"], "1", "{body}");
    assert!(row["attributes"].get("heading").is_none(), "{body}");
    assert!(!body.to_string().contains("formulaErrors"), "{body}");
    assert!(!body.to_string().contains("Private"), "{body}");
    w.open(w.collection, COLLECTION, json!({"canRead": true})).await;
    let (status, body) = w.anonymous(Method::GET, ERRANDS, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["attributes"]["heading"], "Private", "{body}");
}
