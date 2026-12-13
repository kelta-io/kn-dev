//! The interim org-tree guard (kn-dev spec p9/02 R28, C12; p9/03 R34, C14).
//!
//! Until slice 04 tags every operation with `x-kn-tree`, every service but core ignores a
//! credential's org node. So a credential bound to an assignment whose node is not the tenant's
//! root (`nid != tid`) passes the edge only on [`NON_ROOT_ROUTES`], routes that read or change
//! only the caller; on any other edge-verified route it answers `403 ORG_NODE_NOT_ENFORCED`,
//! after the credential and its binding are verified and before the route check. Root bindings
//! are never refused. Each later slice that scopes a surface widens the list in its PR, naming
//! itself on the entry: slice 03 opens kn-core's record routes (`/api/*`, `/api/*/*`), which core
//! scopes to the binding's reach and refuses off them itself (spec p9/03 R34, R35).
//!
//! It is a mechanism, not configuration (CLAUDE.md rule 1): no tenant or operator wants it
//! different, and it ends with slice 04.

use kn_routes::{Base, Method, Service, Target};
use kn_service::assertion::Binding;
use uuid::Uuid;

/// One route a non-root binding may call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The base the path starts at.
    pub base: Base,
    /// The one upstream, or `None` for any route (spec p9/03 C14): the record route shapes match
    /// kn-notify's and kn-files' `/api/…` routes too, which ignore the binding.
    pub target: Option<Service>,
    /// The one method, or `None` for every method.
    pub method: Option<Method>,
    /// The path after the base and the slug; a `*` segment matches exactly one non-empty segment
    /// that does not start with `_` (`_aggregate`, `_search`: spec p9/03 R34).
    pub path: &'static str,
    /// The slice that added the entry (`p9/02`).
    pub slice: &'static str,
}

impl Entry {
    const fn get(path: &'static str, slice: &'static str) -> Self {
        Self {
            base: Base::Root,
            target: None,
            method: Some(Method::Get),
            path,
            slice,
        }
    }

    /// A `Base::Root` route of kn-core only (spec p9/03 R34).
    const fn core(method: Method, path: &'static str, slice: &'static str) -> Self {
        Self {
            base: Base::Root,
            target: Some(Service::Core),
            method: Some(method),
            path,
            slice,
        }
    }

    const fn issuer(method: Option<Method>, path: &'static str, slice: &'static str) -> Self {
        Self {
            base: Base::Issuer,
            target: None,
            method,
            path,
            slice,
        }
    }

    /// Whether a request of `method` to `rest` (the segments after the base and the slug) under
    /// `base`, on a route of `target`, is this entry's.
    pub fn matches(&self, base: Base, target: Target, method: Method, rest: &[&str]) -> bool {
        if self.base != base || self.method.is_some_and(|only| only != method) {
            return false;
        }
        if self.target.is_some_and(|only| target != Target::Service(only)) {
            return false;
        }
        let mut pattern = self.path.split('/').skip(1);
        let mut segments = rest.iter();
        loop {
            match (pattern.next(), segments.next()) {
                (None, None) => return true,
                (Some("*"), Some(segment)) if !segment.is_empty() && !segment.starts_with('_') => {}
                (Some(literal), Some(segment)) if literal == *segment => {}
                _ => return false,
            }
        }
    }
}

