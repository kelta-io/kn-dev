//! Kn-dev spec p9/02 (assignments and tokens) on the core process as `serve` wires it: the
//! `org-assignments` rules (R2, R3, R6, R8, R9), the bound principal (R25, R26) and the PAT
//! binding (R24, R29). The spec names the hook tests `core_org_tree::assignments::it::…`; they
//! live here because only the core process has the migrations, the record gate and the hooks
//! wired together.

use core_identity_data::pats::RevokeReason;
use futures::StreamExt as _;
use kn_service::assertion::Binding;

use super::*;

const ASSIGNMENTS: &str = "org-assignments";

fn link(kind: &str, id: Uuid) -> Value {
    json!({"data": {"type": kind, "id": id}})
}

fn create(user: Uuid, node: Uuid, profile: Uuid) -> Value {
    json!({"data": {"type": ASSIGNMENTS, "relationships": {
        "user": link("users", user),
        "orgNode": link("org-nodes", node),
        "profile": link("profiles", profile)
    }}})
}

fn update(id: Uuid, attributes: Value, relationships: Value) -> Value {
    json!({"data": {"type": ASSIGNMENTS, "id": id, "attributes": attributes, "relationships": relationships}})
}

/// Whether `body` names `code` as its first error's code or anywhere in its errors.
fn names(body: &Value, code: &str) -> bool {
    body["errors"].to_string().contains(code)
}

impl Harness {
    /// A `region` node named `name` under `tenant`'s root (the type made on first use).
    pub(super) async fn region_node(&self, tenant: &T, name: &str) -> Uuid {
        let kind = json!({"data": {"type": "org-node-types",
            "attributes": {"name": "region", "displayName": "Region", "allowedParents": ["root"]}}});
        let path = api_path(tenant, "org-node-types?filter[name]=region");
        let (status, body) = self.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["data"].as_array().is_none_or(Vec::is_empty) {
            let (status, body) = self
                .call(
                    Method::POST,
                    &api_path(tenant, "org-node-types"),
                    tenant,
                    Some(tenant.admin),
                    Some(kind),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let node = json!({"data": {"type": "org-nodes",
            "attributes": {"name": name, "nodeType": "region"},
            "relationships": {"parent": link("org-nodes", tenant.uuid())}}});
        let (status, body) = self
            .call(
                Method::POST,
                &api_path(tenant, "org-nodes"),
                tenant,
                Some(tenant.admin),
                Some(node),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// `POST /api/org-assignments` as `writer`.
    pub(super) async fn assign(
        &self,
        tenant: &T,
        writer: Uuid,
        user: Uuid,
        node: Uuid,
        profile: Uuid,
    ) -> (StatusCode, Value) {
        let path = api_path(tenant, ASSIGNMENTS);
        self.call(
            Method::POST,
            &path,
            tenant,
            Some(writer),
            Some(create(user, node, profile)),
        )
        .await
    }

    /// `PATCH /api/org-assignments/{id}` as `writer`.
    pub(super) async fn change(
        &self,
        tenant: &T,
        writer: Uuid,
        id: Uuid,
        attributes: Value,
        relationships: Value,
    ) -> (StatusCode, Value) {
        let path = api_path(tenant, &format!("{ASSIGNMENTS}/{id}"));
        self.call(
            Method::PATCH,
            &path,
            tenant,
            Some(writer),
            Some(update(id, attributes, relationships)),
        )
        .await
    }

    /// `user`'s assignment at `node`, read as the platform.
    pub(super) async fn assignment_at(&self, tenant: &T, user: Uuid, node: Uuid) -> Option<(Uuid, Uuid, String)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "SELECT id, profile_id, status FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3",
        )
        .bind(tenant.uuid())
        .bind(user)
        .bind(node)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
    }

    pub(super) async fn root_of(&self, tenant: &T, user: Uuid) -> Uuid {
        self.assignment_at(tenant, user, tenant.uuid()).await.unwrap().0
    }

    /// `platform_user.profile_id`, the projection.
    async fn projected(&self, tenant: &T, user: Uuid) -> Option<Uuid> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2")
            .bind(tenant.uuid())
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// A signed request bound to `binding` instead of the subject's default.
    pub(super) async fn call_bound(
        &self,
        binding: Binding,
        method: Method,
        path: &str,
        tenant: &T,
        user: Uuid,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let path = &crate::testing::wire_path(self.registry.prefixes(), path);
        let body = body.map(|body| crate::testing::wire_body(self.registry.prefixes(), &body));
        let assertion = self.running.signer.bound(binding).for_request(
            crate::AUDIENCE,
            tenant.uuid(),
            Some(user),
            method.as_str(),
            path,
        );
        let mut request = self
            .http
            .request(method, self.running.url(path))
            .header(kn_service::assertion::HEADER, assertion);
        if let Some(body) = body {
            request = request
                .header("content-type", "application/vnd.api+json")
                .body(body.to_string());
        }
        read(request.send().await.unwrap()).await
    }

    /// A service profile (`delegation` too when asked), written as the platform.
    async fn service_profile(&self, tenant: &T, name: &str, delegation: bool) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO profile (id, tenant_id, name, is_system, service_principal, delegation, updated_at) \
             VALUES ($1, $2, $3, false, true, $4, now())",
        )
        .bind(id)
        .bind(tenant.uuid())
        .bind(name)
        .bind(delegation)
        .execute(&mut admin)
        .await
        .unwrap();
        id
    }
}

