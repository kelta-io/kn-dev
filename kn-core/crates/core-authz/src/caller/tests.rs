//! The caller's binding (kn-dev spec p9/03 R2, p9/04 R15): which node a request binds, and which
//! caller checks admit a binding below the root. The assertion checks run before any read, so a
//! migrated database with one tenant row is the whole fixture.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use core_api::Gate as _;
use kn_db::migrate::Migrations;
use kn_db::testing::TestDatabase;
use kn_db::{DbOptions, NodeBinding, SchemaName, TenantId};
use kn_service::assertion::testing::TestSigner;
use kn_service::assertion::{self, Binding, Verifier};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::*;
use crate::records::RecordGate;

const AUDIENCE: &str = "kn-core";

struct Fixture {
    _tdb: TestDatabase,
    db: Db,
    tenant: TenantId,
    slug: String,
    signer: TestSigner,
    auth: Authenticator,
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = TestDatabase::provision(pool, connect).await;
        let migrations = Migrations::new("core", sqlx::migrate!("../kn-core/migrations"));
        kn_db::migrate::run(&tdb.database(), &[migrations], &[], &DbOptions::default())
            .await
            .unwrap();
        let db = tdb.db();
        let tenant = TenantId::generate();
        let slug = format!("t-{}", tenant.as_uuid().simple());
        let mut tx = db.begin_platform("test: one tenant").await.unwrap();
        tx.security_metadata_exclusive(tenant).await.unwrap();
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
            VALUES ($1, $2, $3, 'Test tenant', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant.as_uuid())
        .bind(&slug)
        .bind(format!("t_{}", tenant.as_uuid().simple()))
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let tenants = TenantRegistry::new(db.clone());
        tenants.load().await.unwrap();
        let signer = TestSigner::new();
        let auth = Authenticator::new(Verifier::new(signer.keys(), AUDIENCE), tenants, db.clone());
        Self {
            _tdb: tdb,
            db,
            tenant,
            slug,
            signer,
            auth,
        }
    }

    /// A `GET` of `/{slug}{path}` signed by `signer` for `subject`.
    fn head(&self, signer: &TestSigner, subject: Option<Uuid>, path: &str) -> RequestHead {
        let target = format!("/{}{path}", self.slug);
        let token = signer.for_request(AUDIENCE, self.tenant.as_uuid(), subject, "GET", &target);
        let mut headers = HeaderMap::new();
        headers.insert(assertion::HEADER, HeaderValue::from_str(&token).unwrap());
        RequestHead {
            method: Method::GET,
            uri: target.parse::<Uri>().unwrap(),
            headers,
        }
    }

    /// A signer that binds every subject to `node`.
    fn bound_at(&self, node: Uuid) -> TestSigner {
        self.signer.bound(Binding {
            node,
            assignment: Uuid::now_v7(),
        })
    }

    fn gate(&self) -> RecordGate {
        RecordGate::new(self.auth.clone(), self.db.clone())
    }
}

