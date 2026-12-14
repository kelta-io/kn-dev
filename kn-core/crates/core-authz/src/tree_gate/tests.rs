//! Core's tree gate (kn-dev spec p9/04 R14, R18): a router of stand-in handlers behind the gate,
//! each recording that it ran. The gate only verifies and asks the table, so no database is
//! needed.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::Response;
use axum::routing::{any, get};
use kn_service::assertion::testing::TestSigner;
use kn_service::assertion::{self, Binding, Verifier};
use tower::ServiceExt as _;
use uuid::Uuid;

use super::*;

const AUDIENCE: &str = "kn-core";

/// What ran, in order: a layer's or a handler's name.
#[derive(Clone, Default)]
struct Ran(Arc<Mutex<Vec<&'static str>>>);

impl Ran {
    fn push(&self, name: &'static str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(name);
    }

    fn take(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Fixture {
    signer: TestSigner,
    tenant: Uuid,
    ran: Ran,
    router: Router,
}

fn settings() -> kn_settings::Settings {
    kn_settings::Settings::new(
        Arc::new(kn_settings::testing::StaticLayers::new(kn_settings::Layers::default())),
        core_settings::definitions::fallback_registry(),
    )
}

impl Fixture {
    /// Core's shapes that matter here: the generic record routes, a literal `/api/me`, the
    /// module catch-all, an internal route and the tenantless JWKS. `plans` stands where
    /// `operation_plans::consume::layer` stands: inside the gate.
    fn new() -> Self {
        let signer = TestSigner::new();
        let ran = Ran::default();
        let handler = |name: &'static str, ran: Ran| {
            move || {
                let ran = ran.clone();
                async move {
                    ran.push(name);
                    StatusCode::OK
                }
            }
        };
        let plans = {
            let ran = ran.clone();
            move |request: Request, next: Next| {
                let ran = ran.clone();
                async move {
                    ran.push("plans");
                    next.run(request).await
                }
            }
        };
        let gate = TreeGate {
            verifier: Arc::new(Verifier::new(signer.keys(), AUDIENCE)),
            settings: settings(),
        };
        let router = Router::new()
            .route("/{slug}/api/{collection}", any(handler("collection", ran.clone())))
            .route("/{slug}/api/{collection}/{id}", any(handler("record", ran.clone())))
            .route("/{slug}/api/me", any(handler("me", ran.clone())))
            .route("/{slug}/modules/{*rest}", any(handler("module", ran.clone())))
            .route("/internal/tenants", get(handler("internal", ran.clone())))
            .route("/api/modules/.well-known/jwks.json", get(handler("jwks", ran.clone())))
            .route_layer(from_fn(plans))
            .route_layer(from_fn_with_state(gate, layer));
        Self {
            signer,
            tenant: Uuid::now_v7(),
            ran,
            router,
        }
    }

    fn below(&self) -> TestSigner {
        self.signer.bound(Binding {
            node: Uuid::now_v7(),
            assignment: Uuid::now_v7(),
        })
    }

    fn at_root(&self) -> TestSigner {
        self.signer.bound(Binding {
            node: self.tenant,
            assignment: Uuid::now_v7(),
        })
    }

    fn request(&self, method: &str, target: &str, token: Option<String>) -> Request {
        let mut request = Request::builder()
            .method(method)
            .uri(target)
            .body(Body::empty())
            .unwrap();
        if let Some(token) = token {
            request
                .headers_mut()
                .insert(assertion::HEADER, HeaderValue::from_str(&token).unwrap());
        }
        request
    }

    fn signed(&self, signer: &TestSigner, method: &str, path: &str) -> Request {
        let target = format!("/acme{path}");
        let token = signer.for_request(AUDIENCE, self.tenant, Some(Uuid::now_v7()), method, &target);
        self.request(method, &target, Some(token))
    }

    async fn send(&self, request: Request) -> (StatusCode, Vec<&'static str>, String) {
        let response: Response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        (status, self.ran.take(), String::from_utf8_lossy(&body).into_owned())
    }

    async fn refused(&self, request: Request) {
        let (status, ran, body) = self.send(request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(body.contains("ORG_NODE_NOT_ENFORCED"), "{body}");
        assert!(ran.is_empty(), "nothing inside the gate ran: {ran:?}");
    }

    async fn passed(&self, request: Request, handler: &'static str) {
        let (status, ran, body) = self.send(request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(ran, ["plans", handler]);
    }
}

/// R14: a `root-only` operation is `403 ORG_NODE_NOT_ENFORCED` for a non-root binding before any
/// other layer or handler runs; at the root the same request reaches its handler.
#[tokio::test]
async fn root_only_refused_before_the_handler() {
    let f = Fixture::new();
    let below = f.below();
    for (method, path) in [
        ("GET", "/api/credentials"),
        // Kn-dev spec p9/05 R13: the collection's history stays root-only.
        ("GET", "/api/accounts/_history"),
        ("POST", "/api/collection-definitions"),
        ("PUT", "/api/accounts/x01"),
        ("DELETE", "/api/me"),
    ] {
        f.refused(f.signed(&below, method, path)).await;
    }
    f.passed(f.signed(&f.at_root(), "GET", "/api/credentials"), "collection")
        .await;
}

/// R14, C5: core asks with the concrete path, so a literal contract operation that core serves
/// through a generic template keeps its own tag: `GET /api/credentials` is `root-only` though
/// `/{slug}/api/{collection}` serves it, and `GET /api/accounts` (`reach`) passes.
#[tokio::test]
async fn a_literal_operation_keeps_its_tag_through_a_generic_route() {
    let f = Fixture::new();
    let below = f.below();
    let table = table().unwrap();
    assert_eq!(
        table.scope_of("core", Base::Root, Method::Get, &["api", "credentials"]),
        Some(Scope::RootOnly)
    );
    f.refused(f.signed(&below, "GET", "/api/credentials")).await;
    f.refused(f.signed(&below, "GET", "/api/tenant-modules")).await;
    f.passed(f.signed(&below, "GET", "/api/accounts"), "collection").await;
}

/// R14: under `/{slug}/modules/<id>/…` the gate asks the module's owner, never core's entries.
#[tokio::test]
async fn module_catch_all_asks_the_module_owner() {
    assert_eq!(
        question("/acme/modules/kn-files/attachments/x01"),
        Some((
            "module:kn-files".to_owned(),
            vec!["modules".into(), "kn-files".into(), "attachments".into(), "x01".into()]
        ))
    );
    assert_eq!(question("/acme/api/accounts").unwrap().0, "core");
    let f = Fixture::new();
    let below = f.below();
    // A module with no operations in kn-protocol has no entry: its route handler decides by the
    // route's own `tree` (kn-dev spec p9/06 R45, `module_route_without_entry_reads_the_registry`).
    f.passed(f.signed(&below, "GET", "/modules/acc-x/plans"), "module")
        .await;
    let t = table().unwrap();
    for entry in t.entries().filter(|e| e.owner.starts_with("module:") && e.tenant) {
        let path: String = entry
            .pattern
            .split('/')
            .map(|s| if s.starts_with('{') { "x01" } else { s })
            .collect::<Vec<_>>()
            .join("/");
        let request = f.signed(&below, &entry.method.to_string(), &path);
        if entry.tree.scope.admits_non_root() {
            f.passed(request, "module").await;
        } else {
            f.refused(request).await;
        }
    }
}

/// R14 (reviewer bot B4): the gate is outside the plan layer, so a refused request with
/// `Kn-Operation-Plan` reaches no reservation.
#[tokio::test]
async fn gate_runs_before_plan_consume() {
    let f = Fixture::new();
    let mut request = f.signed(&f.below(), "POST", "/api/collection-definitions");
    request.headers_mut().insert(
        kn_service::operation_plan::HEADER,
        HeaderValue::from_static("0193a0b4-0000-7000-8000-000000000000"),
    );
    f.refused(request).await;
}

/// R11, R14: `reach`, `self` and `subtree-admin` admit a non-root binding, and the request runs
/// inside the admission of that binding only.
#[tokio::test]
async fn admits_reach_self_and_subtree_admin() {
    let f = Fixture::new();
    let below = f.below();
    f.passed(f.signed(&below, "GET", "/api/me"), "me").await;
    f.passed(f.signed(&below, "GET", "/api/accounts/x01"), "record").await;
    f.passed(f.signed(&below, "PATCH", "/api/accounts/x01"), "record").await;
    f.passed(f.signed(&below, "POST", "/api/me/tokens"), "record").await;
    assert!(Scope::SubtreeAdmin.admits_non_root());

    // Inside the admission, the binding it admitted passes R15's second key; another assignment
    // or another tenant does not, and nothing passes outside it.
    let assertion = |signer: &TestSigner, tenant: Uuid| {
        let target = "/acme/api/me";
        let token = signer.for_request(AUDIENCE, tenant, Some(Uuid::now_v7()), "GET", target);
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(assertion::HEADER, HeaderValue::from_str(&token).unwrap());
        Verifier::new(f.signer.keys(), AUDIENCE)
            .verify(&headers, &axum::http::Method::GET, &target.parse().unwrap())
            .unwrap()
    };
    let admitted_one = assertion(&below, f.tenant);
    let other = assertion(&f.below(), f.tenant);
    assert!(!admitted(f.tenant, &admitted_one), "no admission outside the gate");
    within_admission(&admitted_one, async {
        assert!(admitted(f.tenant, &admitted_one));
        assert!(!admitted(f.tenant, &other), "another assignment");
        assert!(!admitted(Uuid::now_v7(), &admitted_one), "another tenant");
    })
    .await;
    let root = assertion(&f.at_root(), f.tenant);
    assert!(admitted(f.tenant, &root), "a root binding needs no admission");
}

/// R14 (reviewer bot N3): an assertion without a binding (a guest's `tid`-only one), no
/// assertion and a root binding pass untouched, on any operation.
#[tokio::test]
async fn no_binding_passes_through() {
    let f = Fixture::new();
    let target = "/acme/api/credentials";
    let guest = f.signer.for_request(AUDIENCE, f.tenant, None, "GET", target);
    f.passed(f.request("GET", target, Some(guest)), "collection").await;
    f.passed(f.request("GET", target, None), "collection").await;
    f.passed(f.signed(&f.at_root(), "GET", "/api/credentials"), "collection")
        .await;
}

/// R14: an assertion that fails verification passes to the handler, which answers `401` as it
/// always does: the gate only refuses.
#[tokio::test]
async fn a_bad_assertion_passes_to_the_handler() {
    let f = Fixture::new();
    let below = f.below();
    let other_key = TestSigner::new().bound(Binding {
        node: Uuid::now_v7(),
        assignment: Uuid::now_v7(),
    });
    f.passed(f.signed(&other_key, "GET", "/api/credentials"), "collection")
        .await;
    // Signed for another path: `htu` fails.
    let token = below.for_request(AUDIENCE, f.tenant, Some(Uuid::now_v7()), "GET", "/acme/api/me");
    f.passed(f.request("GET", "/acme/api/credentials", Some(token)), "collection")
        .await;
    f.passed(
        f.request("GET", "/acme/api/credentials", Some("x".into())),
        "collection",
    )
    .await;
}

/// R14 (reviewer bot N3): `/internal/**` and the tenantless JWKS share the router and are not
/// gated, whatever they carry.
#[tokio::test]
async fn internal_routes_are_not_gated() {
    let f = Fixture::new();
    let below = f.below();
    for (path, handler) in [
        ("/internal/tenants", "internal"),
        ("/api/modules/.well-known/jwks.json", "jwks"),
    ] {
        let token = below.for_request(AUDIENCE, f.tenant, Some(Uuid::now_v7()), "GET", path);
        f.passed(f.request("GET", path, Some(token)), handler).await;
    }
}

/// R18: a delegated token and a PAT carry their source's binding, so the gate treats them as a
/// session's token.
#[tokio::test]
async fn delegated_token_takes_its_binding() {
    let f = Fixture::new();
    let below = f.below();
    let target = "/acme/api/credentials";
    let (user, actor) = (Uuid::now_v7(), Uuid::now_v7());
    let delegated = below.for_request_delegated(AUDIENCE, f.tenant, user, actor, "GET", target);
    f.refused(f.request("GET", target, Some(delegated))).await;
    let pat = below.for_request_with_pat(AUDIENCE, f.tenant, user, "GET", target, (i64::MAX / 2, Uuid::now_v7()));
    f.refused(f.request("GET", target, Some(pat))).await;
    let target = "/acme/api/me";
    let delegated = below.for_request_delegated(AUDIENCE, f.tenant, user, actor, "GET", target);
    f.passed(f.request("GET", target, Some(delegated)), "me").await;
    let at_root = f
        .at_root()
        .for_request_delegated(AUDIENCE, f.tenant, user, actor, "GET", "/acme/api/credentials");
    f.passed(f.request("GET", "/acme/api/credentials", Some(at_root)), "collection")
        .await;
}

/// R14: a percent-encoded `_` is still a sub-resource: the decoded segment never matches a
/// parameter.
#[tokio::test]
async fn an_encoded_underscore_stays_a_sub_resource() {
    // `_history` is root-only (kn-dev spec p9/05 R13); `_aggregate` opened in p9/05.
    assert!(admits(&axum::http::Method::GET, "/acme/api/accounts/%5Fhistory").is_none());
    assert!(admits(&axum::http::Method::GET, "/acme/api/accounts/x01").is_some());
    assert!(admits(&axum::http::Method::OPTIONS, "/acme/api/me").is_none());
    assert_eq!(question("/"), None);
}

/// Kn-dev spec p9/06 R45: a module with no entry in the table is decided by the matched route's
/// own `tree`: the gate admits the call to the module-route handler only (no other route under
/// the path is deferred), and [`module_route_admits`] passes a `self` route alone; an in-tree
/// module's routes keep their entries whatever the route says.
#[tokio::test]
async fn module_route_without_entry_reads_the_registry() {
    use axum::http::Method as Http;
    assert_eq!(
        verdict(&Http::GET, "/acme/modules/acc-x/plans", "/{slug}/modules/{*rest}"),
        Verdict::Deferred
    );
    assert_eq!(
        verdict(&Http::GET, "/acme/modules/acc-x/plans", "/{slug}/api/{collection}"),
        Verdict::Refused
    );
    let path = "/acme/modules/acc-x/mine";
    assert!(module_route_admits(&Http::GET, path, Some(Scope::Own)));
    for tree in [None, Some(Scope::RootOnly), Some(Scope::Reach), Some(Scope::Public)] {
        assert!(!module_route_admits(&Http::GET, path, tree), "{tree:?}");
    }
    // An in-tree module: its root-only entries stay refused, at the gate and in the handler.
    let t = table().unwrap();
    if let Some(entry) = t
        .entries()
        .find(|e| e.owner.starts_with("module:") && e.tenant && e.tree.scope == Scope::RootOnly)
    {
        let concrete: String = entry
            .pattern
            .split('/')
            .map(|s| if s.starts_with('{') { "x01" } else { s })
            .collect::<Vec<_>>()
            .join("/");
        let path = format!("/acme{concrete}");
        let method = Http::from_bytes(entry.method.to_string().as_bytes()).unwrap();
        assert_eq!(verdict(&method, &path, "/{slug}/modules/{*rest}"), Verdict::Refused);
        assert!(!module_route_admits(&method, &path, Some(Scope::Own)));
    }
    let f = Fixture::new();
    f.passed(f.signed(&f.below(), "GET", "/modules/acc-x/mine"), "module")
        .await;
}

/// Kn-dev spec p9/07 R31, R33: the literal operations of `org-admin.yaml` beat the generic
/// `/api/{collection}` entry, so a node admin's request on them is `subtree-admin`; a user create
/// and a node type write are `root-only`; a delegated request is refused every `subtree-admin`
/// operation.
#[test]
fn literal_operations_are_subtree_admin() {
    use axum::http::Method as M;
    for (method, path) in [
        (M::GET, "/acme/api/users"),
        (M::PATCH, "/acme/api/users/x01"),
        (M::GET, "/acme/api/org-nodes"),
        (M::POST, "/acme/api/org-nodes"),
        (M::DELETE, "/acme/api/org-nodes/x01"),
        (M::GET, "/acme/api/org-node-types/x01"),
        (M::POST, "/acme/api/org-assignments"),
        (M::PATCH, "/acme/api/org-assignments/x01"),
        (M::POST, "/acme/api/org-node-invitations"),
        (M::GET, "/acme/api/admin/users/x01/tokens"),
        (M::DELETE, "/acme/api/admin/users/x01/tokens/x02"),
    ] {
        assert_eq!(admits(&method, path), Some(Scope::SubtreeAdmin), "{method} {path}");
    }
    assert_eq!(admits(&M::GET, "/acme/api/assignable-profiles"), Some(Scope::Own));
    for (method, path) in [
        (M::POST, "/acme/api/users"),
        (M::POST, "/acme/api/org-node-types"),
        (M::PATCH, "/acme/api/org-node-types/x01"),
        (M::POST, "/acme/api/admin/users/x01/tokens"),
    ] {
        assert_eq!(admits(&method, path), None, "{method} {path}");
    }
    // The generic history route is `reach` since p9/05 (R15); core refuses a system collection's
    // history below the root (p9/05 R16), a node admin's included: it is not a literal operation.
    assert_eq!(admits(&M::GET, "/acme/api/users/x01/_history"), Some(Scope::Reach));
    use kn_service::assertion::Amr;
    assert!(delegated_refused(Scope::SubtreeAdmin, Some(Amr::Delegated)));
    assert!(!delegated_refused(Scope::SubtreeAdmin, Some(Amr::Oidc)));
    assert!(!delegated_refused(Scope::Reach, Some(Amr::Delegated)));
    assert_eq!(delegated_error().status(), axum::http::StatusCode::FORBIDDEN);
}