/// The routes a non-root binding may call (kn-dev spec p9/02 R28): the shell's boot loads and
/// their safe-mode forms, the caller's own assignments, and kn-identity's per-user routes; and
/// kn-core's record routes (p9/03 R34), which core scopes to the binding's reach.
pub const NON_ROOT_ROUTES: &[Entry] = &[
    Entry::get("/api/me", "p9/02"),
    Entry::get("/api/me/settings", "p9/02"),
    Entry::get("/api/ui/manifest", "p9/02"),
    Entry::get("/api/ui/messages", "p9/02"),
    Entry::get("/api/ui/safe/manifest", "p9/02"),
    Entry::get("/api/ui/safe/messages", "p9/02"),
    Entry::get("/api/me/org-assignments", "p9/02"),
    Entry::issuer(None, "/user-sign-outs", "p9/02"),
    Entry::issuer(None, "/device-sessions", "p9/02"),
    Entry::issuer(None, "/device-sessions/*", "p9/02"),
    Entry::issuer(None, "/mfa-factors", "p9/02"),
    Entry::issuer(None, "/mfa-factors/*", "p9/02"),
    Entry::issuer(None, "/federated-identities", "p9/02"),
    Entry::issuer(None, "/federated-identities/*", "p9/02"),
    Entry::issuer(None, "/app-consents", "p9/02"),
    Entry::issuer(None, "/app-consents/*", "p9/02"),
    Entry::issuer(Some(Method::Post), "/device-approvals", "p9/02"),
    Entry::core(Method::Get, "/api/*", "p9/03"),
    Entry::core(Method::Post, "/api/*", "p9/03"),
    Entry::core(Method::Get, "/api/*/*", "p9/03"),
    Entry::core(Method::Patch, "/api/*/*", "p9/03"),
    Entry::core(Method::Delete, "/api/*/*", "p9/03"),
];

