//! Kn-dev spec p9/07 (delegated node administration) on the core process as `serve` wires it.

use kn_service::assertion::Binding;

use super::*;

const INVITATIONS: &str = "org-node-invitations";

fn invitation(email: &str, node: Uuid, profile: Uuid) -> Value {
    json!({"data": {"type": INVITATIONS,
    "attributes": {"email": email, "firstName": "Invited"},
    "relationships": {
        "orgNode": {"data": {"type": "org-nodes", "id": node}},
        "profile": {"data": {"type": "profiles", "id": profile}}
    }}})
}

/// R23: an inviter's invitations past `org-tree.invitations.max-per-hour` in the last hour are
/// `429 INVITATION_LIMIT_EXCEEDED` with `Retry-After`, and nothing is written. R20, R21: each
/// accepted invitation answers `202` naming its user and assignment.
#[sqlx::test(migrations = false)]
async fn invitations_are_rate_limited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = admin_path(&h.a, &format!("tenants/{}/setting-values", h.b.uuid()));
    let limit = json!({"data": {"type": "setting-values", "attributes": {
        "key": "org-tree.invitations.max-per-hour", "scope": "tenant", "value": 2}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(limit)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let node = h.region_node(&h.b, "east").await;
    let profile = h.profile(&h.b, "Standard User").await;
    let invite = api_path(&h.b, INVITATIONS);
    for n in 0..2 {
        let email = format!("invited-{n}@tenant-b.example.com");
        let (status, body) = h
            .call(
                Method::POST,
                &invite,
                &h.b,
                Some(h.b.admin),
                Some(invitation(&email, node, profile)),
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        assert_eq!(body["data"]["type"], INVITATIONS);
        assert!(
            body["data"]["relationships"]["user"]["data"]["id"].is_string(),
            "{body}"
        );
        assert!(
            body["data"]["relationships"]["orgAssignment"]["data"]["id"].is_string(),
            "{body}"
        );
    }
    let response = h
        .send(
            Method::POST,
            &invite,
            &h.b,
            Some(h.b.admin),
            Some(invitation("invited-2@tenant-b.example.com", node, profile)),
        )
        .await;
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u32>().ok());
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["errors"][0]["code"], "INVITATION_LIMIT_EXCEEDED", "{body}");
    assert!(
        retry_after.is_some_and(|secs| (1..=3600).contains(&secs)),
        "{retry_after:?}"
    );

    let mut admin = h.tdb.admin().await;
    let (invitations, users): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM org_node_invitation WHERE tenant_id = $1), \
                (SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND email LIKE 'invited-%')",
    )
    .bind(h.b.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((invitations, users), (2, 2), "the refused invitation wrote nothing");
}