/// R1: a second assignment of a user at a node is `409 UNIQUE_VIOLATION` at the user's
/// relationship, naming both fields.
#[sqlx::test(migrations = false)]
async fn one_assignment_per_user_per_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let error = &body["errors"][0];
    assert_eq!(error["code"], "UNIQUE_VIOLATION", "{body}");
    assert_eq!(error["source"]["pointer"], "/data/relationships/user", "{body}");
    assert_eq!(error["meta"]["fields"], json!(["user", "orgNode"]), "{body}");
}

/// R2: a delegation profile is held by no assignment, and a service profile by no user but its
/// own service principal.
#[sqlx::test(migrations = false)]
async fn service_and_delegation_profiles_are_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let delegation = h.service_profile(t, "Delegation", true).await;
    let service = h.service_profile(t, "Service", false).await;
    let (status, body) = h.assign(t, t.admin, member, north, delegation).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        names(&body, core_org_tree::assignments::DELEGATION_NOT_ASSIGNABLE),
        "{body}"
    );
    let (status, body) = h.assign(t, t.admin, member, north, service).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(names(&body, core_org_tree::assignments::SERVICE_ASSIGNMENT), "{body}");
    assert_eq!(h.assignment_at(t, member, north).await, None);
}

/// R2: a service principal's assignment is its owner's alone, and it holds only its root.
#[sqlx::test(migrations = false)]
async fn service_principal_assignments_are_their_owners(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let profile = h.service_profile(t, "Module Principal", false).await;
    let principal = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO platform_user (id, tenant_id, user_type, status, updated_at) VALUES ($1, $2, 'SERVICE', 'ACTIVE', now())",
    )
    .bind(principal)
    .bind(t.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("SELECT kn_test.root_profile($1, $2, $3)")
        .bind(t.uuid())
        .bind(principal)
        .bind(profile)
        .execute(&mut admin)
        .await
        .unwrap();
    let root = h.root_of(t, principal).await;
    let (status, body) = h
        .change(t, t.admin, root, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "MANAGED_BY_MODULE", "{body}");
    let standard = h.profile(t, "Standard User").await;
    let (status, body) = h.assign(t, t.admin, principal, north, standard).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(h.assignment_at(t, principal, north).await, None);
    assert_eq!(h.assignment_at(t, principal, t.uuid()).await.unwrap().2, "ACTIVE");
}

