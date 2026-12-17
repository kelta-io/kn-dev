//! Kn-dev spec p9/10 on the core process as `serve` wires it, against a real Postgres: the
//! `org-node-domains` API (R1, R3, R5–R9, R11, R35), R7's node guard, the release on delete (R6)
//! and the custom-host registry (R18). The test map's names are `crate::domains_it`'s, which call
//! these bodies. No case reaches public DNS: a check's case points `domains.dns.resolvers` at a
//! closed loopback port, so the check is `DNS_ERROR`.

use super::*;

pub(super) const DOMAINS: &str = "org-node-domains";
pub(super) const CHECKS: &str = "org-node-domain-checks";

fn domain_body(host: Value, node: Uuid) -> Value {
    json!({"data": {"type": DOMAINS,
        "attributes": {"host": host},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}})
}

pub(super) async fn add(h: &Harness, t: &T, host: &str, node: Uuid) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &api_path(t, DOMAINS),
        t,
        Some(t.admin),
        Some(domain_body(json!(host), node)),
    )
    .await
}

pub(super) async fn added(h: &Harness, t: &T, host: &str) -> String {
    let (status, body) = add(h, t, host, t.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

pub(super) fn check_body(domain: Option<&str>) -> Value {
    match domain {
        Some(id) => json!({"data": {"type": CHECKS,
            "relationships": {"domain": {"data": {"type": DOMAINS, "id": id}}}}}),
        None => json!({"data": {"type": CHECKS}}),
    }
}

pub(super) fn error_of(body: &Value) -> (&str, &str) {
    let error = &body["errors"][0];
    (
        error["code"].as_str().unwrap_or_default(),
        error["source"]["pointer"].as_str().unwrap_or_default(),
    )
}

/// Writes the platform value `key` as the platform admin (an update when it has one).
pub(super) async fn platform_set(h: &Harness, key: &str, value: Value) {
    let values = format!("/{}/api/admin/setting-values", h.a.slug);
    let body = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "platform", "key": key, "value": value}}});
    let (mut status, mut answer) = h.call(Method::POST, &values, &h.a, Some(h.a.admin), Some(body)).await;
    if status == StatusCode::CONFLICT {
        let id = answer["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
        let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
        (status, answer) = h
            .call(
                Method::PATCH,
                &format!("{values}/{id}"),
                &h.a,
                Some(h.a.admin),
                Some(body),
            )
            .await;
    }
    assert!(status.is_success(), "{key}: {answer}");
}

/// Points the checks at a closed loopback port, then waits until the process reads the change
/// (the routing target, written after it, shows on the domain's `routing`).
async fn no_dns(h: &Harness, t: &T, domain: &str) {
    platform_set(h, "domains.dns.resolvers", json!(["127.0.0.1:1"])).await;
    platform_set(h, "domains.routing-target", json!("edge.platform.example")).await;
    let path = format!("{}/{domain}", api_path(t, DOMAINS));
    for _ in 0..100 {
        let (_, body) = h.get(&path, t, t.admin).await;
        if body["data"]["attributes"]["routing"]["cnameTarget"] == "edge.platform.example" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the domain settings never reached the process");
}

/// Makes `domain` of tenant `t` hold `host` in the registry, as a claim would.
pub(super) async fn hold(h: &Harness, t: &T, domain: &str, host: &str) {
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO custom_host (host, tenant_id, domain_id, org_node_id, generation, record_name, record_value) \
         VALUES ($1, $2, $3::uuid, $2, nextval('custom_host_generation'), '_kn-challenge.' || $1, 'kn-v1=test')",
    )
    .bind(host)
    .bind(t.uuid())
    .bind(domain)
    .execute(&mut admin)
    .await
    .unwrap();
}

pub(super) async fn held(h: &Harness, host: &str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM custom_host WHERE host = $1")
        .bind(host)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// R3, R9: an add is `PENDING`, its host folded, its proof computed; the token is never served.
pub(crate) async fn add_returns_the_proof(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let (status, body) = add(&h, t, "Shop.Example.COM", t.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["host"], "shop.example.com", "{body}");
    assert_eq!(attributes["status"], "PENDING", "{body}");
    assert_eq!(
        attributes["verification"]["recordName"], "_kn-challenge.shop.example.com",
        "{body}"
    );
    assert_eq!(attributes["verification"]["recordType"], "TXT", "{body}");
    assert!(attributes["verification"]["recordValue"].is_string(), "{body}");
    assert!(attributes.get("token").is_none(), "the token is server-only: {body}");
    assert_eq!(
        body["data"]["relationships"]["orgNode"]["data"]["id"],
        t.uuid().to_string()
    );
}

/// R1: a host that is not a DNS name is `400 invalidHost`; none is `400 required`.
pub(crate) async fn bad_hosts_are_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    for host in ["localhost", "10.0.0.1", "*.example.com", "a..example.com"] {
        let (status, body) = add(&h, t, host, t.uuid()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{host}: {body}");
        assert_eq!(
            error_of(&body),
            ("invalidHost", "/data/attributes/host"),
            "{host}: {body}"
        );
    }
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(t, DOMAINS),
            t,
            Some(t.admin),
            Some(domain_body(Value::Null, t.uuid())),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_of(&body).1, "/data/attributes/host", "{body}");
}