/// R5: `assignableProfiles` is sorted and deduplicated on write; an unknown name is `400` at its
/// index; a listed profile cannot be deleted (`409 IN_USE`, G2 through `x-kn-ref`). R8 at the
/// root lists every profile but service and delegation profiles, `name` and `description` only,
/// sorted by name.
#[sqlx::test(migrations = false)]
async fn assignable_profiles_are_a_checked_set(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.post(&h.b, h.b.admin, "profiles", json!({"name": "Member"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let member = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "profiles",
            json!({"name": "Lead", "assignableProfiles": ["Member", "Standard User", "Member"]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["attributes"]["assignableProfiles"],
        json!(["Member", "Standard User"]),
        "sorted and deduplicated"
    );
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "profiles",
            json!({"name": "Odd", "assignableProfiles": ["Nobody"]}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let pointer = body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default();
    assert!(pointer.starts_with("/data/attributes/assignableProfiles"), "{body}");

    let (status, body) = h
        .call(
            Method::DELETE,
            &api_path(&h.b, &format!("profiles/{member}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE", "{body}");
    assert!(body["errors"][0]["meta"].to_string().contains("profiles"), "{body}");

    let (status, body) = h
        .get(&api_path(&h.b, "assignable-profiles?page[size]=200"), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    let names: Vec<&str> = rows.iter().filter_map(|r| r["attributes"]["name"].as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "sorted by name");
    assert!(names.contains(&"Lead") && names.contains(&"Member"), "{body}");
    for row in rows {
        let mut keys: Vec<&String> = row["attributes"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["description", "name"], "{row}");
    }
}

/// The tree and people of the node-admin cases in tenant `b`: root → North → North-1, and South;
/// a `Member` profile (`API_ACCESS`), a `Lead` profile (`API_ACCESS`, `MANAGE_USERS`,
/// `MANAGE_ORG_TREE`, `VIEW_SETUP`, ceiling `["Member"]`), a lead bound at North, a member at
/// North-1 and an outsider at South.
pub(super) struct Tree {
    pub(super) north: Uuid,
    pub(super) north_1: Uuid,
    pub(super) south: Uuid,
    pub(super) member_profile: Uuid,
    pub(super) lead_profile: Uuid,
    pub(super) lead: Uuid,
    pub(super) at_north: Binding,
    pub(super) member: Uuid,
    pub(super) member_at_north_1: Uuid,
    pub(super) outsider: Uuid,
}

fn id_in(body: &Value) -> Uuid {
    crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
}

fn ids(body: &Value) -> Vec<Uuid> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| crate::testing::parse_any(row["id"].as_str().unwrap()).unwrap())
        .collect()
}

async fn granted(h: &Harness, name: &str, permissions: &[&str], ceiling: Value) -> Uuid {
    let t = &h.b;
    let (status, body) = h
        .post(
            t,
            t.admin,
            "profiles",
            json!({"name": name, "assignableProfiles": ceiling}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = id_in(&body);
    for permission in permissions {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    profile
}

impl Tree {
    pub(super) async fn new(h: &Harness) -> Self {
        let t = &h.b;
        let north = h.region_node(t, "North").await;
        let south = h.region_node(t, "South").await;
        let kind = json!({"data": {"type": "org-node-types",
            "attributes": {"name": "branch", "displayName": "Branch", "allowedParents": ["region"]}}});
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
        let child = json!({"data": {"type": "org-nodes",
            "attributes": {"name": "North-1", "nodeType": "branch"},
            "relationships": {"parent": {"data": {"type": "org-nodes", "id": north}}}}});
        let (status, body) = h
            .call(Method::POST, &api_path(t, "org-nodes"), t, Some(t.admin), Some(child))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let north_1 = id_in(&body);

        let member_profile = granted(h, "Member", &["API_ACCESS"], json!([])).await;
        let lead_profile = granted(
            h,
            "Lead",
            &["API_ACCESS", "MANAGE_USERS", "MANAGE_ORG_TREE", "VIEW_SETUP"],
            json!(["Member"]),
        )
        .await;

        let lead = h.user(t, "lead@tenant-b.example.com", "Member").await;
        let (status, body) = h.assign(t, t.admin, lead, north, lead_profile).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let at_north = Binding {
            node: north,
            assignment: id_in(&body),
        };
        let member = h.user(t, "member@tenant-b.example.com", "Member").await;
        let (status, body) = h.assign(t, t.admin, member, north_1, member_profile).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let member_at_north_1 = id_in(&body);
        let outsider = h.user(t, "outsider@tenant-b.example.com", "Member").await;
        let (status, body) = h.assign(t, t.admin, outsider, south, member_profile).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        let tree = Self {
            north,
            north_1,
            south,
            member_profile,
            lead_profile,
            lead,
            at_north,
            member,
            member_at_north_1,
            outsider,
        };
        // The bundle with the new profiles reaches the process.
        let path = format!("{}?include=permissions", api_path(t, "me"));
        for _ in 0..200 {
            let (status, body) = tree.call(h, Method::GET, &path, None).await;
            if status == StatusCode::OK
                && body["included"][0]["attributes"]["systemPermissions"]["MANAGE_USERS"] == json!(true)
            {
                return tree;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the lead's permissions never converged");
    }

    /// A request of the lead bound at North.
    pub(super) async fn call(
        &self,
        h: &Harness,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        h.call_bound(self.at_north, method, path, &h.b, self.lead, body).await
    }
}

/// R11, R13: a node admin reads its own node and below, never a node out of reach (`404`).
#[sqlx::test(migrations = false)]
async fn node_reads_follow_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let (status, body) = tree
        .call(&h, Method::GET, &api_path(t, "org-nodes?page[size]=200"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = ids(&body);
    assert!(seen.contains(&tree.north) && seen.contains(&tree.north_1), "{body}");
    assert!(!seen.contains(&tree.south) && !seen.contains(&t.uuid()), "{body}");
    let (status, body) = tree
        .call(
            &h,
            Method::GET,
            &api_path(t, &format!("org-nodes/{}", tree.south)),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // R11: the binding node itself is not below.
    let rename = json!({"data": {"type": "org-nodes", "id": tree.north, "attributes": {"name": "N"}}});
    let (status, body) = tree
        .call(
            &h,
            Method::PATCH,
            &api_path(t, &format!("org-nodes/{}", tree.north)),
            Some(rename),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], "ORG_NODE_NOT_BELOW", "{body}");
    // R10, R11: a node out of reach is not found to a write either; nothing changes.
    let south = api_path(t, &format!("org-nodes/{}", tree.south));
    let rename = json!({"data": {"type": "org-nodes", "id": tree.south, "attributes": {"name": "Taken"}}});
    let (status, body) = tree.call(&h, Method::PATCH, &south, Some(rename)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = tree.call(&h, Method::DELETE, &south, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = h.call(Method::GET, &south, t, Some(t.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["name"], "South", "{body}");
}

/// R14: assignments are read in the binding's subtree and, for the caller's own user, at every
/// node; another user's assignment out of reach is not served.
#[sqlx::test(migrations = false)]
async fn assignments_are_reach_policied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let (status, body) = tree
        .call(&h, Method::GET, &api_path(t, "org-assignments?page[size]=200"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = ids(&body);
    let lead_root = h.root_of(t, tree.lead).await;
    let outsider_root = h.root_of(t, tree.outsider).await;
    assert!(seen.contains(&tree.member_at_north_1), "below: {body}");
    assert!(seen.contains(&tree.at_north.assignment), "at the binding: {body}");
    assert!(seen.contains(&lead_root), "the caller's own at the root: {body}");
    assert!(!seen.contains(&outsider_root), "another user's root: {body}");
    let mut admin = h.tdb.admin().await;
    let at_south: Uuid =
        sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3")
            .bind(t.uuid())
            .bind(tree.outsider)
            .bind(tree.south)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(!seen.contains(&at_south), "South: {body}");
}

/// R17, R18: the directory lists the users with a live assignment in the subtree, with the
/// directory's fields only; a user only out of reach is not served.
#[sqlx::test(migrations = false)]
async fn the_directory_is_the_subtree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let (status, body) = tree
        .call(&h, Method::GET, &api_path(t, "users?page[size]=200"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = ids(&body);
    assert!(seen.contains(&tree.member) && seen.contains(&tree.lead), "{body}");
    assert!(!seen.contains(&tree.outsider) && !seen.contains(&t.admin), "{body}");
    let (status, body) = tree
        .call(&h, Method::GET, &api_path(t, &format!("users/{}", tree.outsider)), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // R16: a write to a user outside the directory is not found either, never USER_NOT_OWNED.
    let rename = json!({"data": {"type": "users", "id": tree.outsider, "attributes": {"firstName": "Nope"}}});
    let (status, body) = tree
        .call(
            &h,
            Method::PATCH,
            &api_path(t, &format!("users/{}", tree.outsider)),
            Some(rename),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (_, body) = h
        .call(
            Method::GET,
            &api_path(t, &format!("users/{}", tree.outsider)),
            t,
            Some(t.admin),
            None,
        )
        .await;
    assert_ne!(body["data"]["attributes"]["firstName"], "Nope", "{body}");
}

/// R5, R6, R7: a node admin assigns a listed profile below its node, never one outside its
/// ceiling, never at its own node for itself.
#[sqlx::test(migrations = false)]
async fn the_ceiling_bounds_a_grant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    // R11: the lead makes North-2 below its node.
    let child = json!({"data": {"type": "org-nodes",
        "attributes": {"name": "North-2", "nodeType": "branch"},
        "relationships": {"parent": {"data": {"type": "org-nodes", "id": tree.north}}}}});
    let (status, body) = tree
        .call(&h, Method::POST, &api_path(t, "org-nodes"), Some(child))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let north_2 = id_in(&body);
    let path = api_path(t, "org-assignments");
    let body = |profile: Uuid| {
        json!({"data": {"type": "org-assignments", "relationships": {
            "user": {"data": {"type": "users", "id": tree.member}},
            "orgNode": {"data": {"type": "org-nodes", "id": north_2}},
            "profile": {"data": {"type": "profiles", "id": profile}}}}})
    };
    let (status, refused) = tree.call(&h, Method::POST, &path, Some(body(tree.lead_profile))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "PROFILE_NOT_ASSIGNABLE", "{refused}");
    assert_eq!(
        refused["errors"][0]["source"]["pointer"], "/data/relationships/profile",
        "{refused}"
    );
    let (status, body) = tree
        .call(&h, Method::POST, &path, Some(body(tree.member_profile)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // R3: never at the binding node.
    let at_north = json!({"data": {"type": "org-assignments", "relationships": {
        "user": {"data": {"type": "users", "id": tree.member}},
        "orgNode": {"data": {"type": "org-nodes", "id": tree.north}},
        "profile": {"data": {"type": "profiles", "id": tree.member_profile}}}}});
    let (status, body) = tree.call(&h, Method::POST, &path, Some(at_north)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], "ORG_NODE_NOT_BELOW", "{body}");
    // R4: never its own assignment.
    let own = json!({"data": {"type": "org-assignments", "id": tree.at_north.assignment,
        "attributes": {"status": "SUSPENDED"}}});
    let (status, body) = tree
        .call(
            &h,
            Method::PATCH,
            &api_path(t, &format!("org-assignments/{}", tree.at_north.assignment)),
            Some(own),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], "NODE_ADMIN_SELF", "{body}");
}

/// R12, R15: a node admin's suspension records its node; a node admin below that node cannot
/// undo it, the one who made it (and the root) can.
#[sqlx::test(migrations = false)]
async fn a_suspension_is_undone_from_above_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let path = api_path(t, &format!("org-assignments/{}", tree.member_at_north_1));
    let status_of = |value: &str| {
        json!({"data": {"type": "org-assignments", "id": tree.member_at_north_1,
            "attributes": {"status": value}}})
    };
    let (status, body) = tree.call(&h, Method::PATCH, &path, Some(status_of("SUSPENDED"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut admin = h.tdb.admin().await;
    let stamp: Option<Uuid> =
        sqlx::query_scalar("SELECT suspended_by_node FROM org_assignment WHERE tenant_id = $1 AND id = $2")
            .bind(t.uuid())
            .bind(tree.member_at_north_1)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(stamp, Some(tree.north));

    // A second lead, bound at North-1, is below the stamp.
    let low = h.user(t, "low-lead@tenant-b.example.com", "Member").await;
    let (status, body) = h.assign(t, t.admin, low, tree.north_1, tree.lead_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_north_1 = Binding {
        node: tree.north_1,
        assignment: id_in(&body),
    };
    let (status, body) = h
        .call_bound(at_north_1, Method::PATCH, &path, t, low, Some(status_of("ACTIVE")))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = tree.call(&h, Method::PATCH, &path, Some(status_of("ACTIVE"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R22: an invitation writes its receipt (the user's generation and the inviter's credential) and
/// queues `identity.invitation-requested` with the origin `NODE_INVITATION` and the invitation's
/// id as the operation; `GET /internal/tenants/{tenantId}/org-node-invitations/{id}` answers it
/// with the node's name behind `KN_INTERNAL_TOKEN`, `404` for another tenant or id, `401`
/// without the token.
pub(crate) async fn internal_org_node_invitation_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let node = h.region_node(&h.b, "east").await;
    let profile = h.profile(&h.b, "Standard User").await;
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, INVITATIONS),
            &h.b,
            Some(h.b.admin),
            Some(invitation("receipt@tenant-b.example.com", node, profile)),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let id = id_in(&body);
    let user: Uuid = body["data"]["relationships"]["user"]["data"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let mut admin = h.tdb.admin().await;
    let payload: Vec<u8> =
        sqlx::query_scalar("SELECT payload FROM outbox WHERE tenant_id = $1 AND kind = $2 ORDER BY seq DESC LIMIT 1")
            .bind(h.b.uuid())
            .bind(format!("kn.identity.invitation-requested.{}", h.b.uuid()))
            .fetch_one(&mut admin)
            .await
            .unwrap();
    let event: Value = serde_json::from_slice(&payload).unwrap();
    let event = &event["payload"];
    assert_eq!(event["origin"], "NODE_INVITATION", "{event}");
    assert_eq!(event["operationId"], json!(id), "{event}");
    assert_eq!(event["userId"], json!(user), "{event}");
    assert_eq!(event["initiator"]["credentialKind"], "OIDC", "{event}");

    let path = format!("/internal/tenants/{}/org-node-invitations/{id}", h.b.uuid());
    let (status, read) = h.internal(Method::GET, &path, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["schemaVersion"], 1);
    assert_eq!(read["id"], json!(id));
    assert_eq!(read["userId"], json!(user));
    assert_eq!(read["orgNodeId"], json!(node));
    assert_eq!(read["orgNodeName"], "east", "{read}");
    assert_eq!(read["userType"], "INTERNAL");
    assert_eq!(read["existingUser"], false, "the invitation created the user: {read}");
    assert_eq!(read["origin"], "NODE_INVITATION");
    assert_eq!(read["subjectGeneration"], event["subjectGeneration"]);
    assert_eq!(read["initiator"], event["initiator"]);
    let observed: jiff::Timestamp = read["observedAt"].as_str().unwrap().parse().unwrap();
    let expires: jiff::Timestamp = read["expiresAt"].as_str().unwrap().parse().unwrap();
    assert_eq!(expires.duration_since(observed), jiff::SignedDuration::from_secs(30));

    let other = format!("/internal/tenants/{}/org-node-invitations/{id}", h.a.uuid());
    assert_eq!(
        h.internal(Method::GET, &other, Some(TOKEN), None).await.0,
        StatusCode::NOT_FOUND
    );
    let unknown = format!(
        "/internal/tenants/{}/org-node-invitations/{}",
        h.b.uuid(),
        Uuid::now_v7()
    );
    assert_eq!(
        h.internal(Method::GET, &unknown, Some(TOKEN), None).await.0,
        StatusCode::NOT_FOUND
    );
    let malformed = format!("/internal/tenants/{}/org-node-invitations/nope", h.b.uuid());
    assert_eq!(
        h.internal(Method::GET, &malformed, Some(TOKEN), None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.internal(Method::GET, &path, None, None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// A setting value of `key` at `node` (`None`: the tenant scope).
fn setting_value(key: &str, node: Option<Uuid>, value: Value) -> Value {
    match node {
        Some(node) => json!({"data": {"type": "setting-values",
            "attributes": {"key": key, "scope": "org-node", "value": value},
            "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": node}}}}}),
        None => json!({"data": {"type": "setting-values",
            "attributes": {"key": key, "scope": "tenant", "value": value}}}),
    }
}

fn first_error(body: &Value) -> (&str, &str) {
    (
        body["errors"][0]["code"].as_str().unwrap_or_default(),
        body["errors"][0]["source"]["pointer"]
            .as_str()
            .or_else(|| body["errors"][0]["source"]["parameter"].as_str())
            .unwrap_or_default(),
    )
}

impl Tree {
    /// Gives the lead's profile `CUSTOMIZE_APPLICATION`, the branding keys' write permission, and
    /// waits for the bundle that carries it.
    async fn brands(&self, h: &Harness) {
        let t = &h.b;
        let grant = json!({"profileId": self.lead_profile, "permissionName": "CUSTOMIZE_APPLICATION"});
        let (status, body) = h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let path = format!("{}?include=permissions", api_path(t, "me"));
        for _ in 0..200 {
            let (status, body) = self.call(h, Method::GET, &path, None).await;
            if status == StatusCode::OK
                && body["included"][0]["attributes"]["systemPermissions"]["CUSTOMIZE_APPLICATION"] == json!(true)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the lead's CUSTOMIZE_APPLICATION never converged");
    }

    /// `POST /api/admin/setting-values` as the lead bound at North.
    async fn put(&self, h: &Harness, key: &str, node: Option<Uuid>, value: Value) -> (StatusCode, Value) {
        let path = admin_path(&h.b, "setting-values");
        self.call(h, Method::POST, &path, Some(setting_value(key, node, value)))
            .await
    }
}

/// `POST /api/admin/setting-values` as the root admin: the value's id.
async fn root_value(h: &Harness, key: &str, node: Option<Uuid>, value: Value) -> Uuid {
    let t = &h.b;
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(t, "setting-values"),
            t,
            Some(t.admin),
            Some(setting_value(key, node, value)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    id_in(&body)
}

/// A theme named `name` in tenant `b`: its id.
async fn theme(h: &Harness, name: &str) -> String {
    let t = &h.b;
    let row = json!({"name": name, "displayName": format!("Theme {name}"), "tokens": super::node_settings::tokens()});
    let (status, body) = h.post(t, t.admin, "ui-themes", row).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    id_in(&body).to_string()
}

/// R29: a node admin writes `org-node` values of marked keys at its own node and below, with the
/// key's write permission; every other scope, key and node is refused, and it reads only what it
/// may write.
#[sqlx::test(migrations = false)]
async fn a_node_admin_brands_its_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    // Check 4: the key's write permission on the bound profile.
    let (status, body) = tree.put(&h, "ui.brand.name", Some(tree.north), json!("North")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    tree.brands(&h).await;
    // The binding node (R3's one exception) and below.
    let (status, body) = tree.put(&h, "ui.brand.name", Some(tree.north), json!("North")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_north = id_in(&body);
    let (status, body) = tree
        .put(&h, "ui.brand.name", Some(tree.north_1), json!("North one"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at_north_1 = id_in(&body);
    // Out of reach: a sibling, the root, an unknown node.
    for node in [tree.south, t.uuid(), Uuid::now_v7()] {
        let (status, body) = tree.put(&h, "ui.brand.name", Some(node), json!("x")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            first_error(&body),
            ("orgNodeNotInReach", "/data/relationships/orgNodeId"),
            "{body}"
        );
    }
    // Another scope, an unmarked key (held permission, org-node scope): `403`, reason nodeAdmin.
    for (key, node) in [("ui.brand.name", None), ("notify.from.name", Some(tree.north_1))] {
        let (status, body) = tree.put(&h, key, node, json!("x")).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{key}: {body}");
        assert_eq!(body["errors"][0]["meta"]["reason"], "nodeAdmin", "{key}: {body}");
    }
    // A key without the org-node scope is refused before (check 3).
    let (status, body) = tree
        .put(&h, "query.page-size.default", Some(tree.north_1), json!(20))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Reads: its own values only; a sibling's and the tenant's are not found.
    let at_south = root_value(&h, "ui.brand.name", Some(tree.south), json!("South")).await;
    let tenant = root_value(&h, "ui.brand.name", None, json!("Tenant")).await;
    let (status, body) = tree.call(&h, Method::GET, &admin_path(t, "setting-values"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut seen = ids(&body);
    seen.sort();
    let mut mine = vec![at_north, at_north_1];
    mine.sort();
    assert_eq!(seen, mine, "{body}");
    for hidden in [at_south, tenant] {
        let path = admin_path(t, &format!("setting-values/{hidden}"));
        let (status, body) = tree.call(&h, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let patch = json!({"data": {"type": "setting-values", "id": hidden, "attributes": {"value": "Mine"}}});
        let (status, body) = tree.call(&h, Method::PATCH, &path, Some(patch)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let (status, body) = tree.call(&h, Method::DELETE, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }
    // Its own: updated, deleted.
    let path = admin_path(t, &format!("setting-values/{at_north_1}"));
    let patch = json!({"data": {"type": "setting-values", "id": at_north_1, "attributes": {"value": "N1"}}});
    let (status, body) = tree.call(&h, Method::PATCH, &path, Some(patch)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["value"], "N1", "{body}");
    let (status, body) = tree.call(&h, Method::DELETE, &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The root's answers are unchanged.
    let (status, body) = h
        .call(
            Method::GET,
            &admin_path(t, &format!("setting-values/{at_south}")),
            t,
            Some(t.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["value"], "South", "{body}");
}

/// R29, R30: a key with `nodeAdminChoices` takes only a name the provider placed at the node
/// (`400 notAChoice`); `null` is always allowed.
#[sqlx::test(migrations = false)]
async fn a_value_outside_the_choices_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    tree.brands(&h).await;
    theme(&h, "north-blue").await;
    theme(&h, "south-red").await;
    // Nothing placed: no theme is a choice.
    let (status, body) = tree
        .put(&h, "ui.theme.active", Some(tree.north_1), json!("north-blue"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(first_error(&body), ("notAChoice", "/data/attributes/value"), "{body}");
    // The provider places north-blue at North; South's theme stays out.
    root_value(&h, "ui.theme.choices", Some(tree.north), json!(["north-blue"])).await;
    root_value(&h, "ui.theme.choices", Some(tree.south), json!(["south-red"])).await;
    let (status, body) = tree
        .put(&h, "ui.theme.active", Some(tree.north_1), json!("south-red"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(first_error(&body), ("notAChoice", "/data/attributes/value"), "{body}");
    let (status, body) = tree
        .put(&h, "ui.theme.active", Some(tree.north_1), json!("north-blue"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = id_in(&body);
    // An update is judged the same way; null clears the pick.
    let path = admin_path(&h.b, &format!("setting-values/{id}"));
    let patch = |value: Value| json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
    let (status, body) = tree
        .call(&h, Method::PATCH, &path, Some(patch(json!("south-red"))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(first_error(&body), ("notAChoice", "/data/attributes/value"), "{body}");
    let (status, body) = tree.call(&h, Method::PATCH, &path, Some(patch(Value::Null))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The node admin never writes the choices themselves (unmarked).
    let (status, body) = tree
        .put(&h, "ui.theme.choices", Some(tree.north_1), json!(["south-red"]))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "nodeAdmin", "{body}");
}

/// R30: the choices at a node follow its path (a theme placed at North is offered at North-1, not
/// at South), and a node out of reach is `400 orgNodeNotInReach`.
#[sqlx::test(migrations = false)]
async fn choices_follow_the_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let choices = |key: &str, node: Uuid| {
        let node = h.registry.prefixes().wire("org-nodes", &node.to_string());
        api_path(t, &format!("setting-choices?filter[key]={key}&filter[orgNode]={node}"))
    };
    // Without the key's write permission: `403`.
    let (status, body) = tree
        .call(&h, Method::GET, &choices("ui.theme.active", tree.north_1), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    tree.brands(&h).await;
    let north_blue = theme(&h, "north-blue").await;
    let south_red = theme(&h, "south-red").await;
    let (status, body) = tree
        .call(&h, Method::GET, &choices("ui.theme.active", tree.north_1), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "nothing placed yet: {body}");
    // A choice names a theme that exists (the list's `x-kn-ref`).
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(t, "setting-values"),
            t,
            Some(t.admin),
            Some(setting_value(
                "ui.theme.choices",
                Some(tree.north),
                json!(["north-blue", "gone"]),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(first_error(&body), ("reference", "/data/attributes/value/1"), "{body}");
    root_value(&h, "ui.theme.choices", Some(tree.north), json!(["north-blue"])).await;
    root_value(&h, "ui.theme.choices", Some(tree.south), json!(["south-red"])).await;
    let (status, body) = tree
        .call(&h, Method::GET, &choices("ui.theme.active", tree.north_1), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"],
        json!([{"type": "setting-choices", "id": "north-blue",
            "attributes": {"name": "north-blue", "displayName": "Theme north-blue"}}]),
        "North's choices, at North's child: {body}"
    );
    // Out of reach: South, the root; a root binding reads South's.
    for node in [tree.south, t.uuid()] {
        let (status, body) = tree
            .call(&h, Method::GET, &choices("ui.theme.active", node), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(first_error(&body), ("orgNodeNotInReach", "filter[orgNode]"), "{body}");
    }
    let (status, body) = h
        .call(
            Method::GET,
            &choices("ui.theme.active", tree.south),
            t,
            Some(t.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["id"], "south-red", "{body}");
    // A theme a choice list names is in use, at a node or at the tenant.
    root_value(&h, "ui.theme.choices", None, json!(["south-red"])).await;
    for id in [&north_blue, &south_red] {
        let (status, body) = h.delete(t, t.admin, "ui-themes", id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["errors"][0]["code"], "IN_USE", "{body}");
    }
    // A key without choices, an unmarked key, a missing filter: `400 INVALID_QUERY`.
    for path in [
        choices("ui.brand.name", tree.north_1),
        choices("ui.theme.choices", tree.north_1),
        api_path(t, "setting-choices?filter[key]=ui.theme.active"),
    ] {
        let (status, body) = tree.call(&h, Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(body["errors"][0]["code"], "INVALID_QUERY", "{path}: {body}");
    }
}
