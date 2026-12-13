//! Kn-dev spec p9/09 R16, R17: provisioning by a provider bound to an org node, through
//! `POST /internal/tenants/{id}/federated-users` on the real core router against a real Postgres.
//! The test map's names are `crate::federation_it`'s, which call these bodies.
//!
//! The tree: `customer-a` (the provider's node) under the root, `team-a` under it (the email
//! domain's node), and `customer-b` beside `customer-a`. Email domains are written `ACTIVE` or
//! `PENDING` directly: their proof is p9/10's machinery, tested in `email_domains_it`.

use sha2::{Digest, Sha256};

use super::oidc_providers::{
    PROVIDERS, document, issuer_server, oidc_credential, provider_attributes, provider_status, serve, with_issuer_host,
};
use super::*;
use crate::federation::provision;

/// The provider's node, the domain's node below it and a sibling of the provider's node.
pub(super) struct Tree {
    pub(super) customer_a: Uuid,
    pub(super) team_a: Uuid,
    pub(super) customer_b: Uuid,
}

/// `b`'s node-bound provider `idp` at `customer-a`, discovered, with its method.
pub(super) struct Setup {
    pub(super) h: Harness,
    pub(super) issuer: String,
    pub(super) tree: Tree,
}

/// Create and reapply; `readers` map to `Read Only`, `staff` to `Standard User`; ceiling
/// `Standard User`; no default profile.
fn rules() -> Value {
    json!({
        "create": true,
        "reapply": true,
        "ceiling": "Standard User",
        "profile": {
            "rules": [
                {"claim": "/groups", "oneOf": ["readers"], "profile": "Read Only"},
                {"claim": "/groups", "oneOf": ["staff"], "profile": "Standard User"},
            ],
            "default": null,
        },
        "attributes": {"firstName": "/given_name", "lastName": "/family_name"},
    })
}

