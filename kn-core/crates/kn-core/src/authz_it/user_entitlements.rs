//! Kn-dev spec p4/13 C1, R12 over the running core: the `user-entitlements` collection.

use super::*;

const PROFILE: &str = "Entitled";

struct World {
    h: Harness,
    a: Uuid,
    b: Uuid,
}

impl World {
    /// Two portal members whose profile may read `user-entitlements`.
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let h = Harness::new(pool, connect).await;
        let admin = h.b.admin;
        let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": PROFILE})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = resource_id(&body);
        let grant = json!({"profileId": profile, "permissionName": "API_ACCESS"});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let collection = h.collection_id(&h.b, "user-entitlements").await;
        let object = json!({"profileId": profile, "collectionId": collection, "canRead": true});
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let a = h.user(&h.b, "a@entitled.example.com", PROFILE).await;
        let b = h.user(&h.b, "b@entitled.example.com", PROFILE).await;
        let set_type = "UPDATE platform_user SET user_type = 'PORTAL' WHERE tenant_id = $1 AND id = $2";
        h.execute(set_type, h.b.uuid(), a).await;
        h.execute(set_type, h.b.uuid(), b).await;
        Self { h, a, b }
    }

    async fn insert(&self, user: Option<Uuid>, plan: &str) -> Result<(), sqlx::Error> {
        let mut sql = self.h.tdb.admin().await;
        sqlx::query(
            "INSERT INTO user_entitlement (id, tenant_id, user_id, \"values\", plan_code, source, computed_at, updated_at) \
             VALUES ($1, $2, $3, '{}'::jsonb, $4, 'subscription', now(), now())",
        )
        .bind(Uuid::now_v7())
        .bind(self.h.b.uuid())
        .bind(user)
        .bind(plan)
        .execute(&mut sql)
        .await
        .map(|_| ())
    }
}

/// C1: one row per member and at most one default row.
#[sqlx::test(migrations = false)]
async fn one_row_per_member_and_one_default(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    w.insert(Some(w.a), "pro").await.unwrap();
    w.insert(Some(w.b), "pro").await.unwrap();
    assert!(
        w.insert(Some(w.a), "again").await.is_err(),
        "a second row of one member"
    );
    w.insert(None, "free").await.unwrap();
    assert!(w.insert(None, "free-again").await.is_err(), "a second default row");
}

/// C1, R12: a portal member with read on the collection reads their own row and the default row,
/// and no other member's.
#[sqlx::test(migrations = false)]
async fn portal_member_reads_own_row_and_the_default_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    w.insert(Some(w.a), "a-plan").await.unwrap();
    w.insert(Some(w.b), "b-plan").await.unwrap();
    w.insert(None, "default-plan").await.unwrap();
    let path = api_path(&w.h.b, "user-entitlements");
    let (status, body) = w.h.get(&path, &w.h.b, w.a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut plans: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["attributes"]["planCode"].as_str().unwrap())
        .collect();
    plans.sort_unstable();
    assert_eq!(plans, ["a-plan", "default-plan"], "{body}");
    // The default row is readable by id; the other member's is not.
    let mut sql = w.h.tdb.admin().await;
    let ids: Vec<(String, Uuid)> = sqlx::query_as("SELECT plan_code, id FROM user_entitlement ORDER BY plan_code")
        .fetch_all(&mut sql)
        .await
        .unwrap();
    let id = |plan: &str| ids.iter().find(|(p, _)| p == plan).unwrap().1;
    let (status, body) = w.h.get(&format!("{path}/{}", id("default-plan")), &w.h.b, w.a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = w.h.get(&format!("{path}/{}", id("b-plan")), &w.h.b, w.a).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A portal member does not write it.
    let (status, body) = w.h.post(&w.h.b, w.a, "user-entitlements", json!({"values": {}})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// C1: a deleted user's row goes with them.
#[sqlx::test(migrations = false)]
async fn deleting_a_user_deletes_their_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let w = World::new(pool, connect).await;
    w.insert(Some(w.a), "pro").await.unwrap();
    w.insert(Some(w.b), "pro").await.unwrap();
    let mut sql = w.h.tdb.admin().await;
    // Its assignments first (kn-dev spec p9/02: their user key restricts, as a PAT's does).
    sqlx::query("DELETE FROM org_assignment WHERE tenant_id = $1 AND user_id = $2")
        .bind(w.h.b.uuid())
        .bind(w.a)
        .execute(&mut sql)
        .await
        .unwrap();
    sqlx::query("DELETE FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(w.h.b.uuid())
        .bind(w.a)
        .execute(&mut sql)
        .await
        .unwrap();
    let left: Vec<Option<Uuid>> = sqlx::query_scalar("SELECT user_id FROM user_entitlement")
        .fetch_all(&mut sql)
        .await
        .unwrap();
    assert_eq!(left, [Some(w.b)]);
}