/// R3, C2: a root row written without the identity guard is refused by the database; the users
/// write and the assignment write each change what the other reads.
#[sqlx::test(migrations = false)]
async fn a_root_write_takes_the_identity_guards(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let read_only = h.profile(t, "Read Only").await;
    let root = h.root_of(t, member).await;
    let scope = h.scope(t).await;
    // No guard: refused below every write path.
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = sqlx::query("UPDATE org_assignment SET profile_id = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(t.uuid())
        .bind(root)
        .bind(read_only)
        .execute(tx.conn())
        .await;
    assert!(refused.is_err(), "a root write without the guard");
    tx.rollback().await.unwrap();
    // With it, the projection follows.
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    tx.security_metadata_exclusive(t.id).await.unwrap();
    // A profile change of a user who has one may move an administrator: the users write's
    // early last-admin guard too.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("UPDATE org_assignment SET profile_id = $3 WHERE tenant_id = $1 AND id = $2")
        .bind(t.uuid())
        .bind(root)
        .bind(read_only)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(h.projected(t, member).await, Some(read_only));
    // An assignment write changes what users.profileId reads.
    let (status, body) = h
        .change(
            t,
            t.admin,
            root,
            json!({}),
            json!({"profile": link("profiles", standard)}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.get(&api_path(t, &format!("users/{member}")), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["relationships"]["profileId"]["data"]["id"],
        json!(standard),
        "{body}"
    );
    // A users write changes the root assignment.
    let (status, body) = h
        .patch(
            t,
            t.admin,
            "users",
            &member.to_string(),
            json!({"profileId": read_only}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (id, profile, _) = h.assignment_at(t, member, t.uuid()).await.unwrap();
    assert_eq!((id, profile), (root, read_only));
    // Null removes it.
    let (status, body) = h
        .patch(t, t.admin, "users", &member.to_string(), json!({"profileId": null}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.assignment_at(t, member, t.uuid()).await, None);
    assert_eq!(h.projected(t, member).await, None);
}

/// R6: a profile any assignment holds is not deleted, nor a node an assignment names.
#[sqlx::test(migrations = false)]
async fn a_profile_held_only_below_the_root_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h.post(t, t.admin, "profiles", json!({"name": "Regional"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let regional = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let (status, body) = h.assign(t, t.admin, member, north, regional).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.delete(t, t.admin, "profiles", &regional.to_string()).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "REFERENCED_RECORD"),
        "{body}"
    );
    let (status, body) = h.delete(t, t.admin, "org-nodes", &north.to_string()).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    let assignment = h.assignment_at(t, member, north).await.unwrap().0;
    let (status, body) = h.delete(t, t.admin, ASSIGNMENTS, &assignment.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.delete(t, t.admin, "profiles", &regional.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R8, C23: only a platform admin changes a platform-admin grant holder's root assignment.
#[sqlx::test(migrations = false)]
async fn a_tenant_admin_cannot_change_a_grant_holders_root_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let second = h.user(t, "second@tenant-a.example.com", "System Administrator").await;
    let standard = h.profile(t, "Standard User").await;
    let root = h.root_of(t, t.admin).await;
    let (status, body) = h
        .change(
            t,
            second,
            root,
            json!({}),
            json!({"profile": link("profiles", standard)}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(detail(&body), GRANT_HOLDER_DETAIL, "{body}");
    let (status, body) = h.delete(t, second, ASSIGNMENTS, &root.to_string()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // Another user's root is the tenant admin's to change.
    let member = h.user(t, "member@tenant-a.example.com", "System Administrator").await;
    let member_root = h.root_of(t, member).await;
    let (status, body) = h
        .change(
            t,
            second,
            member_root,
            json!({}),
            json!({"profile": link("profiles", standard)}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R8: suspending or removing the last platform admin's root assignment is `409
/// LAST_PLATFORM_ADMIN`; a suspended root counts for nothing (the projection reads null).
#[sqlx::test(migrations = false)]
async fn the_last_platform_admin_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let root = h.root_of(t, t.admin).await;
    let (status, body) = h
        .change(t, t.admin, root, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST), "{body}");
    let (status, body) = h.delete(t, t.admin, ASSIGNMENTS, &root.to_string()).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST), "{body}");
    assert_eq!(h.assignment_at(t, t.admin, t.uuid()).await.unwrap().2, "ACTIVE");
}

/// R8: a non-root assignment never counts toward the guards and never trips them.
#[sqlx::test(migrations = false)]
async fn a_non_root_assignment_does_not_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    // The grant holder's administrator assignment below the root does not keep the grant usable.
    let (status, body) = h.assign(t, t.admin, t.admin, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let root = h.root_of(t, t.admin).await;
    let (status, body) = h
        .change(t, t.admin, root, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, LAST), "{body}");
    // A tenant admin writes a grant holder's non-root assignment: C23 is the root's.
    let second = h.user(t, "second@tenant-a.example.com", "System Administrator").await;
    let below = h.assignment_at(t, t.admin, north).await.unwrap().0;
    let (status, body) = h
        .change(t, second, below, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.delete(t, second, ASSIGNMENTS, &below.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// The tenant's audit events of `event_types` as the writer stored them, (event type, target,
/// details), once `expected` arrived (15 s at most).
pub(super) async fn audited(
    h: &Harness,
    tenant: &T,
    event_types: &[&str],
    expected: usize,
) -> Vec<(String, Option<String>, Value)> {
    let mut admin = h.tdb.admin().await;
    let types: Vec<String> = event_types.iter().map(|t| (*t).to_owned()).collect();
    let mut rows = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_as::<_, (String, Option<String>, Value)>(
            "SELECT event_type, target_id, details FROM audit_event WHERE tenant_id = $1 AND event_type = ANY($2) \
             ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
        .bind(&types)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if rows.len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

/// R9: each write audits `org-assignment.*` and invalidates the user's principal.
#[sqlx::test(migrations = false)]
async fn each_write_audits_and_invalidates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let read_only = h.profile(t, "Read Only").await;
    let mut invals = h
        .nats
        .client()
        .subscribe(format!("kn.inval.principal.{member}"))
        .await
        .unwrap();
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let (status, body) = h
        .change(
            t,
            t.admin,
            id,
            json!({}),
            json!({"profile": link("profiles", read_only)}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.delete(t, t.admin, ASSIGNMENTS, &id.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let kinds = [
        "org-assignment.created",
        "org-assignment.updated",
        "org-assignment.deleted",
    ];
    let events = audited(&h, t, &kinds, 3).await;
    let events: Vec<_> = events
        .into_iter()
        .filter(|(_, target, _)| target.as_deref() == Some(&*id.to_string()))
        .collect();
    let seen: Vec<&str> = events.iter().map(|(kind, _, _)| kind.as_str()).collect();
    assert_eq!(seen, kinds, "{events:?}");
    assert_eq!(events[0].2["user"], json!(member), "{events:?}");
    assert_eq!(events[0].2["orgNode"], json!(north), "{events:?}");
    assert_eq!(events[1].2["fields"], json!(["profile"]), "{events:?}");
    for _ in 0..3 {
        tokio::time::timeout(Duration::from_secs(15), invals.next())
            .await
            .expect("a principal invalidation per write")
            .unwrap();
    }
}

/// R9: every assignment write bumps the user's epoch, a non-root one too.
#[sqlx::test(migrations = false)]
async fn every_write_bumps_the_user_epoch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let epoch = || async {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar::<_, i64>(
            "SELECT user_epoch FROM identity_user_security WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(t.uuid())
        .bind(member)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    let mut last = epoch().await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    assert!(epoch().await > last, "create");
    last = epoch().await;
    let (status, body) = h
        .change(t, t.admin, id, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(epoch().await > last, "update");
    last = epoch().await;
    let (status, body) = h.delete(t, t.admin, ASSIGNMENTS, &id.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(epoch().await > last, "delete");
}

/// R11: a sign-in records its assignment's use through core's internal route, as the app role
/// with no metadata guard: the stamp changes no authority, so it bumps no epoch.
#[sqlx::test(migrations = false)]
async fn a_use_is_recorded_and_bumps_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let read = || async {
        let mut admin = h.tdb.admin().await;
        sqlx::query_as::<_, (i64, bool)>(
            "SELECT s.user_epoch, a.last_used_at IS NOT NULL FROM identity_user_security s \
             JOIN org_assignment a ON a.tenant_id = s.tenant_id AND a.user_id = s.user_id \
             WHERE s.tenant_id = $1 AND a.id = $2",
        )
        .bind(t.uuid())
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    let (before, used) = read().await;
    assert!(!used, "not used yet");
    let path = format!("/internal/org-assignments/{}/{id}/uses", t.uuid());
    let (status, body) = h.internal(Method::POST, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        read().await,
        (before, true),
        "the use is stamped and the epoch is unchanged"
    );
    let path = format!("/internal/org-assignments/{}/{}/uses", t.uuid(), Uuid::now_v7());
    let (status, body) = h.internal(Method::POST, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// --- The bound principal (R25, R26) ---

/// R25: the principal read answers the assignment's profile; `?orgAssignment=` names it.
#[sqlx::test(migrations = false)]
async fn answers_the_assignment_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Read Only").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, member, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let path = format!("/internal/principals/{}/{member}?orgAssignment={below}", t.uuid());
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body.to_string();
    assert!(text.contains("MANAGE_USERS"), "the assignment's profile: {body}");
    let path = format!("/internal/principals/{}/{member}?orgAssignment=root", t.uuid());
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("MANAGE_USERS"), "the root's profile: {body}");
}

/// R25: an assignment that is not the user's live one answers no permissions.
#[sqlx::test(migrations = false)]
async fn without_an_assignment_answers_no_permissions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let other = h.user(t, "other@tenant-b.example.com", "System Administrator").await;
    let others = h.root_of(t, other).await;
    let path = format!("/internal/principals/{}/{member}?orgAssignment={others}", t.uuid());
    let (status, body) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert!(
        status == StatusCode::NOT_FOUND || !body.to_string().contains("API_ACCESS"),
        "another user's assignment grants nothing: {status} {body}"
    );
}

/// R25: the platform-admin bit needs the root binding.
#[sqlx::test(migrations = false)]
async fn platform_admin_needs_the_root_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.a;
    let north = h.region_node(t, "North").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, t.admin, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let me = api_path(t, "me");
    let (status, body) = h.get(&me, t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["platformAdmin"], json!(true), "{body}");
    let binding = Binding {
        node: north,
        assignment: below,
    };
    let (status, body) = h.call_bound(binding, Method::GET, &me, t, t.admin, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["platformAdmin"], json!(false), "{body}");
    assert_eq!(
        body["data"]["relationships"]["orgAssignment"]["data"]["id"],
        json!(below),
        "{body}"
    );
    assert_eq!(
        body["data"]["relationships"]["orgNode"]["data"]["id"],
        json!(north),
        "{body}"
    );
}

/// R26: the caller's profile is the bound assignment's. Read through `/api/me`'s permissions,
/// which a non-root binding may call (kn-dev spec p9/03 R35); `profiles` is a `root` collection, so
/// it is refused off the root (R36) whatever the profile.
#[sqlx::test(migrations = false)]
async fn profile_comes_from_the_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, member, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let me = format!("{}?include=permissions", api_path(t, "me"));
    let manages_users =
        |body: &Value| body["included"][0]["attributes"]["systemPermissions"]["MANAGE_USERS"] == json!(true);
    let (status, body) = h.get(&me, t, member).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!manages_users(&body), "at the root, Standard User: {body}");
    let binding = Binding {
        node: north,
        assignment: below,
    };
    let (status, body) = h.call_bound(binding, Method::GET, &me, t, member, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(manages_users(&body), "at North, System Administrator: {body}");
    // Kn-dev spec p9/07: `users` is a node admin's directory below the root; `profiles` stays
    // root-only.
    let profiles = api_path(t, "profiles");
    let (status, body) = h.call_bound(binding, Method::GET, &profiles, t, member, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("ORG_NODE_NOT_ENFORCED"), "{body}");
}

/// R26: a re-created assignment has another id; a token bound to the old one is refused.
#[sqlx::test(migrations = false)]
async fn a_recreated_assignment_is_not_the_old_one(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let old = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let (status, body) = h.delete(t, t.admin, ASSIGNMENTS, &old.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let new = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    assert_ne!(old, new);
    let me = api_path(t, "me");
    let stale = Binding {
        node: north,
        assignment: old,
    };
    let (status, body) = h.call_bound(stale, Method::GET, &me, t, member, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let live = Binding {
        node: north,
        assignment: new,
    };
    let (status, body) = h.call_bound(live, Method::GET, &me, t, member, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R26, R30: a suspended node refuses the assignments below it on the next request.
#[sqlx::test(migrations = false)]
async fn a_suspended_node_is_refused_at_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let standard = h.profile(t, "Standard User").await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let me = api_path(t, "me");
    let binding = Binding {
        node: north,
        assignment: below,
    };
    let (status, body) = h.call_bound(binding, Method::GET, &me, t, member, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .patch(
            t,
            t.admin,
            "org-nodes",
            &north.to_string(),
            json!({"status": "SUSPENDED"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.call_bound(binding, Method::GET, &me, t, member, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

// --- PATs (R24, R29) ---

fn mint(name: &str) -> Value {
    let expires = (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24)).to_string();
    json!({"data": {"type": "personal-access-tokens", "attributes": {"name": name, "expiresAt": expires}}})
}

/// The PAT row's binding and whether it is revoked, (node, assignment, revoked), read as the
/// platform.
async fn pat_binding(h: &Harness, tenant: &T, id: &str) -> (Option<Uuid>, Option<Uuid>, bool) {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT org_node_id, org_assignment_id, revoked_at IS NOT NULL FROM personal_access_token WHERE tenant_id = $1 AND id = $2::uuid",
    )
    .bind(tenant.uuid())
    .bind(crate::testing::parse_any(id).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

/// R24: a self-service PAT is bound to the assignment that minted it. `POST /api/me/tokens` is
/// `self` (kn-dev spec p9/04 §5 Q2, R18), so a person bound below the root mints one bound there;
/// at the root it binds the root assignment.
#[sqlx::test(migrations = false)]
async fn a_pat_is_bound_to_the_minting_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, t.admin, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let path = format!("/{}/api/me/tokens", t.slug);
    let binding = Binding {
        node: north,
        assignment: below,
    };
    let (status, body) = h
        .call_bound(binding, Method::POST, &path, t, t.admin, Some(mint("north")))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(pat_binding(&h, t, &id).await, (Some(north), Some(below), false));
    let (status, body) = h.call(Method::POST, &path, t, Some(t.admin), Some(mint("root"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let root = h.root_of(t, t.admin).await;
    assert_eq!(pat_binding(&h, t, &id).await, (Some(t.uuid()), Some(root), false));
}

/// R24: the admin route binds the root, or an assignment of the owner it names.
#[sqlx::test(migrations = false)]
async fn the_admin_route_binds_an_assignment_of_the_owner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "System Administrator").await;
    let standard = h.profile(t, "Standard User").await;
    let (status, body) = h.assign(t, t.admin, member, north, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let path = format!("/{}/api/admin/users/{member}/tokens", t.slug);
    let mut named = mint("north");
    named["data"]["relationships"] = json!({"orgAssignment": link(ASSIGNMENTS, below)});
    let (status, body) = h.call(Method::POST, &path, t, Some(t.admin), Some(named)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(pat_binding(&h, t, &id).await, (Some(north), Some(below), false));
    let (status, body) = h.call(Method::POST, &path, t, Some(t.admin), Some(mint("root"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let root = h.root_of(t, member).await;
    assert_eq!(pat_binding(&h, t, &id).await, (Some(t.uuid()), Some(root), false));
    // Body wire IDs are checked at their linkage pointer before assignment ownership is
    // resolved. An exact bare or wrong-prefix assignment must not mint a token.
    let owner_wire = h.registry.prefixes().wire("users", &member.to_string());
    let exact_path = format!("/{}/api/admin/users/{owner_wire}/tokens", t.slug);
    for (invalid, reason) in [
        (below.to_string(), "bareUuid"),
        (h.registry.prefixes().wire("users", &below.to_string()), "wrongIdPrefix"),
        ("bad-id".into(), "malformed"),
    ] {
        let mut named = mint("invalid");
        named["data"]["relationships"] = json!({"orgAssignment":{"data":{"type":ASSIGNMENTS,"id":invalid}}});
        let (status, bad) = read(
            h.send_exact(Method::POST, &exact_path, t, Some(t.admin), Some(named))
                .await,
        )
        .await;
        assert_eq!((status, code(&bad)), (StatusCode::BAD_REQUEST, "INVALID_ID"));
        assert_eq!(
            bad["errors"][0]["source"]["pointer"],
            "/data/relationships/orgAssignment/data/id"
        );
        assert_eq!(bad["errors"][0]["meta"]["reason"], reason);
        assert_eq!(bad["errors"][0]["meta"]["expectedPrefix"], "oas");
    }
    // Another user's assignment is not the owner's.
    let admins = h.root_of(t, t.admin).await;
    let mut foreign = mint("foreign");
    foreign["data"]["relationships"] = json!({"orgAssignment": link(ASSIGNMENTS, admins)});
    let (status, body) = h.call(Method::POST, &path, t, Some(t.admin), Some(foreign)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/relationships/orgAssignment"),
        "{body}"
    );
}

/// R29: removing or suspending the assignment revokes its PATs; a re-created one revives none.
#[sqlx::test(migrations = false)]
async fn removing_the_assignment_revokes_its_pats(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "System Administrator").await;
    let standard = h.profile(t, "Standard User").await;
    let path = format!("/{}/api/admin/users/{member}/tokens", t.slug);
    let mut pats = Vec::new();
    for _ in 0..2 {
        let (status, body) = h.assign(t, t.admin, member, north, standard).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let below = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
        let mut named = mint("north");
        named["data"]["relationships"] = json!({"orgAssignment": link(ASSIGNMENTS, below)});
        let (status, body) = h.call(Method::POST, &path, t, Some(t.admin), Some(named)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        pats.push((below, body["data"]["id"].as_str().unwrap().to_owned()));
        if pats.len() == 1 {
            let (status, body) = h.delete(t, t.admin, ASSIGNMENTS, &below.to_string()).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        }
    }
    assert!(pat_binding(&h, t, &pats[0].1).await.2, "removed");
    assert!(
        !pat_binding(&h, t, &pats[1].1).await.2,
        "the re-created assignment's own PAT is live"
    );
    let (status, body) = h
        .change(t, t.admin, pats[1].0, json!({"status": "SUSPENDED"}), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(pat_binding(&h, t, &pats[1].1).await.2, "suspended");
    let (status, body) = h
        .change(t, t.admin, pats[1].0, json!({"status": "ACTIVE"}), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(pat_binding(&h, t, &pats[1].1).await.2, "a resume revives nothing");
    let events = revoke_events(&h, t).await;
    for reason in [RevokeReason::AssignmentRemoved, RevokeReason::AssignmentSuspended] {
        assert!(events.contains(&format!("\"{}\"", reason.as_str())), "{events}");
    }
}

/// The `pat.revoked` audit details of `tenant`, as one text, once `expected` arrived.
async fn revoke_events(h: &Harness, tenant: &T) -> String {
    let rows = audited(h, tenant, &["pat.revoked"], 2).await;
    rows.iter()
        .map(|(_, _, details)| details.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}