/// Whether a credential bound to `binding` in `tenant` may make this request on a route of
/// `target`: always at the root, else only on [`NON_ROOT_ROUTES`].
pub fn admits(binding: Binding, tenant: Uuid, base: Base, target: Target, method: Method, rest: &[&str]) -> bool {
    binding.is_root(tenant)
        || NON_ROOT_ROUTES
            .iter()
            .any(|entry| entry.matches(base, target, method, rest))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, EdgeBuilder};

    /// Each entry, by name, with the slice that added it: a change to the list changes this test.
    #[test]
    fn every_entry_names_its_slice() {
        type Named<'a> = (Base, Option<Service>, Option<Method>, &'a str, &'a str);
        let named: Vec<Named<'_>> = NON_ROOT_ROUTES
            .iter()
            .map(|entry| (entry.base, entry.target, entry.method, entry.path, entry.slice))
            .collect();
        let get = Some(Method::Get);
        let core = Some(Service::Core);
        assert_eq!(
            named,
            [
                (Base::Root, None, get, "/api/me", "p9/02"),
                (Base::Root, None, get, "/api/me/settings", "p9/02"),
                (Base::Root, None, get, "/api/ui/manifest", "p9/02"),
                (Base::Root, None, get, "/api/ui/messages", "p9/02"),
                (Base::Root, None, get, "/api/ui/safe/manifest", "p9/02"),
                (Base::Root, None, get, "/api/ui/safe/messages", "p9/02"),
                (Base::Root, None, get, "/api/me/org-assignments", "p9/02"),
                (Base::Issuer, None, None, "/user-sign-outs", "p9/02"),
                (Base::Issuer, None, None, "/device-sessions", "p9/02"),
                (Base::Issuer, None, None, "/device-sessions/*", "p9/02"),
                (Base::Issuer, None, None, "/mfa-factors", "p9/02"),
                (Base::Issuer, None, None, "/mfa-factors/*", "p9/02"),
                (Base::Issuer, None, None, "/federated-identities", "p9/02"),
                (Base::Issuer, None, None, "/federated-identities/*", "p9/02"),
                (Base::Issuer, None, None, "/app-consents", "p9/02"),
                (Base::Issuer, None, None, "/app-consents/*", "p9/02"),
                (Base::Issuer, None, Some(Method::Post), "/device-approvals", "p9/02"),
                (Base::Root, core, get, "/api/*", "p9/03"),
                (Base::Root, core, Some(Method::Post), "/api/*", "p9/03"),
                (Base::Root, core, get, "/api/*/*", "p9/03"),
                (Base::Root, core, Some(Method::Patch), "/api/*/*", "p9/03"),
                (Base::Root, core, Some(Method::Delete), "/api/*/*", "p9/03"),
            ]
        );
        for entry in NON_ROOT_ROUTES {
            let (phase, slice) = entry.slice.split_once('/').unwrap();
            assert!(
                phase.strip_prefix('p').is_some_and(|n| n.parse::<u8>().is_ok()) && slice.parse::<u8>().is_ok(),
                "{entry:?} names no slice"
            );
        }
    }

    fn non_root(tenant: Uuid) -> Binding {
        let binding = Binding {
            node: Uuid::now_v7(),
            assignment: Uuid::now_v7(),
        };
        assert!(!binding.is_root(tenant));
        binding
    }

    const CORE: Target = Target::Service(Service::Core);
    const IDENTITY: Target = Target::Service(Service::Identity);
    const NOTIFY: Target = Target::Service(Service::Notify);
    const MODULES: Target = Target::Handler(kn_routes::Handler::ModuleRoutes);

    /// The route target a case of the tests runs on: kn-identity's on the issuer base, a module
    /// route's handler under `/modules`, else kn-core's.
    fn target_of(base: Base, rest: &[&str]) -> Target {
        match (base, rest.first()) {
            (Base::Issuer, _) => IDENTITY,
            (_, Some(&"modules")) => MODULES,
            _ => CORE,
        }
    }

    /// R28: the realtime socket, module routes, kn-identity's admin routes and every API path
    /// off the list refuse a non-root binding; the list's own routes admit it, by method; a root
    /// binding passes everywhere.
    #[test]
    fn refuses_realtime_and_module_routes() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let root = Binding {
            node: tenant,
            assignment: Uuid::now_v7(),
        };
        let refused: &[(Base, Method, &[&str])] = &[
            (Base::Root, Method::Get, &["ws", "realtime"]),
            (Base::Root, Method::Get, &["modules", "acc-x", "plans"]),
            (Base::Root, Method::Post, &["modules", "acc-x", "checkout-sessions"]),
            (Base::Issuer, Method::Post, &["claim-links"]),
            (Base::Issuer, Method::Post, &["user-invitations"]),
            (Base::Issuer, Method::Post, &["admin-password-resets"]),
            (Base::Issuer, Method::Post, &["account-unlocks"]),
            (Base::Issuer, Method::Get, &["device-approvals"]),
            (Base::Root, Method::Put, &["api", "users", "u"]),
            (Base::Root, Method::Post, &["api", "me", "tokens"]),
            (Base::Root, Method::Patch, &["api", "me"]),
            (Base::Root, Method::Delete, &["api", "me"]),
            (Base::Root, Method::Post, &["api", "ui", "safe", "entries"]),
            (Base::Root, Method::Get, &["api", "users", "u", "roles"]),
            (Base::Issuer, Method::Get, &["api", "me"]),
            (Base::Root, Method::Get, &["device-sessions"]),
            (Base::Issuer, Method::Get, &["device-sessions", "a", "b"]),
            (Base::Issuer, Method::Get, &["device-sessions", ""]),
        ];
        for (base, method, rest) in refused {
            let target = target_of(*base, rest);
            assert!(
                !admits(bound, tenant, *base, target, *method, rest),
                "{base:?} {method:?} {rest:?}"
            );
            assert!(admits(root, tenant, *base, target, *method, rest), "root: {rest:?}");
        }
        let admitted: &[(Base, Method, &[&str])] = &[
            (Base::Root, Method::Get, &["api", "me"]),
            (Base::Root, Method::Get, &["api", "me", "settings"]),
            (Base::Root, Method::Get, &["api", "ui", "manifest"]),
            (Base::Root, Method::Get, &["api", "ui", "safe", "messages"]),
            (Base::Root, Method::Get, &["api", "me", "org-assignments"]),
            (Base::Issuer, Method::Post, &["user-sign-outs"]),
            (Base::Issuer, Method::Delete, &["device-sessions", "0190"]),
            (Base::Issuer, Method::Delete, &["mfa-factors", "f"]),
            (Base::Issuer, Method::Get, &["app-consents", "c"]),
            (Base::Issuer, Method::Post, &["device-approvals"]),
        ];
        for (base, method, rest) in admitted {
            assert!(
                admits(bound, tenant, *base, target_of(*base, rest), *method, rest),
                "{base:?} {method:?} {rest:?}"
            );
        }
    }

    /// p9/03 R34: kn-core's record routes admit a non-root binding (core scopes them to its
    /// reach): list and create on `/api/*`, read, update and delete on `/api/*/*`; any other
    /// method or depth stays refused, and the same shapes on another upstream stay refused.
    #[test]
    fn record_routes_open_for_core_only() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let admitted: &[(Method, &[&str])] = &[
            (Method::Get, &["api", "accounts"]),
            (Method::Post, &["api", "accounts"]),
            (Method::Get, &["api", "accounts", "0190"]),
            (Method::Patch, &["api", "accounts", "0190"]),
            (Method::Delete, &["api", "accounts", "0190"]),
        ];
        for (method, rest) in admitted {
            assert!(
                admits(bound, tenant, Base::Root, CORE, *method, rest),
                "{method:?} {rest:?}"
            );
            for other in [NOTIFY, IDENTITY, Target::Service(Service::Shell), MODULES] {
                assert!(
                    !admits(bound, tenant, Base::Root, other, *method, rest),
                    "{other:?} {method:?} {rest:?}"
                );
            }
        }
        let refused: &[(Base, Method, &[&str])] = &[
            (Base::Root, Method::Patch, &["api", "accounts"]),
            (Base::Root, Method::Delete, &["api", "accounts"]),
            (Base::Root, Method::Put, &["api", "accounts"]),
            (Base::Root, Method::Post, &["api", "accounts", "0190"]),
            (Base::Root, Method::Put, &["api", "accounts", "0190"]),
            (Base::Root, Method::Get, &["api", "accounts", "0190", "orgNode"]),
            (Base::Root, Method::Get, &["api"]),
            (Base::Root, Method::Get, &["api", ""]),
            (Base::Root, Method::Get, &["api", "accounts", ""]),
            (Base::Root, Method::Get, &["accounts"]),
            (Base::Root, Method::Get, &["accounts", "0190"]),
            (Base::Issuer, Method::Get, &["api", "accounts"]),
        ];
        for (base, method, rest) in refused {
            assert!(
                !admits(bound, tenant, *base, CORE, *method, rest),
                "{base:?} {method:?} {rest:?}"
            );
        }
    }

    /// p9/03 R34: a `*` segment never matches a segment that starts with `_`, so a collection's
    /// sub-resources (`_aggregate`, `_search`, …) stay refused to a non-root binding, and so does
    /// a per-user issuer route's.
    #[test]
    fn underscore_segments_stay_closed() {
        let tenant = Uuid::now_v7();
        let bound = non_root(tenant);
        let refused: &[(Base, Target, Method, &[&str])] = &[
            (Base::Root, CORE, Method::Get, &["api", "_search"]),
            (Base::Root, CORE, Method::Post, &["api", "_search"]),
            (Base::Root, CORE, Method::Get, &["api", "accounts", "_aggregate"]),
            (Base::Root, CORE, Method::Get, &["api", "accounts", "_search"]),
            (Base::Root, CORE, Method::Get, &["api", "accounts", "_history"]),
            (Base::Root, CORE, Method::Patch, &["api", "accounts", "_bulk"]),
            (Base::Root, CORE, Method::Delete, &["api", "accounts", "_all"]),
            (Base::Root, CORE, Method::Get, &["api", "_accounts", "0190"]),
            (Base::Issuer, IDENTITY, Method::Get, &["device-sessions", "_all"]),
        ];
        for (base, target, method, rest) in refused {
            assert!(
                !admits(bound, tenant, *base, *target, *method, rest),
                "{base:?} {method:?} {rest:?}"
            );
        }
        // A `_` later in a segment is an ordinary character.
        assert!(admits(
            bound,
            tenant,
            Base::Root,
            CORE,
            Method::Get,
            &["api", "line_items"]
        ));
        assert!(admits(
            bound,
            tenant,
            Base::Root,
            CORE,
            Method::Get,
            &["api", "accounts", "a_b"]
        ));
    }

    /// p9/03 C14: an entry with a target matches only a route of that target; an entry without
    /// one matches a route of any target, an edge handler's included.
    #[test]
    fn target_limits_an_entry() {
        let record = Entry::core(Method::Get, "/api/*", "p9/03");
        assert!(record.matches(Base::Root, CORE, Method::Get, &["api", "accounts"]));
        for other in [
            Target::Service(Service::Cli),
            IDENTITY,
            NOTIFY,
            Target::Service(Service::Shell),
            MODULES,
            Target::Handler(kn_routes::Handler::NotFound),
        ] {
            assert!(
                !record.matches(Base::Root, other, Method::Get, &["api", "accounts"]),
                "{other:?}"
            );
        }
        let me = Entry::get("/api/me", "p9/02");
        for any in [CORE, NOTIFY, Target::Handler(kn_routes::Handler::NotFound)] {
            assert!(me.matches(Base::Root, any, Method::Get, &["api", "me"]), "{any:?}");
        }
    }

    fn reply_code(decision: Decision) -> (u16, String) {
        let Decision::Reply(reply) = decision else {
            panic!("forwarded");
        };
        let body: Value = serde_json::from_slice(&reply.body).unwrap();
        (
            reply.status.as_u16(),
            body["errors"][0]["code"].as_str().unwrap_or_default().to_owned(),
        )
    }

    /// R28 through the pipeline: a non-root token is `403 ORG_NODE_NOT_ENFORCED` on the realtime
    /// socket, a module route, a collection's `_aggregate` and a claim link, and is forwarded on
    /// `GET /api/me` and on a kn-core record route (p9/03 R34) with its binding; the same request
    /// at the root passes.
    #[tokio::test]
    async fn the_pipeline_refuses_a_non_root_binding_off_the_list() {
        let builder = EdgeBuilder::new();
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        let node = Uuid::now_v7();
        let assignment = builder.core.add_assignment(builder.user, node);
        let edge = builder.build_loaded().await;
        let bearer = format!("Bearer {}", builder.token_at(Binding { node, assignment }));
        let refused = [
            testing::head(
                "GET",
                "/acme/ws/realtime",
                &[
                    ("upgrade", "websocket"),
                    ("connection", "Upgrade"),
                    ("sec-websocket-version", "13"),
                    ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                    ("authorization", &bearer),
                ],
            ),
            testing::head("GET", "/acme/modules/acc-x/plans", &[("authorization", &bearer)]),
            testing::head("GET", "/acme/api/users/_aggregate", &[("authorization", &bearer)]),
            testing::head(
                "POST",
                "/acme/claim-links",
                &[("authorization", &bearer), ("host", "auth.example.test")],
            ),
        ];
        for head in refused {
            assert_eq!(
                reply_code(edge.decide(&head, Phase::Ready).await),
                (403, "ORG_NODE_NOT_ENFORCED".to_owned()),
                "{head:?}"
            );
        }
        let me = testing::head("GET", "/acme/api/me", &[("authorization", &bearer)]);
        assert!(matches!(edge.decide(&me, Phase::Ready).await, Decision::Forward(_)));
        // p9/03 R34: a kn-core record route is forwarded too; core scopes it to the reach.
        let records = testing::head("GET", "/acme/api/accounts/0190", &[("authorization", &bearer)]);
        assert!(matches!(
            edge.decide(&records, Phase::Ready).await,
            Decision::Forward(_)
        ));
        let users = testing::authorized(&builder, "GET", "/acme/api/users", &[]);
        assert!(matches!(edge.decide(&users, Phase::Ready).await, Decision::Forward(_)));
    }
}
