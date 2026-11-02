#![allow(clippy::unwrap_used)]

use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{Method, Request, StatusCode};
use axum::routing::{get, post};
use tower::ServiceExt as _;

use super::*;

async fn probe(router: &Router, method: Method, uri: &str) -> (StatusCode, String) {
    let response = router
        .clone()
        .oneshot(Request::builder().method(method).uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// Finding 23: a path under a static prefix that the record routes should serve resolves to
/// the record handler.
#[tokio::test]
async fn static_prefixes_serve_record_subroutes() {
    let router: Router =
        Router::new()
            .route("/{slug}/api/collections/_define", post(|| async { "define" }))
            .route("/{slug}/api/collections/{name}/schema", get(|| async { "schema" }))
            .route("/{slug}/api/me/identity", get(|| async { "me" }))
            .route(
                "/{slug}/api/{collection}",
                get(|Path((_, c)): Path<(String, String)>| async move { format!("list {c}") }),
            )
            .route(
                "/{slug}/api/{collection}/{id}",
                get(|Path((_, c, id)): Path<(String, String, String)>| async move { format!("get {c} {id}") }),
            )
            .route(
                "/{slug}/api/{collection}/{id}/_history",
                get(|Path((_, c, id)): Path<(String, String, String)>| async move { format!("history {c} {id}") }),
            )
            .route(
                "/{slug}/api/{collection}/{id}/_history/{version}",
                get(
                    |Path((_, c, id, v)): Path<(String, String, String, String)>| async move {
                        format!("version {c} {id} {v}")
                    },
                ),
            );
    assert_eq!(
        probe(&router, Method::GET, "/t/api/collections").await.1,
        "list collections"
    );
    assert_eq!(
        probe(&router, Method::GET, "/t/api/collections/abc").await.1,
        "get collections abc"
    );
    assert_eq!(
        probe(&router, Method::GET, "/t/api/collections/abc/schema").await.1,
        "schema"
    );
    // Spec p1/03's history routes under the same static prefix (finding 23).
    assert_eq!(
        probe(&router, Method::GET, "/t/api/collections/abc/_history").await.1,
        "history collections abc"
    );
    assert_eq!(
        probe(&router, Method::GET, "/t/api/collections/abc/_history/2").await.1,
        "version collections abc 2"
    );
    assert_eq!(probe(&router, Method::GET, "/t/api/me/identity").await.1, "me");
    assert_eq!(probe(&router, Method::GET, "/t/api/me").await.1, "list me");
    assert_eq!(probe(&router, Method::GET, "/t/api/gadgets/1").await.1, "get gadgets 1");
    // A static write-only path answers 405 to GET (C3, finding 24).
    assert_eq!(
        probe(&router, Method::GET, "/t/api/collections/_define").await.0,
        StatusCode::METHOD_NOT_ALLOWED
    );
}

/// Finding 22: the reserved names are the union of the router's static segments (a kernel
/// collection's own segment reserves nothing), kn-protocol's prefixes and module prefixes.
#[test]
fn reserved_names_are_the_union() {
    let kernel: BTreeSet<String> = ["collections".to_owned()].into();
    let reserved = reserved_names(
        [
            "/{slug}/api/me/permissions",
            "/{slug}/api/admin/tenants",
            "/{slug}/api/collection-definitions",
            "/{slug}/api/collections/{name}",
            "/{slug}/api/{collection}",
            "/internal/tenants",
        ],
        &kernel,
        ["shop".to_owned()],
    );
    let expected: BTreeSet<String> = [
        "admin",
        "collection-definitions",
        "files",
        "images",
        "me",
        "modules",
        "shop",
        "webhooks",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(reserved, expected);
    assert_eq!(
        collisions(&reserved, [(1, "files".to_owned()), (2, "gadgets".to_owned())]),
        vec![(1, "files".to_owned())]
    );
}