impl Harness {
    /// A `team` node named `name` under `parent` (a `region`; the type made on first use).
    pub(super) async fn team_node(&self, tenant: &T, parent: Uuid, name: &str) -> Uuid {
        let path = api_path(tenant, "org-node-types?filter[name]=team");
        let (status, body) = self.get(&path, tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["data"].as_array().is_none_or(Vec::is_empty) {
            let kind = json!({"data": {"type": "org-node-types",
                "attributes": {"name": "team", "displayName": "Team", "allowedParents": ["region"]}}});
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
            "attributes": {"name": name, "nodeType": "team"},
            "relationships": {"parent": {"data": {"type": "org-nodes", "id": parent}}}}});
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
        Uuid::parse_str(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// An email domain of `tenant` at `node` in `status`, written as the platform (its proof is
    /// p9/10's, tested apart).
    pub(super) async fn email_domain(
        &self,
        tenant: &T,
        domain: &str,
        node: Uuid,
        status: &str,
        method: Option<&str>,
    ) -> Uuid {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "INSERT INTO org_node_email_domain (id, tenant_id, domain, org_node_id, sign_in_method, status, \
             token, record_name) VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, repeat('t', 43), \
             '_kn-challenge.' || $2) RETURNING id",
        )
        .bind(tenant.uuid())
        .bind(domain)
        .bind(node)
        .bind(method)
        .bind(status)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    /// A node-bound `oidc` provider `name` of `issuer` at `node`, discovered, and its method
    /// `<name>-sign-in` at the same node.
    pub(super) async fn node_provider(&self, tenant: &T, name: &str, issuer: &str, node: Uuid) -> String {
        let credential = format!("{name}-client");
        oidc_credential(self, tenant, &credential, issuer, "kn", "provisionSecret1").await;
        let mut attributes = provider_attributes(name, issuer, "kn", &credential);
        attributes["orgNodeId"] = json!(node);
        let (status, body) = self.post(tenant, tenant.admin, PROVIDERS, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = resource_id(&body);
        provider_status(self, tenant, &id, "discovered").await;
        let method = json!({"name": format!("{name}-sign-in"), "kind": "oidc", "provider": name,
            "userTypes": ["INTERNAL"], "orgNodeId": node});
        let (status, body) = self.post(tenant, tenant.admin, "auth-methods", method).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        id
    }
}

/// `b`'s tree, its provider `idp` at `customer-a` with [`rules`], and the domain
/// `customer-a.example` `ACTIVE` at `team-a`.
pub(super) async fn setup(pool: PgPoolOptions, connect: PgConnectOptions) -> Setup {
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let issuer = format!("https://localhost:{port}/idp");
    serve(
        &routes,
        "/idp",
        &document(&issuer, &format!("https://localhost:{port}/idp")),
    );
    let t = &h.b;
    let customer_a = h.region_node(t, "customer-a").await;
    let customer_b = h.region_node(t, "customer-b").await;
    let team_a = h.team_node(t, customer_a, "team-a").await;
    let id = h.node_provider(t, "idp", &issuer, customer_a).await;
    {
        // The ceiling (`Standard User`) may hand out what the rules map (spec p9/07 R5, R6).
        let mut admin = h.tdb.admin().await;
        sqlx::query(
            "UPDATE profile SET assignable_profiles = '[\"Read Only\", \"Standard User\"]'::jsonb \
             WHERE tenant_id = $1 AND name = 'Standard User'",
        )
        .bind(t.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
        // ... and holds every permission `Read Only` does (R6 (b)).
        sqlx::query(
            "INSERT INTO profile_system_permission (id, tenant_id, profile_id, permission_name, updated_at) \
             SELECT gen_random_uuid(), $1, su.id, ro.permission_name, now() \
             FROM profile su, profile_system_permission ro JOIN profile r ON r.id = ro.profile_id \
             WHERE su.tenant_id = $1 AND su.name = 'Standard User' AND r.tenant_id = $1 \
             AND r.name = 'Read Only' AND ro.tenant_id = $1 \
             ON CONFLICT (tenant_id, profile_id, permission_name) DO NOTHING",
        )
        .bind(t.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let (status, body) = h
        .patch(t, t.admin, PROVIDERS, &id, json!({"provisioning": rules()}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.email_domain(t, "customer-a.example", team_a, "ACTIVE", None).await;
    Setup {
        h,
        issuer,
        tree: Tree {
            customer_a,
            team_a,
            customer_b,
        },
    }
}

fn subject(sub: &str) -> String {
    Sha256::digest(sub.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn create_body(issuer: &str, sub: &str, email: &str, claims: Value) -> Value {
    json!({"mode": "create", "provider": "idp", "issuer": issuer, "subjectSha256": subject(sub),
        "email": email, "emailVerified": true, "claims": claims})
}

fn reapply_body(issuer: &str, sub: &str, user: Uuid, claims: Value) -> Value {
    json!({"mode": "reapply", "provider": "idp", "issuer": issuer, "subjectSha256": subject(sub),
        "userId": user, "claims": claims})
}

async fn call(h: &Harness, body: Value) -> (StatusCode, Value) {
    let path = format!("/internal/tenants/{}/federated-users", h.b.uuid());
    h.internal(Method::POST, &path, Some(TOKEN), Some(body)).await
}

fn user_id(answer: &Value) -> Uuid {
    answer["user"]["userId"].as_str().unwrap().parse().unwrap()
}

/// `user`'s assignments: (node, profile name, status), by node.
async fn assignments_of(h: &Harness, user: Uuid) -> Vec<(Uuid, String, String)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT a.org_node_id, p.name, a.status FROM org_assignment a \
         JOIN profile p ON p.tenant_id = a.tenant_id AND p.id = a.profile_id \
         WHERE a.tenant_id = $1 AND a.user_id = $2 ORDER BY a.org_node_id",
    )
    .bind(h.b.uuid())
    .bind(user)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

async fn users_named(h: &Harness, email: &str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND email = $2")
        .bind(h.b.uuid())
        .bind(email)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Sets rule `index`'s profile in the stored provisioning, as a profile that later gained a
/// permission would stand: the save check (R14) never sees it.
async fn stored_rule_profile(h: &Harness, index: usize, profile: &str) {
    let mut admin = h.tdb.admin().await;
    let path = format!("{{profile,rules,{index},profile}}");
    sqlx::query(
        "UPDATE oidc_provider SET provisioning = jsonb_set(provisioning, $2::text[], to_jsonb($3::text)) \
         WHERE tenant_id = $1 AND name = 'idp'",
    )
    .bind(h.b.uuid())
    .bind(path)
    .bind(profile)
    .execute(&mut admin)
    .await
    .unwrap();
}

/// The audit details of `b`'s `event_type`, once `expected` arrived (15 s at most).
async fn audited(h: &Harness, event_type: &str, expected: usize) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    let mut rows = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_scalar::<_, Value>(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(h.b.uuid())
        .bind(event_type)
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

/// A user created through the provider: `Standard User` at `team-a`.
async fn created(s: &Setup, sub: &str, email: &str) -> Uuid {
    let claims = json!({"/groups": ["staff"], "/given_name": "Ann", "/family_name": "Node"});
    let (status, answer) = call(&s.h, create_body(&s.issuer, sub, email, claims)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "created", "{answer}");
    user_id(&answer)
}

/// R16: a create places the user at the email domain's node (below the provider's), with no root
/// assignment; the answer and the audit name the node and the assignment.
pub(crate) async fn node_create_places_at_the_domain_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let claims = json!({"/groups": ["staff"], "/given_name": "Ann"});
    let (status, answer) = call(&s.h, create_body(&s.issuer, "sub-ann", "ann@customer-a.example", claims)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "created", "{answer}");
    assert_eq!(answer["orgNode"], json!(s.tree.team_a), "{answer}");
    assert_eq!(answer["user"]["status"], "ACTIVE", "{answer}");
    assert_eq!(answer["user"]["profileId"], Value::Null, "no root assignment: {answer}");
    let user = user_id(&answer);
    let held = assignments_of(&s.h, user).await;
    assert_eq!(
        held,
        vec![(s.tree.team_a, "Standard User".to_owned(), "ACTIVE".to_owned())]
    );
    let mut admin = s.h.tdb.admin().await;
    let assignment: Uuid =
        sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2")
            .bind(s.h.b.uuid())
            .bind(user)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(answer["assignment"], json!(assignment), "{answer}");
    let details = audited(&s.h, provision::PROVISIONED_EVENT, 1).await;
    assert_eq!(details.len(), 1);
    assert_eq!(details[0]["orgNode"], json!(s.tree.team_a), "{}", details[0]);
    assert_eq!(details[0]["assignment"], json!(assignment), "{}", details[0]);
    assert!(!details[0].to_string().contains("customer-a.example"), "no email: {}", details[0]);
}

/// R15, R16: a domain that is not `ACTIVE` in the provider's subtree refuses the create (a
/// `PENDING` row, an `ACTIVE` row at a sibling node, a domain with no row); the provider's own
/// `emailDomains` is never read; nothing is written.
pub(crate) async fn node_create_refuses_an_unverified_domain(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let h = &s.h;
    h.email_domain(&h.b, "pending.example", s.tree.team_a, "PENDING", None).await;
    h.email_domain(&h.b, "customer-b.example", s.tree.customer_b, "ACTIVE", None).await;
    for (sub, email) in [
        ("sub-p", "p@pending.example"),
        ("sub-b", "b@customer-b.example"),
        ("sub-x", "x@unknown.example"),
        ("sub-s", "s@sub.customer-a.example"),
    ] {
        let claims = json!({"/groups": ["staff"]});
        let (status, answer) = call(h, create_body(&s.issuer, sub, email, claims)).await;
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::CONFLICT, provision::PROVISIONING_DOMAIN_NOT_VERIFIED),
            "{email}: {answer}"
        );
        assert_eq!(users_named(h, email).await, 0, "{email}");
    }
}

/// R16, C5: the mapped profile is judged against the ceiling at the create, so a stored rule that
/// is above it now refuses with `meta.reason`, and nothing is written.
pub(crate) async fn node_create_refuses_a_profile_above_the_ceiling(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    stored_rule_profile(&s.h, 1, "System Administrator").await;
    let claims = json!({"/groups": ["staff"]});
    let (status, answer) = call(
        &s.h,
        create_body(&s.issuer, "sub-up", "up@customer-a.example", claims),
    )
    .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, provision::PROVISIONING_CEILING),
        "{answer}"
    );
    assert!(answer["errors"][0]["meta"]["reason"].is_string(), "{answer}");
    assert_eq!(users_named(&s.h, "up@customer-a.example").await, 0);
}

/// R16: with no profile mapped the user is `PENDING_ACTIVATION` with no assignment at all.
pub(crate) async fn no_profile_creates_pending_without_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let claims = json!({"/groups": ["visitors"]});
    let (status, answer) = call(
        &s.h,
        create_body(&s.issuer, "sub-none", "none@customer-a.example", claims),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["user"]["status"], "PENDING_ACTIVATION", "{answer}");
    assert_eq!(answer["orgNode"], json!(s.tree.team_a), "{answer}");
    assert_eq!(answer["assignment"], Value::Null, "{answer}");
    assert!(assignments_of(&s.h, user_id(&answer)).await.is_empty());
    let details = audited(&s.h, provision::PROVISIONED_EVENT, 1).await;
    assert_eq!(details[0]["assignment"], Value::Null, "{}", details[0]);
}

/// R17: a reapply writes only the profile of the user's assignment at the domain's node; an
/// assignment elsewhere keeps its profile.
pub(crate) async fn node_reapply_writes_only_the_domain_node_assignment(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = setup(pool, connect).await;
    let h = &s.h;
    let user = created(&s, "sub-two", "two@customer-a.example").await;
    let standard = h.profile(&h.b, "Standard User").await;
    let (status, body) = h.assign(&h.b, h.b.admin, user, s.tree.customer_b, standard).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let claims = json!({"/groups": ["readers"]});
    let (status, answer) = call(h, reapply_body(&s.issuer, "sub-two", user, claims)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "updated", "{answer}");
    assert_eq!(answer["orgNode"], json!(s.tree.team_a), "{answer}");
    let mut expected = vec![
        (s.tree.team_a, "Read Only".to_owned(), "ACTIVE".to_owned()),
        (s.tree.customer_b, "Standard User".to_owned(), "ACTIVE".to_owned()),
    ];
    expected.sort();
    assert_eq!(assignments_of(h, user).await, expected);
    let details = audited(h, provision::REMAPPED_EVENT, 1).await;
    assert_eq!(details[0]["orgNode"], json!(s.tree.team_a), "{}", details[0]);
    assert_eq!(details[0]["toProfile"], "Read Only", "{}", details[0]);
}

/// R17, C5: a reapply judges the profile against the ceiling, even an unchanged one, and a
/// refusal writes nothing.
pub(crate) async fn node_reapply_judges_the_ceiling(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let user = created(&s, "sub-ceil", "ceil@customer-a.example").await;
    stored_rule_profile(&s.h, 1, "System Administrator").await;
    let claims = json!({"/groups": ["staff"], "/given_name": "Changed"});
    let (status, answer) = call(&s.h, reapply_body(&s.issuer, "sub-ceil", user, claims)).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, provision::PROVISIONING_CEILING),
        "{answer}"
    );
    assert_eq!(
        assignments_of(&s.h, user).await,
        vec![(s.tree.team_a, "Standard User".to_owned(), "ACTIVE".to_owned())]
    );
    let (status, body) = s
        .h
        .get(&api_path(&s.h.b, &format!("users/{user}")), &s.h.b, s.h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["firstName"], "Ann", "{body}");
}

/// R17: a user with no assignment at the domain's node gets none: the reapply leaves every
/// profile alone (its root assignment too).
pub(crate) async fn node_reapply_creates_no_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let h = &s.h;
    let user = h.user(&h.b, "root@customer-a.example", "Read Only").await;
    let claims = json!({"/groups": ["staff"], "/given_name": "Rooted"});
    let (status, answer) = call(h, reapply_body(&s.issuer, "sub-root", user, claims)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "unchanged", "{answer}");
    assert_eq!(answer["orgNode"], json!(s.tree.team_a), "{answer}");
    assert_eq!(answer["assignment"], Value::Null, "{answer}");
    assert_eq!(
        assignments_of(h, user).await,
        vec![(h.b.uuid(), "Read Only".to_owned(), "ACTIVE".to_owned())]
    );
}

/// R17: the mapped attributes are written only when every live assignment of the user lies in
/// the provider's subtree; one assignment outside keeps them.
pub(crate) async fn node_reapply_skips_attributes_of_people_outside(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let h = &s.h;
    let inside = created(&s, "sub-in", "in@customer-a.example").await;
    let outside = created(&s, "sub-out", "out@customer-a.example").await;
    let read_only = h.profile(&h.b, "Read Only").await;
    let (status, body) = h.assign(&h.b, h.b.admin, outside, s.tree.customer_b, read_only).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for (sub, user, expected) in [("sub-in", inside, "Zed"), ("sub-out", outside, "Ann")] {
        let claims = json!({"/groups": ["staff"], "/given_name": "Zed"});
        let (status, answer) = call(h, reapply_body(&s.issuer, sub, user, claims)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let (status, body) = h
            .get(&api_path(&h.b, &format!("users/{user}")), &h.b, h.b.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["attributes"]["firstName"], expected, "{sub}: {body}");
    }
}

/// The id of `b`'s method `name`.
async fn method_id(h: &Harness, name: &str) -> String {
    let path = api_path(&h.b, &format!("auth-methods?filter[name]={name}"));
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"][0]["id"].as_str().unwrap().to_owned()
}

/// Kn-dev spec p9/09 R13 (the test map's
/// `auth_methods_it::the_lockout_guard_ignores_node_bound_methods`): a usable node-bound method
/// never signs in a root assignment, so it never keeps the tenant from locking itself out.
pub(crate) async fn the_lockout_guard_ignores_node_bound_methods(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let h = &s.h;
    let password = method_id(h, "password").await;
    let (status, body) = h
        .patch(&h.b, h.b.admin, "auth-methods", &password, json!({"enabled": false}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["errors"][0]["code"],
        core_metadata::auth_methods::LOCKOUT,
        "{body}"
    );
}

/// Kn-dev spec p9/09 R24 (the test map's `auth_methods_it::a_method_a_node_value_names_is_in_use`):
/// a method a node's `identity.sign-in.allowed-methods` names cannot be deleted (`409 IN_USE`
/// naming the value).
pub(crate) async fn a_method_a_node_value_names_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = setup(pool, connect).await;
    let h = &s.h;
    let value = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "org-node", "key": "identity.sign-in.allowed-methods",
            "value": ["idp-sign-in", "password"]},
        "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": s.tree.customer_a}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(&h.b, "setting-values"),
            &h.b,
            Some(h.b.admin),
            Some(value),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let method = method_id(h, "idp-sign-in").await;
    let (status, body) = h.delete(&h.b, h.b.admin, "auth-methods", &method).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE", "{body}");
    assert!(body.to_string().contains("setting-values"), "{body}");
}
