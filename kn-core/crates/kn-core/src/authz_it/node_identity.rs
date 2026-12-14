//! Kn-dev spec p9/09 R25 (C11): what core answers kn-identity about nodes. The user lookup's
//! `orgNodePath` and `signInPolicy` per assignment, and the sign-in data v1.6's node members
//! (`orgNodeId`, `emailDomains`, `discoveryPath`, `homeRealmForm`, `homeRealm`). The test map's
//! names are `crate::identity_it`'s, which call these bodies.

use std::collections::BTreeSet;

use super::node_federation;
use super::*;

const LOOKUP: &str = "/internal/users/lookup";

/// `POST /api/admin/setting-values` of `key` as `tenant`'s admin: at `node`, else at the tenant.
async fn set(h: &Harness, tenant: &T, key: &str, node: Option<Uuid>, value: Value) {
    let body = match node {
        Some(node) => json!({"data": {"type": "setting-values",
            "attributes": {"scope": "org-node", "key": key, "value": value},
            "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": node}}}}}),
        None => json!({"data": {"type": "setting-values",
            "attributes": {"scope": "tenant", "key": key, "value": value}}}),
    };
    let (status, answer) = h
        .call(
            Method::POST,
            &admin_path(tenant, "setting-values"),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{key}: {answer}");
}

