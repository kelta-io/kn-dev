//! P2/14 lifecycle-only tenant policy RPC: real HTTP, authoritative revision and tenant isolation.

use super::*;

fn path(tenant: TenantId, query: &str) -> String {
    format!("/internal/tenants/{tenant}/edge-route-policies{query}")
}

#[sqlx::test(migrations = false)]
async fn tenant_policy_rpc_requires_token_minimum_and_current_authoritative_head(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let valid = path(h.a.id, "?minGeneration=0");
    for token in [None, Some("wrong-token")] {
        let (status, _) = h.internal(Method::GET, &valid, token, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = h
            .internal(
                Method::GET,
                "/internal/tenants/not-a-uuid/edge-route-policies?bad=query",
                token,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "authentication precedes parsing");
    }
    for query in [
        "",
        "?minGeneration=-1",
        "?minGeneration=9007199254740992",
        "?minGeneration=0&minGeneration=1",
        "?minGeneration=1&extra=1",
    ] {
        assert_eq!(
            h.internal(Method::GET, &path(h.a.id, query), Some(TOKEN), None).await.0,
            StatusCode::BAD_REQUEST,
            "{query}",
        );
    }
    let (status, document) = h.internal(Method::GET, &valid, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{document}");
    assert_eq!(document["tenantId"], h.a.uuid().to_string());
    let generation = document["generation"].as_i64().unwrap();
    assert_eq!(document["inputHash"].as_str().unwrap().len(), 64);
    let ahead = path(h.a.id, &format!("?minGeneration={}", generation + 1));
    assert_eq!(
        h.internal(Method::GET, &ahead, Some(TOKEN), None).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        h.internal(Method::GET, &valid, Some(TOKEN), None).await.1,
        document,
        "an ahead request cannot compile or fill a document"
    );

    // Deliberately advance SQL without delivering an event, modeling a replica whose
    // follower has not received another writer's committed revision. Even minimum zero
    // must not expose its retained old complete document, and requests cannot rebuild it.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE authz_revision SET revision = revision + 1 WHERE tenant_id = $1")
        .bind(h.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            h.internal(Method::GET, &valid, Some(TOKEN), None).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    assert_eq!(
        h.internal(Method::GET, &path(h.b.id, "?minGeneration=0"), Some(TOKEN), None)
            .await
            .0,
        StatusCode::OK,
        "one tenant's stale bundle cannot close the other tenant",
    );
    sqlx::query("UPDATE tenant SET status = 'SUSPENDED' WHERE id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        h.internal(Method::GET, &path(h.b.id, "?minGeneration=0"), Some(TOKEN), None)
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE,
        "authoritative suspension is checked before retained document delivery",
    );
    let unknown = path(TenantId::generate(), "?minGeneration=0");
    assert_eq!(
        h.internal(Method::GET, &unknown, Some(TOKEN), None).await.0,
        StatusCode::NOT_FOUND
    );
}
