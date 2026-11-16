//! Kn-dev spec p4/13 C5–C7 over the running core: member quotas through the write pipeline of a
//! user collection, with entitlement rows written by SQL (the module that owns them is not the
//! subject here). Each test names the rule it holds.

use super::*;

const COLLECTION: &str = "notes";
const PROFILE: &str = "Member";
const KEY: &str = "notes";

struct World {
    h: Harness,
    /// A portal member and a second one.
    a: Uuid,
    b: Uuid,
    /// An internal user.
    staff: Uuid,
}

impl World {
    /// `notes` (owned through `createdBy`, scoped to portal members, all of them may create, read,
    /// edit and delete), a profile for the members and a quota-free start.
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let h = Harness::new(pool, connect).await;
        let admin = h.b.admin;
        let fields = json!([{"name": "title", "type": "STRING"}, {"name": "label", "type": "STRING"}]);
        let (status, body) = h
            .call(
                Method::POST,
                &definitions_path(&h.b, None),
                &h.b,
                Some(admin),
                Some(definition(COLLECTION, fields)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let collection = h.collection_id(&h.b, COLLECTION).await;
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": PROFILE})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let object = json!({"profileId": profile, "collectionId": collection,
            "canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let attributes = json!({"ownerField": "createdBy", "ownerScope": "PORTAL", "ownerScopeReads": true});
        let (status, body) = h
            .patch(&h.b, admin, "collections", &collection.to_string(), attributes)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let a = h.user(&h.b, "a@member.example.com", PROFILE).await;
        let b = h.user(&h.b, "b@member.example.com", PROFILE).await;
        let staff = h.user(&h.b, "staff@member.example.com", PROFILE).await;
        let set_type = "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2";
        h.execute(set_type, h.b.uuid(), a).await;
        h.execute(set_type, h.b.uuid(), b).await;
        Self { h, a, b, staff }
    }

    /// A member quota on `notes`; `extra` overrides or adds attributes.
    async fn quota(&self, name: &str, extra: Value) -> (StatusCode, Value) {
        let mut attributes = json!({
            "name": name, "label": "Notes", "collection": COLLECTION, "entitlement": KEY,
            "appliesTo": ["PORTAL"], "default": 2
        });
        for (key, value) in extra.as_object().unwrap() {
            attributes[key] = value.clone();
        }
        self.h
            .post(&self.h.b, self.h.b.admin, "member-quotas", attributes)
            .await
    }

    async fn note(&self, user: Uuid, label: &str) -> (StatusCode, Value) {
        self.h
            .post(&self.h.b, user, COLLECTION, json!({"title": "t", "label": label}))
            .await
    }

    async fn note_owned(&self, user: Uuid, label: String) -> (StatusCode, Value) {
        self.note(user, &label).await
    }

    /// The owner's entitlement row (`user` `None`: the tenant's default), written as core would.
    async fn entitlements(&self, user: Option<Uuid>, values: Value) {
        let mut sql = self.h.tdb.admin().await;
        sqlx::query(
            "INSERT INTO user_entitlement (id, tenant_id, user_id, \"values\", source, computed_at, updated_at) \
             VALUES ($1, $2, $3, $4, 'subscription', now(), now())",
        )
        .bind(Uuid::now_v7())
        .bind(self.h.b.uuid())
        .bind(user)
        .bind(values)
        .execute(&mut sql)
        .await
        .unwrap();
    }

    /// How many notes `user` reads: a portal member reads only their own.
    async fn rows(&self, user: Uuid) -> i64 {
        let path = api_path(&self.h.b, "notes?page[size]=100");
        let (status, body) = self.h.get(&path, &self.h.b, user).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        i64::try_from(body["data"].as_array().unwrap().len()).unwrap()
    }
}

/// A `tasks` create by `user`, assigned to `owner` when given.
async fn task(w: &World, user: Uuid, owner: Option<Uuid>) -> (StatusCode, Value) {
    let relationships = owner.map_or(
        json!({}),
        |id| json!({"assignee": {"data": {"type": "users", "id": id}}}),
    );
    let body = json!({"data": {"type": "tasks", "attributes": {"title": "t"}, "relationships": relationships}});
    let path = api_path(&w.h.b, "tasks");
    w.h.call(Method::POST, &path, &w.h.b, Some(user), Some(body)).await
}

fn refused(status: StatusCode, body: &Value, limit: i64, used: i64) {
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(body), "QUOTA_EXCEEDED", "{body}");
    let meta = &body["errors"][0]["meta"];
    assert_eq!(meta["kind"], "member", "{body}");
    assert_eq!(meta["quota"], "notes-cap", "{body}");
    assert_eq!(meta["entitlement"], KEY, "{body}");
    assert_eq!(meta["limit"], limit, "{body}");
    assert_eq!(meta["used"], used, "{body}");
}

