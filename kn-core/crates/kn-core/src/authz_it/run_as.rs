//! Acting as another user (kn-dev spec p3/06 C17) on `scheduled-jobs` (spec p3/01 C16), through
//! core-authz's `run_as::RunAsCovered`: every write of a row whose `runAs` names another user needs
//! the writer's profile to give every grant the user's profile gives, in the tenant's compiled
//! bundle.

use super::*;

/// A job type that runs as a user. Slice p3/01 ships none (slice p3/03's `flow.run` is the first),
/// so the test writes its catalog row as the platform.
const AS_USER: &str = "test.as-user";

async fn as_user_type(h: &Harness, tenant: &T) {
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO job_type (id, tenant_id, key, display_name, description, owner, scopes, runs_as, \
             parameters_schema, output_schema, timeout_seconds, retry, updated_at) VALUES \
             (gen_random_uuid(), '{}', '{AS_USER}', 'As a user', 'Runs as a user', 'core', '[\"tenant\"]', 'user', \
             '{{\"type\": \"object\"}}', '{{\"type\": \"object\"}}', 60, '{{\"maxAttempts\": 1}}', now())",
            tenant.uuid()
        ))
        .await;
}

/// A profile that writes scheduled jobs and reads users (the run-as check reads users' email and
/// profile, spec p2/24 §1), with fewer grants than Standard User and System Administrator.
async fn job_author(h: &Harness) {
    let admin = h.a.admin;
    let (status, body) = h.post(&h.a, admin, "profiles", json!({"name": "Job Author"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS", "VIEW_SETUP"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.a, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    for (collection, write) in [("scheduled-jobs", true), ("users", false)] {
        let id = h.collection_id(&h.a, collection).await;
        let object = json!({"profileId": profile, "collectionId": id,
            "canCreate": write, "canRead": true, "canEdit": write});
        let (status, body) = h.post(&h.a, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

impl Harness {
    async fn jobs_call(
        &self,
        tenant: &T,
        method: Method,
        rest: &str,
        user: Uuid,
        attributes: Value,
    ) -> (StatusCode, Value) {
        let id = rest.split('/').nth(1);
        let mut data = json!({"type": "scheduled-jobs", "attributes": attributes});
        if let Some(id) = id {
            data["id"] = json!(id);
        }
        let path = format!("/{}/api/{rest}", tenant.slug);
        self.call(method, &path, tenant, Some(user), Some(json!({"data": data})))
            .await
    }

    async fn job_as(&self, tenant: &T, writer: Uuid, name: &str, run_as: &str) -> (StatusCode, Value) {
        let attributes =
            json!({"name": name, "jobType": AS_USER, "cron": "0 3 * * *", "active": false, "runAs": run_as});
        self.jobs_call(tenant, Method::POST, "scheduled-jobs", writer, attributes)
            .await
    }
}

fn not_permitted(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(body), "runAsNotPermitted", "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/runAs",
        "{body}"
    );
}

/// C17 (c) on create: a writer whose profile lacks a grant of the target's is refused; one whose
/// profile gives every grant passes; acting as oneself or a user of one's own profile passes.
#[sqlx::test(migrations = false)]
async fn creating_a_job_as_another_user_needs_their_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    as_user_type(&h, &h.a).await;
    job_author(&h).await;
    let builder = h.user(&h.a, "builder@tenant-a.example.com", "Job Author").await;
    h.user(&h.a, "peer@tenant-a.example.com", "Job Author").await;
    h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    // The check reads users' email and profile (spec p2/24 §1): a writer who cannot read users
    // writes no scheduled job, even one that runs as no user.
    let blind = h.blind_author("scheduled-jobs").await;
    let attributes = json!({"name": "blind", "jobType": AS_USER, "cron": "0 3 * * *", "active": false});
    let (status, body) = h
        .jobs_call(&h.a, Method::POST, "scheduled-jobs", blind, attributes)
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "MANAGE_WORKFLOWS without users read: {body}"
    );

    // Standard User holds VIEW_CREDENTIALS and data grants Job Author does not.
    let (status, body) = h
        .job_as(&h.a, builder, "as-member", "member@tenant-a.example.com")
        .await;
    not_permitted(status, &body);
    let (status, body) = h.job_as(&h.a, builder, "as-admin", "admin@tenant-a.example.com").await;
    not_permitted(status, &body);

    let (status, body) = h.job_as(&h.a, builder, "as-self", "builder@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.job_as(&h.a, builder, "as-peer", "PEER@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::CREATED, "the same profile always passes: {body}");
    let (status, body) = h
        .job_as(&h.a, h.a.admin, "admin-as-member", "member@tenant-a.example.com")
        .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "System Administrator covers Standard User: {body}"
    );
    // The admin's access comes from permissions, not object grants: it still covers a custom
    // profile's explicit object grants.
    let (status, body) = h
        .job_as(&h.a, h.a.admin, "admin-as-builder", "builder@tenant-a.example.com")
        .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "System Administrator covers Job Author: {body}"
    );
}