async fn lookup(h: &Harness, tenant: &T, login: &str) -> Value {
    let body = json!({"tenantId": tenant.uuid(), "login": login});
    let (status, answer) = h.internal(Method::POST, LOOKUP, Some(TOKEN), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

/// The lookup's assignment at `node`.
fn at(answer: &Value, node: Uuid) -> Value {
    answer["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["orgNodeId"] == json!(node))
        .unwrap_or_else(|| panic!("no assignment at {node}: {answer}"))
        .clone()
}

/// The lookup once `done` holds of it: settings reach the process through `ConfigChanged`.
async fn lookup_until(h: &Harness, tenant: &T, login: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut answer = Value::Null;
    for _ in 0..150 {
        answer = lookup(h, tenant, login).await;
        if done(&answer) {
            return answer;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the settings never reached the lookup: {answer}");
}

fn classes(policy: &Value) -> BTreeSet<String> {
    policy["password"]["requiredCharacterClasses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect()
}

/// `customer-a` under the root and `team-a` under it, and a user with a root assignment
/// (`Standard User`) and one at `team-a` (`Read Only`).
async fn assigned(h: &Harness) -> (Uuid, Uuid, &'static str) {
    let t = &h.b;
    let customer_a = h.region_node(t, "customer-a").await;
    let team_a = h.team_node(t, customer_a, "team-a").await;
    let email = "pat@tenant-b.example.com";
    let user = h.user(t, email, "Standard User").await;
    let read_only = h.profile(t, "Read Only").await;
    let (status, body) = h.assign(t, t.admin, user, team_a, read_only).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (customer_a, team_a, email)
}

/// R24, R25: each assignment carries its path (nearest first, the root last) and the policy
/// combined along the tenant and that path: `allowed-methods` intersect, `mfa.required` any,
/// `min-length` max, `required-character-classes` union. A root assignment's is the tenant's.
pub(crate) async fn lookup_answers_path_and_policy_per_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let (customer_a, team_a, email) = assigned(&h).await;
    let root = t.uuid();
    set(&h, t, "identity.password.min-length", None, json!(16)).await;
    set(&h, t, "identity.password.min-length", Some(customer_a), json!(20)).await;
    set(&h, t, "identity.password.min-length", Some(team_a), json!(18)).await;
    set(
        &h,
        t,
        "identity.password.required-character-classes",
        Some(customer_a),
        json!(["digit"]),
    )
    .await;
    set(
        &h,
        t,
        "identity.password.required-character-classes",
        Some(team_a),
        json!(["symbol"]),
    )
    .await;
    set(&h, t, "identity.mfa.required", Some(customer_a), json!(true)).await;
    set(&h, t, "identity.mfa.required", Some(team_a), json!(false)).await;
    set(
        &h,
        t,
        "identity.sign-in.allowed-methods",
        Some(team_a),
        json!(["password"]),
    )
    .await;
    let answer = lookup_until(&h, t, email, |a| {
        a["assignments"].as_array().is_some_and(|all| {
            all.iter()
                .any(|x| x["signInPolicy"]["allowedMethods"] == json!(["password"]))
        }) && at(a, root)["signInPolicy"]["password"]["minLength"] == json!(16)
    })
    .await;

    let top = at(&answer, root);
    assert_eq!(top["orgNodePath"], json!([root]), "{answer}");
    let policy = &top["signInPolicy"];
    assert_eq!(policy["allowedMethods"], Value::Null, "{policy}");
    assert_eq!(policy["mfaRequired"], json!(false), "{policy}");
    assert_eq!(policy["password"]["minLength"], json!(16), "{policy}");
    assert!(classes(policy).is_empty(), "{policy}");

    let team = at(&answer, team_a);
    assert_eq!(team["orgNodePath"], json!([team_a, customer_a, root]), "{answer}");
    let policy = &team["signInPolicy"];
    assert_eq!(policy["allowedMethods"], json!(["password"]), "{policy}");
    assert_eq!(
        policy["mfaRequired"],
        json!(true),
        "a child's false does not loosen: {policy}"
    );
    assert_eq!(policy["password"]["minLength"], json!(20), "the strictest: {policy}");
    assert_eq!(
        classes(policy),
        BTreeSet::from(["digit".to_owned(), "symbol".to_owned()]),
        "{policy}"
    );
    for member in ["historyDepth", "maxAgeDays", "dictionaryCheck", "personalDataCheck"] {
        assert!(!policy["password"][member].is_null(), "{member}: {policy}");
    }
}

/// R25, C11: the policy never takes a profile or a user value, even one stored for its key.
pub(crate) async fn policy_ignores_profile_and_user_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let (customer_a, team_a, email) = assigned(&h).await;
    let root = t.uuid();
    let user: Uuid = lookup(&h, t, email).await["userId"].as_str().unwrap().parse().unwrap();
    let read_only = h.profile(t, "Read Only").await;
    {
        // No route writes these: the keys take no profile or user scope.
        let mut admin = h.tdb.admin().await;
        for (scope, profile, owner) in [("profile", Some(read_only), None), ("user", None, Some(user))] {
            sqlx::query(
                "INSERT INTO setting_value (id, tenant_id, scope, profile_id, user_id, key, value, updated_at) \
                 VALUES (gen_random_uuid(), $1, $2, $3, $4, 'identity.password.min-length', '64', now())",
            )
            .bind(t.uuid())
            .bind(scope)
            .bind(profile)
            .bind(owner)
            .execute(&mut admin)
            .await
            .unwrap();
        }
    }
    // A node value's write reloads the tenant's values in the process.
    set(&h, t, "identity.password.min-length", Some(customer_a), json!(17)).await;
    let answer = lookup_until(&h, t, email, |a| {
        at(a, team_a)["signInPolicy"]["password"]["minLength"] != json!(15)
    })
    .await;
    assert_eq!(
        at(&answer, team_a)["signInPolicy"]["password"]["minLength"],
        json!(17),
        "{answer}"
    );
    assert_eq!(
        at(&answer, root)["signInPolicy"]["password"]["minLength"],
        json!(15),
        "the packaged default: {answer}"
    );
}

fn sign_in_path(tenant: Uuid, query: &str) -> String {
    format!("/internal/identity/sign-in/{tenant}?locales=en{query}")
}

async fn sign_in(h: &Harness, tenant: Uuid, query: &str) -> Value {
    let (status, data) = h
        .internal(Method::GET, &sign_in_path(tenant, query), Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{query}: {data}");
    data
}

fn method<'a>(data: &'a Value, name: &str) -> &'a Value {
    data["methods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == name)
        .unwrap_or_else(|| panic!("no method {name}: {data}"))
}

/// R12, R15, R20–R23, R34: the sign-in data names each method's id and node, a node-bound
/// method's `ACTIVE` domains of its subtree (never a pending one or a sibling's), the discovery
/// node's path, whether the form shows, and the home realm a domain discovers at or below the
/// discovery node.
pub(crate) async fn sign_in_data_lists_active_domains_of_the_subtree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = node_federation::setup(pool, connect).await;
    let h = &s.h;
    let t = &h.b;
    let tree = &s.tree;
    let root = t.uuid();
    h.email_domain(t, "pending.example", tree.team_a, "PENDING", None).await;
    h.email_domain(t, "customer-b.example", tree.customer_b, "ACTIVE", None)
        .await;
    h.email_domain(t, "a.example", tree.customer_a, "ACTIVE", Some("idp-sign-in"))
        .await;

    let data = sign_in(h, root, "").await;
    let node_bound = method(&data, "idp-sign-in");
    assert!(node_bound["id"].is_string(), "{node_bound}");
    assert_eq!(node_bound["orgNodeId"], json!(tree.customer_a), "{node_bound}");
    assert_eq!(
        node_bound["oidc"]["emailDomains"],
        json!(["a.example", "customer-a.example"]),
        "{node_bound}"
    );
    let password = method(&data, "password");
    assert_eq!(password["orgNodeId"], Value::Null, "{password}");
    assert!(password["id"].is_string(), "{password}");
    assert_eq!(data["discoveryPath"], json!([root]), "{data}");
    assert_eq!(data["homeRealmForm"], json!(true), "{data}");
    assert_eq!(data["homeRealm"], Value::Null, "{data}");

    let data = sign_in(h, root, &format!("&discoveryNode={}", tree.team_a)).await;
    assert_eq!(
        data["discoveryPath"],
        json!([tree.team_a, tree.customer_a, root]),
        "{data}"
    );
    let unknown = sign_in(h, root, &format!("&discoveryNode={}", Uuid::now_v7())).await;
    assert_eq!(unknown["discoveryPath"], json!([root]), "{unknown}");

    let found = json!({"domain": "a.example", "orgNodeId": tree.customer_a, "method": "idp-sign-in"});
    for (query, expected) in [
        ("&homeRealmDomain=a.example".to_owned(), found.clone()),
        ("&homeRealmDomain=A.Example".to_owned(), found.clone()),
        (
            format!("&homeRealmDomain=a.example&discoveryNode={}", tree.customer_a),
            found.clone(),
        ),
        (
            format!("&homeRealmDomain=a.example&discoveryNode={}", tree.customer_b),
            Value::Null,
        ),
        (
            format!("&homeRealmDomain=a.example&discoveryNode={}", tree.team_a),
            Value::Null,
        ),
        ("&homeRealmDomain=customer-a.example".to_owned(), Value::Null),
        ("&homeRealmDomain=unknown.example".to_owned(), Value::Null),
        ("&homeRealmDomain=no-dot".to_owned(), Value::Null),
    ] {
        let data = sign_in(h, root, &query).await;
        assert_eq!(data["homeRealm"], expected, "{query}: {data}");
    }

    // R31: another tenant's data names none of it.
    let other = sign_in(h, h.a.uuid(), "&homeRealmDomain=a.example").await;
    assert_eq!(other["homeRealmForm"], json!(false), "{other}");
    assert_eq!(other["homeRealm"], Value::Null, "{other}");
    assert!(
        other["methods"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["orgNodeId"].is_null())
    );

    for query in [
        "&discoveryNode=north",
        "&homeRealmDomain=a.example&homeRealmDomain=b.example",
    ] {
        let (status, _) = h
            .internal(Method::GET, &sign_in_path(root, query), Some(TOKEN), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }
}