/// C6, C4: with no entitlement row, a member quota caps each owner at its default.
#[sqlx::test(migrations = false)]
async fn with_no_row_a_member_quota_caps_each_owner_at_its_default(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for n in 0..2 {
        let (status, body) = w.note(w.a, &format!("a{n}")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = w.note(w.a, "a2").await;
    refused(status, &body, 2, 2);
    assert_eq!(body["errors"][0]["meta"]["owner"], json!(w.a), "{body}");
    assert_eq!(w.rows(w.a).await, 2);
    // Another owner has room of its own.
    let (status, body) = w.note(w.b, "b0").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C6: a quota for portal owners does not cap an internal owner.
#[sqlx::test(migrations = false)]
async fn a_portal_quota_does_not_cap_an_internal_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({"default": 0})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.note(w.staff, "s0").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.note(w.a, "a0").await;
    refused(status, &body, 0, 0);
}

/// C6, R10: a delete frees room, and lowering the default removes nothing.
#[sqlx::test(migrations = false)]
async fn a_delete_frees_room_and_lowering_the_default_removes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let quota = resource_id(&body);
    let (status, first) = w.note(w.a, "a0").await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, body) = w.note(w.a, "a1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.note(w.a, "a2").await;
    refused(status, &body, 2, 2);
    let (status, body) = w.h.delete(&w.h.b, w.a, COLLECTION, &resource_id(&first)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = w.note(w.a, "a2").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Lowering the default to 1 removes nothing: two rows stay, the next create is refused.
    let (status, body) =
        w.h.patch(&w.h.b, w.h.b.admin, "member-quotas", &quota, json!({"default": 1}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(w.rows(w.a).await, 2);
    let (status, body) = w.note(w.a, "a3").await;
    refused(status, &body, 1, 2);
}

/// C6, C3, C4: the owner's row sets the cap, and the default row covers owners without one.
#[sqlx::test(migrations = false)]
async fn the_owners_row_sets_the_cap_and_the_default_row_covers_the_rest(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({"default": 5})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.entitlements(Some(w.a), json!({KEY: 1})).await;
    w.entitlements(None, json!({KEY: 3})).await;
    let (status, body) = w.note(w.a, "a0").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = w.note(w.a, "a1").await;
    refused(status, &body, 1, 1);
    // b has no row of its own: the default row's 3.
    for n in 0..3 {
        let (status, body) = w.note(w.b, &format!("b{n}")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = w.note(w.b, "b3").await;
    refused(status, &body, 3, 3);
}

/// C4: `false` is 0, `true` and `null` lift the cap, an array leaves the quota's default.
#[sqlx::test(migrations = false)]
async fn entitlement_values_mean_what_c4_says(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({"default": 1})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.entitlements(Some(w.a), json!({KEY: false})).await;
    w.entitlements(Some(w.b), json!({KEY: ["a", "b"]})).await;
    let (status, body) = w.note(w.a, "a0").await;
    refused(status, &body, 0, 0);
    let (status, body) = w.note(w.b, "b0").await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "an array is not a cap: the default of 1 applies: {body}"
    );
    let (status, body) = w.note(w.b, "b1").await;
    refused(status, &body, 1, 1);
    for value in [json!(true), Value::Null] {
        let mut sql = w.h.tdb.admin().await;
        sqlx::query("UPDATE user_entitlement SET \"values\" = $1 WHERE user_id = $2")
            .bind(json!({KEY: value}))
            .bind(w.b)
            .execute(&mut sql)
            .await
            .unwrap();
        let (status, body) = w.note(w.b, "more").await;
        assert_eq!(status, StatusCode::CREATED, "{value}: {body}");
    }
}

/// C6: 20 concurrent creates of one owner against a limit of 5: exactly 5 commit.
#[sqlx::test(migrations = false)]
async fn member_quota_concurrent_creates_never_pass(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({"default": 5})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The tenant's request concurrency admits a few at a time: five waves of four, each wave
    // racing for the same owner's lock.
    let mut results = Vec::new();
    for wave in 0..5 {
        results.extend(futures::future::join_all((0..4).map(|n| w.note_owned(w.a, format!("n{wave}-{n}")))).await);
    }
    let created = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    for (status, body) in &results {
        if *status != StatusCode::CREATED {
            assert_eq!(*status, StatusCode::CONFLICT, "{body}");
            assert_eq!(code(body), "QUOTA_EXCEEDED", "{body}");
        }
    }
    assert_eq!(created, 5);
    assert_eq!(w.rows(w.a).await, 5);
}

/// C6 step 2: an update that makes a row start counting is checked like a create; one that
/// changes nothing about counting is not.
#[sqlx::test(migrations = false)]
async fn an_update_that_starts_matching_is_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w
        .quota("notes-cap", json!({"default": 1, "where": {"label": ["counted"]}}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, counted) = w.note(w.a, "counted").await;
    assert_eq!(status, StatusCode::CREATED, "{counted}");
    let (status, other) = w.note(w.a, "other").await;
    assert_eq!(status, StatusCode::CREATED, "rows outside `where` are free: {other}");
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.a,
            COLLECTION,
            &resource_id(&other),
            json!({"label": "counted"}),
        )
        .await;
    refused(status, &body, 1, 1);
    let (status, body) =
        w.h.patch(
            &w.h.b,
            w.a,
            COLLECTION,
            &resource_id(&counted),
            json!({"title": "same"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "an update that adds nothing: {body}");
}

/// C6 step 1: a `LOOKUP` owner left null on a create is the actor; one set by an internal caller
/// counts against the user it names, whatever the caller may read.
#[sqlx::test(migrations = false)]
async fn lookup_owners_count_against_the_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let admin = w.h.b.admin;
    let fields = json!([{"name": "title", "type": "STRING"},
        {"name": "assignee", "type": "LOOKUP", "reference": {"collection": "users"}}]);
    let (status, body) =
        w.h.call(
            Method::POST,
            &definitions_path(&w.h.b, None),
            &w.h.b,
            Some(admin),
            Some(definition("tasks", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let tasks = w.h.collection_id(&w.h.b, "tasks").await;
    let profile = w.h.profile(&w.h.b, PROFILE).await;
    let object = json!({"profileId": profile, "collectionId": tasks,
        "canCreate": true, "canRead": true, "canEdit": true, "canDelete": true});
    let (status, body) = w.h.post(&w.h.b, admin, "profile-object-permissions", object).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attributes = json!({"ownerField": "assignee", "ownerScope": "PORTAL", "ownerScopeReads": true});
    let (status, body) =
        w.h.patch(&w.h.b, admin, "collections", &tasks.to_string(), attributes)
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let quota = json!({"data": {"type": "member-quotas", "attributes": {
        "name": "notes-cap", "label": "Tasks", "collection": "tasks", "entitlement": KEY,
        "appliesTo": ["PORTAL", "INTERNAL"], "default": 1}}});
    let path = api_path(&w.h.b, "member-quotas");
    let (status, body) = w.h.call(Method::POST, &path, &w.h.b, Some(admin), Some(quota)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let quota_id = resource_id(&body);
    // The internal caller assigns a task to portal member a: it counts against a, not the caller.
    let (status, body) = task(&w, w.staff, Some(w.a)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = task(&w, w.staff, Some(w.a)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["meta"]["owner"], json!(w.a), "{body}");
    // Reassigning a task to b is checked as a create against b, who has room.
    let (status, body) = task(&w, w.staff, Some(w.b)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A task with no assignee, created by an internal caller, is judged against the caller. The
    // row stays unowned, so it is never counted: only a limit of 0 refuses it.
    let (status, body) = task(&w, w.staff, None).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) =
        w.h.patch(&w.h.b, admin, "member-quotas", &quota_id, json!({"default": 0}))
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = task(&w, w.staff, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["meta"]["owner"], json!(w.staff), "{body}");
}

/// C6: a read that fails fails the write.
#[sqlx::test(migrations = false)]
async fn a_failing_read_fails_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let (status, body) = w.quota("notes-cap", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut sql = w.h.tdb.admin().await;
    sqlx::query("UPDATE member_quota SET where_filter = '[1]'::jsonb WHERE name = 'notes-cap'")
        .execute(&mut sql)
        .await
        .unwrap();
    let (status, body) = w.note(w.a, "a0").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(w.rows(w.a).await, 0);
}

/// C5: each write check, with its code and pointer.
#[sqlx::test(migrations = false)]
async fn member_quota_write_checks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    let invalid = |status: StatusCode, body: &Value, code_: &str, pointer: &str| {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(code(body), code_, "{body}");
        assert_eq!(body["errors"][0]["source"]["pointer"], pointer, "{body}");
    };
    // A system collection and an unknown one are not a tenant data collection.
    for collection in ["users", "no-such-collection"] {
        let (status, body) = w.quota("q1", json!({"collection": collection})).await;
        invalid(
            status,
            &body,
            "MEMBER_QUOTA_COLLECTION_INVALID",
            "/data/attributes/collection",
        );
    }
    // A `where` the collection does not hold.
    for filter in [json!({"nope": ["a"]}), json!({"label": []}), json!({"label": [1]})] {
        let (status, body) = w.quota("q2", json!({"where": filter})).await;
        invalid(status, &body, "MEMBER_QUOTA_WHERE_INVALID", "/data/attributes/where");
    }
    // A key that is no entitlement key, and a `default` out of range, are field errors.
    let (status, body) = w.quota("q3", json!({"entitlement": "Bad Key"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/entitlement",
        "{body}"
    );
    let (status, body) = w.quota("q4", json!({"default": -1})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = w.quota("q5", json!({"appliesTo": []})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // `default` is required, and `null` is a value.
    let (status, body) =
        w.h.post(
            &w.h.b,
            w.h.b.admin,
            "member-quotas",
            json!({"name": "q6", "label": "x", "collection": COLLECTION, "entitlement": KEY}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/default",
        "{body}"
    );
    let (status, body) = w.quota("q7", json!({"default": null})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A portal quota on a collection whose owner is a lookup that is not portal scoped.
    let fields = json!([{"name": "title", "type": "STRING"},
        {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}}]);
    let (status, body) =
        w.h.call(
            Method::POST,
            &definitions_path(&w.h.b, None),
            &w.h.b,
            Some(w.h.b.admin),
            Some(definition("loose", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let loose = w.h.collection_id(&w.h.b, "loose").await.to_string();
    let attributes = json!({"ownerField": "owner"});
    let (status, body) = w.h.patch(&w.h.b, w.h.b.admin, "collections", &loose, attributes).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = w.quota("q8", json!({"collection": "loose"})).await;
    invalid(
        status,
        &body,
        "MEMBER_QUOTA_COLLECTION_INVALID",
        "/data/attributes/collection",
    );
    assert_eq!(body["errors"][0]["meta"]["reason"], "owner-scope", "{body}");
}

/// C5, C20: more active member quotas on one collection than the setting allows are refused.
#[sqlx::test(migrations = false)]
async fn more_member_quotas_than_the_setting_allows_are_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    for n in 0..20 {
        let (status, body) = w.quota(&format!("q{n}"), json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{n}: {body}");
    }
    let (status, body) = w.quota("q20", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "MEMBER_QUOTA_LIMIT", "{body}");
    assert_eq!(body["errors"][0]["meta"]["limit"], 20, "{body}");
    // An inactive one is not counted.
    let (status, body) = w.quota("q20", json!({"active": false})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