/// R3, C2: one row per host in a tenant (`409 CONFLICT` with the row's id); another tenant's row
/// never conflicts. `orgNode` is required (`400 required`).
pub(crate) async fn one_row_per_host_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, DOMAINS),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": DOMAINS, "attributes": {"host": "nonode.example.com"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_of(&body), ("required", "/data/relationships/orgNode"), "{body}");
    let first = added(&h, &h.b, "shop.example.com").await;
    let (status, body) = add(&h, &h.b, "SHOP.example.com", h.b.uuid()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "CONFLICT", "{body}");
    assert_eq!(body["errors"][0]["meta"]["id"], first, "{body}");
    let (status, body) = add(&h, &h.a, "shop.example.com", h.a.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "another tenant never conflicts: {body}");
}

/// R5: only `host` and `orgNode` are written by a caller; every other attribute is `400
/// readOnly`, and the host never changes.
pub(crate) async fn server_attributes_are_read_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let mut body = domain_body(json!("shop.example.com"), t.uuid());
    body["data"]["attributes"]["status"] = json!("ACTIVE");
    let (status, answer) = h
        .call(Method::POST, &api_path(t, DOMAINS), t, Some(t.admin), Some(body))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error_of(&answer), ("readOnly", "/data/attributes/status"), "{answer}");
    let id = added(&h, t, "shop.example.com").await;
    let (status, answer) = h
        .patch(t, t.admin, DOMAINS, &id, json!({"host": "other.example.com"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
}

/// R7: a node a domain names is kept (`409 IN_USE` naming the domain).
pub(crate) async fn a_node_with_a_domain_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let north = h.region_node(t, "North").await;
    let (status, body) = add(&h, t, "north.example.com", north).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let (status, body) = h.delete(t, t.admin, "org-nodes", &north.to_string()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE", "{body}");
    let dependant = &body["errors"][0]["meta"]["dependants"][0];
    assert_eq!(dependant["type"], DOMAINS, "{body}");
    assert_eq!(dependant["key"], id, "{body}");
    assert_eq!(dependant["path"], "/orgNode", "{body}");
    let (status, body) = h.delete(t, t.admin, DOMAINS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = h.delete(t, t.admin, "org-nodes", &north.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R11, R35: a check names one of the tenant's domains, else `400 reference`; the next check
/// within `domains.check.min-interval-seconds` is `429` with `Retry-After`.
pub(crate) async fn a_check_names_a_domain_and_is_throttled(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let path = api_path(t, CHECKS);
    let (status, body) = h
        .call(Method::POST, &path, t, Some(t.admin), Some(check_body(None)))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error_of(&body), ("reference", "/data/relationships/domain"), "{body}");
    let theirs = added(&h, &h.a, "a.example.com").await;
    let (status, body) = h
        .call(Method::POST, &path, t, Some(t.admin), Some(check_body(Some(&theirs))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "another tenant's domain: {body}");
    assert_eq!(error_of(&body), ("reference", "/data/relationships/domain"), "{body}");

    let mine = added(&h, t, "b.example.com").await;
    no_dns(&h, t, &mine).await;
    let (status, body) = h
        .call(Method::POST, &path, t, Some(t.admin), Some(check_body(Some(&mine))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["result"], "DNS_ERROR", "{body}");
    assert_eq!(body["data"]["attributes"]["recordName"], "_kn-challenge.b.example.com");
    let response = h
        .send(Method::POST, &path, t, Some(t.admin), Some(check_body(Some(&mine))))
        .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key("retry-after"));
    let (_, body) = h.get(&format!("{}/{mine}", api_path(t, DOMAINS)), t, t.admin).await;
    assert_eq!(
        body["data"]["attributes"]["status"], "PENDING",
        "a DNS error never lapses: {body}"
    );
    assert_eq!(
        h.count("SELECT count(*) FROM org_node_domain_check WHERE tenant_id = $1", t)
            .await,
        1
    );
}

/// R6: a delete releases the host before the row goes.
pub(crate) async fn a_delete_releases_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let id = added(&h, t, "held.example.com").await;
    hold(&h, t, &id, "held.example.com").await;
    assert_eq!(held(&h, "held.example.com").await, 1);
    let (status, body) = h.delete(t, t.admin, DOMAINS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(held(&h, "held.example.com").await, 0);
    assert_eq!(
        h.count("SELECT count(*) FROM org_node_domain WHERE tenant_id = $1", t)
            .await,
        0
    );
}

/// R18: the registry needs the internal token, lists only holders by host, and reads one host.
pub(crate) async fn the_registry_lists_only_holders(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let held_id = added(&h, &h.b, "b.example.com").await;
    let other = added(&h, &h.a, "a.example.com").await;
    hold(&h, &h.b, &held_id, "b.example.com").await;
    hold(&h, &h.a, &other, "a.example.com").await;
    let _pending = added(&h, &h.b, "pending.example.com").await;

    let (status, _) = h.internal(Method::GET, "/internal/custom-hosts", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, page) = h
        .internal(Method::GET, "/internal/custom-hosts?page[size]=1", Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["data"][0]["host"], "a.example.com", "{page}");
    assert_eq!(page["next"], "a.example.com", "{page}");
    let (_, page) = h
        .internal(
            Method::GET,
            "/internal/custom-hosts?page[after]=a.example.com",
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(page["data"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(page["data"][0]["domainId"], held_id, "{page}");
    assert_eq!(page["data"][0]["tenantId"], h.b.uuid().to_string(), "{page}");
    assert!(page["next"].is_null(), "{page}");
    let (status, one) = h
        .internal(Method::GET, "/internal/custom-hosts/b.example.com", Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["orgNodeId"], h.b.uuid().to_string(), "{one}");
    let (status, _) = h
        .internal(
            Method::GET,
            "/internal/custom-hosts/pending.example.com",
            Some(TOKEN),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .internal(Method::GET, "/internal/custom-hosts?page[size]=0", Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// R4: only a root binding reaches the domains: a caller bound below the root is refused by the
/// tree gate (`403 ORG_NODE_NOT_ENFORCED`), whatever its profile there holds.
#[sqlx::test(migrations = false)]
async fn domains_are_root_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let id = added(&h, t, "shop.example.com").await;
    let north = h.region_node(t, "North").await;
    let member = h.user(t, "member@tenant-b.example.com", "Standard User").await;
    let admin_profile = h.profile(t, "System Administrator").await;
    let (status, body) = h.assign(t, t.admin, member, north, admin_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let binding = kn_service::assertion::Binding {
        node: north,
        assignment: crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap(),
    };
    let one = format!("{}/{id}", api_path(t, DOMAINS));
    for (method, path, body) in [
        (Method::GET, api_path(t, DOMAINS), None),
        (Method::GET, one.clone(), None),
        (
            Method::POST,
            api_path(t, DOMAINS),
            Some(domain_body(json!("other.example.com"), north)),
        ),
        (Method::DELETE, one.clone(), None),
        (Method::GET, api_path(t, CHECKS), None),
        (Method::POST, api_path(t, CHECKS), Some(check_body(Some(&id)))),
    ] {
        let (status, answer) = h.call_bound(binding, method.clone(), &path, t, member, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
        assert_eq!(
            answer["errors"][0]["code"], "ORG_NODE_NOT_ENFORCED",
            "{method} {path}: {answer}"
        );
    }
    let (status, body) = h.get(&one, t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "the root reads it: {body}");
}

/// R4: `VIEW_SETUP` reads the domains and their checks; every write needs `MANAGE_DOMAINS`.
#[sqlx::test(migrations = false)]
async fn view_setup_reads_domains(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let id = added(&h, t, "shop.example.com").await;
    let (status, body) = h.post(t, t.admin, "profiles", json!({"name": "Setup Reader"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = resource_id(&body);
    for permission in ["API_ACCESS", "VIEW_SETUP"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(t, t.admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let reader = h.user(t, "reader@tenant-b.example.com", "Setup Reader").await;
    let (status, body) = h.get(&api_path(t, DOMAINS), t, reader).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["id"], id, "{body}");
    let (status, body) = h.get(&api_path(t, CHECKS), t, reader).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = add(&h, t, "other.example.com", t.uuid()).await;
    assert_eq!(status, StatusCode::CREATED, "the admin adds: {body}");
    let other = resource_id(&body);
    for (method, path, body) in [
        (
            Method::POST,
            api_path(t, DOMAINS),
            Some(domain_body(json!("third.example.com"), t.uuid())),
        ),
        (Method::DELETE, format!("{}/{other}", api_path(t, DOMAINS)), None),
        (Method::POST, api_path(t, CHECKS), Some(check_body(Some(&id)))),
    ] {
        let (status, answer) = h.call(method.clone(), &path, t, Some(reader), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
    }
    let (status, body) = h.get(&api_path(t, DOMAINS), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 2, "nothing was written: {body}");
}