/// C17 (c) on later writes: changing `runAs`, activating, or any other edit of a row that runs
/// as a user the writer does not cover is refused; the admin who covers that user may.
#[sqlx::test(migrations = false)]
async fn every_edit_of_a_job_running_as_another_user_is_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    as_user_type(&h, &h.a).await;
    job_author(&h).await;
    let builder = h.user(&h.a, "builder@tenant-a.example.com", "Job Author").await;
    h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;

    let (status, body) = h.job_as(&h.a, builder, "mine", "builder@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mine = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .jobs_call(
            &h.a,
            Method::PATCH,
            &format!("scheduled-jobs/{mine}"),
            builder,
            json!({"runAs": "member@tenant-a.example.com"}),
        )
        .await;
    not_permitted(status, &body);

    let (status, body) = h.job_as(&h.a, h.a.admin, "theirs", "member@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let theirs = body["data"]["id"].as_str().unwrap().to_owned();
    for attributes in [json!({"active": true}), json!({"description": "renamed"})] {
        let (status, body) = h
            .jobs_call(
                &h.a,
                Method::PATCH,
                &format!("scheduled-jobs/{theirs}"),
                builder,
                attributes.clone(),
            )
            .await;
        not_permitted(status, &body);
        let (status, body) = h
            .jobs_call(
                &h.a,
                Method::PATCH,
                &format!("scheduled-jobs/{theirs}"),
                h.a.admin,
                attributes,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

/// Kn-dev spec p9/06 R15: `runAs` may act through any assignment its user holds, so the writer
/// covers every one's profile, not only the root's. A peer of the writer's own profile at the
/// root who also holds Standard User at a node is refused; without that assignment it passes.
#[sqlx::test(migrations = false)]
async fn covers_every_assignment_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    as_user_type(&h, &h.a).await;
    job_author(&h).await;
    let builder = h.user(&h.a, "builder@tenant-a.example.com", "Job Author").await;
    let peer = h.user(&h.a, "peer@tenant-a.example.com", "Job Author").await;
    let (status, body) = h.job_as(&h.a, builder, "before", "peer@tenant-a.example.com").await;
    assert_eq!(status, StatusCode::CREATED, "the same root profile passes: {body}");

    let t = &h.a;
    let kind = json!({"data": {"type": "org-node-types",
        "attributes": {"name": "region", "displayName": "Region", "allowedParents": ["root"]}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(t, "org-node-types"),
            t,
            Some(t.admin),
            Some(kind),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let north = json!({"data": {"type": "org-nodes", "attributes": {"name": "North", "nodeType": "region"},
        "relationships": {"parent": {"data": {"type": "org-nodes", "id": t.uuid()}}}}});
    let (status, body) = h
        .call(Method::POST, &api_path(t, "org-nodes"), t, Some(t.admin), Some(north))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let node = body["data"]["id"].as_str().unwrap().to_owned();
    h.tdb
        .run_as_platform(&format!(
            "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
             SELECT gen_random_uuid(), '{tenant}', '{peer}', '{node}', id FROM profile \
             WHERE tenant_id = '{tenant}' AND name = 'Standard User'",
            tenant = h.a.uuid()
        ))
        .await;
    let (status, body) = h.job_as(&h.a, builder, "after", "peer@tenant-a.example.com").await;
    not_permitted(status, &body);
}
