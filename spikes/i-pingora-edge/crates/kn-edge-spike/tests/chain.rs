//! Filter chain, JWT, identity headers, raw request target, route-table hot swap.

mod common;

use std::time::{Duration, Instant};

use common::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chain_behaviour() {
    let h = Harness::start(Opts::default()).await;

    // root endpoints, exact match
    let r = get(h.edge, "/", &[]).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["service"], "kelta-api");
    let r = get(h.edge, "/robots.txt", &[]).await.unwrap();
    assert_eq!(r.status, 200);
    assert!(String::from_utf8_lossy(&r.body).contains("Disallow: /"));

    // no route
    let r = get(h.edge, "/nope/x", &[]).await.unwrap();
    assert_eq!(r.status, 404);
    assert_eq!(r.json()["errors"][0]["code"], "route_not_found");

    // required route without / with bad tokens
    let r = get(h.edge, "/acme/api/things", &[]).await.unwrap();
    assert_eq!(r.status, 401);
    assert_eq!(r.json()["errors"][0]["code"], "missing_token");
    let tok = h.hs_token(claims(Some(BETA)));
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &format!("Bearer {tok}"))]).await.unwrap();
    assert_eq!(r.status, 401);
    assert_eq!(r.json()["errors"][0]["code"], "tenant_mismatch");
    let tok = h.hs_token(claims(None));
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &format!("Bearer {tok}"))]).await.unwrap();
    assert_eq!(r.json()["errors"][0]["code"], "missing_tenant_claim");
    let mut expired = claims(Some(ACME));
    expired["exp"] = serde_json::json!(now_s() - 3600);
    let tok = h.hs_token(expired);
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &format!("Bearer {tok}"))]).await.unwrap();
    assert_eq!(r.json()["errors"][0]["code"], "token_expired");
    let mut refresh = claims(Some(ACME));
    refresh["token_type"] = serde_json::json!("refresh");
    let tok = h.hs_token(refresh);
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &format!("Bearer {tok}"))]).await.unwrap();
    assert_eq!(r.json()["errors"][0]["code"], "refresh_token_not_allowed");
    // alg confusion: HS256 token naming the ES256 kid
    let mut hdr = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    hdr.kid = Some("es-1".into());
    let tok = jsonwebtoken::encode(&hdr, &claims(Some(ACME)), &jsonwebtoken::EncodingKey::from_secret(b"0123456789abcdef0123456789abcdef")).unwrap();
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &format!("Bearer {tok}"))]).await.unwrap();
    assert_eq!(r.json()["errors"][0]["code"], "alg_mismatch");
    let r = get(h.edge, "/acme/api/things", &[("Authorization", "Bearer klt_abc")]).await.unwrap();
    assert_eq!(r.status, 401);

    // valid HS256 + ES256; identity headers injected, client-forged ones stripped
    for tok in [h.hs_token(claims(Some(ACME))), h.es_token(claims(Some(ACME)))] {
        let r = get(
            h.edge,
            "/acme/api/things?x=1",
            &[
                ("Authorization", &format!("Bearer {tok}")),
                ("X-User-Id", "forged@evil.test"),
                ("X-Forwarded-Groups", "superadmin"),
                ("X-Kelta-Client-Ip", "6.6.6.6"),
                ("X-Tenant-ID", BETA),
                ("X-Geo-Country", "XX"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        let j = r.json();
        let hd = &j["headers"];
        assert_eq!(j["uri"], "/api/things?x=1");
        assert_eq!(hd["x-tenant-id"], serde_json::json!([ACME]));
        assert_eq!(hd["x-tenant-slug"], serde_json::json!(["acme"]));
        assert_eq!(hd["x-user-id"], serde_json::json!(["alice@example.test"]));
        assert_eq!(hd["x-forwarded-user"], serde_json::json!(["alice"]));
        assert_eq!(hd["x-user-type"], serde_json::json!(["INTERNAL"]));
        assert_eq!(hd["x-forwarded-groups"], serde_json::json!(["admins,sales"]));
        assert_eq!(hd["x-kelta-client-ip"], serde_json::json!(["127.0.0.1"]));
        assert!(hd.get("x-geo-country").is_none());
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    }

    // header claim only without a URL tenant; must match the JWT
    let tok = h.hs_token(claims(Some(BETA)));
    let r = get(h.edge, "/api/things", &[("Authorization", &format!("Bearer {tok}")), ("X-Tenant-ID", BETA)]).await.unwrap();
    assert_eq!(r.status, 200);
    let j = r.json();
    assert_eq!(j["headers"]["x-tenant-id"], serde_json::json!([BETA]));
    assert_eq!(j["headers"]["x-tenant-slug"], serde_json::json!(["beta"]));
    let r = get(h.edge, "/api/things", &[("Authorization", &format!("Bearer {tok}")), ("X-Tenant-ID", ACME)]).await.unwrap();
    assert_eq!(r.json()["errors"][0]["code"], "tenant_mismatch");
    // anonymous on a public path never keeps a header-claimed tenant
    let r = get(h.edge, "/api/public/x", &[("X-Tenant-Slug", "acme")]).await.unwrap();
    assert_eq!(r.status, 200);
    assert!(r.json()["headers"].get("x-tenant-id").is_none());

    // custom domain -> tenant without a slug in the path
    let req = "GET /api/public/y HTTP/1.1\r\nHost: portal.example.test\r\nConnection: close\r\n\r\n".to_string();
    let r = send_raw(h.edge, req.as_bytes()).await.unwrap();
    assert_eq!(r.json()["headers"]["x-tenant-id"], serde_json::json!([ACME]));
    assert_eq!(r.json()["uri"], "/api/public/y");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raw_target_is_forwarded_byte_for_byte() {
    let h = Harness::start(Opts::default()).await;
    let cases: &[(&str, &str)] = &[
        (
            "/acme/api/raw/things?filter[name][eq]=a%20b&sort=a%2Cb&page[size]=1",
            "/api/raw/things?filter[name][eq]=a%20b&sort=a%2Cb&page[size]=1",
        ),
        (
            "/acme/api/raw/files/a%2Fb/c%2F%2Fd?path=%2Fetc%2Fx&q=a+b%2Bc",
            "/api/raw/files/a%2Fb/c%2F%2Fd?path=%2Fetc%2Fx&q=a+b%2Bc",
        ),
        ("/api/raw/x?filter%5Bname%5D=%E2%82%AC", "/api/raw/x?filter%5Bname%5D=%E2%82%AC"),
        ("/acme/api/raw/x?a=%25252C&b=%00", "/api/raw/x?a=%25252C&b=%00"),
        ("/acme/api/raw/x?fields[type]=a,b&include=c.d", "/api/raw/x?fields[type]=a,b&include=c.d"),
    ];
    for (sent, expect) in cases {
        let r = get(h.edge, sent, &[]).await.unwrap();
        assert_eq!(r.status, 200, "{sent}: {}", String::from_utf8_lossy(&r.body));
        let head = r.json()["head"].as_str().unwrap().to_string();
        let line = head.lines().next().unwrap();
        assert_eq!(line, format!("GET {expect} HTTP/1.1"), "sent {sent}");
    }
    // the hyper/axum upstream sees the same target too (it accepts brackets)
    let r = get(h.edge, "/acme/api/public/t?filter[name][eq]=a%20b&s=a%2Cb", &[]).await.unwrap();
    assert_eq!(r.json()["uri"], "/api/public/t?filter[name][eq]=a%20b&s=a%2Cb");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn route_table_hot_swap_without_restart() {
    let h = Harness::start(Opts::default()).await;
    let pid = h.pid();
    let tok = h.hs_token(claims(Some(ACME)));
    let auth = format!("Bearer {tok}");
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &auth)]).await.unwrap();
    assert_eq!(r.json()["upstream"], "up1");

    // a long request in flight across the swap must complete on its old route
    let edge = h.edge;
    let inflight = tokio::spawn(async move { get(edge, "/api/slow?ms=400", &[]).await });
    tokio::time::sleep(Duration::from_millis(50)).await;

    // swap: /api/ now goes to up2
    std::fs::write(&h.routes_path, routes_json(2, h.up, h.raw, h.up2)).unwrap();
    let t0 = Instant::now();
    loop {
        let r = get(h.edge, "/acme/api/things", &[("Authorization", &auth)]).await.unwrap();
        if r.json()["upstream"] == "up2" {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(3), "swap not observed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let swap_ms = t0.elapsed().as_millis();
    let r = inflight.await.unwrap().unwrap();
    assert_eq!(r.status, 200);

    // a broken table is rejected; the old one keeps serving
    std::fs::write(&h.routes_path, "{ broken").unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let r = get(h.edge, "/acme/api/things", &[("Authorization", &auth)]).await.unwrap();
    assert_eq!(r.json()["upstream"], "up2");
    let m = h.metrics().await;
    assert_eq!(m["routes_version"], 2);
    assert!(m["route_rejected"].as_u64().unwrap() >= 1);
    assert_eq!(m["pid"], pid);
    eprintln!("route swap observed after {swap_ms} ms (poll 100 ms)");
}