fn caller(id: TenantId, binding: Binding) -> Caller {
    let tenant = Arc::new(Tenant {
        id,
        slug: "acme".into(),
        name: "Acme".into(),
        edition: "PROFESSIONAL".into(),
        status: kn_service::TenantStatus::Active,
        data_schema: SchemaName::parse(&format!("t_{}", id.as_uuid().simple())).unwrap(),
        status_changed_at: jiff::Timestamp::UNIX_EPOCH,
        parent: None,
    });
    Caller {
        tenant,
        principal: Principal {
            tenant_id: id,
            user_id: Uuid::now_v7(),
            email: None,
            user_type: "INTERNAL".into(),
            status: ACTIVE.into(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            retired_at: None,
            email_verified_at: None,
            profile_id: None,
            profile_name: None,
            display_name: "Caller".into(),
            system_permissions: BTreeMap::new(),
            platform_admin: false,
            delegation: None,
            read_only_system: BTreeSet::new(),
            read_intent: false,
            staff: None,
            credential: None,
            assignment: None,
        },
        amr: None,
        client: None,
        binding,
    }
}

/// Kn-dev spec p9/03 R2, R39: the node a request's transactions bind is the verified assertion's
/// `nid`, never a header or a default; the root is the tenant's own id. A request with no
/// binding (no signed-in user: a guest, an anonymous request) binds the root, labelled.
#[sqlx::test(migrations = false)]
async fn node_binding_comes_from_the_assertion(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (node, user) = (Uuid::now_v7(), Uuid::now_v7());

    // The caller of a non-record route binds its own `nid`.
    let at_node = Binding {
        node,
        assignment: Uuid::now_v7(),
    };
    let at = caller(f.tenant, at_node);
    let bound = at.node_binding();
    // Kn-dev spec p9/06 R56: with the assignment; p9/07 R14: with the caller's user, whose own
    // assignments it reads.
    assert_eq!(
        bound,
        NodeBinding::assigned(node, at_node.assignment).with_user(at.principal.user_id)
    );
    assert_eq!(bound.label(), None, "a verified caller's binding carries no root label");
    let at_root = Binding {
        node: f.tenant.as_uuid(),
        assignment: Uuid::now_v7(),
    };
    assert_eq!(
        caller(f.tenant, at_root).node_binding(),
        NodeBinding::assigned(f.tenant.as_uuid(), at_root.assignment)
    );

    // The record gate: the assertion's `nid`, whatever else the request carries.
    let gate = f.gate();
    let mut head = f.head(&f.bound_at(node), Some(user), "/api/gadgets");
    head.headers.insert(
        "kn-org-node",
        HeaderValue::from_str(&f.tenant.as_uuid().to_string()).unwrap(),
    );
    let identity = admitted(&f, &head, gate.identify(&head)).await.unwrap();
    assert_eq!(
        gate.binding(&identity),
        assigned_at(node, gate.binding(&identity)).with_user(user)
    );
    assert!(!gate.at_root(&identity));
    assert_eq!(gate.subject(&identity), Some(user));

    // A user bound at the root binds the root, through the same path.
    let identity = gate
        .identify(&f.head(&f.signer, Some(user), "/api/gadgets"))
        .await
        .unwrap();
    assert_eq!(
        gate.binding(&identity),
        assigned_at(f.tenant.as_uuid(), gate.binding(&identity))
    );
    assert!(gate.at_root(&identity));

    // No signed-in user: no binding, so the root, with the gate's label (R38).
    let identity = gate.identify(&f.head(&f.signer, None, "/api/gadgets")).await.unwrap();
    let binding = gate.binding(&identity);
    assert_eq!(binding.label(), Some("core-authz:records"));
    assert!(gate.at_root(&identity));
}

/// `node` with the assignment `bound` carries (kn-dev spec p9/06 R56: a verified caller's binding
/// always carries one).
fn assigned_at(node: Uuid, bound: NodeBinding) -> NodeBinding {
    NodeBinding::assigned(node, bound.assignment().expect("a verified caller's assignment"))
}

/// Kn-dev spec p9/04 R15: outside the tree gate's admission, `Authenticator::tenant` refuses an
/// assertion bound below the root with `403 ORG_NODE_NOT_ENFORCED`, before anything is read, so a
/// route mounted without the gate refuses it: `signed_in` (and the settings API's
/// `authenticated` and `principal` above it) and the record gate's `identify` (the record routes
/// and the module route proxy). Inside the admission of that binding each passes.
#[sqlx::test(migrations = false)]
async fn tenant_needs_the_gate_for_a_non_root_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (node, user) = (Uuid::now_v7(), Uuid::now_v7());
    let below = f.bound_at(node);
    let gate = f.gate();
    for path in ["/api/me", "/api/accounts", "/modules/acc-x/plans"] {
        let head = f.head(&below, Some(user), path);
        let refused = f.auth.tenant(&head).unwrap_err();
        assert!(matches!(refused, Refusal::OrgNodeNotEnforced), "{refused:?}");
        let refused = f.auth.signed_in(&head).await.unwrap_err();
        assert!(matches!(refused, Refusal::OrgNodeNotEnforced), "{refused:?}");
        let refused = f.auth.authenticated(&head).await.err();
        assert!(matches!(refused, Some(Refusal::OrgNodeNotEnforced)), "{refused:?}");
        let refused = f.auth.principal(&head).await.unwrap_err();
        assert!(matches!(refused, Refusal::OrgNodeNotEnforced), "{refused:?}");
        let Err(refused) = gate.identify(&head).await else {
            panic!("identify refuses below the root without the gate: {path}");
        };
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert_eq!(refused.code(), "ORG_NODE_NOT_ENFORCED");

        // Inside the gate's admission of this binding, it passes, bound to its node.
        assert!(admitted(&f, &head, async { f.auth.tenant(&head) }).await.is_ok());
        let identity = admitted(&f, &head, gate.identify(&head)).await.unwrap();
        assert_eq!(
            gate.binding(&identity),
            assigned_at(node, gate.binding(&identity)).with_user(user)
        );
        // The principal read comes next; the user does not exist, so the ordinary `401`.
        let refused = admitted(&f, &head, f.auth.signed_in(&head)).await.unwrap_err();
        assert!(matches!(refused, Refusal::Unauthorized), "{refused:?}");
    }

    // A root binding needs no admission: it reads its principal next, which does not exist.
    let root = f.head(&f.signer, Some(user), "/api/collections");
    let refused = f.auth.signed_in(&root).await.unwrap_err();
    assert!(matches!(refused, Refusal::Unauthorized), "{refused:?}");
    assert!(gate.identify(&root).await.is_ok());
}

/// Kn-dev spec p9/04 R15: `asserted_tenant` (the webhook receiver's) keeps the same second key.
#[sqlx::test(migrations = false)]
async fn asserted_tenant_needs_the_gate_for_a_non_root_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let head = f.head(&f.bound_at(Uuid::now_v7()), Some(Uuid::now_v7()), "/hooks/a-flow");
    let refused = f.auth.asserted_tenant(&head).unwrap_err();
    assert!(matches!(refused, Refusal::OrgNodeNotEnforced), "{refused:?}");
    let (tenant, _) = admitted(&f, &head, async { f.auth.asserted_tenant(&head) })
        .await
        .unwrap();
    assert_eq!(tenant.id, f.tenant);
    let root = f.head(&f.signer, Some(Uuid::now_v7()), "/hooks/a-flow");
    assert!(f.auth.asserted_tenant(&root).is_ok());
    let guest = f.head(&f.signer, None, "/hooks/a-flow");
    assert!(f.auth.asserted_tenant(&guest).is_ok());
}

/// Runs `f` inside the tree gate's admission of `head`'s binding.
async fn admitted<F: std::future::Future>(fixture: &Fixture, head: &RequestHead, f: F) -> F::Output {
    let assertion = Verifier::new(fixture.signer.keys(), AUDIENCE)
        .verify(&head.headers, &head.method, &head.uri)
        .unwrap();
    crate::tree_gate::within_admission(&assertion, f).await
}
